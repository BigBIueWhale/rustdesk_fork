// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Limits on reading the clipboard, whose content any program on the desktop can choose.

use crate::{common::Error, ClipboardData, ClipboardFormat, ImageData};
use std::{
	borrow::Cow,
	time::{Duration, Instant},
};

/// The most that one read keeps, over all formats. The receiver of a RustDesk clipboard refuses the
/// whole update if it is larger (`MAX_NATIVE_CLIPBOARD_TOTAL_BYTES`), so more would lose everything.
const MAX_READ_BYTES: usize = 256 * 1024 * 1024;

/// How long one read waits for the program that owns the clipboard, over all formats.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the owner may take to begin with one item. It can need seconds to produce an image.
#[cfg(target_os = "linux")]
const ANSWER_TIMEOUT: Duration = Duration::from_secs(4);

/// What one item may use of a read.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
	/// The most bytes that it may keep.
	pub(crate) bytes: usize,
	/// When the read gives up. Windows and macOS do not let us bound the wait for an owner.
	#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
	pub(crate) deadline: Instant,
	/// How long the owner may take to answer, within the deadline.
	#[cfg(target_os = "linux")]
	pub(crate) answer_timeout: Duration,
}

impl Room {
	/// For a read of a single format.
	pub(crate) fn new() -> Self {
		Self {
			bytes: MAX_READ_BYTES,
			deadline: Instant::now() + READ_TIMEOUT,
			#[cfg(target_os = "linux")]
			answer_timeout: ANSWER_TIMEOUT,
		}
	}

	#[cfg(target_os = "linux")]
	pub(crate) fn is_over(&self) -> bool {
		Instant::now() >= self.deadline
	}

	/// For what must be known before anything else is read.
	pub(crate) fn patient(self) -> Self {
		Self {
			#[cfg(target_os = "linux")]
			answer_timeout: READ_TIMEOUT,
			..self
		}
	}

	/// The most bytes that the item may have before it is converted: UTF-16 text can be twice as long
	/// as the UTF-8 that is kept, a 16-bit image twice as large as its RGBA, and an image also has a
	/// header and a colour profile, and an HTML fragment a page around it.
	pub(crate) fn raw_bytes(&self) -> usize {
		self.bytes * 2 + 1024 * 1024
	}
}

/// A special format by which an application recognises a clipboard that it has set itself.
#[derive(Clone, Copy)]
pub(crate) struct Mark<'a> {
	pub(crate) name: &'a str,
	pub(crate) is_ours: &'a dyn Fn(&[u8]) -> bool,
}

/// Reads the formats one after another out of one budget. An item that is refused or cannot be read
/// is `ClipboardData::None`; the others are still read. It is an error only if none could be read.
///
/// The mark is read before anything else can use up the time. Returns `None` if the clipboard is
/// ours, and an error if the owner does not say.
pub(crate) fn read_formats(
	mut room: Room,
	mark: Option<Mark<'_>>,
	formats: &[ClipboardFormat],
	mut read: impl FnMut(&ClipboardFormat, Room) -> Result<ClipboardData, Error>,
) -> Result<Option<Vec<ClipboardData>>, Error> {
	if let Some(mark) = mark {
		match read(&ClipboardFormat::Special(mark.name), room.patient()) {
			Ok(ClipboardData::Special((_, data))) if (mark.is_ours)(&data) => return Ok(None),
			Err(error @ (Error::OwnerNotResponding | Error::ClipboardOccupied)) => return Err(error),
			// Some programs answer a request for any format with what they have.
			_ => {}
		}
	}
	let mut results = Vec::new();
	let mut errors = Vec::new();
	for format in formats {
		let item = read(format, room).and_then(|item| match kept(&item) {
			bytes if bytes > room.bytes => Err(too_large(bytes)),
			bytes => {
				room.bytes -= bytes;
				Ok(item)
			}
		});
		results.push(match item {
			Ok(item) => item,
			Err(Error::ContentNotAvailable) => ClipboardData::None,
			// Another program holds the clipboard, so the other formats cannot be read either.
			Err(Error::ClipboardOccupied) => return Err(Error::ClipboardOccupied),
			Err(error) => {
				log::debug!("Error reading {format:?} from the clipboard: {error:?}");
				errors.push(error);
				ClipboardData::None
			}
		});
	}
	match errors.pop() {
		Some(error) if errors.len() + 1 == formats.len() => Err(error),
		_ => Ok(Some(results)),
	}
}

