// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Decoding of `CF_DIBV5` clipboard data.
//!
//! The data comes from whichever program filled the clipboard, and Windows does not check it
//! against its header. It is decoded in safe Rust and never given to GDI, which would read
//! wherever the header points.

use crate::common::{Error, ImageData};
use image::{codecs::bmp::BmpDecoder, DynamicImage, ImageDecoder};
use std::{borrow::Cow, io::Cursor};

/// The largest image that is read, in RGBA bytes. The receiver of a RustDesk clipboard refuses a
/// larger one (`MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES`).
const MAX_RGBA_BYTES: u64 = 64 * 1024 * 1024;

const BITMAPV5HEADER_LEN: usize = 124;
const BIT_COUNT: usize = 14;
const COMPRESSION: usize = 16;
const SIZE_IMAGE: usize = 20;
const COLORS_USED: usize = 32;
const COLOR_MASKS: std::ops::Range<usize> = 40..52;
const ALPHA_MASK: usize = 52;
const COLOR_SPACE: usize = 56;
const PROFILE_DATA: usize = 112;
const PROFILE_SIZE: usize = 116;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const PROFILE_LINKED: u32 = 0x4c49_4e4b;
const PROFILE_EMBEDDED: u32 = 0x4d42_4544;

pub(crate) fn read_cf_dibv5(mut dibv5: Vec<u8>) -> Result<ImageData<'static>, Error> {
	correct_known_layouts(&mut dibv5).ok_or(Error::ConversionFailure)?;
	let decoder = BmpDecoder::new_without_file_header(Cursor::new(&dibv5))
		.map_err(|_| Error::ConversionFailure)?;
	let (width, height) = decoder.dimensions();
	if u64::from(width) * u64::from(height) > MAX_RGBA_BYTES / 4 {
		return Err(Error::ConversionFailure);
	}
	let bytes = DynamicImage::from_decoder(decoder)
		.map_err(|_| Error::ConversionFailure)?
		.into_rgba8()
		.into_raw();
	Ok(ImageData::rgba(width as usize, height as usize, Cow::Owned(bytes)))
}

/// Rewrites the layouts in use to the one that the decoder reads: the header, the colours of an
/// indexed bitmap, the pixels. Returns `None` if the header contradicts itself or the data.
fn correct_known_layouts(dibv5: &mut Vec<u8>) -> Option<()> {
	if u32_at(dibv5, 0) != Some(BITMAPV5HEADER_LEN as u32) || dibv5.len() < BITMAPV5HEADER_LEN {
		return Some(());
	}
	let compression = u32_at(dibv5, COMPRESSION)?;
	let bit_count = u32::from(u16::from_le_bytes([dibv5[BIT_COUNT], dibv5[BIT_COUNT + 1]]));
	let colors_used = u32_at(dibv5, COLORS_USED)? as usize;
	let pixels_len = pixels_len(dibv5, compression, bit_count)?;
	let holds_pixels_at =
		|start: usize| start.checked_add(pixels_len).is_some_and(|end| end <= dibv5.len());

	let colors = match (bit_count, colors_used) {
		(1..=8, 0) => 1 << bit_count,
		(1..=8, colors) => colors,
		_ => 0,
	};
	let header_end = BITMAPV5HEADER_LEN.checked_add(colors.checked_mul(4)?)?;
	let mut pixels = header_end;

	// What can stand here counts only if the block also has room for the pixels after it.
	let extra = match compression {
		// Windows repeats the colour masks when it converts a CF_DIB or CF_BITMAP.
		BI_BITFIELDS if dibv5.get(pixels..pixels + COLOR_MASKS.len()) == Some(&dibv5[COLOR_MASKS]) => {
			COLOR_MASKS.len()
		}
		// Colours that a display with a palette should use. Windows does not expect them with
		// BI_BITFIELDS (https://github.com/rustdesk-org/arboard/commit/d5a37f7).
		BI_RGB if bit_count > 8 => colors_used.checked_mul(4)?,
		_ => 0,
	};
	if holds_pixels_at(pixels.checked_add(extra)?) {
		pixels += extra;
	}

	// Microsoft's page on the clipboard formats puts a colour profile before the pixels, and its page
	// on BITMAPV5HEADER after them. The offset tells which: they cannot be where the profile is.
	if matches!(u32_at(dibv5, COLOR_SPACE)?, PROFILE_LINKED | PROFILE_EMBEDDED) {
		let profile = u32_at(dibv5, PROFILE_DATA)? as usize;
		if profile >= pixels && profile < pixels.checked_add(pixels_len)? {
			pixels = profile.checked_add(u32_at(dibv5, PROFILE_SIZE)? as usize)?;
			if !holds_pixels_at(pixels) {
				return None;
			}
		}
	}
	if pixels > header_end {
		dibv5.drain(header_end..pixels);
	}

	// Chromium declares BI_RGB, which has no alpha channel, but sets the alpha mask and does fill in
	// alpha. BI_RGB pixels have one fixed layout, so the same masks describe them.
	if compression == BI_RGB && bit_count == 32 && u32_at(dibv5, ALPHA_MASK)? == 0xff00_0000 {
		dibv5[COMPRESSION..COMPRESSION + 4].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
		for (mask, bytes) in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff]
			.iter()
			.zip(dibv5[COLOR_MASKS].chunks_exact_mut(4))
		{
			bytes.copy_from_slice(&mask.to_le_bytes());
		}
	}
	Some(())
}

