use std::borrow::{Borrow, Cow};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Index, Range, RangeFrom, RangeTo};

#[repr(transparent)]
#[derive(PartialEq, Eq)]
pub struct JsStr([u8]);

impl PartialEq<str> for JsStr {
	#[inline]
	fn eq(&self, other: &str) -> bool {
		self.0 == *other.as_bytes()
	}
}

impl PartialEq<JsStr> for str {
	#[inline]
	fn eq(&self, other: &JsStr) -> bool {
		*other == *self
	}
}

impl PartialOrd for JsStr {
	#[inline]
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
		Some(self.cmp(other))
	}
}

impl Ord for JsStr {
	fn cmp(&self, other: &Self) -> Ordering {
		let a = &self.0;
		let b = &other.0;
		let len = a.len().min(b.len());
		let at = 'found: {
			let mut at = 0;
			let (words, _) = a[..len].as_chunks::<8>(); // SWAR
			for (x, y) in words.iter().zip(b[..len].as_chunks::<8>().0) {
				let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
				if diff != 0 {
					break 'found at + diff.trailing_zeros() as usize / 8;
				}
				at += 8;
			}
			match a[at..len].iter().zip(&b[at..len]).position(|(x, y)| x != y) {
				Some(offset) => at + offset,
				None => return a.len().cmp(&b.len()),
			}
		};
		let x = a[at];
		let y = b[at];
		let max = x.max(y);
		let min = x.min(y);
		if (0xED..0xF0).contains(&min) && max >= 0xF0 {
			// SAFETY: `min >= 0xED` -> lead bytes, never continuation.
			let a = unsafe { self.get_unchecked(at..a.len()) };
			let b = unsafe { other.get_unchecked(at..b.len()) };
			return a.code_units().cmp(b.code_units());
		}
		x.cmp(&y)
	}
}

impl Hash for JsStr {
	#[inline]
	fn hash<H: Hasher>(&self, state: &mut H) {
		state.write(&self.0);
		state.write_u8(0xFE); // `0xFE` never in WTF-8
	}
}

impl Index<Range<usize>> for JsStr {
	type Output = JsStr;

	#[inline]
	#[track_caller]
	fn index(&self, range: Range<usize>) -> &JsStr {
		self.check_range(range)
	}
}

impl Index<RangeFrom<usize>> for JsStr {
	type Output = JsStr;

	#[inline]
	#[track_caller]
	fn index(&self, range: RangeFrom<usize>) -> &JsStr {
		self.check_range(range.start..self.len())
	}
}

impl Index<RangeTo<usize>> for JsStr {
	type Output = JsStr;

	#[inline]
	#[track_caller]
	fn index(&self, range: RangeTo<usize>) -> &JsStr {
		self.check_range(0..range.end)
	}
}

impl AsRef<JsStr> for str {
	#[inline]
	fn as_ref(&self) -> &JsStr {
		JsStr::from_str(self)
	}
}

impl AsRef<JsStr> for String {
	#[inline]
	fn as_ref(&self) -> &JsStr {
		JsStr::from_str(self)
	}
}

impl AsRef<JsStr> for JsStr {
	#[inline]
	fn as_ref(&self) -> &JsStr {
		self
	}
}

impl AsRef<JsStr> for JsString {
	#[inline]
	fn as_ref(&self) -> &JsStr {
		self
	}
}

impl AsRef<[u8]> for JsStr {
	#[inline]
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

impl AsRef<[u8]> for JsString {
	#[inline]
	fn as_ref(&self) -> &[u8] {
		&self.0
	}
}

impl Borrow<JsStr> for JsString {
	#[inline]
	fn borrow(&self) -> &JsStr {
		self
	}
}

impl ToOwned for JsStr {
	type Owned = JsString;

	#[inline]
	fn to_owned(&self) -> JsString {
		JsString(self.0.to_vec())
	}
}

impl std::fmt::Display for JsStr {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.to_string_lossy())
	}
}

impl std::fmt::Debug for JsStr {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("\"")?;
		for point in self.code_points() {
			match point.to_char() {
				Some(c) => write!(f, "{}", c.escape_debug())?,
				None => write!(f, "\\u{{{:x}}}", point.to_u32())?,
			}
		}
		f.write_str("\"")
	}
}

impl JsStr {
	pub const fn from_str(s: &str) -> &Self {
		// SAFETY: UTF-8 is WTF-8.
		unsafe { Self::from_bytes_unchecked(s.as_bytes()) }
	}

	pub const unsafe fn from_bytes_unchecked(bytes: &[u8]) -> &Self {
		// SAFETY: `#[repr(transparent)]` over `[u8]`.
		unsafe { &*(bytes as *const [u8] as *const Self) }
	}

	pub fn as_str(&self) -> Option<&str> {
		let surro = match memchr::memchr(0xED, &self.0) {
			None => false,
			// surrogate: `0xED` + `0xA0..=0xBF`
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
		// SAFETY: no surrogates -> UTF-8.
		(!surro).then(|| unsafe { std::str::from_utf8_unchecked(&self.0) })
	}

	pub fn as_bytes(&self) -> &[u8] {
		&self.0
	}

	pub fn to_string_lossy(&self) -> Cow<'_, str> {
		if let Some(s) = self.as_str() {
			return Cow::Borrowed(s);
		}
		let mut bytes = self.0.to_vec();
		let mut at = 0;
		while let Some((found, _)) = self.next_surrogate(at) {
			at = found + 3; // both are 3 bytes
			bytes[found..at].copy_from_slice("\u{FFFD}".as_bytes());
		}
		// SAFETY: no surrogates -> UTF-8.
		Cow::Owned(unsafe { String::from_utf8_unchecked(bytes) })
	}

