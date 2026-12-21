use std::borrow::Cow;
use std::ops::Range;
use std::{iter, mem};

use super::block::{Block, Funcs};
use super::builtins::Vars;
use super::lexer;
use crate::error::{Error, Result};
use crate::input::{Context, Options, RISU_SCOPE_LIMIT, STACK_LIMIT_TEXT};
use crate::jsimpl::{self, JsStr, JsString};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purity {
	Normal,
	Opaque,
	Pure,
}

pub(super) struct Frame<'src> {
	pub(super) source: Cow<'src, JsStr>,
	pub(super) cursor: u32,
	pub(super) purity: Purity,
	pub(super) funcs: Funcs,
	pub(super) vars: Vars,
	scopes: u32,
	base: u32,
}

impl<'src> Frame<'src> {
	pub(super) fn new(source: Cow<'src, JsStr>, scopes: usize, base: usize) -> Self {
		let source = match source {
			Cow::Borrowed(s) => lexer::expand_tavern_macros(s),
			Cow::Owned(s) => match lexer::expand_tavern_macros(&s) {
				Cow::Borrowed(_) => Cow::Owned(s),
				Cow::Owned(expanded) => Cow::Owned(expanded),
			},
		};
		assert!(source.len() <= u32::MAX as usize, "source too long");
		Self {
			source,
			cursor: 0,
			purity: Purity::Normal,
			funcs: Funcs::default(),
			vars: Vars::default(),
			scopes: u32::try_from(scopes).expect("output too long"),
			base: u32::try_from(base).expect("output too long"),
		}
	}

	pub(super) fn len(&self) -> usize {
		self.source.len()
	}

	pub(super) fn scopes(&self) -> usize {
		self.scopes as usize
	}

	pub(super) fn base(&self) -> usize {
		self.base as usize
	}

	pub(super) fn inject(&mut self, text: &JsStr) -> bool {
		let len = text.len();
		if len == 0 {
			return true;
		}
		let at = self.cursor as usize;
		if let Cow::Owned(source) = &mut self.source
			&& len <= at
		{
			let to = at - len;
			let start = source.floor_code_point_boundary(to);
			let joins_right =
				super::ends_with_lead(text) && super::starts_with_trail(&source[at..]);
			let joins_left = start == to
				&& super::ends_with_lead(&source[..to])
				&& super::starts_with_trail(text);
			if !joins_right && !joins_left {
				// SAFETY: `start..to` gets ASCII spaces; `to..at` is valid WTF-8 with no seam merge.
				let bytes = unsafe { source.as_mut_vec() };
				bytes[start..to].fill(b' ');
				bytes[to..at].copy_from_slice(text.as_bytes());
				self.cursor = to as u32;
				return true;
			}
		}
		let rest = &self.source[at..];
		let unread = len + rest.len();
		let Some(room) = (u32::MAX as usize).checked_sub(unread) else {
			return false;
		};
		// front headroom for future injects
		let headroom = (unread / 4).min(room);
		let mut grown = JsString::with_capacity(headroom + unread);
		// SAFETY: only ASCII spaces are pushed.
		unsafe { grown.as_mut_vec() }.extend(iter::repeat_n(b' ', headroom));
		grown.push_str(text);
		grown.push_str(rest);
		self.source = Cow::Owned(grown);
		self.cursor = headroom as u32;
		true
	}

	pub(super) fn finish(&mut self) {
		self.cursor = self.source.len() as u32;
	}
}

pub(super) enum Callee {
	Func,
	Prompt,
	History,
	HistoryItem,
}

struct Caller<'eng> {
	frame: Frame<'eng>,
	callee: Callee,
	start: u32,
}

pub(super) struct State<'eng> {
	pub(super) opt: &'eng Options,
	pub(super) ctx: &'eng mut dyn Context,
	pub(super) buf: Buffer,
	pub(super) tmp: JsString,
	pub(super) funcs: Funcs,
	callers: Vec<Caller<'eng>>,
	left: u32,
}

impl<'eng> State<'eng> {
	pub(super) fn new(
		opt: &'eng Options,
		ctx: &'eng mut dyn Context,
		buf: Buffer,
	) -> Self {
		Self {
			opt,
			ctx,
			buf,
			tmp: JsString::new(),
			funcs: Funcs::new(),
			callers: Vec::new(),
			left: opt.budget.alloc,
		}
	}

	pub(super) fn visualize(&self) -> bool {
		self.opt.visualize
			&& !(self.opt.compat.drop_visualize
				&& self.callers.iter().any(|c| !matches!(c.callee, Callee::Func)))
	}

