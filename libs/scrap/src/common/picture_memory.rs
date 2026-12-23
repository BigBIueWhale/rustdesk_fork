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

/// A 4K display takes at most 190 MiB, and 350 where Dart draws it. Up to this, the pictures may take nearly all that is free.
const ONE_DISPLAY: usize = 350 << 20;
/// What others on this computer may still need, unless it is small.
const RESERVE: usize = 256 << 20;
/// What stays free in any case. With less, the system would end the viewer.
const LAST_RESERVE: usize = 32 << 20;
/// Memory that was given a moment ago is not used yet, and the system still calls it free.
const IN_USE_AFTER: Duration = Duration::from_secs(3);

struct Budget {
    taken: usize,
    /// How much may be taken in all, as of the last look at the free memory.
    limit: usize,
    /// What was given a moment ago and is still held.
    fresh: Vec<Fresh>,
    last_holder: u64,
}

struct Fresh {
    holder: u64,
    bytes: usize,
    at: Instant,
}

static BUDGET: Mutex<Budget> = Mutex::new(Budget { taken: 0, limit: 0, fresh: Vec::new(), last_holder: 0 });

/// Two fifths of the memory of this computer, and no more than is free.
fn limit(total: usize, free: usize, taken: usize) -> usize {
    let most = total / 5 * 2;
    if free == 0 {
        // This system does not say it.
        return most;
    }
    let all_but = |reserve: usize| taken.saturating_add(free.saturating_sub(reserve));
    // Android ends sleeping apps when the one in front needs memory, so what is free there says little.
    let one_display = if cfg!(target_os = "android") { ONE_DISPLAY } else { ONE_DISPLAY.min(all_but(LAST_RESERVE)) };
    most.min(all_but(RESERVE.min(total / 10)).max(one_display))
}

impl Budget {
    fn look(&mut self) {
        self.fresh.retain(|fresh| fresh.at.elapsed() < IN_USE_AFTER);
        let mut system = System::new();
        system.refresh_memory();
        let total = match usize::try_from(system.total_memory()) {
            Ok(total) if total > 0 => total,
            _ => 4 << 30,
        };
        // With swap or a page file the system moves out what rests, before it ends a program.
        let free = usize::try_from(system.available_memory().saturating_add(system.free_swap())).unwrap_or(usize::MAX);
        self.sees(total, free);
    }

    fn sees(&mut self, total: usize, free: usize) {
        if self.fresh.is_empty() || free == 0 {
            self.limit = limit(total, free, self.taken);
            return;
        }
        // Perhaps nothing of it is used yet. If there is more nevertheless, somebody has given back memory. Otherwise the last look
        // is the better one, because it was before that.
        let not_used = self.fresh.iter().map(|fresh| fresh.bytes).sum();
        self.limit = self.limit.max(limit(total, free.saturating_sub(not_used).max(1), self.taken));
    }

    /// `holder` keeps no more than `bytes`.
    fn keeps(&mut self, holder: u64, bytes: usize) {
        let mut left = bytes;
        for fresh in self.fresh.iter_mut().filter(|fresh| fresh.holder == holder) {
            fresh.bytes = fresh.bytes.min(left);
            left -= fresh.bytes;
        }
        self.fresh.retain(|fresh| fresh.bytes > 0);
    }
}

/// How many bytes all pictures hold.
pub fn taken() -> usize {
    BUDGET.lock().unwrap().taken
}

/// How much a display needs that lacked `missing` bytes, once it has given back everything else that it held. It is worth another
/// try when `room` reaches this, whoever has given the memory back.
pub fn need_of(missing: usize) -> usize {
    // Not with another look: so much was missing with the last one.
    let budget = BUDGET.lock().unwrap();
    budget.limit.saturating_sub(budget.taken).saturating_add(missing)
}

/// For the log, when a picture has no memory.
pub fn describe() -> String {
    let (limit, taken) = {
        let budget = BUDGET.lock().unwrap();
        (budget.limit, budget.taken)
    };
    let mut system = System::new();
    system.refresh_memory();
    let mib = |bytes: u64| bytes >> 20;
    format!("free {} MiB of {}, and {} of swap; the pictures may take {} MiB, and take {}", mib(system.available_memory()),
        mib(system.total_memory()), mib(system.free_swap()), limit >> 20, taken >> 20)
}