	pub fn to_utf16(&self) -> Vec<u16> {
		self.code_units().collect()
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	pub fn len(&self) -> usize {
		self.0.len()
	}

	pub fn len_code_units(&self) -> usize {
		let (words, tail) = self.0.as_chunks::<8>(); // SWAR
		let mut conts = 0;
		let mut quads = 0;
		for &word in words {
			let w = u64::from_le_bytes(word);
			conts += (w & !(w << 1) & 0x8080808080808080).count_ones() as usize;
			quads +=
				(w & w << 1 & w << 2 & w << 3 & 0x8080808080808080).count_ones() as usize;
		}
		for &b in tail {
			conts += usize::from(b & 0xC0 == 0x80);
			quads += usize::from(b >= 0xF0);
		}
		self.len() - conts + quads
	}

	pub fn code_units(&self) -> CodeUnits<'_> {
		CodeUnits { code_points: self.code_points(), low: 0 }
	}

	pub fn code_points(&self) -> CodePoints<'_> {
		CodePoints { bytes: self.0.iter() }
	}

	pub fn get(&self, range: Range<usize>) -> Option<&Self> {
		let valid = range.start <= range.end
			&& range.end <= self.len()
			&& self.0.get(range.start).is_none_or(|&b| !(b & 0xC0 == 0x80))
			&& self.0.get(range.end).is_none_or(|&b| !(b & 0xC0 == 0x80));
		// SAFETY: on code point boundaries.
		valid.then(|| unsafe { Self::from_bytes_unchecked(&self.0[range]) })
	}

	#[inline]
	pub unsafe fn get_unchecked(&self, range: Range<usize>) -> &Self {
		debug_assert!(self.get(range.clone()).is_some(), "invalid slice range");
		// SAFETY: caller guarantees bounds + code point boundaries.
		unsafe { Self::from_bytes_unchecked(self.0.get_unchecked(range)) }
	}

	pub fn is_code_point_boundary(&self, at: usize) -> bool {
		at <= self.len() && self.0.get(at).is_none_or(|&b| !(b & 0xC0 == 0x80))
	}

	pub fn floor_code_point_boundary(&self, at: usize) -> usize {
		if at >= self.len() {
			return self.len();
		}
		let mut at = at;
		while self.0[at] & 0xC0 == 0x80 {
			at -= 1;
		}
		at
	}

	pub fn is_well_formed(&self) -> bool {
		self.as_str().is_some()
	}

	pub fn to_well_formed(&self) -> Cow<'_, Self> {
		match self.to_string_lossy() {
			Cow::Borrowed(s) => Cow::Borrowed(Self::from_str(s)),
			Cow::Owned(s) => Cow::Owned(JsString(s.into_bytes())),
		}
	}

	pub fn to_lowercase(&self) -> JsString {
		let mut out = JsString::new();
		self.push_lowercase(&mut out);
		out
	}

	pub fn to_uppercase(&self) -> JsString {
		let mut out = JsString::new();
		self.push_uppercase(&mut out);
		out
	}

	pub(crate) fn push_lowercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_lowercase, u8::to_ascii_lowercase);
	}

	pub(crate) fn push_uppercase(&self, out: &mut JsString) {
		self.push_case(out, str::to_uppercase, u8::to_ascii_uppercase);
	}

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
		let mut at = 0;
		while let Some((found, unit)) = self.next_surrogate(at) {
			if found > at {
				// SAFETY: no surrogates in `at..found` -> UTF-8.
				let run = unsafe { std::str::from_utf8_unchecked(&self.0[at..found]) };
				out.push_utf8(&map(run));
			}
			out.push_code_unit(unit);
			at = found + 3;
		}
		if at < self.len() {
			// SAFETY: no surrogates in `at..` -> UTF-8.
			let tail = unsafe { std::str::from_utf8_unchecked(&self.0[at..]) };
			out.push_utf8(&map(tail));
		}
	}

	pub fn trim(&self) -> &Self {
		self.trim_start().trim_end()
	}

	pub fn trim_start(&self) -> &Self {
		let mut points = self.code_points();
		let mut rest = points.bytes.as_slice();
		while points.next().is_some_and(CodePoint::is_js_whitespace) {
			rest = points.bytes.as_slice();
		}
		// SAFETY: `rest` starts on code point boundary.
		unsafe { self.get_unchecked(self.len() - rest.len()..self.len()) }
	}

	pub fn trim_end(&self) -> &Self {
		let mut points = self.code_points();
		let mut rest = points.bytes.as_slice();
		while points.next_back().is_some_and(CodePoint::is_js_whitespace) {
			rest = points.bytes.as_slice();
		}
		// SAFETY: `rest` ends on code point boundary.
		unsafe { self.get_unchecked(0..rest.len()) }
	}

	pub fn trim_range(&self) -> Range<usize> {
		let rest = self.trim_start();
		let start = self.len() - rest.len();
		start..start + rest.trim_end().len()
	}

	#[inline]
	pub fn find<P: AsRef<str> + ?Sized>(&self, pat: &P) -> Option<usize> {
		let pat = pat.as_ref().as_bytes();
		match pat {
			[] => Some(0),
			[b] => memchr::memchr(*b, &self.0),
			_ => memchr::memmem::find(&self.0, pat),
		}
	}

	#[inline]
	pub fn rfind<P: AsRef<str> + ?Sized>(&self, pat: &P) -> Option<usize> {
		let pat = pat.as_ref().as_bytes();
		match pat {
			[] => Some(self.len()),
			[b] => memchr::memrchr(*b, &self.0),
			_ => memchr::memmem::rfind(&self.0, pat),
		}
	}

	#[inline]
	pub fn strip_prefix<P: AsRef<str> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		let rest = self.0.strip_prefix(pat.as_ref().as_bytes())?;
		// SAFETY: UTF-8 prefix ends on code point boundary.
		Some(unsafe { Self::from_bytes_unchecked(rest) })
	}

	#[inline]
	pub fn strip_suffix<P: AsRef<str> + ?Sized>(&self, pat: &P) -> Option<&Self> {
		let rest = self.0.strip_suffix(pat.as_ref().as_bytes())?;
		// SAFETY: UTF-8 suffix starts on code point boundary.
		Some(unsafe { Self::from_bytes_unchecked(rest) })
	}

	#[inline]
	pub fn split_once<P: AsRef<str> + ?Sized>(&self, pat: &P) -> Option<(&Self, &Self)> {
		let pat = pat.as_ref();
		let at = self.find(pat)?;
		// SAFETY: UTF-8 match is on code point boundaries.
		unsafe {
			Some((
				self.get_unchecked(0..at),
				self.get_unchecked(at + pat.len()..self.len()),
			))
		}
	}

	#[inline]
	pub fn rsplit_once<P: AsRef<str> + ?Sized>(
		&self,
		pat: &P,
	) -> Option<(&Self, &Self)> {
		let pat = pat.as_ref();
		let at = self.rfind(pat)?;
		// SAFETY: UTF-8 match is on code point boundaries.
		unsafe {
			Some((
				self.get_unchecked(0..at),
				self.get_unchecked(at + pat.len()..self.len()),
			))
		}
	}

	#[inline]
	pub fn split<'a, P: AsRef<str> + ?Sized>(&'a self, pat: &'a P) -> JsSplit<'a> {
		let pat = pat.as_ref();
		let rest = if pat.is_empty() && self.is_empty() { None } else { Some(self) };
		JsSplit { rest, pat }
	}

	pub(crate) fn split_js<'a, P: AsRef<JsStr> + ?Sized>(
		&'a self,
		pat: &P,
	) -> Vec<Cow<'a, Self>> {
		let pat = pat.as_ref();
		if pat.is_empty() {
			let mut parts = Vec::new();
			let mut at = 0;
			while at < self.len() {
				// SAFETY: `at` is on code point boundary.
				let cp = unsafe { self.get_unchecked(at..self.len()) }
					.code_points()
					.next()
					.expect("at < len");
				match cp.to_surrogate_pair() {
					Some((lead, trail)) => {
						let mut hi = JsString::new();
						let mut lo = JsString::new();
						hi.push_code_unit(lead);
						lo.push_code_unit(trail);
						parts.push(Cow::Owned(hi));
						parts.push(Cow::Owned(lo));
						at += 4;
					}
					None => {
						let len = cp.len_wtf8();
						// SAFETY: `at..at + len` is one code point.
						parts
							.push(Cow::Borrowed(unsafe { self.get_unchecked(at..at + len) }));
						at += len;
					}
				}
			}
			return parts;
		}
		if pat.is_aligned_pattern() {
			let mut parts = Vec::new();
			let mut last = 0;
			for start in memchr::memmem::find_iter(&self.0, &pat.0) {
				// SAFETY: aligned match is on code point boundaries.
				parts.push(Cow::Borrowed(unsafe { self.get_unchecked(last..start) }));
				last = start + pat.len();
			}
			// SAFETY: `last` is on code point boundary.
			parts.push(Cow::Borrowed(unsafe { self.get_unchecked(last..self.len()) }));
			return parts;
		}
		let (units, pat_len, at) = self.find_units(pat);
		let mut parts = Vec::with_capacity(at.len() + 1);
		let mut last = 0;
		for start in at {
			parts.push(Cow::Owned(JsString::from_utf16(&units[last..start])));
			last = start + pat_len;
		}
		parts.push(Cow::Owned(JsString::from_utf16(&units[last..])));
		parts
	}

	fn find_units(&self, pat: &Self) -> (Vec<u16>, usize, Vec<usize>) {
		let units = self.to_utf16();
		let needle = pat.to_utf16();
		let at = if needle.is_empty() {
			(0..=units.len()).collect()
		} else {
			let mut at = Vec::new();
			let mut i = 0;
			while i + needle.len() <= units.len() {
				if units[i..].starts_with(&needle) {
					at.push(i);
					i += needle.len();
				} else {
					i += 1;
				}
			}
			at
		};
		(units, needle.len(), at)
	}

	pub fn contains<P: AsRef<JsStr> + ?Sized>(&self, pat: &P) -> bool {
		let pat = pat.as_ref();
		if pat.is_empty() {
			return true;
		}
		if pat.is_aligned_pattern() {
			return memchr::memmem::find(&self.0, &pat.0).is_some();
		}
		let units = self.to_utf16();
		let pat_units = pat.to_utf16();
		units.windows(pat_units.len()).any(|w| w == pat_units)
	}

	pub fn starts_with<P: AsRef<JsStr> + ?Sized>(&self, pat: &P) -> bool {
		let pat = pat.as_ref();
		let Some(lead) = pat.last_lead_surrogate() else {
			return self.0.starts_with(&pat.0);
		};
		let Some(rest) = self.0.strip_prefix(&pat.0[..pat.len() - 3]) else {
			return false;
		};
		// SAFETY: `pat[..pat.len() - 3]` ends on code point boundary.
		let rest = unsafe { Self::from_bytes_unchecked(rest) };
		rest.code_units().next() == Some(lead)
	}

	pub fn ends_with<P: AsRef<JsStr> + ?Sized>(&self, pat: &P) -> bool {
		let pat = pat.as_ref();
		let Some(trail) = pat.first_trail_surrogate() else {
			return self.0.ends_with(&pat.0);
		};
		let Some(rest) = self.0.strip_suffix(&pat.0[3..]) else {
			return false;
		};
		// SAFETY: `pat[3..]` starts on code point boundary.
		let rest = unsafe { Self::from_bytes_unchecked(rest) };
		rest.code_points().next_back().is_some_and(|cp| match cp.to_surrogate_pair() {
			Some((_, t)) => t == trail,
			None => cp.to_u32() == u32::from(trail),
		})
	}

	pub fn replace_all<P, R>(&self, from: &P, to: &R) -> JsString
	where
		P: AsRef<JsStr> + ?Sized,
		R: AsRef<JsStr> + ?Sized,
	{
		let mut out = JsString::new();
		self.push_replace_all(&mut out, from.as_ref(), to.as_ref());
		out
	}

	pub(crate) fn push_replace_all<P, R>(&self, out: &mut JsString, from: &P, to: &R)
	where
		P: AsRef<JsStr> + ?Sized,
		R: AsRef<JsStr> + ?Sized,
	{
		let from = from.as_ref();
		let to = to.as_ref();
		if !from.is_empty() && from.is_aligned_pattern() && !to.contains("$") {
			let mut last = 0;
			if from.len() == 1 {
				for start in memchr::memchr_iter(from.0[0], &self.0) {
					// SAFETY: ASCII match is on code point boundaries.
					out.push_str(unsafe { self.get_unchecked(last..start) });
					out.push_str(to);
					last = start + 1;
				}
			} else {
				for start in memchr::memmem::find_iter(&self.0, &from.0) {
					// SAFETY: aligned match is on code point boundaries.
					out.push_str(unsafe { self.get_unchecked(last..start) });
					out.push_str(to);
					last = start + from.len();
				}
			}
			// SAFETY: `last` is on code point boundary.
			out.push_str(unsafe { self.get_unchecked(last..self.len()) });
			return;
		}
		Replacer::new(self, from).push(out, to);
	}

	pub fn code_unit_at(&self, pos: f64) -> f64 {
		let Some((_, point, second)) = self.locate_code_unit(pos) else {
			return f64::NAN;
		};
		let unit = match point.to_surrogate_pair() {
			Some((_, trail)) if second => trail,
			Some((lead, _)) => lead,
			None => point.0 as u16,
		};
		f64::from(unit)
	}

	pub fn code_point_at(&self, pos: f64) -> Option<CodePoint> {
		let (_, point, second) = self.locate_code_unit(pos)?;
		Some(match point.to_surrogate_pair() {
			// JS reads the second unit of a pair as a lone surrogate
			Some((_, trail)) if second => CodePoint::from(trail),
			_ => point,
		})
	}

	pub(crate) fn char_at_js(&self, pos: f64) -> Cow<'_, Self> {
		let Some((at, point, second)) = self.locate_code_unit(pos) else {
			return Cow::Borrowed(Self::from_str(""));
		};
		match point.to_surrogate_pair() {
			Some((lead, trail)) => {
				let mut half = JsString::new();
				half.push_code_unit(if second { trail } else { lead });
				Cow::Owned(half)
			}
			None => {
				// SAFETY: `point` starts at `at`.
				Cow::Borrowed(unsafe { self.get_unchecked(at..at + point.len_wtf8()) })
			}
		}
	}

	fn locate_code_unit(&self, pos: f64) -> Option<(usize, CodePoint, bool)> {
		let pos = super::to_int_or_inf(pos);
		if pos < 0.0 {
			return None;
		}
		// `as` saturates `+inf` to `usize::MAX`: out of range
		let mut left = pos as usize;
		let bytes = &self.0;
		if left < bytes.len() && bytes[..=left].is_ascii() {
			return Some((left, CodePoint(u32::from(bytes[left])), false));
		}
		let mut at = 0;
		let (words, _) = bytes.as_chunks::<8>(); // SWAR
		for &word in words {
			let w = u64::from_le_bytes(word);
			let conts = (w & !(w << 1) & 0x8080808080808080).count_ones();
			let quads = (w & w << 1 & w << 2 & w << 3 & 0x8080808080808080).count_ones();
			let units = (8 - conts + quads) as usize;
			if units > left {
				break;
			}
			left -= units;
			at += 8;
		}
		for (offset, &b) in bytes[at..].iter().enumerate() {
			if b & 0xC0 == 0x80 {
				continue;
			}
			let width = if b >= 0xF0 { 2 } else { 1 };
			if left < width {
				let start = at + offset;
				// SAFETY: `start < self.len()` and `start` is on code point boundary.
				let point = unsafe {
					self
						.get_unchecked(start..self.len())
						.code_points()
						.next()
						.unwrap_unchecked()
				};
				return Some((start, point, left == 1));
			}
			left -= width;
		}
		None
	}

	#[track_caller]
	fn check_range(&self, range: Range<usize>) -> &Self {
		match self.get(range.clone()) {
			Some(s) => s,
			None => slice_error_fail(self, range),
		}
	}

	fn next_surrogate(&self, from: usize) -> Option<(usize, u16)> {
		let bytes = &self.0;
		let mut at = from;
		// `0xED` also leads `U+D000..=U+D7FF`
		while let Some(found) = memchr::memchr(0xED, &bytes[at..]) {
			let lead = at + found;
			let b = bytes[lead + 1];
			let c = bytes[lead + 2];
			if b >= 0xA0 {
				return Some((
					lead,
					0xD800 | u16::from(b & 0x3F) << 6 | u16::from(c & 0x3F),
				));
			}
			at = lead + 3;
		}
		None
	}

	#[inline]
	fn is_aligned_pattern(&self) -> bool {
		self.first_trail_surrogate().is_none() && self.last_lead_surrogate().is_none()
	}

	#[inline]
	fn first_trail_surrogate(&self) -> Option<u16> {
		match self.0 {
			[0xED, b @ 0xB0..=0xBF, c, ..] => {
				Some(0xD800 | u16::from(b & 0x3F) << 6 | u16::from(c & 0x3F))
			}
			_ => None,
		}
	}

	#[inline]
	fn last_lead_surrogate(&self) -> Option<u16> {
		match self.0 {
			[.., 0xED, b @ 0xA0..=0xAF, c] => {
				Some(0xD800 | u16::from(b & 0x3F) << 6 | u16::from(c & 0x3F))
			}
			_ => None,
		}
	}
}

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
	panic!(
		"byte index {} is not a code point boundary",
		if s.0.get(start).is_none_or(|&b| !(b & 0xC0 == 0x80)) { end } else { start }
	);
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct JsString(Vec<u8>);

