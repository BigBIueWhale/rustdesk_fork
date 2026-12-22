//! What the captures of all displays may take together.
//!
//! If this computer runs out of memory, the system ends the server, and with it the sessions of everybody. One click on "all
//! displays" in one viewer could do that. So a capture that does not fit is not begun, and those that run go on.

use hbb_common::sysinfo::System;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The picture that the system shares with us, a copy of the last one, the converted one, and the encoder, which takes the most:
/// VP9 between 26 and 43 bytes for each pixel, VP8 between 14 and 25.
const BYTES_PER_PIXEL: usize = 45;
/// What others on this computer may still need, unless it is small.
const RESERVE: usize = 256 << 20;
/// The only display may take nearly all that is free: without it the owner could not control the computer at all.
const LAST_RESERVE: usize = 64 << 20;
/// Memory that was given a moment ago is not used yet, and the system still calls it free.
const IN_USE_AFTER: Duration = Duration::from_secs(3);

/// A capture starts anew when another viewer joins, or for a new picture. It keeps its memory for so long.
const GOES_ON_WITHIN: Duration = Duration::from_secs(5);

/// The captures by the name of their service.
#[derive(Default)]
struct Captures {
    running: BTreeMap<String, usize>,
    /// Those that began a moment ago, and how much they will take.
    begun: Vec<(String, usize, Instant)>,
    ended: Vec<(String, usize, Instant)>,
}

static CAPTURES: Mutex<Captures> =
    Mutex::new(Captures { running: BTreeMap::new(), begun: Vec::new(), ended: Vec::new() });

impl Captures {
    fn begin(&mut self, name: &str, bytes: usize, memory: Memory, now: Instant) -> bool {
        self.begun.retain(|(_, _, at)| now.saturating_duration_since(*at) < IN_USE_AFTER);
        self.ended.retain(|(_, _, at)| now.saturating_duration_since(*at) < GOES_ON_WITHIN);
        let goes_on = self.ended.iter().any(|(ended, held, _)| ended == name && bytes <= *held);
        let promised: usize = self.begun.iter().filter(|(begun, ..)| begun != name).map(|(_, bytes, _)| *bytes).sum();
        let reserve = if self.running.is_empty() { LAST_RESERVE } else { RESERVE.min(memory.total / 10) };
        let is_known = memory.free > 0;
        if !goes_on && is_known && memory.free < bytes.saturating_add(promised).saturating_add(reserve) {
            return false;
        }
        self.begun.retain(|(begun, ..)| begun != name);
        self.ended.retain(|(ended, ..)| ended != name);
        self.begun.push((name.to_owned(), bytes, now));
        self.running.insert(name.to_owned(), bytes);
        true
    }

    /// What it was promised stays promised for its three seconds, so quick openings and closings gain nothing.
    fn end(&mut self, name: &str, now: Instant) {
        if let Some(bytes) = self.running.remove(name) {
            self.ended.push((name.to_owned(), bytes, now));
        }
    }
}

#[derive(Clone, Copy)]
struct Memory {
    total: usize,
    /// Zero if the system does not say it.
    free: usize,
}

impl Memory {
    fn now() -> Self {
        let mut system = System::new();
        system.refresh_memory();
        let bytes = |bytes: u64| usize::try_from(bytes).unwrap_or(usize::MAX);
        // With swap or a page file the system moves out what rests, before it ends a program.
        let free = system.available_memory().saturating_add(system.free_swap());
        // Android ends sleeping apps when the one that works needs memory, so what is free there says little.
        let free = if cfg!(target_os = "android") { 0 } else { free };
        Self { total: bytes(system.total_memory()), free: bytes(free) }
    }
}

/// The part of one capture. It has to be dropped after everything that the capture holds.
pub(super) struct CaptureMemory(String);

impl CaptureMemory {
    /// `None` if a capture of this size does not fit now. `name` is that of its service.
    pub(super) fn hold(name: String, width: usize, height: usize) -> Option<Self> {
        let bytes = width.saturating_mul(height).saturating_mul(BYTES_PER_PIXEL);
        let begins = CAPTURES.lock().unwrap().begin(&name, bytes, Memory::now(), Instant::now());
        begins.then_some(Self(name))
    }
}

impl Drop for CaptureMemory {
    fn drop(&mut self) {
        CAPTURES.lock().unwrap().end(&self.0, Instant::now());
    }
}

/// A capture was not begun for lack of memory.
#[derive(Debug)]
pub(super) struct DoesNotFit;

impl std::fmt::Display for DoesNotFit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("not enough memory for this capture")
    }
}

impl std::error::Error for DoesNotFit {}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    const FOUR_K: usize = 3840 * 2160 * BYTES_PER_PIXEL;
    const FULL_HD: usize = 1920 * 1080 * BYTES_PER_PIXEL;
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_capture_that_does_not_fit_is_not_begun_and_the_others_go_on() {
        let start = Instant::now();
        let with = |free: usize| Memory { total: 3_000 * MIB, free: free * MIB };
        let mut captures = Captures::default();
        // All four at once, on a computer with 1,400 MiB free. None of them uses its memory yet.
        let begun: Vec<_> = (0..4).map(|display| captures.begin(&format!("monitor{display}"), FOUR_K, with(1_400), start)).collect();
        assert_eq!(begun, [true, true, true, false]);
        // Then they do, and what is free shrinks. A second viewer gets no more.
        for later in 1..60 {
            assert!(!captures.begin("monitor3", FOUR_K, with(400), start + SECOND * later));
        }
        // But one that runs starts anew when he joins, whatever is free.
        captures.end("monitor1", start + SECOND * 60);
        assert!(captures.begin("monitor1", FOUR_K, with(100), start + SECOND * 61));
        captures.end("monitor1", start + SECOND * 62);
        assert!(!captures.begin("monitor1", FOUR_K, with(100), start + SECOND * 70), "it has ended long ago");
        assert!(captures.begin("monitor3", FOUR_K, with(1_400), start + SECOND * 80), "another program has ended");
    }

    #[test]
    fn a_viewer_that_opens_and_closes_as_fast_as_it_can_gains_nothing() {
        let start = Instant::now();
        let memory = Memory { total: 3_000 * MIB, free: 1_400 * MIB };
        let mut captures = Captures::default();
        let mut most = 0;
        for step in 0..1_000u32 {
            let (name, now) = (format!("monitor{}", step % 16), start + Duration::from_millis(step.into()));
            if captures.begin(&name, FOUR_K, memory, now) && step % 3 > 0 {
                captures.end(&name, now);
            }
            most = most.max(captures.begun.len());
        }
        assert!(most <= 3, "{most} could have been taking their memory at the same time");
        assert!(captures.running.len() <= 3 && captures.ended.len() <= 16);
    }

    #[test]
    fn the_first_display_gets_nearly_everything_and_nobody_is_refused_without_a_number() {
        let now = Instant::now();
        let small = |free: usize| Memory { total: 1_000 * MIB, free: free * MIB };
        assert!(Captures::default().begin("monitor0", FULL_HD, small(160), now));
        assert!(!Captures::default().begin("monitor0", FULL_HD, small(140), now));
        let (mut unknown, mut large) = (Captures::default(), Captures::default());
        for display in 0..16 {
            let name = format!("monitor{display}");
            assert!(unknown.begin(&name, FULL_HD, small(0), now), "this system does not say what is free");
            assert!(large.begin(&name, FULL_HD, Memory { total: 16_000 * MIB, free: 9_000 * MIB }, now));
        }
    }
}
