//! JavaScript UTF-16 strings stored in CESU-8.

use std::borrow::{Borrow, Cow};
use std::ops::{Deref, Index, Range, RangeFrom, RangeTo};

/// A borrowed slice of a JavaScript (UTF-16) string encoded in CESU-8.
///
/// Each UTF-16 code unit is stored in 1–3 bytes using the UTF-8 bit layout:
/// BMP non-surrogates match standard UTF-8, unpaired surrogates are preserved
/// as 3-byte sequences, and supplementary characters (`U+10000` and above) are
/// stored as two 3-byte surrogate code units rather than a 4-byte UTF-8
/// sequence.
///
/// Because CESU-8 preserves UTF-16 code unit ordering, bytewise equality and
/// lexicographical ordering match JavaScript string semantics. Lengths,
/// indices, and slice ranges are measured in CESU-8 bytes, not UTF-16 code
/// units.
///
/// The owned counterpart is [`JsString`].
#[repr(transparent)]
#[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsStr([u8]);

/// Compares raw bytes directly; only matches BMP `str` values because
/// supplementary characters differ between CESU-8 and UTF-8.
impl PartialEq<str> for JsStr {
	/// Bytewise compare with UTF-8 bytes
	fn eq(&self, other: &str) -> bool {
		self.0 == *other.as_bytes()
	}
}

/// Slices by byte range.
///
/// # Panics
///
/// Panics if the range is inverted, out of bounds, or either bound does not lie
/// on a code unit boundary.
impl Index<Range<usize>> for JsStr {
	type Output = JsStr;

	/// Byte-range slice
	#[inline]
	#[track_caller]
	fn index(&self, range: Range<usize>) -> &JsStr {
		self.check_range(range)
	}
}

/// Slices from a byte offset to the end.
///
/// # Panics
///
/// Panics if `start` is out of bounds or not on a code unit boundary.
impl Index<RangeFrom<usize>> for JsStr {
	type Output = JsStr;

	/// Slice from byte `start` to end
	#[inline]
	#[track_caller]
	fn index(&self, range: RangeFrom<usize>) -> &JsStr {
		self.check_range(range.start..self.len())
	}
}

/// Slices from the start to a byte offset.
///
/// # Panics
///
/// Panics if `end` is out of bounds or not on a code unit boundary.
impl Index<RangeTo<usize>> for JsStr {
	type Output = JsStr;

	/// Slice from 0 to byte `end`
	#[inline]
	#[track_caller]
	fn index(&self, range: RangeTo<usize>) -> &JsStr {
		self.check_range(0..range.end)
	}
}

/// Borrows a BMP-only `&str` as a [`JsStr`].
///
/// # Panics
///
/// Panics if `self` contains a supplementary character (`U+10000` or above),
/// whose 4-byte UTF-8 form is not valid CESU-8. Use [`JsStr::from_utf8`] for
/// arbitrary text.
impl AsRef<JsStr> for str {
	/// Reuse bytes as `JsStr`
	#[track_caller]
	fn as_ref(&self) -> &JsStr {
		assert!(self.bytes().all(|b| b < 0xF0), "supplementary character in {self:?}");
		JsStr::from_bytes(self.as_bytes())
	}
}

/// Borrows a BMP-only [`String`] as a [`JsStr`].
///
/// # Panics
///
/// Panics if `self` contains a supplementary character (`U+10000` or above).
impl AsRef<JsStr> for String {
	/// Via `str` impl
	#[track_caller]
	fn as_ref(&self) -> &JsStr {
		self.as_str().as_ref()
	}
}

impl AsRef<JsStr> for JsStr {
	/// Identity borrow
	fn as_ref(&self) -> &JsStr {
		self
	}
}

impl AsRef<JsStr> for JsString {
	/// Borrow as `JsStr`
	fn as_ref(&self) -> &JsStr {
		self
	}
}

impl AsRef<[u8]> for JsStr {
	/// Borrow CESU-8 bytes
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

impl AsRef<[u8]> for JsString {
	/// Borrow CESU-8 bytes
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

impl Borrow<JsStr> for JsString {
	/// Borrow as `JsStr`
	fn borrow(&self) -> &JsStr {
		self
	}
}

impl ToOwned for JsStr {
	type Owned = JsString;

	/// Copy bytes into a `JsString`
	fn to_owned(&self) -> JsString {
		JsString(self.0.to_vec())
	}
}

impl std::fmt::Display for JsStr {
	/// Print as lossy UTF-8
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.to_string_lossy())
	}
}

impl std::fmt::Debug for JsStr {
	/// Print quoted; lone surrogates as `\u{..}`
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("\"").and_then(|_| {
			char::decode_utf16(self.units())
				.try_for_each(|c| match c {
					Ok(c) => write!(f, "{}", c.escape_debug()),
					Err(e) => write!(f, "\\u{{{:x}}}", e.unpaired_surrogate()),
				})
				.and_then(|_| f.write_str("\""))
		})
	}
}

impl JsStr {
	/// Converts a BMP-only string literal into a [`JsStr`] at compile time.
	///
	/// # Panics
	///
	/// Panics if `s` contains any supplementary character (`U+10000` or above).
	pub const fn lit(s: &str) -> &Self {
		let bytes = s.as_bytes();
		let mut at = 0;
		while at < bytes.len() {
			assert!(bytes[at] < 0xF0, "supplementary character in a literal");
			at += 1;
		}
		Self::from_bytes(bytes)
	}