impl PartialOrd for JsString {
	#[inline]
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
		Some(self.cmp(other))
	}
}

impl Ord for JsString {
	#[inline]
	fn cmp(&self, other: &Self) -> Ordering {
		(**self).cmp(&**other)
	}
}

impl Hash for JsString {
	#[inline]
	fn hash<H: Hasher>(&self, state: &mut H) {
		(**self).hash(state);
	}
}

impl Deref for JsString {
	type Target = JsStr;

	#[inline]
	fn deref(&self) -> &JsStr {
		// SAFETY: `JsString` holds WTF-8.
		unsafe { JsStr::from_bytes_unchecked(&self.0) }
	}
}

impl From<&str> for JsString {
	#[inline]
	fn from(s: &str) -> Self {
		JsStr::from_str(s).to_owned()
	}
}

impl From<String> for JsString {
	#[inline]
	fn from(s: String) -> Self {
		Self(s.into_bytes()) // UTF-8 is WTF-8
	}
}

impl From<&JsStr> for JsString {
	#[inline]
	fn from(s: &JsStr) -> Self {
		s.to_owned()
	}
}

impl From<Cow<'_, JsStr>> for JsString {
	#[inline]
	fn from(s: Cow<'_, JsStr>) -> Self {
		s.into_owned()
	}
}

