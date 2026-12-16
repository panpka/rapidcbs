use std::borrow::Cow;
use std::mem;
use std::ops::Range;

use super::block::{Block, Funcs};
use super::frame::Frame;
use crate::error::{Error, Result};
use crate::input::{Context, Options, RISU_SCOPE_LIMIT, STACK_LIMIT_TEXT};
use crate::jsimpl::{self, JsStr, JsString};

pub(super) struct State<'eng> {
	pub(super) opt: &'eng Options,
	pub(super) ctx: &'eng mut dyn Context,
	pub(super) buf: Buffer<'eng>,
	pub(super) tmp: JsString,
	pub(super) funcs: Funcs,
	prompts: Vec<Option<JsString>>,
	left: u32,
}

impl<'eng> State<'eng> {
	pub(super) fn new(
		opt: &'eng Options,
		ctx: &'eng mut dyn Context,
		buf: Buffer<'eng>,
	) -> Self {
		Self {
			opt,
			ctx,
			buf,
			tmp: JsString::new(),
			funcs: Funcs::new(),
			prompts: Vec::new(),
			left: opt.budget.alloc,
		}
	}

	pub(super) fn nested(&self) -> bool {
		!self.prompts.is_empty()
	}

	pub(super) fn alloc_left(&self) -> usize {
		self.left as usize
	}

	pub(super) fn alloc_err(&self) -> Error {
		Error::AllocBudget { limit: self.opt.budget.alloc }
	}

	pub(super) fn spend(&mut self, bytes: usize) -> Result<()> {
		let left = u32::try_from(bytes).ok().and_then(|n| self.left.checked_sub(n));
		self.left = left.ok_or_else(|| self.alloc_err())?;
		Ok(())
	}

	pub(super) fn enter_prompt(
		&mut self,
		frame: &mut Frame<'eng>,
		start: usize,
		source: JsString,
	) -> Result<Option<Frame<'eng>>> {
		let compat = self.opt.compat;
		if !frame.funcs.enter(compat.stack_limit) {
			self.buf.replace_tag(start, STACK_LIMIT_TEXT.as_ref());
			self.spend(STACK_LIMIT_TEXT.len())?;
			return Ok(None);
		}
		let tag = compat.render_throw.then(|| self.buf.tag_body(start).to_owned());
		let mut callee = self.buf.open_frame(Cow::Owned(source), start);
		self.spend(callee.len())?;
		// outer table rests in the sleeping caller
		mem::swap(&mut self.funcs, &mut frame.funcs);
		callee.funcs = self.funcs.fork();
		callee.prompt = true;
		self.prompts.push(tag);
		Ok(Some(callee))
	}

	pub(super) fn leave_prompt(&mut self, caller: &mut Frame<'eng>) -> Option<JsString> {
		mem::swap(&mut self.funcs, &mut caller.funcs);
		caller.funcs.leave(self.opt.compat.leak_funcs);
		self.prompts.pop().flatten()
	}

	pub(super) fn exit(&mut self, frame: &mut Frame<'eng>) {
		self.buf.exit_frame(frame.base(), frame.depth(), &self.tmp);
		frame.finish();
	}
}

#[derive(Clone, Copy)]
enum Scope {
	Tag(usize),
	Block { block: Block, start: usize, body: usize },
}

pub(super) struct Buffer<'eng> {
	output: &'eng mut JsString,
	scopes: Vec<Scope>,
}

impl<'eng> Buffer<'eng> {
	pub(super) fn new(output: &'eng mut JsString) -> Self {
		Self { output, scopes: Vec::new() }
	}

	pub(super) fn len(&self) -> usize {
		self.output.len()
	}

	pub(super) fn scope_depth(&self) -> usize {
		self.scopes.len()
	}

	pub(super) fn push<S: AsRef<JsStr> + ?Sized>(&mut self, text: &S) {
		self.output.push_str(text.as_ref());
	}

	pub(super) fn erase(&mut self, start: usize, depth: usize, base: usize, word: bool) {
		self.output.truncate(start);
		let open = self.scopes.len() > depth;
		let from = match self.scopes.last() {
			Some(&Scope::Tag(start)) if open => start + 2,
			Some(&Scope::Block { body, .. }) if open => body,
			_ => base,
		};
		let text = self.output[from..].trim_end();
		let mut bytes = text.as_bytes().iter();
		let mark = match word {
			// first unit never ends a word
			true => bytes.skip(1).rposition(|b| matches!(b, b' ' | b'\n' | b'\t')),
			false => bytes.rposition(|b| matches!(b, b'.' | b'!' | b'?' | b'\n')),
		};
		// word: cut at mark; sentence: after it
		let kept = text[..mark.map_or(0, |at| at + 1)].trim_end().len();
		self.output.truncate(from + kept);
	}

	pub(super) fn crop(&mut self, start: usize, range: Range<usize>) {
		if range.is_empty() {
			self.output.truncate(start);
			return;
		}
		self.output.truncate(range.end);
		self.output.replace_range(start..range.start, "");
	}

	pub(super) fn open_tag(&mut self) {
		let start = self.output.len();
		self.scopes.push(Scope::Tag(start));
		self.push("{{");
	}

	pub(super) fn close_tag(&mut self, depth: usize, limited: bool) -> Option<usize> {
		let len = self.scopes.len();
		if len <= depth {
			return None;
		}
		// deep tag never closes
		if limited && len - depth >= RISU_SCOPE_LIMIT {
			return None;
		}
		if let Scope::Tag(start) = self.scopes[len - 1] {
			self.scopes.truncate(len - 1);
			return Some(start);
		}
		None
	}

