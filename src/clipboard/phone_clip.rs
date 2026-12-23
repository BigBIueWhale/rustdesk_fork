//! Decides whether the clip on this phone is for the viewers that control it.

/// Android records for every clip when it was copied, so telling clips apart needs no content.
pub(crate) struct PhoneClip {
    /// A viewer copied something then, or came. The phone's older clip must not replace that, also if it
    /// was a picture or a file, which a phone does not take.
    since: i64,
    /// The same for the viewer that has asked last. What was copied before it came counts, too, if its own clip
    /// is older than that.
    asked_since: i64,
    sent: Option<i64>,
}

impl PhoneClip {
    pub(crate) fn new(now: i64) -> Self {
        Self { since: now, asked_since: now, sent: None }
    }

    pub(crate) fn viewer_copied(&mut self, now: i64) {
        self.since = now;
        self.asked_since = now;
    }

    /// A viewer asks. Its own clip is at least `age` milliseconds old, if it has said that.
    pub(crate) fn viewer_asks(&mut self, now: i64, age: Option<u64>) {
        let copied = age.map(|age| now.saturating_sub(i64::try_from(age).unwrap_or(i64::MAX)));
        self.asked_since = copied.map_or(self.since, |copied| copied.min(self.since));
    }

    /// `peer_clip` is the number of a clip that a viewer has put on this phone, or 0.
    pub(crate) fn is_news(&self, copied_at: i64, peer_clip: i64) -> bool {
        peer_clip == 0 && copied_at >= self.asked_since && self.sent != Some(copied_at)
    }

    pub(crate) fn sent(&mut self, copied_at: i64) {
        self.sent = Some(copied_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewers_get_each_clip_that_was_copied_here_once() {
        let mut phone = PhoneClip::new(100);
        assert!(!phone.is_news(99, 0), "a clip from before the first viewer was sent");
        for copied_at in [100, 150, 151] {
            assert!(phone.is_news(copied_at, 0));
            phone.sent(copied_at);
            assert!(!phone.is_news(copied_at, 0), "a clip was sent twice");
        }
    }

    #[test]
    fn what_a_viewer_has_brought_is_not_sent_back() {
        let phone = PhoneClip::new(100);
        assert!(!phone.is_news(150, 7));
    }

    #[test]
    fn the_newest_copy_wins() {
        let mut phone = PhoneClip::new(100);
        phone.viewer_copied(200);
        assert!(!phone.is_news(150, 0), "an old text would replace a newer picture");
        assert!(phone.is_news(250, 0));
    }

    #[test]
    fn a_clip_from_before_the_viewer_counts_if_that_has_an_older_one() {
        let mut phone = PhoneClip::new(1000);
        // Its clip is 300 old, and then 700.
        phone.viewer_asks(1100, Some(300));
        assert!(phone.is_news(900, 0) && !phone.is_news(700, 0));
        phone.viewer_asks(1100, Some(700));
        assert!(phone.is_news(700, 0));
        // It has none.
        phone.viewer_asks(1100, Some(u64::MAX));
        assert!(phone.is_news(1, 0) && !phone.is_news(1, 7));
        phone.sent(1);
        assert!(!phone.is_news(1, 0));
        // An earlier version says nothing, and neither one gets less than what was copied since it came.
        for age in [None, Some(0), Some(100)] {
            phone.viewer_asks(1100, age);
            assert!(phone.is_news(1000, 0) && !phone.is_news(999, 0));
        }
        phone.viewer_asks(1100, Some(700));
        phone.viewer_copied(1200);
        assert!(!phone.is_news(1100, 0));
    }
}
