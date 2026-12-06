//! JavaScript JSON parsing, property access, and `JSON.stringify` normalization.

use std::borrow::Cow;
use std::collections::hash_map::Entry;

use rustc_hash::FxHashMap;

use super::{JsStr, JsString, push_number, to_boolean, to_number};

/// `String.prototype` methods (Node 26)
const STRING_METHODS: &[&str] = &[
	"anchor",
	"at",
	"big",
	"blink",
	"bold",
	"charAt",
	"charCodeAt",
	"codePointAt",
	"concat",
	"endsWith",
	"fontcolor",
	"fontsize",
	"fixed",
	"includes",
	"indexOf",
	"isWellFormed",
	"italics",
	"lastIndexOf",
	"link",
	"localeCompare",
	"match",
	"matchAll",
	"normalize",
	"padEnd",
	"padStart",
	"repeat",
	"replace",
	"replaceAll",
	"search",
	"slice",
	"small",
	"split",
	"strike",
	"sub",
	"substr",
	"substring",
	"sup",
	"startsWith",
	"toWellFormed",
	"trim",
	"trimStart",
	"trimEnd",
	"toLocaleLowerCase",
	"toLocaleUpperCase",
	"toLowerCase",
	"toUpperCase",
];
/// `Array.prototype` methods (Node 26)
const ARRAY_METHODS: &[&str] = &[
	"at",
	"concat",
	"copyWithin",
	"fill",
	"find",
	"findIndex",
	"findLast",
	"findLastIndex",
	"lastIndexOf",
	"pop",
	"push",
	"reverse",
	"shift",
	"unshift",
	"slice",
	"sort",
	"splice",
	"includes",
	"indexOf",
	"join",
	"keys",
	"entries",
	"values",
	"forEach",
	"filter",
	"flat",
	"flatMap",
	"map",
	"every",
	"some",
	"reduce",
	"reduceRight",
	"toReversed",
	"toSorted",
	"toSpliced",
	"with",
];
/// `Object.prototype` methods (Node 26)
const OBJECT_METHODS: &[&str] = &[
	"__defineGetter__",
	"__defineSetter__",
	"hasOwnProperty",
	"__lookupGetter__",
	"__lookupSetter__",
	"isPrototypeOf",
	"propertyIsEnumerable",
	"toString",
	"valueOf",
	"toLocaleString",
];

/// A JSON valuevalue, keeping its JavaScript type.
pub(crate) enum Item<'a> {
	Null,
	Bool(bool),
	Str(Cow<'a, JsStr>),
	Num(f64),
	Array(&'a JsStr),
	Object(&'a JsStr),
}

impl<'a> From<&'a JsStr> for Item<'a> {
	/// Wrap text as borrowed `Item::Str`
	fn from(s: &'a JsStr) -> Self {
		Self::Str(Cow::Borrowed(s))
	}
}

impl<'a> Item<'a> {
	/// Parses any JSON value, like JS `JSON.parse`.
	///
	/// Returns `None` if `s` is not valid JSON.
	pub(crate) fn parse(s: &'a JsStr) -> Option<Self> {
		let mut parser = JsonParser { rest: s };
		parser.skip_whitespace();
		let item = parser.read_val()?;
		parser.skip_whitespace();
		parser.rest.is_empty().then_some(item)
	}

	/// JS `self[key]`; `None` if `self` is `null` (`TypeError`).
	pub(crate) fn get(&self, key: &JsStr) -> Option<Prop<'_>> {
		let (ctor, proto, methods): (&str, &str, &[&str]) = match self {
			Self::Null => return None,
			Self::Bool(_) => ("Boolean", "false", &[]),
			Self::Num(_) => ("Number", "0", &["toExponential", "toFixed", "toPrecision"]),
			Self::Object(raw) => {
				let mut parser = JsonParser { rest: raw };
				if let Some(item) = parser.read_member(key) {
					return Some(Prop::Value(item));
				}
				("Object", "{}", &[])
			}
			Self::Array(raw) => {
				if let Some(i) = array_index(key) {
					let item = JsonParser { rest: raw }.read_element(i as usize);
					return Some(item.map_or(Prop::Undefined, Prop::Value));
				}
				if key == JsStr::lit("length") {
					let len = count_array(raw).expect("valid array");
					return Some(Prop::Value(Item::Num(len as f64)));
				}
				("Array", "[]", ARRAY_METHODS)
			}
			Self::Str(s) => {
				if let Some(i) = array_index(key) {
					let unit = s.char_at(f64::from(i));
					return Some(if unit.is_empty() {
						Prop::Undefined
					} else {
						Prop::Value(Item::Str(Cow::Borrowed(unit)))
					});
				}
				if key == JsStr::lit("length") {
					return Some(Prop::Value(Item::Num(s.len_units() as f64)));
				}
				("String", "\"\"", STRING_METHODS)
			}
		};
		let Some(key) = key.as_str() else {
			return Some(Prop::Undefined);
		};
		Some(match key {
			"__proto__" => Prop::Proto(proto),
			"constructor" => Prop::Method(ctor),
			// same function as `trimStart`, `trimEnd`
			"trimLeft" if matches!(self, Self::Str(_)) => Prop::Method("trimStart"),
			"trimRight" if matches!(self, Self::Str(_)) => Prop::Method("trimEnd"),
			_ => match methods.iter().chain(OBJECT_METHODS).find(|&&m| m == key) {
				Some(name) => Prop::Method(name),
				None => Prop::Undefined,
			},
		})
	}

	/// JavaScript `Number(item)`; `None` if it throws a `TypeError`.
	///
	/// Converting an object with an own `toString` key throws (see
	/// [`push_string`](Self::push_string)), as does an array holding one.
	pub(crate) fn to_number(&self) -> Option<f64> {
		Some(match self {
			Self::Null => 0.0,
			Self::Bool(b) => f64::from(u8::from(*b)),
			Self::Str(s) => to_number(s),
			Self::Num(x) => *x,
			// `Number(String(array))`
			Self::Array(raw) => {
				let mut text = JsString::new();
				JsonParser { rest: raw }.stringify_js(&mut text)?;
				to_number(&text)
			}
			Self::Object(raw) if has_own_to_string(raw) => return None,
			Self::Object(_) => f64::NAN,
		})
	}

	/// JavaScript `String(item)`; `None` if it throws a `TypeError`, in which
	/// case `out` may hold partial output.
	///
	/// A parsed object with an own `toString` key holds a non-callable value
	/// there, and its inherited `valueOf` returns the object itself, so the
	/// conversion finds no primitive and throws. An array throws if any
	/// element (at any depth) does.
	pub(crate) fn push_string(&self, out: &mut JsString) -> Option<()> {
		match self {
			Self::Str(s) => out.push_str(s),
			Self::Num(x) => push_number(out, *x),
			Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
			Self::Null => out.push_str("null"),
			Self::Array(raw) => JsonParser { rest: raw }.stringify_js(out)?,
			Self::Object(raw) if has_own_to_string(raw) => return None,
			Self::Object(_) => out.push_str("[object Object]"),
		}
		Some(())
	}

	/// JavaScript `JSON.stringify(item)`.
	pub(crate) fn push_json(&self, out: &mut JsString) {
		match self {
			Self::Str(s) => {
				JsonWriter::new(out, usize::MAX).push_quoted(s).expect("unbounded");
			}
			Self::Num(x) if x.is_finite() => push_number(out, *x),
			Self::Num(_) | Self::Null => out.push_str("null"),
			Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
			Self::Array(raw) | Self::Object(raw) => {
				JsonParser { rest: raw }.stringify(out).expect("valid JSON");
			}
		}
	}

	/// Appends `JSON.stringify` after JS `self[key] = value` (`None` = `undefined`).
	///
	/// Returns `None` if the assignment throws (`TypeError` / `RangeError`), or
	/// `Some(false)` if the output would exceed `limit` bytes.
	pub(crate) fn push_set(
		&self,
		out: &mut JsString,
		key: &JsStr,
		value: Option<&JsStr>,
		limit: usize,
	) -> Option<bool> {
		let start = out.len();
		match self {
			Self::Object(raw) => {
				JsonParser { rest: raw }.stringify_assigned(out, key, value)
			}
			Self::Array(raw) => {
				let mut items: Vec<Item<'_>> = parse(raw).expect("valid array");
				if let Some(i) = array_index(key).map(|i| i as usize) {
					// `"null,"` is 5 bytes
					if i.saturating_sub(items.len()).saturating_mul(5) > limit {
						return Some(false);
					}
					// holes, `undefined` -> `null`
					if i >= items.len() {
						items.resize_with(i + 1, || Item::Null);
					}
					items[i] = value.map_or(Item::Null, Item::from);
				} else if key == JsStr::lit("length") {
					let len = value.map_or(f64::NAN, to_number);
					// bad length: RangeError
					if !(len == len.trunc() && (0.0..=f64::from(u32::MAX)).contains(&len)) {
						return None;
					}
					let len = len as usize;
					if len.saturating_sub(items.len()).saturating_mul(5) > limit {
						return Some(false);
					}
					items.resize_with(len, || Item::Null);
				}
				// other keys: not in JSON
				out.push_str("[");
				for (i, item) in items.iter().enumerate() {
					if i > 0 {
						out.push_str(",");
					}
					item.push_json(out);
				}
				out.push_str("]");
			}
			Self::Bool(_) | Self::Num(_) | Self::Str(_)
				if key == JsStr::lit("__proto__") =>
			{
				self.push_json(out);
			}
			// strict mode: null/primitives take no props
			_ => return None,
		}
		Some(out.len() - start <= limit)
	}
}

/// Result of JS `value[key]`.
pub(crate) enum Prop<'a> {
	Undefined,
	Value(Item<'a>),
	/// A built-in function, by its `name`.
	Method(&'static str),
	/// `__proto__`: its `JSON.stringify` representation.
	Proto(&'static str),
}

impl Prop<'_> {
	/// JS `!!value`.
	pub(crate) fn is_truthy(&self) -> bool {
		match self {
			Self::Undefined | Self::Value(Item::Null) => false,
			Self::Value(Item::Bool(b)) => *b,
			Self::Value(Item::Num(x)) => to_boolean(*x),
			Self::Value(Item::Str(s)) => !s.is_empty(),
			Self::Value(Item::Array(_) | Item::Object(_)) => true,
			Self::Method(_) | Self::Proto(_) => true,
		}
	}

	/// JS `typeof v === 'object' ? JSON.stringify(v) : String(v ?? 'null')`.
	pub(crate) fn push_display(&self, out: &mut JsString) {
		match self {
			Self::Undefined => out.push_str("null"),
			Self::Value(item @ (Item::Array(_) | Item::Object(_))) => item.push_json(out),
			Self::Value(item) => item.push_string(out).expect("primitives convert"),
			Self::Method(name) => {
				out.push_str("function ");
				out.push_utf8(name);
				out.push_str("() { [native code] }");
			}
			Self::Proto(json) => out.push_str(json),
		}
	}
}

/// Parses a JSON array into typed items.
///
/// Returns `None` if `s` is not a valid JSON array.
pub(crate) fn parse(s: &JsStr) -> Option<Vec<Item<'_>>> {
	JsonParser::parse(s, JsonParser::read_val)
}

/// Counts the elements of a valid JSON array without allocating items.
///
/// Returns `None` if `s` is not a valid JSON array.
pub(crate) fn count_array(s: &JsStr) -> Option<usize> {
	// `Vec<()>` never allocates
	JsonParser::parse(s, JsonParser::skip_val).map(|items| items.len())
}

/// Appends the original's `makeArray` of `items`, returning `None` if it would
/// exceed `limit` bytes.
///
/// Top-level strings get `::` replaced with a literal `\u003A\u003A`.
pub(crate) fn push_items<'s, 'a: 's>(
	out: &mut JsString,
	items: impl IntoIterator<Item = &'s Item<'a>>,
	limit: usize,
) -> Option<()> {
	let mut writer = JsonWriter::new(out, limit);
	let mut json = JsString::new();
	writer.push(b"[")?;
	for (i, item) in items.into_iter().enumerate() {
		if i > 0 {
			writer.push(b",")?;
		}
		match item {
			Item::Str(s) if s.contains("::") => {
				writer.push_quoted(&s.replace_all("::", "\\u003A\\u003A"))?;
			}
			Item::Str(s) => writer.push_quoted(s)?,
			_ => {
				json.clear();
				item.push_json(&mut json);
				writer.push(json.as_bytes())?;
			}
		}
	}
	writer.push(b"]")
}

