// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Decoding of clipboard images into RGBA. A few bytes can declare an image of any size.

use crate::{
	common::{Error, ImageRgba},
	item::{self, Room},
};
use image::{codecs::png::PngDecoder, io::Limits, ColorType, ImageDecoder};

/// Decodes an image into the only buffer that it needs, whose size is checked first.
pub(crate) fn rgba(decoder: impl ImageDecoder, room: Room) -> Result<ImageRgba<'static>, Error> {
	let (width, height) = decoder.dimensions();
	let (width, height) = (width as usize, height as usize);
	let color = decoder.color_type();
	let size = usize::from(color.bytes_per_pixel());
	pixel(color, &[0; 16]).ok_or(Error::ConversionFailure)?;

	let count = width.saturating_mul(height);
	let len = count.saturating_mul(4);
	// The receiver refuses a whole update that has an empty image.
	if count == 0 {
		return Err(Error::ConversionFailure);
	}
	if len > room.bytes {
		return Err(item::too_large(len));
	}
	let decoded = count.saturating_mul(size);
	let mut data = item::buffer(decoded.max(len), room.raw_bytes())?;
	if decoder.total_bytes() != decoded as u64 {
		return Err(Error::ConversionFailure);
	}
	decoder.read_image(&mut data[..decoded]).map_err(|_| Error::ConversionFailure)?;

	let mut convert = |index: usize| {
		if let Some(rgba) = pixel(color, &data[index * size..][..size]) {
			data[index * 4..][..4].copy_from_slice(&rgba);
		}
	};
	// In this order no pixel is overwritten before it is read.
	match color {
		ColorType::Rgba8 => {}
		_ if size < 4 => (0..count).rev().for_each(&mut convert),
		_ => (0..count).for_each(&mut convert),
	}
	data.truncate(len);
	data.shrink_to_fit();
	Ok(ImageRgba { width, height, bytes: data.into() })
}

/// What the PNG decoder may allocate for itself: a colour profile, which it inflates although nobody
/// asks for it, and one row. The pixels are not part of this.
const PNG_DECODER_BYTES: u64 = 4 * 1024 * 1024;

/// The data can come from any program, so nothing but a PNG of a limited size is decoded.
pub(crate) fn from_png(bytes: &[u8], room: Room) -> Result<ImageRgba<'static>, Error> {
	let mut limits = Limits::default();
	limits.max_alloc = Some(PNG_DECODER_BYTES);
	let decoder =
		PngDecoder::with_limits(std::io::Cursor::new(bytes), limits)
			.map_err(|_| Error::ConversionFailure)?;
	rgba(decoder, room)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn from_tiff(bytes: &[u8], room: Room) -> Result<ImageRgba<'static>, Error> {
	let mut decoder = image::codecs::tiff::TiffDecoder::new(std::io::Cursor::new(bytes))
		.map_err(|_| Error::ConversionFailure)?;
	let mut limits = Limits::default();
	limits.max_alloc = Some(room.raw_bytes() as u64);
	decoder.set_limits(limits).map_err(|_| Error::ConversionFailure)?;
	rgba(decoder, room)
}

