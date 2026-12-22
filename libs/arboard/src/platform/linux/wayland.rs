use std::{
	borrow::Cow,
	ffi::{c_int, c_short, c_ulong},
	io::{self, Read},
	os::fd::{AsRawFd, RawFd},
	time::{Duration, Instant},
};

use wl_clipboard_rs::{
	copy::{self, Error as CopyError, MimeSource, MimeType, Options, Source},
	paste::{self, get_contents, Error as PasteError, Seat},
	utils::{is_primary_selection_supported, PrimarySelectionCheckError},
};

use super::encode_as_png;
use super::{into_unknown, LinuxClipboardKind, Png, WaitConfig};
use crate::common::{ClipboardData, ClipboardFormat, Error};
use crate::common::{ImageData, ImageRgba};
use crate::item::{self, Mark, Room};

const MIME_PNG: &str = "image/png";
const MIME_SVG: &str = "image/svg+xml";
const MIME_HTML: &'static str = "text/html";
const MIME_RTF: &'static str = "text/rtf";
const MIME_URL_LIST: &'static str = "text/uri-list";

/// How long the program that owns the clipboard may pause while it writes an item.
const PAUSE_TIMEOUT: Duration = Duration::from_secs(4);

/// Waits until `fd` can be read or its other end is closed. Returns `false` if that takes too long.
fn wait_readable(fd: RawFd, timeout: Duration) -> io::Result<bool> {
	/// `struct pollfd` and `nfds_t` of Linux. The standard library has no `poll`.
	#[repr(C)]
	struct PollFd {
		fd: c_int,
		events: c_short,
		revents: c_short,
	}
	extern "C" {
		fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
	}
	const POLLIN: c_short = 1;

	let mut poll_fd = PollFd { fd, events: POLLIN, revents: 0 };
	let timeout = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
	// SAFETY: `poll_fd` is one valid entry for the whole call.
	match unsafe { poll(&mut poll_fd, 1, timeout) } {
		-1 => Err(io::Error::last_os_error()),
		ready => Ok(ready > 0),
	}
}

/// Reads an item from the program that owns the clipboard. It may write without end, or never close
/// its end of the pipe.
fn read_pipe(mut pipe: impl Read + AsRawFd, room: Room) -> Result<Vec<u8>, Error> {
	let mut data = Vec::new();
	let mut chunk = vec![0; 64 * 1024];
	loop {
		let wait = room.deadline.saturating_duration_since(Instant::now()).min(PAUSE_TIMEOUT);
		let result = match wait_readable(pipe.as_raw_fd(), wait) {
			Ok(true) if !wait.is_zero() => pipe.read(&mut chunk),
			Ok(_) => return Err(Error::OwnerNotResponding),
			Err(e) => Err(e),
		};
		match result {
			Ok(0) => break,
			Ok(len) => item::append(&mut data, &chunk[..len], room.bytes)?,
			Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
			Err(e) => return Err(into_unknown("failed to read pipe", e)),
		}
	}
	data.shrink_to_fit();
	Ok(data)
}

pub(crate) struct Clipboard {}

impl TryInto<copy::ClipboardType> for LinuxClipboardKind {
	type Error = Error;

	fn try_into(self) -> Result<copy::ClipboardType, Self::Error> {
		match self {
			LinuxClipboardKind::Clipboard => Ok(copy::ClipboardType::Regular),
			LinuxClipboardKind::Primary => Ok(copy::ClipboardType::Primary),
			LinuxClipboardKind::Secondary => Err(Error::ClipboardNotSupported),
		}
	}
}

impl TryInto<paste::ClipboardType> for LinuxClipboardKind {
	type Error = Error;

	fn try_into(self) -> Result<paste::ClipboardType, Self::Error> {
		match self {
			LinuxClipboardKind::Clipboard => Ok(paste::ClipboardType::Regular),
			LinuxClipboardKind::Primary => Ok(paste::ClipboardType::Primary),
			LinuxClipboardKind::Secondary => Err(Error::ClipboardNotSupported),
		}
	}
}

/// Whether the clipboard is offered in this format. The compositor knows that.
pub(crate) fn is_offered(format: &str) -> bool {
	paste::get_mime_types(paste::ClipboardType::Regular, Seat::Unspecified)
		.is_ok_and(|offered| offered.contains(format))
}

pub(crate) fn is_empty() -> bool {
	matches!(
		paste::get_mime_types(paste::ClipboardType::Regular, Seat::Unspecified),
		Err(PasteError::ClipboardEmpty)
	)
}

