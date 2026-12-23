/*
SPDX-License-Identifier: Apache-2.0 OR MIT

Copyright 2022 The Arboard contributors

The project to which this file belongs is licensed under either of
the Apache 2.0 or the MIT license at the licensee's choice. The terms
and conditions of the chosen license apply to this file.
*/

// More info about using the clipboard on X11:
// https://tronche.com/gui/x/icccm/sec-2.html#s-2.6
// https://freedesktop.org/wiki/ClipboardManager/

use std::{
	borrow::Cow,
	cell::RefCell,
	collections::{hash_map::Entry, HashMap},
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc,
	},
	thread::JoinHandle,
	thread_local,
	time::{Duration, Instant},
};

use log::{error, trace, warn};
use parking_lot::{Condvar, Mutex, MutexGuard, RwLock};
use x11rb::{
	connection::{Connection, RequestConnection as _},
	protocol::{
		xproto::{
			Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
			GetPropertyReply, PropMode, Property, PropertyNotifyEvent, SelectionNotifyEvent,
			SelectionRequestEvent, Time, Window, WindowClass, SELECTION_NOTIFY_EVENT,
		},
		Event,
	},
	rust_connection::RustConnection,
	wrapper::ConnectionExt as _,
	COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE,
};

use super::encode_as_png;
use super::{
	into_unknown,
	outgoing::{Item, Transfers},
	transfer, LinuxClipboardKind, Png, WaitConfig,
};
use crate::item::{self, Mark, Room};
use crate::{common::ScopeGuard, ClipboardData, ClipboardFormat, Error};
use crate::{ImageData, ImageRgba};

type Result<T, E = Error> = std::result::Result<T, E>;

static CLIPBOARD: Mutex<Option<GlobalClipboard>> = parking_lot::const_mutex(None);

x11rb::atom_manager! {
	pub Atoms: AtomCookies {
		CLIPBOARD,
		PRIMARY,
		SECONDARY,

		CLIPBOARD_MANAGER,
		SAVE_TARGETS,
		TARGETS,
		ATOM,
		INCR,

		UTF8_STRING,
		UTF8_MIME_0: b"text/plain;charset=utf-8",
		UTF8_MIME_1: b"text/plain;charset=UTF-8",
		// Text in ISO Latin-1 encoding
		// See: https://tronche.com/gui/x/icccm/sec-2.html#s-2.6.2
		STRING,
		// Text in unknown encoding
		// See: https://tronche.com/gui/x/icccm/sec-2.html#s-2.6.2
		TEXT,
		TEXT_MIME_UNKNOWN: b"text/plain",

		RTF: b"text/rtf",
		HTML: b"text/html",

		PNG_MIME: b"image/png",

		SVG_MIME: b"image/svg+xml",

		// Works on KDE Plasma
		URL_LIST: b"text/uri-list",

		// These are some special formats that are used by some file managers
		// Works on GNOME
		X_SPECIAL_GNOME_COPIED_FILES: b"x-special/gnome-copied-files",
		X_SPECIAL_NAUTILUS_CLIPBOARD: b"x-special/nautilus-clipboard",

		// This is just some random name for the property on our window, into which
		// the clipboard owner writes the data we requested.
		ARBOARD_CLIPBOARD,
	}
}

/// How long the owner may take to list its formats before it is asked again.
const LIST_TIMEOUT: Duration = Duration::from_secs(2);
/// How often it is asked meanwhile whether the clipboard has another owner.
const OWNER_INTERVAL: Duration = Duration::from_millis(100);

thread_local! {
	static ATOM_NAME_CACHE: RefCell<HashMap<Atom, &'static str>> = Default::default();
}

#[derive(Debug, PartialEq, Eq)]
enum ManagerHandoverState {
	Idle,
	InProgress,
	Finished,
}

struct GlobalClipboard {
	inner: Arc<Inner>,

	/// Join handle to the thread which serves selection requests.
	server_handle: JoinHandle<()>,
}

struct XContext {
	conn: RustConnection,
	win_id: u32,
}

struct Inner {
	/// The context for the thread which serves clipboard read
	/// requests coming to us.
	server: XContext,
	atoms: Atoms,

	/// What the X server takes as the value of a property in one request.
	max_property_bytes: usize,

	clipboard: Selection,
	primary: Selection,
	secondary: Selection,

	handover_state: Mutex<ManagerHandoverState>,
	handover_cv: Condvar,

	serve_stopped: AtomicBool,
}

impl XContext {
	fn new() -> Result<Self> {
		// create a new connection to an X11 server
		let (conn, screen_num): (RustConnection, _) =
			RustConnection::connect(None).map_err(|_| Error::Unknown {
				description: String::from(
					"X11 server connection timed out because it was unreachable",
				),
			})?;
		let screen = conn
			.setup()
			.roots
			.get(screen_num)
			.ok_or(Error::Unknown { description: String::from("no screen found") })?;
		let win_id = conn.generate_id().map_err(|e| into_unknown("failed to gen id", e))?;

		let event_mask =
            // Just in case that some program reports SelectionNotify events
            // with XCB_EVENT_MASK_PROPERTY_CHANGE mask.
            EventMask::PROPERTY_CHANGE |
            // To receive DestroyNotify event and stop the message loop.
            EventMask::STRUCTURE_NOTIFY;
		// create the window
		conn.create_window(
			// copy as much as possible from the parent, because no other specific input is needed
			COPY_DEPTH_FROM_PARENT,
			win_id,
			screen.root,
			0,
			0,
			1,
			1,
			0,
			WindowClass::COPY_FROM_PARENT,
			COPY_FROM_PARENT,
			// don't subscribe to any special events because we are requesting everything we need ourselves
			&CreateWindowAux::new().event_mask(event_mask),
		)
		.map_err(|e| into_unknown("failed to create window", e))?;
		conn.flush().map_err(|e| into_unknown("failed to flush conn", e))?;

		Ok(Self { conn, win_id })
	}
}