impl PartialEq<str> for JsString {
	#[inline]
	fn eq(&self, other: &str) -> bool {
		**self == *other
	}
}

impl PartialEq<JsString> for str {
	#[inline]
	fn eq(&self, other: &JsString) -> bool {
		*self == **other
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

impl FromIterator<CodePoint> for JsString {
	fn from_iter<I: IntoIterator<Item = CodePoint>>(iter: I) -> Self {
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
		// at least one byte each
		self.reserve(iter.size_hint().0);
		iter.for_each(|item| self.push_code_unit(item));
	}
}

impl Extend<char> for JsString {
	fn extend<I: IntoIterator<Item = char>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		// at least one byte each
		self.reserve(iter.size_hint().0);
		iter.for_each(|item| self.push_char(item));
	}
}

impl Extend<CodePoint> for JsString {
	fn extend<I: IntoIterator<Item = CodePoint>>(&mut self, iter: I) {
		let iter = iter.into_iter();
		// at least one byte each
		self.reserve(iter.size_hint().0);
		iter.for_each(|item| self.push_code_point(item));
	}
}

impl<'a> Extend<&'a JsStr> for JsString {
	fn extend<I: IntoIterator<Item = &'a JsStr>>(&mut self, iter: I) {
		iter.into_iter().for_each(|item| self.push_str(item));
	}
}

