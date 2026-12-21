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
const COLOR_MASKS: std::ops::Range<usize> = 40..52;
const ALPHA_MASK: usize = 52;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

pub(crate) fn read_cf_dibv5(mut dibv5: Vec<u8>) -> Result<ImageData<'static>, Error> {
	correct_known_layouts(&mut dibv5);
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

/// Rewrites the two layouts in common use that differ from the documented one.
fn correct_known_layouts(dibv5: &mut Vec<u8>) {
	if u32_at(dibv5, 0) != Some(BITMAPV5HEADER_LEN as u32) || dibv5.len() < BITMAPV5HEADER_LEN {
		return;
	}
	match u32_at(dibv5, COMPRESSION) {
		// Windows repeats the colour masks between the header and the pixels when it converts a
		// CF_DIB or CF_BITMAP. Only a block that also has room for them can hold them.
		Some(BI_BITFIELDS) => {
			let pixels = BITMAPV5HEADER_LEN + COLOR_MASKS.len();
			if dibv5.get(BITMAPV5HEADER_LEN..pixels) == Some(&dibv5[COLOR_MASKS])
				&& pixels_len(dibv5).is_some_and(|len| dibv5.len() - pixels >= len)
			{
				dibv5.drain(BITMAPV5HEADER_LEN..pixels);
			}
		}
		// Chromium declares BI_RGB, which has no alpha channel, but sets the alpha mask and does
		// fill in alpha. BI_RGB pixels have one fixed layout, so the same masks describe them.
		Some(BI_RGB)
			if dibv5[BIT_COUNT..BIT_COUNT + 2] == 32u16.to_le_bytes()
				&& u32_at(dibv5, ALPHA_MASK) == Some(0xff00_0000) =>
		{
			dibv5[COMPRESSION..COMPRESSION + 4].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
			for (mask, bytes) in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff]
				.iter()
				.zip(dibv5[COLOR_MASKS].chunks_exact_mut(4))
			{
				bytes.copy_from_slice(&mask.to_le_bytes());
			}
		}
		_ => {}
	}
}

/// The size of an uncompressed bitmap's pixels: rows padded to four bytes.
fn pixels_len(dibv5: &[u8]) -> Option<usize> {
	let width = u32_at(dibv5, 4)? as i32;
	let height = u32_at(dibv5, 8)? as i32;
	let bit_count = u16::from_le_bytes(dibv5.get(BIT_COUNT..BIT_COUNT + 2)?.try_into().ok()?);
	let row_bits = (width.unsigned_abs() as usize).checked_mul(usize::from(bit_count))?;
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

	#[test]
	fn a_profile_offset_does_not_move_the_pixels() {
		let mut image = dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &PIXELS);
		for color_space in [0x4d42_4544u32, 0x4c49_4e4b] {
			image[56..60].copy_from_slice(&color_space.to_le_bytes());
			for (offset, size) in [(132u32, 0u32), (0x7fff_ffff, 0x7fff_ffff), (u32::MAX, u32::MAX)] {
				image[112..116].copy_from_slice(&offset.to_le_bytes());
				image[116..120].copy_from_slice(&size.to_le_bytes());
				assert_eq!(rgba(image.clone()), Some((1, 2, TOP_FIRST.to_vec())));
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
		let image = dibv5((1, 2), 32, BI_BITFIELDS, MASKS, &PIXELS);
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
