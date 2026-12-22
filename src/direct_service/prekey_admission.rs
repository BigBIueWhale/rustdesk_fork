//! Room for connections that have not proved the password yet (R-T1(b)).
//!
//! Nothing distinguishes the owner from a stranger before the password is proved, so nobody is
//! refused for lack of room. When a stage is full, one connection gives way: the oldest one of the
//! source that takes the most. A source that has nothing there therefore always gets in, and it
//! stays as long as the others are fewer than the places, or until as many newer ones have come.
//!
//! A connection passes three stages, each with room of its own, so that what costs a stranger little
//! cannot push out what costs more:
//!
//! 1. `Silent`: it has not sent its first message. It costs a socket and a small task.
//! 2. `Queued`: it has greeted and waits for its turn. The answer costs a scalar multiplication, so
//!    the turns are limited to `TURNS_PER_SECOND`. The sources take them in rounds: the first
//!    connection of every source comes before the second one of any.
//! 3. `Answered`: it has to prove the password now. Checking the proof costs the same again, and
//!    cannot happen more often than there were turns.
//!
//! A flood of greetings can thus delay the owner by one round, which is at most the room of stage 2
//! divided by the rate, and a source that has just had its turn waits behind one that has not.

use hbb_common::tokio::{
    self,
    sync::{oneshot, Notify},
    time::{Duration, Instant},
};
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
};

/// Two scalar multiplications for each turn take about a quarter of a millisecond of one core.
const TURNS_PER_SECOND: u32 = 2_000;
/// So many turns may come at once. The timer of the runtime is not finer than a millisecond.
const TURN_BURST: Duration = Duration::from_millis(16);

/// How many connections each stage holds.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    silent: usize,
    queued: usize,
    /// The turns fill this stage at their own rate, so a viewer has at least `answered /
    /// TURNS_PER_SECOND` seconds for its proof. That has to cover the round trip of a slow phone.
    answered: usize,
}

impl Room {
    /// Every place needs a file descriptor. A quarter of them stays for the sessions.
    pub fn within(descriptors: usize) -> Self {
        let places = (descriptors / 4 * 3).min(8192);
        Self {
            silent: places / 4,
            queued: places / 4,
            answered: places / 2,
        }
    }
}