impl std::fmt::Display for JsString {
	#[inline]
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Display::fmt(&**self, f)
	}
}

impl std::fmt::Debug for JsString {
	#[inline]
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		std::fmt::Debug::fmt(&**self, f)
	}
}

impl std::fmt::Write for JsString {
	#[inline]
	fn write_str(&mut self, s: &str) -> std::fmt::Result {
		self.push_str(s);
		Ok(())
	}

	#[inline]
	fn write_char(&mut self, c: char) -> std::fmt::Result {
		self.push_char(c);
		Ok(())
	}
}

impl JsString {
	#[inline]
	pub const fn new() -> Self {
		Self(Vec::new())
	}

	#[inline]
	pub fn with_capacity(capacity: usize) -> Self {
		Self(Vec::with_capacity(capacity))
	}

	pub fn from_utf16(units: &[u16]) -> Self {
		let mut out = Self::with_capacity(units.len());
		out.extend(units.iter().copied());
		out
	}

	#[inline]
	pub unsafe fn as_mut_vec(&mut self) -> &mut Vec<u8> {
		&mut self.0
	}

	#[inline]
	pub fn reserve(&mut self, additional: usize) {
		self.0.reserve(additional);
	}

	#[inline]
	pub fn capacity(&self) -> usize {
		self.0.capacity()
	}

