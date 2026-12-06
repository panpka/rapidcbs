#![no_main]

use std::sync::Mutex;

use arbitrary::{Arbitrary, Unstructured};
use harness::{Mode, Worker, context};
use libfuzzer_sys::fuzz_target;
use rcbs::{Budget, CompatFlags, JsStr, Options, render};

const MAX_SOURCE: usize = 64 << 10;
const VARS: &[&str] = &["x", "y", "😀"];
const FUNCS: &[&str] = &["f", "g"];
const FRAGMENTS: &[&str] = &[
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
	"{{comment::",
	"{{file::n::aGk=}}",
	"{{range::",
	"{{range::3}}",
	"{{range::[1,7,2]}}",
	"{{#x}}",
	"{{:y}}",
	"<q",
	"{{/x}}",
	"\\ud83d",
	"\\ude00",
	"😀",
	"<user>",
	"{{? ",
	"{{calc::",
	" + ",
	" * ",
	"7",
	"-3",
];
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

#[derive(Debug, Arbitrary)]
struct Input {
	mode: u8,
	pieces: Vec<Piece>,
}

#[derive(Debug, Arbitrary)]
enum Piece {
	Fragment(
		#[arbitrary(with = |u: &mut Unstructured| u.choose(FRAGMENTS).copied())]
		&'static str,
	),
	Text(String),
	Slot(
		#[arbitrary(with = |u: &mut Unstructured| u.choose(VARS).copied())] &'static str,
	),
	Each {
		keep: bool,
		items: Vec<Item>,
		#[arbitrary(with = |u: &mut Unstructured| u.choose(VARS).copied())]
		var: &'static str,
		body: Vec<Piece>,
	},
	Func {
		#[arbitrary(with = |u: &mut Unstructured| u.choose(FUNCS).copied())]
		name: &'static str,
		body: Vec<Piece>,
	},
	Call {
		#[arbitrary(with = |u: &mut Unstructured| u.choose(FUNCS).copied())]
		name: &'static str,
		args: Vec<Vec<Piece>>,
	},
	Calc {
		#[arbitrary(with = |u: &mut Unstructured| u.choose(CALC_HEADS).copied())]
		head: &'static str,
		terms: Vec<Term>,
	},
}

#[derive(Debug, Arbitrary)]
enum Term {
	Bit(
		#[arbitrary(with = |u: &mut Unstructured| u.choose(CALC_BITS).copied())]
		&'static str,
	),
	Num(i16),
	Slot(
		#[arbitrary(with = |u: &mut Unstructured| u.choose(VARS).copied())] &'static str,
	),
	Arg(u8),
	TempVar,
	Pieces(Vec<Piece>),
}

#[derive(Debug, Arbitrary)]
enum Item {
	Text(Vec<Piece>),
	Number(i8),
	Array(Vec<Item>),
	Unit(u16),
	Num(
		#[arbitrary(with = |u: &mut Unstructured| u.choose(NUMS).copied())] &'static str,
	),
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
			1 => Mode { run_var: true, ..Mode::default() },
			2 => Mode { rm_var: true, ..Mode::default() },
			_ => Mode { rm_var: true, visualize: true, ..Mode::default() },
		}
	}
}

fn write_pieces(out: &mut String, pieces: &[Piece]) {
	for piece in pieces {
		if out.len() > MAX_SOURCE {
			return;
		}
		match piece {
			Piece::Fragment(s) => out.push_str(s),
			Piece::Text(s) => out.push_str(s),
			Piece::Slot(var) => *out += &format!("{{{{slot::{var}}}}}"),
			Piece::Each { keep, items, var, body } => {
				out.push_str(if *keep { "{{#each ::keep " } else { "{{#each " });
				write_array(out, items);
				*out += &format!(" as {var}}}}}");
				write_pieces(out, body);
				out.push_str("{{/each}}");
			}
			Piece::Func { name, body } => {
				*out += &format!("{{{{#func {name}}}}}");
				write_pieces(out, body);
				out.push_str("{{/func}}");
			}
			Piece::Call { name, args } => {
				*out += &format!("{{{{call::{name}");
				for arg in args {
					out.push_str("::");
					write_pieces(out, arg);
				}
				out.push_str("}}");
			}
			Piece::Calc { head, terms } => {
				*out += &format!("{{{{{head}");
				for term in terms {
					match term {
						Term::Bit(s) => out.push_str(s),
						Term::Num(n) => *out += &n.to_string(),
						Term::Slot(var) => *out += &format!("{{{{slot::{var}}}}}"),
						Term::Arg(n) => *out += &format!("{{{{arg::{}}}}}", n % 4),
						Term::TempVar => out.push_str("{{tempvar::a}}"),
						Term::Pieces(pieces) => write_pieces(out, pieces),
					}
				}
				out.push_str("}}");
			}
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
		match item {
			Item::Text(pieces) => {
				let mut text = String::new();
				write_pieces(&mut text, pieces);
				// escaping only grows it
				if out.len() + text.len() > MAX_SOURCE {
					return;
				}
				out.push('"');
				for c in text.chars() {
					match c {
						'"' => out.push_str("\\\""),
						'\\' => out.push_str("\\\\"),
						..' ' => *out += &format!("\\u{:04x}", c as u32),
						c => out.push(c),
					}
				}
				out.push('"');
			}
			Item::Number(n) => *out += &n.to_string(),
			Item::Array(items) => write_array(out, items),
			Item::Unit(unit) => *out += &format!("\"\\u{unit:04x}\""),
			Item::Num(s) => *out += &format!("\"{s}\""),
		}
	}
	out.push(']');
}

static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

fuzz_target!(|input: Input| {
	let (source, mode) = (input.source(), input.mode());
	if source.len() > MAX_SOURCE {
		return;
	}
	let options = Options {
		run_var: mode.run_var,
		rm_var: mode.rm_var,
		visualize: mode.visualize,
		compat: CompatFlags::COMPAT,
		// bounds the work the original would do too
		budget: Budget { depth: 64, alloc: 64 << 10 },
	};
	let js_source = JsStr::from_utf8(&source);
	let Ok(actual) = render(&js_source, &options, &mut context()) else {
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
	if !actual.units().eq(expected.0.iter().copied()) {
		panic!(
			"{source:?} {mode:?}\n  rcbs: {:?}\n  risu: {:?}",
			actual,
			expected.to_string_lossy()
		);
	}
});