#[derive(Default)]
struct Selection {
	data: RwLock<Option<Arc<Vec<ClipboardDataX11>>>>,
	/// Mutex around nothing to use with the below condvar.
	mutex: Mutex<()>,
	/// A condvar that is notified when the contents of this clipboard are changed.
	///
	/// This is associated with `Self::mutex`.
	data_changed: Condvar,
}

#[derive(Debug, Clone)]
pub(super) struct ClipboardDataX11 {
	pub(super) bytes: Vec<u8>,

	/// The atom representing the format in which the data is encoded.
	pub(super) format: Atom,
}

/// What is read, and the formats that its owner lists, if it tells.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
	selection: LinuxClipboardKind,
	offered: Option<&'a [Atom]>,
}

impl From<LinuxClipboardKind> for Source<'_> {
	fn from(selection: LinuxClipboardKind) -> Self {
		Self { selection, offered: None }
	}
}

/// What a program that asks for our clipboard gets.
enum Answer {
	Whole,
	InParts,
	Refusal,
}

/// The connection that receives one selection.
struct Receiver<'a> {
	inner: &'a Inner,
	context: &'a XContext,
	target: Atom,
	selection: LinuxClipboardKind,
	/// The window that was asked.
	owner: Window,
	next_look: Instant,
	/// Whether the owner has reacted to the request.
	answered: bool,
}

impl Receiver<'_> {
	/// A program that hangs answers nobody. If something was copied elsewhere since, its clip does not
	/// matter any more, and the new one must not wait for it.
	fn look_after_owner(&mut self) -> Result<()> {
		let now = Instant::now();
		if self.answered || now < self.next_look {
			return Ok(());
		}
		self.next_look = now + OWNER_INTERVAL;
		if self.inner.owner(self.selection)? != self.owner {
			return Err(Error::OwnerNotResponding);
		}
		Ok(())
	}
}

impl transfer::Link for Receiver<'_> {
	fn now(&self) -> Instant {
		Instant::now()
	}

	fn event(&mut self) -> Result<Option<transfer::Event>> {
		let event =
			self.context.conn.poll_for_event().map_err(|e| into_unknown("failed to poll", e))?;
		let Some(event) = event else {
			self.look_after_owner()?;
			std::thread::sleep(Duration::from_millis(1));
			return Ok(None);
		};
		Ok(Some(match event {
			// Another target is a late answer to an earlier request. SDL2 names none when it refuses.
			Event::SelectionNotify(event)
				if self.inner.kind_of(event.selection).is_some()
					&& (event.target == self.target
						|| (event.target == NONE && event.property == NONE)) =>
			{
				// According to: https://tronche.com/gui/x/icccm/sec-2.html#s-2.4
				// the property is NONE if the conversion failed.
				self.answered = true;
				if event.property == NONE {
					transfer::Event::Refused
				} else {
					transfer::Event::Answered
				}
			}
			Event::PropertyNotify(event)
				if event.atom == self.inner.atoms.ARBOARD_CLIPBOARD
					&& event.state == Property::NEW_VALUE =>
			{
				transfer::Event::Written
			}
			_ => {
				trace!("An unexpected event arrived while reading the clipboard.");
				transfer::Event::Other
			}
		}))
	}

	fn get_property(
		&mut self,
		expected_type: Atom,
		long_offset: u32,
		long_length: u32,
	) -> Result<GetPropertyReply> {
		self.context
			.conn
			.get_property(
				true,
				self.context.win_id,
				self.inner.atoms.ARBOARD_CLIPBOARD,
				expected_type,
				long_offset,
				long_length,
			)
			.map_err(|e| into_unknown("failed to get property", e))?
			.reply()
			.map_err(|e| into_unknown("failed to reply getting property", e))
	}
}

impl Inner {
	fn new() -> Result<Self> {
		let server = XContext::new()?;
		let atoms = Atoms::new(&server.conn)
			.map_err(|e| into_unknown("failed to new atoms", e))?
			.reply()
			.map_err(|e| into_unknown("failed to reply", e))?;
		// The rest is for the request itself.
		let max_property_bytes = server.conn.maximum_request_bytes().saturating_sub(100);

		Ok(Self {
			server,
			atoms,
			max_property_bytes,
			clipboard: Selection::default(),
			primary: Selection::default(),
			secondary: Selection::default(),
			handover_state: Mutex::new(ManagerHandoverState::Idle),
			handover_cv: Condvar::new(),
			serve_stopped: AtomicBool::new(false),
		})
	}

	fn write(
		&self,
		data: Vec<ClipboardDataX11>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		if self.serve_stopped.load(Ordering::Relaxed) {
			return Err(Error::Unknown {
                description: "The clipboard handler thread seems to have stopped. Logging messages may reveal the cause. (See the `log` crate.)".into()
            });
		}

		let server_win = self.server.win_id;

		// ICCCM version 2, section 2.6.1.3 states that we should re-assert ownership whenever data
		// changes.
		self.server
			.conn
			.set_selection_owner(server_win, self.atom_of(selection), Time::CURRENT_TIME)
			.map_err(|_| Error::ClipboardOccupied)?;

		self.server.conn.flush().map_err(|e| into_unknown("failed to flush conn", e))?;

		// Just setting the data, and the `serve_requests` will take care of the rest.
		let selection = self.selection_of(selection);
		let mut data_guard = selection.data.write();
		*data_guard = Some(Arc::new(data));

		// Lock the mutex to both ensure that no wakers of `data_changed` can wake us between
		// dropping the `data_guard` and calling `wait[_for]` and that we don't we wake other
		// threads in that position.
		let mut guard = selection.mutex.lock();

		// Notify any existing waiting threads that we have changed the data in the selection.
		// It is important that the mutex is locked to prevent this notification getting lost.
		selection.data_changed.notify_all();

		match wait {
			WaitConfig::None => {}
			WaitConfig::Forever => {
				drop(data_guard);
				selection.data_changed.wait(&mut guard);
			}

			WaitConfig::Until(deadline) => {
				drop(data_guard);
				selection.data_changed.wait_until(&mut guard, deadline);
			}
		}

		Ok(())
	}