	/// Converts a UTF-8 `&str` into a [`JsStr`].
	///
	/// Borrows `s` without allocating when it contains only BMP characters;
	/// otherwise allocates a [`JsString`] with supplementary characters
	/// re-encoded as CESU-8 surrogate pairs.
	pub fn from_utf8(s: &str) -> Cow<'_, Self> {
		if s.as_bytes().iter().fold(0, |max, &b| max.max(b)) < 0xF0 {
			return Cow::Borrowed(Self::from_bytes(s.as_bytes()));
		}
		// 4-byte UTF-8 expands to 6 bytes
		let mut out = JsString(Vec::with_capacity(s.len() + s.len() / 2));
		out.push_utf8(s);
		Cow::Owned(out)
	}

	/// Reinterprets valid CESU-8 bytes as a [`JsStr`].
	///
	/// Callers must pass valid CESU-8: [`as_str`](Self::as_str) and
	/// [`JsString::into_string_lossy`] rely on it for `from_utf8_unchecked`.
	/// Public slicing checks code unit boundaries via `check_range`.
	#[inline(always)]
	const fn from_bytes(bytes: &[u8]) -> &Self {
		// SAFETY: #[repr(transparent)] over [u8].
		unsafe { &*(bytes as *const [u8] as *const Self) }
	}

	/// Returns the underlying CESU-8 byte slice.
	pub fn as_bytes(&self) -> &[u8] {
		&self.0
	}

	/// Borrows this string as UTF-8 if it contains no surrogates.
	///
	/// Returns `None` for any string containing unpaired surrogates or
	/// supplementary characters (stored as surrogate pairs).
	pub fn as_str(&self) -> Option<&str> {
		let surrogate = match memchr::memchr(0xED, &self.0) {
			None => false,
			// surrogate: `0xED` + `0xA0..=0xBF` (bit 5 set)
			Some(at) => {
				let rest = &self.0[at..];
				let mask = |lead| 0u8.wrapping_sub(u8::from(lead == 0xED));
				rest
					.iter()
					.zip(&rest[1..])
					.fold(0, |any, (&lead, &next)| any | (mask(lead) & next))
					& 0x20
					!= 0
			}
		};
		// SAFETY: `self` is valid CESU-8 (type invariant), and CESU-8 without
		//         surrogates is UTF-8.
		(!surrogate).then(|| unsafe { std::str::from_utf8_unchecked(&self.0) })
	}

	/// Converts this string to UTF-8.
	///
	/// Borrows without allocating when valid UTF-8; otherwise combines valid
	/// surrogate pairs into supplementary characters and replaces unpaired
	/// surrogates with `U+FFFD` ([`char::REPLACEMENT_CHARACTER`]).
	pub fn to_string_lossy(&self) -> Cow<'_, str> {
		match self.as_str() {
			Some(s) => Cow::Borrowed(s),
			None => Cow::Owned(
				self
					.code_points()
					.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
					.collect(),
			),
		}
	}

	/// Returns `true` if the string has a byte length of zero.
	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Returns the length in CESU-8 bytes (not UTF-16 code units).
	pub fn len(&self) -> usize {
		self.0.len()
	}

	/// Returns the length in UTF-16 code units, like JS `s.length`.
	pub fn len_units(&self) -> usize {
		// units = bytes - continuation bytes; SWAR over 8-byte words
		let (words, tail) = self.0.as_chunks::<8>();
		let words: usize =
			words.iter().map(|&w| continuations(u64::from_le_bytes(w)) as usize).sum();
		let tail = tail.iter().filter(|&&b| is_continuation(b)).count();
		self.len() - words - tail
	}

	/// Returns an iterator over the UTF-16 code units of this string.
	pub fn units(&self) -> impl Iterator<Item = u16> + '_ {
		let mut at = 0;
		std::iter::from_fn(move || {
			let (unit, len) = self.unit_at(at)?;
			at += len;
			Some(unit)
		})
	}

	/// Returns an iterator over the code points of this string, like JS
	/// `[...s]`. An unpaired surrogate is yielded as `Err`.
	pub fn code_points(&self) -> impl Iterator<Item = Result<char, u16>> + '_ {
		char::decode_utf16(self.units()).map(|c| c.map_err(|e| e.unpaired_surrogate()))
	}

	/// Returns the code unit at index `pos` as a string, like JS
	/// `s.charAt(pos)`. Returns an empty string if `pos` is out of range.
	///
	/// `pos` is a UTF-16 code unit index converted like JS: `NaN` is `0` and
	/// fractions are truncated. Finding the unit takes `O(pos)` time; use
	/// [`split_units`](Self::split_units) to visit every unit.
	pub fn char_at(&self, pos: f64) -> &Self {
		match self.unit_offset_js(pos) {
			Some(at) => {
				let (_, len) = self.unit_at(at).expect("a code unit");
				&self[at..at + len]
			}
			None => Self::lit(""),
		}
	}

	/// Returns the code unit at index `pos`, like JS `s.charCodeAt(pos)`.
	/// Returns `NaN` if `pos` is out of range.
	///
	/// `pos` is converted like [`char_at`](Self::char_at); finding the unit
	/// takes `O(pos)` time. Use [`units`](Self::units) to visit every unit.
	pub fn char_code_at(&self, pos: f64) -> f64 {
		let unit = self.unit_offset_js(pos).and_then(|at| self.unit_at(at));
		unit.map_or(f64::NAN, |(unit, _)| f64::from(unit))
	}

	/// Returns the code point at code unit index `pos`, like JS
	/// `s.codePointAt(pos)`. Returns `None` (JS `undefined`) if `pos` is out of
	/// range.
	///
	/// A high surrogate followed by a low surrogate yields the combined
	/// supplementary code point. Otherwise yields the code unit itself, so an
	/// unpaired surrogate, or `pos` pointing at the low half of a pair, yields
	/// the surrogate value.
	///
	/// `pos` is converted like [`char_at`](Self::char_at); finding the unit
	/// takes `O(pos)` time. Use [`code_points`](Self::code_points) to visit
	/// every code point.
	pub fn code_point_at(&self, pos: f64) -> Option<u32> {
		let at = self.unit_offset_js(pos)?;
		let (unit, len) = self.unit_at(at).expect("a code unit");
		if (0xD800..0xDC00).contains(&unit)
			&& let Some((low @ 0xDC00..=0xDFFF, _)) = self.unit_at(at + len)
		{
			let high = u32::from(unit - 0xD800);
			return Some(0x10000 + (high << 10 | u32::from(low - 0xDC00)));
		}
		Some(u32::from(unit))
	}

	/// Returns the subslice for byte `range`, or `None` if out of bounds,
	/// inverted, or not aligned to code unit boundaries.
	pub fn get(&self, range: Range<usize>) -> Option<&Self> {
		(range.start <= range.end
			&& range.end <= self.len()
			&& self.is_boundary(range.start)
			&& self.is_boundary(range.end))
		.then(|| Self::from_bytes(&self.0[range]))
	}

	/// Returns `true` if byte offset `at` (`<= len`) starts a code unit or is
	/// the end of the string.
	fn is_boundary(&self, at: usize) -> bool {
		self.0.get(at).is_none_or(|&b| !is_continuation(b))
	}

	pub fn is_unit_boundary(&self, at: usize) -> bool {
		at <= self.len() && self.is_boundary(at)
	}

	pub fn floor_unit_boundary(&self, at: usize) -> usize {
		if at >= self.len() {
			return self.len();
		}
		let mut at = at;
		while !self.is_boundary(at) {
			at -= 1;
		}
		at
	}

	/// Returns the subslice for byte `range`.
	///
	/// Every slicing path that is reachable from safe code goes through this
	/// check: `as_str` hands the bytes to `from_utf8_unchecked`, so a slice
	/// that splits a code unit would be undefined behavior.
	///
	/// # Panics
	///
	/// Panics if the range is inverted, out of bounds, or either bound does
	/// not lie on a code unit boundary.
	#[track_caller]
	fn check_range(&self, range: Range<usize>) -> &Self {
		match self.get(range.clone()) {
			Some(s) => s,
			None => slice_error_fail(self, range),
		}
	}

	/// Returns the byte index of the first occurrence of `pat`, if any.
	pub fn find<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<usize> {
		match pat.as_ref().as_bytes() {
			&[b] => memchr::memchr(b, &self.0),
			// avoid `memmem` setup for short patterns
			pat @ &[first, ..] if pat.len() <= 8 => memchr::memchr_iter(first, &self.0)
				.find(|&at| self.0[at..].starts_with(pat)),
			pat => memchr::memmem::find(&self.0, pat),
		}
	}

	/// Returns the byte index of the last occurrence of `pat`, if any.
	pub fn rfind<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<usize> {
		match pat.as_ref().as_bytes() {
			&[b] => memchr::memrchr(b, &self.0),
			// avoid `memmem` setup for short patterns
			pat @ &[first, ..] if pat.len() <= 8 => memchr::memrchr_iter(first, &self.0)
				.find(|&at| self.0[at..].starts_with(pat)),
			pat => memchr::memmem::rfind(&self.0, pat),
		}
	}

	/// Returns `true` if `pat` occurs anywhere in this string.
	pub fn contains<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.find(pat).is_some()
	}

	/// Returns `true` if this string begins with `pat`.
	pub fn starts_with<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.0.starts_with(&pat.as_ref().0)
	}

	/// Returns `true` if this string ends with `pat`.
	pub fn ends_with<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.0.ends_with(&pat.as_ref().0)
	}

	/// Returns the remainder after removing prefix `pat`, or `None` if absent.
	pub fn strip_prefix<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		self.0.strip_prefix(&pat.as_ref().0).map(Self::from_bytes)
	}

	/// Returns the remainder after removing suffix `pat`, or `None` if absent.
	pub fn strip_suffix<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		self.0.strip_suffix(&pat.as_ref().0).map(Self::from_bytes)
	}

	/// Returns an iterator over substrings separated by the delimiter `pat`,
	/// like JS `s.split(pat)`.
	///
	/// An empty `pat` splits into one-code-unit substrings, like
	/// [`split_units`](Self::split_units): surrogate pairs are split in two,
	/// and an empty string yields nothing.
	pub fn split<'a, P: AsRef<Self> + ?Sized>(&'a self, pat: &'a P) -> JsSplit<'a> {
		JsSplit { rest: Some(self), pat: pat.as_ref() }
	}

	/// Returns an iterator over one-code-unit substrings, like JS
	/// `s.split('')`.
	pub fn split_units(&self) -> impl Iterator<Item = &Self> + '_ {
		let mut starts = self.unit_starts().peekable();
		std::iter::from_fn(move || {
			let at = starts.next()?;
			let end = starts.peek().copied().unwrap_or(self.len());
			Some(&self[at..end])
		})
	}

	/// Splits on the first occurrence of `pat`, returning the prefix and suffix.
	pub fn split_once<P: AsRef<Self> + ?Sized>(
		&self,
		pat: &P,
	) -> Option<(&Self, &Self)> {
		let len = pat.as_ref().len();
		self.find(pat).map(|at| (&self[..at], &self[at + len..]))
	}

	/// Splits on the last occurrence of `pat`, returning the prefix and suffix.
	pub fn rsplit_once<P: AsRef<Self> + ?Sized>(
		&self,
		pat: &P,
	) -> Option<(&Self, &Self)> {
		let len = pat.as_ref().len();
		self.rfind(pat).map(|at| (&self[..at], &self[at + len..]))
	}

	/// Returns a subslice with leading and trailing JavaScript whitespace
	/// removed.
	#[inline]
	pub fn trim(&self) -> &Self {
		&self[self.trim_range()]
	}

	/// Returns a subslice with leading JavaScript whitespace removed.
	#[inline]
	pub fn trim_start(&self) -> &Self {
		let bytes = &self.0;
		let mut start = 0;
		while let Some(&b) = bytes.get(start) {
			if b < 0x80 {
				if !super::is_ascii_whitespace(b) {
					break;
				}
				start += 1;
			} else if let Some((unit, len)) = self.unit_at(start)
				&& super::is_whitespace(unit)
			{
				start += len;
			} else {
				break;
			}
		}
		&self[start..]
	}

	/// Returns a subslice with trailing JavaScript whitespace removed.
	#[inline]
	pub fn trim_end(&self) -> &Self {
		let bytes = &self.0;
		let mut end = bytes.len();
		while end > 0 {
			let b = bytes[end - 1];
			if b < 0x80 {
				if !super::is_ascii_whitespace(b) {
					break;
				}
				end -= 1;
			} else if let Some((unit, len)) = self.unit_before(end)
				&& super::is_whitespace(unit)
			{
				end -= len;
			} else {
				break;
			}
		}
		&self[..end]
	}

	/// Returns the byte range [`trim`](Self::trim) keeps.
	#[inline]
	pub fn trim_range(&self) -> Range<usize> {
		let rest = self.trim_start();
		let start = self.len() - rest.len();
		start..start + rest.trim_end().len()
	}

	/// Replaces all non-overlapping occurrences of `from` with `to`, following
	/// JavaScript `String.prototype.replaceAll` semantics.
	///
	/// Expands `$` replacement patterns (`$$`, `$&`, `` $` ``, `$'`) in `to`.
	pub fn replace_all<P: AsRef<Self> + ?Sized, Q: AsRef<Self> + ?Sized>(
		&self,
		from: &P,
		to: &Q,
	) -> JsString {
		let mut out = JsString::new();
		self.push_replace_all(&mut out, from, to);
		out
	}

	/// Returns the lowercase equivalent of this string as a new [`JsString`],
	/// preserving unpaired surrogates.
	pub fn to_lowercase(&self) -> JsString {
		let mut out = JsString::with_capacity(self.len());
		self.push_lowercase(&mut out);
		out
	}

	/// Returns the uppercase equivalent of this string as a new [`JsString`],
	/// preserving unpaired surrogates.
	pub fn to_uppercase(&self) -> JsString {
		let mut out = JsString::with_capacity(self.len());
		self.push_uppercase(&mut out);
		out
	}

	/// Returns `true` if this string has no unpaired surrogates, so it is valid
	/// UTF-16, like JS `s.isWellFormed()`.
	///
	/// Unlike [`as_str`](Self::as_str), surrogate pairs (supplementary
	/// characters) are valid.
	pub fn is_valid_utf16(&self) -> bool {
		self.lone_surrogate(0).is_none()
	}

	/// Replaces each unpaired surrogate with `U+FFFD`
	/// ([`char::REPLACEMENT_CHARACTER`]), like JS `s.toWellFormed()`.
	///
	/// Borrows without allocating when the string is already valid UTF-16.
	pub fn to_valid_utf16(&self) -> Cow<'_, Self> {
		if self.is_valid_utf16() {
			return Cow::Borrowed(self);
		}
		let mut out = JsString::with_capacity(self.len());
		self.push_valid_utf16(&mut out);
		Cow::Owned(out)
	}

	/// Appends `self` with all occurrences of `from` replaced by `to` onto `out`.
	pub(crate) fn push_replace_all<P: AsRef<Self> + ?Sized, Q: AsRef<Self> + ?Sized>(
		&self,
		out: &mut JsString,
		from: &P,
		to: &Q,
	) {
		let from = from.as_ref();
		let to = to.as_ref();
		if !from.is_empty() && !to.contains("$") {
			out.reserve(self.len());
			let mut last = 0;
			if self.len() <= 256 || from.len() == 1 {
				let first = from.0[0];
				let mut at = 0;
				while let Some(found) = memchr::memchr(first, &self.0[at..]) {
					let start = at + found;
					if from.len() == 1 || self.0[start..].starts_with(&from.0) {
						out.push_str(&self[last..start]);
						out.push_str(to);
						last = start + from.len();
						at = last;
					} else {
						at = start + 1;
					}
				}
			} else {
				for start in memchr::memmem::find_iter(&self.0, &from.0) {
					out.push_str(&self[last..start]);
					out.push_str(to);
					last = start + from.len();
				}
			}
			out.push_str(&self[last..]);
			return;
		}
		Replacer::new(self, from).push(out, to);
	}

	/// Appends the lowercase equivalent of this string onto `out`.
	pub(crate) fn push_lowercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_lowercase, u8::to_ascii_lowercase);
	}

	/// Appends the uppercase equivalent of this string onto `out`.
	pub(crate) fn push_uppercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_uppercase, u8::to_ascii_uppercase);
	}

	/// Appends this string onto `out` with each unpaired surrogate replaced by
	/// `U+FFFD`.
	pub(crate) fn push_valid_utf16(&self, out: &mut JsString) {
		let mut last = 0;
		while let Some(at) = self.lone_surrogate(last) {
			out.push_str(&self[last..at]);
			out.push_unit(0xFFFD);
			last = at + 3; // surrogates are 3 bytes
		}
		out.push_str(&self[last..]);
	}

	/// Decodes the UTF-16 code unit starting at byte offset `at`, returning
	/// `(unit, byte_len)`.
	fn unit_at(&self, at: usize) -> Option<(u16, usize)> {
		let bytes = &self.0;
		let lead = *bytes.get(at)?;
		Some(match lead {
			..0x80 => (u16::from(lead), 1),
			// 2-byte lead (`at` is a boundary)
			0x80..0xE0 => {
				(u16::from(lead & 0x1F) << 6 | u16::from(bytes[at + 1] & 0x3F), 2)
			}
			_ => (
				u16::from(lead & 0x0F) << 12
					| u16::from(bytes[at + 1] & 0x3F) << 6
					| u16::from(bytes[at + 2] & 0x3F),
				3,
			),
		})
	}

	/// Returns an iterator over the byte offsets where each code unit starts.
	fn unit_starts(&self) -> impl Iterator<Item = usize> + '_ {
		(0..self.0.len()).filter(|&at| !is_continuation(self.0[at]))
	}

	/// Byte offset where the code unit at index `index` starts; `None` if out
	/// of range.
	///
	/// `O(index)`: CESU-8 units are 1–3 bytes, so unit starts must be counted.
	fn unit_offset(&self, index: usize) -> Option<usize> {
		let bytes = &self.0;
		// ASCII prefix: unit index = byte offset
		if index < bytes.len() && bytes[..=index].is_ascii() {
			return Some(index);
		}
		// SWAR: skip 8-byte words whose unit starts all come before `index`
		let mut left = index; // unit starts still to pass
		let mut at = 0;
		while let Some(word) = bytes.get(at..at + 8) {
			let w = u64::from_le_bytes(word.try_into().expect("8 bytes"));
			let starts = 8 - continuations(w) as usize;
			if starts > left {
				break;
			}
			left -= starts;
			at += 8;
		}
		// target lies in this word or the tail
		for (offset, &b) in bytes[at..].iter().enumerate() {
			if !is_continuation(b) {
				if left == 0 {
					return Some(at + offset);
				}
				left -= 1;
			}
		}
		None
	}

	/// Byte offset of the code unit at JS index `pos` (`ToIntegerOrInfinity`);
	/// `None` if out of range.
	fn unit_offset_js(&self, pos: f64) -> Option<usize> {
		let pos = super::to_int_or_inf(pos);
		// `as` saturates `+inf` and huge values to `usize::MAX`: out of range
		if pos < 0.0 { None } else { self.unit_offset(pos as usize) }
	}

	/// Byte offset of the first unpaired surrogate at or after byte `from`.
	fn lone_surrogate(&self, from: usize) -> Option<usize> {
		let bytes = &self.0;
		let mut at = from;
		// every surrogate starts with `0xED`; so does `U+D000..=U+D7FF`
		while let Some(found) = memchr::memchr(0xED, &bytes[at..]) {
			let lead = at + found;
			match bytes[lead + 1] {
				// high: valid only if a low surrogate follows
				0xA0..=0xAF => {
					let paired = bytes.get(lead + 3) == Some(&0xED)
						&& bytes.get(lead + 4).is_some_and(|b| (0xB0..=0xBF).contains(b));
					if !paired {
						return Some(lead);
					}
					at = lead + 6;
				}
				// low not consumed by a preceding high
				0xB0..=0xBF => return Some(lead),
				// `U+D000..=U+D7FF`: not a surrogate
				_ => at = lead + 3,
			}
		}
		None
	}

	/// Decodes the UTF-16 code unit ending at byte offset `end`, returning
	/// `(unit, byte_len)`.
	fn unit_before(&self, end: usize) -> Option<(u16, usize)> {
		// CESU-8 units are at most 3 bytes
		let start =
			(end.saturating_sub(3)..end).rev().find(|&at| !is_continuation(self.0[at]))?;
		self.unit_at(start)
	}

	/// Push case-mapped text; keep lone surrogates
	fn push_case(
		&self,
		out: &mut JsString,
		map: fn(&str) -> String,
		ascii: fn(&u8) -> u8,
	) {
		out.reserve(self.len());
		if self.0.is_ascii() {
			out.0.extend(self.0.iter().map(ascii));
			return;
		}
		if let Some(s) = self.as_str() {
			out.push_utf8(&map(s));
			return;
		}
		let mut run = String::new();
		for point in self.code_points() {
			match point {
				Ok(c) => run.push(c),
				Err(unit) => {
					out.push_utf8(&map(&run));
					run.clear();
					out.push_unit(unit);
				}
			}
		}
		out.push_utf8(&map(&run));
	}
}

