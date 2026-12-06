use std::ops::Range;

pub(crate) mod b64;
pub(crate) mod json;
mod jsstr;

pub(crate) use jsstr::Replacer;
pub use jsstr::{JsSplit, JsStr, JsString};

/// = JS `LineTerminator` test
#[inline(always)]
pub(crate) fn is_line_terminator(unit: u16) -> bool {
	matches!(unit, 0xA | 0xD | 0x2028 | 0x2029)
}

/// = JS `\s` test for ASCII byte
#[inline(always)]
pub(crate) fn is_ascii_whitespace(b: u8) -> bool {
	// not `u8::is_ascii_whitespace`: JS adds VT
	matches!(b, 9..=13 | b' ')
}

/// = JS `\s` test for 1 unit
#[inline(always)]
pub(crate) fn is_whitespace(unit: u16) -> bool {
	// JS adds BOM, drops NEL
	char::from_u32(u32::from(unit))
		.is_some_and(|c| c == '\u{FEFF}' || (c != '\u{85}' && c.is_whitespace()))
}

/// = JS array index test (`< 2^32 - 1`)
pub(crate) fn is_array_index(x: f64) -> bool {
	x >= 0.0 && x.fract() == 0.0 && x < f64::from(u32::MAX)
}

/// `String(x)` has no `e+`/`e-`; NaN -> false
#[inline(always)]
pub(crate) fn is_plain_num(x: f64) -> bool {
	x == 0.0 || x.is_infinite() || (1e-6..1e21).contains(&x.abs())
}

/// = JS `Math.round` (ties -> +inf)
#[inline(always)]
pub(crate) fn math_round(x: f64) -> f64 {
	let floor = x.floor();
	let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
	// `-0.5 <= x < 0` rounds to `-0`, not `-1 + 1 = +0`
	if rounded == 0.0 && x.is_sign_negative() { -0.0 } else { rounded }
}

/// = JS `Math.pow` / `**`
#[inline(always)]
pub(crate) fn math_pow(x: f64, y: f64) -> f64 {
	// Rust `powf` returns `1.0` here
	if y.is_nan() || (x.abs() == 1.0 && y.is_infinite()) { f64::NAN } else { x.powf(y) }
}

/// = JS `%`; exact int path
#[inline(always)]
pub(crate) fn math_rem(x: f64, y: f64) -> f64 {
	// 2^53 limit; avoids saturated `i64` casts
	const LIM: f64 = 9_007_199_254_740_992.0;
	let (xi, yi) = (x as i64, y as i64);
	if xi as f64 == x && yi as f64 == y && yi != 0 && x.abs() < LIM && y.abs() < LIM {
		let r = (xi % yi) as f64;
		// JS `-4 % 2` is `-0`
		return if r == 0.0 && x.is_sign_negative() { -0.0 } else { r };
	}
	x % y
}

/// = JS `a.at(i)` index; `None` if out
pub(crate) fn rel_index(i: f64, len: usize) -> Option<usize> {
	let i = to_int_or_inf(i);
	let i = if i < 0.0 { i + len as f64 } else { i };
	(0.0..len as f64).contains(&i).then_some(i as usize)
}

/// = JS `a.splice(start, count, ...)` range
pub(crate) fn splice_range(start: f64, count: f64, len: usize) -> Range<usize> {
	let len = len as f64;
	let start = to_int_or_inf(start);
	let start = if start < 0.0 { (len + start).max(0.0) } else { start.min(len) };
	let count = to_int_or_inf(count).clamp(0.0, len - start);
	start as usize..(start + count) as usize
}

/// = JS `ToBoolean` for f64
pub(crate) fn to_boolean(x: f64) -> bool {
	x != 0.0 && !x.is_nan()
}

