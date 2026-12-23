//! The decisions of the cover that do not depend on Windows.

/// Desktops that every interactive session has: the user's own, and the secure one that shows UAC
/// prompts, the lock screen and the Ctrl+Alt+Del screen. Both are covered before the cover reports
/// that it is ready.
pub const STANDING_DESKTOPS: [&str; 2] = ["Default", "Winlogon"];

/// Desktop names are compared as Windows compares them.
pub fn same_desktop(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

/// Whether a desktop needs a cover of its own while it is on the screens, for example the private
/// desktop of a password manager or a locked screen saver.
pub fn needs_visiting_cover(desktop: &str) -> bool {
    !STANDING_DESKTOPS
        .iter()
        .any(|standing| same_desktop(desktop, standing))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn intersects(&self, other: &Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Change {
    pub missing: Vec<Rect>,
    pub stale: Vec<Rect>,
}

/// What turns the covered rectangles into the present screens. Mirrored screens share a rectangle
/// and therefore a cover.
pub fn reconcile(covered: &[Rect], screens: &[Rect]) -> Change {
    let mut missing: Vec<Rect> = Vec::new();
    for screen in screens {
        if !screen.is_empty() && !covered.contains(screen) && !missing.contains(screen) {
            missing.push(*screen);
        }
    }
    let stale = covered
        .iter()
        .filter(|cover| !screens.contains(cover))
        .copied()
        .collect();
    Change { missing, stale }
}

/// The band of topmost windows whose process has the UIAccess flag. Windows sorts windows into bands
/// and never mixes them; an ordinary topmost window is below the Start menu, notifications and Task
/// Manager, and this band is above them all.
pub const HIGHEST_BAND: u32 = 2;

/// What a window above the cover says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Above {
    /// It shares the band, so another program put it there, and the cover can go back on top.
    Competitor,
    /// Windows itself ranks it higher, and nothing the cover does can change that.
    HigherBand,
}

/// Blames Windows only on evidence: an unknown band proves nothing.
pub fn judge_above(cover_band: Option<u32>, other_band: Option<u32>) -> Above {
    match (cover_band, other_band) {
        (Some(cover), Some(other)) if cover != other => Above::HigherBand,
        _ => Above::Competitor,
    }
}

/// Judges repeated checks. A failure counts four times as much as a success, so a window that comes
/// back again and again is noticed although the cover wins in between. Separate losses are counted
/// as well, because each of them shows something, however rare they are among many checks.
pub struct Tally {
    score: u32,
    limit: u32,
    is_failing: bool,
    /// Checks since each recent loss began, oldest first.
    ages_of_losses: Vec<u32>,
}

impl Tally {
    const FAILURE: u32 = 4;
    const SUCCESS: u32 = 1;
    const MOST_LOSSES: usize = 10;
    /// One minute at ten checks a second.
    const LOSSES_COUNT_FOR: u32 = 600;

    /// Is exhausted by this many failures in a row.
    pub fn new(failures_in_a_row: u32) -> Self {
        Self {
            score: 0,
            limit: failures_in_a_row.saturating_mul(Self::FAILURE),
            is_failing: false,
            ages_of_losses: Vec::new(),
        }
    }

    /// Records one check and returns whether too many have failed.
    pub fn exhausted_after(&mut self, succeeded: bool) -> bool {
        self.score = if succeeded {
            self.score.saturating_sub(Self::SUCCESS)
        } else {
            self.score.saturating_add(Self::FAILURE).min(self.limit)
        };
        for age in &mut self.ages_of_losses {
            *age += 1;
        }
        self.ages_of_losses
            .retain(|age| *age < Self::LOSSES_COUNT_FOR);
        if !succeeded && !self.is_failing {
            self.ages_of_losses.push(0);
        }
        self.is_failing = !succeeded;
        self.score >= self.limit || self.ages_of_losses.len() >= Self::MOST_LOSSES
    }
}

/// Notices that another thread has stopped counting. It measures the silence in its own checks, so a
/// suspended computer does not look like a stopped thread.
pub struct Listener {
    heard: u32,
    silent_for: u32,
}

impl Listener {
    const LONGEST_SILENCE: u32 = 30;

    pub fn new() -> Self {
        Self {
            heard: 0,
            silent_for: 0,
        }
    }

    /// Records the other thread's present count. Zero means that it has not started to count.
    pub fn is_silent_after(&mut self, count: u32) -> bool {
        if count == 0 || count != self.heard {
            self.heard = count;
            self.silent_for = 0;
        } else {
            self.silent_for = self.silent_for.saturating_add(1);
        }
        self.silent_for >= Self::LONGEST_SILENCE
    }
}

/// One key, as Windows reports it to the cover.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// The virtual key.
    pub code: u16,
    pub is_down: bool,
    /// The server has typed it for the viewer.
    pub is_of_viewer: bool,
}

const CONTROL: u16 = 0x11;

/// The way out for the person at the machine: Ctrl+P. What the viewer types is meant for the programs, and
/// printing something must not show the screens.
#[derive(Default)]
pub struct WayOut {
    is_control_down: bool,
}

impl WayOut {
    /// Takes the next key and returns whether the person wants to see the screens.
    pub fn is_taken(&mut self, key: Key) -> bool {
        if key.is_of_viewer {
            return false;
        }
        if key.code == CONTROL {
            self.is_control_down = key.is_down;
        }
        self.is_control_down && key.is_down && key.code == u16::from(b'P')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_person_at_the_machine_takes_the_way_out() {
        let key = |code, is_down, is_of_viewer| Key { code, is_down, is_of_viewer };
        let p = u16::from(b'P');
        for (is_control_of_viewer, is_p_of_viewer) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut way_out = WayOut::default();
            assert!(!way_out.is_taken(key(p, true, is_p_of_viewer)), "P alone");
            assert!(!way_out.is_taken(key(CONTROL, true, is_control_of_viewer)));
            let taken = way_out.is_taken(key(p, true, is_p_of_viewer));
            assert_eq!(taken, !is_control_of_viewer && !is_p_of_viewer);
            assert!(!way_out.is_taken(key(p, false, is_p_of_viewer)));
            assert!(!way_out.is_taken(key(CONTROL, false, is_control_of_viewer)));
            assert!(!way_out.is_taken(key(p, true, false)), "Ctrl is up again");
        }
        // The viewer types while the person holds Ctrl.
        let mut way_out = WayOut::default();
        for taken in [
            way_out.is_taken(key(CONTROL, true, false)),
            way_out.is_taken(key(CONTROL, true, true)),
            way_out.is_taken(key(CONTROL, false, true)),
        ] {
            assert!(!taken);
        }
        assert!(way_out.is_taken(key(p, true, false)));
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn only_a_screen_shown_outside_the_standing_desktops_needs_a_visit() {
        for desktop in ["Default", "default", "Winlogon", "WINLOGON"] {
            assert!(!needs_visiting_cover(desktop), "{desktop}");
        }
        for desktop in ["Screen-saver", "Disconnect", "PrivateDesktop1", ""] {
            assert!(needs_visiting_cover(desktop), "{desktop}");
        }
    }

    #[test]
    fn a_window_beside_a_screen_or_without_area_does_not_overlay_it() {
        let screen = rect(0, 0, 1920, 1080);
        assert!(screen.intersects(&rect(1919, 1079, 2000, 1200)));
        assert!(screen.intersects(&rect(-50, -50, 5000, 5000)));
        assert!(!screen.intersects(&rect(1920, 0, 3840, 1080)));
        assert!(!screen.intersects(&rect(0, 1080, 1920, 1120)));
        assert!(!screen.intersects(&rect(10, 10, 10, 500)));
        assert!(!rect(5, 5, 5, 5).intersects(&screen));
    }

    #[test]
    fn only_a_window_of_another_band_is_blamed_on_windows() {
        let cover = Some(HIGHEST_BAND);
        assert_eq!(judge_above(cover, Some(18)), Above::HigherBand);
        // The On-Screen Keyboard and Magnifier share the band of the cover.
        assert_eq!(judge_above(cover, cover), Above::Competitor);
        assert_eq!(judge_above(cover, None), Above::Competitor);
        assert_eq!(judge_above(None, Some(18)), Above::Competitor);
    }

    #[test]
    fn a_layout_change_replaces_exactly_the_screens_that_changed() {
        let main = rect(0, 0, 1920, 1080);
        let left = rect(-1280, 0, 0, 1024);
        let resized = rect(0, 0, 2560, 1440);

        assert_eq!(
            reconcile(&[], &[main, left]),
            Change {
                missing: vec![main, left],
                stale: vec![]
            }
        );
        assert_eq!(
            reconcile(&[main, left], &[left, main]),
            Change {
                missing: vec![],
                stale: vec![]
            }
        );
        assert_eq!(
            reconcile(&[main, left], &[resized, left]),
            Change {
                missing: vec![resized],
                stale: vec![main]
            }
        );
        assert_eq!(
            reconcile(&[main, left], &[main]),
            Change {
                missing: vec![],
                stale: vec![left]
            }
        );
    }

    #[test]
    fn mirrored_screens_share_one_cover_and_an_empty_screen_has_none() {
        let main = rect(0, 0, 1920, 1080);
        assert_eq!(
            reconcile(&[], &[main, main, rect(0, 0, 0, 0)]).missing,
            vec![main]
        );
    }

    /// Number of checks until the tally is exhausted, or `None` within a minute of checks.
    fn exhausted_at(mut tally: Tally, succeeds: impl Fn(u32) -> bool) -> Option<u32> {
        (1..=600).find(|check| tally.exhausted_after(succeeds(*check)))
    }

    #[test]
    fn a_lasting_failure_is_reported_after_the_given_run() {
        assert_eq!(exhausted_at(Tally::new(20), |_| false), Some(20));
        assert_eq!(exhausted_at(Tally::new(20), |_| true), None);
    }

    #[test]
    fn a_window_that_keeps_coming_back_is_reported_although_the_cover_wins_in_between() {
        // Two failures, two successes, and so on: too often lost before ten separate losses.
        let half_of_the_time = exhausted_at(Tally::new(5), |check| check % 4 < 2);
        assert!(half_of_the_time.unwrap() < 36, "{half_of_the_time:?}");
        // Every second check: the tenth separate loss.
        assert_eq!(
            exhausted_at(Tally::new(20), |check| check % 2 == 0),
            Some(19)
        );
    }

    #[test]
    fn the_tenth_separate_loss_within_a_minute_is_reported() {
        // One short loss every five seconds, and one every minute and a half.
        assert_eq!(
            exhausted_at(Tally::new(20), |check| check % 50 != 1),
            Some(451)
        );
        let mut tally = Tally::new(20);
        assert!((1..=20_000).all(|check: u32| !tally.exhausted_after(check % 900 != 1)));
    }

    #[test]
    fn one_long_loss_is_one_loss() {
        let mut tally = Tally::new(20);
        for _ in 0..19 {
            assert!(!tally.exhausted_after(false));
        }
        assert!(!tally.exhausted_after(true));
        assert_eq!(tally.ages_of_losses.len(), 1);
    }

    #[test]
    fn a_thread_that_stops_counting_is_noticed_and_a_counting_one_is_not() {
        let mut listener = Listener::new();
        for _ in 0..100 {
            assert!(!listener.is_silent_after(0), "it has not started");
        }
        for count in 1..100 {
            assert!(!listener.is_silent_after(count));
        }
        let noticed = (1..=100).find(|_| listener.is_silent_after(99));
        assert_eq!(noticed, Some(Listener::LONGEST_SILENCE));
        assert!(!listener.is_silent_after(100), "it counts again");
    }
}