	/// `formats` must be a slice of atoms, where each atom represents a target format.
	/// The first format from `formats`, which the clipboard owner supports will be the
	/// format of the return value.
	fn read(
		&self,
		formats: &[Atom],
		source: Source<'_>,
		room: Room,
	) -> Result<ClipboardDataX11> {
		let selection = source.selection;
		// if we are the current owner, we can get the current clipboard ourselves
		if self.is_owner(selection)? {
			let data = self.selection_of(selection).data.read();
			if let Some(data_list) = &*data {
				for data in data_list.iter() {
					for format in formats {
						if *format == data.format {
							let mut bytes = Vec::new();
							item::append(&mut bytes, &data.bytes, room.bytes)?;
							return Ok(ClipboardDataX11 { bytes, format: *format });
						}
					}
				}
			}
			return Err(Error::ContentNotAvailable);
		}
		// if let Some(data) = self.data.read().clone() {
		//     return Ok(data)
		// }
		let reader = XContext::new()?;

		trace!("Trying to get the clipboard data.");
		// Nothing else is asked for. xclip gives its text for every format. If that is large, it waits
		// until all of it was read and until then answers nobody, not even us.
		let is_offered = |format: &&Atom| source.offered.map_or(true, |list| list.contains(format));
		for format in formats.iter().filter(is_offered) {
			if Instant::now() >= room.deadline {
				return Err(Error::OwnerNotResponding);
			}
			match self.read_single(&reader, selection, *format, room) {
				Ok(bytes) => {
					return Ok(ClipboardDataX11 { bytes, format: *format });
				}
				Err(Error::ContentNotAvailable) => {
					continue;
				}
				Err(e) => return Err(e),
			}
		}
		Err(Error::ContentNotAvailable)
	}

	/// Asks a second time if the owner does not begin to answer, or the one that has come after it. xclip forgets what it is asked while
	/// it serves somebody else, and a clipboard manager asks at the same moment as we do.
	fn read_single(
		&self,
		reader: &XContext,
		selection: LinuxClipboardKind,
		target_format: Atom,
		room: Room,
	) -> Result<Vec<u8>> {
		// Any owner can list its formats at once, but an image may have to be made first.
		let is_list = target_format == self.atoms.TARGETS;
		let first_timeout = if is_list { LIST_TIMEOUT } else { room.answer_timeout };
		let first_room = Room { answer_timeout: first_timeout.min(room.answer_timeout), ..room };
		let (result, answered) = self.request(reader, selection, target_format, first_room)?;
		if answered || !matches!(result, Err(Error::OwnerNotResponding)) || room.is_over() {
			return result;
		}
		// The late answer to the first request goes to the other window.
		self.request(&XContext::new()?, selection, target_format, room)?.0
	}

	/// Also returns whether the owner has begun to answer.
	fn request(
		&self,
		reader: &XContext,
		selection: LinuxClipboardKind,
		target_format: Atom,
		room: Room,
	) -> Result<(Result<Vec<u8>>, bool)> {
		// Delete the property so that we can detect (using property notify)
		// when the selection owner receives our request.
		reader
			.conn
			.delete_property(reader.win_id, self.atoms.ARBOARD_CLIPBOARD)
			.map_err(|e| into_unknown("failed to delete clipboard property", e))?;
		let owner = self.owner(selection)?;

		// request to convert the clipboard selection to our data type(s)
		reader
			.conn
			.convert_selection(
				reader.win_id,
				self.atom_of(selection),
				target_format,
				self.atoms.ARBOARD_CLIPBOARD,
				Time::CURRENT_TIME,
			)
			.map_err(|e| into_unknown("failed to convert selection", e))?;
		reader.conn.sync().map_err(|e| into_unknown("failed to sync conn", e))?;

		trace!("Finished `convert_selection`");

		let mut link = Receiver {
			inner: self,
			context: reader,
			target: target_format,
			selection,
			owner,
			next_look: Instant::now() + OWNER_INTERVAL,
			answered: false,
		};
		let types = [target_format, AtomEnum::ATOM.into()];
		let types = if target_format == self.atoms.TARGETS { &types[..] } else { &types[..1] };
		let result = transfer::receive(&mut link, types, self.atoms.INCR, room);
		Ok((result, link.answered))
	}

	/// The formats that the owner lists, which every owner has to do (ICCCM, 2.6.2). Returns `None`
	/// if it gives no list, or if we are the owner.
	fn offered(&self, selection: LinuxClipboardKind, room: Room) -> Result<Option<Vec<Atom>>> {
		if self.is_owner(selection)? {
			return Ok(None);
		}
		// No program has 16,384 formats.
		let room = Room { bytes: 64 * 1024, ..room };
		let list = match self.read(&[self.atoms.TARGETS], selection.into(), room) {
			Ok(list) => list.bytes,
			Err(Error::OwnerNotResponding) => return Err(Error::OwnerNotResponding),
			Err(_) => return Ok(None),
		};
		let atom = |bytes: &[u8]| Atom::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
		let list: Vec<Atom> = list.chunks_exact(4).map(atom).collect();
		// Some programs answer a request for any format with what they have, which is no list.
		Ok(list.contains(&self.atoms.TARGETS).then_some(list))
	}

	fn atom_of(&self, selection: LinuxClipboardKind) -> Atom {
		match selection {
			LinuxClipboardKind::Clipboard => self.atoms.CLIPBOARD,
			LinuxClipboardKind::Primary => self.atoms.PRIMARY,
			LinuxClipboardKind::Secondary => self.atoms.SECONDARY,
		}
	}

