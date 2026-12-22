use std::{borrow::Cow, time::Instant};

#[cfg(feature = "wayland-data-control")]
use log::{trace, warn};

use crate::{
	common::{into_unknown, private},
	item::{Mark, Room},
	pixels,
	ClipboardData, ClipboardFormat, Error, ImageData, ImageRgba,
};

mod transfer;
mod url;
mod x11;
#[cfg(test)]
mod x11_tests;

#[cfg(feature = "wayland-data-control")]
mod wayland;

fn encode_as_png(image: &ImageRgba) -> Result<Vec<u8>, Error> {
	use image::ImageEncoder as _;

	if image.bytes.is_empty() || image.width == 0 || image.height == 0 {
		return Err(Error::ConversionFailure);
	}

	let mut png_bytes = Vec::new();
	let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
	encoder
		.write_image(
			image.bytes.as_ref(),
			image.width as u32,
			image.height as u32,
			image::ExtendedColorType::Rgba8,
		)
		.map_err(|e| into_unknown("failed to write png", e))?;

	Ok(png_bytes)
}

/// The PNG that the clipboard's owner has, requested only once for the two formats made from it.
#[derive(Default)]
enum Png {
	#[default]
	Unread,
	Read(Vec<u8>),
	Unavailable,
}

impl Png {
	/// `request` gets the most bytes that the PNG may have.
	fn read(
		&mut self,
		room: Room,
		request: impl FnOnce(Room) -> Result<Vec<u8>, Error>,
	) -> Result<&[u8], Error> {
		if let Png::Unread = self {
			*self = Png::Unavailable;
			*self = Png::Read(request(Room { bytes: room.raw_bytes(), ..room })?);
		}
		match self {
			Png::Read(bytes) => Ok(bytes),
			_ => Err(Error::ContentNotAvailable),
		}
	}
}

/// What the PNG decoder may allocate for itself: a colour profile, which it inflates although nobody
/// asks for it, and one row. The pixels are not part of this.
const PNG_DECODER_BYTES: u64 = 4 * 1024 * 1024;

/// The data can come from any program, so nothing but a PNG of a limited size is decoded.
pub(crate) fn decode_from_png(bytes: &[u8], room: Room) -> Result<ImageRgba<'static>, Error> {
	let mut limits = image::io::Limits::default();
	limits.max_alloc = Some(PNG_DECODER_BYTES);
	let decoder =
		image::codecs::png::PngDecoder::with_limits(std::io::Cursor::new(bytes), limits)
			.map_err(|_| Error::ConversionFailure)?;
	pixels::rgba(decoder, room)
}

/// Clipboard selection
///
/// Linux has a concept of clipboard "selections" which tend to be used in different contexts. This
/// enum provides a way to get/set to a specific clipboard (the default
/// [`Clipboard`](Self::Clipboard) being used for the common platform API). You can choose which
/// clipboard to use with [`GetExtLinux::clipboard`] and [`SetExtLinux::clipboard`].
///
/// See <https://specifications.freedesktop.org/clipboards-spec/clipboards-0.1.txt> for a better
/// description of the different clipboards.
#[derive(Copy, Clone, Debug)]
pub enum LinuxClipboardKind {
	/// Typically used selection for explicit cut/copy/paste actions (ie. windows/macos like
	/// clipboard behavior)
	Clipboard,

	/// Typically used for mouse selections and/or currently selected text. Accessible via middle
	/// mouse click.
	///
	/// *On Wayland, this may not be available for all systems (requires a compositor supporting
	/// version 2 or above) and operations using this will return an error if unsupported.*
	Primary,

	/// The secondary clipboard is rarely used but theoretically available on X11.
	///
	/// *On Wayland, this is not be available and operations using this variant will return an
	/// error.*
	Secondary,
}

pub(crate) enum Clipboard {
	X11(x11::Clipboard),

	#[cfg(feature = "wayland-data-control")]
	WlDataControl(wayland::Clipboard),
}

