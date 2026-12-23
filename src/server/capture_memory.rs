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

/// What a capture takes. `least` is for a screen on which nothing moves. The encoder takes more as soon as it needs it, and
/// keeps it: `most` is for noise in brightness and colours.
///
/// The numbers are what the memory of a process grows by (RssAnon) after 15 calm pictures and after 15 of noise, with the settings
/// of `vpxcodec.rs`, the converted picture, the pinned libvpx with our patches 0012 to 0014, and as the third encoder in the same
/// process, because the first one takes a little less, and at the best quality, which takes a little more. For 3840x2160, in MiB:
/// VP8 97 and 150, VP9 229 and 288, VP9 with all colours 374 and 491. For 1920x1080: 25 and 38, 90 and 105, 134 and 163.
/// libs/scrap/tests/encoder_memory.rs repeats this with every build.
#[derive(Clone, Copy, Debug)]
pub(super) struct Need {
    least: usize,
    most: usize,
}

impl Need {
    /// The picture that the system shares with us, and a copy of the last one.
    const PICTURES: usize = 8;

    /// `vp9` says whether it has all colours, which is 4:4:4. `None` is VP8.
    pub(super) fn of(width: usize, height: usize, vp9: Option<bool>) -> Self {
        // For each pixel, with the converted picture. The threads of VP9 have something of their own.
        let (least, most, threads) = match vp9 {
            None => (12, 20, 0),
            Some(false) => (21, 31, 50 << 20),
            Some(true) => (40, 58, 50 << 20),
        };
        let bytes = |each: usize| width.saturating_mul(height).saturating_mul(Self::PICTURES + each).saturating_add(threads);
        Self { least: bytes(least), most: bytes(most) }
    }

    /// What one that runs may still take.
    fn rest(self) -> usize { self.most - self.least }
}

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
    running: BTreeMap<String, Need>,
    /// Those that began a moment ago, and how much they may take.
    begun: Vec<(String, usize, Instant)>,
    ended: Vec<(String, usize, Instant)>,
}

static CAPTURES: Mutex<Captures> =
    Mutex::new(Captures { running: BTreeMap::new(), begun: Vec::new(), ended: Vec::new() });

impl Captures {
    fn begin(&mut self, name: &str, need: Need, memory: Memory, now: Instant) -> bool {
        self.begun.retain(|(_, _, at)| now.saturating_duration_since(*at) < IN_USE_AFTER);
        self.ended.retain(|(_, _, at)| now.saturating_duration_since(*at) < GOES_ON_WITHIN);
        let goes_on = self.ended.iter().any(|(ended, held, _)| ended == name && need.most <= *held);
        let begun = self.begun.iter().filter(|(begun, ..)| begun != name).map(|(_, bytes, _)| *bytes);
        // Four quiet displays may fit, and then all of them begin to move.
        let others = self.running.iter().filter(|(other, _)| *other != name && !self.begun.iter().any(|(begun, ..)| begun == *other));
        let promised = begun.chain(others.map(|(_, need)| need.rest())).fold(0, usize::saturating_add);
        let reserve = if self.running.is_empty() { LAST_RESERVE } else { RESERVE.min(memory.total / 10) };
        let is_known = memory.free > 0;
        if !goes_on && is_known && memory.free < need.most.saturating_add(promised).saturating_add(reserve) {
            return false;
        }
        self.begun.retain(|(begun, ..)| begun != name);
        self.ended.retain(|(ended, ..)| ended != name);
        self.begun.push((name.to_owned(), need.most, now));
        self.running.insert(name.to_owned(), need);
        true
    }

    /// The first of these needs that fits.
    fn begin_with_one_of(&mut self, name: &str, needs: &[Need], memory: Memory, now: Instant) -> Option<usize> {
        needs.iter().position(|need| self.begin(name, *need, memory, now))
    }