impl Clipboard {
	#[allow(clippy::unnecessary_wraps)]
	pub(crate) fn new() -> Result<Self, Error> {
		// Check if it's possible to communicate with the wayland compositor
		match is_primary_selection_supported() {
			Ok(_) => Ok(Self {}),
			Err(e @ PrimarySelectionCheckError::WaylandCommunication(_)) => {
				Err(into_unknown("the desktop does not answer", e))
			}
			Err(e) => {
				log::debug!("No clipboard on Wayland: {e}");
				Err(Error::ClipboardNotSupported)
			}
		}
	}

	fn set_source(
		&self,
		source: MimeSource,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let mut opts = Options::new();
		opts.foreground(matches!(wait, WaitConfig::Forever));
		opts.clipboard(selection.try_into()?);
		opts.copy(source.source, source.mime_type.clone()).map_err(|e| match e {
			CopyError::PrimarySelectionUnsupported => Error::ClipboardNotSupported,
			other => into_unknown(
				&format!("failed to copy clipboard with {:?}", source.mime_type),
				other,
			),
		})
	}

	fn set_multi_source(
		&self,
		sources: Vec<MimeSource>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let mut opts = Options::new();
		opts.foreground(matches!(wait, WaitConfig::Forever));
		opts.clipboard(selection.try_into()?);
		opts.copy_multi(sources).map_err(|e| match e {
			CopyError::PrimarySelectionUnsupported => Error::ClipboardNotSupported,
			other => into_unknown("failed to copy multi sources", other),
		})
	}

