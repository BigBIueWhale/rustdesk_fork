//! Decides which clip on this phone may go to which viewer session.
//!
//! Android shows an app the clipboard only while the app has the focus. The viewer therefore looks
//! when the user returns to it, and what it finds may be older than the session: a password that was
//! copied to log in, for example. A clip belongs to a session only if the user copied it after that
//! session had logged in with its clipboard on. It is then kept for that session alone.
//!
//! A clip is identified by the time at which it was copied, which Android records for every clip, so
//! deciding needs no copy of its content.

/// `S` is one connection round with the permissions it had when it was opened. `C` is a clip.
pub(crate) struct ViewerClip<S, C> {
    /// Oldest first. The user looks at the newest one.
    open: Vec<OpenSession<S>>,
    /// The clip that waits to be sent, and the session it was read for.
    waiting: Option<(u64, C)>,
    /// When the clip was copied that was last visible, whether or not a session was open.
    last_visible: Option<i64>,
    last_id: u64,
}

struct OpenSession<S> {
    id: u64,
    session: S,
    opened_at: i64,
    /// When the clip was copied that was last visible before the session opened.
    older: Option<i64>,
    /// When the clip that was last seen on the phone was copied, once any was seen. It is either
    /// older than the session or already handled.
    seen: Option<i64>,
}

impl<S, C> ViewerClip<S, C> {
    pub(crate) const fn new() -> Self {
        Self {
            open: Vec::new(),
            waiting: None,
            last_visible: None,
            last_id: 0,
        }
    }
}

impl<S: PartialEq, C> ViewerClip<S, C> {
    /// Remembers that a clip copied at `copied_at` was visible.
    pub(crate) fn note(&mut self, copied_at: i64) {
        self.last_visible = Some(copied_at);
    }

    /// Whether the open sessions are exactly those in `allowed`.
    pub(crate) fn follows(&self, allowed: &[S]) -> bool {
        self.open.len() == allowed.len()
            && self.open.iter().all(|open| allowed.contains(&open.session))
    }

    /// Closes every session that is not in `allowed`, and forgets a clip that waits for one of them.
    pub(crate) fn keep_only(&mut self, allowed: &[S]) {
        self.open.retain(|open| allowed.contains(&open.session));
        let owner = self.waiting.as_ref().map(|(id, _)| *id);
        if !self.open.iter().any(|open| Some(open.id) == owner) {
            self.waiting = None;
        }
    }

    /// Opens `session` at the time `now`, unless it is open already.
    ///
    /// `clip_on_phone` is when the clip that the app can see now was copied. `None` means that the
    /// clipboard is empty or hidden from the app.
    pub(crate) fn open(&mut self, session: S, clip_on_phone: Option<i64>, now: i64) {
        if self.open.iter().any(|open| open.session == session) {
            return;
        }
        self.last_id += 1;
        self.open.push(OpenSession {
            id: self.last_id,
            session,
            opened_at: now,
            older: self.last_visible,
            seen: clip_on_phone,
        });
        self.last_visible = clip_on_phone.or(self.last_visible);
    }

    /// The session to read the clip for that was copied at `copied_at`, if it belongs to one.
    pub(crate) fn admit(&mut self, copied_at: i64, now: i64) -> Option<u64> {
        self.note(copied_at);
        let newest = self.open.last_mut()?;
        let belongs = match newest.seen {
            // The clipboard holds one clip, so another than the one seen before was copied later.
            Some(seen) => copied_at != seen,
            // Nothing was visible when the session opened. Unless the clip is known from before, only
            // the clock tells its age, and a time in the future shows that the clock was set back.
            None => {
                Some(copied_at) != newest.older && copied_at > newest.opened_at && copied_at <= now
            }
        };
        if !belongs {
            newest.seen = Some(copied_at);
            return None;
        }
        Some(newest.id)
    }

    /// Keeps `clip` until [`Self::take`], if the session it was read for is still open.
    pub(crate) fn store(&mut self, id: u64, copied_at: i64, clip: C) -> bool {
        if !self.open.iter().any(|open| open.id == id) {
            return false;
        }
        for open in &mut self.open {
            open.seen = Some(copied_at);
        }
        self.waiting = Some((id, clip));
        true
    }