/// Appends `items` as a JSON array of strings, returning `None` if it would
/// exceed `limit` bytes.
pub(crate) fn push_array<'s>(
	out: &mut JsString,
	items: impl IntoIterator<Item = &'s JsStr>,
	limit: usize,
) -> Option<()> {
	let mut writer = JsonWriter::new(out, limit);
	writer.push(b"[")?;
	for (i, item) in items.into_iter().enumerate() {
		if i > 0 {
			writer.push(b",")?;
		}
		writer.push_quoted(item)?;
	}
	writer.push(b"]")
}

/// Appends `JSON.stringify` of an object built by assigning `pairs` in order,
/// returning `None` if it would exceed `limit` bytes.
///
/// `__proto__` is skipped, since assigning a string to it is a no-op.
pub(crate) fn push_object<'s>(
	out: &mut JsString,
	pairs: impl IntoIterator<Item = (&'s JsStr, &'s JsStr)>,
	limit: usize,
) -> Option<()> {
	let mut writer = JsonWriter::new(out, limit);
	let mut object = Object::new(writer.out.len());
	writer.push(b"{")?;
	for (key, value) in pairs {
		if key == JsStr::lit("__proto__") {
			continue;
		}
		if !object.members.is_empty() {
			writer.push(b",")?;
		}
		let at = writer.out.len();
		writer.push_quoted(key)?;
		object.push_key(writer.out, at);
		writer.push(b":")?;
		writer.push_quoted(value)?;
	}
	// check room for closing `}`
	if writer.out.len() == writer.limit {
		return None;
	}
	object.close(writer.out);
	Some(())
}

/// Open object in output: tracks keys for reorder
struct Object {
	start: usize,
	indexed: bool,
	members: Vec<(usize, usize)>,
}

impl Object {
	/// Empty object; body starts after `{` at `start`
	fn new(start: usize) -> Self {
		Self { start, indexed: false, members: Vec::new() }
	}

	/// Quoted key -> JS array index, if valid
	fn index(key: &JsStr) -> Option<u32> {
		array_index(&key[1..key.len() - 1])
	}

	/// Record key at `at`; colon at end
	fn push_key(&mut self, out: &JsStr, at: usize) {
		self.indexed |= Self::index(&out[at..]).is_some();
		self.members.push((at, out.len()));
	}

	/// Write `,"name":` and record it
	fn push_name(&mut self, out: &mut JsString, name: &JsStr) {
		if !self.members.is_empty() {
			out.push_str(",");
		}
		let at = out.len();
		JsonWriter::new(out, usize::MAX).push_quoted(name).expect("unbounded");
		self.push_key(out, at);
		out.push_str(":");
	}

	/// `true` if keys may repeat (or > 16)
	fn may_repeat(&self, out: &JsStr) -> bool {
		let key = |&(key, colon): &(usize, usize)| &out[key..colon];
		// skip `O(n^2)` scan above 16 keys
		self.members.len() > 16
			|| self.members.iter().enumerate().any(|(i, member)| {
				self.members[..i].iter().any(|prev| key(prev) == key(member))
			})
	}

	/// Write `}`; dedupe keys, index keys first
	fn close(self, out: &mut JsString) {
		// already in `JSON.stringify` order
		if !self.indexed && !self.may_repeat(out) {
			return out.push_str("}");
		}
		// split body after `{`
		let text = out.split_off(self.start + 1);
		let at = |offset: usize| offset - self.start - 1;
		let mut members: Vec<(&JsStr, &JsStr)> = Vec::with_capacity(self.members.len());
		let mut seen: FxHashMap<&JsStr, usize> = FxHashMap::default();
		for (i, &(key, colon)) in self.members.iter().enumerate() {
			// drop `,` before next key
			let end =
				self.members.get(i + 1).map_or(text.len(), |&(next, _)| at(next) - 1);
			let member = (&text[at(key)..at(colon)], &text[at(colon) + 1..end]);
			match seen.entry(member.0) {
				Entry::Occupied(slot) => members[*slot.get()].1 = member.1,
				Entry::Vacant(slot) => {
					slot.insert(members.len());
					members.push(member);
				}
			}
		}
		// `JSON.stringify` order: index keys first
		members.sort_by_key(|&(key, _)| Self::index(key).map_or((1, 0), |i| (0, i)));
		for (i, (key, value)) in members.into_iter().enumerate() {
			if i > 0 {
				out.push_str(",");
			}
			out.push_str(key);
			out.push_str(":");
			out.push_str(value);
		}
		out.push_str("}");
	}
}

/// Output writer that fails past byte `limit`
struct JsonWriter<'a> {
	out: &'a mut JsString,
	limit: usize,
}

impl<'a> JsonWriter<'a> {
	/// Writer allowing `limit` more bytes
	fn new(out: &'a mut JsString, limit: usize) -> Self {
		let limit = out.len().saturating_add(limit);
		Self { out, limit }
	}

	/// Append bytes; `None` if over limit
	#[inline]
	fn push(&mut self, bytes: &[u8]) -> Option<()> {
		let need = self.out.len() + bytes.len();
		if need > self.limit {
			return None;
		}
		let buf = self.out.as_mut_vec();
		// cap `Vec` growth at `limit`
		if need > buf.capacity() {
			let cap = (buf.capacity() * 2).max(64).clamp(need, self.limit);
			buf.reserve_exact(cap - buf.len());
		}
		buf.extend_from_slice(bytes);
		Some(())
	}

	/// Append `JSON.stringify` quoted string; `None` if over limit
	fn push_quoted(&mut self, s: &JsStr) -> Option<()> {
		let bytes = s.as_bytes();
		let first = scan_quoted(bytes);
		if first == bytes.len() {
			let need = self.out.len() + bytes.len() + 2;
			if need > self.limit {
				return None;
			}
			let buf = self.out.as_mut_vec();
			if need > buf.capacity() {
				let cap = (buf.capacity() * 2).max(64).clamp(need, self.limit);
				buf.reserve_exact(cap - buf.len());
			}
			buf.push(b'"');
			buf.extend_from_slice(bytes);
			buf.push(b'"');
			return Some(());
		}
		self.push(b"\"")?;
		let mut at = first;
		let mut from = 0;
		let mut hex;
		while let Some(&b) = bytes.get(at) {
			let escape: &[u8] = match b {
				b'"' => b"\\\"",
				b'\\' => b"\\\\",
				0x8 => b"\\b",
				0xC => b"\\f",
				b'\n' => b"\\n",
				b'\r' => b"\\r",
				b'\t' => b"\\t",
				..0x20 => {
					hex = hex_escape(u16::from(b));
					&hex
				}
				// CESU-8 surrogate: `0xED 0xA0..=0xBF`
				0xED if bytes[at + 1] >= 0xA0 => {
					let pair = bytes[at + 1] < 0xB0
						&& bytes.get(at + 3) == Some(&0xED)
						&& bytes.get(at + 4).is_some_and(|&b| b >= 0xB0);
					if pair {
						at += 6;
					} else {
						// `JSON.stringify` escapes lone surrogates
						let unit = s[at..].units().next().expect("a surrogate");
						self.push(&bytes[from..at])?;
						self.push(&hex_escape(unit))?;
						at += 3;
						from = at;
					}
					at += scan_quoted(&bytes[at..]);
					continue;
				}
				_ => {
					at += 1;
					at += scan_quoted(&bytes[at..]);
					continue;
				}
			};
			self.push(&bytes[from..at])?;
			self.push(escape)?;
			at += 1;
			from = at;
			at += scan_quoted(&bytes[at..]);
		}
		self.push(&bytes[from..])?;
		self.push(b"\"")
	}
}

/// Byte cursor over JSON text
#[derive(Clone, Copy)]
struct JsonParser<'a> {
	rest: &'a JsStr,
}

impl<'a> JsonParser<'a> {
	/// Parse JSON array; `item` reads each element
	fn parse<T>(
		s: &'a JsStr,
		mut item: impl FnMut(&mut Self) -> Option<T>,
	) -> Option<Vec<T>> {
		let mut parser = Self { rest: s };
		parser.skip_whitespace();
		parser.advance(b'[').then_some(())?;
		let mut items = Vec::new();
		parser.skip_whitespace();
		if !parser.advance(b']') {
			items.reserve((parser.rest.len() / 8).clamp(4, 64));
			loop {
				parser.skip_whitespace();
				items.push(item(&mut parser)?);
				parser.skip_whitespace();
				if parser.advance(b']') {
					break;
				}
				parser.advance(b',').then_some(())?;
			}
		}
		parser.skip_whitespace();
		parser.rest.is_empty().then_some(items)
	}

