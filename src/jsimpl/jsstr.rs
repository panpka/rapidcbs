//! JavaScript UTF-16 strings stored in CESU-8.
//!
//! JavaScript strings are sequences of 16-bit UTF-16 code units, which may
//! contain unpaired surrogates (`0xD800..=0xDFFF`). Rust's [`str`] requires
//! valid UTF-8 and cannot store unpaired surrogates directly.
//!
//! This module stores UTF-16 code units in CESU-8, an encoding that uses the
//! 1–3 byte UTF-8 bit layout for every 16-bit code unit:
//! - `0x0000..=0x007F` (ASCII): 1 byte (`0xxxxxxx`).
//! - `0x0080..=0x07FF`: 2 bytes (`110xxxxx 10xxxxxx`).
//! - `0x0800..=0xFFFF` (including surrogates `0xD800..=0xDFFF`): 3 bytes
//!   (`1110xxxx 10xxxxxx 10xxxxxx`).
//! - Supplementary characters (`U+10000..=U+10FFFF`): encoded as two 3-byte
//!   surrogate code units (6 bytes total), instead of a single 4-byte UTF-8
//!   sequence.
//!
//! # Key properties
//!
//! - **Zero-copy BMP interoperability**: Strings containing only BMP
//!   non-surrogate characters (`U+0000..=U+D7FF`, `U+E000..=U+FFFF`) have the
//!   exact same bytes in CESU-8 and UTF-8.
//! - **JavaScript ordering**: Because CESU-8 encodes each UTF-16 code unit in
//!   order-preserving form, raw bytewise equality and lexicographical ordering
//!   match JavaScript UTF-16 string comparison.
//! - **Byte offsets vs. code-unit indices**: Lengths (`len`), slice ranges, and
//!   search offsets (`find`, `rfind`) are in **CESU-8 bytes**. JavaScript-style
//!   index methods (`len_units`, `char_at`, `char_code_at`, `code_point_at`)
//!   use **UTF-16 code-unit indices**.
//! - **Code-unit boundaries**: Slicing is valid only at byte offsets where a
//!   UTF-16 code unit starts (or at `len`). Because a supplementary character
//!   is stored as two separate surrogate code units, a valid boundary exists
//!   between its high and low surrogates.
//!
//! # Main types
//!
//! - [`JsStr`]: Borrowed CESU-8 string slice (analogous to [`str`]).
//! - [`JsString`]: Owned, growable CESU-8 string (analogous to [`String`]).
//! - [`JsSplit`]: Iterator over substrings returned by [`JsStr::split`].
//! - [`Replacer`]: Pre-indexed match table for repeated `replaceAll`
//!   substitutions.

use std::borrow::{Borrow, Cow};
use std::ops::{Deref, Index, Range, RangeFrom, RangeTo};

/// A borrowed slice of a JavaScript (UTF-16) string encoded in CESU-8.
///
/// Each UTF-16 code unit is stored in 1–3 bytes using the UTF-8 bit layout:
/// - BMP non-surrogates (`U+0000..=U+D7FF`, `U+E000..=U+FFFF`) have the same
///   bytes as standard UTF-8.
/// - Unpaired surrogates (`0xD800..=0xDFFF`) are stored as 3-byte sequences.
/// - Supplementary characters (`U+10000..=U+10FFFF`) are stored as two 3-byte
///   surrogate code units (6 bytes total), not as a 4-byte UTF-8 sequence.
///
/// Because CESU-8 preserves UTF-16 code-unit ordering, bytewise equality and
/// lexicographical ordering match JavaScript string comparison.
///
/// Lengths ([`len`](Self::len)), search offsets ([`find`](Self::find),
/// [`rfind`](Self::rfind)), and slice ranges are measured in **CESU-8 bytes**,
/// not UTF-16 code units. Use [`len_units`](Self::len_units) for the UTF-16
/// code-unit count (JavaScript `s.length`).
///
/// The owned counterpart is [`JsString`].
#[repr(transparent)]
#[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsStr([u8]);

/// Compares raw CESU-8 bytes directly against UTF-8 bytes.
///
/// Returns `true` only when both strings have identical bytes. Strings
/// containing supplementary characters (`U+10000` and above) always return
/// `false`, because CESU-8 encodes them as 6 bytes while UTF-8 encodes them as
/// 4 bytes.
impl PartialEq<str> for JsStr {
	/// Returns `true` if `self` and `other` have identical raw bytes.
	fn eq(&self, other: &str) -> bool {
		self.0 == *other.as_bytes()
	}
}

/// Slices a [`JsStr`] by a CESU-8 byte range (`start..end`).
///
/// # Panics
///
/// Panics if `range.start > range.end`, `range.end > self.len()`, or either
/// bound does not lie on a UTF-16 code-unit boundary.
impl Index<Range<usize>> for JsStr {
	type Output = JsStr;

	/// Returns the subslice for byte range `range`.
	#[inline]
	#[track_caller]
	fn index(&self, range: Range<usize>) -> &JsStr {
		self.check_range(range)
	}
}

/// Slices a [`JsStr`] from a CESU-8 byte offset to the end (`start..`).
///
/// # Panics
///
/// Panics if `range.start > self.len()` or `range.start` does not lie on a
/// UTF-16 code-unit boundary.
impl Index<RangeFrom<usize>> for JsStr {
	type Output = JsStr;

	/// Returns the subslice from byte offset `range.start` to the end.
	#[inline]
	#[track_caller]
	fn index(&self, range: RangeFrom<usize>) -> &JsStr {
		self.check_range(range.start..self.len())
	}
}

/// Slices a [`JsStr`] from the start to a CESU-8 byte offset (`..end`).
///
/// # Panics
///
/// Panics if `range.end > self.len()` or `range.end` does not lie on a UTF-16
/// code-unit boundary.
impl Index<RangeTo<usize>> for JsStr {
	type Output = JsStr;

	/// Returns the subslice from byte `0` to byte offset `range.end`.
	#[inline]
	#[track_caller]
	fn index(&self, range: RangeTo<usize>) -> &JsStr {
		self.check_range(0..range.end)
	}
}

/// Borrows a BMP-only [`str`] as a [`JsStr`] without allocating.
///
/// # Panics
///
/// Panics if `self` contains a supplementary character (`U+10000` or above),
/// because its 4-byte UTF-8 sequence is not valid CESU-8. Use
/// [`JsStr::from_utf8`] for arbitrary UTF-8 text.
impl AsRef<JsStr> for str {
	/// Reinterprets the UTF-8 bytes of `self` as a [`JsStr`].
	#[track_caller]
	fn as_ref(&self) -> &JsStr {
		assert!(self.bytes().all(|b| b < 0xF0), "supplementary character in {self:?}");
		JsStr::from_bytes(self.as_bytes())
	}
}

/// Borrows a BMP-only [`String`] as a [`JsStr`] without allocating.
///
/// # Panics
///
/// Panics if `self` contains a supplementary character (`U+10000` or above).
/// Use [`JsStr::from_utf8`] for arbitrary UTF-8 text.
impl AsRef<JsStr> for String {
	/// Delegates to `impl AsRef<JsStr> for str`.
	#[track_caller]
	fn as_ref(&self) -> &JsStr {
		self.as_str().as_ref()
	}
}

/// Identity borrow of a [`JsStr`].
impl AsRef<JsStr> for JsStr {
	/// Returns `self`.
	fn as_ref(&self) -> &JsStr {
		self
	}
}

/// Borrows an owned [`JsString`] as a [`JsStr`].
impl AsRef<JsStr> for JsString {
	/// Borrows the contents of `self` as a [`JsStr`].
	fn as_ref(&self) -> &JsStr {
		self
	}
}