#[inline(always)]
fn is_continuation(b: u8) -> bool {
	b & 0xC0 == 0x80
}

#[inline(always)]
fn continuations(w: u64) -> u32 {
	(w & !(w << 1) & 0x8080_8080_8080_8080).count_ones()
}

/// Panics with the reason [`JsStr::check_range`] rejected `range`.
#[cold]
#[inline(never)]
#[track_caller]
fn slice_error_fail(s: &JsStr, range: Range<usize>) -> ! {
	let Range { start, end } = range;
	if start > end {
		panic!("slice index starts at {start} but ends at {end}");
	}
	if end > s.len() {
		panic!("byte index {end} is out of bounds of a {}-byte string", s.len());
	}
	let at = if s.is_boundary(start) { end } else { start };
	panic!("byte index {at} is not a code unit boundary");
}

/// An owned, growable JavaScript (UTF-16) string encoded in CESU-8.
///
/// Dereferences to [`JsStr`]; see its documentation for encoding and indexing
/// details.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsString(Vec<u8>);

impl Deref for JsString {
	type Target = JsStr;

	/// View as `JsStr`
	fn deref(&self) -> &JsStr {
		JsStr::from_bytes(&self.0)
	}
}

impl From<&str> for JsString {
	/// UTF-8 `&str` -> CESU-8 string
	fn from(s: &str) -> Self {
		JsStr::from_utf8(s).into_owned()
	}
}