	fn selection_of(&self, selection: LinuxClipboardKind) -> &Selection {
		match selection {
			LinuxClipboardKind::Clipboard => &self.clipboard,
			LinuxClipboardKind::Primary => &self.primary,
			LinuxClipboardKind::Secondary => &self.secondary,
		}
	}

	fn kind_of(&self, atom: Atom) -> Option<LinuxClipboardKind> {
		match atom {
			a if a == self.atoms.CLIPBOARD => Some(LinuxClipboardKind::Clipboard),
			a if a == self.atoms.PRIMARY => Some(LinuxClipboardKind::Primary),
			a if a == self.atoms.SECONDARY => Some(LinuxClipboardKind::Secondary),
			_ => None,
		}
	}

	fn is_owner(&self, selection: LinuxClipboardKind) -> Result<bool> {
		Ok(self.owner(selection)? == self.server.win_id)
	}

	fn owner(&self, selection: LinuxClipboardKind) -> Result<Window> {
		let reply = self
			.server
			.conn
			.get_selection_owner(self.atom_of(selection))
			.map_err(|e| into_unknown("failed to get selection owner", e))?
			.reply()
			.map_err(|e| into_unknown("failed to reply if is owner", e))?;
		Ok(reply.owner)
	}

	fn atom_name(&self, atom: x11rb::protocol::xproto::Atom) -> Result<String> {
		String::from_utf8(
			self.server
				.conn
				.get_atom_name(atom)
				.map_err(|e| into_unknown("failed to get atom name", e))?
				.reply()
				.map_err(|e| into_unknown("failed to reply atom name", e))?
				.name,
		)
		.map_err(|e| into_unknown("failed to convert atom name to utf8", e))
	}
	fn atom_name_dbg(&self, atom: x11rb::protocol::xproto::Atom) -> &'static str {
		ATOM_NAME_CACHE.with(|cache| {
			let mut cache = cache.borrow_mut();
			match cache.entry(atom) {
				Entry::Occupied(entry) => *entry.get(),
				Entry::Vacant(entry) => {
					let s = self
						.atom_name(atom)
						.map(|s| Box::leak(s.into_boxed_str()) as &str)
						.unwrap_or("FAILED-TO-GET-THE-ATOM-NAME");
					entry.insert(s);
					s
				}
			}
		})
	}

	/// Answers a program that asks for our clipboard. Returns whether it has everything now, which it
	/// has not if the rest follows in parts.
	fn handle_selection_request(
		&self,
		event: SelectionRequestEvent,
		transfers: &mut Transfers,
	) -> Result<bool> {
		let selection = match self.kind_of(event.selection) {
			Some(kind) => kind,
			None => {
				warn!("Received a selection request to a selection other than the CLIPBOARD, PRIMARY or SECONDARY. This is unexpected.");
				return Ok(false);
			}
		};

		let answer = self.write_answer(selection, &event, transfers);
		if let Err(error) = &answer {
			error!("Could not hand over {}: {error}", self.atom_name_dbg(event.target));
		}
		// on failure we notify the requester of it
		let property = match answer {
			Ok(Answer::Whole | Answer::InParts) => event.property,
			Ok(Answer::Refusal) | Err(_) => AtomEnum::NONE.into(),
		};
		// tell the requestor that we finished sending data
		self.server
			.conn
			.send_event(
				false,
				event.requestor,
				EventMask::NO_EVENT,
				SelectionNotifyEvent {
					response_type: SELECTION_NOTIFY_EVENT,
					sequence: event.sequence,
					time: event.time,
					requestor: event.requestor,
					selection: event.selection,
					target: event.target,
					property,
				},
			)
			.map_err(|e| into_unknown("failed to send event", e))?;

		self.server.conn.flush().map_err(|e| into_unknown("failed to send flush", e))?;
		Ok(!matches!(answer, Ok(Answer::InParts)))
	}

	/// Writes what was asked for to the property of the requestor.
	fn write_answer(
		&self,
		selection: LinuxClipboardKind,
		event: &SelectionRequestEvent,
		transfers: &mut Transfers,
	) -> Result<Answer> {
		// Without a clip we lost the ownership since the other side requested it.
		let clip = self.selection_of(selection).data.read().clone();
		// we are asked for a list of supported conversion targets
		if event.target == self.atoms.TARGETS {
			trace!("Handling TARGETS, dst property is {}", self.atom_name_dbg(event.property));
			let mut targets = Vec::with_capacity(10);
			targets.push(self.atoms.TARGETS);
			targets.push(self.atoms.SAVE_TARGETS);
			for data in clip.iter().flat_map(|clip| clip.iter()) {
				targets.push(data.format);
				if data.format == self.atoms.UTF8_STRING {
					// When we are storing a UTF8 string,
					// add all equivalent formats to the supported targets
					targets.push(self.atoms.UTF8_MIME_0);
					targets.push(self.atoms.UTF8_MIME_1);
				}
			}
			self.server
				.conn
				.change_property32(
					PropMode::REPLACE,
					event.requestor,
					event.property,
					// TODO: change to `AtomEnum::ATOM`
					self.atoms.ATOM,
					&targets,
				)
				.map_err(|e| into_unknown("failed to change property32", e))?;
			return Ok(Answer::Whole);
		}

		trace!("Handling request for (probably) the clipboard contents.");
		let Some(clip) = clip else { return Ok(Answer::Refusal) };
		let Some(index) = clip.iter().position(|data| data.format == event.target) else {
			return Ok(Answer::Refusal);
		};
		let bytes = &clip[index].bytes;
		if bytes.len() <= self.max_property_bytes {
			self.server
				.conn
				.change_property8(
					PropMode::REPLACE,
					event.requestor,
					event.property,
					event.target,
					bytes,
				)
				.map_err(|e| into_unknown("failed to change property8", e))?;
			return Ok(Answer::Whole);
		}

		// The requestor deletes the property when it wants the next part, which we have to see.
		self.watch(event.requestor, EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY)?;
		let announced = [u32::try_from(bytes.len()).unwrap_or(u32::MAX)];
		self.server
			.conn
			.change_property32(
				PropMode::REPLACE,
				event.requestor,
				event.property,
				self.atoms.INCR,
				&announced,
			)
			.map_err(|e| into_unknown("failed to announce a transfer", e))?;
		transfers.start(event.requestor, event.property, Item { clip, index }, Instant::now());
		Ok(Answer::InParts)
	}

	/// Selects the events of another program's window.
	fn watch(&self, window: Window, events: EventMask) -> Result<()> {
		if window == self.server.win_id {
			return Ok(());
		}
		self.server
			.conn
			.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(events))
			.map_err(|e| into_unknown("failed to select events", e))?;
		Ok(())
	}

	/// Writes the next part if the requestor of a transfer has read the one before. Returns whether
	/// that was the last one.
	fn continue_transfer(
		&self,
		event: PropertyNotifyEvent,
		transfers: &mut Transfers,
	) -> Result<bool> {
		if event.state != Property::DELETE {
			return Ok(false);
		}
		let Some(part) = transfers.next(event.window, event.atom, Instant::now()) else {
			return Ok(false);
		};
		let is_last = part.range.is_empty();
		let data = part.item.data();
		self.server
			.conn
			.change_property8(
				PropMode::REPLACE,
				event.window,
				event.atom,
				data.format,
				&data.bytes[part.range],
			)
			.map_err(|e| into_unknown("failed to write a part", e))?;
		if is_last && !transfers.serves(event.window) {
			self.watch(event.window, EventMask::NO_EVENT)?;
		}
		self.server.conn.flush().map_err(|e| into_unknown("failed to flush conn", e))?;
		Ok(is_last)
	}

	/// The next event. Returns `None` after a moment without one, but only while a transfer runs.
	fn next_event(&self, transfers: &mut Transfers) -> Result<Option<Event>> {
		if transfers.is_empty() {
			let event = self.server.conn.wait_for_event();
			return event.map(Some).map_err(|e| into_unknown("failed to wait for event", e));
		}
		for window in transfers.expire(Instant::now()) {
			warn!("A program stopped reading our clipboard before its end");
			if !transfers.serves(window) {
				self.watch(window, EventMask::NO_EVENT)?;
				self.server.conn.flush().map_err(|e| into_unknown("failed to flush conn", e))?;
			}
		}
		let event =
			self.server.conn.poll_for_event().map_err(|e| into_unknown("failed to poll", e))?;
		if event.is_none() {
			std::thread::sleep(Duration::from_millis(1));
		}
		Ok(event)
	}

	fn ask_clipboard_manager_to_request_our_data(&self) -> Result<()> {
		if self.server.win_id == 0 {
			// This shouldn't really ever happen but let's just check.
			error!("The server's window id was 0. This is unexpected");
			return Ok(());
		}

		if !self.is_owner(LinuxClipboardKind::Clipboard)? {
			// We are not owning the clipboard, nothing to do.
			return Ok(());
		}
		if self.selection_of(LinuxClipboardKind::Clipboard).data.read().is_none() {
			// If we don't have any data, there's nothing to do.
			return Ok(());
		}

		// It's important that we lock the state before sending the request
		// because we don't want the request server thread to lock the state
		// after the request but before we can lock it here.
		let mut handover_state = self.handover_state.lock();

		trace!("Sending the data to the clipboard manager");
		self.server
			.conn
			.convert_selection(
				self.server.win_id,
				self.atoms.CLIPBOARD_MANAGER,
				self.atoms.SAVE_TARGETS,
				self.atoms.ARBOARD_CLIPBOARD,
				Time::CURRENT_TIME,
			)
			.map_err(|e| into_unknown("failed to convert selection", e))?;
		self.server.conn.flush().map_err(|e| into_unknown("failed to flush conn", e))?;

		*handover_state = ManagerHandoverState::InProgress;
		let max_handover_duration = Duration::from_millis(100);

		// Note that we are using a parking_lot condvar here, which doesn't wake up
		// spuriously
		let result = self.handover_cv.wait_for(&mut handover_state, max_handover_duration);

		if *handover_state == ManagerHandoverState::Finished {
			return Ok(());
		}
		if result.timed_out() {
			warn!("Could not hand the clipboard contents over to the clipboard manager. The request timed out.");
			return Ok(());
		}

		Err(Error::Unknown {
			description: "The handover was not finished and the condvar didn't time out, yet the condvar wait ended. This should be unreachable.".into()
		})
	}
}