/// = JS `Number(s)`
pub(crate) fn to_number(s: &JsStr) -> f64 {
	let bytes = s.trim().as_bytes();
	if bytes.is_empty() {
		return 0.0;
	}
	if let Some((x, len)) = fast_int(bytes)
		&& len == bytes.len()
	{
		return x;
	}
	if let [b'0', radix, digits @ ..] = bytes {
		match radix {
			b'x' | b'X' => return parse_radix(digits, 4),
			b'o' | b'O' => return parse_radix(digits, 3),
			b'b' | b'B' => return parse_radix(digits, 1),
			_ => {}
		}
	}
	if scan_float(bytes) == Some(bytes.len()) { parse_f64(bytes) } else { f64::NAN }
}

/// = JS `ToIntegerOrInfinity`
pub(crate) fn to_int_or_inf(x: f64) -> f64 {
	if x.is_nan() { 0.0 } else { x.trunc() }
}

/// = JS `ToInt32`
pub(crate) fn to_int32(x: f64) -> i32 {
	if x.is_finite() { x.trunc().rem_euclid(4294967296.0) as u32 as i32 } else { 0 }
}

/// = JS `ToUint16`
pub(crate) fn to_uint16(x: f64) -> u16 {
	if x.is_finite() { x.trunc().rem_euclid(65536.0) as u16 } else { 0 }
}

/// = JS `parseFloat(s)`
pub(crate) fn parse_float(s: &JsStr) -> f64 {
	if let Some((x, _)) = fast_int(s.as_bytes()) {
		return x;
	}
	let bytes = s.trim_start().as_bytes();
	scan_float(bytes).map_or(f64::NAN, |end| parse_f64(&bytes[..end]))
}

/// = JS `parseInt(s)`; `hex` -> base 16
pub(crate) fn parse_int(s: &JsStr, hex: bool) -> f64 {
	let bytes = s.trim_start().as_bytes();
	let (neg, bytes) = match bytes {
		[b'-', rest @ ..] => (true, rest),
		[b'+', rest @ ..] => (false, rest),
		_ => (false, bytes),
	};
	let (hex, bytes) = match bytes {
		[b'0', b'x' | b'X', rest @ ..] => (true, rest),
		_ => (hex, bytes),
	};
	let len = bytes
		.iter()
		.take_while(|b| if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() })
		.count();
	if len == 0 {
		return f64::NAN;
	}
	let x = if hex { parse_radix(&bytes[..len], 4) } else { parse_f64(&bytes[..len]) };
	if neg { -x } else { x }
}

/// = JS `s.repeat(count)` count; `None` = `RangeError`
pub(crate) fn repeat_count(s: &JsStr, count: f64) -> Option<usize> {
	// V8 max string length
	const MAX_LEN: f64 = ((1 << 29) - 24) as f64;
	let count = to_int_or_inf(count);
	if count < 0.0 || count == f64::INFINITY {
		return None;
	}
	if s.is_empty() {
		return Some(0);
	}
	if s.len_units() as f64 * count > MAX_LEN {
		return None;
	}
	Some(count as usize)
}

/// = JS `n.toString(16)` for ints
pub(crate) fn push_hex(out: &mut JsString, x: f64) {
	if !x.is_finite() {
		return push_number(out, x);
	}
	debug_assert!(x.fract() == 0.0, "only integers are supported");
	if x < 0.0 {
		out.push_str("-");
	}
	let x = x.abs();
	let (mut n, zeros) = if x < 18_446_744_073_709_551_616.0 {
		(x as u64, 0)
	} else {
		// `x >= 2^64`: `mant * 2^exp` as hex
		let bits = x.to_bits();
		let exp = (bits >> 52 & 0x7FF) as u32 - 1075;
		let mant = (bits & ((1 << 52) - 1)) | 1 << 52;
		(mant << (exp % 4), exp / 4)
	};
	let mut buf = [0u8; 16];
	let mut at = buf.len();
	loop {
		at -= 1;
		buf[at] = b"0123456789abcdef"[(n & 0xF) as usize];
		n >>= 4;
		if n == 0 {
			break;
		}
	}
	// SAFETY: ASCII hex digits.
	out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[at..]) });
	for _ in 0..zeros {
		out.push_str("0");
	}
}