impl From<String> for JsString {
	fn from(s: String) -> Self {
		if s.as_bytes().iter().fold(0, |max, &b| max.max(b)) < 0xF0 {
			Self(s.into_bytes())
		} else {
			Self::from(s.as_str())
		}
	}
}

impl From<&JsStr> for JsString {
	fn from(s: &JsStr) -> Self {
		s.to_owned()
	}
}

impl From<Cow<'_, JsStr>> for JsString {
	fn from(s: Cow<'_, JsStr>) -> Self {
		s.into_owned()
	}
}

impl PartialEq<str> for JsString {
	fn eq(&self, other: &str) -> bool {
		**self == *other
	}
}

impl FromIterator<u16> for JsString {
	fn from_iter<I: IntoIterator<Item = u16>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

impl FromIterator<char> for JsString {
	fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

impl<'a> FromIterator<&'a JsStr> for JsString {
	fn from_iter<I: IntoIterator<Item = &'a JsStr>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

impl Extend<u16> for JsString {
	fn extend<I: IntoIterator<Item = u16>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		self.reserve(iter.size_hint().0);
		iter.for_each(|unit| self.push_unit(unit));
	}
}

impl Extend<char> for JsString {
	fn extend<I: IntoIterator<Item = char>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		self.reserve(iter.size_hint().0);
		iter.for_each(|c| self.push_char(c));
	}
}

impl<'a> Extend<&'a JsStr> for JsString {
	fn extend<I: IntoIterator<Item = &'a JsStr>>(&mut self, iter: I) {
		iter.into_iter().for_each(|s| self.push_str(s));
	}
}

impl std::fmt::Write for JsString {
	fn write_str(&mut self, s: &str) -> std::fmt::Result {
		self.push_utf8(s);
		Ok(())
	}

	fn write_char(&mut self, c: char) -> std::fmt::Result {
		self.push_char(c);
		Ok(())
	}
}

impl std::fmt::Display for JsString {
	/// Same as `JsStr` display
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Display::fmt(&**self, f)
	}
}

impl std::fmt::Debug for JsString {
	/// Same as `JsStr` debug
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Debug::fmt(&**self, f)
	}
}

impl JsString {
	/// Creates a new empty [`JsString`].
	pub const fn new() -> Self {
		Self(Vec::new())
	}

	/// Creates a new empty [`JsString`] with at least the given byte capacity.
	pub fn with_capacity(capacity: usize) -> Self {
		Self(Vec::with_capacity(capacity))
	}

	/// Appends a [`JsStr`] slice onto the end of this string.
	pub fn push_str<S: AsRef<JsStr> + ?Sized>(&mut self, s: &S) {
		self.0.extend_from_slice(&s.as_ref().0);
	}

	/// Appends a Unicode scalar value, encoding supplementary characters as a
	/// CESU-8 surrogate pair.
	pub fn push_char(&mut self, c: char) {
		for unit in c.encode_utf16(&mut [0; 2]) {
			self.push_unit(*unit);
		}
	}

	/// Appends a UTF-8 `&str`, re-encoding supplementary characters as CESU-8
	/// surrogate pairs.
	pub fn push_utf8(&mut self, s: &str) {
		let mut rest = s;
		while let Some(at) = rest.bytes().position(|b| b >= 0xF0) {
			self.0.extend_from_slice(&rest.as_bytes()[..at]);
			self.push_char(rest[at..].chars().next().expect("a supplementary character"));
			rest = &rest[at + 4..];
		}
		self.0.extend_from_slice(rest.as_bytes());
	}