fn serve_requests(context: Arc<Inner>) -> Result<(), Box<dyn std::error::Error>> {
	fn handover_finished(clip: &Arc<Inner>, mut handover_state: MutexGuard<ManagerHandoverState>) {
		log::trace!("Finishing clipboard manager handover.");
		*handover_state = ManagerHandoverState::Finished;

		// Not sure if unlocking the mutex is necessary here but better safe than sorry.
		drop(handover_state);

		clip.handover_cv.notify_all();
	}

	trace!("Started serve requests thread.");

	let _guard = ScopeGuard::new(|| {
		context.serve_stopped.store(true, Ordering::Relaxed);
	});

	let mut written = false;
	let mut notified = false;
	let mut transfers = Transfers::new(context.max_property_bytes);

	loop {
		let Some(event) = context.next_event(&mut transfers)? else { continue };
		// Whether a program has now read one of our items to its end.
		let mut delivered = false;
		match event {
			Event::DestroyNotify(event) if event.window != context.server.win_id => {
				transfers.forget(event.window);
			}
			Event::DestroyNotify(_) => {
				// This window is being destroyed.
				trace!("Clipboard server window is being destroyed x_x");
				return Ok(());
			}
			Event::SelectionClear(event) => {
				// TODO: check if this works
				// Someone else has new content in the clipboard, so it is
				// notifying us that we should delete our data now.
				trace!("Somebody else owns the clipboard now");

				if let Some(selection) = context.kind_of(event.selection) {
					let selection = context.selection_of(selection);
					let mut data_guard = selection.data.write();
					*data_guard = None;

					// It is important that this mutex is locked at the time of calling
					// `notify_all` to prevent notifications getting lost in case the sleeping
					// thread has unlocked its `data_guard` and is just about to sleep.
					// It is also important that the RwLock is kept write-locked for the same
					// reason.
					let _guard = selection.mutex.lock();
					selection.data_changed.notify_all();
				}
			}
			Event::SelectionRequest(event) => {
				trace!(
					"SelectionRequest - selection is: {}, target is {}",
					context.atom_name_dbg(event.selection),
					context.atom_name_dbg(event.target),
				);
				// Someone is requesting the clipboard content from us. Nothing that goes wrong with one
				// program may end this thread, or nobody could paste any more. If the connection is
				// gone, waiting for the next event says so.
				let is_content = event.target != context.atoms.TARGETS;
				match context.handle_selection_request(event, &mut transfers) {
					// Not just a response to what TARGETS we have.
					Ok(whole) => delivered = whole && is_content,
					Err(error) => error!("Could not answer a selection request: {error}"),
				}
			}
			Event::PropertyNotify(event) => {
				match context.continue_transfer(event, &mut transfers) {
					Ok(is_last) => delivered = is_last,
					Err(error) => error!("Could not go on with a transfer: {error}"),
				}
			}
			Event::SelectionNotify(event) => {
				// We've requested the clipboard content and this is the answer.
				// Considering that this thread is not responsible for reading
				// clipboard contents, this must come from the clipboard manager
				// signaling that the data was handed over successfully.
				if event.selection != context.atoms.CLIPBOARD_MANAGER {
					error!("Received a `SelectionNotify` from a selection other than the CLIPBOARD_MANAGER. This is unexpected in this thread.");
					continue;
				}
				let handover_state = context.handover_state.lock();
				if *handover_state == ManagerHandoverState::InProgress {
					// Note that some clipboard managers send a selection notify
					// before even sending a request for the actual contents.
					// (That's why we use the "notified" & "written" flags)
					trace!("The clipboard manager indicated that it's done requesting the contents from us.");
					notified = true;

					// One would think that we could also finish if the property
					// here is set 0, because that indicates failure. However
					// this is not the case; for example on KDE plasma 5.18, we
					// immediately get a SelectionNotify with property set to 0,
					// but following that, we also get a valid SelectionRequest
					// from the clipboard manager.
					if written {
						handover_finished(&context, handover_state);
					}
				}
			}
			_event => {
				// May be useful for debugging but nothing else really.
				// trace!("Received unwanted event: {:?}", event);
			}
		}

		// if we are in the progress of saving to the clipboard manager
		// make sure we save that we have finished writing
		if delivered {
			let handover_state = context.handover_state.lock();
			if *handover_state == ManagerHandoverState::InProgress {
				trace!("The contents were written to the clipboard manager.");
				written = true;
				// if we have written and notified, make sure to notify that we are done
				if notified {
					handover_finished(&context, handover_state);
				}
			}
		}
	}
}

