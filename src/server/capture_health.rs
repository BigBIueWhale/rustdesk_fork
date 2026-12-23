//! Whether the capture of each display works.
//!
//! A viewer cannot tell a screen that rests from a capture that has failed: no picture comes in either case, and the last one looks
//! alive. So the capture says here whenever it has answered, also if nothing had changed. Every session looks here once a second
//! (`Connection::tell_missing_displays`). The capture itself may hang and could not tell anybody.

use hbb_common::ResultType;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// A capture is often made anew, for example when Windows changes to another desktop, or its resolution. That is over sooner.
const FAILS_AFTER: Duration = Duration::from_secs(3);
/// The service tries again within a second. After a longer time without a try nobody had been watching.
const TRIED_WITHIN: Duration = Duration::from_secs(2);
pub(super) const FAILS: &str = "The remote computer cannot capture this display at the moment. It goes on trying.";

struct Health {
    /// When it has answered the last time, or began.
    worked: Instant,
    /// When anything was heard of it.
    heard: Instant,
    /// It is being made or captures. If it does so for long without an answer, it hangs.
    runs: bool,
    /// Why it cannot work for now.
    reason: Option<String>,
}

#[derive(Default)]
struct Captures(BTreeMap<String, Health>);

/// By the name of their service.
static CAPTURES: Mutex<Captures> = Mutex::new(Captures(BTreeMap::new()));

impl Captures {
    fn begins(&mut self, name: &str, now: Instant) {
        // Each generation of cameras has other names.
        self.0.retain(|_, capture| capture.runs || now < capture.heard + Duration::from_secs(600));
        match self.0.get_mut(name) {
            Some(capture) if capture.runs || now < capture.heard + TRIED_WITHIN => {
                capture.heard = now;
                capture.runs = true;
            }
            _ => {
                self.0.insert(name.to_owned(), Health { worked: now, heard: now, runs: true, reason: None });
            }
        }
    }

    fn works(&mut self, name: &str, now: Instant) {
        if let Some(capture) = self.0.get_mut(name) {
            *capture = Health { worked: now, heard: now, runs: true, reason: None };
        }
    }

    /// Returns whether that is new.
    fn cannot(&mut self, name: &str, reason: String, now: Instant) -> bool {
        self.0.get_mut(name).map_or(false, |capture| {
            capture.heard = now;
            capture.reason.replace(reason.clone()) != Some(reason)
        })
    }

    fn ends(&mut self, name: &str, now: Instant) {
        if let Some(capture) = self.0.get_mut(name) {
            capture.heard = now;
            capture.runs = false;
        }
    }

    fn missing(&self, name: &str, now: Instant) -> Option<String> {
        let capture = self.0.get(name)?;
        if !capture.runs && now >= capture.heard + TRIED_WITHIN {
            // Whoever watches it now has just come.
            return None;
        }
        capture.reason.clone().or_else(|| (now >= capture.worked + FAILS_AFTER).then(|| FAILS.to_owned()))
    }
}

/// Runs the capture of a service, and notes when it begins and ends. If it panics, it has not ended, and that looks like one that hangs.
pub(super) fn watch(name: &str, capture: impl FnOnce() -> ResultType<()>) -> ResultType<()> {
    CAPTURES.lock().unwrap().begins(name, Instant::now());
    let result = capture();
    CAPTURES.lock().unwrap().ends(name, Instant::now());
    result
}

/// The capture has answered, and the viewers have all that has changed so far, or it is on its way.
pub(super) fn works(name: &str) { CAPTURES.lock().unwrap().works(name, Instant::now()) }

/// It cannot work for now, and the viewers can be told why at once. Returns whether that is new.
pub(super) fn cannot(name: &str, reason: String) -> bool { CAPTURES.lock().unwrap().cannot(name, reason, Instant::now()) }

/// Why this display has no picture, or an old one.
pub(super) fn missing(name: &str) -> Option<String> { CAPTURES.lock().unwrap().missing(name, Instant::now()) }

