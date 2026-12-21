#![no_main]

use std::fmt::Write as _;
use std::sync::Mutex;

use arbitrary::Arbitrary;
use harness::{Mode, Worker, context};
use libfuzzer_sys::fuzz_target;
use rcbs::{Budget, CompatFlags, JsStr, Options, VarWrites, render};

const MAX_SOURCE: usize = 64 << 10;

static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

fuzz_target!(|input: Input| {
	let (source, mode) = (input.source(), input.mode());
	if source.len() > MAX_SOURCE {
		return;
	}
	let options = Options {
		// bounds the work the original would do too
		budget: Budget { depth: 64, alloc: 64 << 10 },
		compat: CompatFlags::COMPAT,
		var_writes: mode.var_writes,
		deterministic: mode.deterministic,
		visualize: mode.visualize,
	};
	let js_source = JsStr::from_str(&source);
	let Ok(actual) = render(js_source, &options, &mut context()) else {
		return;
	};
	let mut worker = WORKER.lock().unwrap();
	let expected = match worker
		.get_or_insert_with(|| Worker::spawn().expect("spawn worker"))
		.render(&source, mode)
	{
		Ok(expected) => expected,
		// the original blew up; respawn and skip
		Err(e) if e.to_string() == "worker exited" => return drop(worker.take()),
		Err(e) => panic!("risuChatParser: {e}"),
	};
	if !actual.code_units().eq(expected.0.iter().copied()) {
		panic!(
			"{source:?} {mode:?}\n  rcbs: {:?}\n  risu: {:?}",
			actual,
			expected.to_string_lossy()
		);
	}
});

#[derive(Debug, Arbitrary)]
struct Input {
	mode: u8,
	pieces: Vec<Piece>,
}

impl Input {
	fn source(&self) -> String {
		let mut out = String::new();
		write_pieces(&mut out, &self.pieces);
		out
	}

	fn mode(&self) -> Mode {
		match self.mode % 4 {
			0 => Mode::default(),
			1 => Mode { var_writes: VarWrites::Apply, ..Mode::default() },
			2 => Mode { var_writes: VarWrites::Strip, ..Mode::default() },
			_ => Mode { var_writes: VarWrites::Strip, visualize: true, ..Mode::default() },
		}
	}
}

#[derive(Debug, Arbitrary)]
enum Piece {
	Fragment(vocab::Fragment),
	Text(String),
	Slot(vocab::Var),
	Each { keep: bool, items: Vec<Item>, var: vocab::Var, body: Vec<Piece> },
	Func { name: vocab::Func, body: Vec<Piece> },
	Call { name: vocab::Func, args: Vec<Vec<Piece>> },
	Calc { head: vocab::CalcHead, terms: Vec<Term> },
	When { head: WhenHead, conds: Vec<Cond>, body: BlockBody },
	Builtin { name: vocab::Builtin, mangle: Mangle, sep: vocab::ArgSep, args: Vec<Arg> },
	Block { head: BlockHead, body: BlockBody },
}

impl Piece {
	fn write(&self, out: &mut String) {
		match self {
			Self::Fragment(s) => out.push_str(s),
			Self::Text(s) => out.push_str(s),
			Self::Slot(var) => write_slot(out, *var),
			Self::Each { keep, items, var, body } => {
				out.push_str(if *keep { "{{#each ::keep " } else { "{{#each " });
				write_array(out, items);
				let _ = write!(out, " as {var}}}}}");
				write_pieces(out, body);
				out.push_str("{{/each}}");
			}
			Self::Func { name, body } => {
				let _ = write!(out, "{{{{#func {name}}}}}");
				write_pieces(out, body);
				out.push_str("{{/func}}");
			}
			Self::Call { name, args } => {
				let _ = write!(out, "{{{{call::{name}");
				for arg in args {
					out.push_str("::");
					write_pieces(out, arg);
				}
				out.push_str("}}");
			}
			Self::Calc { head, terms } => {
				let _ = write!(out, "{{{{{head}");
				for term in terms {
					term.write(out);
				}
				out.push_str("}}");
			}
			Self::When { head, conds, body } => {
				let (open, sep) = head.delims();
				out.push_str(open);
				write_conds(out, conds, sep);
				out.push_str("}}");
				body.write(out);
			}
			Self::Builtin { name, mangle, sep, args } => {
				out.push_str("{{");
				mangle.write(out, name);
				for arg in args {
					out.push_str(sep);
					arg.write(out);
				}
				out.push_str("}}");
			}
			Self::Block { head, body } => {
				out.push_str("{{");
				head.write(out);
				out.push_str("}}");
				body.write(out);
			}
		}
	}
}