	pub(crate) fn get_text(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<String, Error> {
		self.get_plain(selection, paste::MimeType::Text, room)
	}

	pub(crate) fn set_text(
		&self,
		text: Cow<'_, str>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		self.set_source(Self::text_to_mime_source(text), selection, wait)
	}

	fn text_to_mime_source(text: Cow<'_, str>) -> MimeSource {
		MimeSource {
			source: Source::Bytes(text.into_owned().into_bytes().into_boxed_slice()),
			mime_type: MimeType::Text,
		}
	}

	pub(crate) fn get_rtf(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<String, Error> {
		self.get_plain(selection, paste::MimeType::Specific(MIME_RTF), room)
	}

	pub(crate) fn set_rtf(
		&self,
		rtf: Cow<'_, str>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		self.set_source(Self::rtf_to_mime_source(rtf), selection, wait)
	}

	fn rtf_to_mime_source(rtf: Cow<'_, str>) -> MimeSource {
		MimeSource {
			source: Source::Bytes(rtf.into_owned().into_bytes().into_boxed_slice()),
			mime_type: MimeType::Specific(String::from(MIME_RTF)),
		}
	}

	pub(crate) fn get_html(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<String, Error> {
		self.get_plain(selection, paste::MimeType::Specific(MIME_HTML), room)
	}

	pub(crate) fn get_file_urls(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<Vec<String>, Error> {
		let urls = self.get_plain(selection, paste::MimeType::Specific(MIME_URL_LIST), room)?;
		super::url::parse_uri_list(&urls, room.bytes)
	}

	fn get_plain(
		&mut self,
		selection: LinuxClipboardKind,
		mime_type: paste::MimeType,
		room: Room,
	) -> Result<String, Error> {
		String::from_utf8(self.get_bytes(selection, mime_type, room)?)
			.map_err(|e| into_unknown("failed to convert from utf8", e))
	}

	fn get_bytes(
		&self,
		selection: LinuxClipboardKind,
		mime_type: paste::MimeType,
		room: Room,
	) -> Result<Vec<u8>, Error> {
		if Instant::now() >= room.deadline {
			return Err(Error::OwnerNotResponding);
		}
		match get_contents(selection.try_into()?, Seat::Unspecified, mime_type) {
			Ok((pipe, _mime_type)) => read_pipe(pipe, room),

			Err(PasteError::ClipboardEmpty) | Err(PasteError::NoMimeType) => {
				Err(Error::ContentNotAvailable)
			}

			Err(PasteError::PrimarySelectionUnsupported) => Err(Error::ClipboardNotSupported),

			Err(err) => Err(Error::Unknown { description: err.to_string() }),
		}
	}

	pub(crate) fn set_html(
		&self,
		html: Cow<'_, str>,
		alt: Option<Cow<'_, str>>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let html_source = Self::html_to_mime_source(html);
		match alt {
			Some(alt_text) => self.set_multi_source(
				vec![Self::text_to_mime_source(alt_text), html_source],
				selection,
				wait,
			),
			None => self.set_source(html_source, selection, wait),
		}
	}

	fn html_to_mime_source(html: Cow<'_, str>) -> MimeSource {
		MimeSource {
			source: Source::Bytes(html.into_owned().into_bytes().into_boxed_slice()),
			mime_type: MimeType::Specific(String::from(MIME_HTML)),
		}
	}

	fn url_list_to_mime_source(urls: &[String]) -> MimeSource {
		let urls: Vec<String> = urls.iter().map(|s| super::url::encode_path_to_uri(s)).collect();
		let urls = urls.join("\n");
		MimeSource {
			source: Source::Bytes(urls.into_bytes().into_boxed_slice()),
			mime_type: MimeType::Specific(String::from(MIME_URL_LIST)),
		}
	}

	pub(crate) fn get_image(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<ImageData<'static>, Error> {
		match self.get_image_svg(selection, room) {
			Err(Error::ContentNotAvailable) => {
				self.get_png(selection, room).map(|bytes| ImageData::png(bytes.into()))
			}
			result => result,
		}
	}

	fn get_png(&self, selection: LinuxClipboardKind, room: Room) -> Result<Vec<u8>, Error> {
		self.get_bytes(selection, paste::MimeType::Specific(MIME_PNG), room)
	}

	pub(crate) fn get_image_svg(
		&mut self,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<ImageData<'static>, Error> {
		self.get_plain(selection, paste::MimeType::Specific(MIME_SVG), room).map(ImageData::Svg)
	}

	pub(crate) fn set_image(
		&mut self,
		image: ImageData,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		match image {
			ImageData::Rgba(image) => self.set_image_rgba(image, selection, wait),
			ImageData::Png(png) => self.set_image_png(png.to_vec(), selection, wait),
			ImageData::Svg(svg) => self.set_image_svg(svg, selection, wait),
		}
	}

	pub(crate) fn set_image_rgba(
		&mut self,
		image: ImageRgba,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let image = encode_as_png(&image)?;
		self.set_source(Self::png_to_mime_source(image), selection, wait)
	}

	pub(crate) fn set_image_png(
		&mut self,
		png: Vec<u8>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		self.set_source(Self::png_to_mime_source(png), selection, wait)
	}

	fn png_to_mime_source(png: Vec<u8>) -> MimeSource {
		MimeSource {
			source: Source::Bytes(png.into_boxed_slice()),
			mime_type: MimeType::Specific(String::from(MIME_PNG)),
		}
	}

	pub(crate) fn set_image_svg(
		&mut self,
		svg: String,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		self.set_source(Self::svg_to_mime_source(svg), selection, wait)
	}

	fn svg_to_mime_source(svg: String) -> MimeSource {
		MimeSource {
			source: Source::Bytes(svg.into_bytes().into_boxed_slice()),
			mime_type: MimeType::Specific(String::from(MIME_SVG)),
		}
	}

	pub(crate) fn get_special(
		&self,
		format_name: &str,
		selection: LinuxClipboardKind,
		room: Room,
	) -> Result<Vec<u8>, Error> {
		self.get_bytes(selection, paste::MimeType::Specific(format_name), room)
	}

	pub(crate) fn set_special(
		&self,
		format_name: &str,
		data: &[u8],
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		self.set_source(Self::special_to_mime_source(format_name, data), selection, wait)
	}

	fn special_to_mime_source(format_name: &str, data: &[u8]) -> MimeSource {
		MimeSource {
			source: Source::Bytes(data.into()),
			mime_type: MimeType::Specific(String::from(format_name)),
		}
	}

	pub(crate) fn get_formats(
		&mut self,
		room: Room,
		mark: Option<Mark>,
		formats: &[ClipboardFormat],
		selection: LinuxClipboardKind,
	) -> Result<Option<Vec<ClipboardData>>, Error> {
		let mut png = Png::default();
		let items = item::read_formats(room, mark, formats, |format, room| match format {
			ClipboardFormat::Text => self.get_text(selection, room).map(ClipboardData::Text),
			ClipboardFormat::Rtf => self.get_rtf(selection, room).map(ClipboardData::Rtf),
			ClipboardFormat::Html => self.get_html(selection, room).map(ClipboardData::Html),
			ClipboardFormat::ImageRgba => {
				let bytes = png.read(room, |room| self.get_png(selection, room))?;
				let image = crate::pixels::from_png(bytes, room)?;
				Ok(ClipboardData::Image(ImageData::Rgba(image)))
			}
			ClipboardFormat::ImagePng => {
				let bytes = png.read(room, |room| self.get_png(selection, room))?;
				let mut copy = Vec::new();
				item::append(&mut copy, bytes, room.bytes)?;
				Ok(ClipboardData::Image(ImageData::png(copy.into())))
			}
			ClipboardFormat::ImageSvg => self.get_image_svg(selection, room).map(ClipboardData::Image),
			ClipboardFormat::FileUrl => {
				self.get_file_urls(selection, room).map(ClipboardData::FileUrl)
			}
			ClipboardFormat::Special(name) => self
				.get_special(name, selection, room)
				.map(|data| ClipboardData::Special((name.to_string(), data))),
		})?;
		// Wayland does not name the owner, but every format is offered by name.
		if let (Some(mark), Some(_)) = (mark, &items) {
			match paste::get_mime_types(selection.try_into()?, Seat::Unspecified) {
				Ok(offered) if offered.contains(mark.name) => return Err(item::changed()),
				Ok(_) | Err(PasteError::ClipboardEmpty) => {}
				Err(e) => return Err(into_unknown("failed to list the clipboard's formats", e)),
			}
		}
		Ok(items)
	}

	pub(crate) fn set_formats(
		&self,
		data: &[ClipboardData],
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let mut sources = Vec::new();
		for item in data {
			match item {
				ClipboardData::Text(text) => {
					sources.push(Self::text_to_mime_source(Cow::Borrowed(text)));
				}
				ClipboardData::Rtf(rtf) => {
					sources.push(Self::rtf_to_mime_source(Cow::Borrowed(rtf)));
				}
				ClipboardData::Html(html) => {
					sources.push(Self::html_to_mime_source(Cow::Borrowed(html)));
				}
				ClipboardData::Image(image) => match image {
					ImageData::Rgba(image) => {
						sources.push(Self::png_to_mime_source(encode_as_png(image)?));
					}
					ImageData::Png(png) => {
						sources.push(Self::png_to_mime_source(png.to_vec()));
					}
					ImageData::Svg(svg) => {
						sources.push(Self::svg_to_mime_source(svg.to_string()));
					}
				},
				ClipboardData::FileUrl(urls) => {
					sources.push(Self::url_list_to_mime_source(urls));
				}
				ClipboardData::Special((format_name, data)) => {
					sources.push(Self::special_to_mime_source(format_name, data));
				}
				_ => {}
			}
		}
		self.set_multi_source(sources, selection, wait)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{io::Write, os::unix::net::UnixStream, thread};

	/// Reads what `write` writes from another thread, and returns how long that took.
	fn read(
		room: Room,
		write: impl FnOnce(UnixStream) + Send + 'static,
	) -> (Result<Vec<u8>, Error>, Duration) {
		let (ours, theirs) = UnixStream::pair().unwrap();
		let started = Instant::now();
		let owner = thread::spawn(move || write(theirs));
		let result = read_pipe(ours, room);
		let elapsed = started.elapsed();
		owner.join().unwrap();
		(result, elapsed)
	}

	fn room(bytes: usize, milliseconds: u64) -> Room {
		let deadline = Instant::now() + Duration::from_millis(milliseconds);
		Room { bytes, deadline, ..Room::new() }
	}

	#[test]
	fn an_item_is_read_until_the_pipe_is_closed() {
		for len in [0, 1, 200_000] {
			let (result, _) = read(room(len, 10_000), move |mut pipe| {
				pipe.write_all(&vec![7; len]).unwrap();
			});
			assert_eq!(result.unwrap(), vec![7; len]);
		}
	}

	#[test]
	fn an_owner_that_writes_without_end_is_refused() {
		let (result, _) = read(room(300_000, 10_000), |mut pipe| {
			// This ends with an error when the reader closes its end.
			while pipe.write_all(&[7; 4096]).is_ok() {}
		});
		assert!(result.is_err());
	}

	#[test]
	fn an_owner_that_never_finishes_cannot_hold_the_reader() {
		// The pipe stays open until the reader has closed its end.
		let hold = |mut pipe: UnixStream| {
			let _ = pipe.read(&mut [0]);
		};
		let (result, elapsed) = read(room(1000, 100), hold);
		assert!(result.is_err());
		assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");

		let (result, elapsed) = read(room(1_000_000, 200), |mut pipe| {
			while pipe.write_all(&[7]).is_ok() {
				thread::sleep(Duration::from_millis(1));
			}
		});
		assert!(result.is_err());
		assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");

		// Nothing is read after the deadline, even if it is there.
		assert!(read(room(1000, 0), |mut pipe| drop(pipe.write_all(&[7]))).0.is_err());
	}
}
