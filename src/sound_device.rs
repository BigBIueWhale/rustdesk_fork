//! Which sound device a stream uses. A device can go away at any time, another one can become the default, and some computers
//! get their first one only during a session, for example with a monitor that is switched on.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const LOOK_EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct DeviceWatch {
    /// The name of the device that the stream uses, and whether the stream has ended by itself.
    used: Option<(String, Arc<AtomicBool>)>,
    looked: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Advice {
    Keep,
    /// There is no device now. A stream to a device that has gone may never say so.
    Close,
    Open,
}

impl DeviceWatch {
    /// Whether it is time to look which device is there. That asks the system, so it happens seldom.
    pub(crate) fn is_due(&mut self, now: Instant) -> bool {
        let is_due = self
            .looked
            .map_or(true, |looked| now.saturating_duration_since(looked) >= LOOK_EVERY);
        if is_due {
            self.looked = Some(now);
        }
        is_due
    }

    /// Notes the device of a new stream. The stream sets the flag when it ends by itself.
    pub(crate) fn uses(&mut self, name: String) -> Arc<AtomicBool> {
        let ended = Arc::new(AtomicBool::new(false));
        self.used = Some((name, Arc::clone(&ended)));
        ended
    }

    pub(crate) fn uses_none(&mut self) {
        self.used = None;
    }

    /// What to do with the stream if `present` is the device to use now.
    pub(crate) fn advice(&self, present: Option<&str>) -> Advice {
        match (&self.used, present) {
            (None, None) => Advice::Keep,
            (Some(_), None) => Advice::Close,
            (None, Some(_)) => Advice::Open,
            (Some((name, ended)), Some(present)) => {
                if name == present && !ended.load(Ordering::Acquire) {
                    Advice::Keep
                } else {
                    Advice::Open
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_follows_the_device() {
        let mut watch = DeviceWatch::default();
        assert_eq!(watch.advice(None), Advice::Keep);
        assert_eq!(watch.advice(Some("speakers")), Advice::Open);
        let ended = watch.uses("speakers".to_owned());
        assert_eq!(watch.advice(Some("speakers")), Advice::Keep);
        assert_eq!(watch.advice(Some("headphones")), Advice::Open);
        assert_eq!(watch.advice(None), Advice::Close);

        ended.store(true, Ordering::Release);
        assert_eq!(watch.advice(Some("speakers")), Advice::Open);
        // The end of a former stream says nothing about its successor.
        let successor = watch.uses("speakers".to_owned());
        assert!(!successor.load(Ordering::Acquire));
        assert_eq!(watch.advice(Some("speakers")), Advice::Keep);

        watch.uses_none();
        assert_eq!(watch.advice(None), Advice::Keep);
        assert_eq!(watch.advice(Some("speakers")), Advice::Open);
    }

    #[test]
    fn the_system_is_asked_seldom() {
        let mut watch = DeviceWatch::default();
        let start = Instant::now();
        assert!(watch.is_due(start));
        assert!(!watch.is_due(start + LOOK_EVERY / 2));
        assert!(watch.is_due(start + LOOK_EVERY));
        assert!(!watch.is_due(start + LOOK_EVERY));
    }
}
