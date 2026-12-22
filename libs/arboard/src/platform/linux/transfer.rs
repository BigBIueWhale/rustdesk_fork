// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Receives a selection from the X11 client that owns it (ICCCM, sections 2.2 and 2.7.2).
//!
//! The owner can be any program on the display. It chooses how much it writes and when, so both the
//! bytes that arrive and the time that passes are counted here. The X server itself is trusted.

use super::into_unknown;
use crate::{
	common::Error,
	item::{self, Room},
};
use std::time::{Duration, Instant};
use x11rb::{
	protocol::xproto::{Atom, GetPropertyReply},
	NONE,
};

/// How long the owner may take to answer. It can need seconds to produce an image.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(4);

/// How long the owner may pause between two parts of a transfer.
const PAUSE_TIMEOUT: Duration = Duration::from_secs(1);

/// How much of a property is requested at once, in the protocol's units of four bytes. A property
/// can be far larger than the limit, and the X11 library allocates whatever the server returns.
const REQUEST_LONGS: u32 = 256 * 1024;

pub(super) enum Event {
	/// The owner has written the selection, or its announcement, to the property.
	Answered,
	/// The owner does not have the selection in the requested format.
	Refused,
	/// The property has a new value.
	Written,
	Other,
}

/// The connection to the X server, reduced to what a transfer needs.
pub(super) trait Link {
	fn now(&self) -> Instant;

	/// The next event. Returns `None` after a moment without one.
	fn event(&mut self) -> Result<Option<Event>, Error>;

	/// `GetProperty` for the property of the transfer, with `delete` set.
	fn get_property(
		&mut self,
		expected_type: Atom,
		long_offset: u32,
		long_length: u32,
	) -> Result<GetPropertyReply, Error>;
}

enum Part {
	/// This many bytes were in the property.
	Data(usize),
	/// The owner announces a transfer in parts.
	Announcement,
	/// There is no property.
	Absent,
}

/// Receives the answer to one `ConvertSelection` request.
pub(super) fn receive(
	link: &mut impl Link,
	target: Atom,
	incr: Atom,
	room: Room,
) -> Result<Vec<u8>, Error> {
	let mut data = Vec::new();
	let mut in_parts = false;
	let mut wait_until = room.deadline.min(link.now() + ANSWER_TIMEOUT);
	while link.now() < wait_until {
		match (link.event()?, in_parts) {
			(Some(Event::Refused), false) => return Err(Error::ContentNotAvailable),
			(Some(Event::Answered), false) => {
				match read_property(link, target, incr, in_parts, &mut data, room)? {
					Part::Data(_) => return Ok(finish(data)),
					Part::Announcement => {
						in_parts = true;
						wait_until = room.deadline.min(wait_until.max(link.now() + PAUSE_TIMEOUT));
					}
					Part::Absent => return Err(Error::ContentNotAvailable),
				}
			}
			(Some(Event::Written), true) => {
				match read_property(link, target, incr, in_parts, &mut data, room)? {
					// An empty part ends the transfer.
					Part::Data(0) => return Ok(finish(data)),
					Part::Data(_) => wait_until = room.deadline.min(link.now() + PAUSE_TIMEOUT),
					Part::Announcement => return Err(Error::ConversionFailure),
					// The event was for a part that has been read already.
					Part::Absent => {}
				}
			}
			_ => {}
		}
	}
	if in_parts {
		return Err(stopped());
	}
	log::info!("Time-out hit while reading the clipboard.");
	Err(Error::ContentNotAvailable)
}

/// Appends the value of the property to `data`. The server deletes it with the reply that reaches its
/// end, which tells the owner that it may write the next part.
fn read_property(
	link: &mut impl Link,
	target: Atom,
	incr: Atom,
	in_parts: bool,
	data: &mut Vec<u8>,
	room: Room,
) -> Result<Part, Error> {
	let start = data.len();
	loop {
		if link.now() >= room.deadline {
			return Err(stopped());
		}
		let received = data.len() - start;
		let reply = link.get_property(target, (received / 4) as u32, REQUEST_LONGS)?;
		let remaining = reply.bytes_after as usize;
		if reply.type_ == NONE && received == 0 {
			return Ok(Part::Absent);
		}
		if reply.type_ == incr && received == 0 && !in_parts {
			// The type did not match, so nothing was deleted. The value is a lower bound of the size.
			let reply = link.get_property(incr, 0, 1)?;
			let announced = reply.value32().and_then(|mut values| values.next()).unwrap_or(0);
			if announced as usize > room.bytes {
				return Err(item::too_large(announced as usize));
			}
			return Ok(Part::Announcement);
		}
		// Some owners do not set the type of the empty part that ends the transfer.
		if reply.type_ != target && !(in_parts && received == 0 && remaining == 0) {
			return Err(into_unknown("incorrect type received from clipboard", reply.type_));
		}
		// `remaining` refuses a large property before more of it is requested.
		let total = data.len().saturating_add(reply.value.len()).saturating_add(remaining);
		if total > room.bytes {
			return Err(item::too_large(total));
		}
		item::append(data, &reply.value, room.bytes)?;
		if remaining == 0 {
			return Ok(Part::Data(data.len() - start));
		}
		if reply.value.len() != REQUEST_LONGS as usize * 4 {
			return Err(Error::ConversionFailure);
		}
	}
}

