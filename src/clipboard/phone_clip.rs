//! Decides whether the clip on this phone is for the viewers that control it.

/// Android records for every clip when it was copied, so telling clips apart needs no content.
pub(crate) struct PhoneClip {
    /// A viewer copied something then, or came. The phone's older clip must not replace that, also if it
    /// was a picture or a file, which a phone does not take.
    since: i64,
    sent: Option<i64>,
}

impl PhoneClip {
    pub(crate) fn new(now: i64) -> Self {
        Self { since: now, sent: None }
    }

    pub(crate) fn viewer_copied(&mut self, now: i64) {
        self.since = now;
    }

    /// `peer_clip` is the number of a clip that a viewer has put on this phone, or 0.
    pub(crate) fn is_news(&self, copied_at: i64, peer_clip: i64) -> bool {
        peer_clip == 0 && copied_at >= self.since && self.sent != Some(copied_at)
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
}