#[derive(Debug, Arbitrary)]
struct BlockBody {
	body: Arm,
	else_tag: Option<vocab::WhenElse>,
	otherwise: Arm,
	close: vocab::Close,
}

impl BlockBody {
	fn write(&self, out: &mut String) {
		self.body.write(out);
		if let Some(tag) = self.else_tag {
			out.push_str(&tag);
			self.otherwise.write(out);
		}
		out.push_str(&self.close);
	}
}

#[derive(Debug, Arbitrary)]
enum BlockHead {
	If { head: vocab::IfHead, conds: Vec<Cond> },
	Fixed(vocab::BlockHead),
}

impl BlockHead {
	fn write(&self, out: &mut String) {
		match self {
			Self::If { head, conds } => {
				out.push_str(head);
				write_conds(out, conds, " ");
			}
			Self::Fixed(head) => out.push_str(head),
		}
	}
}

#[derive(Debug, Clone, Copy, Arbitrary)]
enum WhenHead {
	Ops,
	Space,
	Bare,
}

impl WhenHead {
	const fn delims(self) -> (&'static str, &'static str) {
		match self {
			Self::Ops => ("{{#when::", "::"),
			Self::Space => ("{{#when ", " "),
			Self::Bare => ("{{#when", "::"),
		}
	}
}

#[derive(Debug, Arbitrary)]
enum Cond {
	Op(vocab::WhenOp),
	Operand(vocab::WhenOperand),
	Pieces(Vec<Piece>),
}

#[derive(Debug, Arbitrary)]
struct Arm {
	lead: vocab::WhenPad,
	body: Vec<Piece>,
	trail: vocab::WhenPad,
}

impl Arm {
	fn write(&self, out: &mut String) {
		out.push_str(&self.lead);
		write_pieces(out, &self.body);
		out.push_str(&self.trail);
	}
}

#[derive(Debug, Clone, Copy, Arbitrary)]
enum Mangle {
	Plain,
	Upper,
	Underscore,
	Dash,
	Space,
}

impl Mangle {
	fn write(self, out: &mut String, name: &str) {
		match self {
			Self::Plain => out.push_str(name),
			Self::Upper => {
				for c in name.chars() {
					out.push(c.to_ascii_uppercase());
				}
			}
			Self::Underscore | Self::Dash | Self::Space => {
				// all BUILTINS are ASCII
				let mid = name.len() / 2;
				let sep = match self {
					Self::Underscore => '_',
					Self::Dash => '-',
					_ => ' ',
				};
				out.push_str(&name[..mid]);
				out.push(sep);
				out.push_str(&name[mid..]);
			}
		}
	}
}

#[derive(Debug, Arbitrary)]
enum Arg {
	Atom(vocab::ArgAtom),
	Json(Item),
	Pieces(Vec<Piece>),
}

impl Arg {
	fn write(&self, out: &mut String) {
		match self {
			Self::Atom(s) => out.push_str(s),
			Self::Json(item) => item.write(out),
			Self::Pieces(pieces) => write_pieces(out, pieces),
		}
	}
}