	/// Appends `bytes` decoded as UTF-8, replacing invalid sequences with
	/// `U+FFFD`, like Node `buf.toString()`.
	pub fn push_utf8_lossy(&mut self, bytes: &[u8]) {
		self.reserve(bytes.len());
		self.push_utf8(&String::from_utf8_lossy(bytes));
	}

	/// Appends a single UTF-16 code unit (including unpaired surrogates) as 1–3
	/// CESU-8 bytes.
	pub fn push_unit(&mut self, unit: u16) {
		match unit {
			..0x80 => self.0.push(unit as u8),
			0x80..0x800 => self
				.0
				.extend_from_slice(&[0xC0 | (unit >> 6) as u8, 0x80 | (unit & 0x3F) as u8]),
			_ => self.0.extend_from_slice(&[
				0xE0 | (unit >> 12) as u8,
				0x80 | (unit >> 6 & 0x3F) as u8,
				0x80 | (unit & 0x3F) as u8,
			]),
		}
	}

	/// Truncates this string to empty while retaining allocated capacity.
	pub fn clear(&mut self) {
		self.0.clear();
	}

	/// Shortens this string to `len` bytes.
	///
	/// Has no effect if `len` is greater than or equal to the current length,
	/// like [`String::truncate`].
	///
	/// # Panics
	///
	/// Panics if `len` does not lie on a code unit boundary.
	#[track_caller]
	pub fn truncate(&mut self, len: usize) {
		if len < self.len() {
			self.check_range(len..len);
			self.0.truncate(len);
		}
	}

	/// Replaces the specified byte `range` with `s`.
	///
	/// # Panics
	///
	/// Panics if the range is inverted, out of bounds, or either bound does not
	/// lie on a code unit boundary.
	#[track_caller]
	pub fn replace_range<S: AsRef<JsStr> + ?Sized>(
		&mut self,
		range: Range<usize>,
		s: &S,
	) {
		self.check_range(range.clone());
		self.0.splice(range, s.as_ref().0.iter().copied());
	}

	/// Splits the string at byte index `at`, returning `[at..]` and keeping
	/// `[..at]`.
	///
	/// # Panics
	///
	/// Panics if `at` is out of bounds or does not lie on a code unit boundary.
	#[track_caller]
	pub fn split_off(&mut self, at: usize) -> Self {
		self.check_range(at..at);
		Self(self.0.split_off(at))
	}

	/// Consumes this string and converts it to a UTF-8 [`String`].
	///
	/// Reuses the buffer without reallocating when valid UTF-8; otherwise
	/// decodes surrogate pairs and replaces unpaired surrogates with `U+FFFD`.
	pub fn into_string_lossy(self) -> String {
		if self.as_str().is_some() {
			// SAFETY: verified valid UTF-8 by as_str.
			return unsafe { String::from_utf8_unchecked(self.0) };
		}
		self.to_string_lossy().into_owned()
	}

	/// Reserves capacity for at least `additional` more bytes.
	pub fn reserve(&mut self, additional: usize) {
		self.0.reserve(additional);
	}

	/// Returns this string's capacity in bytes.
	pub fn capacity(&self) -> usize {
		self.0.capacity()
	}

	/// Returns a mutable reference to the underlying CESU-8 byte buffer.
	///
	/// Callers must preserve the CESU-8 encoding invariant.
	pub(crate) fn as_mut_vec(&mut self) -> &mut Vec<u8> {
		&mut self.0
	}
}

/// Iterator over substrings separated by a delimiter, created by
/// [`JsStr::split`].
#[derive(Clone, Debug)]
pub struct JsSplit<'a> {
	rest: Option<&'a JsStr>,
	pat: &'a JsStr,
}

impl std::iter::FusedIterator for JsSplit<'_> {}

impl<'a> Iterator for JsSplit<'a> {
	type Item = &'a JsStr;

	/// Next part; last part = rest
	fn next(&mut self) -> Option<&'a JsStr> {
		let rest = self.rest?;
		if self.pat.is_empty() {
			// `find("")` never advance
			let Some((_, len)) = rest.unit_at(0) else {
				self.rest = None;
				return None;
			};
			self.rest = Some(&rest[len..]);
			return Some(&rest[..len]);
		}
		match rest.split_once(self.pat) {
			Some((part, rest)) => {
				self.rest = Some(rest);
				Some(part)
			}
			None => self.rest.take(),
		}
	}
}

/// Pre-indexed pattern matches in a [`JsStr`] for repeated `replaceAll`
/// substitution.
pub(crate) struct Replacer<'a> {
	s: &'a JsStr,
	len: usize,
	hits: Vec<usize>,
}

impl<'a> Replacer<'a> {
	/// Locates all non-overlapping occurrences of `from` in `s`.
	///
	/// An empty `from` matches at every UTF-16 code unit boundary.
	pub fn new(s: &'a JsStr, from: &JsStr) -> Self {
		let hits = if from.is_empty() {
			s.unit_starts().chain([s.len()]).collect()
		} else if s.len() <= 256 {
			// avoid `memmem` setup for short `s`
			let mut hits = Vec::new();
			let mut at = 0;
			while let Some(found) = memchr::memchr(from.0[0], &s.0[at..]) {
				let start = at + found;
				if s.0[start..].starts_with(&from.0) {
					hits.push(start);
					at = start + from.len();
				} else {
					at = start + 1;
				}
			}
			hits
		} else {
			memchr::memmem::find_iter(&s.0, &from.0).collect()
		};
		Self { s, len: from.len(), hits }
	}

	/// Returns `true` if the pattern has no matches.
	pub fn is_empty(&self) -> bool {
		self.hits.is_empty()
	}

	/// Appends `s` with every matched occurrence replaced by `to` onto `out`.
	pub fn push(&self, out: &mut JsString, to: &JsStr) {
		let s = self.s;
		let dollars = to.contains("$");
		out.0.reserve(s.len() - self.hits.len() * self.len + self.hits.len() * to.len());
		let mut last = 0;
		for &at in &self.hits {
			out.push_str(&s[last..at]);
			last = at + self.len;
			if !dollars {
				out.push_str(to);
				continue;
			}
			let mut rest = to;
			while let Some(dollar) = rest.find("$") {
				out.push_str(&rest[..dollar]);
				let next = rest.0.get(dollar + 1);
				out.push_str(match next {
					Some(b'&') => &s[at..last],
					Some(b'`') => &s[..at],
					Some(b'\'') => &s[last..],
					// `$$` and unknown `$` emit `$`
					_ => JsStr::lit("$"),
				});
				// skip `$` escape char if matched
				rest = &rest
					[dollar + 1 + usize::from(next.is_some_and(|b| b"$&`'".contains(b)))..];
			}
			out.push_str(rest);
		}
		out.push_str(&s[last..]);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const ITERATIONS: usize = if cfg!(miri) { 50 } else { 5_000 };
	const UNIT_STEP: usize = if cfg!(miri) { 257 } else { 1 };
	const SEARCH: &[u16] = &[0x61, 0x62, 0xE9, 0x20AC, 0xD83D, 0xDE00];
	const EDGES: &[u16] = &[
		0x0000, 0x007F, 0x0080, 0x07FF, 0x0800, 0xD000, 0xD7FF, 0xD800, 0xDBFF, 0xDC00,
		0xDFFF, 0xE000, 0xFFFF,
	];
	const JS_WHITESPACE: &[u16] = &[
		0x0009, 0x000A, 0x000B, 0x000C, 0x000D, 0x0020, 0x00A0, 0x1680, 0x2000, 0x2001,
		0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200A, 0x2028,
		0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF,
	];

	fn utf16(s: &str) -> Vec<u16> {
		s.encode_utf16().collect()
	}

	fn units(s: &JsStr) -> Vec<u16> {
		s.units().collect()
	}

	fn all_units() -> impl Iterator<Item = u16> {
		(0..=u16::MAX).step_by(UNIT_STEP).chain(EDGES.iter().copied())
	}

	fn unit_index(s: &JsStr, at: usize) -> usize {
		s.get(0..at).expect("a code unit boundary").len_units()
	}

	fn parts<'a>(split: impl Iterator<Item = &'a JsStr>) -> Vec<Vec<u16>> {
		split.take(64).map(units).collect()
	}

