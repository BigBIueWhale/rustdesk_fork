// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Decoding of clipboard images into RGBA. A few bytes can declare an image of any size.

use crate::{
	common::{Error, ImageRgba},
	item::{self, Room},
};
use image::{ColorType, ImageDecoder};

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
}
