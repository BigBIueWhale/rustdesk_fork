// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Hands our selection to other programs in parts (ICCCM, section 2.7.2), because the X server takes
//! no request above a limit.
//!
//! The requestor can be any program on the display. It asks for each part by deleting the one
//! before, whenever it likes, and may stop at any time.

use super::x11::ClipboardDataX11;
use std::{
	ops::Range,
	sync::Arc,
	time::{Duration, Instant},
};
use x11rb::protocol::xproto::{Atom, Window};

/// The largest part. Every part costs a round trip through the server.
const PART_BYTES: usize = 1024 * 1024;

/// How long a requestor may take for one part. It can be at the other end of a slow line.
const PAUSE_TIMEOUT: Duration = Duration::from_secs(30);

/// Programs that ask at the same time. A program that begins more loses its oldest one.
const MAX_TRANSFERS: usize = 32;

/// One item of a clip, which stays in memory until the transfer has ended.
#[derive(Clone)]
pub(super) struct Item {
	pub(super) clip: Arc<Vec<ClipboardDataX11>>,
	pub(super) index: usize,
}

impl Item {
	pub(super) fn data(&self) -> &ClipboardDataX11 {
		&self.clip[self.index]
	}
}

pub(super) struct Part {
	pub(super) item: Item,
	/// Empty in the part that ends the transfer.
	pub(super) range: Range<usize>,
}

struct Transfer {
	requestor: Window,
	property: Atom,
	item: Item,
	sent: usize,
	until: Instant,
}

pub(super) struct Transfers {
	running: Vec<Transfer>,
	part_bytes: usize,
}

impl Transfers {
	/// `max_property_bytes` is what one request can carry.
	pub(super) fn new(max_property_bytes: usize) -> Self {
		Self { running: Vec::new(), part_bytes: PART_BYTES.min(max_property_bytes) }
	}

	/// The requestor gets `item` through this property from now on.
	pub(super) fn start(&mut self, requestor: Window, property: Atom, item: Item, now: Instant) {
		self.running.retain(|it| (it.requestor, it.property) != (requestor, property));
		if self.running.len() == MAX_TRANSFERS {
			self.running.remove(0);
		}
		let until = now + PAUSE_TIMEOUT;
		self.running.push(Transfer { requestor, property, item, sent: 0, until });
	}

	/// The requestor has deleted the property, so the next part can be written.
	pub(super) fn next(&mut self, requestor: Window, property: Atom, now: Instant) -> Option<Part> {
		let index = self
			.running
			.iter()
			.position(|it| (it.requestor, it.property) == (requestor, property))?;
		let transfer = &mut self.running[index];
		let end = transfer.item.data().bytes.len().min(transfer.sent + self.part_bytes);
		let part = Part { item: transfer.item.clone(), range: transfer.sent..end };
		transfer.sent = end;
		transfer.until = now + PAUSE_TIMEOUT;
		if part.range.is_empty() {
			self.running.remove(index);
		}
		Some(part)
	}

	pub(super) fn is_empty(&self) -> bool {
		self.running.is_empty()
	}

	pub(super) fn serves(&self, requestor: Window) -> bool {
		self.running.iter().any(|it| it.requestor == requestor)
	}

	/// The requestor is gone.
	pub(super) fn forget(&mut self, requestor: Window) {
		self.running.retain(|it| it.requestor != requestor);
	}

