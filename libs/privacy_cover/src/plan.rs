//! The decisions of the cover that do not depend on Windows.

/// Desktops that every interactive session has: the user's own, and the secure one that shows UAC
/// prompts, the lock screen and the Ctrl+Alt+Del screen. Both are covered before the cover reports
/// that it is ready. `Default` is first: Ctrl+P works only there.
pub const STANDING_DESKTOPS: [&str; 2] = ["Default", "Winlogon"];

/// Shown for a disconnected session, which has no screen.
const DISCONNECTED_DESKTOP: &str = "Disconnect";

/// Desktop names are compared as Windows compares them.
pub fn same_desktop(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

/// Whether a desktop needs a cover of its own while it is on the screens, for example the private
/// desktop of a password manager or a locked screen saver.
pub fn needs_visiting_cover(desktop: &str) -> bool {
    !same_desktop(desktop, DISCONNECTED_DESKTOP)
        && !STANDING_DESKTOPS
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

/// Tolerates a short run of failed checks. One success starts the count again.
pub struct Patience {
    failures: u32,
    limit: u32,
}

impl Patience {
    pub fn new(limit: u32) -> Self {
        Self { failures: 0, limit }
    }

    /// Records one check and returns whether the run of failures has become too long.
    pub fn exhausted_after(&mut self, succeeded: bool) -> bool {
        self.failures = if succeeded {
            0
        } else {
            self.failures.saturating_add(1)
        };
        self.failures >= self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for desktop in ["Default", "default", "Winlogon", "WINLOGON", "Disconnect"] {
            assert!(!needs_visiting_cover(desktop), "{desktop}");
        }
        for desktop in ["Screen-saver", "PrivateDesktop1", "Default2", ""] {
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

    #[test]
    fn only_an_unbroken_run_of_failures_exhausts_patience() {
        let mut patience = Patience::new(3);
        assert!(!patience.exhausted_after(false));
        assert!(!patience.exhausted_after(false));
        assert!(!patience.exhausted_after(true));
        assert!(!patience.exhausted_after(false));
        assert!(!patience.exhausted_after(false));
        assert!(patience.exhausted_after(false));
        assert!(patience.exhausted_after(false));
        assert!(!patience.exhausted_after(true));
    }
}