    /// The waiting clip and the one session that may get it.
    pub(crate) fn take(&mut self) -> Option<(&S, C)> {
        let (id, clip) = self.waiting.take()?;
        let open = self.open.iter().find(|open| open.id == id)?;
        Some((&open.session, clip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session is a host and the number of its connection round.
    type Session = (&'static str, u32);
    const A: Session = ("host A", 1);
    const B: Session = ("host B", 1);

    /// What the phone does when the user returns to the app: `clip` was copied at `copied_at`.
    fn look(
        state: &mut ViewerClip<Session, &'static str>,
        clip: &'static str,
        copied_at: i64,
        now: i64,
    ) -> Option<(Session, &'static str)> {
        let id = state.admit(copied_at, now)?;
        assert!(state.store(id, copied_at, clip));
        state.take().map(|(session, clip)| (*session, clip))
    }

    #[test]
    fn a_password_copied_for_a_failed_login_reaches_nobody() {
        let mut state = ViewerClip::new();
        // Host A refuses the login, so no session opens while the password is on the phone.
        assert_eq!(look(&mut state, "password of A", 100, 110), None);
        // Host B lets the user in, first with the app in front and then with it out of sight.
        state.open(B, Some(100), 200);
        assert_eq!(look(&mut state, "password of A", 100, 210), None);
        state.keep_only(&[]);
        state.open(B, None, 300);
        assert_eq!(look(&mut state, "password of A", 100, 310), None);
        assert_eq!(look(&mut state, "password of A", 100, 320), None);
        // What the user copies during the session is sent, once.
        assert_eq!(look(&mut state, "text", 400, 410), Some((B, "text")));
        assert_eq!(look(&mut state, "text", 400, 420), None);
        // Copying the same text again is a new clip.
        assert_eq!(look(&mut state, "text", 500, 510), Some((B, "text")));
    }

    #[test]
    fn a_first_clip_is_sent_when_the_clipboard_was_empty_at_login() {
        let mut state = ViewerClip::new();
        state.open(A, None, 100);
        assert_eq!(look(&mut state, "text", 101, 110), Some((A, "text")));
    }

    #[test]
    fn a_clip_of_uncertain_age_is_not_sent() {
        for (copied_at, now) in [(99, 110), (100, 110), (150, 110)] {
            let mut state = ViewerClip::new();
            state.open(A, None, 100);
            assert_eq!(look(&mut state, "old", copied_at, now), None);
            // Not later either, when the clock has passed the time of the clip.
            assert_eq!(look(&mut state, "old", copied_at, 200), None);
            assert_eq!(look(&mut state, "new", 201, 202), Some((A, "new")));
        }
        // Once a clip was seen, the order of two clips no longer depends on the clock.
        let mut state = ViewerClip::new();
        state.open(A, Some(100), 101);
        assert_eq!(
            look(&mut state, "clock set back", 50, 60),
            Some((A, "clock set back"))
        );
    }

    #[test]
    fn a_clip_seen_before_the_login_is_known_even_when_the_clock_was_set_back() {
        let mut state = ViewerClip::new();
        // The user returns with a password before the login. Then the clock is set back.
        assert_eq!(look(&mut state, "password", 500, 501), None);
        state.open(A, None, 100);
        assert_eq!(look(&mut state, "password", 500, 600), None);
        assert_eq!(look(&mut state, "text", 610, 611), Some((A, "text")));

        let mut state = ViewerClip::new();
        state.note(500);
        state.open(A, None, 100);
        assert_eq!(look(&mut state, "password", 500, 600), None);
    }

    #[test]
    fn a_waiting_clip_ends_with_its_connection() {
        let mut state = ViewerClip::new();
        state.open(A, None, 100);
        let first = state.admit(110, 111).unwrap();
        assert!(state.store(first, 110, "text"));
        // The connection drops and is made again before the clip was sent.
        let again = ("host A", 2);
        state.keep_only(&[again]);
        assert!(state.take().is_none());
        state.open(again, Some(110), 200);
        assert_eq!(look(&mut state, "text", 110, 210), None);
        // A clip that was being read for the first connection does not reach the second.
        assert!(!state.store(first, 220, "late"));
        assert!(state.take().is_none());
    }

    #[test]
    fn turning_the_clipboard_off_forgets_what_was_copied_until_it_is_on_again() {
        let mut state = ViewerClip::new();
        state.open(A, None, 100);
        let id = state.admit(110, 111).unwrap();
        assert!(state.store(id, 110, "waiting"));
        state.keep_only(&[]);
        assert!(state.take().is_none());
        assert_eq!(state.admit(120, 121), None);
        state.open(A, Some(120), 130);
        assert_eq!(look(&mut state, "copied while off", 120, 131), None);
        assert_eq!(look(&mut state, "text", 140, 141), Some((A, "text")));
    }

    #[test]
    fn repeated_notices_about_an_open_session_change_nothing() {
        let mut state = ViewerClip::new();
        state.open(A, Some(100), 101);
        // The user has copied something that was not looked at yet.
        assert!(state.follows(&[A]));
        state.keep_only(&[A]);
        state.open(A, Some(110), 111);
        assert_eq!(look(&mut state, "text", 110, 112), Some((A, "text")));
        for others in [&[][..], &[B], &[A, B]] {
            assert!(!state.follows(others));
        }
    }

    #[test]
    fn a_clip_goes_to_one_of_two_sessions_and_never_to_the_other() {
        let mut state = ViewerClip::new();
        state.open(A, Some(90), 100);
        state.open(B, Some(90), 200);
        assert_eq!(look(&mut state, "for B", 210, 211), Some((B, "for B")));
        // B ends with a clip that was not sent yet. The user is back at A.
        let id = state.admit(220, 221).unwrap();
        assert!(state.store(id, 220, "waiting for B"));
        state.keep_only(&[A]);
        assert!(state.take().is_none());
        assert_eq!(look(&mut state, "waiting for B", 220, 222), None);
        assert_eq!(look(&mut state, "for A", 230, 231), Some((A, "for A")));
    }

    #[test]
    fn a_newer_clip_replaces_the_one_that_waits() {
        let mut state = ViewerClip::new();
        state.open(A, None, 100);
        for (clip, copied_at) in [("first", 110), ("second", 120)] {
            let id = state.admit(copied_at, copied_at).unwrap();
            assert!(state.store(id, copied_at, clip));
        }
        assert_eq!(state.take().map(|(_, clip)| clip), Some("second"));
        assert!(state.take().is_none());
    }
}