/// = JS `n.toFixed(digits)`; `None` = `RangeError`
pub(crate) fn push_fixed(out: &mut JsString, x: f64, digits: f64) -> Option<()> {
	let digits = to_int_or_inf(digits);
	if !(0.0..=100.0).contains(&digits) {
		return None;
	}
	out.push_str(ryu_js::Buffer::new().format_to_fixed(x, digits as u8));
	Some(())
}

/// = JS `String(n)` for f64
pub(crate) fn push_number(out: &mut JsString, x: f64) {
	// fast path: exact int `< 2^53`
	if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
		let mut buf = [0u8; 17];
		let mut at = buf.len();
		let mut n = x.abs() as u64;
		loop {
			at -= 1;
			buf[at] = b'0' + (n % 10) as u8;
			n /= 10;
			if n == 0 {
				break;
			}
		}
		if x < 0.0 {
			at -= 1;
			buf[at] = b'-';
		}
		// SAFETY: ASCII digits and sign.
		return out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[at..]) });
	}
	out.push_str(ryu_js::Buffer::new().format(x));
}

/// = JS `new TextDecoder().decode(bytes)`
pub(crate) fn decode_text(out: &mut JsString, bytes: &[u8]) {
	// drops leading BOM
	let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
	out.push_utf8_lossy(bytes);
}

/// Length of float prefix; `None` if none
fn scan_float(bytes: &[u8]) -> Option<usize> {
	let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
	if bytes[sign..].starts_with(b"Infinity") {
		return Some(sign + b"Infinity".len());
	}
	let digits =
		|at: usize| at + bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
	let int = digits(sign);
	let mut end = int;
	if bytes.get(end) == Some(&b'.') {
		end = digits(end + 1);
	}
	if end - sign <= usize::from(end > int) {
		return None; // no digits (e.g. `.`)
	}
	if matches!(bytes.get(end), Some(b'e' | b'E')) {
		let at = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
		let exp = digits(at);
		if exp > at {
			end = exp;
		}
	}
	Some(end)
}

/// Fast parse of <= 15 digit int
fn fast_int(bytes: &[u8]) -> Option<(f64, usize)> {
	let sign = usize::from(bytes.first() == Some(&b'-'));
	let digits = bytes[sign..].iter().take_while(|b| b.is_ascii_digit()).count();
	let end = sign + digits;
	// `<= 15` digits fit in `f64`
	if !(1..=15).contains(&digits) || matches!(bytes.get(end), Some(b'.' | b'e' | b'E'))
	{
		return None;
	}
	let n = bytes[sign..end].iter().fold(0u64, |n, &d| n * 10 + u64::from(d - b'0'));
	let x = n as f64;
	Some((if sign == 1 { -x } else { x }, end))
}

/// Parse decimal text; NaN if bad
fn parse_f64(bytes: &[u8]) -> f64 {
	std::str::from_utf8(bytes).ok().and_then(|s| s.parse().ok()).unwrap_or(f64::NAN)
}

/// Digits in base `2^bits` -> f64, round-to-even
fn parse_radix(digits: &[u8], bits: u32) -> f64 {
	if digits.is_empty() {
		return f64::NAN;
	}
	let (mut head, mut len, mut extra, mut sticky) = (0u64, 0, 0i32, false);
	for &d in digits {
		let Some(d) = (d as char).to_digit(1 << bits) else {
			return f64::NAN;
		};
		for i in (0..bits).rev() {
			let bit = u64::from(d >> i & 1);
			if len == 0 && bit == 0 {
				continue;
			}
			if len < 64 {
				head = head << 1 | bit;
				len += 1;
			} else {
				extra = extra.saturating_add(1);
				sticky |= bit == 1;
			}
		}
	}
	// round-to-even via sticky low bit
	(head | u64::from(sticky)) as f64 * exact_exp2(extra)
}

fn exact_exp2(exp: i32) -> f64 {
	debug_assert!(exp >= -1022, "subnormal powers are not supported");
	if exp > 1023 { f64::INFINITY } else { f64::from_bits(((exp + 1023) as u64) << 52) }
}
