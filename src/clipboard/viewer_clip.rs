//! Decides which viewer sessions get the clip that is on this phone.
//!
//! What is on the phone goes to every logged-in session whose clipboard is on, whenever it was
//! copied: when the session opens and when the user returns to the app. Android shows an app the
//! clipboard only while the app has the focus, so these are the moments at which it can be read.
//!
//! A clip is identified by the time at which it was copied, which Android records for every clip, so
//! deciding needs no copy of its content.

use std::time::{Duration, Instant};

/// A clip that was handed to a connection this long before the connection ended has arrived. The
/// viewer gives up a silent connection after 30 seconds (`io_loop.rs`), so whatever it handed over in
/// that time may be lost.
const ARRIVED_AFTER: Duration = Duration::from_secs(45);
/// Viewers whose last clip is remembered. A phone shows one at a time.
const REMEMBERED_VIEWERS: usize = 8;

/// One logged-in connection round of a viewer.
pub(crate) trait Round: PartialEq {
    /// The viewer that the round belongs to. It stays the same when the viewer reconnects.
    fn viewer(&self) -> u64;
    fn peer(&self) -> &str;
}

/// `C` is the content of a clip.
pub(crate) struct ViewerClip<R, C> {
    open: Vec<OpenRound<R>>,
    /// The rounds that the clip is for that is being read now.
    reading: Vec<u64>,
    waiting: Option<Waiting<C>>,
    handed: Vec<Handed>,
    peer_clip: Option<PeerClip>,
    last_id: u64,
}

struct OpenRound<R> {
    id: u64,
    round: R,
    /// When the clip was copied that this round got last.
    had: Option<i64>,
}

struct Waiting<C> {
    copied_at: i64,
    rounds: Vec<u64>,
    content: C,
}

/// The last clip that a peer put on this phone, and who was connected then.
struct PeerClip {
    number: i64,
    rounds: Vec<u64>,
    peers: Vec<String>,
}

/// The last clip that a viewer got.
struct Handed {
    viewer: u64,
    copied_at: i64,
    at: Instant,
    round_ended: Option<Instant>,
}

impl Handed {
    fn has_arrived(&self) -> bool {
        self.round_ended.map_or(true, |end| {
            end.saturating_duration_since(self.at) > ARRIVED_AFTER
        })
    }
}

impl<R, C> ViewerClip<R, C> {
    pub(crate) const fn new() -> Self {
        Self {
            open: Vec::new(),
            reading: Vec::new(),
            waiting: None,
            handed: Vec::new(),
            peer_clip: None,
            last_id: 0,
        }
    }
}

impl<R: Round, C> ViewerClip<R, C> {
    /// Makes `allowed` the open rounds. Returns whether one of them is new, so that the clip on the
    /// phone should be offered to it.
    pub(crate) fn follow(&mut self, allowed: Vec<R>, now: Instant) -> bool {
        let handed = &mut self.handed;
        self.open.retain(|open| {
            let stays = allowed.contains(&open.round);
            if !stays {
                for handed in handed.iter_mut() {
                    if handed.viewer == open.round.viewer() {
                        handed.round_ended.get_or_insert(now);
                    }
                }
            }
            stays
        });
        let open = &self.open;
        if self
            .waiting
            .as_ref()
            .is_some_and(|waiting| !open.iter().any(|open| waiting.rounds.contains(&open.id)))
        {
            self.waiting = None;
        }
        let before = self.last_id;
        for round in allowed {
            if !self.open.iter().any(|open| open.round == round) {
                self.last_id += 1;
                self.open.push(OpenRound {
                    id: self.last_id,
                    round,
                    had: None,
                });
            }
        }
        self.last_id != before
    }

    /// Whether to read the clip that was copied at `copied_at`, because a round should get it.
    ///
    /// `peer_clip` is the number of a clip that a peer put on this phone, or 0. `returned` says that
    /// the user has returned to the app. Otherwise a round has just opened.
    pub(crate) fn admit(&mut self, copied_at: i64, peer_clip: i64, returned: bool) -> bool {
        let peer_clip = self
            .peer_clip
            .as_ref()
            .filter(|last| last.number == peer_clip);
        self.reading = self
            .open
            .iter()
            .filter(|open| {
                let came_from_there = peer_clip.is_some_and(|clip| clip.rounds.contains(&open.id));
                if open.had == Some(copied_at) || came_from_there {
                    return false;
                }
                // After a reconnect the peer may hold something newer. So a clip that it already has
                // goes there again only when the user returns to the app.
                let peer_has_it = peer_clip
                    .is_some_and(|clip| clip.peers.iter().any(|peer| peer == open.round.peer()))
                    || self.handed.iter().any(|handed| {
                        handed.viewer == open.round.viewer()
                            && handed.copied_at == copied_at
                            && handed.has_arrived()
                    });
                returned || !peer_has_it
            })
            .map(|open| open.id)
            .collect();
        !self.reading.is_empty()
    }