pub(crate) struct Clipboard {
	inner: Arc<Inner>,
}

impl Clipboard {
	pub(crate) fn new() -> Result<Self> {
		let mut global_cb = CLIPBOARD.lock();
		if let Some(global_cb) = &*global_cb {
			return Ok(Self { inner: Arc::clone(&global_cb.inner) });
		}
		// At this point we know that the clipboard does not exist.
		let ctx = Arc::new(Inner::new()?);
		let join_handle;
		{
			let ctx = Arc::clone(&ctx);
			join_handle = std::thread::spawn(move || {
				if let Err(error) = serve_requests(ctx) {
					error!("Worker thread errored with: {}", error);
				}
			});
		}
		*global_cb = Some(GlobalClipboard { inner: Arc::clone(&ctx), server_handle: join_handle });
		Ok(Self { inner: ctx })
	}

	pub(crate) fn note_on_window(&self, name: &str, data: &[u8]) -> Result<()> {
		let XContext { conn, win_id } = &self.inner.server;
		let name = conn
			.intern_atom(false, name.as_bytes())
			.map_err(|e| into_unknown("failed to ask for the atom of a note", e))?
			.reply()
			.map_err(|e| into_unknown("failed to get the atom of a note", e))?
			.atom;
		conn.change_property8(PropMode::REPLACE, *win_id, name, AtomEnum::STRING, data)
			.map_err(|e| into_unknown("failed to write a note", e))?
			.check()
			.map_err(|e| into_unknown("a note was refused", e))
	}

	/// Whether the X server names us as the owner. If it does not answer, nobody can say.
	pub(crate) fn is_set_by_us(&self) -> bool {
		self.inner.is_owner(LinuxClipboardKind::Clipboard).unwrap_or(false)
	}

	pub(crate) fn get_text(&self, source: Source<'_>, room: Room) -> Result<String> {
		let formats = [
			self.inner.atoms.UTF8_STRING,
			self.inner.atoms.UTF8_MIME_0,
			self.inner.atoms.UTF8_MIME_1,
			self.inner.atoms.STRING,
			self.inner.atoms.TEXT,
			self.inner.atoms.TEXT_MIME_UNKNOWN,
		];
		let result = self.inner.read(&formats, source, room)?;
		if result.format == self.inner.atoms.STRING {
			item::latin1(&result.bytes, room.bytes)
		} else {
			String::from_utf8(result.bytes)
				.map_err(|e| into_unknown("failed to convert from utf8", e))
		}
	}

	pub(crate) fn set_text(
		&self,
		message: Cow<'_, str>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.text_to_clip_data(message)];
		self.inner.write(data, selection, wait)
	}

	fn text_to_clip_data(&self, text: Cow<'_, str>) -> ClipboardDataX11 {
		ClipboardDataX11 {
			bytes: text.into_owned().into_bytes(),
			format: self.inner.atoms.UTF8_STRING,
		}
	}