/// Borrows the underlying CESU-8 bytes of a [`JsStr`].
impl AsRef<[u8]> for JsStr {
	/// Returns the underlying CESU-8 byte slice.
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

/// Borrows the underlying CESU-8 bytes of a [`JsString`].
impl AsRef<[u8]> for JsString {
	/// Returns the underlying CESU-8 byte slice.
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

/// Borrows a [`JsString`] as a [`JsStr`] for map lookups and generic APIs.
impl Borrow<JsStr> for JsString {
	/// Borrows the contents of `self` as a [`JsStr`].
	fn borrow(&self) -> &JsStr {
		self
	}
}

/// Creates an owned [`JsString`] by cloning the bytes of a [`JsStr`].
impl ToOwned for JsStr {
	type Owned = JsString;

	/// Allocates a new [`JsString`] containing a copy of `self`.
	fn to_owned(&self) -> JsString {
		JsString(self.0.to_vec())
	}
}

/// Formats a [`JsStr`] as UTF-8, replacing unpaired surrogates with `U+FFFD`.
impl std::fmt::Display for JsStr {
	/// Writes the lossy UTF-8 representation produced by
	/// [`JsStr::to_string_lossy`].
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.to_string_lossy())
	}
}

/// Formats a [`JsStr`] as a quoted debug string.
///
/// Valid Unicode scalar values (including decoded surrogate pairs) are escaped
/// with [`char::escape_debug`]. Unpaired surrogates are printed as `\u{xxxx}`
/// using lowercase hexadecimal.
impl std::fmt::Debug for JsStr {
	/// Writes a quoted debug representation of `self`.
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
	/// Because BMP non-surrogate characters have the same bytes in UTF-8 and
	/// CESU-8, this performs no allocation or copying.
	///
	/// # Panics
	///
	/// Panics (at compile time in `const` contexts, or at runtime otherwise) if
	/// `s` contains any supplementary character (`U+10000` or above, which
	/// starts with a UTF-8 byte `>= 0xF0`).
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
	/// - If `s` contains only BMP characters (all UTF-8 bytes `< 0xF0`), returns
	///   `Cow::Borrowed` directly over `s` with no allocation.
	/// - Otherwise, allocates a [`JsString`] and re-encodes each 4-byte UTF-8
	///   supplementary character as a 6-byte CESU-8 surrogate pair.
	pub fn from_utf8(s: &str) -> Cow<'_, Self> {
		if s.as_bytes().iter().fold(0, |max, &b| max.max(b)) < 0xF0 {
			return Cow::Borrowed(Self::from_bytes(s.as_bytes()));
		}
		// 4-byte UTF-8 expands to 6 bytes
		let mut out = JsString(Vec::with_capacity(s.len() + s.len() / 2));
		out.push_utf8(s);
		Cow::Owned(out)
	}

	/// Reinterprets a valid CESU-8 byte slice as a [`JsStr`].
	///
	/// # Invariants
	///
	/// Callers must pass valid CESU-8 bytes. Safe methods such as
	/// [`as_str`](Self::as_str) and [`JsString::into_string_lossy`] rely on this
	/// type invariant when calling `from_utf8_unchecked`. Public slicing enforces
	/// code-unit boundaries through [`check_range`](Self::check_range).
	#[inline(always)]
	const fn from_bytes(bytes: &[u8]) -> &Self {
		// SAFETY: #[repr(transparent)] over [u8].
		unsafe { &*(bytes as *const [u8] as *const Self) }
	}

	/// Returns the underlying CESU-8 byte slice.
	pub fn as_bytes(&self) -> &[u8] {
		&self.0
	}

	/// Borrows this string as a UTF-8 `&str` if it contains no surrogates.
	///
	/// Returns `None` if the string contains any surrogate code unit
	/// (`0xD800..=0xDFFF`), including both unpaired surrogates and paired
	/// surrogates representing supplementary characters.
	///
	/// # Implementation
	///
	/// In CESU-8, every surrogate code unit starts with byte `0xED` followed by
	/// a second byte in `0xA0..=0xBF` (where bit 5, `0x20`, is `1`). The only
	/// other code units starting with `0xED` are `U+D000..=U+D7FF`, whose second
	/// byte is in `0x80..=0x9F` (bit 5 is `0`). Because `0xED` can never appear
	/// as a continuation byte (`0x80..=0xBF`), checking whether any byte
	/// immediately after `0xED` has bit 5 set detects all surrogates in one
	/// branchless pass after the first `memchr(0xED)` hit.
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
	/// - If the string contains no surrogates (already valid UTF-8), returns
	///   `Cow::Borrowed` without allocating.
	/// - Otherwise, allocates a [`String`], combines valid surrogate pairs into
	///   supplementary characters, and replaces each unpaired surrogate with
	///   `U+FFFD` ([`char::REPLACEMENT_CHARACTER`]).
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

	/// Returns `true` if this string has length 0.
	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Returns the length in CESU-8 bytes (not UTF-16 code units).
	///
	/// Use [`len_units`](Self::len_units) to get the UTF-16 code-unit length
	/// matching JavaScript `s.length`.
	pub fn len(&self) -> usize {
		self.0.len()
	}

	/// Returns the length in UTF-16 code units, matching JavaScript `s.length`.
	///
	/// Runs in `O(self.len())` time by subtracting the number of CESU-8
	/// continuation bytes from the total byte length, using 8-byte SWAR counting
	/// over full words.
	pub fn len_units(&self) -> usize {
		// units = bytes - continuation bytes; SWAR over 8-byte words
		let (words, tail) = self.0.as_chunks::<8>();
		let words: usize =
			words.iter().map(|&w| continuations(u64::from_le_bytes(w)) as usize).sum();
		let tail = tail.iter().filter(|&&b| is_continuation(b)).count();
		self.len() - words - tail
	}

	/// Returns an iterator over the UTF-16 code units (`u16`) of this string.
	///
	/// Surrogate pairs are yielded as two separate `u16` values (high surrogate
	/// followed by low surrogate), and unpaired surrogates are yielded as-is.
	pub fn units(&self) -> impl Iterator<Item = u16> + '_ {
		let mut at = 0;
		std::iter::from_fn(move || {
			let (unit, len) = self.unit_at(at)?;
			at += len;
			Some(unit)
		})
	}

	/// Returns an iterator over the Unicode code points of this string, matching
	/// JavaScript `[...s]`.
	///
	/// Valid surrogate pairs are combined and yielded as `Ok(char)`. Each
	/// unpaired surrogate is yielded as `Err(u16)`.
	pub fn code_points(&self) -> impl Iterator<Item = Result<char, u16>> + '_ {
		char::decode_utf16(self.units()).map(|c| c.map_err(|e| e.unpaired_surrogate()))
	}

	/// Returns the single UTF-16 code unit at code-unit index `pos` as a
	/// [`JsStr`], matching JavaScript `s.charAt(pos)`.
	///
	/// Returns an empty string if `pos` is negative or `>= self.len_units()`.
	/// `pos` is converted using JavaScript `ToIntegerOrInfinity`: `NaN` becomes
	/// `0`, and fractional parts are truncated toward zero.
	///
	/// Locating the code unit takes `O(pos)` time. Use
	/// [`split_units`](Self::split_units) instead when visiting every code unit.
	pub fn char_at(&self, pos: f64) -> &Self {
		match self.unit_offset_js(pos) {
			Some(at) => {
				let (_, len) = self.unit_at(at).expect("a code unit");
				&self[at..at + len]
			}
			None => Self::lit(""),
		}
	}

	/// Returns the UTF-16 code unit at code-unit index `pos` as an `f64`,
	/// matching JavaScript `s.charCodeAt(pos)`.
	///
	/// Returns `f64::NAN` if `pos` is negative or `>= self.len_units()`. `pos`
	/// is converted using JavaScript `ToIntegerOrInfinity`, just like
	/// [`char_at`](Self::char_at).
	///
	/// Locating the code unit takes `O(pos)` time. Use [`units`](Self::units)
	/// instead when visiting every code unit.
	pub fn char_code_at(&self, pos: f64) -> f64 {
		let unit = self.unit_offset_js(pos).and_then(|at| self.unit_at(at));
		unit.map_or(f64::NAN, |(unit, _)| f64::from(unit))
	}

	/// Returns the Unicode code point starting at UTF-16 code-unit index `pos`,
	/// matching JavaScript `s.codePointAt(pos)`.
	///
	/// Returns `None` (JavaScript `undefined`) if `pos` is negative or
	/// `>= self.len_units()`.
	///
	/// - If `pos` points to a high surrogate (`0xD800..=0xDBFF`) immediately
	///   followed by a low surrogate (`0xDC00..=0xDFFF`), returns the combined
	///   supplementary code point (`0x10000..=0x10FFFF`).
	/// - Otherwise, returns the single UTF-16 code unit at `pos` as `u32`. This
	///   means an unpaired surrogate, or `pos` pointing directly at the low
	///   surrogate of a pair, returns that surrogate value itself.
	///
	/// `pos` is converted using JavaScript `ToIntegerOrInfinity`, just like
	/// [`char_at`](Self::char_at). Locating the code unit takes `O(pos)` time.
	/// Use [`code_points`](Self::code_points) instead when visiting every code
	/// point.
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

	/// Returns the subslice for CESU-8 byte `range`, or `None` if `range` is
	/// invalid.
	///
	/// Returns `None` when `range.start > range.end`, `range.end > self.len()`,
	/// or either bound does not lie on a UTF-16 code-unit boundary.
	pub fn get(&self, range: Range<usize>) -> Option<&Self> {
		(range.start <= range.end
			&& range.end <= self.len()
			&& self.is_boundary(range.start)
			&& self.is_boundary(range.end))
		.then(|| Self::from_bytes(&self.0[range]))
	}

	/// Returns `true` if byte offset `at` starts a code unit or equals
	/// `self.len()`.
	///
	/// # Preconditions
	///
	/// Callers must check `at <= self.len()` before relying on this helper,
	/// because any `at >= self.len()` returns `true` (`self.0.get(at)` is
	/// `None`). Public callers should use
	/// [`is_unit_boundary`](Self::is_unit_boundary).
	fn is_boundary(&self, at: usize) -> bool {
		self.0.get(at).is_none_or(|&b| !is_continuation(b))
	}

	/// Returns `true` if byte offset `at` lies on a UTF-16 code-unit boundary.
	///
	/// Analogous to [`str::is_char_boundary`], except boundaries are between
	/// CESU-8-encoded UTF-16 code units rather than Unicode scalar values:
	/// - `0` and `self.len()` are always valid boundaries.
	/// - An offset between the high and low surrogates of a supplementary
	///   character is a valid boundary.
	/// - Offsets inside a 2-byte or 3-byte code unit, and offsets `> self.len()`,
	///   return `false`.
	pub fn is_unit_boundary(&self, at: usize) -> bool {
		at <= self.len() && self.is_boundary(at)
	}

	/// Finds the largest UTF-16 code-unit boundary less than or equal to byte
	/// offset `at`.
	///
	/// Analogous to [`str::floor_char_boundary`]:
	/// - If `at >= self.len()`, returns `self.len()`.
	/// - If `at` is already a code-unit boundary, returns `at`.
	/// - Otherwise, steps backward by 1 or 2 bytes to the start of the code unit
	///   containing byte `at`.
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

	/// Returns the CESU-8 byte offset of the first occurrence of `pat`, or
	/// `None` if `pat` is not found.
	///
	/// Because CESU-8 is self-synchronizing (lead bytes and continuation bytes
	/// use disjoint byte ranges), any returned offset is guaranteed to be a
	/// valid UTF-16 code-unit boundary. An empty `pat` matches at byte `0`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn find<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<usize> {
		match pat.as_ref().as_bytes() {
			&[b] => memchr::memchr(b, &self.0),
			// avoid `memmem` setup for short patterns
			pat @ &[first, ..] if pat.len() <= 8 => memchr::memchr_iter(first, &self.0)
				.find(|&at| self.0[at..].starts_with(pat)),
			pat => memchr::memmem::find(&self.0, pat),
		}
	}

	/// Returns the CESU-8 byte offset of the last occurrence of `pat`, or `None`
	/// if `pat` is not found.
	///
	/// Any returned offset is guaranteed to be a valid UTF-16 code-unit
	/// boundary. An empty `pat` matches at `self.len()`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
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
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn contains<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.find(pat).is_some()
	}

	/// Returns `true` if this string begins with `pat`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn starts_with<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.0.starts_with(&pat.as_ref().0)
	}

	/// Returns `true` if this string ends with `pat`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn ends_with<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> bool {
		self.0.ends_with(&pat.as_ref().0)
	}

	/// Returns the remaining subslice after removing prefix `pat`, or `None` if
	/// this string does not start with `pat`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn strip_prefix<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		self.0.strip_prefix(&pat.as_ref().0).map(Self::from_bytes)
	}

	/// Returns the remaining subslice after removing suffix `pat`, or `None` if
	/// this string does not end with `pat`.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn strip_suffix<P: AsRef<Self> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		self.0.strip_suffix(&pat.as_ref().0).map(Self::from_bytes)
	}

	/// Returns an iterator over substrings separated by delimiter `pat`,
	/// matching JavaScript `s.split(pat)`.
	///
	/// - When `pat` is non-empty, splits on non-overlapping occurrences from
	///   left to right. If `self` is empty, yields one empty slice `[""]`.
	/// - When `pat` is empty, splits into one-code-unit substrings like
	///   [`split_units`](Self::split_units): surrogate pairs are split into two
	///   separate 1-unit slices, and an empty string yields no items.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn split<'a, P: AsRef<Self> + ?Sized>(&'a self, pat: &'a P) -> JsSplit<'a> {
		let pat = pat.as_ref();
		// `"".split("")` is `[]`, not `[""]`
		let rest = (!(pat.is_empty() && self.is_empty())).then_some(self);
		JsSplit { rest, pat }
	}

	/// Returns an iterator over one-UTF-16-code-unit substrings, matching
	/// JavaScript `s.split('')`.
	///
	/// Each supplementary character yields two 1-unit slices (its high surrogate
	/// followed by its low surrogate). An empty string yields no items.
	pub fn split_units(&self) -> impl Iterator<Item = &Self> + '_ {
		let mut starts = self.unit_starts().peekable();
		std::iter::from_fn(move || {
			let at = starts.next()?;
			let end = starts.peek().copied().unwrap_or(self.len());
			Some(&self[at..end])
		})
	}

	/// Splits this string on the first occurrence of `pat`, returning
	/// `Some((before, after))`, or `None` if `pat` is not found.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn split_once<P: AsRef<Self> + ?Sized>(
		&self,
		pat: &P,
	) -> Option<(&Self, &Self)> {
		let len = pat.as_ref().len();
		self.find(pat).map(|at| {
			(self.slice_trusted(0..at), self.slice_trusted(at + len..self.len()))
		})
	}

	/// Splits this string on the last occurrence of `pat`, returning
	/// `Some((before, after))`, or `None` if `pat` is not found.
	///
	/// # Panics
	///
	/// Panics if `pat` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`].
	pub fn rsplit_once<P: AsRef<Self> + ?Sized>(
		&self,
		pat: &P,
	) -> Option<(&Self, &Self)> {
		let len = pat.as_ref().len();
		self.rfind(pat).map(|at| {
			(self.slice_trusted(0..at), self.slice_trusted(at + len..self.len()))
		})
	}

	/// Returns a subslice with leading and trailing JavaScript whitespace
	/// removed, matching JavaScript `s.trim()`.
	///
	/// Unlike Rust's [`str::trim`], JavaScript whitespace includes vertical tab
	/// (`U+000B`) and BOM (`U+FEFF`), and excludes NEXT LINE (`U+0085`).
	#[inline]
	pub fn trim(&self) -> &Self {
		self.slice_trusted(self.trim_range())
	}

	/// Returns a subslice with leading JavaScript whitespace removed, matching
	/// JavaScript `s.trimStart()`.
	///
	/// Uses the same whitespace definition as [`trim`](Self::trim).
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
		// `start` advanced by whole code units
		self.slice_trusted(start..self.len())
	}

	/// Returns a subslice with trailing JavaScript whitespace removed, matching
	/// JavaScript `s.trimEnd()`.
	///
	/// Uses the same whitespace definition as [`trim`](Self::trim).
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
		// `end` moved back by whole code units
		self.slice_trusted(0..end)
	}

	/// Returns the CESU-8 byte range kept by [`trim`](Self::trim), so that
	/// `&self[self.trim_range()] == self.trim()`.
	#[inline]
	pub fn trim_range(&self) -> Range<usize> {
		let rest = self.trim_start();
		let start = self.len() - rest.len();
		start..start + rest.trim_end().len()
	}

	/// Replaces all non-overlapping occurrences of `from` with `to`, matching
	/// JavaScript `s.replaceAll(from, to)`.
	///
	/// - If `from` is empty, inserts `to` at every UTF-16 code-unit boundary
	///   (before the first unit, between every pair of units, and after the last
	///   unit).
	/// - Expands JavaScript `$` replacement patterns in `to`:
	///   - `$$` inserts a literal `$`.
	///   - `$&` inserts the matched substring.
	///   - `` $` `` inserts the portion of `self` before the match.
	///   - `$'` inserts the portion of `self` after the match.
	///   - Any other `$` (including a trailing `$`) is kept literally.
	///
	/// # Panics
	///
	/// Panics if `from` or `to` is a `&str` or `&String` containing a
	/// supplementary character (`U+10000` or above), via [`AsRef<JsStr>`].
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
	/// preserving unpaired surrogates unchanged.
	pub fn to_lowercase(&self) -> JsString {
		let mut out = JsString::with_capacity(self.len());
		self.push_lowercase(&mut out);
		out
	}

	/// Returns the uppercase equivalent of this string as a new [`JsString`],
	/// preserving unpaired surrogates unchanged.
	pub fn to_uppercase(&self) -> JsString {
		let mut out = JsString::with_capacity(self.len());
		self.push_uppercase(&mut out);
		out
	}

	/// Returns `true` if this string contains no unpaired surrogates, matching
	/// JavaScript `s.isWellFormed()`.
	///
	/// Unlike [`as_str`](Self::as_str), valid surrogate pairs (supplementary
	/// characters) are allowed and return `true`.
	pub fn is_valid_utf16(&self) -> bool {
		self.lone_surrogate(0).is_none()
	}

	/// Replaces every unpaired surrogate with `U+FFFD`
	/// ([`char::REPLACEMENT_CHARACTER`]), matching JavaScript `s.toWellFormed()`.
	///
	/// - If the string is already valid UTF-16, returns `Cow::Borrowed` without
	///   allocating.
	/// - Valid surrogate pairs are preserved as CESU-8 surrogate pairs.
	pub fn to_valid_utf16(&self) -> Cow<'_, Self> {
		if self.is_valid_utf16() {
			return Cow::Borrowed(self);
		}
		let mut out = JsString::with_capacity(self.len());
		self.push_valid_utf16(&mut out);
		Cow::Owned(out)
	}

	/// Appends `self` with all non-overlapping occurrences of `from` replaced by
	/// `to` onto `out`.
	///
	/// Follows the same JavaScript `replaceAll` rules as
	/// [`replace_all`](Self::replace_all). When `from` is non-empty and `to`
	/// contains no `$`, writes directly in a single pass without building a
	/// [`Replacer`] match table.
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

	/// Appends the lowercase equivalent of `self` onto `out`, preserving
	/// unpaired surrogates unchanged.
	pub(crate) fn push_lowercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_lowercase, u8::to_ascii_lowercase);
	}

	/// Appends the uppercase equivalent of `self` onto `out`, preserving
	/// unpaired surrogates unchanged.
	pub(crate) fn push_uppercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_uppercase, u8::to_ascii_uppercase);
	}

	/// Appends `self` onto `out` with every unpaired surrogate replaced by
	/// `U+FFFD` ([`char::REPLACEMENT_CHARACTER`]).
	pub(crate) fn push_valid_utf16(&self, out: &mut JsString) {
		let mut last = 0;
		while let Some(at) = self.lone_surrogate(last) {
			out.push_str(&self[last..at]);
			out.push_unit(0xFFFD);
			last = at + 3; // surrogates are 3 bytes
		}
		out.push_str(&self[last..]);
	}

	/// Decodes the UTF-16 code unit starting at CESU-8 byte offset `at`.
	///
	/// Returns `Some((unit, byte_len))`, where `byte_len` is `1`, `2`, or `3`,
	/// or `None` if `at >= self.len()`.
	///
	/// # Preconditions
	///
	/// `at` must lie on a UTF-16 code-unit boundary (or be `>= self.len()`).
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

	/// Returns an iterator over the CESU-8 byte offsets where each UTF-16 code
	/// unit begins.
	fn unit_starts(&self) -> impl Iterator<Item = usize> + '_ {
		(0..self.0.len()).filter(|&at| !is_continuation(self.0[at]))
	}

	/// Converts a UTF-16 code-unit `index` to its starting CESU-8 byte offset.
	///
	/// Returns `None` if `index >= self.len_units()`.
	///
	/// # Implementation
	///
	/// Runs in `O(index)` time because CESU-8 code units are 1–3 bytes wide:
	/// 1. **ASCII prefix fast path**: If `bytes[..=index]` is all ASCII, each
	///    code unit is 1 byte, so the byte offset equals `index`.
	/// 2. **SWAR skip**: Processes 8-byte words via [`continuations`], skipping
	///    whole words whose code-unit starts all precede `index`.
	/// 3. **Tail scan**: Scans the remaining bytes one by one to find the exact
	///    starting byte offset.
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

	/// Converts a JavaScript floating-point code-unit index `pos` to its
	/// starting CESU-8 byte offset.
	///
	/// Applies JavaScript `ToIntegerOrInfinity` (`NaN` becomes `0.0`,
	/// fractions are truncated toward zero) and returns `None` if the result is
	/// negative or `>= self.len_units()`.
	fn unit_offset_js(&self, pos: f64) -> Option<usize> {
		let pos = super::to_int_or_inf(pos);
		// `as` saturates `+inf` and huge values to `usize::MAX`: out of range
		if pos < 0.0 { None } else { self.unit_offset(pos as usize) }
	}

	/// Returns the CESU-8 byte offset of the first unpaired surrogate at or
	/// after byte offset `from`, or `None` if none exists.
	///
	/// # Preconditions
	///
	/// `from` must lie on a UTF-16 code-unit boundary (`<= self.len()`).
	///
	/// # Implementation
	///
	/// Uses `memchr(0xED)` to jump directly to 3-byte code units in
	/// `U+D000..=U+DFFF`, then inspects the second byte:
	/// - `0xA0..=0xAF`: high surrogate (`0xD800..=0xDBFF`). Skips 6 bytes if
	///   immediately followed by a low surrogate (`0xED` + `0xB0..=0xBF`);
	///   otherwise returns its offset.
	/// - `0xB0..=0xBF`: low surrogate (`0xDC00..=0xDFFF`) not preceded by a
	///   high surrogate; returns its offset immediately.
	/// - `0x80..=0x9F`: non-surrogate (`U+D000..=U+D7FF`); skips 3 bytes.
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

	/// Decodes the UTF-16 code unit ending immediately before CESU-8 byte offset
	/// `end`.
	///
	/// Returns `Some((unit, byte_len))`, or `None` if `end == 0`.
	///
	/// # Preconditions
	///
	/// `end` must lie on a UTF-16 code-unit boundary (`<= self.len()`).
	fn unit_before(&self, end: usize) -> Option<(u16, usize)> {
		// CESU-8 units are at most 3 bytes
		let start =
			(end.saturating_sub(3)..end).rev().find(|&at| !is_continuation(self.0[at]))?;
		self.unit_at(start)
	}

	/// Validates CESU-8 byte `range` and returns the corresponding subslice.
	///
	/// Every safe slicing and range-mutating entry point routes through this
	/// check. Because [`as_str`](Self::as_str) passes the byte slice to
	/// `from_utf8_unchecked`, allowing a slice to split a multi-byte code unit
	/// would violate the CESU-8 invariant and cause undefined behavior.
	///
	/// # Panics
	///
	/// Panics via [`slice_error_fail`] if `range` is inverted, out of bounds, or
	/// not aligned to UTF-16 code-unit boundaries.
	#[track_caller]
	fn check_range(&self, range: Range<usize>) -> &Self {
		match self.get(range.clone()) {
			Some(s) => s,
			None => slice_error_fail(self, range),
		}
	}

	/// Returns the subslice for byte `range` without runtime boundary checks.
	///
	/// Hot internal paths (`split_once`, `trim`, etc.) call this instead of
	/// [`check_range`](Self::check_range) so those helpers stay small enough to
	/// inline into their callers.
	///
	/// # Preconditions
	///
	/// `range` must be valid (`start <= end <= len`) and aligned to UTF-16
	/// code-unit boundaries (for example, derived from [`find`](Self::find) or
	/// whole-unit iteration). Verified with `debug_assert!` in debug builds.
	#[inline(always)]
	fn slice_trusted(&self, range: Range<usize>) -> &Self {
		debug_assert!(self.get(range.clone()).is_some(), "not a code unit boundary");
		Self::from_bytes(&self.0[range])
	}

	/// Performs one [`JsSplit`] step, returning `(part, rest)` around the next
	/// delimiter `pat`, or `None` if no further split is possible.
	///
	/// - When `pat` is non-empty, behaves like [`split_once`](Self::split_once).
	/// - When `pat` is empty, delegates to [`split_unit`](Self::split_unit),
	///   which splits after the first code unit and returns `None` when only
	///   one code unit remains (so [`JsSplit::next`] yields it as the last
	///   item).
	///
	/// Keeping the `pat.is_empty()` branch here keeps [`JsSplit::next`] small.
	/// When `pat` is a constant, the compiler eliminates the branch after
	/// inlining.
	#[inline]
	fn split_step(&self, pat: &Self) -> Option<(&Self, &Self)> {
		if pat.is_empty() {
			return self.split_unit();
		}
		let at = self.find(pat)?;
		Some((self.slice_trusted(0..at), self.slice_trusted(at + pat.len()..self.len())))
	}

	/// Splits off the first UTF-16 code unit for an empty delimiter, returning
	/// `(first_unit, rest)`, or `None` if `self` has at most one code unit.
	///
	/// Marked `#[cold]` and `#[inline(never)]` so the rare empty-delimiter path
	/// does not bloat [`split_step`](Self::split_step) or [`JsSplit::next`].
	#[cold]
	#[inline(never)]
	fn split_unit(&self) -> Option<(&Self, &Self)> {
		let (_, len) = self.unit_at(0).expect("a non-empty rest");
		(len < self.len())
			.then(|| (self.slice_trusted(0..len), self.slice_trusted(len..self.len())))
	}

	/// Appends a case-mapped copy of `self` onto `out`, preserving unpaired
	/// surrogates unchanged.
	///
	/// Uses three paths:
	/// 1. **Pure ASCII**: applies `ascii` byte-by-byte with no UTF-8 decoding.
	/// 2. **No surrogates**: borrows `self` via [`as_str`](Self::as_str), applies
	///    `map`, and re-encodes the result to CESU-8.
	/// 3. **Contains surrogates**: groups valid Unicode scalar values into
	///    contiguous `String` runs between unpaired surrogates so context-sensitive
	///    Unicode mappings (such as Greek final sigma `Σ` -> `ς`) remain accurate,
	///    while copying each unpaired surrogate unchanged.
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