fn finish(mut data: Vec<u8>) -> Vec<u8> {
	data.shrink_to_fit();
	data
}

fn stopped() -> Error {
	Error::Unknown { description: "the clipboard owner did not finish the transfer".to_owned() }
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::collections::VecDeque;

	const TARGET: Atom = 100;
	const INCR: Atom = 101;
	const OTHER: Atom = 102;
	const MIB: usize = 1024 * 1024;

	/// What an owner does when it gets a turn.
	enum Step {
		Refuse,
		/// Writes the property and sends `SelectionNotify`.
		Answer(Atom, Vec<u8>),
		/// Writes the property, for which the server sends this many `PropertyNotify` events.
		Write(Atom, Vec<u8>, usize),
		Wait(Duration),
	}

	/// An X server with one property, whose `GetProperty` follows the protocol, and an owner that
	/// gets a turn whenever no event is waiting. The turn's argument says whether the property is
	/// deleted. Time passes only here.
	struct Server<F> {
		started: Instant,
		now: Instant,
		property: Option<(Atom, Vec<u8>)>,
		events: VecDeque<Event>,
		owner: F,
		returned: usize,
	}

	impl<F: FnMut(bool) -> Option<Step>> Server<F> {
		fn new(owner: F) -> Self {
			let now = Instant::now();
			Self { started: now, now, property: None, events: VecDeque::new(), owner, returned: 0 }
		}

		fn receive(&mut self, bytes: usize) -> Result<Vec<u8>, Error> {
			let room = Room { bytes, deadline: self.started + Duration::from_secs(10) };
			receive(self, TARGET, INCR, room)
		}

		fn elapsed(&self) -> Duration {
			self.now - self.started
		}
	}

	impl<F: FnMut(bool) -> Option<Step>> Link for Server<F> {
		fn now(&self) -> Instant {
			self.now
		}

		fn event(&mut self) -> Result<Option<Event>, Error> {
			if let Some(event) = self.events.pop_front() {
				return Ok(Some(event));
			}
			self.now += Duration::from_millis(1);
			match (self.owner)(self.property.is_none()) {
				Some(Step::Refuse) => self.events.push_back(Event::Refused),
				Some(Step::Answer(kind, value)) => {
					self.property = Some((kind, value));
					self.events.extend([Event::Written, Event::Answered]);
				}
				Some(Step::Write(kind, value, events)) => {
					self.property = Some((kind, value));
					self.events.extend((0..events).map(|_| Event::Written));
				}
				Some(Step::Wait(duration)) => self.now += duration,
				None => {}
			}
			Ok(None)
		}

		fn get_property(
			&mut self,
			expected_type: Atom,
			long_offset: u32,
			long_length: u32,
		) -> Result<GetPropertyReply, Error> {
			let reply = |type_, bytes_after: usize, value: Vec<u8>| GetPropertyReply {
				format: 8,
				sequence: 0,
				length: 0,
				type_,
				bytes_after: bytes_after as u32,
				value_len: value.len() as u32,
				value,
			};
			let Some((kind, value)) = &self.property else {
				return Ok(reply(NONE, 0, Vec::new()));
			};
			if *kind != expected_type {
				return Ok(reply(*kind, value.len(), Vec::new()));
			}
			let start = long_offset as usize * 4;
			if start > value.len() {
				return Err(Error::Unknown { description: "BadValue".to_owned() });
			}
			let end = value.len().min(start + long_length as usize * 4);
			let mut reply = reply(*kind, value.len() - end, value[start..end].to_vec());
			if *kind == INCR {
				reply.format = 32;
				reply.value_len /= 4;
			}
			self.returned += end - start;
			if end == value.len() {
				self.property = None;
			}
			Ok(reply)
		}
	}

	fn pattern(len: usize) -> Vec<u8> {
		(0..len).map(|index| (index % 251) as u8).collect()
	}

	/// An owner that takes these steps, and writes only after the property has been deleted.
	fn script(steps: Vec<Step>) -> impl FnMut(bool) -> Option<Step> {
		let mut steps = steps.into_iter();
		move |deleted| if deleted { steps.next() } else { None }
	}

	fn announce(size: u32) -> Step {
		Step::Answer(INCR, size.to_ne_bytes().to_vec())
	}

	#[test]
	fn a_whole_selection_is_received_up_to_the_limit() {
		for len in [0, 1, 7, MIB - 1, MIB, MIB + 1, 5 * MIB / 2 + 3] {
			let mut server = Server::new(script(vec![Step::Answer(TARGET, pattern(len))]));
			let data = server.receive(len).unwrap();
			assert_eq!(data, pattern(len));
			assert_eq!(data.capacity(), len);
			assert!(server.property.is_none());
		}
		let mut server = Server::new(script(vec![Step::Answer(TARGET, pattern(5 * MIB))]));
		assert!(server.receive(5 * MIB - 1).is_err());
		assert!(server.returned <= MIB, "{}", server.returned);
	}

	#[test]
	fn a_selection_is_received_in_parts() {
		let sizes = [1, 3, 65_536, 5 * MIB / 2 + 1, 2];
		for (end, events) in [(TARGET, 1), (OTHER, 1), (TARGET, 3)] {
			let all = pattern(sizes.iter().sum());
			let mut steps = vec![announce(10)];
			let mut start = 0;
			for size in sizes {
				// More than one event for a part must not end the transfer early.
				steps.push(Step::Write(TARGET, all[start..start + size].to_vec(), events));
				steps.push(Step::Wait(Duration::from_millis(900)));
				start += size;
			}
			steps.push(Step::Write(end, Vec::new(), 1));
			assert_eq!(Server::new(script(steps)).receive(all.len()).unwrap(), all);
		}
	}

	#[test]
	fn parts_are_counted_whatever_was_announced() {
		let mut announced = false;
		let mut server = Server::new(|deleted| {
			let first = !std::mem::replace(&mut announced, true);
			match deleted {
				_ if first => Some(announce(1)),
				true => Some(Step::Write(TARGET, pattern(MIB / 4), 1)),
				false => None,
			}
		});
		assert!(server.receive(3 * MIB).is_err());
		// The part that exceeds the limit is seen before it is refused.
		assert!(server.returned <= 3 * MIB + MIB / 4 + 4, "{}", server.returned);

		// One part can be as large as a whole selection.
		let mut server =
			Server::new(script(vec![announce(1), Step::Write(TARGET, pattern(9 * MIB), 1)]));
		assert!(server.receive(3 * MIB).is_err());
		assert!(server.returned <= MIB + 4, "{}", server.returned);

		let mut server = Server::new(script(vec![announce(u32::MAX)]));
		assert!(server.receive(3 * MIB).is_err());
		assert!(server.elapsed() < Duration::from_millis(10));
	}

	#[test]
	fn an_owner_cannot_hold_the_reader() {
		// It never answers.
		let mut server = Server::new(|_| None);
		assert!(matches!(server.receive(MIB), Err(Error::ContentNotAvailable)));
		assert!(server.elapsed() <= ANSWER_TIMEOUT);

		// It stops half way. What has arrived is not taken for the whole.
		let part = || Step::Write(TARGET, pattern(1000), 1);
		let mut server = Server::new(script(vec![announce(2000), part()]));
		assert!(matches!(server.receive(MIB), Err(Error::Unknown { .. })));
		assert!(server.elapsed() <= PAUSE_TIMEOUT + Duration::from_millis(10));

		// It writes a byte just before each pause becomes too long.
		let mut turn = 0;
		let mut server = Server::new(|_| {
			turn += 1;
			Some(match turn {
				1 => announce(1),
				turn if turn % 2 == 0 => Step::Wait(Duration::from_millis(990)),
				_ => Step::Write(TARGET, vec![0], 1),
			})
		});
		assert!(matches!(server.receive(MIB), Err(Error::Unknown { .. })));
		assert!(server.elapsed() <= Duration::from_secs(11));

		// It keeps the reader busy with events.
		let mut server = Server::new(|_| Some(Step::Write(TARGET, vec![0], 1)));
		assert!(server.receive(MIB).is_err());
		assert!(server.elapsed() <= ANSWER_TIMEOUT);
	}

	#[test]
	fn other_answers_are_not_data() {
		let receive = |step| Server::new(script(vec![step])).receive(MIB);
		assert!(matches!(receive(Step::Refuse), Err(Error::ContentNotAvailable)));
		assert!(receive(Step::Answer(OTHER, pattern(8))).is_err());
		assert!(receive(Step::Answer(OTHER, Vec::new())).is_err());
		// A second announcement, and a part of another type.
		for (kind, value) in [(INCR, vec![0; 4]), (OTHER, pattern(8))] {
			let mut server =
				Server::new(script(vec![announce(8), Step::Write(kind, value, 1)]));
			assert!(server.receive(MIB).is_err());
			assert!(server.elapsed() < Duration::from_millis(100));
		}
	}
}
