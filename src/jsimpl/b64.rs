use std::ptr;

use super::{JsStr, JsString};

const SKIP: u8 = 0xFE;
const STOP: u8 = 0xFF;
const DIGITS: &[u8; 64] =
	b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const DECODE: [u8; 256] = {
	let mut table = [SKIP; 256];
	let mut i = 0;
	while i < 64 {
		table[DIGITS[i] as usize] = i as u8;
		i += 1;
	}
	table[b'-' as usize] = 62;
	table[b'_' as usize] = 63;
	table[b'=' as usize] = STOP;
	table
};

/// Appends Node's `buf.toString('base64')`.
pub(crate) fn encode(bytes: &[u8], out: &mut JsString) {
	let buf = out.as_mut_vec();
	buf.reserve(bytes.len().div_ceil(3) * 4);
	for chunk in bytes.chunks(3) {
		let byte = |i| chunk.get(i).map_or(0, |&b| u32::from(b));
		let n = byte(0) << 16 | byte(1) << 8 | byte(2);
		for i in 0..4 {
			let digit = DIGITS[(n >> (18 - 6 * i) & 0x3F) as usize];
			buf.push(if i <= chunk.len() { digit } else { b'=' });
		}
	}
}

/// Node's lenient `Buffer.from(s, 'base64')`.
pub(crate) fn decode(s: &JsStr) -> Vec<u8> {
	let bytes = s.as_bytes();
	let len = bytes.len();
	let cap = len / 4 * 3 + (len & 3).saturating_sub(1);
	let mut out = Vec::<u8>::with_capacity(cap);
	let dst = out.as_mut_ptr();
	let (mut at, mut written) = (0, 0);
	// ASCII fast path; stops at `bits == 0` (CESU-8 boundary)
	loop {
		for chunk in bytes[at..].as_chunks::<16>().0 {
			let d = chunk.map(|b| DECODE[b as usize]);
			if d.iter().fold(0, |a, &b| a | b) >= 64 {
				break;
			}
			let pack = |d: &[u8]| {
				(u64::from(d[0]) << 58
					| u64::from(d[1]) << 52
					| u64::from(d[2]) << 46
					| u64::from(d[3]) << 40
					| u64::from(d[4]) << 34
					| u64::from(d[5]) << 28
					| u64::from(d[6]) << 22
					| u64::from(d[7]) << 16)
					.to_be_bytes()
			};
			// SAFETY: `4 * written <= 3 * at` and `at + 16 <= len`, so `written + 12 <= cap`
			unsafe {
				ptr::copy_nonoverlapping(pack(&d[..8]).as_ptr(), dst.add(written), 6);
				ptr::copy_nonoverlapping(pack(&d[8..]).as_ptr(), dst.add(written + 6), 6);
			}
			written += 12;
			at += 16;
		}
		for chunk in bytes[at..].as_chunks::<4>().0 {
			let [d0, d1, d2, d3] = chunk.map(|b| DECODE[b as usize]);
			if (d0 | d1 | d2 | d3) >= 64 {
				break;
			}
			let n = u32::from(d0) << 26
				| u32::from(d1) << 20
				| u32::from(d2) << 14
				| u32::from(d3) << 8;
			// SAFETY: `4 * written <= 3 * at` and `at + 4 <= len`, so `written + 3 <= cap`
			unsafe {
				ptr::copy_nonoverlapping(n.to_be_bytes().as_ptr(), dst.add(written), 3);
			}
			written += 3;
			at += 4;
		}
		// skip ignored ASCII between groups
		let start = at;
		while at < len && bytes[at] < 0x80 && DECODE[bytes[at] as usize] == SKIP {
			at += 1;
		}
		if at == start {
			break;
		}
	}
	// SAFETY: `written <= cap` and `out[..written]` are initialized
	unsafe { out.set_len(written) };
	if at == len || bytes[at] == b'=' {
		return out;
	}
	let rest = &s[at..];
	if rest.as_bytes().is_ascii() {
		decode_tail(rest.as_bytes().iter().copied(), &mut out);
	} else {
		// Node reads only the low byte of each UTF-16 unit
		decode_tail(rest.units().map(|unit| unit as u8), &mut out);
	}
	out
}

/// Decode base64 digits until `=`; skip junk
fn decode_tail(chars: impl Iterator<Item = u8>, out: &mut Vec<u8>) {
	let (mut acc, mut bits) = (0u32, 0);
	for c in chars {
		let digit = DECODE[c as usize];
		if digit >= 64 {
			if digit == STOP {
				break;
			}
			continue;
		}
		acc = acc << 6 | u32::from(digit);
		bits += 6;
		if bits >= 8 {
			bits -= 8;
			out.push((acc >> bits) as u8);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Slow reference decoder for tests
	fn decode_ref(s: &JsStr) -> Vec<u8> {
		let mut bytes = Vec::new();
		let (mut acc, mut bits) = (0u32, 0);
		for unit in s.units() {
			let c = unit as u8;
			let digit = match c {
				b'A'..=b'Z' => c - b'A',
				b'a'..=b'z' => c - b'a' + 26,
				b'0'..=b'9' => c - b'0' + 52,
				b'+' | b'-' => 62,
				b'/' | b'_' => 63,
				b'=' => break,
				_ => continue,
			};
			acc = (acc << 6 | u32::from(digit)) & 0xFFF;
			bits += 6;
			if bits >= 8 {
				bits -= 8;
				bytes.push((acc >> bits) as u8);
			}
		}
		bytes
	}

	/// Fast decode = reference decode on cases
	#[test]
	fn matches_reference() {
		let cases = [
			"",
			"A",
			"AB",
			"ABC",
			"ABCD",
			"ABCDE",
			"ABCDEFGH",
			"ABCDEFGHI",
			"YQ==",
			"YWI=",
			"YWJj",
			"QUFBQQ==",
			"QUFBQUFBQQ==",
			"====",
			"A=B",
			"YQ=AAAA",
			"AB-_+/CD",
			"QUFB\r\nQUFB\nQUFB==",
			"QU\nFBQUFB",
			"!!QUFB!!",
			"QUFB\u{0141}\u{0142}\u{0143}\u{0144}",
			"\u{0141}\u{0142}\u{013D}\u{0143}",
			"QUFB😀QUFB",
		];
		for case in cases {
			let s = JsStr::from_utf8(case);
			assert_eq!(decode(&s), decode_ref(&s), "{case:?}");
		}

		// lone surrogates and round-trip across sizes 0..=128
		let mut s = JsString::from("QUFB");
		s.push_unit(0xD841); // low byte 0x41 ('A')
		s.push_unit(0xD842); // low byte 0x42 ('B')
		s.push_unit(0xD83D); // low byte 0x3D ('=')
		s.push_str("QUFB");
		assert_eq!(decode(&s), decode_ref(&s));

		for len in 0..=128 {
			let raw: Vec<u8> = (0..len).map(|i| (i * 37 + 13) as u8).collect();
			let mut enc = JsString::new();
			encode(&raw, &mut enc);
			assert_eq!(decode(&enc), raw);
			assert_eq!(decode(&enc), decode_ref(&enc));
		}
	}
}