	pub(crate) fn get_rtf(&self, source: Source<'_>, room: Room) -> Result<String> {
		let formats = [self.inner.atoms.RTF];
		let result = self.inner.read(&formats, source, room)?;
		String::from_utf8(result.bytes).map_err(|e| into_unknown("failed to convert from utf8", e))
	}

	pub(crate) fn set_rtf(
		&self,
		message: Cow<'_, str>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.rtf_to_clip_data(message)];
		self.inner.write(data, selection, wait)
	}

	fn rtf_to_clip_data(&self, text: Cow<'_, str>) -> ClipboardDataX11 {
		ClipboardDataX11 { bytes: text.into_owned().into_bytes(), format: self.inner.atoms.RTF }
	}

	pub(crate) fn get_html(&self, source: Source<'_>, room: Room) -> Result<String> {
		let formats = [self.inner.atoms.HTML];
		let result = self.inner.read(&formats, source, room)?;
		String::from_utf8(result.bytes).map_err(|e| into_unknown("failed to convert from utf8", e))
	}

	pub(crate) fn set_html(
		&self,
		html: Cow<'_, str>,
		alt: Option<Cow<'_, str>>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let mut data = vec![];
		if let Some(alt_text) = alt {
			data.push(self.text_to_clip_data(alt_text));
		}
		data.push(self.html_to_clip_data(html));
		self.inner.write(data, selection, wait)
	}

	fn html_to_clip_data(&self, html: Cow<'_, str>) -> ClipboardDataX11 {
		ClipboardDataX11 { bytes: html.into_owned().into_bytes(), format: self.inner.atoms.HTML }
	}

	pub(crate) fn get_image(
		&self,
		source: Source<'_>,
		room: Room,
	) -> Result<ImageData<'static>> {
		match self.get_image_svg(source, room) {
			Err(Error::ContentNotAvailable) => {
				self.get_png(source, room).map(|bytes| ImageData::png(bytes.into()))
			}
			result => result,
		}
	}

	fn get_png(&self, source: Source<'_>, room: Room) -> Result<Vec<u8>> {
		self.inner.read(&[self.inner.atoms.PNG_MIME], source, room).map(|data| data.bytes)
	}

	pub(crate) fn get_image_svg(
		&self,
		source: Source<'_>,
		room: Room,
	) -> Result<ImageData<'static>> {
		let formats = [self.inner.atoms.SVG_MIME];
		let bytes = self.inner.read(&formats, source, room)?.bytes;
		String::from_utf8(bytes)
			.map(ImageData::Svg)
			.map_err(|e| into_unknown("failed to convert from utf8", e))
	}

	pub(crate) fn set_image(
		&self,
		image: ImageData,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		match image {
			ImageData::Rgba(data) => self.set_image_rgba(data, selection, wait),
			ImageData::Png(png) => self.set_image_png(png.to_vec(), selection, wait),
			ImageData::Svg(svg) => self.set_image_svg(svg, selection, wait),
		}
	}

	pub(crate) fn set_image_rgba(
		&self,
		image: ImageRgba,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.rgba_to_clip_data(image)?];
		self.inner.write(data, selection, wait)
	}

	fn rgba_to_clip_data(&self, image: ImageRgba) -> Result<ClipboardDataX11> {
		let encoded = encode_as_png(&image)?;
		Ok(ClipboardDataX11 { bytes: encoded, format: self.inner.atoms.PNG_MIME })
	}

	pub(crate) fn set_image_png(
		&self,
		png: Vec<u8>,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.png_to_clip_data(png)];
		self.inner.write(data, selection, wait)
	}

	fn png_to_clip_data(&self, png: Vec<u8>) -> ClipboardDataX11 {
		ClipboardDataX11 { bytes: png, format: self.inner.atoms.PNG_MIME }
	}

	pub(crate) fn set_image_svg(
		&self,
		svg: String,
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.svg_to_clip_data(svg)];
		self.inner.write(data, selection, wait.clone())
	}

	fn svg_to_clip_data(&self, svg: String) -> ClipboardDataX11 {
		ClipboardDataX11 { bytes: svg.into_bytes(), format: self.inner.atoms.SVG_MIME }
	}

	pub(crate) fn get_file_urls(
		&self,
		source: Source<'_>,
		room: Room,
	) -> Result<Vec<String>, Error> {
		let formats = [
			self.inner.atoms.URL_LIST,
			self.inner.atoms.X_SPECIAL_GNOME_COPIED_FILES,
			self.inner.atoms.X_SPECIAL_NAUTILUS_CLIPBOARD,
		];
		let result = self.inner.read(&formats, source, room)?;
		super::url::parse_plain_uri_list(result.bytes, room.bytes)
	}

	fn file_urls_to_clip_data(&self, urls: &[String]) -> Vec<ClipboardDataX11> {
		let urls: Vec<String> = urls.iter().map(|s| super::url::encode_path_to_uri(s)).collect();
		let urls = urls.join("\n");
		let text_uri_list_data = urls.as_bytes().to_vec();
		let gnome_copied_files_data = ["copy\n".as_bytes(), urls.as_bytes()].concat();
		vec![
			ClipboardDataX11 { bytes: text_uri_list_data, format: self.inner.atoms.URL_LIST },
			ClipboardDataX11 {
				bytes: gnome_copied_files_data.clone(),
				format: self.inner.atoms.X_SPECIAL_GNOME_COPIED_FILES,
			},
			ClipboardDataX11 {
				bytes: gnome_copied_files_data.clone(),
				format: self.inner.atoms.X_SPECIAL_NAUTILUS_CLIPBOARD,
			},
		]
	}

	pub(crate) fn get_special(
		&self,
		format_name: &str,
		source: Source<'_>,
		room: Room,
	) -> Result<Vec<u8>, Error> {
		let formats = [self.special_atom(format_name)?];
		self.inner.read(&formats, source, room).map(|data| data.bytes)
	}

	fn special_atom(&self, format_name: &str) -> Result<Atom> {
		let reply = self
			.inner
			.server
			.conn
			.intern_atom(false, format_name.as_bytes())
			.map_err(|e| into_unknown("failed to get atom identifier", e))?
			.reply()
			.map_err(|e| into_unknown("failed to reply", e))?;
		Ok(reply.atom)
	}

	pub(crate) fn set_special(
		&self,
		format_name: &str,
		data: &[u8],
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<()> {
		let data = vec![self.special_to_clip_data(format_name, data)?];
		self.inner.write(data, selection, wait)
	}

	fn special_to_clip_data(&self, format_name: &str, data: &[u8]) -> Result<ClipboardDataX11> {
		Ok(ClipboardDataX11 { bytes: data.to_vec(), format: self.special_atom(format_name)? })
	}

	pub(crate) fn get_formats(
		&self,
		room: Room,
		mark: Option<Mark>,
		formats: &[ClipboardFormat],
		selection: LinuxClipboardKind,
	) -> Result<Option<Vec<ClipboardData>>, Error> {
		let owner = self.inner.owner(selection)?;
		let offered = self.inner.offered(selection, room.patient())?;
		let source = Source { selection, offered: offered.as_deref() };
		let asked = match (mark, &offered) {
			(Some(mark), Some(list)) if !list.contains(&self.special_atom(mark.name)?) => None,
			(mark, _) => mark,
		};
		let mut png = Png::default();
		let items = item::read_formats(room, asked, formats, |format, room| match format {
			ClipboardFormat::Text => self.get_text(source, room).map(ClipboardData::Text),
			ClipboardFormat::Rtf => self.get_rtf(source, room).map(ClipboardData::Rtf),
			ClipboardFormat::Html => self.get_html(source, room).map(ClipboardData::Html),
			ClipboardFormat::ImageRgba => {
				let bytes = png.read(room, |room| self.get_png(source, room))?;
				let image = crate::pixels::from_png(bytes, room)?;
				Ok(ClipboardData::Image(ImageData::Rgba(image)))
			}
			ClipboardFormat::ImagePng => {
				let bytes = png.read(room, |room| self.get_png(source, room))?;
				let mut copy = Vec::new();
				item::append(&mut copy, bytes, room.bytes)?;
				Ok(ClipboardData::Image(ImageData::png(copy.into())))
			}
			ClipboardFormat::ImageSvg => self.get_image_svg(source, room).map(ClipboardData::Image),
			ClipboardFormat::FileUrl => {
				self.get_file_urls(source, room).map(ClipboardData::FileUrl)
			}
			ClipboardFormat::Special(name) => self
				.get_special(name, source, room)
				.map(|data| ClipboardData::Special((name.to_string(), data))),
		})?;
		if mark.is_some() && items.is_some() && self.inner.owner(selection)? != owner {
			return Err(item::changed());
		}
		Ok(items)
	}

	pub(crate) fn set_formats(
		&self,
		data: &[ClipboardData],
		selection: LinuxClipboardKind,
		wait: WaitConfig,
	) -> Result<(), Error> {
		let mut vec_data_x11 = Vec::new();
		for d in data {
			match d {
				ClipboardData::Text(text) => vec_data_x11.push(self.text_to_clip_data(text.into())),
				ClipboardData::Rtf(rtf) => vec_data_x11.push(self.rtf_to_clip_data(rtf.into())),
				ClipboardData::Html(html) => vec_data_x11.push(self.html_to_clip_data(html.into())),
				ClipboardData::Image(image) => match image {
					ImageData::Rgba(data) => {
						vec_data_x11.push(self.rgba_to_clip_data(data.clone())?)
					}
					ImageData::Png(png) => vec_data_x11.push(self.png_to_clip_data(png.to_vec())),
					ImageData::Svg(svg) => vec_data_x11.push(self.svg_to_clip_data(svg.clone())),
				},
				ClipboardData::FileUrl(urls) => {
					vec_data_x11.extend(self.file_urls_to_clip_data(&urls));
				}
				ClipboardData::Special((format_name, data)) => {
					vec_data_x11.push(self.special_to_clip_data(format_name, data)?)
				}
				_ => {}
			}
		}
		self.inner.write(vec_data_x11, selection, wait)
	}
}