	pub(super) fn tag_body(&self, start: usize) -> &JsStr {
		&self.output[start + 2..] // skip `{{`
	}

	pub(super) fn restore_tag(&mut self, base: usize, depth: usize, tag: &JsStr) {
		self.exit_frame(base, depth, JsStr::from_str("{{"));
		self.push(tag);
		self.push("}}");
	}

	pub(super) fn replace_tag(&mut self, start: usize, text: &JsStr) {
		self.output.truncate(start);
		self.push(text);
	}

	pub(super) fn replace_tag_num(&mut self, start: usize, x: f64) -> usize {
		self.output.truncate(start);
		jsimpl::push_number(self.output, x);
		self.output.len() - start
	}

	pub(super) fn restore_legacy_tag(&mut self, start: usize) {
		self.output.replace_range(start + 1..start + 2, "#"); // `{{` -> `{#`
		self.output.push_str("#}");
	}

	pub(super) fn clear_tag(&mut self, start: usize) {
		self.output.truncate(start);
	}

	pub(super) fn crop_tag(&mut self, start: usize, range: Range<usize>) {
		self.crop(start, start + 2 + range.start..start + 2 + range.end);
	}

	pub(super) fn open_block(&mut self, start: usize, block: Block) {
		if start < self.output.len() {
			// keep `}}` to stop head + body merge
			self.output.push_str("}}");
		} else if super::ends_with_lead(self.output) {
			// lead + headless -> 1-byte guard
			self.output.push_str("\0");
		}
		let body = self.output.len();
		self.scopes.push(Scope::Block { block, start, body });
	}

	pub(super) fn close_block(&mut self, depth: usize) -> Option<(Block, usize, usize)> {
		let len = self.scopes.len();
		if len <= depth {
			return None;
		}
		if let Scope::Block { block, start, body } = self.scopes[len - 1] {
			self.scopes.truncate(len - 1);
			return Some((block, start, body));
		}
		None
	}

	pub(super) fn block_head(&self, start: usize, body: usize) -> &JsStr {
		debug_assert!(body >= start + 4 && &self.output[body - 2..body] == "}}");
		&self.output[start + 2..body - 2]
	}

	pub(super) fn block_body(&self, body: usize) -> &JsStr {
		&self.output[body..]
	}

	pub(super) fn top_block(&self, depth: usize) -> Option<Block> {
		match self.scopes.last() {
			Some(&Scope::Block { block, .. }) if self.scopes.len() > depth => Some(block),
			_ => None,
		}
	}

	pub(super) fn crop_block(&mut self, start: usize, body: usize, range: Range<usize>) {
		self.crop(start, body + range.start..body + range.end);
	}

	pub(super) fn open_frame<'src>(
		&mut self,
		source: Cow<'src, JsStr>,
		start: usize,
	) -> Frame<'src> {
		self.output.truncate(start);
		let guarded = super::ends_with_lead(self.output);
		if guarded {
			self.output.push_str("\0");
		}
		Frame::new(source, guarded, self.scopes.len(), self.output.len())
	}

	pub(super) fn close_frame(&mut self, frame: &Frame<'_>) {
		let origin = frame.origin();
		let base = frame.base();
		if origin < base {
			debug_assert_eq!(self.output.as_bytes().get(origin), Some(&0));
			self.output.replace_range(origin..base, "");
		}
	}

	pub(super) fn unwind_frame(&mut self, depth: usize, limited: bool) {
		if self.scopes.len() <= depth {
			return;
		}
		let cuts = self.scopes[depth..].iter().enumerate().filter_map(|(at, scope)| {
			match *scope {
				Scope::Tag(start) if limited && at + 1 >= RISU_SCOPE_LIMIT => {
					Some(start..start + 2) // deep tag: `{{` -> `<`
				}
				Scope::Tag(_) => None,
				// unclosed blocks emit `<`;
				Scope::Block { start, body, .. } => Some(start..body),
			}
		});
		// SAFETY: cuts are at code point boundaries; `<` is ASCII (no surrogate merge).
		let bytes = unsafe { self.output.as_mut_vec() };
		let mut holes = 0;
		let mut shrunk = 0;
		let mut cursor = None;
		for cut in cuts.clone() {
			if cut.is_empty() {
				holes += 1;
				continue;
			}
			let write = match cursor {
				Some((write, read)) => {
					bytes.copy_within(read..cut.start, write);
					write + (cut.start - read)
				}
				None => cut.start,
			};
			bytes[write] = b'<';
			shrunk += cut.len() - 1;
			cursor = Some((write + 1, cut.end));
		}
		if let Some((write, read)) = cursor {
			let len = bytes.len();
			bytes.copy_within(read..len, write);
			bytes.truncate(write + (len - read));
		}
		// pass 2, backward: open a `<` at each empty cut
		if holes > 0 {
			let mut end = bytes.len();
			bytes.resize(end + holes, b'<');
			for cut in cuts.rev() {
				if !cut.is_empty() {
					shrunk -= cut.len() - 1;
					continue;
				}
				let at = cut.start - shrunk; // where pass 1 left this cut
				bytes.copy_within(at..end, at + holes);
				holes -= 1;
				bytes[at + holes] = b'<';
				end = at;
			}
		}
		self.scopes.truncate(depth);
	}

	pub(super) fn exit_frame(&mut self, base: usize, depth: usize, value: &JsStr) {
		self.scopes.truncate(depth);
		self.output.truncate(base);
		self.output.push_str(value);
	}
}
