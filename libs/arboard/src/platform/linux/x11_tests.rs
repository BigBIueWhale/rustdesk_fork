// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reads a clipboard over the X11 protocol, with the real client library. There is no X server where
//! these tests run, so a thread for each connection plays the server and the clipboard's owner. It
//! knows only the requests that a reader sends.

use super::{encode_as_png, x11::Clipboard, LinuxClipboardKind, WaitConfig};
use crate::{
	common::Error,
	item::{Mark, Room},
	ClipboardData, ClipboardFormat, ImageData, ImageRgba,
};
use std::{
	collections::VecDeque,
	io::{self, Read, Write},
	os::{
		linux::net::SocketAddrExt,
		unix::net::{SocketAddr, UnixListener, UnixStream},
	},
	sync::{
		atomic::{AtomicU32, Ordering},
		Arc, Mutex,
	},
	thread,
	time::{Duration, Instant},
};
use x11rb::{protocol::xproto::*, x11_utils::Serialize};

const MIB: usize = 1024 * 1024;
const FIRST_ATOM: Atom = 100;
const ROOT: Window = 1;
const OWNER: Window = 2;

enum Answer {
	Refuse,
	/// SDL2 refuses like this.
	RefuseNamingNoTarget,
	/// The owner does not answer.
	Silence,
	Whole(Vec<u8>),
	/// First comes the refusal of an earlier request for another target.
	AfterLateRefusal(Vec<u8>),
	/// Text in parts, whatever was asked for. No size is announced.
	TextInParts(Vec<Vec<u8>>),
	/// The size that is announced, and the parts. An empty one ends the transfer.
	Parts(u32, Vec<Vec<u8>>),
	/// The formats that the owner has, in a property of this type.
	List(&'static str, &'static [&'static str]),
	After(Duration, Box<Answer>),
	/// Then the clipboard gets another owner.
	Last(Vec<u8>),
}

/// What the owner does when it is asked for a target.
type Owner = fn(&str) -> Answer;

struct Connection {
	stream: UnixStream,
	owner: Owner,
	atoms: Arc<Mutex<Vec<String>>>,
	/// The targets for which the owner was asked.
	requests: Arc<Mutex<Vec<String>>>,
	/// The window that owns the clipboard.
	window: Arc<AtomicU32>,
	sequence: u16,
	/// Its type, its format and its value.
	property: Option<(Atom, u8, Vec<u8>)>,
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

	fn write_property(&mut self, kind: Atom, format: u8, value: Vec<u8>) -> io::Result<()> {
		self.property = Some((kind, format, value));
		self.property_event(Property::NEW_VALUE)
	}

	fn answer(&mut self, selection: Atom, target: Atom, property: Atom) -> io::Result<()> {
		let event = SelectionNotifyEvent {
			response_type: SELECTION_NOTIFY_EVENT,
			sequence: self.sequence,
			time: 0,
			requestor: self.transfer.0,
			selection,
			target,
			property,
		};
		self.stream.write_all(&<[u8; 32]>::from(event))
	}

	fn convert(&mut self, selection: Atom) -> io::Result<()> {
		let (_, target, property) = self.transfer;
		let name = self.atoms.lock().unwrap()[(target - FIRST_ATOM) as usize].clone();
		self.requests.lock().unwrap().push(name.clone());
		let mut answer = (self.owner)(&name);
		if let Answer::After(delay, then) = answer {
			thread::sleep(delay);
			answer = *then;
		}
		match answer {
			Answer::Refuse => return self.answer(selection, target, 0),
			Answer::RefuseNamingNoTarget => return self.answer(selection, 0, 0),
			Answer::Silence | Answer::After(..) => return Ok(()),
			Answer::Whole(value) => self.write_property(target, 8, value)?,
			Answer::Last(value) => {
				self.write_property(target, 8, value)?;
				self.window.fetch_add(1, Ordering::Relaxed);
			}
			Answer::AfterLateRefusal(value) => {
				let earlier = self.atom("earlier");
				self.answer(selection, earlier, 0)?;
				self.write_property(target, 8, value)?;
			}
			Answer::Parts(announced, parts) => {
				self.parts = parts.into();
				let incr = self.atom("INCR");
				self.write_property(incr, 32, announced.to_ne_bytes().to_vec())?;
			}
			Answer::TextInParts(parts) => {
				self.parts = parts.into();
				self.transfer.1 = self.atom("UTF8_STRING");
				let incr = self.atom("INCR");
				self.write_property(incr, 32, Vec::new())?;
			}
			Answer::List(kind, formats) => {
				let kind = if kind == "ATOM" { AtomEnum::ATOM.into() } else { self.atom(kind) };
				let list = formats.iter().flat_map(|name| self.atom(name).to_ne_bytes()).collect();
				self.write_property(kind, 32, list)?;
			}
		}
		self.answer(selection, target, property)
	}

	fn get_property(&mut self, delete: bool, kind: Atom, offset: u32, length: u32) -> io::Result<()> {
		let Some((actual, format, value)) = &self.property else {
			return self.reply(0, [0; 3], &[]);
		};
		let (actual, format) = (*actual, *format);
		if kind != 0 && actual != kind {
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
				self.write_property(self.transfer.1, 8, part)?;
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
				GET_SELECTION_OWNER_REQUEST => {
					self.reply(0, [self.window.load(Ordering::Relaxed), 0, 0], &[])?
				}
				SET_SELECTION_OWNER_REQUEST => self.window.store(word(0), Ordering::Relaxed),
				GET_INPUT_FOCUS_REQUEST => self.reply(0, [ROOT, 0, 0], &[])?,
				// There is none.
				QUERY_EXTENSION_REQUEST => self.reply(0, [0; 3], &[])?,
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

type Items = Result<Option<Vec<ClipboardData>>, Error>;

/// Runs `test` with our clipboard and the window that owns the selection. Also returns the targets that the
/// owner was asked for.
fn with_clipboard<T>(
	owner: Owner,
	test: impl FnOnce(&Clipboard, &AtomicU32) -> T,
) -> (T, Vec<String>) {
	// The display is a variable of the process, and one clipboard is shared by all of its threads.
	static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
	static READS: AtomicU32 = AtomicU32::new(0);
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

	// The library tries this abstract socket of a display before the one in the file system. It adds 6000 to
	// the number for a port, so that a number above 59535 would not fit.
	let display =
		40_000 + std::process::id() % 1_000 * 10 + READS.fetch_add(1, Ordering::Relaxed);
	let address = SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{display}")).unwrap();
	let listener = UnixListener::bind_addr(&address).unwrap();
	let requests = Arc::new(Mutex::new(Vec::new()));
	let recorded = Arc::clone(&requests);
	let window = Arc::new(AtomicU32::new(OWNER));
	let served_window = Arc::clone(&window);
	thread::spawn(move || {
		let atoms = Arc::new(Mutex::new(Vec::new()));
		for (stream, id) in listener.incoming().zip(1..) {
			let connection = Connection {
				stream: stream.unwrap(),
				owner,
				atoms: Arc::clone(&atoms),
				requests: Arc::clone(&recorded),
				window: Arc::clone(&served_window),
				sequence: 0,
				property: None,
				parts: VecDeque::new(),
				transfer: (0, 0, 0),
			};
			thread::spawn(move || connection.serve(id));
		}
	});
	std::env::set_var("DISPLAY", format!(":{display}"));
	let clipboard = Clipboard::new().unwrap();
	let result = test(&clipboard, &window);
	drop(clipboard);
	let requests = requests.lock().unwrap().clone();
	(result, requests)
}

/// Reads the formats unless "mark" is 1. Also returns the targets that were requested, and the time.
fn read(owner: Owner, room: Room, formats: &[ClipboardFormat]) -> (Items, Vec<String>, Duration) {
	let ((items, elapsed), requests) = with_clipboard(owner, |clipboard, _| {
		let mark = Mark { name: "mark", is_ours: &|data| data == [1] };
		let started = Instant::now();
		let items = clipboard.get_formats(room, Some(mark), formats, LinuxClipboardKind::Clipboard);
		(items, started.elapsed())
	});
	(items, requests, elapsed)
}

#[test]
fn our_own_clipboard_is_known_without_asking_a_program() {
	let ((), requests) = with_clipboard(
		|_| Answer::Silence,
		|clipboard, owner| {
			assert!(!clipboard.is_set_by_us());
			let text = "text".into();
			clipboard.set_text(text, LinuxClipboardKind::Clipboard, WaitConfig::None).unwrap();
			// The server takes the requests of a connection in their order.
			assert!(clipboard.is_set_by_us());
			// Another program copies.
			owner.store(OWNER, Ordering::Relaxed);
			assert!(!clipboard.is_set_by_us());
		},
	);
	assert!(requests.is_empty(), "{requests:?}");
}

/// The program with the clip hangs, and the user copies something elsewhere.
#[test]
fn a_new_copy_does_not_wait_for_a_program_that_hangs() {
	static HANGS: AtomicU32 = AtomicU32::new(1);
	fn owner(target: &str) -> Answer {
		match (HANGS.load(Ordering::Relaxed), target) {
			(1, _) => Answer::Silence,
			(_, "TARGETS") => Answer::List("ATOM", &["TARGETS", "UTF8_STRING"]),
			(_, "UTF8_STRING") => Answer::Whole(b"the new copy".to_vec()),
			_ => Answer::Refuse,
		}
	}
	let ((items, elapsed), _) = with_clipboard(owner, |clipboard, window| {
		thread::scope(|scope| {
			scope.spawn(|| {
				thread::sleep(Duration::from_millis(300));
				HANGS.store(0, Ordering::Relaxed);
				window.store(OWNER + 1, Ordering::Relaxed);
			});
			let started = Instant::now();
			let formats = [ClipboardFormat::Text];
			let items = clipboard.get_formats(Room::new(), None, &formats, LinuxClipboardKind::Clipboard);
			(items, started.elapsed())
		})
	});
	let items = items.unwrap().unwrap();
	assert!(matches!(&items[..], [ClipboardData::Text(text)] if text == "the new copy"), "{items:?}");
	assert!(elapsed < Duration::from_millis(900), "{elapsed:?}");
}

#[test]
fn a_hostile_owner_spoils_only_its_own_items() {
	const FORMATS: [ClipboardFormat; 6] = [
		ClipboardFormat::Text,
		ClipboardFormat::Html,
		ClipboardFormat::Rtf,
		ClipboardFormat::ImageSvg,
		ClipboardFormat::ImageRgba,
		ClipboardFormat::ImagePng,
	];
	fn html() -> String {
		"<p>0123456789</p>\n".repeat(3 * MIB / 18)
	}
	fn png() -> Vec<u8> {
		encode_as_png(&ImageRgba { bytes: vec![7; 16].into(), width: 2, height: 2 }).unwrap()
	}
	let owner = |target: &str| match target {
		"TARGETS" => Answer::List(
			"ATOM",
			&["TARGETS", "UTF8_STRING", "text/html", "text/rtf", "image/svg+xml", "image/png"],
		),
		"UTF8_STRING" => Answer::AfterLateRefusal(b"text".to_vec()),
		"text/html" => {
			let mut parts: Vec<_> = html().as_bytes().chunks(700_001).map(<[u8]>::to_vec).collect();
			parts.push(Vec::new());
			Answer::Parts(1, parts)
		}
		// Too large.
		"text/rtf" => Answer::Whole(vec![b'x'; 257 * MIB]),
		// The owner stops half way.
		"image/svg+xml" => Answer::Parts(4000, vec![vec![b'x'; 1000]]),
		"image/png" => Answer::Whole(png()),
		_ => Answer::Refuse,
	};
	let (items, requests, elapsed) = read(owner, Room::new(), &FORMATS);
	let items = items.unwrap().unwrap();
	assert_eq!(items.len(), FORMATS.len());
	assert!(matches!(&items[0], ClipboardData::Text(text) if text == "text"));
	assert!(matches!(&items[1], ClipboardData::Html(text) if *text == html()));
	assert!(matches!(items[2], ClipboardData::None));
	assert!(matches!(items[3], ClipboardData::None));
	assert!(matches!(&items[4], ClipboardData::Image(ImageData::Rgba(image)) if *image.bytes == [7; 16]));
	assert!(matches!(&items[5], ClipboardData::Image(ImageData::Png(file)) if **file == png()));
	// Each target is requested once, also the one that makes two formats.
	assert_eq!(
		requests,
		["TARGETS", "UTF8_STRING", "text/html", "text/rtf", "image/svg+xml", "image/png"]
	);
	assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
}

/// Files with difficult names, as this program and others put them on the clipboard.
#[test]
fn copied_files_are_found_under_any_name() {
	static LIST: Mutex<Vec<u8>> = Mutex::new(Vec::new());
	let as_urls: Owner = |target| match target {
		"TARGETS" => Answer::List("ATOM", &["TARGETS", "text/uri-list"]),
		"text/uri-list" => Answer::Whole(LIST.lock().unwrap().clone()),
		_ => Answer::Refuse,
	};
	let as_gnome: Owner = |target| match target {
		"TARGETS" => Answer::List("ATOM", &["TARGETS", "x-special/gnome-copied-files"]),
		"x-special/gnome-copied-files" => Answer::Whole(LIST.lock().unwrap().clone()),
		_ => Answer::Refuse,
	};
	// Everything but letters and digits is encoded, unless it is in `plain`.
	fn encode(path: &str, plain: &str, lower: bool) -> String {
		let encode = |byte: u8| match char::from(byte) {
			c if c.is_ascii_alphanumeric() || plain.contains(c) => c.to_string(),
			_ if lower => format!("%{byte:02x}"),
			_ => format!("%{byte:02X}"),
		};
		path.bytes().map(encode).collect()
	}
	let read_list = |owner: Owner, list: String| {
		*LIST.lock().unwrap() = list.into_bytes();
		let (items, _, _) = read(owner, Room::new(), &[ClipboardFormat::FileUrl]);
		match items.unwrap().unwrap().pop() {
			Some(ClipboardData::FileUrl(paths)) => paths,
			_ => panic!("no files were read"),
		}
	};

	let root = std::env::temp_dir().join(format!("copied-names-{}", std::process::id()));
	std::fs::create_dir(&root).unwrap();
	let names = [
		"100%", "%41", "%2541", "%zz", "a%2Fb", "a#b", "a?b", "a\\b", "a b", "a+b", "a&b;c=d", "a\nb", "a\"b'c", "ü名🖼️", "[~]{^}`",
		"file:",
	];
	let paths: Vec<_> = names.iter().map(|name| format!("{}/{name}", root.display())).collect();
	for path in &paths {
		std::fs::write(path, path).unwrap();
	}
	let ours: Vec<_> = paths.iter().map(|path| super::url::encode_path_to_uri(path)).collect();
	// The path that a program finds in it which goes by the rules.
	for (uri, path) in ours.iter().zip(&paths) {
		let end = uri.find(['#', '?']).unwrap_or(uri.len());
		let read = uri[..end].strip_prefix("file://").unwrap().replace('\\', "/");
		let mut bytes = Vec::new();
		let mut rest = read.as_bytes();
		while let [first, after @ ..] = rest {
			let code = after.get(..2).and_then(|code| std::str::from_utf8(code).ok());
			match (*first, code.and_then(|code| u8::from_str_radix(code, 16).ok())) {
				(b'%', Some(byte)) => {
					bytes.push(byte);
					rest = &after[2..];
				}
				_ => {
					bytes.push(*first);
					rest = after;
				}
			}
		}
		assert_eq!(std::fs::read(String::from_utf8(bytes).unwrap()).unwrap(), path.as_bytes(), "{uri}");
	}

	let other = |plain: &str, lower| -> Vec<_> {
		paths.iter().map(|path| format!("file://{}", encode(path, plain, lower))).collect()
	};
	for urls in [
		ours,
		// Programs with GLib keep the characters that a path may have, and Qt keeps most of the others, too.
		other("/-._~!$&'()*+,;=:@", false),
		other("/-._~!$&'()*+,;=:@[]\"{}^`|<>", false),
		other("/", true),
		other("/-._~", false).iter().map(|url| url.replace("file://", "file:")).collect(),
		other("/-._~", false).iter().map(|url| url.replace("file://", "file://localhost")).collect(),
	] {
		let found = |read: Vec<String>| {
			assert_eq!(read, paths, "{urls:?}");
			for path in read {
				assert_eq!(std::fs::read(&path).unwrap(), path.as_bytes());
			}
		};
		found(read_list(as_urls, urls.join("\n")));
		found(read_list(as_urls, format!("{}\r\n", urls.join("\r\n"))));
		found(read_list(as_gnome, format!("copy\n{}", urls.join("\n"))));
	}
	// One name that is no Unicode does not take the others with it.
	let read = read_list(as_urls, format!("file:///x%FF\r\nfile://{}\r\n", encode(&paths[1], "/", false)));
	assert_eq!(read[1..], paths[1..2]);
	std::fs::remove_dir_all(&root).unwrap();
}

fn text() -> Answer {
	Answer::Whole(b"text".to_vec())
}

#[test]
fn a_clipboard_that_is_ours_or_that_nobody_vouches_for_is_not_read() {
	let short = || Room { deadline: Instant::now() + Duration::from_millis(300), ..Room::new() };

	let ours: [(Owner, &[&str]); 2] = [
		(
			|target| match target {
				"TARGETS" => Answer::List("ATOM", &["TARGETS", "UTF8_STRING", "mark"]),
				"mark" => Answer::Whole(vec![1]),
				_ => text(),
			},
			&["TARGETS", "mark"],
		),
		(
			|target| match target {
				"TARGETS" => Answer::Refuse,
				"mark" => Answer::Whole(vec![1]),
				_ => text(),
			},
			&["TARGETS", "mark"],
		),
	];
	for (owner, expected) in ours {
		let (items, requests, _) = read(owner, Room::new(), &[ClipboardFormat::Text]);
		assert!(items.unwrap().is_none());
		assert_eq!(requests, expected);
	}

	let stalled: [(Owner, &[&str]); 2] = [
		(|target| if target == "TARGETS" { Answer::Silence } else { text() }, &["TARGETS"]),
		(
			|target| match target {
				"TARGETS" => Answer::List("ATOM", &["TARGETS", "UTF8_STRING", "mark"]),
				"mark" => Answer::Silence,
				_ => text(),
			},
			&["TARGETS", "mark"],
		),
	];
	for (owner, expected) in stalled {
		let (items, requests, _) = read(owner, short(), &[ClipboardFormat::Text]);
		assert!(matches!(items, Err(Error::OwnerNotResponding)));
		assert_eq!(requests, expected);
	}

	// Another program, perhaps we, sets the clipboard while it is read.
	let changing = |target: &str| match target {
		"TARGETS" => Answer::List("ATOM", &["TARGETS", "UTF8_STRING", "text/html"]),
		"UTF8_STRING" => Answer::Last(b"theirs".to_vec()),
		_ => Answer::Whole(b"ours".to_vec()),
	};
	let formats = [ClipboardFormat::Text, ClipboardFormat::Html];
	assert!(read(changing, Room::new(), &formats).0.is_err());
}

#[test]
fn a_foreign_clipboard_is_read_whatever_its_owner_says_about_the_mark() {
	let foreign: [(Owner, &str, &[&str]); 4] = [
		(
			|target| if target == "UTF8_STRING" { text() } else { Answer::RefuseNamingNoTarget },
			"text",
			&["TARGETS", "mark", "UTF8_STRING"],
		),
		(|_| Answer::Whole(b"abc".to_vec()), "abc", &["TARGETS", "mark", "UTF8_STRING"]),
		// x11vnc gives its list this type.
		(
			|target| match target {
				"TARGETS" => Answer::List("TARGETS", &["TARGETS", "STRING"]),
				_ => text(),
			},
			"text",
			&["TARGETS", "STRING"],
		),
		// This one is busy for longer than one item may take.
		(
			|target| match target {
				"TARGETS" => Answer::After(
					Duration::from_millis(600),
					Box::new(Answer::List("ATOM", &["TARGETS", "UTF8_STRING"])),
				),
				_ => text(),
			},
			"text",
			&["TARGETS", "UTF8_STRING"],
		),
	];
	for (owner, text, expected) in foreign {
		let room = Room { answer_timeout: Duration::from_millis(200), ..Room::new() };
		let (items, requests, elapsed) = read(owner, room, &[ClipboardFormat::Text]);
		let items = items.unwrap().unwrap();
		assert!(matches!(&items[..], [ClipboardData::Text(read)] if read == text), "{items:?}");
		assert_eq!(requests, expected);
		assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
	}
}

/// xclip 0.13 gives its text for every format. If the text is large, it serves one program until that
/// has read everything, and forgets what others ask for in the meantime.
#[test]
fn a_large_text_arrives_from_xclip() {
	static ASKED: AtomicU32 = AtomicU32::new(0);
	fn text() -> String {
		"0123456789abcde\n".repeat(3 * MIB / 16)
	}
	let owner = |target: &str| {
		// A clipboard manager was first, twice.
		if matches!(ASKED.fetch_add(1, Ordering::Relaxed), 0 | 2) {
			return Answer::Silence;
		}
		if target == "TARGETS" {
			return Answer::List("ATOM", &["TARGETS", "UTF8_STRING"]);
		}
		let mut parts: Vec<_> = text().as_bytes().chunks(MIB - 1).map(<[u8]>::to_vec).collect();
		parts.push(Vec::new());
		Answer::TextInParts(parts)
	};
	let formats =
		[ClipboardFormat::FileUrl, ClipboardFormat::Html, ClipboardFormat::Text, ClipboardFormat::ImagePng];
	let room = Room { answer_timeout: Duration::from_millis(200), ..Room::new() };
	let (items, requests, _) = read(owner, room, &formats);
	let items = items.unwrap().unwrap();
	assert!(matches!(
		&items[..],
		[ClipboardData::None, ClipboardData::None, ClipboardData::Text(read), ClipboardData::None]
			if *read == text()
	));
	assert_eq!(requests, ["TARGETS", "TARGETS", "UTF8_STRING", "UTF8_STRING"]);
}