impl Drop for Clipboard {
	fn drop(&mut self) {
		// There are always at least 3 owners:
		// the global, the server thread, and one `Clipboard::inner`
		const MIN_OWNERS: usize = 3;

		// We start with locking the global guard to prevent race
		// conditions below.
		let mut global_cb = CLIPBOARD.lock();
		if Arc::strong_count(&self.inner) == MIN_OWNERS {
			// If the are the only owners of the clipboard are ourselves and
			// the global object, then we should destroy the global object,
			// and send the data to the clipboard manager

			if let Err(e) = self.inner.ask_clipboard_manager_to_request_our_data() {
				error!("Could not hand the clipboard data over to the clipboard manager: {}", e);
			}
			let global_cb = global_cb.take();
			if let Err(e) = self.inner.server.conn.destroy_window(self.inner.server.win_id) {
				error!("Failed to destroy the clipboard window. Error: {}", e);
				return;
			}
			if let Err(e) = self.inner.server.conn.flush() {
				error!("Failed to flush the clipboard window. Error: {}", e);
				return;
			}
			if let Some(global_cb) = global_cb {
				if let Err(e) = global_cb.server_handle.join() {
					// Let's try extracting the error message
					let message;
					if let Some(msg) = e.downcast_ref::<&'static str>() {
						message = Some((*msg).to_string());
					} else if let Some(msg) = e.downcast_ref::<String>() {
						message = Some(msg.clone());
					} else {
						message = None;
					}
					if let Some(message) = message {
						error!(
							"The clipboard server thread panicked. Panic message: '{}'",
							message,
						);
					} else {
						error!("The clipboard server thread panicked.");
					}
				}
			}
		}
	}
}
