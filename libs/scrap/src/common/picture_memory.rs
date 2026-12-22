//! One budget for the memory that the pictures of all sessions and windows take together: in the decoders, on the way to the
//! windows, and there. A host chooses how large its pictures are and how many displays it has, so without a limit it could take
//! all memory of the viewer's computer, and the system would end the viewer.

use crate::{Error, Result};
use hbb_common::sysinfo::System;
use std::{
    convert::TryFrom,
    sync::Mutex,
    time::{Duration, Instant},
};

/// A 4K display takes about 200 MiB, and 330 where Dart draws it. One of them may always try.
const ONE_DISPLAY: usize = 330 << 20;
/// What others on this computer may still need, unless it is small.
const RESERVE: usize = 256 << 20;
/// Memory that was given a moment ago is not used yet, and the system still calls it free.
const IN_USE_AFTER: Duration = Duration::from_secs(3);

struct Budget {
    taken: usize,
    /// How much may be taken in all, as of the last look at the free memory.
    limit: usize,
    last_given: Option<Instant>,
    /// Until when so much still counts as taken, see `Held::leave_after`.
    leaving: Vec<(Instant, usize)>,
}

static BUDGET: Mutex<Budget> =
    Mutex::new(Budget { taken: 0, limit: 0, last_given: None, leaving: Vec::new() });

/// Two fifths of the memory of this computer, and no more than is free. `least` may always be taken.
fn limit(total: usize, free: usize, taken: usize, least: usize) -> usize {
    let most = total / 5 * 2;
    if free == 0 {
        // This system does not say it.
        return most;
    }
    let free = free.saturating_sub(RESERVE.min(total / 10));
    most.min(taken.saturating_add(free).max(least))
}

impl Budget {
    /// Gives back what has left by now.
    fn settle(&mut self) {
        let (now, mut left) = (Instant::now(), 0);
        self.leaving.retain(|(until, bytes)| {
            let stays = now < *until;
            if !stays {
                left += bytes;
            }
            stays
        });
        self.taken -= left;
    }

    fn look(&mut self) {
        if self.last_given.map_or(false, |at| at.elapsed() < IN_USE_AFTER) {
            return;
        }
        let mut system = System::new();
        system.refresh_memory();
        let total = match usize::try_from(system.total_memory()) {
            Ok(total) if total > 0 => total,
            _ => 4 << 30,
        };
        let free = usize::try_from(system.available_memory()).unwrap_or(0);
        // While others leave, their memory is not free yet, so nobody may take what is not there.
        let least = if self.leaving.is_empty() { ONE_DISPLAY } else { 0 };
        self.limit = limit(total, free, self.taken, least);
    }
}

/// How many bytes all pictures hold.
pub fn taken() -> usize {
    let mut budget = BUDGET.lock().unwrap();
    budget.settle();
    budget.taken
}

/// When a picture that lacked `missing` bytes is worth another try: as soon as `taken` is below this. The memory that is free
/// at the moment is no sign, because it rises and falls with everything else on this computer. Zero, so never, if all others
/// together do not hold as much as it lacks: a single picture that is too large would be tried without end.
pub fn next_try_below(missing: usize) -> usize {
    taken().checked_sub(missing).map_or(0, |left| left + 1)
}

/// How many bytes are left at the moment.
pub fn room() -> usize {
    let mut budget = BUDGET.lock().unwrap();
    budget.settle();
    budget.look();
    budget.limit.saturating_sub(budget.taken)
}

/// A part of the budget. It is given back when this is dropped.
#[derive(Debug, Default)]
pub struct Held(usize);

impl Held {
    /// Holds `bytes` from now on, instead of what it held before. If there is no room for them, nothing changes.
    pub fn resize(&mut self, bytes: usize) -> Result<()> {
        if bytes == self.0 {
            return Ok(());
        }
        let mut budget = BUDGET.lock().unwrap();
        budget.settle();
        let all = (budget.taken - self.0).saturating_add(bytes);
        if bytes > self.0 {
            budget.look();
            let missing = all.saturating_sub(budget.limit);
            if missing > 0 {
                return Err(Error::NoMemory { missing });
            }
            budget.last_given = Some(Instant::now());
        }
        budget.taken = all;
        self.0 = bytes;
        Ok(())
    }

    /// Gives everything back, but only after this time. Pictures that Dart had stay in memory until it cleans up.
    pub fn leave_after(&mut self, time: Duration) {
        let bytes = std::mem::take(&mut self.0);
        if bytes > 0 {
            let mut budget = BUDGET.lock().unwrap();
            budget.leaving.push((Instant::now() + time, bytes));
            // What was seen as free before says nothing about the time when they leave.
            budget.last_given = None;
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.0 > 0 {
            BUDGET.lock().unwrap().taken -= self.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    #[test]
    fn pictures_take_no_more_than_is_free_but_one_display_may_always_try() {
        // A small computer: the desktop and the first display leave 80 MiB. The system ended the viewer when all four came.
        assert_eq!(limit(959 * MIB, 80 * MIB, 330 * MIB, ONE_DISPLAY), 330 * MIB);
        assert_eq!(limit(959 * MIB, 270 * MIB, 0, ONE_DISPLAY), 330 * MIB);
        // The image of the first display leaves, and textures shall take its place. It is still there.
        assert_eq!(limit(959 * MIB, 70 * MIB, 253 * MIB, 0), 253 * MIB);
        // With enough memory it is two fifths, and less if others need the rest.
        assert_eq!(limit(15_000 * MIB, 9_000 * MIB, 0, ONE_DISPLAY), 6_000 * MIB);
        assert_eq!(limit(15_000 * MIB, 1_256 * MIB, 700 * MIB, ONE_DISPLAY), 1_700 * MIB);
        assert_eq!(limit(15_000 * MIB, 0, 700 * MIB, ONE_DISPLAY), 6_000 * MIB);
    }
}
