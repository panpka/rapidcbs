mod block;
mod builtins;
mod frame;
mod lexer;
mod state;

use std::borrow::Cow;
use std::ops::Range;

use builtins::Eval;
use frame::Frame;
use lexer::Token;
use state::{Buffer, State};

use crate::error::{Error, Result};
use crate::input::{Context, Options, RISU_SCOPE_LIMIT};
use crate::jsimpl::{JsStr, JsString};

pub fn render<'src>(
	src: &'src JsStr,
	opt: &Options,
	ctx: &mut dyn Context,
) -> Result<Cow<'src, JsStr>> {
	let Some((head, tail)) = lexer::split_open(src) else {
		return Ok(Cow::Borrowed(src));
	};
	let mut out = JsString::with_capacity(src.len());
	out.push_str(head);
	let state = State::new(opt, ctx, Buffer::new(&mut out));
	let mut frame = Frame::new(Cow::Borrowed(tail), false, state.buf.scope_depth(), 0);
	frame.funcs = state.funcs.fork();
	exec(state, frame)?;
	Ok(Cow::Owned(out))
}

fn exec<'eng>(mut state: State<'eng>, mut frame: Frame<'eng>) -> Result<()> {
	let mut callers: Vec<Frame<'eng>> = Vec::new();
	loop {
		match resume(&mut state, &mut frame) {
			Ok(Some(callee)) => {
				if callers.len() >= state.opt.budget.depth as usize {
					return Err(Error::DepthBudget { limit: state.opt.budget.depth });
				}
				callers.push(frame);
				frame = callee;
			}
			Ok(None) => {
				let Some(mut caller) = callers.pop() else {
					return Ok(());
				};
				if frame.prompt {
					state.leave_prompt(&mut caller);
				}
				state.buf.close_frame(&frame);
				frame = caller;
			}
			Err(Error::Throw) if state.nested() => {
				frame = unwind(&mut state, frame, &mut callers);
			}
			Err(error) => return Err(error),
		}
	}
}

fn resume<'eng>(
	state: &mut State<'eng>,
	frame: &mut Frame<'eng>,
) -> Result<Option<Frame<'eng>>> {
	let depth = frame.depth();
	loop {
		let Some(token) = lexer::next(frame.source.as_bytes(), &mut frame.cursor) else {
			state.buf.unwind_frame(depth, state.opt.compat.scope_limit);
			return Ok(None);
		};
		match token {
			Token::Text { start, end } => {
				state.buf.push(&frame.source[start as usize..end as usize]);
			}
			Token::Open => {
				if let Some(callee) = open(state, frame)? {
					return Ok(Some(callee));
				}
			}
			Token::Close => {
				if let Some(callee) = close(state, frame)? {
					return Ok(Some(callee));
				}
			}
			Token::LegacyOpen => state.buf.open_tag(),
			Token::LegacyClose => close_legacy(state, depth),
		}
	}
}

fn unwind<'eng>(
	state: &mut State<'eng>,
	mut frame: Frame<'eng>,
	callers: &mut Vec<Frame<'eng>>,
) -> Frame<'eng> {
	loop {
		let mut caller = callers.pop().expect("a prompt render has a caller");
		if frame.prompt {
			let tag = state.leave_prompt(&mut caller);
			let tag = tag.expect("kept with `render_throw`");
			state.buf.restore_tag(frame.origin(), frame.depth(), &tag);
			return caller;
		}
		frame = caller;
	}
}

fn open<'eng>(
	state: &mut State<'eng>,
	frame: &mut Frame<'eng>,
) -> Result<Option<Frame<'eng>>> {
	let at = frame.cursor;
	let bytes = frame.source.as_bytes();
	let Some(Token::Text { start, end }) = lexer::next(bytes, &mut frame.cursor) else {
		frame.cursor = at;
		state.buf.open_tag();
		return Ok(None);
	};
	let body = &bytes[start as usize..end as usize];
	let depth = state.buf.scope_depth() + 1 - frame.depth();
	let leaf = bytes[end as usize..].starts_with(b"}}")
		&& !frame.pure
		&& !matches!(body[0], b'#' | b':' | b'/')
		&& !body.starts_with(b"call::")
		&& !(state.opt.compat.scope_limit && depth >= RISU_SCOPE_LIMIT);
	if leaf {
		frame.cursor = end + 2;
		return eval(state, frame, state.buf.len(), Some(start..end));
	}
	state.buf.open_tag();
	state.buf.push(&frame.source[start as usize..end as usize]);
	Ok(None)
}