	pub(super) fn in_history(&self) -> bool {
		matches!(self.callers.last(), Some(Caller { callee: Callee::History, .. }))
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

	pub(super) fn enter(
		&mut self,
		frame: &mut Frame<'eng>,
		start: usize,
		callee: Callee,
		source: Option<JsString>,
	) -> Result<()> {
		let limit = self.opt.compat.stack_limit;
		let limited = match callee {
			Callee::Prompt => !frame.funcs.enter(limit),
			Callee::HistoryItem => !self.funcs.enter(limit),
			Callee::Func | Callee::History => false,
		};
		if limited {
			self.buf.replace_tag(start, STACK_LIMIT_TEXT.as_ref());
			return self.spend(STACK_LIMIT_TEXT.len());
		}
		if matches!(callee, Callee::Prompt | Callee::History) {
			mem::swap(&mut self.funcs, &mut frame.funcs);
		}
		let undefined = source.is_none();
		self.push(frame, start, source.unwrap_or_default(), callee)?;
		// undefined data: Risu throws inside the render
		if undefined {
			return Err(Error::Throw);
		}
		Ok(())
	}

	pub(super) fn exit(&mut self, frame: &mut Frame<'eng>) {
		self.buf.scopes.truncate(frame.scopes());
		self.buf.output.truncate(frame.base());
		self.buf.output.push_str(&self.tmp);
		frame.finish();
	}

	pub(super) fn finish(&mut self, frame: &mut Frame<'eng>) -> bool {
		let Some(caller) = self.pop() else { return false };
		self.buf.output.replace_range(caller.start as usize..frame.base(), "");
		*frame = caller.frame;
		true
	}

	pub(super) fn unwind(
		&mut self,
		mut depth: usize,
		mut base: usize,
	) -> Result<Frame<'eng>> {
		while let Some(caller) = self.pop() {
			if matches!(caller.callee, Callee::Prompt | Callee::History) {
				// `{{tag}}` stays as text
				self.buf.output.truncate(base);
				self.buf.scopes.truncate(depth);
				return Ok(caller.frame);
			}
			depth = caller.frame.scopes();
			base = caller.frame.base();
		}
		Err(Error::Throw)
	}

	fn new_frame(&mut self, source: JsString) -> Result<Frame<'eng>> {
		let mut callee =
			Frame::new(Cow::Owned(source), self.buf.scopes.len(), self.buf.len());
		self.spend(callee.len())?;
		callee.funcs = self.funcs.fork();
		Ok(callee)
	}

	fn push(
		&mut self,
		frame: &mut Frame<'eng>,
		start: usize,
		source: JsString,
		callee: Callee,
	) -> Result<()> {
		if self.callers.len() >= self.opt.budget.depth as usize {
			return Err(Error::DepthBudget { limit: self.opt.budget.depth });
		}
		self.buf.push("}}");
		let next = self.new_frame(source)?;
		let caller = mem::replace(frame, next);
		let start = u32::try_from(start).expect("output too long");
		self.callers.push(Caller { frame: caller, callee, start });
		Ok(())
	}

	fn pop(&mut self) -> Option<Caller<'eng>> {
		let mut caller = self.callers.pop()?;
		match caller.callee {
			Callee::Func => {}
			Callee::HistoryItem => self.funcs.leave(self.opt.compat.leak_funcs),
			Callee::Prompt | Callee::History => {
				mem::swap(&mut self.funcs, &mut caller.frame.funcs);
				caller.frame.funcs.leave(self.opt.compat.leak_funcs);
			}
		}
		Some(caller)
	}
}

#[derive(Clone, Copy)]
enum Scope {
	Tag(usize),
	Block { block: Block, start: usize, body: usize },
}

pub(super) struct Buffer {
	output: JsString,
	scopes: Vec<Scope>,
}

impl Buffer {
	pub(super) fn new(output: JsString) -> Self {
		Self { output, scopes: Vec::new() }
	}

	pub(super) fn into_output(self) -> JsString {
		self.output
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

	pub(super) fn replace_tag(&mut self, start: usize, text: &JsStr) {
		self.output.truncate(start);
		self.push(text);
	}

	pub(super) fn replace_tag_num(&mut self, start: usize, x: f64) -> usize {
		self.output.truncate(start);
		jsimpl::push_number(&mut self.output, x);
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
		} else if super::ends_with_lead(&self.output) {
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
}