/// Returns `true` if `b` is a CESU-8 / UTF-8 continuation byte (`0x80..=0xBF`,
/// binary `10xxxxxx`).
#[inline(always)]
fn is_continuation(b: u8) -> bool {
	b & 0xC0 == 0x80
}

/// Counts the number of CESU-8 continuation bytes (`10xxxxxx`) in an 8-byte
/// word `w` using SWAR bit operations.
///
/// For each byte, `w` holds bit 7 and `!(w << 1)` holds the inverted bit 6 in
/// bit position 7. Masking with `0x8080_8080_8080_8080` leaves bit 7 set if and
/// only if the byte's top two bits are `10`.
#[inline(always)]
fn continuations(w: u64) -> u32 {
	(w & !(w << 1) & 0x8080_8080_8080_8080).count_ones()
}

/// Cold panic path reporting why [`JsStr::check_range`] rejected `range`.
///
/// Kept out of line so the hot slicing path stays compact.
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
/// Dereferences to [`JsStr`]. See [`JsStr`] for details on CESU-8 encoding,
/// byte offsets vs. UTF-16 code-unit indices, and code-unit boundaries.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsString(Vec<u8>);

/// Dereferences an owned [`JsString`] to a borrowed [`JsStr`].
impl Deref for JsString {
	type Target = JsStr;