fn close<'eng>(
	state: &mut State<'eng>,
	frame: &mut Frame<'eng>,
) -> Result<Option<Frame<'eng>>> {
	let Some(start) = state.buf.close_tag(frame.depth(), state.opt.compat.scope_limit)
	else {
		state.buf.push("}}");
		return Ok(None);
	};
	match state.buf.tag_body(start).as_bytes() {
		[b'#' | b':', ..] => {
			block::open(state, frame, start);
			return Ok(None);
		}
		// `/...` closes blocks; `//...` is comment
		[b'/', rest @ ..] if !rest.starts_with(b"/") => {
			if let Some((block, open, body)) = state.buf.close_block(frame.depth()) {
				block::close(state, frame, block, open, body, start)?;
				return Ok(None);
			}
		}
		[b'c', b'a', b'l', b'l', b':', b':', ..] if !frame.skip => {
			return block::call(state, start);
		}
		_ => {}
	}
	if frame.pure {
		state.buf.push("}}"); // keep as text
		return Ok(None);
	}
	eval(state, frame, start, None)
}

fn close_legacy(state: &mut State<'_>, depth: usize) {
	let Some(start) = state.buf.close_tag(depth, state.opt.compat.scope_limit) else {
		return state.buf.push("#}");
	};
	let body = state.buf.tag_body(start);
	// eval legacy if
	let result = body.split_once("\n").and_then(|(logic, content)| {
		let mut stmt = logic.split(" ");
		stmt.next().is_some_and(|s| s == "if").then(|| match stmt.next() {
			Some(s) if s.is_empty() || s == "0" || s == "-1" => 0..0,
			_ => {
				let at = body.len() - content.len();
				let kept = content.trim_range();
				at + kept.start..at + kept.end
			}
		})
	});
	match result {
		Some(range) => state.buf.crop_tag(start, range),
		None => state.buf.restore_legacy_tag(start),
	}
}

fn eval<'eng>(
	state: &mut State<'eng>,
	frame: &mut Frame<'eng>,
	start: usize,
	leaf: Option<Range<u32>>,
) -> Result<Option<Frame<'eng>>> {
	state.tmp.clear();
	let compat = state.opt.compat;
	// Risu bug: prompt render never gets `visualize`
	let visualize = state.opt.visualize && !(compat.drop_visualize && state.nested());
	let tag = match &leaf {
		Some(body) => &frame.source[body.start as usize..body.end as usize],
		None => state.buf.tag_body(start),
	};
	let before = state.alloc_left();
	let mut left = before;
	let result = builtins::eval(
		state.opt,
		visualize,
		state.ctx,
		&mut left,
		&mut frame.vars,
		tag,
		&mut state.tmp,
	);
	// rare: these two read the tag from output
	if let (Some(body), None | Some(Eval::Render(_))) = (leaf, &result) {
		state.buf.push("{{");
		state.buf.push(&frame.source[body.start as usize..body.end as usize]);
	}
	let len = match result {
		Some(Eval::Borrowed(text)) => {
			state.buf.replace_tag(start, text);
			text.len()
		}
		Some(Eval::Scratch) => {
			state.buf.replace_tag(start, &state.tmp);
			state.tmp.len()
		}
		Some(Eval::Num(x)) => state.buf.replace_tag_num(start, x),
		Some(Eval::Render(text)) => {
			let source = text.to_owned();
			return state.enter_prompt(frame, start, source);
		}
		Some(Eval::Return) => {
			state.exit(frame);
			0
		}
		Some(Eval::Bkspc) => {
			state.buf.erase(start, frame.depth(), frame.base(), true);
			0
		}
		Some(Eval::Erase) => {
			state.buf.erase(start, frame.depth(), frame.base(), false);
			0
		}
		Some(Eval::Over) => return Err(state.alloc_err()),
		Some(Eval::Throw) => return Err(Error::Throw),
		None => {
			state.buf.push("}}"); // keep as text
			0
		}
	};
	// output size + work a builtin charged
	state.spend(len + (before - left))?;
	Ok(None)
}

fn ends_with_lead(s: &JsStr) -> bool {
	matches!(s.as_bytes().last_chunk::<3>(), Some([0xED, 0xA0..=0xAF, _]))
}

fn starts_with_trail(s: &JsStr) -> bool {
	matches!(s.as_bytes().first_chunk::<3>(), Some([0xED, 0xB0..=0xBF, _]))
}