	fn js_string(units: &[u16]) -> JsString {
		units.iter().copied().collect()
	}

	fn js_index(pos: f64, len: usize) -> Option<usize> {
		let pos = if pos.is_nan() { 0.0 } else { pos.trunc() };
		(0.0..len as f64).contains(&pos).then_some(pos as usize)
	}

	fn code_point_at_ref(u: &[u16], pos: f64) -> Option<u32> {
		let i = js_index(pos, u.len())?;
		let (high, low) = (u[i], u.get(i + 1).copied());
		match low {
			Some(low @ 0xDC00..=0xDFFF) if (0xD800..0xDC00).contains(&high) => Some(
				0x10000 + ((u32::from(high) - 0xD800) << 10 | (u32::from(low) - 0xDC00)),
			),
			_ => Some(u32::from(high)),
		}
	}

	fn valid_utf16_ref(u: &[u16]) -> Vec<u16> {
		char::decode_utf16(u.iter().copied())
			.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
			.flat_map(|c| c.encode_utf16(&mut [0; 2]).to_vec())
			.collect()
	}

	fn matches_ref(hay: &[u16], pat: &[u16]) -> Vec<usize> {
		(0..=hay.len()).filter(|&i| hay[i..].starts_with(pat)).collect()
	}

	fn split_ref(hay: &[u16], pat: &[u16]) -> Vec<Vec<u16>> {
		if pat.is_empty() {
			return hay.iter().map(|&unit| vec![unit]).collect();
		}
		let (mut parts, mut last, mut i) = (Vec::new(), 0, 0);
		while i + pat.len() <= hay.len() {
			if hay[i..].starts_with(pat) {
				parts.push(hay[last..i].to_vec());
				i += pat.len();
				last = i;
			} else {
				i += 1;
			}
		}
		parts.push(hay[last..].to_vec());
		parts
	}

	fn substitute_ref(hay: &[u16], at: usize, len: usize, to: &[u16]) -> Vec<u16> {
		let mut out = Vec::new();
		let mut i = 0;
		while i < to.len() {
			match (to[i], to.get(i + 1)) {
				(0x24, Some(0x24)) => out.push(0x24),
				(0x24, Some(0x26)) => out.extend_from_slice(&hay[at..at + len]),
				(0x24, Some(0x60)) => out.extend_from_slice(&hay[..at]),
				(0x24, Some(0x27)) => out.extend_from_slice(&hay[at + len..]),
				(unit, _) => {
					out.push(unit);
					i += 1;
					continue;
				}
			}
			i += 2;
		}
		out
	}

	fn replace_all_ref(hay: &[u16], from: &[u16], to: &[u16]) -> Vec<u16> {
		let mut out = Vec::new();
		let (mut last, mut i) = (0, 0);
		while i <= hay.len() {
			if hay[i..].starts_with(from) {
				out.extend_from_slice(&hay[last..i]);
				out.extend(substitute_ref(hay, i, from.len(), to));
				last = i + from.len();
				// an empty match still advances one unit
				i += from.len().max(1);
			} else {
				i += 1;
			}
		}
		out.extend_from_slice(&hay[last.min(hay.len())..]);
		out
	}

	struct Rng(u64);

	impl Rng {
		fn new() -> Self {
			Self(0x9E37_79B9_7F4A_7C15)
		}

		fn text(&mut self, max_len: usize) -> Vec<u16> {
			let ascii = self.below(2) == 0;
			let len = self.below(max_len + 1);
			(0..len)
				.map(|_| {
					if ascii && self.below(10) < 8 {
						0x61 + self.below(26) as u16
					} else {
						EDGES[self.below(EDGES.len())]
					}
				})
				.collect()
		}

		fn next(&mut self) -> u64 {
			self.0 ^= self.0 << 13;
			self.0 ^= self.0 >> 7;
			self.0 ^= self.0 << 17;
			self.0
		}

		fn pick(&mut self, alphabet: &[u16], max_len: usize) -> Vec<u16> {
			let len = self.below(max_len + 1);
			(0..len).map(|_| alphabet[self.below(alphabet.len())]).collect()
		}

		fn below(&mut self, n: usize) -> usize {
			(self.next() >> 8) as usize % n
		}

		fn slice_of(&mut self, hay: &[u16], max_len: usize) -> Vec<u16> {
			let start = self.below(hay.len() + 1);
			let len = self.below((hay.len() - start).min(max_len) + 1);
			hay[start..start + len].to_vec()
		}
	}

	#[test]
	fn unit_boundaries() {
		// `a` | `€` = E2 82 AC | `😀` = ED A0 BD ED B8 80 (10 bytes)
		let s = JsString::from("a€😀");
		let boundaries: Vec<usize> =
			(0..=12).filter(|&at| s.is_unit_boundary(at)).collect();
		assert_eq!(boundaries, [0, 1, 4, 7, 10]);
		let floors: Vec<usize> = (0..=12).map(|at| s.floor_unit_boundary(at)).collect();
		assert_eq!(floors, [0, 1, 1, 1, 4, 4, 4, 7, 7, 7, 10, 10, 10]);
		let before: Vec<_> = boundaries.iter().map(|&end| s.unit_before(end)).collect();
		let expected = [
			None,
			Some((0x61, 1)),
			Some((0x20AC, 3)),
			Some((0xD83D, 3)),
			Some((0xDE00, 3)),
		];
		assert_eq!(before, expected);
		let empty = JsStr::lit("");
		assert!(empty.is_unit_boundary(0));
		assert!(!empty.is_unit_boundary(1));
		assert_eq!(empty.floor_unit_boundary(5), 0);
	}

	#[test]
	fn strip_suffix() {
		let s = JsString::from("key.json");
		assert_eq!(s.strip_suffix(".json").map(units), Some(utf16("key")));
		assert_eq!(s.strip_suffix(".txt"), None);
		assert_eq!(s.strip_suffix("").map(units), Some(utf16("key.json")));
		assert_eq!(s.strip_suffix(&s).map(units), Some(vec![]));
		let pair = JsString::from("a😀");
		assert_eq!(
			pair.strip_suffix(&js_string(&[0xDE00])).map(units),
			Some(vec![0x61, 0xD83D])
		);
	}

	#[test]
	fn conversions() {
		use std::fmt::Write;
		// `u16` keeps lone surrogates; `char` encodes surrogate pairs
		let s: JsString = [0x61, 0xD83D, 0xDE00, 0xD800].into_iter().collect();
		assert_eq!(units(&s), [0x61, 0xD83D, 0xDE00, 0xD800]);
		let s: JsString = "a😀b".chars().collect();
		assert_eq!(s.as_bytes(), b"a\xED\xA0\xBD\xED\xB8\x80b");
		let s: JsString = JsString::from("a,b,c").split(",").collect();
		assert_eq!(s, *"abc");
		let mut s = JsString::from("x");
		s.extend("yé".chars());
		s.extend([0xDC00]);
		s.extend([JsStr::lit("z")]);
		assert_eq!(units(&s), [0x78, 0x79, 0xE9, 0xDC00, 0x7A]);
		// BMP-only `String` reuses its allocation
		let text = String::from("héllo");
		let ptr = text.as_ptr();
		let s = JsString::from(text);
		assert_eq!(s.as_bytes().as_ptr(), ptr);
		assert_eq!(JsString::from(String::from("a😀")), JsString::from("a😀"));
		assert_eq!(JsString::from(JsStr::lit("q")), *"q");
		assert_eq!(JsString::from(JsStr::from_utf8("😀")), JsString::from("😀"));
		assert_eq!(JsString::from(Cow::Borrowed(JsStr::lit("w"))), *"w");
		let owned = String::from("é€");
		let s: &JsStr = owned.as_ref();
		assert_eq!(units(s), utf16("é€"));
		// `PartialEq<str>` compares bytes
		let abc = JsString::from("abc");
		assert!(abc == *"abc");
		assert!(abc != *"abd");
		// `write!` re-encodes supplementary characters
		let mut s = JsString::new();
		let (n, emoji) = (42, "😀");
		write!(s, "{n}-{emoji}").unwrap();
		s.write_char('😀').unwrap();
		assert_eq!(s, JsString::from("42-😀😀"));
		let bytes: &[u8] = s.as_ref();
		assert_eq!(bytes, s.as_bytes());
		let bytes: &[u8] = AsRef::<[u8]>::as_ref(&*s);
		assert_eq!(bytes.len(), 15);
		let mut s = JsString::new();
		s.reserve(100);
		assert!(s.capacity() >= 100);
	}