#[cfg(test)]
mod tests {
    use super::*;

    struct Service {
        captures: Captures,
        start: Instant,
    }

    impl Service {
        fn at(&self, seconds: f64) -> Instant { self.start + Duration::from_secs_f64(seconds) }
        fn missing(&self, seconds: f64) -> bool { self.captures.missing("monitor0", self.at(seconds)).is_some() }
        fn begins(&mut self, seconds: f64) { let now = self.at(seconds); self.captures.begins("monitor0", now); }
        fn works(&mut self, seconds: f64) { let now = self.at(seconds); self.captures.works("monitor0", now); }
        fn ends(&mut self, seconds: f64) { let now = self.at(seconds); self.captures.ends("monitor0", now); }
    }

    fn service() -> Service { Service { captures: Captures::default(), start: Instant::now() } }

    #[test]
    fn a_capture_that_fails_again_and_again_is_told_after_three_seconds() {
        let mut service = service();
        assert!(!service.missing(0.0), "nobody has watched it yet");
        service.begins(0.0);
        service.works(10.0);
        // A screen that rests for an hour.
        for second in 11..3_600 { service.works(f64::from(second)); }
        assert!(!service.missing(3_600.0));
        // Windows changes to another desktop, and the next try works.
        service.ends(3_600.1);
        service.begins(3_601.2);
        assert!(!service.missing(3_601.3));
        service.works(3_601.4);
        // Now each try fails, with a second between them.
        for second in 0..10 {
            service.begins(3_602.0 + f64::from(second));
            service.ends(3_602.1 + f64::from(second));
            assert_eq!(service.missing(3_602.5 + f64::from(second)), second >= 2, "{second}");
        }
        // And one works.
        service.begins(3_612.0);
        assert!(service.missing(3_612.1), "it has not answered yet");
        service.works(3_612.2);
        assert!(!service.missing(3_612.3));
    }

    #[test]
    fn a_capture_that_hangs_is_told_wherever_it_hangs() {
        for works_before in [false, true] {
            let mut service = service();
            service.begins(0.0);
            if works_before { service.works(1.0); }
            assert!(!service.missing(2.9));
            assert!(service.missing(4.1) && service.missing(1_000.0));
        }
    }

    #[test]
    fn whoever_comes_to_a_display_that_nobody_watched_is_told_nothing_wrong() {
        let mut service = service();
        for ends_with_failures in [false, true] {
            service.begins(0.0);
            if !ends_with_failures { service.works(1.0); }
            service.ends(5.0);
            // Between his coming and the first try.
            assert!(!service.missing(500.0));
            service.begins(500.1);
            assert!(!service.missing(502.0));
            service.works(502.1);
            service = self::service();
        }
        // He comes back at once.
        service.begins(0.0);
        service.works(1.0);
        service.ends(1.0);
        assert!(!service.missing(2.5));
        service.begins(2.5);
        assert!(!service.missing(2.6));
    }

    #[test]
    fn a_reason_is_told_at_once_and_goes_with_the_first_answer() {
        let mut service = service();
        service.begins(0.0);
        let (now, reason) = (service.at(0.1), || "There is not enough memory".to_owned());
        assert!(service.captures.cannot("monitor0", reason(), now));
        assert!(!service.captures.cannot("monitor0", reason(), now), "the log has it already");
        assert_eq!(service.captures.missing("monitor0", now), Some(reason()));
        service.ends(5.1);
        service.begins(5.2);
        assert_eq!(service.captures.missing("monitor0", service.at(5.3)), Some(reason()));
        service.works(5.4);
        assert!(!service.missing(5.5));
        // Generations of cameras do not fill the memory.
        for generation in 0..1_000 {
            let name = format!("camera{generation}-0");
            let now = service.at(10.0 + f64::from(generation) * 10.0);
            service.captures.begins(&name, now);
            service.captures.ends(&name, now);
        }
        assert!(service.captures.0.len() < 70);
    }
}
