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
    /// What was given a moment ago and is still held. This must not need memory itself. The first place is for whoever finds no
    /// other one, and for all of them together.
    fresh: [Fresh; 64],
    last_holder: u64,
}

#[derive(Clone, Copy)]
struct Fresh {
    holder: u64,
    /// Zero if the place is free.
    bytes: usize,
    at: Option<Instant>,
}

impl Budget {
    const EMPTY: Self = Self { taken: 0, limit: 0, fresh: [Fresh { holder: 0, bytes: 0, at: None }; 64], last_holder: 0 };
}

static BUDGET: Mutex<Budget> = Mutex::new(Budget::EMPTY);

/// For tests: how much memory this computer has, and how much of it is free. What is really free changes while they run, because other
/// programs run as well. The finished program does not have this.
#[cfg(debug_assertions)]
pub static PRETENDED: Mutex<Option<(usize, usize)>> = Mutex::new(None);

/// The memory of this computer, and how much of it is free or can be swapped out. With swap or a page file the system moves out what
/// rests, before it ends a program. Zero if the system does not say it. A program that finds no memory for a small thing ends, and
/// this is asked just then, so it needs none.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn of_this_computer() -> Option<(usize, usize)> {
    use std::io::Read;
    let mut text = [0; 8192];
    let mut length = 0;
    if let Ok(mut file) = std::fs::File::open("/proc/meminfo") {
        while let Ok(read) = file.read(&mut text[length..]) {
            if read == 0 {
                break;
            }
            length += read;
        }
    }
    let of = |name: &str| {
        let line = std::str::from_utf8(&text[..length]).ok()?.lines().find_map(|line| line.strip_prefix(name))?;
        line.trim_end_matches("kB").trim().parse::<usize>().ok()?.checked_mul(1024)
    };
    let free = of("MemAvailable:").map_or(0, |free| free.saturating_add(of("SwapFree:").unwrap_or(0)));
    Some((of("MemTotal:").unwrap_or(4 << 30), free))
}

/// The same, or nothing if there is no memory for the question.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn of_this_computer() -> Option<(usize, usize)> {
    let mut needed = Vec::<u8>::new();
    needed.try_reserve_exact(64 << 10).ok()?;
    drop(std::hint::black_box(needed));
    let mut system = System::new();
    system.refresh_memory();
    let total = match usize::try_from(system.total_memory()) {
        Ok(total) if total > 0 => total,
        _ => 4 << 30,
    };
    let free = usize::try_from(system.available_memory().saturating_add(system.free_swap())).unwrap_or(usize::MAX);
    Some((total, free))
}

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
    /// Returns false if there is not even memory for that.
    fn look(&mut self) -> bool {
        for fresh in self.fresh.iter_mut().filter(|fresh| fresh.at.map_or(false, |at| at.elapsed() >= IN_USE_AFTER)) {
            fresh.bytes = 0;
        }
        #[cfg(debug_assertions)]
        let of_this_computer = || PRETENDED.lock().unwrap().or_else(of_this_computer);
        let Some((total, free)) = of_this_computer() else {
            return false;
        };
        self.sees(total, free);
        true
    }

    fn sees(&mut self, total: usize, free: usize) {
        // Perhaps nothing of it is used yet.
        let not_used: usize = self.fresh.iter().map(|fresh| fresh.bytes).sum();
        if not_used == 0 || free == 0 {
            self.limit = limit(total, free, self.taken);
            return;
        }
        // If there is more nevertheless, somebody has given back memory. Otherwise the last look is the better one, because it was
        // before that.
        self.limit = self.limit.max(limit(total, free.saturating_sub(not_used).max(1), self.taken));
    }

    /// `holder` has got so many bytes more.
    fn gives(&mut self, holder: u64, bytes: usize) {
        let its_own = self.fresh.iter().position(|fresh| fresh.bytes > 0 && fresh.holder == holder);
        let place = its_own.or_else(|| (1..self.fresh.len()).find(|place| self.fresh[*place].bytes == 0)).unwrap_or(0);
        let fresh = &mut self.fresh[place];
        *fresh = Fresh { holder: if place == 0 { 0 } else { holder }, bytes: fresh.bytes + bytes, at: Some(Instant::now()) };
    }

    /// `holder` keeps no more than `bytes`.
    fn keeps(&mut self, holder: u64, bytes: usize) {
        for fresh in self.fresh.iter_mut().filter(|fresh| fresh.holder == holder) {
            fresh.bytes = fresh.bytes.min(bytes);
        }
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
    match budget.look() {
        true => budget.limit.saturating_sub(budget.taken),
        false => 0,
    }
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
            let missing = match budget.look() {
                true => all.saturating_sub(budget.limit),
                false => bytes - self.bytes,
            };
            if missing > 0 {
                return Err(Error::NoMemory { missing });
            }
            if self.holder == 0 {
                budget.last_holder += 1;
                self.holder = budget.last_holder;
            }
            budget.gives(self.holder, bytes - self.bytes);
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
    fn the_memory_of_this_computer_is_what_the_system_says() {
        let (total, free) = of_this_computer().unwrap();
        let mut system = System::new();
        system.refresh_memory();
        assert_eq!(total as u64, system.total_memory());
        let says = system.available_memory() + system.free_swap();
        assert!(free > 0 && (free as u64).abs_diff(says) < 2 << 30, "{} {}", free, says);
    }

    #[test]
    fn what_was_given_a_moment_ago_does_not_hide_what_others_give_back() {
        let mut budget = Budget::EMPTY;
        let give = |budget: &mut Budget, holder, bytes| {
            budget.taken += bytes;
            budget.gives(holder, bytes);
        };
        let not_used = |budget: &Budget| budget.fresh.iter().map(|fresh| fresh.bytes / MIB).sum::<usize>();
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
        assert_eq!(not_used(&budget), 0);
        budget.sees(959 * MIB, 230 * MIB);
        assert_eq!(budget.limit, 198 * MIB);
        // A smaller picture keeps a part.
        give(&mut budget, 2, 60 * MIB);
        give(&mut budget, 3, 10 * MIB);
        give(&mut budget, 2, 30 * MIB);
        budget.keeps(2, 70 * MIB);
        assert_eq!(not_used(&budget), 80);
        budget.keeps(2, 0);
        // More of them than there are places. What has none of its own counts until it is no longer fresh.
        for holder in 10..110 {
            give(&mut budget, holder, MIB);
        }
        assert_eq!(not_used(&budget), 110);
        for holder in 3..110 {
            budget.keeps(holder, 0);
        }
        assert_eq!(not_used(&budget), 38);
        budget.fresh[0].at = Instant::now().checked_sub(IN_USE_AFTER);
        budget.look();
        assert_eq!(not_used(&budget), 0);
    }
}
