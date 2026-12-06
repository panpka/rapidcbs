//! JavaScript JSON parsing, property access, and `JSON.stringify` normalization.

use std::borrow::Cow;
use std::collections::hash_map::Entry;

use super::{JsStr, JsString, push_number, to_boolean, to_number};
use rustc_hash::FxHashMap;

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