/// The size of the pixels: rows padded to four bytes, or what the header says if they are compressed.
fn pixels_len(dibv5: &[u8], compression: u32, bit_count: u32) -> Option<usize> {
	if !matches!(compression, BI_RGB | BI_BITFIELDS) {
		return Some(u32_at(dibv5, SIZE_IMAGE)? as usize);
	}
	let width = u32_at(dibv5, 4)? as i32;
	let height = u32_at(dibv5, 8)? as i32;
	let row_bits = (width.unsigned_abs() as usize).checked_mul(bit_count as usize)?;
	(row_bits.checked_add(31)? / 32 * 4).checked_mul(height.unsigned_abs() as usize)
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
	Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
	use super::*;

	const MASKS: [u32; 4] = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];

	/// A `CF_DIBV5` block: the header fields that matter here, then `tail`.
	fn dibv5(size: (i32, i32), bits: u16, compression: u32, masks: [u32; 4], tail: &[u8]) -> Vec<u8> {
		let mut data = Vec::new();
		data.extend_from_slice(&(BITMAPV5HEADER_LEN as u32).to_le_bytes());
		data.extend_from_slice(&size.0.to_le_bytes());
		data.extend_from_slice(&size.1.to_le_bytes());
		data.extend_from_slice(&1u16.to_le_bytes());
		data.extend_from_slice(&bits.to_le_bytes());
		data.extend_from_slice(&compression.to_le_bytes());
		data.resize(COLOR_MASKS.start, 0);
		for mask in masks {
			data.extend_from_slice(&mask.to_le_bytes());
		}
		data.resize(BITMAPV5HEADER_LEN, 0);
		data.extend_from_slice(tail);
		data
	}

	fn with(mut data: Vec<u8>, fields: &[(usize, u32)]) -> Vec<u8> {
		for (offset, value) in fields {
			data[*offset..offset + 4].copy_from_slice(&value.to_le_bytes());
		}
		data
	}

	fn rgba(data: Vec<u8>) -> Option<(usize, usize, Vec<u8>)> {
		match read_cf_dibv5(data) {
			Ok(ImageData::Rgba(image)) => {
				assert_eq!(image.bytes.len(), image.width * image.height * 4);
				Some((image.width, image.height, image.bytes.into_owned()))
			}
			Ok(other) => panic!("unexpected image: {other:?}"),
			Err(_) => None,
		}
	}

	// Two rows of one pixel, stored as BGRA from the bottom row up.
	const PIXELS: [u8; 8] = [30, 20, 10, 40, 70, 60, 50, 80];
	const TOP_FIRST: [u8; 8] = [50, 60, 70, 80, 10, 20, 30, 40];

	#[test]
	fn documented_layouts_decode() {
		let image = |height| dibv5((1, height), 32, BI_BITFIELDS, MASKS, &PIXELS);
		assert_eq!(rgba(image(2)), Some((1, 2, TOP_FIRST.to_vec())));
		// A negative height stores the top row first.
		assert_eq!(rgba(image(-2)), Some((1, 2, vec![10, 20, 30, 40, 50, 60, 70, 80])));
		// Rows of 24-bit pixels are padded to four bytes, and are opaque.
		let rows = [3, 2, 1, 0, 6, 5, 4, 0];
		assert_eq!(
			rgba(dibv5((1, 2), 24, BI_RGB, [0; 4], &rows)),
			Some((1, 2, vec![4, 5, 6, 255, 1, 2, 3, 255]))
		);
		// The high byte of 32-bit BI_RGB is unused.
		assert_eq!(
			rgba(dibv5((1, 2), 32, BI_RGB, [0; 4], &PIXELS)),
			Some((1, 2, vec![50, 60, 70, 255, 10, 20, 30, 255]))
		);
		// The colours of an indexed bitmap precede its pixels.
		let mut indexed = vec![0; 256 * 4];
		indexed[4..7].copy_from_slice(&[9, 8, 7]);
		indexed.extend_from_slice(&[1, 0, 0, 0]);
		assert_eq!(
			rgba(dibv5((1, 1), 8, BI_RGB, [0; 4], &indexed)),
			Some((1, 1, vec![7, 8, 9, 255]))
		);
	}

	#[test]
	fn alpha_declared_with_bi_rgb_is_kept() {
		let image = dibv5((1, 2), 32, BI_RGB, [0, 0, 0, MASKS[3]], &PIXELS);
		assert_eq!(rgba(image), Some((1, 2, TOP_FIRST.to_vec())));
	}

	#[test]
	fn repeated_colour_masks_are_not_pixels() {
		let repeated: Vec<u8> = MASKS[..3].iter().flat_map(|mask| mask.to_le_bytes()).collect();
		let tail = [&repeated[..], &PIXELS].concat();
		assert_eq!(
			rgba(dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &tail)),
			Some((1, 2, TOP_FIRST.to_vec()))
		);
		// The same bytes are three pixels when the image needs them all.
		assert_eq!(
			rgba(dibv5((3, 1), 32, BI_BITFIELDS, MASKS, &repeated)),
			Some((3, 1, vec![255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0]))
		);
	}

	const COLORS: [u8; 8] = [1, 2, 3, 0, 4, 5, 6, 0];
	const PROFILE: [u8; 10] = [0x55; 10];

	#[test]
	fn colours_before_rgb_pixels_are_not_pixels() {
		let image = |bits, masks, tail: &[&[u8]]| {
			with(dibv5((1, 2), bits, BI_RGB, masks, &tail.concat()), &[(COLORS_USED, 2)])
		};
		let opaque = Some((1, 2, vec![50, 60, 70, 255, 10, 20, 30, 255]));
		assert_eq!(rgba(image(32, [0; 4], &[&COLORS, &PIXELS])), opaque);
		assert_eq!(
			rgba(image(24, [0; 4], &[&COLORS, &[3, 2, 1, 0, 6, 5, 4, 0]])),
			Some((1, 2, vec![4, 5, 6, 255, 1, 2, 3, 255]))
		);
		assert_eq!(
			rgba(image(16, [0; 4], &[&COLORS, &[0x00, 0x7c, 0, 0, 0x1f, 0, 0, 0]])),
			Some((1, 2, vec![0, 0, 255, 255, 255, 0, 0, 255]))
		);
		let alpha = [0, 0, 0, MASKS[3]];
		assert_eq!(rgba(image(32, alpha, &[&COLORS, &PIXELS])), Some((1, 2, TOP_FIRST.to_vec())));
		// Without room for them, the header only claims to have colours.
		assert_eq!(rgba(image(32, [0; 4], &[&PIXELS])), opaque);
		// BI_BITFIELDS has none, whatever the header says.
		let image = dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &[PIXELS, COLORS].concat());
		assert_eq!(rgba(with(image, &[(COLORS_USED, 2)])), Some((1, 2, TOP_FIRST.to_vec())));
	}

	#[test]
	fn a_profile_can_stand_before_or_after_the_pixels() {
		let masks: Vec<u8> = MASKS[..3].iter().flat_map(|mask| mask.to_le_bytes()).collect();
		for color_space in [PROFILE_LINKED, PROFILE_EMBEDDED] {
			let image = |compression, colors, before: &[u8], tail: &[&[u8]]| {
				let tail = [before, &tail.concat()].concat();
				let fields = [
					(COLORS_USED, colors),
					(COLOR_SPACE, color_space),
					(PROFILE_DATA, (BITMAPV5HEADER_LEN + before.len()) as u32),
					(PROFILE_SIZE, PROFILE.len() as u32),
				];
				with(dibv5((1, 2), 32, compression, MASKS, &tail), &fields)
			};
			for image in [
				image(BI_BITFIELDS, 0, &PIXELS, &[&PROFILE]),
				image(BI_BITFIELDS, 0, &[], &[&PROFILE, &PIXELS]),
				image(BI_BITFIELDS, 0, &masks, &[&PROFILE, &PIXELS]),
				image(BI_RGB, 2, &COLORS, &[&PROFILE, &PIXELS]),
				image(BI_RGB, 2, &[COLORS, PIXELS].concat(), &[&PROFILE]),
			] {
				assert_eq!(rgba(image), Some((1, 2, TOP_FIRST.to_vec())));
			}

			// The profile of an indexed bitmap follows its colours.
			let mut colors = vec![0; 256 * 4];
			colors[4..7].copy_from_slice(&[9, 8, 7]);
			let tail = [&colors[..], &PROFILE, &[1, 0, 0, 0]].concat();
			let indexed = dibv5((1, 1), 8, BI_RGB, [0; 4], &tail);
			let fields = [
				(COLOR_SPACE, color_space),
				(PROFILE_DATA, (BITMAPV5HEADER_LEN + colors.len()) as u32),
				(PROFILE_SIZE, PROFILE.len() as u32),
			];
			assert_eq!(rgba(with(indexed, &fields)), Some((1, 1, vec![7, 8, 9, 255])));

			// A profile where the pixels would be, with too little behind it for them.
			let before = image(BI_BITFIELDS, 0, &[], &[&PROFILE, &PIXELS]);
			for missing in 1..=PIXELS.len() {
				assert_eq!(rgba(before[..before.len() - missing].to_vec()), None);
			}
			for size in [PROFILE.len() as u32 + 1, 0x7fff_ffff, u32::MAX] {
				assert_eq!(rgba(with(before.clone(), &[(PROFILE_SIZE, size)])), None);
			}
			// One that is not in the block at all does not move them.
			let after = image(BI_BITFIELDS, 0, &PIXELS, &[]);
			for offset in [0, 0x7fff_ffff, u32::MAX] {
				let image = with(after.clone(), &[(PROFILE_DATA, offset), (PROFILE_SIZE, u32::MAX)]);
				assert_eq!(rgba(image), Some((1, 2, TOP_FIRST.to_vec())));
			}
		}
	}

	#[test]
	fn data_that_does_not_match_its_header_is_refused() {
		let image = dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &PIXELS);
		for length in 0..image.len() {
			assert_eq!(rgba(image[..length].to_vec()), None, "{length} bytes");
		}
		for size in [(0, 2), (1, 0), (-1, 2), (1, i32::MIN), (i32::MAX, i32::MAX), (2, 2)] {
			assert_eq!(rgba(dibv5(size, 32, BI_BITFIELDS, MASKS, &PIXELS)), None, "{size:?}");
		}
		// A run-length image needs almost no data for any size, so only the limit bounds it.
		let mut run_length = vec![0; 256 * 4];
		run_length.extend_from_slice(&[0, 1]);
		let run_length = |size| rgba(dibv5(size, 8, 1, [0; 4], &run_length));
		assert!(run_length((4096, 4096)).is_some());
		assert_eq!(run_length((4096, 4097)), None);
		assert_eq!(run_length((65535, 65535)), None);
	}

	#[test]
	fn no_header_byte_makes_the_decoder_panic() {
		let tail = [&PROFILE[..], &PIXELS].concat();
		let profile = [
			(COLOR_SPACE, PROFILE_EMBEDDED),
			(PROFILE_DATA, BITMAPV5HEADER_LEN as u32),
			(PROFILE_SIZE, PROFILE.len() as u32),
		];
		for image in [
			dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &PIXELS),
			with(dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &tail), &profile),
			with(dibv5((1, 2), 32, BI_RGB, MASKS, &[COLORS, PIXELS].concat()), &[(COLORS_USED, 2)]),
			dibv5((1, 1), 1, BI_RGB, MASKS, &[&COLORS[..], &[0; 4]].concat()),
		] {
			for offset in 0..BITMAPV5HEADER_LEN {
				for value in 0..=u8::MAX {
					let mut image = image.clone();
					image[offset] = value;
					// `rgba` checks the size of what is decoded.
					rgba(image);
				}
			}
		}
	}
}