	/// Borrows the contents of `self` as a [`JsStr`].
	fn deref(&self) -> &JsStr {
		JsStr::from_bytes(&self.0)
	}
}

/// Converts a UTF-8 `&str` into an owned [`JsString`], re-encoding any
/// supplementary characters as CESU-8 surrogate pairs.
impl From<&str> for JsString {
	/// Allocates a [`JsString`] from UTF-8 text `s`.
	fn from(s: &str) -> Self {
		JsStr::from_utf8(s).into_owned()
	}
}

/// Converts an owned UTF-8 [`String`] into a [`JsString`].
///
/// Reuses the existing buffer without reallocating when `s` contains only BMP
/// characters (all bytes `< 0xF0`). Otherwise allocates a new buffer and
/// re-encodes supplementary characters as CESU-8 surrogate pairs.
impl From<String> for JsString {
	/// Converts `s` into a [`JsString`], reusing its allocation when BMP-only.
	fn from(s: String) -> Self {
		if s.as_bytes().iter().fold(0, |max, &b| max.max(b)) < 0xF0 {
			Self(s.into_bytes())
		} else {
			Self::from(s.as_str())
		}
	}
}

/// Converts a borrowed [`JsStr`] into an owned [`JsString`] by cloning its
/// bytes.
impl From<&JsStr> for JsString {
	/// Clones `s` into a new [`JsString`].
	fn from(s: &JsStr) -> Self {
		s.to_owned()
	}
}