	#[test]
	fn js_split_traits() {
		let s = JsString::from("a,b");
		let mut split = s.split(",");
		assert_eq!(format!("{split:?}"), r#"JsSplit { rest: Some("a,b"), pat: "," }"#);
		let copy = split.clone();
		assert_eq!(split.by_ref().count(), 2);
		assert_eq!(split.next(), None);
		assert_eq!(split.next(), None);
		assert_eq!(copy.map(units).collect::<Vec<_>>(), [utf16("a"), utf16("b")]);
	}

	#[test]
	fn unit_index_matches_spec() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let u = rng.text(40);
			let s = js_string(&u);
			assert_eq!(s.len_units(), u.len(), "{s:?}");
			let edges = [f64::NAN, -0.5, 0.5, f64::INFINITY, f64::NEG_INFINITY, 1e300];
			for pos in (-2..u.len() as i32 + 2).map(f64::from).chain(edges) {
				let unit = js_index(pos, u.len()).map(|i| u[i]);
				assert_eq!(units(s.char_at(pos)), Vec::from_iter(unit), "{s:?}[{pos}]");
				match unit {
					Some(unit) => assert_eq!(s.char_code_at(pos), f64::from(unit)),
					None => assert!(s.char_code_at(pos).is_nan(), "{s:?}[{pos}]"),
				}
				assert_eq!(
					s.code_point_at(pos),
					code_point_at_ref(&u, pos),
					"{s:?}[{pos}]"
				);
			}
		}
	}

	#[test]
	fn len_units_counts_every_unit() {
		for unit in all_units() {
			assert_eq!(js_string(&[unit]).len_units(), 1, "{unit:#x}");
		}
		for len in 0..=40 {
			let u: Vec<u16> = EDGES.iter().copied().cycle().take(len).collect();
			assert_eq!(js_string(&u).len_units(), len);
		}
	}

	#[test]
	fn valid_utf16_matches_spec() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let u = rng.text(24);
			let s = js_string(&u);
			let fixed = valid_utf16_ref(&u);
			assert_eq!(s.is_valid_utf16(), fixed == u, "{s:?}");
			let out = s.to_valid_utf16();
			assert_eq!(matches!(out, Cow::Borrowed(_)), fixed == u, "{s:?}");
			assert_eq!(units(&out), fixed, "{s:?}");
			assert!(out.is_valid_utf16());
		}
		// `U+D000..=U+D7FF` are not surrogates
		assert!(js_string(&[0xD7FF, 0xD000]).is_valid_utf16());
		assert!(JsString::from("😀").is_valid_utf16());
	}

	#[test]
	fn slicing_rejects_mid_unit() {
		use std::hint::black_box;
		use std::panic::catch_unwind;
		/// `€` = E2 82 AC
		fn euro() -> JsString {
			JsString::from("€")
		}
		let cases: &[(&str, fn())] = &[
			("index", || _ = black_box(&euro()[0..2])),
			("index from", || _ = black_box(&euro()[1..])),
			("index to", || _ = black_box(&euro()[..2])),
			("index past end", || _ = black_box(&euro()[0..4])),
			("index inverted", || {
				let (start, end) = black_box((3, 0));
				_ = black_box(&euro()[start..end]);
			}),
			("truncate", || euro().truncate(1)),
			("replace_range", || euro().replace_range(1..2, "x")),
			("split_off", || _ = euro().split_off(1)),
			("as_ref", || _ = black_box::<&JsStr>("😀".as_ref())),
			("as_ref String", || _ = black_box::<&JsStr>(String::from("😀").as_ref())),
			("lit", || _ = black_box(JsStr::lit(black_box("😀")))),
		];
		for &(name, case) in cases {
			assert!(catch_unwind(case).is_err(), "{name} did not panic");
		}
		let mut s = euro();
		s.truncate(99);
		assert_eq!(s, euro());
	}

	#[test]
	#[should_panic(expected = "byte index 2 is not a code unit boundary")]
	fn slice_mid_unit_message() {
		_ = std::hint::black_box(&JsString::from("€")[0..2]);
	}

	#[test]
	#[should_panic(expected = "byte index 4 is out of bounds of a 3-byte string")]
	fn slice_out_of_bounds_message() {
		_ = std::hint::black_box(&JsString::from("€")[0..4]);
	}

	#[test]
	#[should_panic(expected = "slice index starts at 3 but ends at 1")]
	fn slice_inverted_message() {
		let (start, end) = std::hint::black_box((3, 1));
		_ = std::hint::black_box(&JsString::from("€")[start..end]);
	}

	#[test]
	fn get_checks_boundaries() {
		let s = JsString::from("a€😀");
		let starts = [0, 1, 4, 7, 10];
		for start in 0..=11 {
			for end in 0..=11 {
				let ok = start <= end && starts.contains(&start) && starts.contains(&end);
				assert_eq!(s.get(start..end).is_some(), ok, "{start}..{end}");
			}
		}
	}

	#[test]
	fn split_matches_spec() {
		let cases = [(",a,", ","), ("", ","), ("", ""), ("aaa", "aa"), ("a😀b", "")];
		for (text, pat) in cases {
			let s = JsString::from(text);
			assert_eq!(
				parts(s.split(&JsString::from(pat))),
				split_ref(&utf16(text), &utf16(pat)),
				"{text:?}.split({pat:?})"
			);
		}
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let hay = rng.pick(SEARCH, 30);
			let pat =
				if rng.below(2) == 0 { rng.slice_of(&hay, 3) } else { rng.pick(SEARCH, 2) };
			let s = js_string(&hay);
			assert_eq!(
				parts(s.split(&js_string(&pat))),
				split_ref(&hay, &pat),
				"{s:?} / {pat:x?}"
			);
			assert_eq!(parts(s.split("")), parts(s.split_units()));
		}
	}

	#[test]
	fn as_str_detects_surrogates() {
		for unit in all_units() {
			let surrogate = (0xD800..=0xDFFF).contains(&unit);
			let s = js_string(&[0xD7FF, unit, 0x61]);
			assert_eq!(s.as_str().is_none(), surrogate, "{unit:#x}");
			if let Some(text) = s.as_str() {
				assert_eq!(text.as_bytes(), s.as_bytes());
			}
		}
		let mut u = vec![0xD000; 40];
		assert!(js_string(&u).as_str().is_some());
		u.push(0xDFFF);
		assert!(js_string(&u).as_str().is_none());
		// CESU-8 bytes are not UTF-8
		assert!(JsString::from("😀").as_str().is_none());
	}

	#[test]
	fn unit_encoding() {
		for unit in all_units() {
			let s = js_string(&[unit]);
			let width = match unit {
				..0x80 => 1,
				0x80..0x800 => 2,
				_ => 3,
			};
			assert_eq!(s.len(), width, "{unit:#x}");
			assert_eq!(units(&s), [unit]);
			let point = char::from_u32(u32::from(unit)).ok_or(unit);
			assert_eq!(s.code_points().collect::<Vec<_>>(), [point]);
			if let Ok(c) = point {
				assert_eq!(s.as_bytes(), c.encode_utf8(&mut [0; 4]).as_bytes());
			}
		}
		for text in ["", "plain", "é€", "😀", "a😀b😀", "\u{10FFFF}", "\u{FFFF}\u{10000}"]
		{
			let s = JsStr::from_utf8(text);
			assert_eq!(units(&s), utf16(text), "{text:?}");
			assert_eq!(s.to_string_lossy(), text);
			assert_eq!(s.into_owned().into_string_lossy(), text);
		}
		assert!(matches!(JsStr::from_utf8("é€"), Cow::Borrowed(_)));
		assert!(matches!(JsStr::from_utf8("😀"), Cow::Owned(_)));
		// unpaired surrogates and invalid UTF-8 become `U+FFFD`
		let s = js_string(&[0x61, 0xDC00, 0xD800, 0x62]);
		assert_eq!(s.into_string_lossy(), "a\u{FFFD}\u{FFFD}b");
		let mut s = JsString::new();
		s.push_utf8_lossy(b"a\xFFb");
		assert_eq!(s, *"a\u{FFFD}b");
	}

	#[test]
	fn search_matches_reference() {
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let hay = rng.pick(SEARCH, 40);
			let pat = if rng.below(2) == 0 {
				rng.slice_of(&hay, 12)
			} else {
				rng.pick(SEARCH, 12)
			};
			let (s, p) = (js_string(&hay), js_string(&pat));
			let hits = matches_ref(&hay, &pat);
			let at = |byte: usize| unit_index(&s, byte);
			assert_eq!(s.find(&p).map(at), hits.first().copied(), "{s:?} / {p:?}");
			assert_eq!(s.rfind(&p).map(at), hits.last().copied(), "{s:?} / {p:?}");
			assert_eq!(s.contains(&p), !hits.is_empty());
			assert_eq!(s.starts_with(&p), hay.starts_with(&pat));
			assert_eq!(s.ends_with(&p), hay.ends_with(&pat));
			assert_eq!(
				s.strip_prefix(&p).map(units),
				hay.strip_prefix(pat.as_slice()).map(<[u16]>::to_vec)
			);
			let halves = |&i: &usize| (hay[..i].to_vec(), hay[i + pat.len()..].to_vec());
			let pair = |(a, b): (&JsStr, &JsStr)| (units(a), units(b));
			assert_eq!(s.split_once(&p).map(pair), hits.first().map(halves));
			assert_eq!(s.rsplit_once(&p).map(pair), hits.last().map(halves));
		}
	}

	#[test]
	fn trim_matches_js_whitespace() {
		let extra = JS_WHITESPACE.iter().copied().chain([0x0085]);
		for unit in all_units().chain(extra) {
			let ws = JS_WHITESPACE.contains(&unit);
			let s = js_string(&[unit, unit, 0x78, unit, unit]);
			let full = units(&s);
			let kept =
				|range: Range<usize>| if ws { full[range].to_vec() } else { full.clone() };
			assert_eq!(units(s.trim_start()), kept(2..5), "{unit:#x}");
			assert_eq!(units(s.trim_end()), kept(0..3), "{unit:#x}");
			assert_eq!(units(s.trim()), kept(2..3), "{unit:#x}");
			assert_eq!(&s[s.trim_range()], s.trim());
		}
		let all = js_string(JS_WHITESPACE);
		assert!(all.trim().is_empty());
		assert!(all.trim_start().is_empty());
		assert!(all.trim_end().is_empty());
		assert_eq!(units(JsString::from("\u{3000}😀\u{3000}").trim()), utf16("😀"));
	}

	#[test]
	fn replace_all_matches_reference() {
		// `$`, `&`, `` ` ``, `'`, `1`, `<` build every `$` form
		let to_units = [0x61, 0xE9, 0xD83D, 0x24, 0x24, 0x26, 0x60, 0x27, 0x31, 0x3C];
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS / 5 {
			let hay = rng.pick(SEARCH, 300);
			let from = match rng.below(8) {
				0 => Vec::new(),
				1..4 => rng.slice_of(&hay, 3),
				_ => rng.pick(SEARCH, 2),
			};
			let to = rng.pick(&to_units, 4);
			let (s, f, t) = (js_string(&hay), js_string(&from), js_string(&to));
			let out = s.replace_all(&f, &t);
			assert_eq!(units(&out), replace_all_ref(&hay, &from, &to), "{f:?} -> {t:?}");

			let replacer = Replacer::new(&s, &f);
			assert_eq!(replacer.is_empty(), matches_ref(&hay, &from).is_empty());
			let mut direct = JsString::new();
			replacer.push(&mut direct, &t);
			assert_eq!(direct, out);
		}
	}

	#[test]
	fn case_mapping_preserves_lone_surrogates() {
		let runs = ["AΣ", "Bß", "x"];
		let join = |map: fn(&str) -> String| {
			let [a, b, c] = runs.map(|run| utf16(&map(run)));
			[a, vec![0xD800], b, vec![0xDC00], c].concat()
		};
		let s = js_string(&join(str::to_owned));
		assert_eq!(units(&s.to_lowercase()), join(str::to_lowercase));
		assert_eq!(units(&s.to_uppercase()), join(str::to_uppercase));
		// ASCII fast path, borrowed UTF-8 path (no surrogates), and empty
		for text in ["Hello, World! 123", "Straße ΑΣ", ""] {
			let s = JsStr::from_utf8(text);
			assert_eq!(s.to_lowercase(), JsString::from(text.to_lowercase()));
			assert_eq!(s.to_uppercase(), JsString::from(text.to_uppercase()));
		}
	}

	#[test]
	fn ordering_matches_utf16() {
		// UTF-8 would sort `U+FFFF` (EF ..) below `😀` (F0 ..)
		let emoji = JsString::from("😀");
		assert!(js_string(&[0xFFFF]) > emoji);
		let mut rng = Rng::new();
		for _ in 0..ITERATIONS {
			let (a, b) = (rng.pick(EDGES, 4), rng.pick(EDGES, 4));
			assert_eq!(js_string(&a).cmp(&js_string(&b)), a.cmp(&b), "{a:x?} / {b:x?}");
			assert_eq!(js_string(&a) == js_string(&b), a == b);
		}
	}

	#[test]
	fn debug_and_display() {
		let s = js_string(&[0x61, 0x22, 0xD800, 0xD83D, 0xDE00, 0x0A]);
		assert_eq!(format!("{s:?}"), r#""a\"\u{d800}😀\n""#);
		assert_eq!(format!("{s}"), "a\"\u{FFFD}😀\n");
		assert_eq!(format!("{:?}", &*s), format!("{s:?}"));
	}

	#[test]
	fn js_string_editing() {
		// `a` | `€` (3 bytes) | `😀` (6 bytes) | `b`
		let mut s = JsString::from("a€😀b");
		let tail = s.split_off(4);
		assert_eq!((units(&s), units(&tail)), (utf16("a€"), utf16("😀b")));
		s.replace_range(1..4, "xy");
		assert_eq!(s, *"axy");
		s.push_str(&tail);
		assert_eq!(units(&s), utf16("axy😀b"));
		s.truncate(3);
		s.push_utf8("😀");
		assert_eq!(units(&s), utf16("axy😀"));

		let low = s.split_off(6);
		assert_eq!(
			(units(&s), units(&low)),
			(vec![0x61, 0x78, 0x79, 0xD83D], vec![0xDE00])
		);
		// appending ASCII keeps valid CESU-8
		s.as_mut_vec().extend_from_slice(b"!");
		assert_eq!(units(&s), [0x61, 0x78, 0x79, 0xD83D, 0x21]);
		s.clear();
		assert!(s.is_empty());
	}
}