    /// Takes the clip that was read, or `None` if it holds nothing that can be sent.
    pub(crate) fn store(&mut self, copied_at: i64, content: Option<C>) {
        let rounds = std::mem::take(&mut self.reading);
        match content {
            Some(content) => {
                self.waiting = Some(Waiting {
                    copied_at,
                    rounds,
                    content,
                })
            }
            None => {
                for open in &mut self.open {
                    if rounds.contains(&open.id) {
                        open.had = Some(copied_at);
                    }
                }
            }
        }
    }

    /// The waiting clip and the rounds to hand it to now.
    pub(crate) fn take(&mut self, now: Instant) -> Option<(Vec<&R>, C)> {
        let waiting = self.waiting.take()?;
        let mut rounds = Vec::new();
        for open in &mut self.open {
            if waiting.rounds.contains(&open.id) {
                open.had = Some(waiting.copied_at);
                let viewer = open.round.viewer();
                self.handed.retain(|handed| handed.viewer != viewer);
                self.handed.push(Handed {
                    viewer,
                    copied_at: waiting.copied_at,
                    at: now,
                    round_ended: None,
                });
                rounds.push(&open.round);
            }
        }
        let surplus = self.handed.len().saturating_sub(REMEMBERED_VIEWERS);
        self.handed.drain(..surplus);
        (!rounds.is_empty()).then_some((rounds, waiting.content))
    }

