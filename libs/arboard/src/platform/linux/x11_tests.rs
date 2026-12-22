// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reads a clipboard over the X11 protocol, with the real client library. There is no X server where
//! these tests run, so a thread for each connection plays the server and the clipboard's owner. It
//! knows only the requests that a reader sends.

use super::{x11::Clipboard, LinuxClipboardKind};
use crate::{ClipboardData, ClipboardFormat};
use std::{
	collections::VecDeque,
	io::{self, Read, Write},
	os::{
		linux::net::SocketAddrExt,
		unix::net::{SocketAddr, UnixListener, UnixStream},
	},
	sync::{Arc, Mutex},
	thread,
	time::{Duration, Instant},
};
use x11rb::{protocol::xproto::*, x11_utils::Serialize};

const MIB: usize = 1024 * 1024;
const FIRST_ATOM: Atom = 100;
const ROOT: Window = 1;
const OWNER: Window = 2;

enum Answer {
	Whole(Vec<u8>),
	/// The size that is announced, and the parts. An empty one ends the transfer.
	Parts(u32, Vec<Vec<u8>>),
}

fn html() -> String {
	"<p>0123456789</p>\n".repeat(3 * MIB / 18)
}

/// What the owner has for each target.
fn answer(target: &str) -> Option<Answer> {
	Some(match target {
		"UTF8_STRING" => Answer::Whole(b"text".to_vec()),
		"text/html" => {
			let mut parts: Vec<_> = html().as_bytes().chunks(700_001).map(<[u8]>::to_vec).collect();
			parts.push(Vec::new());
			Answer::Parts(1, parts)
		}
		// Too large.
		"text/rtf" => Answer::Whole(vec![b'x'; 65 * MIB]),
		// The owner stops half way.
		"image/svg+xml" => Answer::Parts(4000, vec![vec![b'x'; 1000]]),
		"mark" => Answer::Whole(vec![1]),
		_ => return None,
	})
}

struct Connection {
	stream: UnixStream,
	atoms: Arc<Mutex<Vec<String>>>,
	sequence: u16,
	property: Option<(Atom, Vec<u8>)>,
	parts: VecDeque<Vec<u8>>,
	/// The window, target and property of the current transfer.
	transfer: (Window, Atom, Atom),
}

impl Connection {
	fn atom(&self, name: &str) -> Atom {
		let mut atoms = self.atoms.lock().unwrap();
		let index = atoms.iter().position(|atom| atom == name).unwrap_or_else(|| {
			atoms.push(name.to_owned());
			atoms.len() - 1
		});
		FIRST_ATOM + index as Atom
	}

	fn greet(&mut self, id: u32) -> io::Result<()> {
		let mut request = [0; 12];
		self.stream.read_exact(&mut request)?;
		let len = |at: usize| usize::from(u16::from_ne_bytes([request[at], request[at + 1]]));
		let mut authorization = vec![0; len(6).div_ceil(4) * 4 + len(8).div_ceil(4) * 4];
		self.stream.read_exact(&mut authorization)?;
		let screen = Screen {
			root: ROOT,
			default_colormap: 0,
			white_pixel: 0,
			black_pixel: 0,
			current_input_masks: EventMask::NO_EVENT,
			width_in_pixels: 1,
			height_in_pixels: 1,
			width_in_millimeters: 1,
			height_in_millimeters: 1,
			min_installed_maps: 0,
			max_installed_maps: 0,
			root_visual: 0,
			backing_stores: BackingStore::NOT_USEFUL,
			save_unders: false,
			root_depth: 24,
			allowed_depths: Vec::new(),
		};
		let mut setup = Setup {
			status: 1,
			protocol_major_version: 11,
			protocol_minor_version: 0,
			length: 0,
			release_number: 0,
			resource_id_base: id << 21,
			resource_id_mask: (1 << 21) - 1,
			motion_buffer_size: 0,
			maximum_request_length: u16::MAX,
			image_byte_order: ImageOrder::LSB_FIRST,
			bitmap_format_bit_order: ImageOrder::LSB_FIRST,
			bitmap_format_scanline_unit: 32,
			bitmap_format_scanline_pad: 32,
			min_keycode: 8,
			max_keycode: 255,
			vendor: Vec::new(),
			pixmap_formats: Vec::new(),
			roots: vec![screen],
		};
		setup.length = ((setup.serialize().len() - 8) / 4) as u16;
		self.stream.write_all(&setup.serialize())
	}

	fn reply(&mut self, detail: u8, fields: [u32; 3], value: &[u8]) -> io::Result<()> {
		let mut reply = vec![1, detail];
		reply.extend(self.sequence.to_ne_bytes());
		reply.extend((value.len().div_ceil(4) as u32).to_ne_bytes());
		reply.extend(fields.iter().flat_map(|field| field.to_ne_bytes()));
		reply.resize(32, 0);
		reply.extend(value);
		reply.resize(32 + value.len().div_ceil(4) * 4, 0);
		self.stream.write_all(&reply)
	}

	fn property_event(&mut self, state: Property) -> io::Result<()> {
		let event = PropertyNotifyEvent {
			response_type: PROPERTY_NOTIFY_EVENT,
			sequence: self.sequence,
			window: self.transfer.0,
			atom: self.transfer.2,
			time: 0,
			state,
		};
		self.stream.write_all(&<[u8; 32]>::from(event))
	}

	fn write_property(&mut self, kind: Atom, value: Vec<u8>) -> io::Result<()> {
		self.property = Some((kind, value));
		self.property_event(Property::NEW_VALUE)
	}