    /// What it was promised stays promised for its three seconds, so quick openings and closings gain nothing.
    fn end(&mut self, name: &str, now: Instant) {
        if let Some(need) = self.running.remove(name) {
            self.ended.push((name.to_owned(), need.most, now));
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
    /// For the first of these needs that fits now, with its place among them. `name` is that of the service of the capture.
    pub(super) fn hold(name: String, needs: &[Need]) -> Option<(Self, usize)> {
        let fits = CAPTURES.lock().unwrap().begin_with_one_of(&name, needs, Memory::now(), Instant::now())?;
        Some((Self(name), fits))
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

    /// They take between 200 and 400 MiB, and between 40 and 90.
    const FOUR_K: Need = Need { least: 200 * MIB, most: 400 * MIB };
    const FULL_HD: Need = Need { least: 40 * MIB, most: 90 * MIB };
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn each_codec_needs_what_was_measured() {
        let mib = |vp9: Option<bool>| {
            let Need { least, most } = Need::of(3840, 2160, vp9);
            (least / MIB, most / MIB)
        };
        assert_eq!([mib(None), mib(Some(false)), mib(Some(true))], [(158, 221), (279, 358), (429, 572)]);
        // No product of a wrong size becomes a small number.
        assert_eq!(Need::of(usize::MAX, 2, Some(true)).most, usize::MAX);
        assert_eq!(Need::of(usize::MAX, 2, Some(true)).rest(), 0);
    }

    #[test]
    fn a_capture_begins_with_less_before_it_is_refused_and_goes_on_with_what_it_had() {
        let start = Instant::now();
        let with = |free: usize| Memory { total: 6_000 * MIB, free: free * MIB };
        let (colours, vp9, vp8) = (Need { least: 429 * MIB, most: 556 * MIB }, Need { least: 279 * MIB, most: 350 * MIB }, Need { least: 158 * MIB, most: 221 * MIB });
        let mut captures = Captures::default();
        let mut begin = |display: usize, free, after| {
            captures.begin_with_one_of(&format!("monitor{display}"), &[colours, vp9, vp8], with(free), start + SECOND * after)
        };
        assert_eq!([begin(0, 1_000, 0), begin(1, 700, 10), begin(2, 700, 20), begin(3, 500, 30)], [Some(0), Some(2), Some(2), None]);
        // Another viewer comes, and with him the wish for VP9. If there is no room for that, this one stays with VP8.
        captures.end("monitor2", start + SECOND * 40);
        assert_eq!(captures.begin_with_one_of("monitor2", &[vp9, vp8], with(300), start + SECOND * 41), Some(1));
    }

    /// Four displays on which nothing moves would fit. If a film begins on all of them, they would not.
    #[test]
    fn what_a_quiet_display_may_still_take_is_kept_for_it() {
        let start = Instant::now();
        let mut captures = Captures::default();
        let mut free = 1_200;
        let mut shown = 0;
        for display in 0..4 {
            let memory = Memory { total: 3_000 * MIB, free: free * MIB };
            if captures.begin(&format!("monitor{display}"), FOUR_K, memory, start + SECOND * 10 * display) {
                shown += 1;
                free -= FOUR_K.least / MIB;
            }
        }
        assert_eq!((shown, free), (2, 800), "both can still take 200, and the reserve is 256");
        assert!(free * MIB > shown * FOUR_K.rest());
        // When one is closed, there is room for another one.
        captures.end("monitor0", start + SECOND * 50);
        assert!(captures.begin("monitor3", FOUR_K, Memory { total: 3_000 * MIB, free: 1_000 * MIB }, start + SECOND * 60));
    }

    #[test]
    fn a_capture_that_does_not_fit_is_not_begun_and_the_others_go_on() {
        let start = Instant::now();
        let with = |free: usize| Memory { total: 3_000 * MIB, free: free * MIB };
        let mut captures = Captures::default();
        // All four at once, on a computer with 1,500 MiB free. None of them uses its memory yet.
        let begun: Vec<_> = (0..4).map(|display| captures.begin(&format!("monitor{display}"), FOUR_K, with(1_500), start)).collect();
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
        let memory = Memory { total: 3_000 * MIB, free: 1_500 * MIB };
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