	#[inline]
	pub fn clear(&mut self) {
		self.0.clear();
	}

	#[inline]
	pub fn truncate(&mut self, new_len: usize) {
		if new_len <= self.len() {
			assert!(self.is_code_point_boundary(new_len));
			self.0.truncate(new_len);
		}
	}

	#[inline]
	pub fn split_off(&mut self, at: usize) -> Self {
		assert!(self.is_code_point_boundary(at));
		Self(self.0.split_off(at))
	}

	pub fn replace_range<S: AsRef<JsStr> + ?Sized>(
		&mut self,
		range: Range<usize>,
		with: &S,
	) {
		let _ = self.check_range(range.clone());
		let with = with.as_ref();
		let head_lead = self[..range.start].last_lead_surrogate().is_some();
		let tail_trail = self[range.end..].first_trail_surrogate().is_some();
		let merges = if with.is_empty() {
			head_lead && tail_trail
		} else {
			(head_lead && with.first_trail_surrogate().is_some())
				|| (with.last_lead_surrogate().is_some() && tail_trail)
		};
		if !merges {
			self.0.splice(range, with.0.iter().copied());
			return;
		}
		// rare: merge at left / right / both seams
		let tail = self.0.split_off(range.end);
		self.0.truncate(range.start);
		self.push_str(with);
		// SAFETY: `range.end` is on code point boundary -> WTF-8.
		self.push_str(unsafe { JsStr::from_bytes_unchecked(&tail) });
	}

	pub fn push_str<S: AsRef<JsStr> + ?Sized>(&mut self, s: &S) {
		let other = s.as_ref();
		match (self.last_lead_surrogate(), other.first_trail_surrogate()) {
			(Some(lead), Some(trail)) => {
				let rest = &other.0[3..];
				self.0.truncate(self.0.len() - 3);
				self.0.reserve(4 + rest.len());
				self.push_code_point_raw(CodePoint::from_surrogate_pair(lead, trail));
				self.0.extend_from_slice(rest);
			}
			_ => self.0.extend_from_slice(&other.0),
		}
	}

	#[inline]
	pub fn push_utf8(&mut self, s: &str) {
		// UTF-8 never starts with trail surrogate
		self.0.extend_from_slice(s.as_bytes());
	}

	pub fn push_utf8_lossy(&mut self, bytes: &[u8]) {
		self.reserve(bytes.len());
		for chunk in bytes.utf8_chunks() {
			self.push_utf8(chunk.valid());
			if !chunk.invalid().is_empty() {
				self.push_char(char::REPLACEMENT_CHARACTER);
			}
		}
	}

	#[inline]
	pub fn push_char(&mut self, c: char) {
		self.push_code_point_raw(CodePoint::from_char(c));
	}

	#[inline]
	pub fn push_code_unit(&mut self, unit: u16) {
		self.push_code_point(CodePoint::from(unit));
	}

	#[inline]
	pub fn push_code_point(&mut self, mut code_point: CodePoint) {
		if let Some(trail) = code_point.to_trail_surrogate()
			&& let Some(lead) = self.last_lead_surrogate()
		{
			self.0.truncate(self.0.len() - 3);
			code_point = CodePoint::from_surrogate_pair(lead, trail);
		}
		self.push_code_point_raw(code_point);
	}

	#[inline]
	fn push_code_point_raw(&mut self, code_point: CodePoint) {
		let mut bytes = [0; 4];
		self.0.extend_from_slice(code_point.encode_wtf8(&mut bytes));
	}
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CodePoint(u32);

impl From<char> for CodePoint {
	#[inline]
	fn from(value: char) -> Self {
		Self::from_char(value)
	}
}

impl From<u16> for CodePoint {
	#[inline]
	fn from(unit: u16) -> Self {
		Self(u32::from(unit))
	}
}

impl std::fmt::Debug for CodePoint {
	#[inline]
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "U+{:04X}", self.0)
	}
}