	/// Ends the transfers that nobody goes on with, and returns their requestors.
	pub(super) fn expire(&mut self, now: Instant) -> Vec<Window> {
		let mut stopped = Vec::new();
		self.running.retain(|it| {
			let runs = it.until > now;
			if !runs {
				stopped.push(it.requestor);
			}
			runs
		});
		stopped
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{common::Error, item::Room, platform::linux::transfer};
	use std::collections::VecDeque;
	use x11rb::protocol::xproto::GetPropertyReply;

	const TEXT: Atom = 1;
	const INCR: Atom = 2;
	const PROPERTY: Atom = 3;
	const WINDOW: Window = 4;

	fn item(len: usize) -> Item {
		let bytes = (0..len).map(|index| (index % 251) as u8).collect();
		Item { clip: Arc::new(vec![ClipboardDataX11 { bytes, format: TEXT }]), index: 0 }
	}

	/// The property of a requestor that receives with the code that reads other programs' clips.
	struct Requestor {
		transfers: Transfers,
		value: Option<(Atom, Vec<u8>)>,
		events: VecDeque<transfer::Event>,
		parts: usize,
	}

	impl transfer::Link for Requestor {
		fn now(&self) -> Instant {
			Instant::now()
		}

		fn event(&mut self) -> Result<Option<transfer::Event>, Error> {
			Ok(self.events.pop_front())
		}

		fn get_property(
			&mut self,
			expected_type: Atom,
			long_offset: u32,
			long_length: u32,
		) -> Result<GetPropertyReply, Error> {
			let (type_, value) = self.value.clone().unwrap_or_default();
			let offset = long_offset as usize * 4;
			let matches = expected_type == 0 || expected_type == type_;
			let end = value.len().min(offset + long_length as usize * 4);
			let slice = if matches { value[offset..end].to_vec() } else { Vec::new() };
			let bytes_after = if matches { value.len() - end } else { value.len() };
			if self.value.is_some() && matches && bytes_after == 0 {
				self.value = None;
				if let Some(part) = self.transfers.next(WINDOW, PROPERTY, Instant::now()) {
					let data = part.item.data();
					self.value = Some((data.format, data.bytes[part.range].to_vec()));
					self.events.push_back(transfer::Event::Written);
					self.parts += 1;
				}
			}
			Ok(GetPropertyReply {
				format: if type_ == INCR { 32 } else { 8 },
				sequence: 0,
				length: 0,
				type_,
				bytes_after: bytes_after as u32,
				value_len: if type_ == INCR { slice.len() as u32 / 4 } else { slice.len() as u32 },
				value: slice,
			})
		}
	}

	#[test]
	fn a_requestor_gets_every_byte() {
		const PART: usize = 1000;
		for len in [1, PART - 1, PART, PART + 1, 5 * PART, 5 * PART + 3] {
			let item = item(len);
			let mut transfers = Transfers::new(PART);
			transfers.start(WINDOW, PROPERTY, item.clone(), Instant::now());
			let mut requestor = Requestor {
				transfers,
				value: Some((INCR, (len as u32).to_ne_bytes().to_vec())),
				events: [transfer::Event::Answered].into(),
				parts: 0,
			};
			let received = transfer::receive(&mut requestor, &[TEXT], INCR, Room::new()).unwrap();
			assert_eq!(received, item.data().bytes);
			// The last part is empty.
			assert_eq!(requestor.parts, len.div_ceil(PART) + 1);
			assert!(requestor.transfers.is_empty());
		}
	}

	#[test]
	fn a_requestor_that_stops_costs_nothing_for_long() {
		let item = item(100);
		let start = Instant::now();
		let mut transfers = Transfers::new(10);
		for window in 0..2 * MAX_TRANSFERS as u32 {
			transfers.start(window, PROPERTY, item.clone(), start);
		}
		assert_eq!(transfers.running.len(), MAX_TRANSFERS);
		// Nobody else is affected by what one program does or stops doing.
		let window = 2 * MAX_TRANSFERS as u32 - 1;
		assert!(transfers.next(window, PROPERTY + 1, start).is_none());
		assert!(transfers.next(0, PROPERTY, start).is_none());
		transfers.forget(window - 1);
		assert!(!transfers.serves(window - 1) && transfers.serves(window));
		let later = start + PAUSE_TIMEOUT / 2;
		assert_eq!(transfers.next(window, PROPERTY, later).unwrap().range, 0..10);
		assert_eq!(transfers.expire(start + PAUSE_TIMEOUT).len(), MAX_TRANSFERS - 2);
		assert!(transfers.serves(window));
		// Asking again starts again.
		transfers.start(window, PROPERTY, item.clone(), later);
		assert_eq!(transfers.next(window, PROPERTY, later).unwrap().range, 0..10);
		assert_eq!(transfers.expire(later + PAUSE_TIMEOUT), [window]);
		assert!(transfers.is_empty());
		assert_eq!(Arc::strong_count(&item.clip), 1);
	}
}
