use hbb_common::tokio::time::{Duration, Instant};

/// With its first picture the viewer closes every message that it shows, and three seconds later it tells
/// that privacy mode is on, in the place of any other message.
const AFTER_PICTURE: Duration = Duration::from_secs(5);

/// When to tell the viewer something that has to stay on its screen.
#[derive(Default)]
pub(super) struct AfterPicture {
    is_wanted: bool,
    shown_since: Option<Instant>,
}

impl AfterPicture {
    pub(super) fn want(&mut self) {
        self.is_wanted = true;
    }

    pub(super) fn picture_shown(&mut self, now: Instant) {
        self.shown_since.get_or_insert(now);
    }

    /// Whether it is time. That is so only once.
    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        let is_due = self.is_wanted && self.shown_since.map_or(false, |since| now >= since + AFTER_PICTURE);
        self.is_wanted &= !is_due;
        is_due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_waits_for_the_first_picture_and_comes_once() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut message = AfterPicture::default();
        message.want();
        assert!(!message.take_due(after(60)), "the first picture would close it");
        for seconds in 60..64 {
            message.picture_shown(after(seconds));
            assert!(!message.take_due(after(seconds)));
        }
        assert!(message.take_due(after(65)));
        assert!(!message.take_due(after(66)));

        let mut nothing = AfterPicture::default();
        nothing.picture_shown(start);
        assert!(!nothing.take_due(after(60)));
    }
}
