//! Admission of connections that have not proved the password yet (R-T1(b)).
//!
//! The accept loop claims one slot per connection before it spawns anything, and the connection
//! returns it when CPace completes or fails. Until then nothing distinguishes the owner from any
//! other peer, so the table bounds what all of them together can hold and keeps one source from
//! holding everything:
//!
//! - at most `PREKEY_SLOTS` connections are in the handshake at once;
//! - while more than `RESERVED_SLOTS` are free, any source may claim one. This alone limits a
//!   single source to half of the table;
//! - when `RESERVED_SLOTS` or fewer are free, a source that already holds `SCARCE_SOURCE_SHARE`
//!   slots is refused. A source that holds none is admitted as long as any slot is free;
//! - the newest connection is the one refused. A held slot is never taken back.
//!
//! Every slot returns within the CPace responder's whole-handshake deadline, so a source's share
//! recovers by itself and nothing about a source outlives its connections. A failed handshake keeps
//! its slot until `MIN_SLOT_HOLD` after admission. That limits how often handshakes start to
//! `PREKEY_SLOTS / MIN_SLOT_HOLD`, which bounds the scalar multiplications unauthenticated peers
//! can demand. A separate accept-rate bucket would add a second budget that one source could drain
//! for everybody, so there is none.

use hbb_common::{
    cpace::accounting_source,
    tokio::{self, time::Instant},
    tokio_util::sync::CancellationToken,
};
use std::{
    net::IpAddr,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const PREKEY_SLOTS: usize = 256;
const RESERVED_SLOTS: usize = PREKEY_SLOTS / 2;
const SCARCE_SOURCE_SHARE: usize = 8;
const MIN_SLOT_HOLD: Duration = Duration::from_secs(1);

const FREE: u64 = 0;

pub static PREKEY_HANDSHAKE_SLOTS: PrekeySlots = PrekeySlots::new();

/// The value a slot holds while `source` owns it. The listener is IPv4-only (R-D5); an address of
/// any other family shares one identity instead of getting a budget of its own.
fn slot_owner(source: IpAddr) -> u64 {
    match accounting_source(source) {
        IpAddr::V4(address) => (1 << 32) | u64::from(u32::from(address)),
        IpAddr::V6(_) => 1 << 33,
    }
}

/// The slot table. It is both the counting semaphore and the per-source accounting, so the two
/// cannot disagree, and it neither locks nor allocates.
pub struct PrekeySlots {
    owners: [AtomicU64; PREKEY_SLOTS],
}

impl PrekeySlots {
    const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const VACANT: AtomicU64 = AtomicU64::new(FREE);
        Self {
            owners: [VACANT; PREKEY_SLOTS],
        }
    }

    /// Claim a slot for `source` without waiting. Only the accept loop claims; slots returned while
    /// it counts can only make the count of free slots too low.
    pub fn try_acquire_owned(&'static self, source: IpAddr) -> Option<PrekeyPermit> {
        let owner = slot_owner(source);
        let mut free = 0;
        let mut held = 0;
        let mut vacant = None;
        for slot in &self.owners {
            match slot.load(Ordering::Acquire) {
                FREE => {
                    free += 1;
                    vacant = vacant.or(Some(slot));
                }
                current if current == owner => held += 1,
                _ => {}
            }
        }
        if free <= RESERVED_SLOTS && held >= SCARCE_SOURCE_SHARE {
            return None;
        }
        let slot = vacant?;
        slot.compare_exchange(FREE, owner, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(PrekeyPermit {
            slot,
            admitted: Instant::now(),
        })
    }
}

/// One claimed slot. Dropping it returns the slot at once, which is right after keying succeeds.
pub struct PrekeyPermit {
    slot: &'static AtomicU64,
    admitted: Instant,
}

impl PrekeyPermit {
    /// Return the slot of a failed handshake, no earlier than `MIN_SLOT_HOLD` after admission. The
    /// caller has already closed the connection.
    pub async fn retire(self, cancellation: &CancellationToken) {
        tokio::select! {
            _ = cancellation.cancelled() => {}
            _ = tokio::time::sleep_until(self.admitted + MIN_SLOT_HOLD) => {}
        }
    }
}

impl Drop for PrekeyPermit {
    fn drop(&mut self) {
        self.slot.store(FREE, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn slots() -> &'static PrekeySlots {
        Box::leak(Box::new(PrekeySlots::new()))
    }

    fn source(index: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0xc633_6400 + index))
    }

    fn fill(slots: &'static PrekeySlots, source: IpAddr) -> Vec<PrekeyPermit> {
        std::iter::from_fn(|| slots.try_acquire_owned(source)).collect()
    }

    #[test]
    fn one_source_leaves_half_of_the_table_to_everyone_else() {
        let slots = slots();
        let flood = fill(slots, source(1));
        assert_eq!(flood.len(), PREKEY_SLOTS - RESERVED_SLOTS);

        // Sources that hold nothing are admitted down to the last free slot.
        let others: Vec<_> = (0..RESERVED_SLOTS as u32)
            .map(|index| slots.try_acquire_owned(source(100 + index)).unwrap())
            .collect();
        assert!(slots.try_acquire_owned(source(99)).is_none());

        // Capacity is refused, never evicted, and returns with the connections that held it.
        drop(others);
        assert!(slots.try_acquire_owned(source(1)).is_none());
        assert!(slots.try_acquire_owned(source(99)).is_some());
        drop(flood);
        assert_eq!(fill(slots, source(1)).len(), PREKEY_SLOTS - RESERVED_SLOTS);
    }

    #[test]
    fn a_share_applies_only_while_slots_are_scarce() {
        let slots = slots();
        let busy = fill(slots, source(1));
        let shared = fill(slots, source(2));
        assert_eq!(shared.len(), SCARCE_SOURCE_SHARE);

        // The same source may exceed its share as soon as the table is not scarce.
        drop(busy);
        let more = fill(slots, source(2));
        assert_eq!(shared.len() + more.len(), PREKEY_SLOTS - RESERVED_SLOTS);
    }

    #[test]
    fn denying_a_new_source_takes_seventeen_sources() {
        let slots = slots();
        let mut held = Vec::new();
        let mut sources = 0;
        while slots
            .owners
            .iter()
            .any(|slot| slot.load(Ordering::Acquire) == FREE)
        {
            sources += 1;
            held.extend(fill(slots, source(sources)));
        }
        assert_eq!(held.len(), PREKEY_SLOTS);
        assert_eq!(sources as usize, 1 + RESERVED_SLOTS / SCARCE_SOURCE_SHARE);
    }

    #[test]
    fn aliases_of_one_host_share_one_identity() {
        let host = Ipv4Addr::new(198, 51, 100, 7);
        assert_eq!(
            slot_owner(IpAddr::V4(host)),
            slot_owner(IpAddr::V6(host.to_ipv6_mapped()))
        );
        assert_ne!(slot_owner(IpAddr::V4(host)), slot_owner(source(8)));
        assert_eq!(
            slot_owner(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))),
            slot_owner(IpAddr::V4(Ipv4Addr::new(127, 200, 3, 4)))
        );
        assert_ne!(slot_owner(IpAddr::V4(Ipv4Addr::UNSPECIFIED)), FREE);
    }

    #[tokio::test]
    async fn a_failed_handshake_keeps_its_slot_for_the_minimum_hold() {
        let slots = slots();
        let is_free = || slots.owners[0].load(Ordering::Acquire) == FREE;
        let cancellation = CancellationToken::new();

        let mut permit = slots.try_acquire_owned(source(1)).unwrap();
        let retirement = permit.admitted + MIN_SLOT_HOLD;
        permit.retire(&cancellation).await;
        assert!(Instant::now() >= retirement && is_free());

        // A handshake that lasted longer than the hold returns its slot at once.
        permit = slots.try_acquire_owned(source(1)).unwrap();
        permit.admitted -= MIN_SLOT_HOLD;
        let finished = Instant::now();
        permit.retire(&cancellation).await;
        assert!(finished.elapsed() < MIN_SLOT_HOLD / 2 && is_free());

        // Listener shutdown does not wait for the hold.
        permit = slots.try_acquire_owned(source(1)).unwrap();
        cancellation.cancel();
        let finished = Instant::now();
        permit.retire(&cancellation).await;
        assert!(finished.elapsed() < MIN_SLOT_HOLD / 2 && is_free());
    }
}