/// Converts a [`Cow<'_, JsStr>`] into an owned [`JsString`], avoiding a copy
/// when already owned.
impl From<Cow<'_, JsStr>> for JsString {
	/// Unwraps an owned [`JsString`] or clones a borrowed [`JsStr`].
	fn from(s: Cow<'_, JsStr>) -> Self {
		s.into_owned()
	}
}

/// Compares raw CESU-8 bytes directly against UTF-8 bytes.
///
/// See [`impl PartialEq<str> for JsStr`](JsStr#impl-PartialEq<str>-for-JsStr):
/// strings with supplementary characters never compare equal to a UTF-8 `str`.
impl PartialEq<str> for JsString {
	/// Returns `true` if `self` and `other` have identical raw bytes.
	fn eq(&self, other: &str) -> bool {
		**self == *other
	}
}

/// Collects an iterator of UTF-16 code units (`u16`), preserving unpaired
/// surrogates, into a [`JsString`].
impl FromIterator<u16> for JsString {
	/// Encodes each `u16` code unit from `iter` into a new [`JsString`].
	fn from_iter<I: IntoIterator<Item = u16>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

/// Collects an iterator of Unicode scalar values (`char`) into a [`JsString`],
/// encoding supplementary characters as CESU-8 surrogate pairs.
impl FromIterator<char> for JsString {
	/// Encodes each `char` from `iter` into a new [`JsString`].
	fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

/// Concatenates an iterator of borrowed [`JsStr`] slices into a [`JsString`].
impl<'a> FromIterator<&'a JsStr> for JsString {
	/// Concatenates all slices from `iter` into a new [`JsString`].
	fn from_iter<I: IntoIterator<Item = &'a JsStr>>(iter: I) -> Self {
		let mut s = Self::new();
		s.extend(iter);
		s
	}
}

/// Appends UTF-16 code units (`u16`) to a [`JsString`], preserving unpaired
/// surrogates.
impl Extend<u16> for JsString {
	/// Appends every code unit from `iter` using [`JsString::push_unit`].
	fn extend<I: IntoIterator<Item = u16>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		self.reserve(iter.size_hint().0);
		iter.for_each(|unit| self.push_unit(unit));
	}
}

