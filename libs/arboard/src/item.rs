// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checks on an item of the Windows clipboard, whose size and content any program can choose.

use crate::common::Error;

/// The largest item that is read, in bytes. The receiver of a RustDesk clipboard refuses more than
/// 64 MiB (`MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES`). The rest is room for what is not sent: an image's
/// header, colours and colour profile, and the page around an HTML fragment.
pub(crate) const MAX_ITEM_BYTES: usize = 65 * 1024 * 1024;

/// A zeroed buffer for `len` elements, at most `MAX_ITEM_BYTES`. UTF-16 text has the same limit in
/// units, because each takes at least one byte of the UTF-8 that is sent.
pub(crate) fn buffer<T: Clone + Default>(len: usize) -> Result<Vec<T>, Error> {
	let mut buffer = Vec::new();
	if len > MAX_ITEM_BYTES || buffer.try_reserve_exact(len).is_err() {
		let description = format!("a clipboard item of {len} units is too large");
		return Err(Error::Unknown { description });
	}
	buffer.resize(len, T::default());
	Ok(buffer)
}

/// The fragment that the header of `CF_HTML` data names, or all of the data without such a header.
pub(crate) fn html_fragment(mut data: Vec<u8>) -> Result<String, Error> {
	let (mut start, mut end) = (0, data.len());
	for line in data.split(|byte| matches!(byte, b'\r' | b'\n')).filter(|line| !line.is_empty()) {
		// The header ends where the HTML begins.
		let colon = match line.iter().position(|byte| *byte == b':') {
			Some(colon) if line[0] != b'<' => colon,
			_ => break,
		};
		let offset = match &line[..colon] {
			b"StartFragment" => &mut start,
			b"EndFragment" => &mut end,
			_ => continue,
		};
		*offset = std::str::from_utf8(&line[colon + 1..])
			.ok()
			.and_then(|value| value.trim().parse().ok())
			.ok_or(Error::ConversionFailure)?;
	}
	if start > end || end > data.len() {
		return Err(Error::ConversionFailure);
	}
	data.truncate(end);
	data.drain(..start);
	String::from_utf8(data).map_err(|_| Error::ConversionFailure)
}

#[cfg(test)]
mod tests {
	use super::*;

	const BODY: &str = concat!(
		"<html xmlns:o=\"x\">\r\nStartFragment:0\r\n<body><!--StartFragment-->",
		"<b>\u{e9}</b><!--EndFragment--></body></html>",
	);
	const FRAGMENT: &str = "<b>\u{e9}</b>";

	/// `BODY` behind a header that gives these offsets, and the offset of `BODY`.
	fn html(start: &str, end: &str, newline: &str) -> (Vec<u8>, usize) {
		let header = [
			"Version:0.9",
			"StartHTML:-1",
			&format!("StartFragment:{start}"),
			&format!("EndFragment:{end}"),
			"SourceURL:https://example.com/a:b",
			"",
		]
		.join(newline);
		((header.clone() + BODY).into_bytes(), header.len())
	}

	/// The offsets of `FRAGMENT` in what `html` returns for offsets of ten digits.
	fn offsets(newline: &str) -> (usize, usize) {
		let start = html(&"0".repeat(10), &"0".repeat(10), newline).1 + BODY.find("<b>").unwrap();
		(start, start + FRAGMENT.len())
	}

	#[test]
	fn the_named_fragment_is_returned() {
		for newline in ["\r\n", "\n", "\r"] {
			let (start, end) = offsets(newline);
			let (data, _) = html(&format!("{start:010}"), &format!("{end:010}"), newline);
			assert_eq!(html_fragment(data).unwrap(), FRAGMENT);
		}
		assert_eq!(html_fragment(b"<p>a: b</p>".to_vec()).unwrap(), "<p>a: b</p>");
		assert_eq!(html_fragment(Vec::new()).unwrap(), "");
	}

	#[test]
	fn a_fragment_outside_the_data_is_refused() {
		let (start, end) = offsets("\r\n");
		let len = html(&"0".repeat(10), &"0".repeat(10), "\r\n").0.len();
		for (start, end) in [
			// The length fits in the data, but the start does not.
			(len + 1, len + 2),
			(1_000_000_000, 1_000_000_008),
			(start, len + 1),
			(end, start),
			(len, 0),
			// Inside the two bytes of a character.
			(start + "<b>".len() + 1, end),
		] {
			let (data, _) = html(&format!("{start:010}"), &format!("{end:010}"), "\r\n");
			assert_eq!(data.len(), len);
			assert!(html_fragment(data).is_err(), "{start}..{end}");
		}
		for offset in ["", "-1", "x", "18446744073709551615", "18446744073709551616"] {
			assert!(html_fragment(html(offset, "10", "\r\n").0).is_err(), "start {offset:?}");
			assert!(html_fragment(html("10", offset, "\r\n").0).is_err(), "end {offset:?}");
		}
	}

	#[test]
	fn every_pair_of_offsets_is_refused_or_exact() {
		let len = html("000", "000", "\n").0.len();
		for start in 0..len + 3 {
			for end in 0..len + 3 {
				let (data, _) = html(&format!("{start:03}"), &format!("{end:03}"), "\n");
				let expected = data.get(start..end).and_then(|bytes| std::str::from_utf8(bytes).ok());
				assert_eq!(html_fragment(data.clone()).ok().as_deref(), expected, "{start}..{end}");
			}
		}
	}

	#[test]
	fn an_item_over_the_limit_gets_no_buffer() {
		assert_eq!(buffer::<u8>(3).unwrap(), [0u8; 3]);
		assert!(buffer::<u8>(0).unwrap().is_empty());
		assert_eq!(buffer::<u16>(MAX_ITEM_BYTES).unwrap().len(), MAX_ITEM_BYTES);
		for len in [MAX_ITEM_BYTES + 1, isize::MAX as usize, usize::MAX] {
			assert!(buffer::<u8>(len).is_err());
			assert!(buffer::<u16>(len).is_err());
		}
	}
}