/// Who a connection counts for. An IPv4-mapped address is its IPv4 host, and one host can use every
/// address of its IPv6 network. Any local process may use any loopback address, so all of them are
/// one source.
fn source_of(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(host) if host.is_loopback() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V4(host) => host.into(),
        IpAddr::V6(host) if host.is_loopback() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(host) => Ipv6Addr::from(u128::from(host) >> 64 << 64).into(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Silent,
    Queued,
    Answered,
}

/// How much its source takes, and then its age. No source has two connections of the same first value
/// at once, so while a stage is full with fewer sources than places, some have a higher one than zero.
type Rank = (u64, u64);

/// The most sources that `next_round` remembers. A longer round ends early.
const MOST_SOURCES: usize = 1 << 15;

struct Place {
    source: IpAddr,
    /// In `Queued` a message says that it is this connection's turn. Without one, the end of this
    /// says that the connection has to give way.
    notice: oneshot::Sender<()>,
}

#[derive(Default)]
struct Crowd(BTreeMap<Rank, Place>);

impl Crowd {
    /// Makes room for one if there are more than `room`.
    fn displace(&mut self, room: usize) -> Option<Place> {
        if self.0.len() <= room {
            return None;
        }
        let (&(most, _), _) = self.0.last_key_value()?;
        let oldest = *self.0.range((most, 0)..).next()?.0;
        self.0.remove(&oldest)
    }
}

#[derive(Default)]
struct State {
    next: u64,
    silent: Crowd,
    queued: Crowd,
    answered: Crowd,
    /// How many places each source has in `silent` and `answered`.
    silent_held: HashMap<IpAddr, u64>,
    answered_held: HashMap<IpAddr, u64>,
    /// The round of the last turn, and for each source the first round in which it may take another.
    round: u64,
    next_round: HashMap<IpAddr, u64>,
}

impl State {
    fn enter(&mut self, stage: Stage, place: Place, room: &Room) -> (Rank, Option<Place>) {
        self.next += 1;
        let source = place.source;
        let (crowd, taken, room) = match stage {
            Stage::Silent => (&mut self.silent, &mut self.silent_held, room.silent),
            Stage::Queued => (&mut self.queued, &mut self.next_round, room.queued),
            Stage::Answered => (&mut self.answered, &mut self.answered_held, room.answered),
        };
        let taken = taken.entry(source).or_default();
        if stage == Stage::Queued {
            *taken = self.round.max(*taken);
        }
        let rank = (*taken, self.next);
        *taken += 1;
        crowd.0.insert(rank, place);
        let displaced = crowd.displace(room);
        if let Some(displaced) = &displaced {
            self.release(stage, displaced.source);
        }
        if self.next_round.len() > MOST_SOURCES {
            self.begin_round(self.round + 1);
        }
        (rank, displaced)
    }

    fn begin_round(&mut self, round: u64) {
        self.round = round;
        self.next_round.retain(|_, next| *next > round);
    }

    fn leave(&mut self, stage: Stage, rank: Rank) {
        let crowd = match stage {
            Stage::Silent => &mut self.silent,
            Stage::Queued => &mut self.queued,
            Stage::Answered => &mut self.answered,
        };
        if let Some(place) = crowd.0.remove(&rank) {
            self.release(stage, place.source);
        }
    }

    fn release(&mut self, stage: Stage, source: IpAddr) {
        let held = match stage {
            Stage::Silent => &mut self.silent_held,
            Stage::Answered => &mut self.answered_held,
            // A round that a source did not use is not given back. It would otherwise come first by
            // asking and leaving.
            Stage::Queued => return,
        };
        if let Some(count) = held.get_mut(&source) {
            *count -= 1;
            if *count == 0 {
                held.remove(&source);
            }
        }
    }

    /// Gives the next connection its turn. Returns false if none waits.
    fn grant(&mut self) -> bool {
        while let Some(((round, _), place)) = self.queued.0.pop_first() {
            if round > self.round {
                self.begin_round(round);
            }
            if place.notice.send(()).is_ok() {
                return true;
            }
        }
        // Nobody waits, so nobody has to stand behind anybody.
        self.next_round.clear();
        false
    }
}

/// All connections that have not proved the password.
pub struct Strangers {
    room: Room,
    state: Mutex<State>,
    greeted: Notify,
    /// Tests have no other addresses than those of the loopback network.
    #[cfg(test)]
    loopback_addresses_differ: bool,
}

impl Strangers {
    pub fn new(room: Room) -> Arc<Self> {
        Arc::new(Self {
            room,
            state: Default::default(),
            greeted: Notify::new(),
            #[cfg(test)]
            loopback_addresses_differ: false,
        })
    }

    /// Admits a connection that was just accepted. This never fails, but another one may have to go.
    pub fn admit(self: &Arc<Self>, address: IpAddr) -> Stranger {
        let source = source_of(address);
        #[cfg(test)]
        let source = if self.loopback_addresses_differ {
            address
        } else {
            source
        };
        let mut stranger = Stranger {
            all: Arc::clone(self),
            source,
            place: None,
        };
        stranger.enter(Stage::Silent);
        stranger
    }

    /// Hands out the turns until it is dropped.
    pub async fn grant_turns(&self) {
        let cost = Duration::from_secs(1) / TURNS_PER_SECOND;
        let mut spent_until = Instant::now();
        loop {
            let greeted = self.greeted.notified();
            if !self.state.lock().unwrap().grant() {
                greeted.await;
                continue;
            }
            let now = Instant::now();
            spent_until = spent_until.max(now) + cost;
            if spent_until - now > TURN_BURST {
                tokio::time::sleep_until(spent_until - TURN_BURST / 2).await;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        let state = self.state.lock().unwrap();
        state.silent.0.len() + state.queued.0.len() + state.answered.0.len()
    }
}

struct Held {
    stage: Stage,
    rank: Rank,
    notice: oneshot::Receiver<()>,
}

/// One connection that has not proved the password. Its place ends when this is dropped.
pub struct Stranger {
    all: Arc<Strangers>,
    source: IpAddr,
    place: Option<Held>,
}

impl Stranger {
    /// Does `work` while the connection may stay. Returns `None` if it had to give way.
    pub async fn unless_displaced<T>(
        &mut self,
        work: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let place = self.place.as_mut()?;
        tokio::select! {
            biased;
            _ = &mut place.notice => None,
            done = work => Some(done),
        }
    }

    /// Waits until the connection may be answered. Returns false if it had to give way.
    pub async fn turn(&mut self) -> bool {
        self.enter(Stage::Queued);
        self.all.greeted.notify_one();
        let granted = match self.place.as_mut() {
            Some(place) => (&mut place.notice).await.is_ok(),
            None => false,
        };
        self.place = None;
        granted
    }

    /// The connection gets its answer now and has to prove the password.
    pub fn answered(&mut self) {
        self.enter(Stage::Answered);
    }

    /// The proof is here. The connection no longer has to give way.
    pub fn stay(&mut self) {
        self.leave();
    }

    fn enter(&mut self, stage: Stage) {
        self.leave();
        let (notice, receiver) = oneshot::channel();
        let place = Place {
            source: self.source,
            notice,
        };
        let (rank, displaced) = self
            .all
            .state
            .lock()
            .unwrap()
            .enter(stage, place, &self.all.room);
        self.place = Some(Held {
            stage,
            rank,
            notice: receiver,
        });
        if let Some(displaced) = displaced {
            crate::server::note_security_event(
                crate::server::SecurityEvent::Shed,
                displaced.source,
            );
        }
    }

    fn leave(&mut self) {
        if let Some(Held { stage, rank, .. }) = self.place.take() {
            self.all.state.lock().unwrap().leave(stage, rank);
        }
    }
}

impl Drop for Stranger {
    fn drop(&mut self) {
        self.leave();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "flood_tests.rs"]
mod flood_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::futures::FutureExt;

    const ROOM: Room = Room {
        silent: 8,
        queued: 8,
        answered: 8,
    };

    fn source(index: u32) -> IpAddr {
        Ipv4Addr::from(0xc633_6400 + index).into()
    }

    fn gave_way(stranger: &mut Stranger) -> bool {
        let nothing = std::future::ready(());
        stranger
            .unless_displaced(nothing)
            .now_or_never()
            .unwrap()
            .is_none()
    }

    #[test]
    fn a_new_source_gets_in_and_stays_while_others_are_fewer_than_the_places() {
        for answered in [false, true] {
            let all = Strangers::new(ROOM);
            let enter = |index| {
                let mut stranger = all.admit(source(index));
                if answered {
                    stranger.answered();
                }
                stranger
            };
            let mut flood: Vec<_> = (0..100).map(|n| enter(n % 7)).collect();
            assert_eq!(all.count(), 8);
            let mut owner = enter(50);
            for n in 0..1000 {
                flood.push(enter(n % 7));
                if n % 3 == 0 {
                    flood.swap_remove(n as usize % 50);
                }
            }
            assert!(!gave_way(&mut owner));
            assert!(all.count() <= 8);
            drop((flood, owner));
            assert_eq!(all.count(), 0);
        }
    }

    #[test]
    fn with_more_sources_than_places_the_oldest_gives_way() {
        let all = Strangers::new(ROOM);
        let mut strangers: Vec<_> = (0..20).map(|n| all.admit(source(n))).collect();
        let stays: Vec<_> = strangers.iter_mut().map(|s| !gave_way(s)).collect();
        assert!(stays[..12].iter().all(|stays| !stays) && stays[12..].iter().all(|stays| *stays));
        // Two connections of one source come before the only one of another.
        let mut second = all.admit(source(19));
        assert!(gave_way(&mut second));
        assert!(!gave_way(&mut strangers[12]));
    }

    /// The sources in the order in which their connections get a turn.
    fn turns(all: &Arc<Strangers>, waiting: &mut Vec<(u32, Stranger)>) -> Vec<u32> {
        let mut order = Vec::new();
        while all.state.lock().unwrap().grant() {
            let granted = waiting
                .iter_mut()
                .position(|(_, stranger)| {
                    let place = stranger.place.as_mut().unwrap();
                    place.notice.try_recv().is_ok()
                })
                .unwrap();
            order.push(waiting.remove(granted).0);
        }
        order
    }

    fn greet(all: &Arc<Strangers>, index: u32) -> (u32, Stranger) {
        let mut stranger = all.admit(source(index));
        stranger.enter(Stage::Queued);
        (index, stranger)
    }

    #[test]
    fn every_source_has_a_turn_before_any_has_a_second_one() {
        let all = Strangers::new(ROOM);
        let mut waiting: Vec<_> = [1, 1, 1, 2, 2, 3].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [1, 2, 3, 1, 2, 1]);

        // The first source has just had a turn when the owner comes, and asks again before him.
        let mut waiting = vec![greet(&all, 1), greet(&all, 2)];
        assert!(all.state.lock().unwrap().grant());
        waiting.remove(0);
        waiting.push(greet(&all, 1));
        drop(greet(&all, 1));
        waiting.push(greet(&all, 9));
        assert_eq!(turns(&all, &mut waiting), [2, 9, 1]);
        assert!(all.state.lock().unwrap().next_round.is_empty());
    }

    #[test]
    fn a_full_queue_takes_a_source_that_has_nothing_in_it() {
        let all = Strangers::new(ROOM);
        let mut waiting: Vec<_> = (0..40).map(|n| greet(&all, n % 4)).collect();
        waiting.push(greet(&all, 9));
        waiting.extend((0..40).map(|n| greet(&all, n % 4)));
        waiting.retain_mut(|(_, stranger)| {
            let place = stranger.place.as_mut().unwrap();
            !matches!(
                place.notice.try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            )
        });
        assert_eq!(waiting.len(), 8);
        assert!(turns(&all, &mut waiting)[..5].contains(&9));
    }

    #[test]
    fn a_long_round_forgets_no_more_than_it_must() {
        let all = Strangers::new(ROOM);
        for n in 0..3 * MOST_SOURCES as u32 {
            drop(greet(&all, n));
            assert!(all.state.lock().unwrap().next_round.len() <= MOST_SOURCES + 1);
        }
    }

    #[tokio::test]
    async fn the_turns_come_at_a_bounded_rate() {
        let all = Strangers::new(Room {
            silent: 8,
            queued: 100_000,
            answered: 8,
        });
        let server = tokio::spawn({
            let all = Arc::clone(&all);
            async move { all.grant_turns().await }
        });
        let started = Instant::now();
        let mut waiting: Vec<_> = (0..6_000).map(|n| all.admit(source(n))).collect();
        hbb_common::futures::future::join_all(waiting.iter_mut().map(Stranger::turn)).await;
        let took = started.elapsed();
        assert!((2.9..4.0).contains(&took.as_secs_f32()), "{took:?}");
        // Without a crowd nobody waits.
        let started = Instant::now();
        assert!(all.admit(source(1)).turn().await);
        assert!(started.elapsed() < Duration::from_millis(20));
        server.abort();
    }

    #[test]
    fn aliases_of_one_host_are_one_source() {
        let host = Ipv4Addr::new(198, 51, 100, 7);
        assert_eq!(source_of(host.to_ipv6_mapped().into()), IpAddr::from(host));
        let parse = |address: &str| source_of(address.parse().unwrap());
        assert_eq!(parse("127.0.0.1"), parse("127.200.3.4"));
        assert_eq!(parse("127.0.0.1"), parse("::1"));
        assert_eq!(parse("2001:db8:1:2::1"), parse("2001:db8:1:2:ffff::9"));
        assert_ne!(parse("2001:db8:1:2::1"), parse("2001:db8:1:3::1"));
    }

    #[test]
    fn few_descriptors_leave_room_for_the_sessions() {
        for descriptors in [256, 1024, 16_384, usize::MAX] {
            let room = Room::within(descriptors);
            let places = room.silent + room.queued + room.answered;
            assert!(places <= descriptors / 4 * 3 && places <= 8192);
            assert!(room.silent >= 48 && room.queued >= 48);
        }
    }
}