/// Appends Unicode scalar values (`char`) to a [`JsString`], encoding
/// supplementary characters as CESU-8 surrogate pairs.
impl Extend<char> for JsString {
	/// Appends every character from `iter` using [`JsString::push_char`].
	fn extend<I: IntoIterator<Item = char>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		self.reserve(iter.size_hint().0);
		iter.for_each(|c| self.push_char(c));
	}
}

/// Appends borrowed [`JsStr`] slices to a [`JsString`].
impl<'a> Extend<&'a JsStr> for JsString {
	/// Appends every slice from `iter` using [`JsString::push_str`].
	fn extend<I: IntoIterator<Item = &'a JsStr>>(&mut self, iter: I) {
		iter.into_iter().for_each(|s| self.push_str(s));
	}
}

/// Allows formatting into a [`JsString`] with [`write!`] and [`writeln!`].
///
/// Supplementary characters in formatted UTF-8 text are automatically
/// re-encoded as CESU-8 surrogate pairs.
impl std::fmt::Write for JsString {
	/// Appends UTF-8 slice `s` using [`JsString::push_utf8`].
	fn write_str(&mut self, s: &str) -> std::fmt::Result {
		self.push_utf8(s);
		Ok(())
	}

	/// Appends Unicode scalar value `c` using [`JsString::push_char`].
	fn write_char(&mut self, c: char) -> std::fmt::Result {
		self.push_char(c);
		Ok(())
	}
}

/// Formats a [`JsString`] using the same lossy UTF-8 display format as
/// [`JsStr`].
impl std::fmt::Display for JsString {
	/// Delegates to [`JsStr`]'s [`Display`](std::fmt::Display) implementation.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Display::fmt(&**self, f)
	}
}

/// Formats a [`JsString`] using the same quoted debug format as [`JsStr`].
impl std::fmt::Debug for JsString {
	/// Delegates to [`JsStr`]'s [`Debug`](std::fmt::Debug) implementation.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Debug::fmt(&**self, f)
	}
}

impl JsString {
	/// Creates a new empty [`JsString`] without allocating.
	pub const fn new() -> Self {
		Self(Vec::new())
	}

	/// Creates a new empty [`JsString`] with space for at least `capacity`
	/// CESU-8 bytes.
	pub fn with_capacity(capacity: usize) -> Self {
		Self(Vec::with_capacity(capacity))
	}

	/// Appends a [`JsStr`] slice onto the end of this string.
	///
	/// # Panics
	///
	/// Panics if `s` is a `&str` or `&String` containing a supplementary
	/// character (`U+10000` or above), via [`AsRef<JsStr>`]. Use
	/// [`push_utf8`](Self::push_utf8) for arbitrary UTF-8 strings.
	pub fn push_str<S: AsRef<JsStr> + ?Sized>(&mut self, s: &S) {
		self.0.extend_from_slice(&s.as_ref().0);
	}

	/// Appends a Unicode scalar value `c`, encoding supplementary characters
	/// (`U+10000` and above) as a 6-byte CESU-8 surrogate pair.
	pub fn push_char(&mut self, c: char) {
		for unit in c.encode_utf16(&mut [0; 2]) {
			self.push_unit(*unit);
		}
	}

	/// Appends a UTF-8 `&str`, re-encoding any 4-byte supplementary characters
	/// as 6-byte CESU-8 surrogate pairs.
	///
	/// Contiguous BMP runs (bytes `< 0xF0`) are copied directly in chunks.
	pub fn push_utf8(&mut self, s: &str) {
		let mut rest = s;
		while let Some(at) = rest.bytes().position(|b| b >= 0xF0) {
			self.0.extend_from_slice(&rest.as_bytes()[..at]);
			self.push_char(rest[at..].chars().next().expect("a supplementary character"));
			rest = &rest[at + 4..];
		}
		self.0.extend_from_slice(rest.as_bytes());
	}

	/// Decodes `bytes` as UTF-8, replaces invalid byte sequences with `U+FFFD`
	/// ([`char::REPLACEMENT_CHARACTER`]), and appends the result as CESU-8.
	///
	/// Matches Node.js `buf.toString('utf8')`.
	pub fn push_utf8_lossy(&mut self, bytes: &[u8]) {
		self.reserve(bytes.len());
		self.push_utf8(&String::from_utf8_lossy(bytes));
	}

	/// Appends a single UTF-16 code unit (`u16`), including unpaired surrogates,
	/// as 1–3 CESU-8 bytes:
	/// - `0x0000..=0x007F` -> 1 byte
	/// - `0x0080..=0x07FF` -> 2 bytes
	/// - `0x0800..=0xFFFF` -> 3 bytes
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

	/// Clears the string to length 0 while keeping its allocated capacity.
	pub fn clear(&mut self) {
		self.0.clear();
	}

	/// Shortens this string to `len` CESU-8 bytes.
	///
	/// Does nothing if `len >= self.len()`, matching [`String::truncate`].
	///
	/// # Panics
	///
	/// Panics if `len < self.len()` and `len` does not lie on a UTF-16 code-unit
	/// boundary.
	#[track_caller]
	pub fn truncate(&mut self, len: usize) {
		if len < self.len() {
			self.check_range(len..len);
			self.0.truncate(len);
		}
	}

	/// Replaces the CESU-8 byte `range` with the contents of `s`.
	///
	/// # Panics
	///
	/// Panics if `range` is inverted, out of bounds, or either bound does not
	/// lie on a UTF-16 code-unit boundary. Also panics if `s` is a `&str` or
	/// `&String` containing a supplementary character (`U+10000` or above), via
	/// [`AsRef<JsStr>`].
	#[track_caller]
	pub fn replace_range<S: AsRef<JsStr> + ?Sized>(
		&mut self,
		range: Range<usize>,
		s: &S,
	) {
		self.check_range(range.clone());
		self.0.splice(range, s.as_ref().0.iter().copied());
	}

	/// Splits this string at CESU-8 byte offset `at`, keeping `[..at]` in `self`
	/// and returning `[at..]` as a new [`JsString`].
	///
	/// # Panics
	///
	/// Panics if `at > self.len()` or `at` does not lie on a UTF-16 code-unit
	/// boundary.
	#[track_caller]
	pub fn split_off(&mut self, at: usize) -> Self {
		self.check_range(at..at);
		Self(self.0.split_off(at))
	}

	/// Consumes this string and converts it into a UTF-8 [`String`].
	///
	/// - If the string contains no surrogates (already valid UTF-8), reuses the
	///   underlying buffer with zero reallocation.
	/// - Otherwise, allocates a new [`String`], combines valid surrogate pairs
	///   into supplementary characters, and replaces each unpaired surrogate
	///   with `U+FFFD` ([`char::REPLACEMENT_CHARACTER`]).
	pub fn into_string_lossy(self) -> String {
		if self.as_str().is_some() {
			// SAFETY: verified valid UTF-8 by as_str.
			return unsafe { String::from_utf8_unchecked(self.0) };
		}
		self.to_string_lossy().into_owned()
	}