impl Clipboard {
	pub(crate) fn new() -> Result<Self, Error> {
		#[cfg(feature = "wayland-data-control")]
		{
			if std::env::var_os("WAYLAND_DISPLAY").is_some() {
				// Wayland is available
				match wayland::Clipboard::new() {
					Ok(clipboard) => {
						trace!("Successfully initialized the Wayland data control clipboard.");
						return Ok(Self::WlDataControl(clipboard));
					}
					Err(e) => warn!(
						"Tried to initialize the wayland data control protocol clipboard, but failed. Falling back to the X11 clipboard protocol. The error was: {}",
						e
					),
				}
			}
		}
		Ok(Self::X11(x11::Clipboard::new()?))
	}
}

pub(crate) struct Get<'clipboard> {
	clipboard: &'clipboard mut Clipboard,
	selection: LinuxClipboardKind,
}

impl<'clipboard> Get<'clipboard> {
	pub(crate) fn new(clipboard: &'clipboard mut Clipboard) -> Self {
		Self { clipboard, selection: LinuxClipboardKind::Clipboard }
	}

	pub(crate) fn text(self) -> Result<String, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.get_text(self.selection, Room::new()),
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.get_text(self.selection, Room::new()),
		}
	}

	pub(crate) fn rtf(self) -> Result<String, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.get_rtf(self.selection, Room::new()),
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.get_rtf(self.selection, Room::new()),
		}
	}

	pub(crate) fn html(self) -> Result<String, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.get_html(self.selection, Room::new()),
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.get_html(self.selection, Room::new()),
		}
	}

	pub(crate) fn image(self) -> Result<ImageData<'static>, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.get_image(self.selection, Room::new()),
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.get_image(self.selection, Room::new()),
		}
	}

	pub(crate) fn special(self, format_name: &str) -> Result<Vec<u8>, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => {
				clipboard.get_special(format_name, self.selection, Room::new())
			}
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => {
				clipboard.get_special(format_name, self.selection, Room::new())
			}
		}
	}

	pub(crate) fn formats(
		self,
		mark: Option<Mark>,
		formats: &[ClipboardFormat],
	) -> Result<Option<Vec<ClipboardData>>, Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.get_formats(Room::new(), mark, formats, self.selection),
			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => {
				clipboard.get_formats(Room::new(), mark, formats, self.selection)
			}
		}
	}
}

/// Linux-specific extensions to the [`Get`](super::Get) builder.
pub trait GetExtLinux: private::Sealed {
	/// Sets the clipboard the operation will retrieve data from.
	///
	/// If wayland support is enabled and available, attempting to use the Secondary clipboard will
	/// return an error.
	fn clipboard(self, selection: LinuxClipboardKind) -> Self;
}

impl GetExtLinux for crate::Get<'_> {
	fn clipboard(mut self, selection: LinuxClipboardKind) -> Self {
		self.platform.selection = selection;
		self
	}
}

/// Configuration on how long to wait for a new X11 copy event is emitted.
#[derive(Default, Copy, Clone)]
pub(crate) enum WaitConfig {
	/// Waits until the given [`Instant`] has reached.
	Until(Instant),

	/// Waits forever until a new event is reached.
	Forever,

	/// It shouldn't wait.
	#[default]
	None,
}

pub(crate) struct Set<'clipboard> {
	clipboard: &'clipboard mut Clipboard,
	wait: WaitConfig,
	selection: LinuxClipboardKind,
}

impl<'clipboard> Set<'clipboard> {
	pub(crate) fn new(clipboard: &'clipboard mut Clipboard) -> Self {
		Self { clipboard, wait: WaitConfig::default(), selection: LinuxClipboardKind::Clipboard }
	}