#[derive(Debug, Arbitrary)]
enum Term {
	Bit(vocab::CalcBit),
	Num(i16),
	Slot(vocab::Var),
	Arg(u8),
	TempVar,
	Pieces(Vec<Piece>),
}

impl Term {
	fn write(&self, out: &mut String) {
		match self {
			Self::Bit(s) => out.push_str(s),
			Self::Num(n) => {
				let _ = write!(out, "{n}");
			}
			Self::Slot(var) => write_slot(out, *var),
			Self::Arg(n) => {
				let _ = write!(out, "{{{{arg::{}}}}}", n % 4);
			}
			Self::TempVar => out.push_str("{{tempvar::a}}"),
			Self::Pieces(pieces) => write_pieces(out, pieces),
		}
	}
}

#[derive(Debug, Arbitrary)]
enum Item {
	Text(Vec<Piece>),
	Number(i8),
	Array(Vec<Item>),
	Dict(Vec<Entry>),
	Unit(u16),
	Num(vocab::Num),
}

impl Item {
	fn write(&self, out: &mut String) {
		match self {
			Self::Text(pieces) => {
				let mut text = String::new();
				write_pieces(&mut text, pieces);
				// escaping only grows it
				if out.len() + text.len() > MAX_SOURCE {
					return;
				}
				write_json_str(out, &text);
			}
			Self::Number(n) => {
				let _ = write!(out, "{n}");
			}
			Self::Array(items) => write_array(out, items),
			Self::Dict(entries) => {
				out.push('{');
				for (i, Entry { key, item }) in entries.iter().enumerate() {
					if out.len() > MAX_SOURCE {
						return;
					}
					if i > 0 {
						out.push(',');
					}
					write_json_str(out, key);
					out.push(':');
					item.write(out);
				}
				out.push('}');
			}
			Self::Unit(unit) => {
				let _ = write!(out, "\"\\u{unit:04x}\"");
			}
			Self::Num(s) => {
				let _ = write!(out, "\"{s}\"");
			}
		}
	}
}

#[derive(Debug, Arbitrary)]
struct Entry {
	key: vocab::DictKey,
	item: Item,
}

fn write_pieces(out: &mut String, pieces: &[Piece]) {
	for piece in pieces {
		if out.len() > MAX_SOURCE {
			return;
		}
		piece.write(out);
	}
}

fn write_slot(out: &mut String, var: vocab::Var) {
	let _ = write!(out, "{{{{slot::{var}}}}}");
}

fn write_conds(out: &mut String, conds: &[Cond], sep: &str) {
	for (i, cond) in conds.iter().enumerate() {
		if i > 0 {
			out.push_str(sep);
		}
		match cond {
			Cond::Op(s) => out.push_str(s),
			Cond::Operand(s) => out.push_str(s),
			Cond::Pieces(pieces) => write_pieces(out, pieces),
		}
	}
}

fn write_array(out: &mut String, items: &[Item]) {
	out.push('[');
	for (i, item) in items.iter().enumerate() {
		if out.len() > MAX_SOURCE {
			return;
		}
		if i > 0 {
			out.push(',');
		}
		item.write(out);
	}
	out.push(']');
}

fn write_json_str(out: &mut String, text: &str) {
	out.push('"');
	for c in text.chars() {
		match c {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			..' ' => {
				let _ = write!(out, "\\u{:04x}", c as u32);
			}
			c => out.push(c),
		}
	}
	out.push('"');
}

mod vocab {
	use std::fmt;
	use std::ops::Deref;

	use arbitrary::{Arbitrary, Unstructured};

