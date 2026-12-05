use std::borrow::Cow;
use std::mem;

use rustc_hash::FxHashMap;

use crate::engine::frame::Frame;
use crate::engine::state::State;
use crate::error::Result;
use crate::input::{RISU_STACK_LIMIT, STACK_LIMIT_TEXT};
use crate::jsimpl::{self, JsStr, JsString, Replacer};

pub(super) fn close(state: &mut State<'_>, start: usize, body: usize) {
	let head = state.buf.block_head(start, body);
	let name = head.split(" ").nth(1).unwrap_or("".as_ref()).to_owned();
	let body = state.buf.block_body(body).trim().to_owned();
	state.funcs.defs.insert(name, body);
	state.buf.clear_tag(start);
}

pub(crate) fn call<'eng>(
	state: &mut State<'eng>,
	start: usize,
) -> Result<Option<Frame<'eng>>> {
	let rest = &state.buf.tag_body(start)["call::".len()..];
	let Some(source) = state.funcs.expand(rest, state.opt.compat.stack_limit) else {
		state.buf.push("}}"); // keep as text
		return Ok(None);
	};
	let mut frame = Frame::new(Cow::Owned(source), state.buf.scope_depth(), start);
	state.buf.clear_tag(start);
	state.spend(frame.len())?;
	state.funcs.count_call();
	frame.funcs = state.funcs.fork();
	Ok(Some(frame))
}

#[derive(Default)]
pub(crate) struct Funcs {
	defs: FxHashMap<JsString, JsString>,
	called: bool,
	calls: u8,
}

impl Funcs {
	pub(crate) fn new() -> Self {
		Self { calls: 1, ..Self::default() }
	}

	pub(crate) fn fork(&self) -> Self {
		Self { calls: self.calls, ..Self::default() }
	}

	pub(crate) fn enter(&mut self, limited: bool) -> bool {
		self.calls = self.calls.saturating_add(1);
		!(limited && self.calls > RISU_STACK_LIMIT)
	}

	pub(crate) fn leave(&mut self, leak: bool) {
		if !(leak && self.called) {
			*self = self.fork();
		}
	}

	fn calls_over(&self, more: u8, limited: bool) -> bool {
		limited && self.calls.saturating_add(more) > RISU_STACK_LIMIT
	}

	fn count_call(&mut self) {
		self.calls = self.calls.saturating_add(1);
	}

	fn expand(&mut self, rest: &JsStr, limited: bool) -> Option<JsString> {
		if self.calls_over(0, limited) {
			return Some(JsString::from(STACK_LIMIT_TEXT));
		}
		let args: Vec<&JsStr> = rest.split("::").collect();
		let body = self.defs.get(args[0])?;
		self.called = true;
		if self.calls_over(1, limited) {
			return Some(JsString::from(STACK_LIMIT_TEXT));
		}
		let (mut data, mut next) = (body.clone(), JsString::new());
		let mut pattern = JsString::from("{{arg::");
		for (i, arg) in args.iter().enumerate() {
			pattern.truncate("{{arg::".len());
			jsimpl::push_number(&mut pattern, i as f64);
			pattern.push_str("}}");
			let replacer = Replacer::new(&data, &pattern);
			if replacer.is_empty() {
				continue;
			}
			next.clear();
			replacer.push(&mut next, arg);
			mem::swap(&mut data, &mut next);
		}
		Some(data)
	}
}