	pub(crate) fn text(self, text: Cow<'_, str>) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.set_text(text, self.selection, self.wait),

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.set_text(text, self.selection, self.wait),
		}
	}

	pub(crate) fn rtf(self, rtf: Cow<'_, str>) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.set_rtf(rtf, self.selection, self.wait),

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.set_rtf(rtf, self.selection, self.wait),
		}
	}

	pub(crate) fn html(self, html: Cow<'_, str>, alt: Option<Cow<'_, str>>) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.set_html(html, alt, self.selection, self.wait),

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.set_html(html, alt, self.selection, self.wait),
		}
	}

	pub(crate) fn image(self, image: ImageData<'_>) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.set_image(image, self.selection, self.wait),

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.set_image(image, self.selection, self.wait),
		}
	}

	pub(crate) fn special(self, format_name: &str, data: &[u8]) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => {
				clipboard.set_special(format_name, data, self.selection, self.wait)
			}

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => {
				clipboard.set_special(format_name, data, self.selection, self.wait)
			}
		}
	}

	pub(crate) fn formats(self, data: &[ClipboardData]) -> Result<(), Error> {
		match self.clipboard {
			Clipboard::X11(clipboard) => clipboard.set_formats(data, self.selection, self.wait),

			#[cfg(feature = "wayland-data-control")]
			Clipboard::WlDataControl(clipboard) => clipboard.set_formats(data, self.selection, self.wait),
		}
	}
}

/// Linux specific extensions to the [`Set`](super::Set) builder.
pub trait SetExtLinux: private::Sealed {
	/// Whether to wait for the clipboard's contents to be replaced after setting it.
	///
	/// The Wayland and X11 clipboards work by having the clipboard content being, at any given
	/// time, "owned" by a single process, and that process is expected to reply to all the requests
	/// from any other system process that wishes to access the clipboard's contents. As a
	/// consequence, when that process exits the contents of the clipboard will effectively be
	/// cleared since there is no longer anyone around to serve requests for it.
	///
	/// This poses a problem for short-lived programs that just want to copy to the clipboard and
	/// then exit, since they don't want to wait until the user happens to copy something else just
	/// to finish. To resolve that, whenever the user copies something you can offload the actual
	/// work to a newly-spawned daemon process which will run in the background (potentially
	/// outliving the current process) and serve all the requests. That process will then
	/// automatically and silently exit once the user copies something else to their clipboard so it
	/// doesn't take up too many resources.
	///
	/// To support that pattern, this method will not only have the contents of the clipboard be
	/// set, but will also wait and continue to serve requests until the clipboard is overwritten.
	/// As long as you don't exit the current process until that method has returned, you can avoid
	/// all surprising situations where the clipboard's contents seemingly disappear from under your
	/// feet.
	///
	/// See the [daemonize example] for a demo of how you could implement this.
	///
	/// [daemonize example]: https://github.com/1Password/arboard/blob/master/examples/daemonize.rs
	fn wait(self) -> Self;

	/// Whether or not to wait for the clipboard's content to be replaced after setting it. This waits until the
	/// `deadline` has exceeded.
	///
	/// This is useful for short-lived programs so it won't block until new contents on the clipboard
	/// were added.
	///
	/// Note: this is a superset of [`wait()`][SetExtLinux::wait] and will overwrite any state
	/// that was previously set using it.
	fn wait_until(self, deadline: Instant) -> Self;

	/// Sets the clipboard the operation will store its data to.
	///
	/// If wayland support is enabled and available, attempting to use the Secondary clipboard will
	/// return an error.
	///
	/// # Examples
	///
	/// ```
	/// use arboard::{Clipboard, SetExtLinux, LinuxClipboardKind};
	/// # fn main() -> Result<(), arboard::Error> {
	/// let mut ctx = Clipboard::new()?;
	///
	/// let clipboard = "This goes in the traditional (ex. Copy & Paste) clipboard.";
	/// ctx.set().clipboard(LinuxClipboardKind::Clipboard).text(clipboard.to_owned())?;
	///
	/// let primary = "This goes in the primary keyboard. It's typically used via middle mouse click.";
	/// ctx.set().clipboard(LinuxClipboardKind::Primary).text(primary.to_owned())?;
	/// # Ok(())
	/// # }
	/// ```
	fn clipboard(self, selection: LinuxClipboardKind) -> Self;
}