	macro_rules! vocab {
		($($name:ident => $items:ident),* $(,)?) => {
			$(
				#[derive(Clone, Copy)]
				pub(super) struct $name(&'static str);

				impl Deref for $name {
					type Target = str;

					fn deref(&self) -> &str {
						self.0
					}
				}

				impl fmt::Debug for $name {
					fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
						self.0.fmt(f)
					}
				}

				impl fmt::Display for $name {
					fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
						f.write_str(self.0)
					}
				}

				impl<'a> Arbitrary<'a> for $name {
					fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
						Ok(Self(u.choose($items).copied()?))
					}
				}
			)*
		};
	}

	vocab! {
		Var => VARS,
		Func => FUNCS,
		Fragment => FRAGMENTS,
		CalcHead => CALC_HEADS,
		CalcBit => CALC_BITS,
		Num => NUMS,
		WhenOp => WHEN_OPS,
		WhenOperand => WHEN_OPERANDS,
		WhenElse => WHEN_ELSES,
		WhenPad => WHEN_PADS,
		Close => CLOSES,
		IfHead => IF_HEADS,
		BlockHead => BLOCK_HEADS,
		Builtin => BUILTINS,
		ArgSep => ARG_SEPS,
		ArgAtom => ARG_ATOMS,
		DictKey => DICT_KEYS,
	}

	// Identifiers
	const VARS: &[&str] = &["x", "y", "😀"];
	const FUNCS: &[&str] = &["f", "g"];
	// Raw CBS fragments
	const FRAGMENTS: &[&str] = &[
		// delimiters & literals
		"{{",
		"}}",
		"{#",
		"#}",
		"{",
		"}",
		"#",
		"q",
		" ",
		"\n",
		"{{user}}",
		"user",
		// blocks
		":else",
		"{{:else}}",
		"{{#if 1}}",
		"{{#if 0}}",
		"{{/if}}",
		"{{/}}",
		"/",
		"//",
		"{{#when 1}}",
		"{{#when::0}}",
		"{{#when::keep::1}}",
		"{{#pure}}",
		"{{#pure_display}}",
		"{{#escape}}",
		"{{#if_pure 1}}",
		"{{#code}}",
		"#if 1",
		"#when 0",
		"if 1\n",
		"if 0\n",
		"{{/each}}",
		"{{/func}}",
		// history internals: must stay inert in user text
		"{{history}}",
		"{{msg::0}}",
		"msg::0",
		"{{#seal 0}}",
		"{{/seal}}",
		// functions & variables
		"{{arg::1}}",
		"call::f",
		"{{settempvar::a::",
		"{{settempvar::a::1}}",
		"{{tempvar::a}}",
		"{{tempvar::__proto__}}",
		"{{tempvar::toString}}",
		"{{settempvar::__proto__::",
		"{{settempvar::toString::",
		"{{settempvar::toString}}",
		"{{return::",
		"{{return::r}}",
		"settempvar::__force_return__::1",
		"{{setvar::v::",
		"{{setvar::v::x}}",
		"{{getvar::v}}",
		"{{getvar::d}}",
		"{{addvar::n::2}}",
		"{{setdefaultvar::v::y}}",
		"{{getglobalvar::g}}",
		// comments, ranges & malformed tags
		"{{comment::",
		"{{file::n::aGk=}}",
		"{{range::",
		"{{range::3}}",
		"{{range::[1,7,2]}}",
		"{{#x}}",
		"{{:y}}",
		"<q",
		"{{/x}}",
		// escapes & unicode
		"\\ud83d",
		"\\ude00",
		"\\u0041",
		"\\u000a",
		"\\u00",
		"\\n",
		"\\t",
		"\\x",
		"\\\\",
		"\t",
		"(",
		")",
		"😀",
		"<user>",
		// calc
		"{{? ",
		"{{calc::",
		" + ",
		" * ",
		"7",
		"-3",
	];
	// Calc expressions
	const CALC_HEADS: &[&str] = &["? ", "calc::"];
	const CALC_BITS: &[&str] = &[
		"+",
		"-",
		"*",
		"/",
		"%",
		"^",
		"!",
		"<",
		">",
		"=",
		"&",
		"|",
		"<=",
		">=",
		"==",
		"!=",
		"!==",
		"&&",
		"||",
		"(",
		")",
		" ",
		"0",
		"1",
		"2",
		"7",
		"10",
		"00",
		"-0",
		"0.5",
		".5",
		"1e3",
		"1e21",
		"1e-7",
		"999999999999999",
		"9999999999999999",
		"null",
		"q",
		"$n",
		"$v",
		"@g",
		"@toggle_t",
		":",
		"é",
		"\u{1}",
	];
	// Blocks (`#when`, `#if`, `#pure`, `#escape`, ...)
	const WHEN_OPS: &[&str] = &[
		"not", "keep", "legacy", "and", "or", "is", "isnot", ">", "<", ">=", "<=", "var",
		"toggle", "vis", "visnot", "tis", "tisnot", "", "NOT", "keep ",
	];
	const WHEN_OPERANDS: &[&str] = &[
		"1",
		"0",
		"true",
		"false",
		"True",
		"",
		" 1",
		"1.0",
		"01",
		"-0",
		"1e3",
		"NaN",
		"Infinity",
		"null",
		"undefined",
		"n",
		"5",
		"d",
		"dv",
		"t",
		"tv",
		"g",
		"gv",
		"v",
		"x",
		"toggle_t",
		"missing",
	];
	const WHEN_ELSES: &[&str] = &[
		"{{:else}}",
		"\n{{:else}}\n",
		" \n \t{{:else}} \n",
		"\n{{:else}}",
		"{{:else}}\n",
		"\n{{:else}}x\n",
	];
	const WHEN_PADS: &[&str] = &["", "\n", "\n\n", " \n", "\n \t", " "];
	const CLOSES: &[&str] = &["{{/when}}", "{{/}}", "{{/if}}"];
	const IF_HEADS: &[&str] =
		&["#if ", "#if_pure ", "#if", "#if_pure", "#if  ", "#ifx "];
	const BLOCK_HEADS: &[&str] = &[
		"#pure",
		"#pure_display",
		"#puredisplay",
		"#code",
		"#escape",
		"#escape::keep",
		"#escape ::keep ",
		"#escape::kee",
		"#pure ",
		"#codex",
		"#func",
		"#each",
		"#each [1]",
		"#seal 0",
	];
	// Builtins and arguments (deterministic builtins only; all ASCII)
	const BUILTINS: &[&str] = &[
		// vars
		"user",
		"char",
		"bot",
		"tempvar",
		"gettempvar",
		"settempvar",
		"return",
		"getvar",
		"getglobalvar",
		"setvar",
		"addvar",
		"setdefaultvar",
		// chat
		"previouscharchat",
		"lastcharmessage",
		"previoususerchat",
		"lastusermessage",
		"lastmessage",
		"lastmessageid",
		"lastmessageindex",
		"previouschatlog",
		"chatindex",
		"firstmsgindex",
		"firstmessageindex",
		"role",
		"isfirstmsg",
		"isfirstmessage",
		"messageunixtimearray",
		"history",
		"messages",
		"userhistory",
		"usermessages",
		"charhistory",
		"charmessages",
		// prompt
		"personality",
		"charpersona",
		"description",
		"chardesc",
		"scenario",
		"exampledialogue",
		"examplemessage",
		"persona",
		"userpersona",
		"mainprompt",
		"systemprompt",
		"jb",
		"jailbreak",
		"globalnote",
		"systemnote",
		"ujb",
		"authornote",
		// array
		"range",
		"makearray",
		"array",
		"a",
		"arraylength",
		"arrayelement",
		"join",
		"spread",
		"all",
		"any",
		"split",
		"filter",
		"arraypush",
		"arraypop",
		"arrayshift",
		"arraysplice",
		"arrayassert",
		// text & crypto
		"crypt",
		"crypto",
		"caesar",
		"encrypt",
		"decrypt",
		"xor",
		"xorencrypt",
		"xorencode",
		"xore",
		"xordecrypt",
		"xordecode",
		"xord",
		"hash",
		"iserror",
		"hiddenkey",
		"tex",
		"latex",
		"katex",
		"ruby",
		"furigana",
		"codeblock",
		"button",
		"risu",
		"comment",
		"file",
		// aggregates & dict
		"sum",
		"min",
		"max",
		"average",
		"makedict",
		"dict",
		"d",
		"makeobject",
		"object",
		"o",
		"dictelement",
		"objectelement",
		"objectassert",
		"dictassert",
		"element",
		"ele",
		// math & logic
		"calc",
		"floor",
		"round",
		"ceil",
		"abs",
		"remaind",
		"pow",
		"fixnum",
		"fixnumber",
		"tonumber",
		"fromhex",
		"tohex",
		"equal",
		"notequal",
		"greater",
		"less",
		"greaterequal",
		"lessequal",
		"and",
		"or",
		"not",
		// string, unicode & escapes
		"startswith",
		"endswith",
		"contains",
		"replace",
		"trim",
		"length",
		"lower",
		"upper",
		"capitalize",
		"reverse",
		"unicodeencode",
		"unicodedecode",
		"u",
		"unicodedecodefromhex",
		"ue",
		"unicodeencodefromhex",
		"blank",
		"none",
		"br",
		"newline",
		"cbr",
		"cnl",
		"cnewline",
		"decbo",
		"displayescapedcurlybracketopen",
		"decbc",
		"displayescapedcurlybracketclose",
		"bo",
		"ddecbo",
		"doubledisplayescapedcurlybracketopen",
		"bc",
		"ddecbc",
		"doubledisplayescapedcurlybracketclose",
		"displayescapedbracketopen",
		"debo",
		"(",
		"displayescapedbracketclose",
		"debc",
		")",
		"displayescapedanglebracketopen",
		"deabo",
		"<",
		"displayescapedanglebracketclose",
		"deabc",
		">",
		"displayescapedcolon",
		"dec",
		":",
		"displayescapedsemicolon",
		";",
		// host & control
		"triggerid",
		"model",
		"axmodel",
		"jbtoggled",
		"maxcontext",
		"prefillsupported",
		"prefill",
		"screenwidth",
		"screenheight",
		"metadata",
		"emotionlist",
		"assetlist",
		"chardisplayasset",
		"moduleenabled",
		"moduleassetlist",
		"lorebook",
		"worldinfo",
		"bkspc",
		"erase",
	];
	const ARG_SEPS: &[&str] = &["::", ":"];
	const ARG_ATOMS: &[&str] = &[
		"",
		" ",
		"0",
		"1",
		"-1",
		"2",
		"3",
		"10",
		"2.5",
		"-0",
		"1e3",
		"NaN",
		"Infinity",
		"abc",
		"aBc",
		"a,b",
		",",
		"ff",
		"0x1f",
		"zz",
		"true",
		"false",
		"null",
		"undefined",
		"[]",
		"{}",
		"[1,\"a\"]",
		"{\"a\":1}",
		"[",
		"{",
		"a",
		"__proto__",
		"toString",
		"constructor",
		"x",
		"n",
		"v",
		"g",
		"😀",
		"é",
		"\u{1}",
		// keyword args: metadata keys, filter modes, history::role
		"mobile",
		"local",
		"node",
		"risutype",
		"version",
		"majorversion",
		"language",
		"browserlanguage",
		"modelshortname",
		"modelname",
		"modelinternalid",
		"modelformat",
		"modelprovider",
		"modeltokenizer",
		"maxcontext",
		"imateapot",
		"nonempty",
		"unique",
		"role",
	];
	// JSON items
	const NUMS: &[&str] = &[
		"00",
		"-0",
		"007",
		"0.5",
		"1e3",
		"-",
		"",
		" 1",
		"1 ",
		"999999999999999",
		"9999999999999999",
	];
	const DICT_KEYS: &[&str] =
		&["a", "b", "0", "1", "", "__proto__", "toString", "constructor", "length", "😀"];
}