	fn convert(&mut self, selection: Atom) -> io::Result<()> {
		let (requestor, target, mut property) = self.transfer;
		let name = self.atoms.lock().unwrap()[(target - FIRST_ATOM) as usize].clone();
		match answer(&name) {
			Some(Answer::Whole(value)) => self.write_property(target, value)?,
			Some(Answer::Parts(announced, parts)) => {
				self.parts = parts.into();
				let incr = self.atom("INCR");
				self.write_property(incr, announced.to_ne_bytes().to_vec())?;
			}
			None => property = 0,
		}
		let event = SelectionNotifyEvent {
			response_type: SELECTION_NOTIFY_EVENT,
			sequence: self.sequence,
			time: 0,
			requestor,
			selection,
			target,
			property,
		};
		self.stream.write_all(&<[u8; 32]>::from(event))
	}

	fn get_property(&mut self, delete: bool, kind: Atom, offset: u32, length: u32) -> io::Result<()> {
		let incr = self.atom("INCR");
		let Some((actual, value)) = &self.property else {
			return self.reply(0, [0; 3], &[]);
		};
		let actual = *actual;
		let format = if actual == incr { 32 } else { 8 };
		if actual != kind {
			let after = value.len() as u32;
			return self.reply(format, [actual, after, 0], &[]);
		}
		let start = offset as usize * 4;
		let end = value.len().min(start + length as usize * 4);
		let part = value[start..end].to_vec();
		let after = (value.len() - end) as u32;
		self.reply(format, [actual, after, part.len() as u32 / (u32::from(format) / 8)], &part)?;
		if delete && after == 0 {
			self.property = None;
			self.property_event(Property::DELETE)?;
			if let Some(part) = self.parts.pop_front() {
				self.write_property(self.transfer.1, part)?;
			}
		}
		Ok(())
	}

	/// Serves the connection until the client closes it.
	fn serve(mut self, id: u32) -> io::Result<()> {
		self.greet(id)?;
		loop {
			let mut header = [0; 4];
			self.stream.read_exact(&mut header)?;
			let len = usize::from(u16::from_ne_bytes([header[2], header[3]])) * 4 - 4;
			let mut body = vec![0; len];
			self.stream.read_exact(&mut body)?;
			self.sequence = self.sequence.wrapping_add(1);
			let word = |index: usize| {
				u32::from_ne_bytes(body[index * 4..index * 4 + 4].try_into().unwrap())
			};
			match header[0] {
				CREATE_WINDOW_REQUEST => {}
				DELETE_PROPERTY_REQUEST => self.property = None,
				DESTROY_WINDOW_REQUEST => {
					let event = DestroyNotifyEvent {
						response_type: DESTROY_NOTIFY_EVENT,
						sequence: self.sequence,
						event: word(0),
						window: word(0),
					};
					self.stream.write_all(&<[u8; 32]>::from(event))?;
				}
				INTERN_ATOM_REQUEST => {
					let len = usize::from(u16::from_ne_bytes([body[0], body[1]]));
					let atom = self.atom(std::str::from_utf8(&body[4..4 + len]).unwrap());
					self.reply(0, [atom, 0, 0], &[])?;
				}
				GET_SELECTION_OWNER_REQUEST => self.reply(0, [OWNER, 0, 0], &[])?,
				GET_INPUT_FOCUS_REQUEST => self.reply(0, [ROOT, 0, 0], &[])?,
				CONVERT_SELECTION_REQUEST => {
					self.transfer = (word(0), word(2), word(3));
					self.convert(word(1))?;
				}
				GET_PROPERTY_REQUEST => {
					assert_eq!((word(0), word(1)), (self.transfer.0, self.transfer.2));
					self.get_property(header[1] != 0, word(2), word(3), word(4))?;
				}
				request => panic!("unexpected X11 request {request}"),
			}
		}
	}
}

#[test]
fn a_hostile_owner_spoils_only_its_own_items() {
	// The library tries this abstract socket of a display before the one in the file system.
	let display = 50_000 + std::process::id() % 5_000;
	let address = SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{display}")).unwrap();
	let listener = UnixListener::bind_addr(&address).unwrap();
	thread::spawn(move || {
		let atoms = Arc::new(Mutex::new(Vec::new()));
		for (stream, id) in listener.incoming().zip(1..) {
			let connection = Connection {
				stream: stream.unwrap(),
				atoms: Arc::clone(&atoms),
				sequence: 0,
				property: None,
				parts: VecDeque::new(),
				transfer: (0, 0, 0),
			};
			thread::spawn(move || connection.serve(id));
		}
	});
	// The only test of this crate's test list that connects to a display.
	std::env::set_var("DISPLAY", format!(":{display}"));
	let clipboard = Clipboard::new().unwrap();
	let formats = [
		ClipboardFormat::Text,
		ClipboardFormat::Html,
		ClipboardFormat::Rtf,
		ClipboardFormat::ImagePng,
		ClipboardFormat::ImageSvg,
		ClipboardFormat::Special("mark"),
	];
	let started = Instant::now();
	let items = clipboard.get_formats(&formats, LinuxClipboardKind::Clipboard);
	let elapsed = started.elapsed();
	drop(clipboard);

	let items = items.unwrap();
	assert_eq!(items.len(), formats.len());
	assert!(matches!(&items[0], ClipboardData::Text(text) if text == "text"));
	assert!(matches!(&items[1], ClipboardData::Html(text) if *text == html()));
	for index in 2..5 {
		assert!(matches!(items[index], ClipboardData::None), "{:?}", formats[index]);
	}
	assert!(matches!(&items[5], ClipboardData::Special((_, data)) if *data == [1]));
	assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
}