    /// A peer puts a clip on this phone. It does not go back through the connections that are open
    /// now. `clock` makes its number differ from those of earlier processes.
    pub(crate) fn number_peer_clip(&mut self, clock: i64) -> i64 {
        let last = self.peer_clip.as_ref().map_or(0, |clip| clip.number);
        let number = clock.max(last.saturating_add(1));
        let peers = self.open.iter().map(|open| open.round.peer().to_owned());
        self.peer_clip = Some(PeerClip {
            number,
            rounds: self.open.iter().map(|open| open.id).collect(),
            peers: peers.collect(),
        });
        number
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A viewer, its peer and the number of its connection round.
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct TestRound(u64, &'static str, u32);

    impl Round for TestRound {
        fn viewer(&self) -> u64 {
            self.0
        }
        fn peer(&self) -> &str {
            self.1
        }
    }

    const A: TestRound = TestRound(1, "host A", 1);
    const A_AGAIN: TestRound = TestRound(1, "host A", 2);
    const B: TestRound = TestRound(2, "host B", 1);

    struct Phone {
        state: ViewerClip<TestRound, &'static str>,
        /// The copy time, the number of a peer's clip and the content.
        clip: Option<(i64, i64, Option<&'static str>)>,
        in_front: bool,
        now: Instant,
    }

    type Sent = Vec<(TestRound, &'static str)>;

    impl Phone {
        fn new() -> Self {
            Self {
                state: ViewerClip::new(),
                clip: None,
                in_front: true,
                now: Instant::now(),
            }
        }

        fn copy(&mut self, copied_at: i64, content: &'static str) {
            self.clip = Some((copied_at, 0, Some(content)));
        }

        /// A connected peer puts `content` on the phone.
        fn receive(&mut self, copied_at: i64, content: &'static str) {
            let number = self.state.number_peer_clip(1000);
            self.clip = Some((copied_at, number, Some(content)));
        }

        fn wait(&mut self, seconds: u64) {
            self.now += Duration::from_secs(seconds);
        }

        fn look(&mut self, returned: bool) -> Sent {
            if let (true, Some((copied_at, number, content))) = (self.in_front, self.clip) {
                if self.state.admit(copied_at, number, returned) {
                    self.state.store(copied_at, content);
                }
            }
            self.deliver()
        }

        fn deliver(&mut self) -> Sent {
            self.state
                .take(self.now)
                .map_or(Vec::new(), |(rounds, clip)| {
                    rounds.into_iter().map(|round| (*round, clip)).collect()
                })
        }

        /// The logged-in rounds are now `rounds`.
        fn sessions(&mut self, rounds: &[TestRound]) -> Sent {
            if self.state.follow(rounds.to_vec(), self.now) {
                return self.look(false);
            }
            Vec::new()
        }

        fn return_to_app(&mut self) -> Sent {
            self.in_front = true;
            self.look(true)
        }
    }

    #[test]
    fn copy_then_connect_then_paste() {
        let mut phone = Phone::new();
        phone.copy(100, "text");
        // Nothing leaves the phone before the login, also when the user returns to the app.
        assert_eq!(phone.return_to_app(), []);
        assert_eq!(phone.sessions(&[]), []);
        assert_eq!(phone.sessions(&[A]), [(A, "text")]);
        // Once is enough.
        assert_eq!(phone.return_to_app(), []);
        assert_eq!(phone.sessions(&[A]), []);
    }

    #[test]
    fn a_login_out_of_sight_gets_the_clip_when_the_user_returns() {
        let mut phone = Phone::new();
        phone.copy(100, "text");
        phone.in_front = false;
        assert_eq!(phone.sessions(&[A]), []);
        assert_eq!(phone.return_to_app(), [(A, "text")]);
    }

    #[test]
    fn every_copy_during_a_session_is_sent_on_return() {
        let mut phone = Phone::new();
        assert_eq!(phone.sessions(&[A]), []);
        for (copied_at, text) in [
            (100, "one"),
            (200, "two"),
            (300, "two"),
            (250, "clock set back"),
        ] {
            phone.copy(copied_at, text);
            assert_eq!(phone.return_to_app(), [(A, text)]);
            assert_eq!(phone.return_to_app(), []);
        }
    }

    #[test]
    fn every_open_session_gets_the_clip() {
        let mut phone = Phone::new();
        phone.copy(100, "text");
        assert_eq!(phone.sessions(&[A]), [(A, "text")]);
        // The second one gets it when it opens, and the first one not again.
        assert_eq!(phone.sessions(&[A, B]), [(B, "text")]);
        phone.copy(200, "more");
        assert_eq!(phone.return_to_app(), [(A, "more"), (B, "more")]);
    }

    #[test]
    fn a_clip_copied_around_a_lost_connection_arrives_after_the_reconnect() {
        // Copied while the connection was already dead but not yet given up.
        let mut phone = Phone::new();
        phone.sessions(&[A]);
        phone.copy(100, "text");
        assert_eq!(phone.return_to_app(), [(A, "text")]);
        phone.wait(30);
        assert_eq!(phone.sessions(&[]), []);
        assert_eq!(phone.sessions(&[A_AGAIN]), [(A_AGAIN, "text")]);

        // Copied while there was no connection.
        let mut phone = Phone::new();
        phone.sessions(&[A]);
        phone.sessions(&[]);
        phone.copy(100, "text");
        assert_eq!(phone.return_to_app(), []);
        assert_eq!(phone.sessions(&[A_AGAIN]), [(A_AGAIN, "text")]);

        // Read, but not handed over when the connection ended.
        let mut phone = Phone::new();
        phone.sessions(&[A]);
        assert!(phone.state.admit(100, 0, true));
        phone.state.store(100, Some("text"));
        phone.copy(100, "text");
        assert_eq!(phone.sessions(&[A_AGAIN]), [(A_AGAIN, "text")]);
    }

    #[test]
    fn a_reconnect_does_not_replace_what_was_copied_on_the_peer_since() {
        let mut phone = Phone::new();
        phone.copy(100, "text");
        assert_eq!(phone.sessions(&[A]), [(A, "text")]);
        phone.wait(600);
        assert_eq!(phone.sessions(&[]), []);
        assert_eq!(phone.sessions(&[A_AGAIN]), []);
        // The user asks for it again by returning to the app, or with a new viewer.
        assert_eq!(phone.return_to_app(), [(A_AGAIN, "text")]);
        let new_viewer = TestRound(3, "host A", 1);
        assert_eq!(phone.sessions(&[new_viewer]), [(new_viewer, "text")]);
    }

    #[test]
    fn a_peers_clip_goes_to_other_peers_and_not_back() {
        let mut phone = Phone::new();
        phone.sessions(&[A]);
        phone.receive(100, "from A");
        assert_eq!(phone.return_to_app(), []);
        // After a reconnect it goes there only when the user returns to the app: the peer may have
        // been restarted and have lost it, or hold something newer.
        assert_eq!(phone.sessions(&[A_AGAIN]), []);
        assert_eq!(phone.return_to_app(), [(A_AGAIN, "from A")]);
        assert_eq!(phone.return_to_app(), []);
        assert_eq!(phone.sessions(&[B]), [(B, "from A")]);
        // The user copies the same text on the phone, which makes it a clip of the phone.
        phone.copy(200, "from A");
        assert_eq!(phone.return_to_app(), [(B, "from A")]);
        // A peer that controls this phone is no viewer's peer.
        let mut phone = Phone::new();
        phone.receive(100, "from a controlling peer");
        assert_eq!(phone.sessions(&[A]), [(A, "from a controlling peer")]);
    }

    #[test]
    fn a_peers_clip_of_an_earlier_process_is_an_ordinary_clip() {
        let mut phone = Phone::new();
        phone.clip = Some((100, 7, Some("old")));
        assert_eq!(phone.sessions(&[A]), [(A, "old")]);
        assert!(phone.state.number_peer_clip(5) < phone.state.number_peer_clip(5));
    }

    #[test]
    fn nothing_leaves_while_the_clipboard_is_off() {
        let mut phone = Phone::new();
        phone.sessions(&[A]);
        assert!(phone.state.admit(100, 0, true));
        phone.state.store(100, Some("waiting"));
        assert_eq!(phone.sessions(&[]), []);
        assert_eq!(phone.deliver(), []);
        phone.copy(200, "text");
        assert_eq!(phone.return_to_app(), []);
        // It goes out when the clipboard is on again.
        assert_eq!(phone.sessions(&[A]), [(A, "text")]);
    }

    #[test]
    fn a_clip_without_text_is_read_once() {
        let mut phone = Phone::new();
        phone.clip = Some((100, 0, None));
        assert_eq!(phone.sessions(&[A]), []);
        assert!(!phone.state.admit(100, 0, true));
        phone.copy(200, "text");
        assert_eq!(phone.return_to_app(), [(A, "text")]);
    }
}