	/// Reserves capacity for at least `additional` more CESU-8 bytes.
	pub fn reserve(&mut self, additional: usize) {
		self.0.reserve(additional);
	}

	/// Returns this string's allocated capacity in CESU-8 bytes.
	pub fn capacity(&self) -> usize {
		self.0.capacity()
	}

	/// Returns a mutable reference to the underlying CESU-8 byte buffer.
	///
	/// # Invariants
	///
	/// Callers must leave the buffer containing valid CESU-8 bytes. Breaking
	/// this invariant can cause undefined behavior in [`JsStr::as_str`] and
	/// [`JsString::into_string_lossy`].
	pub(crate) fn as_mut_vec(&mut self) -> &mut Vec<u8> {
		&mut self.0
	}
}

/// Iterator over substrings separated by a delimiter, created by
/// [`JsStr::split`].
///
/// Implements [`Clone`], [`Debug`](std::fmt::Debug), and
/// [`FusedIterator`](std::iter::FusedIterator).
#[derive(Clone, Debug)]
pub struct JsSplit<'a> {
	/// Remaining unsplit portion of the input, or `None` once exhausted.
	rest: Option<&'a JsStr>,
	/// Delimiter slice to split on.
	pat: &'a JsStr,
}

/// Guarantees that [`JsSplit::next`] continues returning `None` after the
/// iterator is exhausted.
impl std::iter::FusedIterator for JsSplit<'_> {}

/// Yields substrings separated by the delimiter, matching JavaScript
/// `s.split(pat)`.
impl<'a> Iterator for JsSplit<'a> {
	type Item = &'a JsStr;

	/// Returns the next substring before the delimiter, or the final remainder.
	///
	/// When the delimiter is empty, yields one UTF-16 code unit at a time.
	///
	/// Marked `#[inline(always)]` because callers typically pass a constant
	/// delimiter (such as `"\n"` or `"::"`). Inlining lets the compiler remove
	/// the empty-delimiter check and specialize the search (for example, to a
	/// single `memchr` call).
	#[inline(always)]
	fn next(&mut self) -> Option<&'a JsStr> {
		let rest = self.rest?;
		match rest.split_step(self.pat) {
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
///
/// Scans `s` once in [`Replacer::new`] to record every non-overlapping match
/// offset, then reuses those offsets across multiple [`Replacer::push`] calls
/// with different replacement strings.
pub(crate) struct Replacer<'a> {
	/// Source string being searched.
	s: &'a JsStr,
	/// Byte length of the searched pattern `from`.
	len: usize,
	/// Starting CESU-8 byte offsets of all non-overlapping matches.
	hits: Vec<usize>,
}

impl<'a> Replacer<'a> {
	/// Finds all non-overlapping occurrences of `from` in `s`.
	///
	/// - If `from` is empty, records every UTF-16 code-unit boundary in `s`
	///   (including `s.len()`), matching JavaScript `replaceAll("", ...)`.
	/// - For short inputs (`<= 256` bytes), uses `memchr` on the first byte of
	///   `from` to avoid `memmem` setup overhead; longer inputs use
	///   `memmem::find_iter`.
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

	/// Returns `true` if no occurrences of the pattern were found.
	pub fn is_empty(&self) -> bool {
		self.hits.is_empty()
	}

	/// Appends `s` onto `out` with every pre-indexed match replaced by `to`.
	///
	/// Expands JavaScript `$` replacement patterns in `to`:
	/// - `$$` -> literal `$`
	/// - `$&` -> matched substring (`&s[at..at + len]`)
	/// - `` $` `` -> prefix before the match (`&s[..at]`)
	/// - `$'` -> suffix after the match (`&s[at + len..]`)
	/// - Any other `$` (including trailing `$`) -> literal `$`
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

	/// Number of randomized iterations per differential test (reduced under Miri).
	const ITERATIONS: usize = if cfg!(miri) { 50 } else { 5_000 };

	/// Step size when sweeping all 16-bit code units (coarser under Miri).
	const UNIT_STEP: usize = if cfg!(miri) { 257 } else { 1 };

	/// Mixed-width UTF-16 alphabet (1-, 2-, and 3-byte CESU-8 units plus a
	/// surrogate pair) used in search, split, and replace tests.
	const SEARCH: &[u16] = &[0x61, 0x62, 0xE9, 0x20AC, 0xD83D, 0xDE00];

	/// Boundary UTF-16 code units covering 1/2/3-byte CESU-8 transitions,
	/// `U+D000..=U+D7FF` (`0xED` non-surrogates), and high/low surrogate edges.
	const EDGES: &[u16] = &[
		0x0000, 0x007F, 0x0080, 0x07FF, 0x0800, 0xD000, 0xD7FF, 0xD800, 0xDBFF, 0xDC00,
		0xDFFF, 0xE000, 0xFFFF,
	];

	/// Complete set of ECMAScript `WhiteSpace` and `LineTerminator` code units.
	const JS_WHITESPACE: &[u16] = &[
		0x0009, 0x000A, 0x000B, 0x000C, 0x000D, 0x0020, 0x00A0, 0x1680, 0x2000, 0x2001,
		0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200A, 0x2028,
		0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF,
	];

	/// Encodes a Rust `&str` into a UTF-16 code-unit vector.
	fn utf16(s: &str) -> Vec<u16> {
		s.encode_utf16().collect()
	}

	/// Collects all UTF-16 code units from a [`JsStr`].
	fn units(s: &JsStr) -> Vec<u16> {
		s.units().collect()
	}

	/// Iterates over UTF-16 code units across `0..=0xFFFF` (stepped by
	/// [`UNIT_STEP`]) plus all boundary values in [`EDGES`].
	fn all_units() -> impl Iterator<Item = u16> {
		(0..=u16::MAX).step_by(UNIT_STEP).chain(EDGES.iter().copied())
	}

	/// Converts a CESU-8 byte offset `at` in `s` into its UTF-16 code-unit
	/// index, panicking if `at` is not a code-unit boundary.
	fn unit_index(s: &JsStr, at: usize) -> usize {
		s.get(0..at).expect("a code unit boundary").len_units()
	}

	/// Collects up to 64 pieces from a [`JsStr`] iterator as UTF-16 unit
	/// vectors.
	fn parts<'a>(split: impl Iterator<Item = &'a JsStr>) -> Vec<Vec<u16>> {
		split.take(64).map(units).collect()
	}

	/// Builds a [`JsString`] directly from raw UTF-16 code units.
	fn js_string(units: &[u16]) -> JsString {
		units.iter().copied().collect()
	}

	/// Reference implementation of JavaScript index conversion
	/// (`ToIntegerOrInfinity` + bounds check against `0..len`).
	fn js_index(pos: f64, len: usize) -> Option<usize> {
		let pos = if pos.is_nan() { 0.0 } else { pos.trunc() };
		(0.0..len as f64).contains(&pos).then_some(pos as usize)
	}

	/// Reference implementation of JavaScript `String.prototype.codePointAt` on
	/// a UTF-16 slice.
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

	/// Reference implementation of JavaScript `String.prototype.toWellFormed` on
	/// a UTF-16 slice.
	fn valid_utf16_ref(u: &[u16]) -> Vec<u16> {
		char::decode_utf16(u.iter().copied())
			.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
			.flat_map(|c| c.encode_utf16(&mut [0; 2]).to_vec())
			.collect()
	}

	/// Reference implementation finding all (possibly overlapping) UTF-16 code-
	/// unit indices where `pat` occurs in `hay`.
	fn matches_ref(hay: &[u16], pat: &[u16]) -> Vec<usize> {
		(0..=hay.len()).filter(|&i| hay[i..].starts_with(pat)).collect()
	}

	/// Reference implementation of JavaScript `String.prototype.split` on UTF-16
	/// slices.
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

	/// Reference implementation of JavaScript `GetSubstitution` (`$$`, `$&`,
	/// `` $` ``, `$'`) on UTF-16 slices.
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