	/// Own member `key` of a valid JSON object; last duplicate wins
	fn read_member(&mut self, key: &JsStr) -> Option<Item<'a>> {
		self.skip(1); // `{`
		self.skip_whitespace();
		let mut found = None;
		while self.peek() == Some(b'"') {
			let name = self.read_str().expect("valid key");
			self.skip_whitespace();
			self.skip(1); // `:`
			self.skip_whitespace();
			if *name == *key {
				found = Some(self.read_val().expect("valid value"));
			} else {
				self.skip_val().expect("valid value");
			}
			self.skip_whitespace();
			self.advance(b',');
			self.skip_whitespace();
		}
		found
	}

	/// Element `index` of a valid JSON array
	fn read_element(&mut self, index: usize) -> Option<Item<'a>> {
		self.skip(1); // `[`
		self.skip_whitespace();
		if self.advance(b']') {
			return None;
		}
		for _ in 0..index {
			self.skip_val().expect("valid value");
			self.skip_whitespace();
			if !self.advance(b',') {
				return None;
			}
			self.skip_whitespace();
		}
		Some(self.read_val().expect("valid value"))
	}

	/// Re-emit 1 value = JS `JSON.stringify(JSON.parse(s))`
	fn stringify(&mut self, out: &mut JsString) -> Option<()> {
		// `None` for arrays, `Some` for objects
		let mut stack: Vec<Option<Object>> = Vec::new();
		loop {
			self.skip_whitespace();
			match self.peek()? {
				b'[' => {
					self.skip(1);
					out.push_str("[");
					self.skip_whitespace();
					if !self.advance(b']') {
						stack.push(None);
						continue;
					}
					out.push_str("]");
				}
				b'{' => {
					self.skip(1);
					let mut object = Object::new(out.len());
					out.push_str("{");
					self.skip_whitespace();
					if !self.advance(b'}') {
						self.stringify_key(&mut object, out)?;
						stack.push(Some(object));
						continue;
					}
					out.push_str("}");
				}
				b'"' => self.stringify_str(out)?,
				b't' => out.push_str(self.read_lit("true")?),
				b'f' => out.push_str(self.read_lit("false")?),
				b'n' => out.push_str(self.read_lit("null")?),
				_ => match self.read_int() {
					Some(int) => out.push_str(int),
					None => {
						let x = self.read_num()?;
						if x.is_finite() {
							push_number(out, x);
						} else {
							out.push_str("null");
						}
					}
				},
			}
			loop {
				let Some(top) = stack.last_mut() else {
					return Some(());
				};
				self.skip_whitespace();
				if self.advance(b',') {
					out.push_str(",");
					if let Some(object) = top {
						self.stringify_key(object, out)?;
					}
					break;
				}
				self.advance(if top.is_some() { b'}' } else { b']' }).then_some(())?;
				match stack.pop().expect("open container") {
					None => out.push_str("]"),
					Some(object) => object.close(out),
				}
			}
		}
	}

	fn stringify_js(&mut self, out: &mut JsString) -> Option<()> {
		// `Array.toString` flattens via `join(",")`
		let mut depth = 0usize;
		loop {
			self.skip_whitespace();
			match self.peek()? {
				b'[' => {
					self.skip(1);
					self.skip_whitespace();
					if !self.advance(b']') {
						depth += 1;
						continue;
					}
				}
				b'{' => {
					let start = self.rest;
					self.skip_val()?;
					if has_own_to_string(&start[..start.len() - self.rest.len()]) {
						return None;
					}
					out.push_str("[object Object]");
				}
				b'"' => self.read_str_into(out)?,
				b't' => out.push_str(self.read_lit("true")?),
				b'f' => out.push_str(self.read_lit("false")?),
				b'n' => {
					self.read_lit("null")?;
					// array `join` prints `null` as `""`
					if depth == 0 {
						out.push_str("null");
					}
				}
				_ => push_number(out, self.read_num()?),
			}
			loop {
				if depth == 0 {
					return Some(());
				}
				self.skip_whitespace();
				if self.advance(b',') {
					out.push_str(",");
					break;
				}
				self.advance(b']').then_some(())?;
				depth -= 1;
			}
		}
	}

	/// Copy `"key":`, record key in `obj`
	fn stringify_key(&mut self, obj: &mut Object, out: &mut JsString) -> Option<()> {
		self.skip_whitespace();
		(self.peek() == Some(b'"')).then_some(())?;
		let key = out.len();
		self.stringify_str(out)?;
		self.skip_whitespace();
		self.advance(b':').then_some(())?;
		obj.push_key(out, key);
		out.push_str(":");
		Some(())
	}

	/// Copy string with `JSON.stringify` escapes
	fn stringify_str(&mut self, out: &mut JsString) -> Option<()> {
		let s = self.read_str()?;
		JsonWriter::new(out, usize::MAX).push_quoted(&s)
	}

	/// Re-emit valid JSON object after `object[key] = value` (`None` = `undefined`)
	fn stringify_assigned(
		&mut self,
		out: &mut JsString,
		key: &JsStr,
		value: Option<&JsStr>,
	) {
		let mut members = Object::new(out.len());
		out.push_str("{");
		self.skip(1); // `{`
		self.skip_whitespace();
		let mut seen_key = false;
		while self.peek() == Some(b'"') {
			let name = self.read_str().expect("valid key");
			self.skip_whitespace();
			self.skip(1); // `:`
			self.skip_whitespace();
			let start = self.rest;
			self.skip_val().expect("valid value");
			let matched = *name == *key;
			seen_key |= matched;
			// `undefined` value drops `key`
			if value.is_some() || !matched {
				members.push_name(out, &name);
				let raw = &start[..start.len() - self.rest.len()];
				Self { rest: raw }.stringify(out).expect("valid JSON");
			}
			self.skip_whitespace();
			self.advance(b',');
			self.skip_whitespace();
		}
		// repeat key: `close` keeps 1st place, last value;
		// assigning string to inherited `__proto__` is a no-op
		if let Some(value) = value
			&& (seen_key || key != JsStr::lit("__proto__"))
		{
			members.push_name(out, key);
			JsonWriter::new(out, usize::MAX).push_quoted(value).expect("unbounded");
		}
		members.close(out);
	}

	/// Read 1 value; arrays, objects stay raw
	fn read_val(&mut self) -> Option<Item<'a>> {
		Some(match self.peek()? {
			b'"' => Item::Str(self.read_str()?),
			b't' => self.read_lit("true").map(|_| Item::Bool(true))?,
			b'f' => self.read_lit("false").map(|_| Item::Bool(false))?,
			b'n' => self.read_lit("null").map(|_| Item::Null)?,
			open @ (b'[' | b'{') => {
				let start = self.rest;
				self.skip_val()?;
				let raw = &start[..start.len() - self.rest.len()];
				if open == b'[' { Item::Array(raw) } else { Item::Object(raw) }
			}
			// `<= 15` digits fit in `f64`
			_ => match self.read_int() {
				Some(int) => {
					let (neg, digits) = match int.as_bytes() {
						[b'-', digits @ ..] => (true, digits),
						digits => (false, digits),
					};
					let n = digits.iter().fold(0, |n, &d| n * 10 + u64::from(d - b'0'));
					Item::Num(if neg { -(n as f64) } else { n as f64 })
				}
				None => Item::Num(self.read_num()?),
			},
		})
	}

	/// Eat `lit` and return it
	fn read_lit(&mut self, lit: &'static str) -> Option<&'static str> {
		self.rest = self.rest.strip_prefix(lit)?;
		Some(lit)
	}

	/// Read string; borrow if no escapes
	fn read_str(&mut self) -> Option<Cow<'a, JsStr>> {
		let s = self.rest;
		let bytes = s.as_bytes();
		let at = 1 + scan_str(&bytes[1..]); // skip `"`
		match *bytes.get(at)? {
			b'"' => {
				self.rest = &s[at + 1..];
				Some(Cow::Borrowed(&s[1..at]))
			}
			b'\\' => {
				let mut out = JsString::new();
				self.read_str_tail(at, &mut out)?;
				Some(Cow::Owned(out))
			}
			_ => None, // `0..=0x1F`
		}
	}

	/// Read string, unescaped, into `out`
	fn read_str_into(&mut self, out: &mut JsString) -> Option<()> {
		let at = 1 + scan_str(&self.rest.as_bytes()[1..]); // skip `"`
		self.read_str_tail(at, out)
	}

	/// Unescape rest of string from `at`
	fn read_str_tail(&mut self, mut at: usize, out: &mut JsString) -> Option<()> {
		let s = self.rest;
		let bytes = s.as_bytes();
		let mut from = 1; // skip `"`
		loop {
			match *bytes.get(at)? {
				b'"' => {
					out.push_str(&s[from..at]);
					self.rest = &s[at + 1..];
					return Some(());
				}
				b'\\' => {
					out.push_str(&s[from..at]);
					let (unit, len) = self.peek_escape(at)?;
					out.push_unit(unit);
					at += len;
					from = at;
				}
				_ => return None, // `0..=0x1F`
			}
			at += scan_str(&bytes[at..]);
		}
	}

	/// Read short canonical int (<= 15 digits)
	fn read_int(&mut self) -> Option<&'a JsStr> {
		let bytes = self.rest.as_bytes();
		let sign = usize::from(bytes.first() == Some(&b'-'));
		let digits = bytes[sign..].iter().take_while(|b| b.is_ascii_digit()).count();
		let canonical = match bytes[sign..] {
			// `-0` is not canonical
			[b'0', ..] => digits == 1 && sign == 0,
			_ => (1..=15).contains(&digits),
		};
		let end = sign + digits;
		(canonical && !matches!(bytes.get(end), Some(b'.' | b'e' | b'E')))
			.then_some(())?;
		let int = &self.rest[..end];
		self.skip(end);
		Some(int)
	}

	/// Read JSON number -> f64
	fn read_num(&mut self) -> Option<f64> {
		let s = self.rest;
		self.skip_num()?;
		let text = &s[..s.len() - self.rest.len()];
		Some(text.as_str().and_then(|s| s.parse().ok()).expect("JSON number"))
	}

	/// Next byte, not consumed
	#[inline(always)]
	fn peek(&self) -> Option<u8> {
		self.rest.as_bytes().first().copied()
	}

	/// 4 hex digits at `at` -> unit
	fn peek_hex(&self, at: usize) -> Option<u16> {
		let digits = self.rest.as_bytes().get(at..at + 4)?;
		digits
			.iter()
			.try_fold(0, |unit, &b| Some(unit << 4 | (b as char).to_digit(16)? as u16))
	}

	/// Escape at `at` -> (unit, byte len)
	#[inline(always)]
	fn peek_escape(&self, at: usize) -> Option<(u16, usize)> {
		Some(match *self.rest.as_bytes().get(at + 1)? {
			b'"' => (0x22, 2),
			b'\\' => (0x5C, 2),
			b'/' => (0x2F, 2),
			b'b' => (0x8, 2),
			b'f' => (0xC, 2),
			b'n' => (0xA, 2),
			b'r' => (0xD, 2),
			b't' => (0x9, 2),
			b'u' => (self.peek_hex(at + 2)?, 6),
			_ => return None,
		})
	}

	/// Eat `b` if next; `true` if eaten
	#[inline(always)]
	fn advance(&mut self, b: u8) -> bool {
		let hit = self.peek() == Some(b);
		self.skip(usize::from(hit));
		hit
	}

	/// Drop `len` bytes
	#[inline(always)]
	fn skip(&mut self, len: usize) {
		self.rest = &self.rest[len..];
	}

	/// Skip JSON whitespace
	#[inline(always)]
	fn skip_whitespace(&mut self) {
		let bytes = self.rest.as_bytes();
		if !matches!(bytes.first(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
			return;
		}
		let len = bytes
			.iter()
			.take_while(|&&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
			.count();
		self.skip(len);
	}

	/// Skip digits; `true` if any
	fn skip_digits(&mut self) -> bool {
		let len = self.rest.as_bytes().iter().take_while(|b| b.is_ascii_digit()).count();
		self.skip(len);
		len > 0
	}

	/// Skip `"key":`
	fn skip_key(&mut self) -> Option<()> {
		self.skip_whitespace();
		(self.peek() == Some(b'"')).then_some(())?;
		self.skip_str()?;
		self.skip_whitespace();
		self.advance(b':').then_some(())
	}

	/// Skip 1 value; check syntax
	fn skip_val(&mut self) -> Option<()> {
		// `false` for arrays, `true` for objects
		let mut stack: Vec<bool> = Vec::new();
		loop {
			self.skip_whitespace();
			match self.peek()? {
				b'[' => {
					self.skip(1);
					self.skip_whitespace();
					if !self.advance(b']') {
						stack.push(false);
						continue;
					}
				}
				b'{' => {
					self.skip(1);
					self.skip_whitespace();
					if !self.advance(b'}') {
						self.skip_key()?;
						stack.push(true);
						continue;
					}
				}
				b'"' => self.skip_str()?,
				b't' => {
					self.read_lit("true")?;
				}
				b'f' => {
					self.read_lit("false")?;
				}
				b'n' => {
					self.read_lit("null")?;
				}
				_ => self.skip_num()?,
			}
			loop {
				let Some(&object) = stack.last() else {
					return Some(());
				};
				self.skip_whitespace();
				if self.advance(b',') {
					if object {
						self.skip_key()?;
					}
					break;
				}
				self.advance(if object { b'}' } else { b']' }).then_some(())?;
				stack.pop();
			}
		}
	}

	/// Skip string; check escapes
	fn skip_str(&mut self) -> Option<()> {
		let bytes = self.rest.as_bytes();
		let mut at = 1; // skip `"`
		loop {
			at += scan_str(&bytes[at..]);
			match *bytes.get(at)? {
				b'"' => {
					self.skip(at + 1);
					return Some(());
				}
				b'\\' => at += self.peek_escape(at)?.1,
				_ => return None, // `0..=0x1F`
			}
		}
	}

	/// Skip number in JSON syntax
	fn skip_num(&mut self) -> Option<()> {
		self.advance(b'-');
		// JSON forbids leading `0` before digits
		if !self.advance(b'0') && !self.skip_digits() {
			return None;
		}
		if self.advance(b'.') && !self.skip_digits() {
			return None;
		}
		if self.advance(b'e') || self.advance(b'E') {
			let _ = self.advance(b'+') || self.advance(b'-');
			self.skip_digits().then_some(())?;
		}
		Some(())
	}
}

/// JS array index of `key` (`"0"`, `"12"`; not `"01"`), if valid
fn array_index(key: &JsStr) -> Option<u32> {
	key.as_str()
		.filter(|s| *s == "0" || !s.starts_with('0'))
		.filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
		.and_then(|s| s.parse::<u32>().ok())
		// JS array index is `< 2^32 - 1`
		.filter(|&i| i < u32::MAX)
}

/// Unit -> `\uXXXX` bytes
fn hex_escape(unit: u16) -> [u8; 6] {
	let hex = |shift: u16| b"0123456789abcdef"[usize::from(unit >> shift & 0xF)];
	[b'\\', b'u', hex(12), hex(8), hex(4), hex(0)]
}

/// Bytes before `"`, `\` or control byte
#[inline(always)]
fn scan_str(bytes: &[u8]) -> usize {
	scan_plain::<false>(bytes)
}

/// Like `scan_str`, also stops at surrogate
#[inline(always)]
fn scan_quoted(bytes: &[u8]) -> usize {
	scan_plain::<true>(bytes)
}

/// SWAR scan -> index of 1st special byte
#[inline(always)]
fn scan_plain<const SURROGATE: bool>(bytes: &[u8]) -> usize {
	let mut i = 0;
	while i + 8 <= bytes.len() {
		let w = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
		let mut m = has_lt_0x20(w)
			| has_zero(w ^ 0x2222_2222_2222_2222) // `"`
			| has_zero(w ^ 0x5C5C_5C5C_5C5C_5C5C); // `\`
		if SURROGATE {
			m |= has_zero(w ^ 0xEDED_EDED_EDED_EDED); // CESU-8 surrogate lead
		}
		if m != 0 {
			return i + (m.trailing_zeros() as usize >> 3);
		}
		i += 8;
	}
	while i < bytes.len() {
		let b = bytes[i];
		if b < 0x20 || b == b'"' || b == b'\\' || (SURROGATE && b == 0xED) {
			return i;
		}
		i += 1;
	}
	bytes.len()
}

fn has_own_to_string(raw: &JsStr) -> bool {
	JsonParser { rest: raw }.read_member(JsStr::lit("toString")).is_some()
}

/// SWAR: high bit set per zero byte
#[inline(always)]
const fn has_zero(x: u64) -> u64 {
	x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080
}

/// SWAR: high bit set per byte < 0x20
#[inline(always)]
const fn has_lt_0x20(w: u64) -> u64 {
	// SWAR: high bit set if byte < 0x20
	w.wrapping_sub(0x2020_2020_2020_2020) & !w & 0x8080_8080_8080_8080
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Nesting depth for the stack-safety test; shallower under Miri.
	const DEEP: usize = if cfg!(miri) { 1_000 } else { 100_000 };

	/// Longest exhaustive [`JSON_SYNTAX`] string; shorter under Miri.
	const SHORT_LEN: usize = if cfg!(miri) { 2 } else { 3 };

	/// Random-test iterations; fewer under Miri.
	const ITERATIONS: usize = if cfg!(miri) { 30 } else { 3_000 };

	/// JSON-syntax characters for the exhaustive short-input test.
	const JSON_SYNTAX: &[char] = &[
		'0', '1', '-', '+', '.', 'e', '[', ']', '{', '}', ',', ':', '"', '\\', 'u', 'n',
		' ', '\t',
	];

	/// `JSON.stringify(JSON.parse(text))`, or `None` for a `SyntaxError` (Node 26).
	const STRINGIFY: &[(&str, Option<&str>)] = &[
		("null", Some("null")),
		("true", Some("true")),
		("false", Some("false")),
		("0", Some("0")),
		("-0", Some("0")),
		("1.0", Some("1")),
		("1.50", Some("1.5")),
		("1e2", Some("100")),
		("1E+2", Some("100")),
		("1e-7", Some("1e-7")),
		("0.000001", Some("0.000001")),
		("1e21", Some("1e+21")),
		("1e400", Some("null")),
		("-1e400", Some("null")),
		("123456789012345", Some("123456789012345")),
		("1234567890123456", Some("1234567890123456")),
		("123456789012345678901", Some("123456789012345680000")),
		("9007199254740993", Some("9007199254740992")),
		("5e-324", Some("5e-324")),
		("  1  ", Some("1")),
		("\t[1]\n", Some("[1]")),
		("\"\"", Some("\"\"")),
		("\"abc\"", Some("\"abc\"")),
		("\"\\ud83d\\ude00\"", Some("\"😀\"")),
		("\"\\ud800\"", Some("\"\\ud800\"")),
		("\"\\udc00\\ud800\"", Some("\"\\udc00\\ud800\"")),
		("\"\\u2028\\u2029\"", Some("\"\u{2028}\u{2029}\"")),
		("\"\\u0007\\u001f\\u007f\"", Some("\"\\u0007\\u001f\u{7f}\"")),
		("\"\\/\\b\\f\\n\\r\\t\\\"\\\\\"", Some("\"/\\b\\f\\n\\r\\t\\\"\\\\\"")),
		("\"😀é\"", Some("\"😀é\"")),
		("\"힣\"", Some("\"힣\"")),
		("\"\\ud7ff\\ud000\"", Some("\"퟿퀀\"")),
		(
			"\"a plain sentence longer than eight bytes, with 힣, 😀, \\u0007 and \\ud800 inside\"",
			Some(
				"\"a plain sentence longer than eight bytes, with 힣, 😀, \\u0007 and \\ud800 inside\"",
			),
		),
		("[]", Some("[]")),
		("[ ]", Some("[]")),
		("[1,2,3]", Some("[1,2,3]")),
		("[[[]]]", Some("[[[]]]")),
		(
			"[[1,[2,[3,null]]],{\"a\":1},\"x\",true,null]",
			Some("[[1,[2,[3,null]]],{\"a\":1},\"x\",true,null]"),
		),
		("[1e400,-0,1.0]", Some("[null,0,1]")),
		("{}", Some("{}")),
		("{ }", Some("{}")),
		("{\"a\":1}", Some("{\"a\":1}")),
		("{\"b\":1,\"a\":2,\"1\":3,\"0\":4}", Some("{\"0\":4,\"1\":3,\"b\":1,\"a\":2}")),
		("{\"a\":1,\"b\":2,\"a\":3}", Some("{\"a\":3,\"b\":2}")),
		("{\"__proto__\":1}", Some("{\"__proto__\":1}")),
		("{\"__proto__\":{\"x\":1}}", Some("{\"__proto__\":{\"x\":1}}")),
		(
			"{\"4294967294\":1,\"4294967295\":2,\"1\":3}",
			Some("{\"1\":3,\"4294967294\":1,\"4294967295\":2}"),
		),
		(
			"{\"01\":1,\"1\":2,\"-1\":3,\"1.5\":4}",
			Some("{\"1\":2,\"01\":1,\"-1\":3,\"1.5\":4}"),
		),
		(
			"{\"a\":{\"b\":{\"c\":[1,{\"d\":2,\"d\":3}]}}}",
			Some("{\"a\":{\"b\":{\"c\":[1,{\"d\":3}]}}}"),
		),
		("{\"\\u0061\":1,\"a\":2}", Some("{\"a\":2}")),
		(
			"{\"k0\":17,\"k1\":18,\"k2\":19,\"k3\":3,\"k4\":4,\"k5\":5,\"k6\":6,\"k7\":7,\"k8\":8,\"k9\":9,\"k10\":10,\"k11\":11,\"k12\":12,\"k13\":13,\"k14\":14,\"k15\":15,\"k16\":16,\"k0\":99}",
			Some(
				"{\"k0\":99,\"k1\":18,\"k2\":19,\"k3\":3,\"k4\":4,\"k5\":5,\"k6\":6,\"k7\":7,\"k8\":8,\"k9\":9,\"k10\":10,\"k11\":11,\"k12\":12,\"k13\":13,\"k14\":14,\"k15\":15,\"k16\":16}",
			),
		),
		("", None),
		(" ", None),
		("\u{b}1", None),
		("\u{a0}1", None),
		("01", None),
		("-", None),
		("1.", None),
		(".1", None),
		("1e", None),
		("+1", None),
		("--1", None),
		("NaN", None),
		("Infinity", None),
		("'a'", None),
		("\"\\x41\"", None),
		("\"\\u12\"", None),
		("\"a\nb\"", None),
		("\"\\ud83d\\u\"", None),
		("[1,]", None),
		("[,1]", None),
		("[1 2]", None),
		("[", None),
		("]", None),
		("{\"a\":1,}", None),
		("{\"a\" 1}", None),
		("{a:1}", None),
		("{\"a\":1", None),
		("[1]x", None),
		("nul", None),
		("truee", None),
	];

	/// `String(value)` and `Number(value)` of `JSON.parse(text)`, or `None` for a
	/// `TypeError` (Node 26).
	const CONVERT: &[(&str, Option<&str>, Option<&str>)] = &[
		("null", Some("null"), Some("0")),
		("true", Some("true"), Some("1")),
		("false", Some("false"), Some("0")),
		("0", Some("0"), Some("0")),
		("-0", Some("0"), Some("0")),
		("1e400", Some("Infinity"), Some("Infinity")),
		("\"\"", Some(""), Some("0")),
		("\"  \"", Some("  "), Some("0")),
		("\" 12 \"", Some(" 12 "), Some("12")),
		("\"0x1f\"", Some("0x1f"), Some("31")),
		("\"abc\"", Some("abc"), Some("NaN")),
		("\"😀\"", Some("😀"), Some("NaN")),
		("[]", Some(""), Some("0")),
		("[null]", Some(""), Some("0")),
		("[[]]", Some(""), Some("0")),
		("[1,2]", Some("1,2"), Some("NaN")),
		("[\" 12 \"]", Some(" 12 "), Some("12")),
		("[[\"0x1f\"]]", Some("0x1f"), Some("31")),
		(
			"[[1,[2,[3,null]]],{\"a\":1},\"x\",true,null]",
			Some("1,2,3,,[object Object],x,true,"),
			Some("NaN"),
		),
		("{}", Some("[object Object]"), Some("NaN")),
		("{\"a\":1}", Some("[object Object]"), Some("NaN")),
		("{\"valueOf\":1}", Some("[object Object]"), Some("NaN")),
		("{\"toString\":1}", None, None),
		("{\"toString\":null,\"a\":1}", None, None),
		("{\"a\":{\"toString\":1}}", Some("[object Object]"), Some("NaN")),
		("[1,{\"toString\":1}]", None, None),
		("[[{\"toString\":1}]]", None, None),
		("[{\"a\":{\"toString\":1}}]", Some("[object Object]"), Some("NaN")),
		("[{\"valueOf\":1}]", Some("[object Object]"), Some("NaN")),
	];

	/// `JSON.parse(text)[key]` shown as
	/// `typeof v === 'object' ? JSON.stringify(v) : String(v ?? 'null')` with
	/// `!!v`, or `None` for a `TypeError` (Node 26).
	const GET: &[GetCase] = &[
		("null", "0", None),
		("null", "1", None),
		("null", "2", None),
		("null", "3", None),
		("null", "01", None),
		("null", "-1", None),
		("null", "4294967295", None),
		("null", "length", None),
		("null", "a", None),
		("null", "b", None),
		("null", "t", None),
		("null", "f", None),
		("null", "o", None),
		("null", "", None),
		("null", "__proto__", None),
		("null", "constructor", None),
		("null", "toString", None),
		("null", "hasOwnProperty", None),
		("null", "trimLeft", None),
		("null", "trimRight", None),
		("null", "toFixed", None),
		("null", "map", None),
		("null", "isWellFormed", None),
		("null", "foo", None),
		("true", "0", Some(("null", false))),
		("true", "1", Some(("null", false))),
		("true", "2", Some(("null", false))),
		("true", "3", Some(("null", false))),
		("true", "01", Some(("null", false))),
		("true", "-1", Some(("null", false))),
		("true", "4294967295", Some(("null", false))),
		("true", "length", Some(("null", false))),
		("true", "a", Some(("null", false))),
		("true", "b", Some(("null", false))),
		("true", "t", Some(("null", false))),
		("true", "f", Some(("null", false))),
		("true", "o", Some(("null", false))),
		("true", "", Some(("null", false))),
		("true", "__proto__", Some(("false", true))),
		("true", "constructor", Some(("function Boolean() { [native code] }", true))),
		("true", "toString", Some(("function toString() { [native code] }", true))),
		(
			"true",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("true", "trimLeft", Some(("null", false))),
		("true", "trimRight", Some(("null", false))),
		("true", "toFixed", Some(("null", false))),
		("true", "map", Some(("null", false))),
		("true", "isWellFormed", Some(("null", false))),
		("true", "foo", Some(("null", false))),
		("1.5", "0", Some(("null", false))),
		("1.5", "1", Some(("null", false))),
		("1.5", "2", Some(("null", false))),
		("1.5", "3", Some(("null", false))),
		("1.5", "01", Some(("null", false))),
		("1.5", "-1", Some(("null", false))),
		("1.5", "4294967295", Some(("null", false))),
		("1.5", "length", Some(("null", false))),
		("1.5", "a", Some(("null", false))),
		("1.5", "b", Some(("null", false))),
		("1.5", "t", Some(("null", false))),
		("1.5", "f", Some(("null", false))),
		("1.5", "o", Some(("null", false))),
		("1.5", "", Some(("null", false))),
		("1.5", "__proto__", Some(("0", true))),
		("1.5", "constructor", Some(("function Number() { [native code] }", true))),
		("1.5", "toString", Some(("function toString() { [native code] }", true))),
		(
			"1.5",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("1.5", "trimLeft", Some(("null", false))),
		("1.5", "trimRight", Some(("null", false))),
		("1.5", "toFixed", Some(("function toFixed() { [native code] }", true))),
		("1.5", "map", Some(("null", false))),
		("1.5", "isWellFormed", Some(("null", false))),
		("1.5", "foo", Some(("null", false))),
		("\"abc\"", "0", Some(("a", true))),
		("\"abc\"", "1", Some(("b", true))),
		("\"abc\"", "2", Some(("c", true))),
		("\"abc\"", "3", Some(("null", false))),
		("\"abc\"", "01", Some(("null", false))),
		("\"abc\"", "-1", Some(("null", false))),
		("\"abc\"", "4294967295", Some(("null", false))),
		("\"abc\"", "length", Some(("3", true))),
		("\"abc\"", "a", Some(("null", false))),
		("\"abc\"", "b", Some(("null", false))),
		("\"abc\"", "t", Some(("null", false))),
		("\"abc\"", "f", Some(("null", false))),
		("\"abc\"", "o", Some(("null", false))),
		("\"abc\"", "", Some(("null", false))),
		("\"abc\"", "__proto__", Some(("\"\"", true))),
		("\"abc\"", "constructor", Some(("function String() { [native code] }", true))),
		("\"abc\"", "toString", Some(("function toString() { [native code] }", true))),
		(
			"\"abc\"",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("\"abc\"", "trimLeft", Some(("function trimStart() { [native code] }", true))),
		("\"abc\"", "trimRight", Some(("function trimEnd() { [native code] }", true))),
		("\"abc\"", "toFixed", Some(("null", false))),
		("\"abc\"", "map", Some(("null", false))),
		(
			"\"abc\"",
			"isWellFormed",
			Some(("function isWellFormed() { [native code] }", true)),
		),
		("\"abc\"", "foo", Some(("null", false))),
		("\"a😀\"", "0", Some(("a", true))),
		("\"a😀\"", "3", Some(("null", false))),
		("\"a😀\"", "01", Some(("null", false))),
		("\"a😀\"", "-1", Some(("null", false))),
		("\"a😀\"", "4294967295", Some(("null", false))),
		("\"a😀\"", "length", Some(("3", true))),
		("\"a😀\"", "a", Some(("null", false))),
		("\"a😀\"", "b", Some(("null", false))),
		("\"a😀\"", "t", Some(("null", false))),
		("\"a😀\"", "f", Some(("null", false))),
		("\"a😀\"", "o", Some(("null", false))),
		("\"a😀\"", "", Some(("null", false))),
		("\"a😀\"", "__proto__", Some(("\"\"", true))),
		("\"a😀\"", "constructor", Some(("function String() { [native code] }", true))),
		("\"a😀\"", "toString", Some(("function toString() { [native code] }", true))),
		(
			"\"a😀\"",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("\"a😀\"", "trimLeft", Some(("function trimStart() { [native code] }", true))),
		("\"a😀\"", "trimRight", Some(("function trimEnd() { [native code] }", true))),
		("\"a😀\"", "toFixed", Some(("null", false))),
		("\"a😀\"", "map", Some(("null", false))),
		(
			"\"a😀\"",
			"isWellFormed",
			Some(("function isWellFormed() { [native code] }", true)),
		),
		("\"a😀\"", "foo", Some(("null", false))),
		("[]", "0", Some(("null", false))),
		("[]", "1", Some(("null", false))),
		("[]", "2", Some(("null", false))),
		("[]", "3", Some(("null", false))),
		("[]", "01", Some(("null", false))),
		("[]", "-1", Some(("null", false))),
		("[]", "4294967295", Some(("null", false))),
		("[]", "length", Some(("0", false))),
		("[]", "a", Some(("null", false))),
		("[]", "b", Some(("null", false))),
		("[]", "t", Some(("null", false))),
		("[]", "f", Some(("null", false))),
		("[]", "o", Some(("null", false))),
		("[]", "", Some(("null", false))),
		("[]", "__proto__", Some(("[]", true))),
		("[]", "constructor", Some(("function Array() { [native code] }", true))),
		("[]", "toString", Some(("function toString() { [native code] }", true))),
		(
			"[]",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("[]", "trimLeft", Some(("null", false))),
		("[]", "trimRight", Some(("null", false))),
		("[]", "toFixed", Some(("null", false))),
		("[]", "map", Some(("function map() { [native code] }", true))),
		("[]", "isWellFormed", Some(("null", false))),
		("[]", "foo", Some(("null", false))),
		("[10,\"x\",[1]]", "0", Some(("10", true))),
		("[10,\"x\",[1]]", "1", Some(("x", true))),
		("[10,\"x\",[1]]", "2", Some(("[1]", true))),
		("[10,\"x\",[1]]", "3", Some(("null", false))),
		("[10,\"x\",[1]]", "01", Some(("null", false))),
		("[10,\"x\",[1]]", "-1", Some(("null", false))),
		("[10,\"x\",[1]]", "4294967295", Some(("null", false))),
		("[10,\"x\",[1]]", "length", Some(("3", true))),
		("[10,\"x\",[1]]", "a", Some(("null", false))),
		("[10,\"x\",[1]]", "b", Some(("null", false))),
		("[10,\"x\",[1]]", "t", Some(("null", false))),
		("[10,\"x\",[1]]", "f", Some(("null", false))),
		("[10,\"x\",[1]]", "o", Some(("null", false))),
		("[10,\"x\",[1]]", "", Some(("null", false))),
		("[10,\"x\",[1]]", "__proto__", Some(("[]", true))),
		(
			"[10,\"x\",[1]]",
			"constructor",
			Some(("function Array() { [native code] }", true)),
		),
		(
			"[10,\"x\",[1]]",
			"toString",
			Some(("function toString() { [native code] }", true)),
		),
		(
			"[10,\"x\",[1]]",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("[10,\"x\",[1]]", "trimLeft", Some(("null", false))),
		("[10,\"x\",[1]]", "trimRight", Some(("null", false))),
		("[10,\"x\",[1]]", "toFixed", Some(("null", false))),
		("[10,\"x\",[1]]", "map", Some(("function map() { [native code] }", true))),
		("[10,\"x\",[1]]", "isWellFormed", Some(("null", false))),
		("[10,\"x\",[1]]", "foo", Some(("null", false))),
		("{}", "0", Some(("null", false))),
		("{}", "1", Some(("null", false))),
		("{}", "2", Some(("null", false))),
		("{}", "3", Some(("null", false))),
		("{}", "01", Some(("null", false))),
		("{}", "-1", Some(("null", false))),
		("{}", "4294967295", Some(("null", false))),
		("{}", "length", Some(("null", false))),
		("{}", "a", Some(("null", false))),
		("{}", "b", Some(("null", false))),
		("{}", "t", Some(("null", false))),
		("{}", "f", Some(("null", false))),
		("{}", "o", Some(("null", false))),
		("{}", "", Some(("null", false))),
		("{}", "__proto__", Some(("{}", true))),
		("{}", "constructor", Some(("function Object() { [native code] }", true))),
		("{}", "toString", Some(("function toString() { [native code] }", true))),
		(
			"{}",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("{}", "trimLeft", Some(("null", false))),
		("{}", "trimRight", Some(("null", false))),
		("{}", "toFixed", Some(("null", false))),
		("{}", "map", Some(("null", false))),
		("{}", "isWellFormed", Some(("null", false))),
		("{}", "foo", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "0", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "1", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "2", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "3", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "01", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "-1", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "4294967295", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "length", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "a", Some(("3", true))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "b", Some(("[2]", true))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "t", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "f", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "o", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "__proto__", Some(("{}", true))),
		(
			"{\"a\":1,\"b\":[2],\"a\":3}",
			"constructor",
			Some(("function Object() { [native code] }", true)),
		),
		(
			"{\"a\":1,\"b\":[2],\"a\":3}",
			"toString",
			Some(("function toString() { [native code] }", true)),
		),
		(
			"{\"a\":1,\"b\":[2],\"a\":3}",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("{\"a\":1,\"b\":[2],\"a\":3}", "trimLeft", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "trimRight", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "toFixed", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "map", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "isWellFormed", Some(("null", false))),
		("{\"a\":1,\"b\":[2],\"a\":3}", "foo", Some(("null", false))),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"0",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"1",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"2",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"3",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"01",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"-1",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"4294967295",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"length",
			Some(("", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"a",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"b",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"t",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"f",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"o",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"__proto__",
			Some(("5", true)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"constructor",
			Some(("c", true)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"toString",
			Some(("function toString() { [native code] }", true)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"trimLeft",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"trimRight",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"toFixed",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"map",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"isWellFormed",
			Some(("null", false)),
		),
		(
			"{\"__proto__\":5,\"constructor\":\"c\",\"length\":\"\"}",
			"foo",
			Some(("null", false)),
		),
		("{\"0\":\"zero\",\"01\":\"one\"}", "0", Some(("zero", true))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "1", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "2", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "3", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "01", Some(("one", true))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "-1", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "4294967295", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "length", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "a", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "b", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "t", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "f", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "o", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "__proto__", Some(("{}", true))),
		(
			"{\"0\":\"zero\",\"01\":\"one\"}",
			"constructor",
			Some(("function Object() { [native code] }", true)),
		),
		(
			"{\"0\":\"zero\",\"01\":\"one\"}",
			"toString",
			Some(("function toString() { [native code] }", true)),
		),
		(
			"{\"0\":\"zero\",\"01\":\"one\"}",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("{\"0\":\"zero\",\"01\":\"one\"}", "trimLeft", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "trimRight", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "toFixed", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "map", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "isWellFormed", Some(("null", false))),
		("{\"0\":\"zero\",\"01\":\"one\"}", "foo", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "0", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "1", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "2", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "3", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "01", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "-1", Some(("null", false))),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"4294967295",
			Some(("null", false)),
		),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "length", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "a", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "b", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "t", Some(("true", true))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "f", Some(("false", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "o", Some(("{\"x\":[1]}", true))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "__proto__", Some(("{}", true))),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"constructor",
			Some(("function Object() { [native code] }", true)),
		),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"toString",
			Some(("function toString() { [native code] }", true)),
		),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"hasOwnProperty",
			Some(("function hasOwnProperty() { [native code] }", true)),
		),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "trimLeft", Some(("null", false))),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"trimRight",
			Some(("null", false)),
		),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "toFixed", Some(("null", false))),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "map", Some(("null", false))),
		(
			"{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}",
			"isWellFormed",
			Some(("null", false)),
		),
		("{\"t\":true,\"f\":false,\"o\":{\"x\":[1]}}", "foo", Some(("null", false))),
	];

	/// `JSON.stringify` after strict-mode `value[key] = v` on `JSON.parse(text)`
	/// (`None` value = `undefined`), or `None` for a thrown error (Node 26).
	const SET: &[(&str, &str, Option<&str>, Option<&str>)] = &[
		("null", "0", None, None),
		("null", "0", Some("x"), None),
		("null", "1", None, None),
		("null", "1", Some("x"), None),
		("null", "3", None, None),
		("null", "3", Some("x"), None),
		("null", "01", None, None),
		("null", "01", Some("x"), None),
		("null", "-1", None, None),
		("null", "-1", Some("x"), None),
		("null", "1.5", None, None),
		("null", "1.5", Some("x"), None),
		("null", "4294967295", None, None),
		("null", "4294967295", Some("x"), None),
		("null", "length", None, None),
		("null", "length", Some("x"), None),
		("null", "__proto__", None, None),
		("null", "__proto__", Some("x"), None),
		("null", "a", None, None),
		("null", "a", Some("x"), None),
		("null", "b", None, None),
		("null", "b", Some("x"), None),
		("null", "2", None, None),
		("null", "2", Some("x"), None),
		("null", "", None, None),
		("null", "", Some("x"), None),
		("true", "0", None, None),
		("true", "0", Some("x"), None),
		("true", "1", None, None),
		("true", "1", Some("x"), None),
		("true", "3", None, None),
		("true", "3", Some("x"), None),
		("true", "01", None, None),
		("true", "01", Some("x"), None),
		("true", "-1", None, None),
		("true", "-1", Some("x"), None),
		("true", "1.5", None, None),
		("true", "1.5", Some("x"), None),
		("true", "4294967295", None, None),
		("true", "4294967295", Some("x"), None),
		("true", "length", None, None),
		("true", "length", Some("x"), None),
		("true", "__proto__", None, Some("true")),
		("true", "__proto__", Some("x"), Some("true")),
		("true", "a", None, None),
		("true", "a", Some("x"), None),
		("true", "b", None, None),
		("true", "b", Some("x"), None),
		("true", "2", None, None),
		("true", "2", Some("x"), None),
		("true", "", None, None),
		("true", "", Some("x"), None),
		("1", "0", None, None),
		("1", "0", Some("x"), None),
		("1", "1", None, None),
		("1", "1", Some("x"), None),
		("1", "3", None, None),
		("1", "3", Some("x"), None),
		("1", "01", None, None),
		("1", "01", Some("x"), None),
		("1", "-1", None, None),
		("1", "-1", Some("x"), None),
		("1", "1.5", None, None),
		("1", "1.5", Some("x"), None),
		("1", "4294967295", None, None),
		("1", "4294967295", Some("x"), None),
		("1", "length", None, None),
		("1", "length", Some("x"), None),
		("1", "__proto__", None, Some("1")),
		("1", "__proto__", Some("x"), Some("1")),
		("1", "a", None, None),
		("1", "a", Some("x"), None),
		("1", "b", None, None),
		("1", "b", Some("x"), None),
		("1", "2", None, None),
		("1", "2", Some("x"), None),
		("1", "", None, None),
		("1", "", Some("x"), None),
		("\"s\"", "0", None, None),
		("\"s\"", "0", Some("x"), None),
		("\"s\"", "1", None, None),
		("\"s\"", "1", Some("x"), None),
		("\"s\"", "3", None, None),
		("\"s\"", "3", Some("x"), None),
		("\"s\"", "01", None, None),
		("\"s\"", "01", Some("x"), None),
		("\"s\"", "-1", None, None),
		("\"s\"", "-1", Some("x"), None),
		("\"s\"", "1.5", None, None),
		("\"s\"", "1.5", Some("x"), None),
		("\"s\"", "4294967295", None, None),
		("\"s\"", "4294967295", Some("x"), None),
		("\"s\"", "length", None, None),
		("\"s\"", "length", Some("x"), None),
		("\"s\"", "__proto__", None, Some("\"s\"")),
		("\"s\"", "__proto__", Some("x"), Some("\"s\"")),
		("\"s\"", "a", None, None),
		("\"s\"", "a", Some("x"), None),
		("\"s\"", "b", None, None),
		("\"s\"", "b", Some("x"), None),
		("\"s\"", "2", None, None),
		("\"s\"", "2", Some("x"), None),
		("\"s\"", "", None, None),
		("\"s\"", "", Some("x"), None),
		("[]", "0", None, Some("[null]")),
		("[]", "0", Some("x"), Some("[\"x\"]")),
		("[]", "1", None, Some("[null,null]")),
		("[]", "1", Some("x"), Some("[null,\"x\"]")),
		("[]", "3", None, Some("[null,null,null,null]")),
		("[]", "3", Some("x"), Some("[null,null,null,\"x\"]")),
		("[]", "01", None, Some("[]")),
		("[]", "01", Some("x"), Some("[]")),
		("[]", "-1", None, Some("[]")),
		("[]", "-1", Some("x"), Some("[]")),
		("[]", "1.5", None, Some("[]")),
		("[]", "1.5", Some("x"), Some("[]")),
		("[]", "4294967295", None, Some("[]")),
		("[]", "4294967295", Some("x"), Some("[]")),
		("[]", "length", None, None),
		("[]", "length", Some("x"), None),
		("[]", "__proto__", None, Some("[]")),
		("[]", "__proto__", Some("x"), Some("[]")),
		("[]", "a", None, Some("[]")),
		("[]", "a", Some("x"), Some("[]")),
		("[]", "b", None, Some("[]")),
		("[]", "b", Some("x"), Some("[]")),
		("[]", "2", None, Some("[null,null,null]")),
		("[]", "2", Some("x"), Some("[null,null,\"x\"]")),
		("[]", "", None, Some("[]")),
		("[]", "", Some("x"), Some("[]")),
		("[1,2]", "0", None, Some("[null,2]")),
		("[1,2]", "0", Some("x"), Some("[\"x\",2]")),
		("[1,2]", "1", None, Some("[1,null]")),
		("[1,2]", "1", Some("x"), Some("[1,\"x\"]")),
		("[1,2]", "3", None, Some("[1,2,null,null]")),
		("[1,2]", "3", Some("x"), Some("[1,2,null,\"x\"]")),
		("[1,2]", "01", None, Some("[1,2]")),
		("[1,2]", "01", Some("x"), Some("[1,2]")),
		("[1,2]", "-1", None, Some("[1,2]")),
		("[1,2]", "-1", Some("x"), Some("[1,2]")),
		("[1,2]", "1.5", None, Some("[1,2]")),
		("[1,2]", "1.5", Some("x"), Some("[1,2]")),
		("[1,2]", "4294967295", None, Some("[1,2]")),
		("[1,2]", "4294967295", Some("x"), Some("[1,2]")),
		("[1,2]", "length", None, None),
		("[1,2]", "length", Some("x"), None),
		("[1,2]", "__proto__", None, Some("[1,2]")),
		("[1,2]", "__proto__", Some("x"), Some("[1,2]")),
		("[1,2]", "a", None, Some("[1,2]")),
		("[1,2]", "a", Some("x"), Some("[1,2]")),
		("[1,2]", "b", None, Some("[1,2]")),
		("[1,2]", "b", Some("x"), Some("[1,2]")),
		("[1,2]", "2", None, Some("[1,2,null]")),
		("[1,2]", "2", Some("x"), Some("[1,2,\"x\"]")),
		("[1,2]", "", None, Some("[1,2]")),
		("[1,2]", "", Some("x"), Some("[1,2]")),
		("{\"a\":1}", "0", None, Some("{\"a\":1}")),
		("{\"a\":1}", "0", Some("x"), Some("{\"0\":\"x\",\"a\":1}")),
		("{\"a\":1}", "1", None, Some("{\"a\":1}")),
		("{\"a\":1}", "1", Some("x"), Some("{\"1\":\"x\",\"a\":1}")),
		("{\"a\":1}", "3", None, Some("{\"a\":1}")),
		("{\"a\":1}", "3", Some("x"), Some("{\"3\":\"x\",\"a\":1}")),
		("{\"a\":1}", "01", None, Some("{\"a\":1}")),
		("{\"a\":1}", "01", Some("x"), Some("{\"a\":1,\"01\":\"x\"}")),
		("{\"a\":1}", "-1", None, Some("{\"a\":1}")),
		("{\"a\":1}", "-1", Some("x"), Some("{\"a\":1,\"-1\":\"x\"}")),
		("{\"a\":1}", "1.5", None, Some("{\"a\":1}")),
		("{\"a\":1}", "1.5", Some("x"), Some("{\"a\":1,\"1.5\":\"x\"}")),
		("{\"a\":1}", "4294967295", None, Some("{\"a\":1}")),
		("{\"a\":1}", "4294967295", Some("x"), Some("{\"a\":1,\"4294967295\":\"x\"}")),
		("{\"a\":1}", "length", None, Some("{\"a\":1}")),
		("{\"a\":1}", "length", Some("x"), Some("{\"a\":1,\"length\":\"x\"}")),
		("{\"a\":1}", "__proto__", None, Some("{\"a\":1}")),
		("{\"a\":1}", "__proto__", Some("x"), Some("{\"a\":1}")),
		("{\"a\":1}", "a", None, Some("{}")),
		("{\"a\":1}", "a", Some("x"), Some("{\"a\":\"x\"}")),
		("{\"a\":1}", "b", None, Some("{\"a\":1}")),
		("{\"a\":1}", "b", Some("x"), Some("{\"a\":1,\"b\":\"x\"}")),
		("{\"a\":1}", "2", None, Some("{\"a\":1}")),
		("{\"a\":1}", "2", Some("x"), Some("{\"2\":\"x\",\"a\":1}")),
		("{\"a\":1}", "", None, Some("{\"a\":1}")),
		("{\"a\":1}", "", Some("x"), Some("{\"a\":1,\"\":\"x\"}")),
		("{\"b\":1,\"a\":2}", "0", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "0", Some("x"), Some("{\"0\":\"x\",\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "1", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "1", Some("x"), Some("{\"1\":\"x\",\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "3", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "3", Some("x"), Some("{\"3\":\"x\",\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "01", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "01", Some("x"), Some("{\"b\":1,\"a\":2,\"01\":\"x\"}")),
		("{\"b\":1,\"a\":2}", "-1", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "-1", Some("x"), Some("{\"b\":1,\"a\":2,\"-1\":\"x\"}")),
		("{\"b\":1,\"a\":2}", "1.5", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "1.5", Some("x"), Some("{\"b\":1,\"a\":2,\"1.5\":\"x\"}")),
		("{\"b\":1,\"a\":2}", "4294967295", None, Some("{\"b\":1,\"a\":2}")),
		(
			"{\"b\":1,\"a\":2}",
			"4294967295",
			Some("x"),
			Some("{\"b\":1,\"a\":2,\"4294967295\":\"x\"}"),
		),
		("{\"b\":1,\"a\":2}", "length", None, Some("{\"b\":1,\"a\":2}")),
		(
			"{\"b\":1,\"a\":2}",
			"length",
			Some("x"),
			Some("{\"b\":1,\"a\":2,\"length\":\"x\"}"),
		),
		("{\"b\":1,\"a\":2}", "__proto__", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "__proto__", Some("x"), Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "a", None, Some("{\"b\":1}")),
		("{\"b\":1,\"a\":2}", "a", Some("x"), Some("{\"b\":1,\"a\":\"x\"}")),
		("{\"b\":1,\"a\":2}", "b", None, Some("{\"a\":2}")),
		("{\"b\":1,\"a\":2}", "b", Some("x"), Some("{\"b\":\"x\",\"a\":2}")),
		("{\"b\":1,\"a\":2}", "2", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "2", Some("x"), Some("{\"2\":\"x\",\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "", None, Some("{\"b\":1,\"a\":2}")),
		("{\"b\":1,\"a\":2}", "", Some("x"), Some("{\"b\":1,\"a\":2,\"\":\"x\"}")),
		("{\"__proto__\":0}", "0", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "0", Some("x"), Some("{\"0\":\"x\",\"__proto__\":0}")),
		("{\"__proto__\":0}", "1", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "1", Some("x"), Some("{\"1\":\"x\",\"__proto__\":0}")),
		("{\"__proto__\":0}", "3", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "3", Some("x"), Some("{\"3\":\"x\",\"__proto__\":0}")),
		("{\"__proto__\":0}", "01", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "01", Some("x"), Some("{\"__proto__\":0,\"01\":\"x\"}")),
		("{\"__proto__\":0}", "-1", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "-1", Some("x"), Some("{\"__proto__\":0,\"-1\":\"x\"}")),
		("{\"__proto__\":0}", "1.5", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "1.5", Some("x"), Some("{\"__proto__\":0,\"1.5\":\"x\"}")),
		("{\"__proto__\":0}", "4294967295", None, Some("{\"__proto__\":0}")),
		(
			"{\"__proto__\":0}",
			"4294967295",
			Some("x"),
			Some("{\"__proto__\":0,\"4294967295\":\"x\"}"),
		),
		("{\"__proto__\":0}", "length", None, Some("{\"__proto__\":0}")),
		(
			"{\"__proto__\":0}",
			"length",
			Some("x"),
			Some("{\"__proto__\":0,\"length\":\"x\"}"),
		),
		("{\"__proto__\":0}", "__proto__", None, Some("{}")),
		("{\"__proto__\":0}", "__proto__", Some("x"), Some("{\"__proto__\":\"x\"}")),
		("{\"__proto__\":0}", "a", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "a", Some("x"), Some("{\"__proto__\":0,\"a\":\"x\"}")),
		("{\"__proto__\":0}", "b", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "b", Some("x"), Some("{\"__proto__\":0,\"b\":\"x\"}")),
		("{\"__proto__\":0}", "2", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "2", Some("x"), Some("{\"2\":\"x\",\"__proto__\":0}")),
		("{\"__proto__\":0}", "", None, Some("{\"__proto__\":0}")),
		("{\"__proto__\":0}", "", Some("x"), Some("{\"__proto__\":0,\"\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "0", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "0", Some("x"), Some("{\"0\":\"x\",\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "1", None, Some("{\"a\":2}")),
		("{\"1\":1,\"a\":2}", "1", Some("x"), Some("{\"1\":\"x\",\"a\":2}")),
		("{\"1\":1,\"a\":2}", "3", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "3", Some("x"), Some("{\"1\":1,\"3\":\"x\",\"a\":2}")),
		("{\"1\":1,\"a\":2}", "01", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "01", Some("x"), Some("{\"1\":1,\"a\":2,\"01\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "-1", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "-1", Some("x"), Some("{\"1\":1,\"a\":2,\"-1\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "1.5", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "1.5", Some("x"), Some("{\"1\":1,\"a\":2,\"1.5\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "4294967295", None, Some("{\"1\":1,\"a\":2}")),
		(
			"{\"1\":1,\"a\":2}",
			"4294967295",
			Some("x"),
			Some("{\"1\":1,\"a\":2,\"4294967295\":\"x\"}"),
		),
		("{\"1\":1,\"a\":2}", "length", None, Some("{\"1\":1,\"a\":2}")),
		(
			"{\"1\":1,\"a\":2}",
			"length",
			Some("x"),
			Some("{\"1\":1,\"a\":2,\"length\":\"x\"}"),
		),
		("{\"1\":1,\"a\":2}", "__proto__", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "__proto__", Some("x"), Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "a", None, Some("{\"1\":1}")),
		("{\"1\":1,\"a\":2}", "a", Some("x"), Some("{\"1\":1,\"a\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "b", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "b", Some("x"), Some("{\"1\":1,\"a\":2,\"b\":\"x\"}")),
		("{\"1\":1,\"a\":2}", "2", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "2", Some("x"), Some("{\"1\":1,\"2\":\"x\",\"a\":2}")),
		("{\"1\":1,\"a\":2}", "", None, Some("{\"1\":1,\"a\":2}")),
		("{\"1\":1,\"a\":2}", "", Some("x"), Some("{\"1\":1,\"a\":2,\"\":\"x\"}")),
		("[]", "length", Some(""), Some("[]")),
		("[]", "length", Some("3"), Some("[null,null,null]")),
		("[]", "length", Some("0"), Some("[]")),
		("[]", "length", Some("1.5"), None),
		("[]", "length", Some("-1"), None),
		("[]", "length", Some("4294967296"), None),
		("[]", "length", Some(" 2 "), Some("[null,null]")),
		(
			"[]",
			"length",
			Some("1e1"),
			Some("[null,null,null,null,null,null,null,null,null,null]"),
		),
		("[1,2]", "length", Some(""), Some("[]")),
		("[1,2]", "length", Some("3"), Some("[1,2,null]")),
		("[1,2]", "length", Some("0"), Some("[]")),
		("[1,2]", "length", Some("1.5"), None),
		("[1,2]", "length", Some("-1"), None),
		("[1,2]", "length", Some("4294967296"), None),
		("[1,2]", "length", Some(" 2 "), Some("[1,2]")),
		(
			"[1,2]",
			"length",
			Some("1e1"),
			Some("[1,2,null,null,null,null,null,null,null,null]"),
		),
	];

	/// `JSON.stringify(strings)` (Node 26).
	const PUSH_ARRAY: &[(&[&str], &str)] = &[
		(&[], "[]"),
		(&["a", "b"], "[\"a\",\"b\"]"),
		(&["", "\"\\\n\t\u{1}\u{7f}"], "[\"\",\"\\\"\\\\\\n\\t\\u0001\u{7f}\"]"),
		(&["😀", "é", "\u{2028}"], "[\"😀\",\"é\",\"\u{2028}\"]"),
		(&["::", "a::b"], "[\"::\",\"a::b\"]"),
	];

	/// `JSON.stringify` of `{}` after `o[key] = value` for each pair (Node 26).
	const PUSH_OBJECT: &[(&[&str], &str)] = &[
		(&[], "{}"),
		(&["a", "1"], "{\"a\":\"1\"}"),
		(
			&["b", "1", "a", "2", "1", "x", "0", "y"],
			"{\"0\":\"y\",\"1\":\"x\",\"b\":\"1\",\"a\":\"2\"}",
		),
		(&["a", "1", "b", "2", "a", "3"], "{\"a\":\"3\",\"b\":\"2\"}"),
		(&["__proto__", "x", "k", "v"], "{\"k\":\"v\"}"),
		(
			&["4294967295", "a", "4294967294", "b", "01", "c"],
			"{\"4294967294\":\"b\",\"4294967295\":\"a\",\"01\":\"c\"}",
		),
		(&["\"", "\\"], "{\"\\\"\":\"\\\\\"}"),
		(
			&[
				"k0", "0", "k1", "1", "k2", "2", "k3", "3", "k4", "4", "k5", "5", "k6",
				"6", "k7", "7", "k8", "8", "k9", "9", "k10", "10", "k11", "11", "k12",
				"12", "k13", "13", "k14", "14", "k15", "15", "k16", "16", "k0", "17", "k1",
				"18", "k2", "19",
			],
			"{\"k0\":\"17\",\"k1\":\"18\",\"k2\":\"19\",\"k3\":\"3\",\"k4\":\"4\",\"k5\":\"5\",\"k6\":\"6\",\"k7\":\"7\",\"k8\":\"8\",\"k9\":\"9\",\"k10\":\"10\",\"k11\":\"11\",\"k12\":\"12\",\"k13\":\"13\",\"k14\":\"14\",\"k15\":\"15\",\"k16\":\"16\"}",
		),
	];

	/// Every string of up to 3 [`SYNTAX`] characters that `JSON.parse`
	/// accepts, with `JSON.stringify` of the result (Node 26); all 6175
	/// others throw a `SyntaxError`.
	const SHORT_ACCEPTED: &[(&str, &str)] = &[
		("0", "0"),
		("1", "1"),
		("0 ", "0"),
		("0\t", "0"),
		("10", "10"),
		("11", "11"),
		("1 ", "1"),
		("1\t", "1"),
		("-0", "0"),
		("-1", "-1"),
		("[]", "[]"),
		("{}", "{}"),
		("\"\"", "\"\""),
		(" 0", "0"),
		(" 1", "1"),
		("\t0", "0"),
		("\t1", "1"),
		("0.0", "0"),
		("0.1", "0.1"),
		("0e0", "0"),
		("0e1", "0"),
		("0  ", "0"),
		("0 \t", "0"),
		("0\t ", "0"),
		("0\t\t", "0"),
		("100", "100"),
		("101", "101"),
		("10 ", "10"),
		("10\t", "10"),
		("110", "110"),
		("111", "111"),
		("11 ", "11"),
		("11\t", "11"),
		("1.0", "1"),
		("1.1", "1.1"),
		("1e0", "1"),
		("1e1", "10"),
		("1  ", "1"),
		("1 \t", "1"),
		("1\t ", "1"),
		("1\t\t", "1"),
		("-0 ", "0"),
		("-0\t", "0"),
		("-10", "-10"),
		("-11", "-11"),
		("-1 ", "-1"),
		("-1\t", "-1"),
		("[0]", "[0]"),
		("[1]", "[1]"),
		("[] ", "[]"),
		("[]\t", "[]"),
		("[ ]", "[]"),
		("[\t]", "[]"),
		("{} ", "{}"),
		("{}\t", "{}"),
		("{ }", "{}"),
		("{\t}", "{}"),
		("\"0\"", "\"0\""),
		("\"1\"", "\"1\""),
		("\"-\"", "\"-\""),
		("\"+\"", "\"+\""),
		("\".\"", "\".\""),
		("\"e\"", "\"e\""),
		("\"[\"", "\"[\""),
		("\"]\"", "\"]\""),
		("\"{\"", "\"{\""),
		("\"}\"", "\"}\""),
		("\",\"", "\",\""),
		("\":\"", "\":\""),
		("\"\" ", "\"\""),
		("\"\"\t", "\"\""),
		("\"u\"", "\"u\""),
		("\"n\"", "\"n\""),
		("\" \"", "\" \""),
		(" 0 ", "0"),
		(" 0\t", "0"),
		(" 10", "10"),
		(" 11", "11"),
		(" 1 ", "1"),
		(" 1\t", "1"),
		(" -0", "0"),
		(" -1", "-1"),
		(" []", "[]"),
		(" {}", "{}"),
		(" \"\"", "\"\""),
		("  0", "0"),
		("  1", "1"),
		(" \t0", "0"),
		(" \t1", "1"),
		("\t0 ", "0"),
		("\t0\t", "0"),
		("\t10", "10"),
		("\t11", "11"),
		("\t1 ", "1"),
		("\t1\t", "1"),
		("\t-0", "0"),
		("\t-1", "-1"),
		("\t[]", "[]"),
		("\t{}", "{}"),
		("\t\"\"", "\"\""),
		("\t 0", "0"),
		("\t 1", "1"),
		("\t\t0", "0"),
		("\t\t1", "1"),
	];

	/// `(text, key, Some((shown, truthy)) or None for a TypeError)`
	type GetCase = (&'static str, &'static str, Option<(&'static str, bool)>);

	/// Seeded xorshift64 generator; a fixed seed keeps failures reproducible.
	struct Rng(u64);

	impl Rng {
		fn new() -> Self {
			Self(0x9E37_79B9_7F4A_7C15)
		}

		fn next(&mut self) -> u64 {
			self.0 ^= self.0 << 13;
			self.0 ^= self.0 >> 7;
			self.0 ^= self.0 << 17;
			self.0
		}

		fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
			items[self.below(items.len())]
		}

		fn json(&mut self, depth: usize) -> String {
			const WS: &[&str] = &["", "", "", " ", "\n", "\t", "\r\n"];
			const NUMS: &[&str] = &[
				"0",
				"-0",
				"1",
				"-1",
				"1.0",
				"1.50",
				"1e2",
				"1E+2",
				"1e-7",
				"1e21",
				"1e400",
				"123456789012345",
				"1234567890123456",
				"123456789012345678901",
				"5e-324",
			];
			const KEYS: &[&str] = &[
				"a",
				"b",
				"0",
				"1",
				"10",
				"01",
				"-1",
				"4294967294",
				"4294967295",
				"__proto__",
				"toString",
				"length",
				"",
				"é",
				"😀",
			];
			const PIECES: &[&str] = &[
				"a",
				"\\\"",
				"\\\\",
				"\\/",
				"\\n",
				"\\b",
				"\\u0000",
				"\\u001f",
				"\\ud83d\\ude00",
				"\\ud800",
				"\\udc00",
				"\\u2028",
				"😀",
				"é",
				"\u{2028}",
				"\u{7f}",
			];
			match self.below(10) {
				_ if depth > 3 => self.pick(&["null", "true", "1"]).to_owned(),
				0 => self.pick(&["null", "true", "false"]).to_owned(),
				1 | 2 => self.pick(NUMS).to_owned(),
				3 | 4 => {
					let pieces: String =
						(0..self.below(5)).map(|_| self.pick(PIECES)).collect();
					format!("\"{pieces}\"")
				}
				5..=7 => {
					let items: Vec<String> =
						(0..self.below(4)).map(|_| self.json(depth + 1)).collect();
					let sep = format!("{},{}", self.pick(WS), self.pick(WS));
					format!("[{}{}{}]", self.pick(WS), items.join(&sep), self.pick(WS))
				}
				_ => {
					let members: Vec<String> = (0..self.below(5))
						.map(|_| {
							let key = self.pick(KEYS);
							format!(
								"\"{key}\"{}:{}{}",
								self.pick(WS),
								self.pick(WS),
								self.json(depth + 1)
							)
						})
						.collect();
					format!("{{{}{}}}", self.pick(WS), members.join(","))
				}
			}
		}

		fn mutate(&mut self, text: &str) -> String {
			let chars: Vec<char> = text.chars().collect();
			let at = self.below(chars.len() + 1);
			let (head, tail): (String, String) =
				(chars[..at].iter().collect(), chars[at..].iter().collect());
			match self.below(3) {
				0 => format!("{head}{}", tail.chars().skip(1).collect::<String>()),
				1 => {
					let junk = self
						.pick(&[",", "]", "}", "\"", "0", "-", ".", "e", "\u{b}", "\\", "x"]);
					format!("{head}{junk}{tail}")
				}
				_ => head,
			}
		}

		fn below(&mut self, n: usize) -> usize {
			(self.next() >> 8) as usize % n
		}
	}

	fn json_of(item: &Item<'_>) -> JsString {
		let mut out = JsString::new();
		item.push_json(&mut out);
		out
	}

	fn stringify(text: &JsStr) -> Option<JsString> {
		Item::parse(text).map(|item| json_of(&item))
	}

	fn assert_limit(len: usize, fits: impl Fn(usize) -> bool, what: &str) {
		for limit in 0..=len + 1 {
			assert_eq!(fits(limit), limit >= len, "{what} with limit {limit} (len {len})");
		}
	}

	fn short_texts(max_len: usize) -> Vec<String> {
		let mut texts = vec![String::new()];
		let mut frontier = texts.clone();
		for _ in 0..max_len {
			frontier = frontier
				.iter()
				.flat_map(|text| JSON_SYNTAX.iter().map(move |c| format!("{text}{c}")))
				.collect();
			texts.extend(frontier.iter().cloned());
		}
		texts
	}

	fn quote_ref(units: &[u16]) -> Vec<u16> {
		let mut out = vec![u16::from(b'"')];
		let mut i = 0;
		while i < units.len() {
			let unit = units[i];
			let short = match unit {
				0x22 => Some('"'),
				0x5C => Some('\\'),
				0x08 => Some('b'),
				0x0C => Some('f'),
				0x0A => Some('n'),
				0x0D => Some('r'),
				0x09 => Some('t'),
				_ => None,
			};
			let paired = (0xD800..0xDC00).contains(&unit)
				&& units.get(i + 1).is_some_and(|low| (0xDC00..0xE000).contains(low));
			if let Some(c) = short {
				out.extend([u16::from(b'\\'), c as u16]);
			} else if paired {
				out.extend(&units[i..i + 2]);
				i += 1;
			} else if unit < 0x20 || (0xD800..0xE000).contains(&unit) {
				out.extend(format!("\\u{unit:04x}").encode_utf16());
			} else {
				out.push(unit);
			}
			i += 1;
		}
		out.push(u16::from(b'"'));
		out
	}

	#[test]
	fn stringify_matches_node() {
		for &(text, expected) in STRINGIFY {
			let text = JsStr::from_utf8(text);
			assert_eq!(stringify(&text), expected.map(JsString::from), "{text:?}");
		}
	}

	#[test]
	fn conversions_match_node() {
		for &(text, string, number) in CONVERT {
			let text = JsStr::from_utf8(text);
			let item = Item::parse(&text).expect("valid JSON");
			let mut out = JsString::new();
			let got = item.push_string(&mut out).map(|()| out);
			assert_eq!(got, string.map(JsString::from), "String({text:?})");
			let got = item.to_number().map(|x| {
				let mut out = JsString::new();
				push_number(&mut out, x);
				out
			});
			assert_eq!(got, number.map(JsString::from), "Number({text:?})");
		}
	}

	#[test]
	fn get_matches_node() {
		for &(text, key, expected) in GET {
			let (text, key) = (JsStr::from_utf8(text), JsStr::from_utf8(key));
			let item = Item::parse(&text).expect("valid JSON");
			let got = item.get(&key).map(|prop| {
				let mut out = JsString::new();
				prop.push_display(&mut out);
				(out, prop.is_truthy())
			});
			let expected = expected.map(|(shown, truthy)| (JsString::from(shown), truthy));
			assert_eq!(got, expected, "{text:?}[{key:?}]");
		}
		// a key with a lone surrogate names no method
		let mut key = JsString::from("map");
		key.push_unit(0xD800);
		let array = Item::parse(JsStr::lit("[]")).expect("valid JSON");
		assert!(matches!(array.get(&key), Some(Prop::Undefined)));
	}

	#[test]
	fn push_set_matches_node() {
		for &(text, key, value, expected) in SET {
			let (text, key) = (JsStr::from_utf8(text), JsStr::from_utf8(key));
			let value = value.map(JsStr::from_utf8);
			let item = Item::parse(&text).expect("valid JSON");
			let mut out = JsString::new();
			let got = item
				.push_set(&mut out, &key, value.as_deref(), usize::MAX)
				.map(|fits| fits.then_some(out).expect("unbounded"));
			assert_eq!(got, expected.map(JsString::from), "{text:?}[{key:?}] = {value:?}");
		}
	}

	#[test]
	fn push_array_and_object_match_node() {
		for &(items, expected) in PUSH_ARRAY {
			let items: Vec<_> = items.iter().map(|s| JsStr::from_utf8(s)).collect();
			let mut out = JsString::new();
			push_array(&mut out, items.iter().map(|s| &**s), usize::MAX)
				.expect("unbounded");
			assert_eq!(out, JsString::from(expected), "{items:?}");
		}
		for &(pairs, expected) in PUSH_OBJECT {
			let pairs: Vec<_> = pairs.iter().map(|s| JsStr::from_utf8(s)).collect();
			let mut out = JsString::new();
			let pairs_iter = pairs.chunks(2).map(|kv| (&*kv[0], &*kv[1]));
			push_object(&mut out, pairs_iter, usize::MAX).expect("unbounded");
			assert_eq!(out, JsString::from(expected), "{pairs:?}");
		}
	}

	#[test]
	fn stringify_is_idempotent() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let text = rng.json(0);
			let once =
				stringify(&JsStr::from_utf8(&text)).expect("generated JSON is valid");
			assert_eq!(stringify(&once).as_ref(), Some(&once), "{text:?}");
		}
	}

	#[test]
	fn array_views_agree() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let text = format!(
				"[{}]",
				(0..rng.below(5)).map(|_| rng.json(1)).collect::<Vec<_>>().join(",")
			);
			let text = JsStr::from_utf8(&text);
			let items = parse(&text).expect("generated array is valid");
			assert_eq!(count_array(&text), Some(items.len()), "{text:?}");
			let joined: Vec<JsString> = items.iter().map(json_of).collect();
			let mut rebuilt = JsString::from("[");
			for (i, item) in joined.iter().enumerate() {
				if i > 0 {
					rebuilt.push_str(",");
				}
				rebuilt.push_str(item);
			}
			rebuilt.push_str("]");
			assert_eq!(stringify(&text), Some(rebuilt), "{text:?}");
			let array = Item::parse(&text).expect("valid");
			for (i, json) in joined.iter().enumerate() {
				let key = JsString::from(i.to_string());
				let got = array.get(&key);
				assert!(
					matches!(&got, Some(Prop::Value(item)) if json_of(item) == *json),
					"{text:?}[{i}]"
				);
			}
			let past = JsString::from(items.len().to_string());
			assert!(matches!(array.get(&past), Some(Prop::Undefined)), "{text:?}");
			let len = array.get(JsStr::lit("length"));
			let expected = items.len() as f64;
			assert!(
				matches!(len, Some(Prop::Value(Item::Num(n))) if n == expected),
				"{text:?}"
			);
		}
	}

	#[test]
	fn corrupted_input_is_handled() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let valid = rng.json(0);
			let text = rng.mutate(&format!("[{valid}]"));
			let text = JsStr::from_utf8(&text);
			let item = Item::parse(&text);
			let is_array = matches!(item, Some(Item::Array(_)));
			assert_eq!(parse(&text).is_some(), is_array, "{text:?}");
			assert_eq!(count_array(&text).is_some(), is_array, "{text:?}");
			if let Some(item) = item {
				let once = json_of(&item);
				assert_eq!(stringify(&once).as_ref(), Some(&once), "{text:?}");
			}
		}
	}

	#[test]
	fn limits_are_exact() {
		let mut rng = Rng::new();
		let strings = ["a", "", "\"", "😀", "é", "힣", "::", "k1", "k2", "0", "5"];
		let mixed = JsStr::lit(r#"[1,null,"a::b",[2,"c"],{"k":"v"},true,"x"]"#);
		let mixed = parse(mixed).expect("valid");
		for _ in 0..ITERATIONS / 10 {
			let items: Vec<_> =
				(0..rng.below(6)).map(|_| JsStr::from_utf8(rng.pick(&strings))).collect();
			let items = || items.iter().map(|s| &**s);
			let mut full = JsString::new();
			push_array(&mut full, items(), usize::MAX).expect("unbounded");
			let fits = |limit| push_array(&mut JsString::new(), items(), limit).is_some();
			assert_limit(full.len(), fits, "push_array");

			let picked: Vec<&Item<'_>> =
				(0..rng.below(6)).map(|_| &mixed[rng.below(mixed.len())]).collect();
			let mut full = JsString::new();
			push_items(&mut full, picked.iter().copied(), usize::MAX).expect("unbounded");
			let fits = |limit| {
				push_items(&mut JsString::new(), picked.iter().copied(), limit).is_some()
			};
			assert_limit(full.len(), fits, "push_items");
			let keys = ["k1", "__proto__", "0", "5"];
			let values: Vec<_> = items().collect();
			let pairs = || keys.iter().map(|k| JsStr::lit(k)).zip(values.iter().copied());
			let mut full = JsString::new();
			push_object(&mut full, pairs(), usize::MAX).expect("unbounded");
			let fits = |limit| push_object(&mut JsString::new(), pairs(), limit).is_some();
			assert_limit(full.len(), fits, "push_object");
		}
		// `push_set` reports overflow as `Some(false)`
		let array = Item::parse(JsStr::lit("[1,2]")).expect("valid");
		let value = Some(JsStr::lit("x"));
		for key in ["3", "length"] {
			let key = JsStr::lit(key);
			let value =
				if key == JsStr::lit("length") { Some(JsStr::lit("5")) } else { value };
			let mut full = JsString::new();
			assert_eq!(array.push_set(&mut full, key, value, usize::MAX), Some(true));
			let fits = |limit| {
				array.push_set(&mut JsString::new(), key, value, limit).expect("no throw")
			};
			assert_limit(full.len(), fits, "push_set");
		}
		// far holes are rejected before allocating them
		let far =
			|key, value| array.push_set(&mut JsString::new(), JsStr::lit(key), value, 100);
		assert_eq!(far("4294967294", value), Some(false));
		assert_eq!(far("length", Some(JsStr::lit("4294967295"))), Some(false));
	}

	#[test]
	fn quoted_matches_reference() {
		const UNITS: &[u16] = &[
			0x61, 0x7A, 0x22, 0x5C, 0x2F, 0x08, 0x0C, 0x0A, 0x0D, 0x09, 0x00, 0x1F, 0x7F,
			0xE9, 0x2028, 0xD000, 0xD7A3, 0xD7FF, 0xE000, 0xFFFF, 0xD83D, 0xDE00, 0xD800,
			0xDC00,
		];
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let units: Vec<u16> = (0..rng.below(41))
				.map(
					|_| if rng.below(3) == 0 { UNITS[rng.below(UNITS.len())] } else { 0x61 },
				)
				.collect();
			let mut s = JsString::new();
			units.iter().for_each(|&unit| s.push_unit(unit));
			let mut out = JsString::new();
			JsonWriter::new(&mut out, usize::MAX).push_quoted(&s).expect("unbounded");
			let got: Vec<u16> = out.units().collect();
			assert_eq!(got, quote_ref(&units), "{s:?}");
			let fits = |limit| {
				JsonWriter::new(&mut JsString::new(), limit).push_quoted(&s).is_some()
			};
			assert_limit(out.len(), fits, "push_quoted");
		}
	}

	#[test]
	fn deep_nesting_is_stack_safe() {
		let arrays = format!("{}{}", "[".repeat(DEEP), "]".repeat(DEEP));
		let text = JsStr::from_utf8(&arrays);
		assert_eq!(stringify(&text).as_deref(), Some(&*text));
		assert_eq!(count_array(&text), Some(1));
		let item = Item::parse(&text).expect("valid");
		let mut out = JsString::new();
		assert_eq!(item.push_string(&mut out), Some(()));
		assert!(out.is_empty());
		assert!(matches!(item.get(JsStr::lit("0")), Some(Prop::Value(Item::Array(_)))));
		let objects = format!("{}1{}", "{\"a\":".repeat(DEEP), "}".repeat(DEEP));
		let text = JsStr::from_utf8(&objects);
		assert_eq!(stringify(&text).as_deref(), Some(&*text));
		let unbalanced = "[".repeat(DEEP);
		assert!(Item::parse(&JsStr::from_utf8(&unbalanced)).is_none());
		assert!(count_array(&JsStr::from_utf8(&unbalanced)).is_none());
	}

	#[test]
	fn short_syntax_matches_node() {
		let accepted: FxHashMap<&str, &str> = SHORT_ACCEPTED.iter().copied().collect();
		let texts = short_texts(SHORT_LEN);
		for text in &texts {
			let js = JsStr::from_utf8(text);
			let expected = accepted.get(text.as_str()).map(|&json| JsString::from(json));
			let is_array = expected.as_ref().is_some_and(|json| json.starts_with("["));
			assert_eq!(stringify(&js), expected, "{text:?}");
			assert_eq!(parse(&js).is_some(), is_array, "{text:?}");
			assert_eq!(count_array(&js).is_some(), is_array, "{text:?}");
		}
		let all: usize = (0..=SHORT_LEN as u32).map(|k| JSON_SYNTAX.len().pow(k)).sum();
		let found =
			texts.iter().filter(|text| accepted.contains_key(text.as_str())).count();
		let short =
			SHORT_ACCEPTED.iter().filter(|(text, _)| text.chars().count() <= SHORT_LEN);
		assert_eq!((texts.len(), found), (all, short.count()));
	}

	#[test]
	fn raw_parsers_agree_with_skip_val() {
		let mut rng = Rng::new();
		let mut texts = short_texts(SHORT_LEN);
		for _ in 0..ITERATIONS {
			let valid = rng.json(0);
			texts.push(rng.mutate(&valid));
			texts.push(valid);
		}
		texts.extend(
			["null", "{\"toString\":1}", "[{\"toString\":1}]", " [1, [2]] x"]
				.map(String::from),
		);
		for text in &texts {
			let js = JsStr::from_utf8(text);
			let mut skip = JsonParser { rest: &js };
			let end = skip.skip_val().map(|()| js.len() - skip.rest.len());
			let mut emit = JsonParser { rest: &js };
			let mut json = JsString::new();
			let emitted = emit.stringify(&mut json).map(|()| js.len() - emit.rest.len());
			assert_eq!(emitted, end, "stringify {text:?}");
			let mut convert = JsonParser { rest: &js };
			let mut string = JsString::new();
			let converted = convert.stringify_js(&mut string).map(|()| string);
			let Some(end) = end else {
				assert_eq!(converted, None, "stringify_js {text:?}");
				continue;
			};
			let item = Item::parse(&js[..end]).expect("skip_val accepted it");
			assert_eq!(json, json_of(&item), "stringify {text:?}");
			let mut expected = JsString::new();
			let expected = item.push_string(&mut expected).map(|()| expected);
			assert_eq!(converted, expected, "stringify_js {text:?}");
		}
	}
}