impl CodePoint {
	#[inline]
	pub const fn from_char(value: char) -> Self {
		Self(value as u32)
	}

	#[inline]
	pub const fn from_u32(value: u32) -> Option<Self> {
		if value <= 0x10FFFF { Some(Self(value)) } else { None }
	}
	#[inline]
	pub const unsafe fn from_u32_unchecked(value: u32) -> Self {
		Self(value)
	}

	#[inline]
	fn from_surrogate_pair(lead: u16, trail: u16) -> Self {
		Self(0x10000 + (u32::from(lead & 0x3FF) << 10 | u32::from(trail & 0x3FF)))
	}

	#[inline]
	pub const fn to_char(self) -> Option<char> {
		match self.0 {
			0xD800..=0xDFFF => None,
			// SAFETY: not surrogate, <= 0x10FFFF.
			valid => Some(unsafe { char::from_u32_unchecked(valid) }),
		}
	}

	#[inline]
	pub const fn to_char_lossy(self) -> char {
		match self.to_char() {
			Some(c) => c,
			None => char::REPLACEMENT_CHARACTER,
		}
	}

	#[inline]
	pub const fn to_u32(self) -> u32 {
		self.0
	}

	#[inline]
	pub const fn to_lead_surrogate(self) -> Option<u16> {
		match self.0 {
			lead @ 0xD800..=0xDBFF => Some(lead as u16),
			_ => None,
		}
	}

	#[inline]
	pub const fn to_trail_surrogate(self) -> Option<u16> {
		match self.0 {
			trail @ 0xDC00..=0xDFFF => Some(trail as u16),
			_ => None,
		}
	}

	#[inline]
	fn to_surrogate_pair(self) -> Option<(u16, u16)> {
		let offset = self.0.checked_sub(0x10000)?;
		Some((0xD800 | (offset >> 10) as u16, 0xDC00 | (offset & 0x3FF) as u16))
	}

	#[inline]
	fn is_js_whitespace(self) -> bool {
		u16::try_from(self.0).is_ok_and(super::is_whitespace)
	}

	#[inline]
	const fn len_wtf8(self) -> usize {
		match self.0 {
			..0x80 => 1,
			0x80..0x800 => 2,
			0x800..0x10000 => 3,
			_ => 4,
		}
	}

	#[inline]
	fn encode_wtf8(self, dst: &mut [u8; 4]) -> &[u8] {
		match self.to_char() {
			Some(c) => c.encode_utf8(dst).as_bytes(),
			// surrogates are 3 bytes
			None => {
				dst[0] = 0xED;
				dst[1] = 0x80 | (self.0 >> 6 & 0x3F) as u8;
				dst[2] = 0x80 | (self.0 & 0x3F) as u8;
				&dst[..3]
			}
		}
	}
}

#[derive(Clone, Debug)]
pub struct CodePoints<'a> {
	bytes: std::slice::Iter<'a, u8>,
}

impl std::iter::FusedIterator for CodePoints<'_> {}

impl Iterator for CodePoints<'_> {
	type Item = CodePoint;

	fn next(&mut self) -> Option<CodePoint> {
		let x = *self.bytes.next()?;
		if x < 0x80 {
			return Some(CodePoint(u32::from(x)));
		}
		let init = u32::from(x & 0x1F);
		// SAFETY: WTF-8 has continuation byte.
		let y = unsafe { *self.bytes.next().unwrap_unchecked() };
		let mut point = init << 6 | u32::from(y & 0x3F);
		if x >= 0xE0 {
			// SAFETY: as above.
			let z = unsafe { *self.bytes.next().unwrap_unchecked() };
			let y_z = u32::from(y & 0x3F) << 6 | u32::from(z & 0x3F);
			point = init << 12 | y_z;
			if x >= 0xF0 {
				// SAFETY: as above.
				let w = unsafe { *self.bytes.next().unwrap_unchecked() };
				point = (init & 0x07) << 18 | y_z << 6 | u32::from(w & 0x3F);
			}
		}
		Some(CodePoint(point))
	}

	fn size_hint(&self) -> (usize, Option<usize>) {
		let len = self.bytes.len();
		(len.div_ceil(4), Some(len))
	}
}

impl DoubleEndedIterator for CodePoints<'_> {
	fn next_back(&mut self) -> Option<CodePoint> {
		let w = *self.bytes.next_back()?;
		if w < 0x80 {
			return Some(CodePoint(u32::from(w)));
		}
		// SAFETY: WTF-8 has preceding byte.
		let z = unsafe { *self.bytes.next_back().unwrap_unchecked() };
		let mut point = u32::from(z & 0x1F);
		if z & 0xC0 == 0x80 {
			// SAFETY: as above.
			let y = unsafe { *self.bytes.next_back().unwrap_unchecked() };
			point = u32::from(y & 0x0F);
			if y & 0xC0 == 0x80 {
				// SAFETY: as above.
				let x = unsafe { *self.bytes.next_back().unwrap_unchecked() };
				point = u32::from(x & 0x07) << 6 | u32::from(y & 0x3F);
			}
			point = point << 6 | u32::from(z & 0x3F);
		}
		Some(CodePoint(point << 6 | u32::from(w & 0x3F)))
	}
}