	/// Reference implementation of JavaScript `String.prototype.replaceAll` on
	/// UTF-16 slices.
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

	/// Deterministic `xorshift64` pseudo-random generator for reproducible
	/// differential tests.
	struct Rng(u64);

	impl Rng {
		/// Creates a generator initialized with a fixed non-zero seed.
		fn new() -> Self {
			Self(0x9E37_79B9_7F4A_7C15)
		}

		/// Generates a random UTF-16 sequence of length `0..=max_len`, mixing
		/// mostly-ASCII strings with [`EDGES`] boundary units.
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

		/// Advances the `xorshift64` state and returns the next 64-bit value.
		fn next(&mut self) -> u64 {
			self.0 ^= self.0 << 13;
			self.0 ^= self.0 >> 7;
			self.0 ^= self.0 << 17;
			self.0
		}

		/// Generates a random UTF-16 sequence of length `0..=max_len` drawn from
		/// `alphabet`.
		fn pick(&mut self, alphabet: &[u16], max_len: usize) -> Vec<u16> {
			let len = self.below(max_len + 1);
			(0..len).map(|_| alphabet[self.below(alphabet.len())]).collect()
		}

		/// Returns a pseudo-random integer in `0..n`.
		fn below(&mut self, n: usize) -> usize {
			(self.next() >> 8) as usize % n
		}

		/// Picks a random contiguous subslice of `hay` with length `0..=max_len`.
		fn slice_of(&mut self, hay: &[u16], max_len: usize) -> Vec<u16> {
			let start = self.below(hay.len() + 1);
			let len = self.below((hay.len() - start).min(max_len) + 1);
			hay[start..start + len].to_vec()
		}
	}

	/// Verifies [`JsStr::is_unit_boundary`], [`JsStr::floor_unit_boundary`], and
	/// [`JsStr::unit_before`]
	/// across 1-byte, 3-byte BMP, and 6-byte surrogate-pair characters,
	/// including out-of-bounds offsets and empty strings.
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

	/// Verifies [`JsStr::strip_suffix`] for matching, non-matching, empty,
	/// full-string, and single-low-surrogate suffixes.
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

	/// Verifies [`From`], [`FromIterator`], [`Extend`], [`AsRef`],
	/// [`PartialEq<str>`], [`std::fmt::Write`], and [`JsString::reserve`] /
	/// [`JsString::capacity`], including zero-copy reuse in `From<String>` for
	/// BMP-only strings.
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

	/// Verifies [`Debug`](std::fmt::Debug), [`Clone`], and
	/// [`FusedIterator`](std::iter::FusedIterator) behavior on [`JsSplit`].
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

	/// Compares [`JsStr::len_units`], [`JsStr::char_at`],
	/// [`JsStr::char_code_at`], and [`JsStr::code_point_at`] against UTF-16
	/// reference functions across randomized strings and edge-case `f64`
	/// indices (`NaN`, fractions, infinities, negative values).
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

	/// Verifies [`JsStr::len_units`] for every single UTF-16 code unit and for
	/// multi-unit strings spanning SWAR 8-byte word and tail boundaries.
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

	/// Compares [`JsStr::is_valid_utf16`] and [`JsStr::to_valid_utf16`] against
	/// [`valid_utf16_ref`], also verifying zero-allocation borrowing when
	/// already valid and handling of `U+D000..=U+D7FF` non-surrogates.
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

	/// Verifies that indexing, mutating methods (`truncate`, `replace_range`,
	/// `split_off`), `AsRef<JsStr>`, and [`JsStr::lit`] panic on invalid
	/// boundaries, out-of-bounds ranges, inverted ranges, or supplementary
	/// characters in BMP-only conversions.
	#[test]
	fn slicing_rejects_mid_unit() {
		use std::hint::black_box;
		use std::panic::catch_unwind;
		/// Helper creating a 3-byte BMP string (`€` = `E2 82 AC`).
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

	/// Verifies the exact panic message for a non-boundary slice index.
	#[test]
	#[should_panic(expected = "byte index 2 is not a code unit boundary")]
	fn slice_mid_unit_message() {
		_ = std::hint::black_box(&JsString::from("€")[0..2]);
	}

	/// Verifies the exact panic message for an out-of-bounds slice index.
	#[test]
	#[should_panic(expected = "byte index 4 is out of bounds of a 3-byte string")]
	fn slice_out_of_bounds_message() {
		_ = std::hint::black_box(&JsString::from("€")[0..4]);
	}

	/// Verifies the exact panic message for an inverted slice range.
	#[test]
	#[should_panic(expected = "slice index starts at 3 but ends at 1")]
	fn slice_inverted_message() {
		let (start, end) = std::hint::black_box((3, 1));
		_ = std::hint::black_box(&JsString::from("€")[start..end]);
	}

	/// Exhaustively tests [`JsStr::get`] over every `(start, end)` pair in
	/// `0..=11` for a 10-byte mixed-width string.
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

	/// Compares [`JsStr::split`] and [`JsStr::split_units`] against
	/// [`split_ref`] on edge cases and randomized inputs.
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

	/// Verifies [`JsStr::as_str`] across every UTF-16 code unit, ensuring
	/// `U+D000..=U+D7FF` returns `Some` while all surrogates (`0xD800..=0xDFFF`,
	/// including paired surrogates) return `None`.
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

	/// Verifies CESU-8 byte widths and round-trip encoding/decoding across all
	/// UTF-16 code units, [`JsStr::from_utf8`], [`JsStr::to_string_lossy`],
	/// [`JsString::into_string_lossy`], and [`JsString::push_utf8_lossy`].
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

	/// Compares [`JsStr::find`], [`JsStr::rfind`], [`JsStr::contains`],
	/// [`JsStr::starts_with`], [`JsStr::ends_with`], [`JsStr::strip_prefix`],
	/// [`JsStr::split_once`], and [`JsStr::rsplit_once`] against UTF-16
	/// reference functions on randomized inputs.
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

	/// Verifies [`JsStr::trim`], [`JsStr::trim_start`], [`JsStr::trim_end`], and
	/// [`JsStr::trim_range`] against the full ECMAScript whitespace set
	/// ([`JS_WHITESPACE`]), explicitly checking that `U+0085` is not trimmed.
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

	/// Compares [`JsStr::replace_all`] and [`Replacer`] against
	/// [`replace_all_ref`] across randomized inputs covering empty patterns,
	/// short/long inputs, and every `$` replacement form (`$$`, `$&`, `` $` ``,
	/// `$'`, and unknown `$`).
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

	/// Verifies [`JsStr::to_lowercase`] and [`JsStr::to_uppercase`] across the
	/// ASCII fast path, borrowed UTF-8 path, and surrogate-containing path
	/// (preserving context-sensitive mappings and unpaired surrogates).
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

	/// Verifies that [`Ord`] and [`Eq`] on [`JsString`] match UTF-16 code-unit
	/// ordering (for example, `U+FFFF > "😀"` because `0xFFFF > 0xD83D`).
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

	/// Verifies [`Debug`](std::fmt::Debug) and [`Display`](std::fmt::Display)
	/// formatting on [`JsStr`] and [`JsString`] with quotes, escapes, surrogate
	/// pairs, and unpaired surrogates.
	#[test]
	fn debug_and_display() {
		let s = js_string(&[0x61, 0x22, 0xD800, 0xD83D, 0xDE00, 0x0A]);
		assert_eq!(format!("{s:?}"), r#""a\"\u{d800}😀\n""#);
		assert_eq!(format!("{s}"), "a\"\u{FFFD}😀\n");
		assert_eq!(format!("{:?}", &*s), format!("{s:?}"));
	}

	/// Verifies in-place [`JsString`] mutation methods (`split_off`,
	/// `replace_range`, `push_str`, `truncate`, `push_utf8`, `as_mut_vec`, and
	/// `clear`), including splitting between a surrogate pair.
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