/// How many bytes are left at the moment.
pub fn room() -> usize {
    let mut budget = BUDGET.lock().unwrap();
    budget.look();
    budget.limit.saturating_sub(budget.taken)
}

/// A part of the budget. It is given back when this is dropped.
#[derive(Debug, Default)]
pub struct Held {
    bytes: usize,
    /// Zero if it has never held anything.
    holder: u64,
}

impl Held {
    /// Holds `bytes` from now on, instead of what it held before. If there is no room for them, nothing changes.
    pub fn resize(&mut self, bytes: usize) -> Result<()> {
        if bytes == self.bytes {
            return Ok(());
        }
        let mut budget = BUDGET.lock().unwrap();
        let all = (budget.taken - self.bytes).saturating_add(bytes);
        if bytes > self.bytes {
            budget.look();
            let missing = all.saturating_sub(budget.limit);
            if missing > 0 {
                return Err(Error::NoMemory { missing });
            }
            if self.holder == 0 {
                budget.last_holder += 1;
                self.holder = budget.last_holder;
            }
            budget.fresh.push(Fresh { holder: self.holder, bytes: bytes - self.bytes, at: Instant::now() });
        } else {
            budget.keeps(self.holder, bytes);
        }
        budget.taken = all;
        self.bytes = bytes;
        Ok(())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.bytes > 0 {
            let mut budget = BUDGET.lock().unwrap();
            budget.taken -= self.bytes;
            budget.keeps(self.holder, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    #[test]
    fn pictures_take_no_more_than_is_free_and_one_display_nearly_all_of_it() {
        // A small computer with four 4K displays on the other side. The system ended the viewer when all four came.
        assert_eq!(limit(959 * MIB, 400 * MIB, 0), 350 * MIB);
        assert_eq!(limit(959 * MIB, 270 * MIB, 0), 238 * MIB);
        assert_eq!(limit(959 * MIB, 120 * MIB, 290 * MIB), 350 * MIB);
        assert_eq!(limit(959 * MIB, 70 * MIB, 220 * MIB), 258 * MIB);
        assert_eq!(limit(959 * MIB, 10 * MIB, 220 * MIB), 220 * MIB);
        // With enough memory it is two fifths, and less if others need the rest.
        assert_eq!(limit(15_000 * MIB, 9_000 * MIB, 0), 6_000 * MIB);
        assert_eq!(limit(15_000 * MIB, 1_256 * MIB, 700 * MIB), 1_700 * MIB);
        assert_eq!(limit(15_000 * MIB, 0, 700 * MIB), 6_000 * MIB);
    }

    #[test]
    fn what_was_given_a_moment_ago_does_not_hide_what_others_give_back() {
        let mut budget = Budget { taken: 0, limit: 0, fresh: Vec::new(), last_holder: 0 };
        let give = |budget: &mut Budget, holder, bytes| {
            budget.taken += bytes;
            budget.fresh.push(Fresh { holder, bytes, at: Instant::now() });
        };
        budget.sees(959 * MIB, 217 * MIB);
        assert_eq!(budget.limit, 185 * MIB);
        // A display has got its decoder. The system calls that free until it is used, and there is no more than before.
        give(&mut budget, 1, 64 * MIB);
        for free in [217, 200, 153] {
            budget.sees(959 * MIB, free * MIB);
            assert_eq!(budget.limit, 185 * MIB, "{free}");
        }
        // The window of a closed display gives its picture back, before the decoder has used anything and after that.
        for free in [249, 185] {
            let limit = budget.limit;
            budget.sees(959 * MIB, free * MIB);
            assert_eq!(budget.limit, if free == 249 { 217 * MIB } else { limit }, "{free}");
        }
        // The display was refused, and has given back its decoder as well. Now the system is right at once.
        budget.taken = 0;
        budget.keeps(1, 0);
        assert!(budget.fresh.is_empty());
        budget.sees(959 * MIB, 230 * MIB);
        assert_eq!(budget.limit, 198 * MIB);
        // A smaller picture keeps a part.
        give(&mut budget, 2, 60 * MIB);
        give(&mut budget, 3, 10 * MIB);
        give(&mut budget, 2, 30 * MIB);
        budget.keeps(2, 70 * MIB);
        assert_eq!(budget.fresh.iter().map(|fresh| fresh.bytes / MIB).collect::<Vec<_>>(), [60, 10, 10]);
    }
}