/// The memory that an item holds.
fn kept(item: &ClipboardData) -> usize {
	let bytes = |bytes: &Cow<'_, [u8]>| match bytes {
		Cow::Owned(bytes) => bytes.capacity(),
		Cow::Borrowed(bytes) => bytes.len(),
	};
	match item {
		ClipboardData::Text(text) | ClipboardData::Html(text) | ClipboardData::Rtf(text) => {
			text.capacity()
		}
		ClipboardData::Image(ImageData::Rgba(image)) => bytes(&image.bytes),
		ClipboardData::Image(ImageData::Png(png)) => bytes(png),
		ClipboardData::Image(ImageData::Svg(svg)) => svg.capacity(),
		ClipboardData::Special((_, data)) => data.capacity(),
		#[cfg(any(target_os = "linux", target_os = "macos"))]
		ClipboardData::FileUrl(urls) => urls.iter().map(kept_in_list).sum(),
		ClipboardData::Unsupported | ClipboardData::None => 0,
	}
}

/// The memory that an entry of a list holds. An empty one is not free.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn kept_in_list(text: &String) -> usize {
	text.capacity() + std::mem::size_of::<String>()
}

/// The items that were read may belong to two clipboards, of which only the first one was checked.
pub(crate) fn changed() -> Error {
	Error::Unknown { description: "the clipboard changed while it was read".to_owned() }
}

pub(crate) fn too_large(bytes: usize) -> Error {
	log::warn!("Not reading a clipboard item: {bytes} bytes are too many or there is no memory");
	Error::Unknown { description: format!("a clipboard item of {bytes} bytes is too large") }
}

/// A zeroed buffer of `len` bytes, if that is within `limit`.
pub(crate) fn buffer(len: usize, limit: usize) -> Result<Vec<u8>, Error> {
	let mut buffer = Vec::new();
	if len > limit || buffer.try_reserve_exact(len).is_err() {
		return Err(too_large(len));
	}
	buffer.resize(len, 0);
	Ok(buffer)
}

/// Appends to an item that may have at most `limit` bytes.
pub(crate) fn append(item: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), Error> {
	let len = item.len().saturating_add(bytes.len());
	if len > limit {
		return Err(too_large(len));
	}
	if len > item.capacity() {
		let capacity = len.max(item.capacity().saturating_mul(2)).min(limit);
		item.try_reserve_exact(capacity - item.len()).map_err(|_| too_large(capacity))?;
	}
	item.extend_from_slice(bytes);
	Ok(())
}

/// Collects characters into a string of at most `limit` bytes.
#[cfg(any(not(target_os = "macos"), test))]
fn collect(chars: impl Iterator<Item = char> + Clone, limit: usize) -> Result<String, Error> {
	let len: usize = chars.clone().map(char::len_utf8).sum();
	let mut text = String::new();
	if len > limit || text.try_reserve_exact(len).is_err() {
		return Err(too_large(len));
	}
	text.extend(chars);
	Ok(text)
}

/// Text in ISO 8859-1, whose code points are those of Unicode.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn latin1(data: &[u8], limit: usize) -> Result<String, Error> {
	collect(data.iter().map(|byte| char::from(*byte)), limit)
}

/// The text of `CF_UNICODETEXT` data, which ends at the first NUL.
#[cfg(any(windows, test))]
pub(crate) fn utf16(data: &[u8], limit: usize) -> Result<String, Error> {
	let units = data.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
	let chars = char::decode_utf16(units.take_while(|unit| *unit != 0));
	if chars.clone().any(|decoded| decoded.is_err()) {
		return Err(Error::ConversionFailure);
	}
	collect(chars.flatten(), limit)
}