impl SetExtLinux for crate::Set<'_> {
	fn wait(mut self) -> Self {
		self.platform.wait = WaitConfig::Forever;
		self
	}

	fn clipboard(mut self, selection: LinuxClipboardKind) -> Self {
		self.platform.selection = selection;
		self
	}

	fn wait_until(mut self, deadline: Instant) -> Self {
		self.platform.wait = WaitConfig::Until(deadline);
		self
	}
}

pub(crate) struct Clear<'clipboard> {
	clipboard: &'clipboard mut Clipboard,
}

impl<'clipboard> Clear<'clipboard> {
	pub(crate) fn new(clipboard: &'clipboard mut Clipboard) -> Self {
		Self { clipboard }
	}

	pub(crate) fn clear(self) -> Result<(), Error> {
		self.clear_inner(LinuxClipboardKind::Clipboard)
	}

	fn clear_inner(self, selection: LinuxClipboardKind) -> Result<(), Error> {
		let mut set = Set::new(self.clipboard);
		set.selection = selection;

		set.text(Cow::Borrowed(""))
	}
}

/// Linux specific extensions to the [Clear] builder.
pub trait ClearExtLinux: private::Sealed {
	/// Performs the "clear" operation on the selected clipboard.
	///
	/// ### Example
	///
	/// ```no_run
	/// # use arboard::{Clipboard, LinuxClipboardKind, ClearExtLinux, Error};
	/// # fn main() -> Result<(), Error> {
	/// let mut clipboard = Clipboard::new()?;
	///
	/// clipboard
	///     .clear_with()
	///     .clipboard(LinuxClipboardKind::Secondary)?;
	/// # Ok(())
	/// # }
	/// ```
	///
	/// If wayland support is enabled and available, attempting to use the Secondary clipboard will
	/// return an error.
	fn clipboard(self, selection: LinuxClipboardKind) -> Result<(), Error>;
}

impl ClearExtLinux for crate::Clear<'_> {
	fn clipboard(self, selection: LinuxClipboardKind) -> Result<(), Error> {
		self.platform.clear_inner(selection)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_png_rgba_convertion() {
		let rgba_bytes =
			[255u8, 100, 100, 255, 100, 255, 100, 100, 100, 100, 255, 100, 0, 0, 0, 255];
		let img_rgba = ImageRgba { bytes: rgba_bytes.to_vec().into(), width: 2, height: 2 };
		let png_bytes = encode_as_png(&img_rgba).unwrap();
		let img_rgba2 = decode_from_png(&png_bytes, Room::new()).unwrap();

		assert_eq!(rgba_bytes.to_vec(), img_rgba2.bytes.to_vec());
		assert_eq!((img_rgba2.width, img_rgba2.height), (2, 2));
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
		assert_eq!(decode_from_png(&fits, room).unwrap().bytes.len(), room.bytes);
		let large = png(1024, 1025);
		assert!(large.len() < 100_000);
		assert!(decode_from_png(&large, room).is_err());
		for len in [0, 8, 33, fits.len() / 2] {
			assert!(decode_from_png(&fits[..len], room).is_err());
		}
		assert!(decode_from_png(b"GIF89a", room).is_err());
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
		let crc = !chunk.iter().fold(u32::MAX, |crc, byte| {
			(0..8).fold(crc ^ u32::from(*byte), |crc, _| (crc >> 1) ^ (0xedb8_8320 * (crc & 1)))
		});
		let image = ImageRgba { bytes: vec![9; 16].into(), width: 2, height: 2 };
		let mut png = encode_as_png(&image).unwrap();
		// After the signature and the first chunk.
		let tail = png.split_off(8 + 25);
		png.extend((chunk.len() as u32 - 4).to_be_bytes());
		png.extend(chunk);
		png.extend(crc.to_be_bytes());
		png.extend(tail);
		png
	}

	#[test]
	fn a_png_cannot_spend_memory_on_its_profile() {
		let fits = decode_from_png(&png_with_profile(4_000), Room::new()).unwrap();
		assert_eq!(*fits.bytes, [9; 16]);
		// 5 MiB of profile in 33 KiB.
		let large = png_with_profile(20_400);
		assert!(large.len() < 40_000);
		assert!(decode_from_png(&large, Room::new()).is_err());
	}
}