#[derive(Clone, Debug)]
pub struct CodeUnits<'a> {
	code_points: CodePoints<'a>,
	low: u16,
}

impl std::iter::FusedIterator for CodeUnits<'_> {}

impl Iterator for CodeUnits<'_> {
	type Item = u16;

	fn next(&mut self) -> Option<u16> {
		if self.low != 0 {
			return Some(std::mem::take(&mut self.low));
		}
		let point = self.code_points.next()?;
		Some(match point.to_surrogate_pair() {
			None => point.0 as u16,
			Some((lead, trail)) => {
				self.low = trail;
				lead
			}
		})
	}

	fn size_hint(&self) -> (usize, Option<usize>) {
		let len = self.code_points.bytes.len();
		let low = usize::from(self.low != 0);
		(len.div_ceil(3) + low, Some(len + low))
	}
}

#[derive(Clone, Debug)]
pub struct JsSplit<'a> {
	rest: Option<&'a JsStr>,
	pat: &'a str,
}

impl std::iter::FusedIterator for JsSplit<'_> {}

impl<'a> Iterator for JsSplit<'a> {
	type Item = &'a JsStr;

	#[inline(always)]
	fn next(&mut self) -> Option<&'a JsStr> {
		let rest = self.rest?;
		if self.pat.is_empty() {
			let len = match rest.0[0] {
				..0x80 => 1,
				0x80..0xE0 => 2,
				0xE0..0xF0 => 3,
				_ => 4,
			};
			// SAFETY: `len` is on code point boundary.
			let head = unsafe { rest.get_unchecked(0..len) };
			let tail = unsafe { rest.get_unchecked(len..rest.len()) };
			self.rest = (!tail.is_empty()).then_some(tail);
			return Some(head);
		}
		match rest.split_once(self.pat) {
			Some((part, tail)) => {
				self.rest = Some(tail);
				Some(part)
			}
			None => self.rest.take(),
		}
	}
}

pub(crate) struct Replacer<'a> {
	s: &'a JsStr,
	matches: Matches,
}

impl<'a> Replacer<'a> {
	pub fn new(s: &'a JsStr, from: &JsStr) -> Self {
		let matches = if from.is_empty() || !from.is_aligned_pattern() {
			let (units, len, at) = s.find_units(from);
			Matches::Units { units, len, at }
		} else if s.len() <= 256 {
			// skip `memmem` setup on short `s`
			let mut at = Vec::new();
			let mut pos = 0;
			while let Some(found) = memchr::memchr(from.0[0], &s.0[pos..]) {
				let start = pos + found;
				if s.0[start..].starts_with(&from.0) {
					at.push(start);
					pos = start + from.len();
				} else {
					pos = start + 1;
				}
			}
			Matches::Bytes { len: from.len(), at }
		} else {
			Matches::Bytes {
				len: from.len(),
				at: memchr::memmem::find_iter(&s.0, &from.0).collect(),
			}
		};
		Self { s, matches }
	}

	pub fn is_empty(&self) -> bool {
		match &self.matches {
			Matches::Bytes { at, .. } | Matches::Units { at, .. } => at.is_empty(),
		}
	}

	pub fn push(&self, out: &mut JsString, to: &JsStr) {
		let (len, at, end) = match &self.matches {
			Matches::Bytes { len, at } => {
				out.reserve(self.s.len() - at.len() * len + at.len() * to.len());
				(*len, at.as_slice(), self.s.len())
			}
			Matches::Units { units, len, at } => (*len, at.as_slice(), units.len()),
		};
		let dollars = to.contains("$");
		let mut last = 0;
		for &start in at {
			self.push_slice(out, last..start);
			last = start + len;
			if !dollars {
				out.push_str(to);
				continue;
			}
			let mut rest = to;
			while let Some(dollar) = rest.find("$") {
				out.push_str(&rest[..dollar]);
				let next = rest.0.get(dollar + 1).copied();
				match next {
					Some(b'&') => self.push_slice(out, start..last),
					Some(b'`') => self.push_slice(out, 0..start),
					Some(b'\'') => self.push_slice(out, last..end),
					_ => out.push_utf8("$"),
				}
				let skip = usize::from(next.is_some_and(|b| b"$&`'".contains(&b)));
				rest = &rest[dollar + 1 + skip..];
			}
			out.push_str(rest);
		}
		self.push_slice(out, last..end);
	}

	#[inline(always)]
	fn push_slice(&self, out: &mut JsString, range: Range<usize>) {
		match &self.matches {
			// SAFETY: `Matches::Bytes` is on code point boundaries.
			Matches::Bytes { .. } => out.push_str(unsafe { self.s.get_unchecked(range) }),
			Matches::Units { units, .. } => out.extend(units[range].iter().copied()),
		}
	}
}

enum Matches {
	Bytes { len: usize, at: Vec<usize> },
	Units { units: Vec<u16>, len: usize, at: Vec<usize> },
}
