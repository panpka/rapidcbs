use std::borrow::Cow;
use std::iter;

use super::block::Funcs;
use super::builtins::Vars;
use super::lexer;
use crate::jsimpl::{JsStr, JsString};

pub(super) struct Frame<'src> {
	pub(super) source: Cow<'src, JsStr>,
	pub(super) cursor: u32,
	pub(super) funcs: Funcs,
	pub(super) vars: Vars,
	pub(super) pure: bool,
	pub(super) skip: bool,
	pub(super) prompt: bool,
	guarded: bool,
	depth: u32,
	base: u32,
}

impl<'src> Frame<'src> {
	pub(super) fn new(
		source: Cow<'src, JsStr>,
		guarded: bool,
		depth: usize,
		base: usize,
	) -> Self {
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
			funcs: Funcs::default(),
			vars: Vars::default(),
			pure: false,
			skip: false,
			prompt: false,
			guarded,
			depth: u32::try_from(depth).expect("output too long"),
			base: u32::try_from(base).expect("output too long"),
		}
	}

	pub(super) fn len(&self) -> usize {
		self.source.len()
	}

	pub(super) fn depth(&self) -> usize {
		self.depth as usize
	}

	pub(super) fn base(&self) -> usize {
		self.base as usize
	}

	pub(super) fn origin(&self) -> usize {
		self.base as usize - usize::from(self.guarded)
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