/// One pixel as RGBA, converted like `DynamicImage::into_rgba8` does. No decoder of ours returns
/// floating-point pixels, which give `None`.
fn pixel(color: ColorType, bytes: &[u8]) -> Option<[u8; 4]> {
	let wide = |index: usize| {
		let value = u16::from_ne_bytes([bytes[2 * index], bytes[2 * index + 1]]);
		((u32::from(value) + 128) / 257) as u8
	};
	Some(match color {
		ColorType::L8 => [bytes[0], bytes[0], bytes[0], 255],
		ColorType::La8 => [bytes[0], bytes[0], bytes[0], bytes[1]],
		ColorType::Rgb8 => [bytes[0], bytes[1], bytes[2], 255],
		ColorType::Rgba8 => [bytes[0], bytes[1], bytes[2], bytes[3]],
		ColorType::L16 => [wide(0), wide(0), wide(0), 255],
		ColorType::La16 => [wide(0), wide(0), wide(0), wide(1)],
		ColorType::Rgb16 => [wide(0), wide(1), wide(2), 255],
		ColorType::Rgba16 => [wide(0), wide(1), wide(2), wide(3)],
		_ => return None,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use image::{DynamicImage, ImageBuffer, ImageResult};

	/// A decoder that returns the pixels of an image, and may lie about its dimensions.
	struct Fixture(DynamicImage, (u32, u32));

	impl ImageDecoder for Fixture {
		fn dimensions(&self) -> (u32, u32) {
			self.1
		}
		fn color_type(&self) -> ColorType {
			self.0.color()
		}
		fn read_image(self, buffer: &mut [u8]) -> ImageResult<()> {
			buffer.copy_from_slice(self.0.as_bytes());
			Ok(())
		}
		fn read_image_boxed(self: Box<Self>, buffer: &mut [u8]) -> ImageResult<()> {
			(*self).read_image(buffer)
		}
	}

	fn room(bytes: usize) -> Room {
		Room { bytes, ..Room::new() }
	}

	/// An image of 37x5 pixels of each type.
	fn images() -> Vec<DynamicImage> {
		let narrow = |channels: u32| -> Vec<u8> {
			(0..37 * 5 * channels).map(|index| (index * 73) as u8).collect()
		};
		let wide = |channels: u32| -> Vec<u16> {
			(0..37 * 5 * channels).map(|index| (index * 21_157) as u16).collect()
		};
		vec![
			DynamicImage::ImageLuma8(ImageBuffer::from_raw(37, 5, narrow(1)).unwrap()),
			DynamicImage::ImageLumaA8(ImageBuffer::from_raw(37, 5, narrow(2)).unwrap()),
			DynamicImage::ImageRgb8(ImageBuffer::from_raw(37, 5, narrow(3)).unwrap()),
			DynamicImage::ImageRgba8(ImageBuffer::from_raw(37, 5, narrow(4)).unwrap()),
			DynamicImage::ImageLuma16(ImageBuffer::from_raw(37, 5, wide(1)).unwrap()),
			DynamicImage::ImageLumaA16(ImageBuffer::from_raw(37, 5, wide(2)).unwrap()),
			DynamicImage::ImageRgb16(ImageBuffer::from_raw(37, 5, wide(3)).unwrap()),
			DynamicImage::ImageRgba16(ImageBuffer::from_raw(37, 5, wide(4)).unwrap()),
		]
	}

	#[test]
	fn every_pixel_type_is_converted_like_image_does() {
		for image in images() {
			let expected = image.to_rgba8();
			let color = image.color();
			let len = expected.as_raw().len();
			let decoded = rgba(Fixture(image.clone(), (37, 5)), room(len)).unwrap();
			assert_eq!((decoded.width, decoded.height), (37, 5));
			assert_eq!(decoded.bytes, &expected.as_raw()[..], "{color:?}");
			assert!(rgba(Fixture(image, (37, 5)), room(len - 1)).is_err(), "{color:?}");
		}
	}

	#[test]
	fn declared_dimensions_are_checked_before_memory_is_used() {
		for size in [(u32::MAX, u32::MAX), (u32::MAX, 1), (65_536, 65_536), (4096, 4097)] {
			let image = DynamicImage::new_rgba8(1, 1);
			assert!(rgba(Fixture(image, size), room(64 * 1024 * 1024)).is_err(), "{size:?}");
		}
		let float = DynamicImage::new_rgba32f(1, 1);
		assert!(rgba(Fixture(float, (1, 1)), room(1024)).is_err());
		let empty = DynamicImage::new_rgb8(0, 0);
		assert!(rgba(Fixture(empty, (0, 0)), room(1024)).is_err());
	}

	fn encode(pixels: &[u8], width: u32, height: u32, color: image::ExtendedColorType) -> Vec<u8> {
		let mut png = Vec::new();
		let encoder = image::codecs::png::PngEncoder::new(&mut png);
		image::ImageEncoder::write_image(encoder, pixels, width, height, color).unwrap();
		png
	}

	#[test]
	fn a_small_png_of_a_large_image_is_refused() {
		// An empty image compresses about a thousand times.
		let png = |width: usize, height: usize| {
			let mut png = Vec::new();
			let encoder = image::codecs::png::PngEncoder::new(&mut png);
			image::ImageEncoder::write_image(
				encoder,
				&vec![0; width * height],
				width as u32,
				height as u32,
				image::ExtendedColorType::L8,
			)
			.unwrap();
			png
		};
		let room = Room { bytes: 4 * 1024 * 1024, ..Room::new() };
		let fits = png(1024, 1024);
		assert_eq!(from_png(&fits, room).unwrap().bytes.len(), room.bytes);
		let large = png(1024, 1025);
		assert!(large.len() < 100_000);
		assert!(from_png(&large, room).is_err());
		for len in [0, 8, 33, fits.len() / 2] {
			assert!(from_png(&fits[..len], room).is_err());
		}
		assert!(from_png(b"GIF89a", room).is_err());
	}

	/// The checksum of a part of a PNG.
	fn crc(part: &[u8]) -> u32 {
		!part.iter().fold(u32::MAX, |crc, byte| {
			(0..8).fold(crc ^ u32::from(*byte), |crc, _| (crc >> 1) ^ (0xedb8_8320 * (crc & 1)))
		})
	}

	/// A PNG with a colour profile of 1 + 258 * `runs` zero bytes, which take 13 bits for each run.
	fn png_with_profile(runs: u32) -> Vec<u8> {
		// The only block, with fixed codes: a zero, runs of 258 at distance 1, and the end.
		let runs_of_zeros = "1100010100000".repeat(runs as usize);
		let bits = ["110", "00110000", &runs_of_zeros, "0000000"].concat();
		let mut zlib = vec![0x78, 0x01];
		zlib.extend(bits.as_bytes().chunks(8).map(|byte| {
			byte.iter().enumerate().fold(0, |byte, (at, bit)| byte | (bit - b'0') << at)
		}));
		let checksum = ((1 + 258 * runs) % 65_521) << 16 | 1;
		zlib.extend(checksum.to_be_bytes());

		let mut chunk = b"iCCPname\0\0".to_vec();
		chunk.extend(&zlib);
		let image = ImageRgba { bytes: vec![9; 16].into(), width: 2, height: 2 };
		let mut png = encode(&image.bytes, 2, 2, image::ExtendedColorType::Rgba8);
		// After the signature and the first chunk.
		let tail = png.split_off(8 + 25);
		png.extend((chunk.len() as u32 - 4).to_be_bytes());
		png.extend(&chunk);
		png.extend(crc(&chunk).to_be_bytes());
		png.extend(tail);
		png
	}

	#[test]
	fn a_png_cannot_spend_memory_on_its_profile() {
		let fits = from_png(&png_with_profile(4_000), Room::new()).unwrap();
		assert_eq!(*fits.bytes, [9; 16]);
		// 5 MiB of profile in 33 KiB.
		let large = png_with_profile(20_400);
		assert!(large.len() < 40_000);
		assert!(from_png(&large, Room::new()).is_err());
	}

	/// The same numbers in every run.
	struct Random(u64);

	impl Random {
		fn below(&mut self, limit: usize) -> usize {
			self.0 ^= self.0 << 13;
			self.0 ^= self.0 >> 7;
			self.0 ^= self.0 << 17;
			(self.0 >> 16) as usize % limit.max(1)
		}

		/// The first bytes say how the rest is read, so half of the damage is there.
		fn damage(&mut self, data: &mut Vec<u8>) {
			for _ in 0..=self.below(4) {
				let end = if self.below(2) == 0 { data.len().min(180) } else { data.len() };
				let at = self.below(end);
				match self.below(6) {
					0 => data.truncate(at),
					1 => data.insert(at, self.below(256) as u8),
					2 if at < data.len() => drop(data.remove(at)),
					3 if at < data.len() => data[at] ^= 1 << self.below(8),
					4 if at < data.len() => data[at] = [0, 1, 0x7f, 0x80, 0xff][self.below(5)],
					_ if at < data.len() => data[at] = self.below(256) as u8,
					_ => {}
				}
			}
		}

		/// Damages one part of a PNG, or adds one. The checksums are right, so the decoder reads on.
		fn damage_png(&mut self, png: &[u8]) -> Vec<u8> {
			let mut parts = Vec::new();
			let mut rest = &png[8..];
			while let Some(len) = rest.get(..4) {
				let len = u32::from_be_bytes(len.try_into().unwrap()) as usize;
				parts.push(rest[4..][..4 + len].to_vec());
				rest = &rest[12 + len..];
			}
			const KINDS: &[u8] = b"PLTEtRNSgAMAcHRMiCCPsRGBacTLfcTLfdATzTXtiTXttEXtpHYssBITeXIfcICPbKGDIDATIHDRIEND";
			if self.below(3) == 0 {
				let mut part = KINDS[4 * self.below(KINDS.len() / 4)..][..4].to_vec();
				part.extend((0..self.below(60)).map(|_| self.below(256) as u8));
				parts.insert(self.below(parts.len() + 1), part);
			}
			let at = self.below(parts.len());
			let mut content = parts[at].split_off(4);
			self.damage(&mut content);
			parts[at].extend(content);

			let mut damaged = png[..8].to_vec();
			for part in parts {
				damaged.extend((part.len() as u32 - 4).to_be_bytes());
				damaged.extend(&part);
				damaged.extend(crc(&part).to_be_bytes());
			}
			damaged
		}
	}

	/// The program ends at a panic, so a decoder has to refuse what it cannot read.
	/// `FUZZ_SECONDS=600` makes a long run of it.
	#[test]
	fn damaged_images_end_nothing() {
		let room = room(4 * 1024 * 1024);
		let encoded = |format| {
			let encode = |image: DynamicImage| {
				let mut data = std::io::Cursor::new(Vec::new());
				image.write_to(&mut data, format).ok().map(|()| data.into_inner())
			};
			images().into_iter().filter_map(encode).collect::<Vec<_>>()
		};
		let (png, bmp, tiff) = (
			encoded(image::ImageFormat::Png),
			encoded(image::ImageFormat::Bmp),
			encoded(image::ImageFormat::Tiff),
		);
		let seconds = std::env::var("FUZZ_SECONDS").map_or(2, |seconds| seconds.parse().unwrap());
		let begin = std::time::Instant::now();
		let mut random = Random(0x9e37_79b9_7f4a_7c15);
		let (mut tried, mut decoded) = ([0; 3], [0; 3]);
		while begin.elapsed().as_secs() < seconds {
			let kind = random.below(3);
			let samples = [&png, &bmp, &tiff][kind];
			let sample = &samples[random.below(samples.len())];
			let data = match kind {
				0 => random.damage_png(sample),
				_ => {
					// The clipboard holds a bitmap without the header of the file.
					let mut data = sample[if kind == 1 { 14 } else { 0 }..].to_vec();
					random.damage(&mut data);
					data
				}
			};
			let decode = || match kind {
				0 => from_png(&data, room).is_ok(),
				1 => crate::dib::read_cf_dibv5(data.clone(), room).is_ok(),
				_ => from_tiff(&data, room).is_ok(),
			};
			let start = std::time::Instant::now();
			let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode));
			assert!(
				result.is_ok() && start.elapsed().as_secs() < 10,
				"kind {kind}, {:?}: {data:02x?}",
				start.elapsed()
			);
			tried[kind] += 1;
			decoded[kind] += usize::from(result.unwrap());
		}
		println!("PNG, BMP, TIFF: {tried:?} damaged ones, {decoded:?} of them decoded");
		assert!(decoded.iter().zip(tried).all(|(decoded, tried)| (1..tried).contains(decoded)));
	}
}