/// The same text as `String::from_utf8_lossy`, which can be three times as long as `data`.
#[cfg(any(windows, test))]
pub(crate) fn utf8_lossy(data: Vec<u8>, limit: usize) -> Result<String, Error> {
	let data = match String::from_utf8(data) {
		Ok(text) => return Ok(text),
		Err(error) => error.into_bytes(),
	};
	let mut text = Vec::new();
	let mut rest = &data[..];
	while let Err(error) = std::str::from_utf8(rest) {
		let (valid, invalid) = rest.split_at(error.valid_up_to());
		append(&mut text, valid, limit)?;
		append(&mut text, "\u{fffd}".as_bytes(), limit)?;
		rest = &invalid[error.error_len().unwrap_or(invalid.len())..];
	}
	append(&mut text, rest, limit)?;
	text.shrink_to_fit();
	String::from_utf8(text).map_err(|_| Error::ConversionFailure)
}

/// The fragment that the header of `CF_HTML` data names, or all of the data without such a header.
#[cfg(any(windows, test))]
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
	data.shrink_to_fit();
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

	/// Reads formats that have these sizes, and returns the sizes that were kept.
	fn read_sizes(sizes: &[usize]) -> Vec<Option<usize>> {
		let formats = vec![ClipboardFormat::Rtf; sizes.len()];
		let mut sizes = sizes.iter();
		let results = read_formats(Room::new(), None, &formats, |_, room| {
			let mut data = Vec::new();
			let size = *sizes.next().unwrap();
			append(&mut data, &vec![b'x'; size.min(room.bytes + 1)], room.bytes)?;
			Ok(ClipboardData::Rtf(String::from_utf8(data).unwrap()))
		});
		let kept = |item: &ClipboardData| match item {
			ClipboardData::Rtf(text) => Some(text.len()),
			ClipboardData::None => None,
			other => panic!("{other:?}"),
		};
		results.unwrap().unwrap().iter().map(kept).collect()
	}

	#[test]
	fn formats_share_one_budget() {
		const PART: usize = MAX_READ_BYTES / 8;
		// The second item is refused, and everything else is kept.
		let kept = read_sizes(&[5 * PART, 5 * PART, 2 * PART, 5]);
		assert_eq!(kept, [Some(5 * PART), None, Some(2 * PART), Some(5)]);
		let kept = read_sizes(&[usize::MAX, MAX_READ_BYTES - 1, 2, 1, 1, 0]);
		assert_eq!(kept, [None, Some(MAX_READ_BYTES - 1), None, Some(1), None, Some(0)]);
	}

	#[test]
	fn memory_is_counted_not_length() {
		let formats = [ClipboardFormat::Rtf, ClipboardFormat::Html];
		let results = read_formats(Room::new(), None, &formats, |format, _| match format {
			ClipboardFormat::Rtf => Ok(ClipboardData::Rtf(String::with_capacity(MAX_READ_BYTES + 1))),
			_ => Ok(ClipboardData::Html("kept".to_owned())),
		});
		let results = results.unwrap().unwrap();
		assert!(matches!(results[0], ClipboardData::None));
		assert!(matches!(&results[1], ClipboardData::Html(html) if html == "kept"));
	}

	#[test]
	fn nothing_is_read_from_our_own_clipboard_or_an_unknown_one() {
		let mark = Mark { name: "mark", is_ours: &|data| data == [1] };
		let read = |answer: fn() -> Result<Vec<u8>, Error>| {
			let mut requests = Vec::new();
			let result = read_formats(Room::new(), Some(mark), &[ClipboardFormat::Text], |format, _| {
				requests.push(format!("{format:?}"));
				match format {
					ClipboardFormat::Text => Ok(ClipboardData::Text("text".to_owned())),
					_ => answer().map(|data| ClipboardData::Special(("mark".to_owned(), data))),
				}
			});
			(result, requests)
		};
		let first = "Special(\"mark\")";

		let (result, requests) = read(|| Ok(vec![1]));
		assert!(result.unwrap().is_none());
		assert_eq!(requests, [first]);

		let (result, requests) = read(|| Err(Error::OwnerNotResponding));
		assert!(matches!(result, Err(Error::OwnerNotResponding)));
		assert_eq!(requests, [first]);

		let foreign: [fn() -> Result<Vec<u8>, Error>; 4] = [
			|| Err(Error::ContentNotAvailable),
			|| Err(Error::ConversionFailure),
			|| Ok(b"text".to_vec()),
			|| Ok(Vec::new()),
		];
		for answer in foreign {
			let (result, requests) = read(answer);
			assert!(matches!(&result.unwrap().unwrap()[..], [ClipboardData::Text(text)] if text == "text"));
			assert_eq!(requests, [first, "Text"]);
		}
	}

	#[test]
	fn a_read_fails_only_if_no_format_can_be_read() {
		let formats = [ClipboardFormat::Text, ClipboardFormat::Html];
		assert!(read_formats(Room::new(), None, &formats, |_, room| Err(too_large(room.bytes + 1))).is_err());
		let absent = read_formats(Room::new(), None, &formats, |format, _| match format {
			ClipboardFormat::Text => Err(too_large(usize::MAX)),
			_ => Err(Error::ContentNotAvailable),
		});
		let absent = absent.unwrap().unwrap();
		assert!(matches!(absent[..], [ClipboardData::None, ClipboardData::None]));
		let mut reads = 0;
		let occupied = read_formats(Room::new(), None, &formats, |_, _| {
			reads += 1;
			Err(Error::ClipboardOccupied)
		});
		assert!(matches!(occupied, Err(Error::ClipboardOccupied)));
		assert_eq!(reads, 1);
		assert!(read_formats(Room::new(), None, &[], |_, _| unreachable!()).unwrap().unwrap().is_empty());
	}

	#[test]
	fn an_item_cannot_grow_over_its_limit() {
		assert_eq!(buffer(3, 3).unwrap(), [0u8; 3]);
		assert!(buffer(0, 0).unwrap().is_empty());
		for len in [4, isize::MAX as usize, usize::MAX] {
			assert!(buffer(len, 3).is_err());
		}
		assert!(buffer(usize::MAX, usize::MAX).is_err());
		let mut item = Vec::new();
		for byte in 0..100 {
			append(&mut item, &[byte], 100).unwrap();
			assert!(item.capacity() <= 100);
		}
		assert!(append(&mut item, &[], 100).is_ok());
		assert!(append(&mut item, &[0], 100).is_err());
		assert_eq!(item, (0..100).collect::<Vec<u8>>());
	}

	#[test]
	fn converted_text_is_counted_before_it_is_built() {
		let units = |text: &str| text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
		let text = "a\u{e9}\u{20ac}\u{1f5bc}";
		assert_eq!(utf16(&units(text), text.len()).unwrap(), text);
		assert!(utf16(&units(text), text.len() - 1).is_err());
		// The text ends at the first NUL, whatever the item holds behind it.
		assert_eq!(utf16(&units("ab\0cd\0"), 2).unwrap(), "ab");
		assert_eq!(utf16(&units("\0"), 0).unwrap(), "");
		assert_eq!(utf16(&[], 0).unwrap(), "");
		assert_eq!(utf16(&[b'a', 0, b'b'], 9).unwrap(), "a");
		assert!(utf16(&[0x00, 0xd8], 9).is_err());

		assert_eq!(latin1(b"a\xe9", 3).unwrap(), "a\u{e9}");
		assert!(latin1(b"a\xe9", 2).is_err());

		assert_eq!(utf8_lossy(text.into(), text.len()).unwrap(), text);
		let mut state = 1u32;
		for len in 0..200 {
			// Bytes that are often lead bytes, continuations or ASCII.
			let data: Vec<u8> = (0..len)
				.map(|_| {
					state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
					[0x41, 0x80, 0xbf, 0xc3, 0xe2, 0x82, 0xac, 0xed, 0xf0, 0x9f, 0xff][(state >> 16) as usize % 11]
				})
				.collect();
			let expected = String::from_utf8_lossy(&data).into_owned();
			assert_eq!(utf8_lossy(data.clone(), expected.len()).unwrap(), expected);
			if std::str::from_utf8(&data).is_err() {
				assert!(utf8_lossy(data, expected.len() - 1).is_err());
			}
		}
	}
}
