//! Room for connections that have not proved the password yet (R-T1(b)).
//!
//! Nothing distinguishes the owner from a stranger before the password is proved, so nobody is
//! refused for lack of room. When a stage is full, one connection gives way. A connection passes
//! three stages, each with room of its own, so that what costs a stranger little cannot push out
//! what costs more:
//!
//! 1. Silent: it has not sent its first message. It costs a socket and a small task.
//! 2. In line: it has greeted. The answer costs a scalar multiplication, so the turns come at a
//!    limited rate. First comes whoever's source had its last turn the longest ago, and a viewer that
//!    has proved the password before is ahead of the others. The last in line gives way.
//! 3. Answered: it has to prove the password now. Checking the proof costs the same again, and
//!    cannot happen more often than there were turns.
//!
//! A source is an address, or once it has greeted a viewer with a ticket (`Guesser`). In the first and
//! the last stage the oldest connection of the source that has the most gives way.
//! A source with only one keeps it as long as the sources are no more than the places.
//!
//! In line, an address of a flood goes to the end after its turn, and the owner was not there before,
//! or longer ago. So each address is ahead of him at most once. A thousand of them take a second.
//! A ticket goes over the network in the clear, and whoever has seen it can flood with it. So a viewer goes
//! ahead only so often. Beyond that, its connections stand in line for their addresses.
//! One provider has 65,536 IPv6 networks, so each new one stands behind the last new one of the same
//! provider.

use super::guesses::Guesser;
use hbb_common::tokio::{
    self,
    sync::{oneshot, Notify},
    time::{Duration, Instant},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
};

/// A viewer has at least this long for its proof, however many greet: the turns are no more than
/// what the last stage can hold for so long. A round trip of 600 ms that loses a packet takes 2.4.
const PROOF_SECONDS: usize = 4;
/// So many turns may come at once. The timer of the runtime is not finer than a millisecond.
const TURN_BURST: Duration = Duration::from_millis(16);
/// A viewer with a ticket goes ahead of the others so many times at once, for the connections of a tunnel,
/// and once more after so many turns.
const TIMES_AHEAD: u64 = 16;
const AHEAD_AGAIN_AFTER: u64 = 64;
/// A source is remembered for so many turns, which is half a minute at the full rate.
const REMEMBERED_TURNS: u64 = 1 << 15;

/// How many connections each stage holds.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    silent: usize,
    in_line: usize,
    answered: usize,
}

impl Room {
    /// Every place needs a file descriptor. A quarter of them stays for the sessions.
    pub fn within(descriptors: usize) -> Self {
        let places = (descriptors / 4 * 3).min(8192);
        Self {
            silent: places / 4,
            in_line: places / 4,
            answered: places / 2,
        }
    }

    /// Two scalar multiplications for each turn take about a quarter of a millisecond of one core,
    /// so the full rate of 1024 in a second takes a quarter of a core.
    fn time_for_a_turn(&self) -> Duration {
        Duration::from_secs(PROOF_SECONDS as u64) / self.answered.max(1) as u32
    }
}

/// Who a connection counts for. An IPv4-mapped address is its IPv4 host. Any local process may use any
/// loopback address, so all of them are one source.
///
/// With IPv6, anybody can get a /48 for nothing, which has 65,536 networks of the usual size, so all of
/// them are one source, as those behind one IPv4 address are. See `guesses` for the exceptions.
///
/// A translator between the two families writes the address of an IPv4 host behind `64:ff9b::`. All
/// who come through it would be one source otherwise.
fn source_of(address: IpAddr) -> IpAddr {
    match host_of(address) {
        host if host.is_loopback() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(host) => Guesser::network(host, 48).into(),
        host => host,
    }
}

/// The part of an IPv6 /48 that one household has.
fn home_of(address: IpAddr) -> Option<Guesser> {
    match host_of(address) {
        IpAddr::V6(host) if !host.is_loopback() => Some(Guesser::Home(Guesser::network(host, 56))),
        _ => None,
    }
}

fn host_of(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(host) if u128::from(host) >> 32 == 0x0064_ff9b << 64 => {
            Ipv4Addr::from(u128::from(host) as u32).into()
        }
        host => host,
    }
}

/// Tells a connection in line that it is its turn. If this is dropped, the connection gives way.
type Notice = oneshot::Sender<()>;

/// Who has a place in the first or the last stage: whoever the connection counts for, and for a viewer
/// with a ticket also its address. Others who have seen the ticket come from other addresses, and their
/// connections must not push out those of the viewer.
type Holder = (Guesser, Option<Guesser>);

/// The connections of the first or the last stage. Each is known by its holder and its age.
#[derive(Default)]
struct Crowd {
    sources: HashMap<Holder, BTreeMap<u64, Notice>>,
    /// The holders by the number of their connections, and then by the age of the oldest one.
    order: BTreeSet<(usize, Reverse<u64>, Holder)>,
    len: usize,
}

impl Crowd {
    /// Returns whom the connection counted for that had to give way.
    fn enter(&mut self, holder: Holder, age: u64, notice: Notice, room: usize) -> Option<Guesser> {
        self.change(holder, |ages| ages.insert(age, notice));
        self.len += 1;
        if self.len <= room {
            return None;
        }
        // While the holders are fewer than the connections, this one has more than one.
        let (_, Reverse(oldest), heaviest) = *self.order.last()?;
        self.leave(heaviest, oldest);
        Some(heaviest.0)
    }

    fn leave(&mut self, holder: Holder, age: u64) {
        if self.change(holder, |ages| ages.remove(&age)).is_some() {
            self.len -= 1;
        }
    }

    fn change<T>(
        &mut self,
        holder: Holder,
        change: impl FnOnce(&mut BTreeMap<u64, Notice>) -> T,
    ) -> T {
        let position = |ages: &BTreeMap<u64, Notice>| {
            let (oldest, _) = ages.first_key_value()?;
            Some((ages.len(), Reverse(*oldest), holder))
        };
        let ages = self.sources.entry(holder).or_default();
        if let Some(before) = position(ages) {
            self.order.remove(&before);
        }
        let changed = change(ages);
        match position(ages) {
            Some(after) => {
                self.order.insert(after);
            }
            None => {
                self.sources.remove(&holder);
            }
        }
        changed
    }
}

/// The place of a connection in line: by the last turn of its source when it came, and by its age.
type Rank = (u64, u64);

#[derive(Default)]
struct Visitor {
    /// 0 if the source had none, or none that is remembered.
    last_turn: u64,
    waiting: usize,
    /// For a viewer: the turn from which on it can go ahead as often as ever.
    ahead_again: u64,
}

struct Waiting {
    source: Guesser,
    /// The provider of a source that was not there before.
    newcomer_of: Option<Guesser>,
    notice: Notice,
}

#[derive(Default)]
struct Line {
    waiting: BTreeMap<Rank, Waiting>,
    /// The sources that wait or had one of the last turns. A provider stands for its newcomers.
    visitors: HashMap<Guesser, Visitor>,
    /// The number of turns that were given.
    turn: u64,
}

impl Line {
    /// Whether a viewer goes ahead of all addresses this time.
    fn goes_ahead(&mut self, viewer: Guesser) -> bool {
        let turn = self.turn;
        let ahead_again = self.visitors.get(&viewer).map_or(0, |visitor| visitor.ahead_again);
        let ahead_again = ahead_again.max(turn) + AHEAD_AGAIN_AFTER;
        let goes_ahead = ahead_again - turn <= TIMES_AHEAD * AHEAD_AGAIN_AFTER;
        if goes_ahead {
            self.visitors.entry(viewer).or_default().ahead_again = ahead_again;
        }
        goes_ahead
    }

    /// Returns the rank of the new connection, and the source of the one that had to give way.
    fn enter(
        &mut self,
        source: Guesser,
        age: u64,
        notice: Notice,
        room: usize,
    ) -> (Rank, Option<Guesser>) {
        let is_new = !self.visitors.contains_key(&source);
        let newcomer_of = source.provider().filter(|_| is_new);
        let after = self.rank_after_its_last(newcomer_of.unwrap_or(source));
        for visitor in [Some(source), newcomer_of].into_iter().flatten() {
            self.visitors.entry(visitor).or_default().waiting += 1;
        }
        let rank = (after, age);
        let waiting = Waiting {
            source,
            newcomer_of,
            notice,
        };
        self.waiting.insert(rank, waiting);
        let mut displaced = None;
        if self.waiting.len() > room {
            if let Some((last, waiting)) = self.waiting.last_key_value() {
                let last = *last;
                displaced = Some(waiting.source);
                self.leave(last);
            }
        }
        (rank, displaced)
    }

    fn rank_after_its_last(&self, source: Guesser) -> u64 {
        let (last_turn, waiting) = self
            .visitors
            .get(&source)
            .map_or((0, 0), |visitor| (visitor.last_turn, visitor.waiting));
        match source {
            // A viewer that is known comes before everybody else.
            Guesser::Viewer(_) => 0,
            // While one of a source waits, its others stand behind every source that had a turn by now.
            _ if waiting > 0 => self.turn + 2,
            _ => last_turn + 1,
        }
    }

    /// Whoever leaves without a turn owes nothing. Somebody behind the same router could otherwise
    /// send the owner's address to the end by coming and going.
    fn leave(&mut self, rank: Rank) -> Option<Waiting> {
        let left = self.waiting.remove(&rank)?;
        for source in [Some(left.source), left.newcomer_of].into_iter().flatten() {
            if let Some(visitor) = self.visitors.get_mut(&source) {
                visitor.waiting -= 1;
                if visitor.waiting == 0 && visitor.last_turn == 0 {
                    self.visitors.remove(&source);
                }
            }
        }
        Some(left)
    }

    /// Gives the next connection its turn. Returns false if none waits.
    fn serve(&mut self) -> bool {
        while let Some((&next, _)) = self.waiting.first_key_value() {
            let Some(left) = self.leave(next) else {
                return false;
            };
            if left.notice.send(()).is_err() {
                continue;
            }
            self.turn += 1;
            for source in [Some(left.source), left.newcomer_of].into_iter().flatten() {
                self.visitors.entry(source).or_default().last_turn = self.turn;
            }
            if self.visitors.len() > 2 * REMEMBERED_TURNS as usize {
                // Whoever is forgotten comes first, as he would for being the longest ago.
                let turn = self.turn;
                self.visitors.retain(|_, visitor| {
                    visitor.waiting > 0 || visitor.last_turn + REMEMBERED_TURNS > turn
                });
            }
            return true;
        }
        false
    }
}

#[derive(Default)]
struct State {
    newest: u64,
    silent: Crowd,
    line: Line,
    answered: Crowd,
}

/// Where a connection stands, and what is needed to find it there.
#[derive(Clone, Copy)]
enum Place {
    Silent(Holder, u64),
    InLine(Rank),
    Answered(Holder, u64),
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
            address,
            source: Guesser::Address(source),
            guesser: Guesser::Address(source),
            held: None,
        };
        let holder = (stranger.source, None);
        stranger.enter(|state, age, notice, room| {
            let displaced = state.silent.enter(holder, age, notice, room.silent);
            (Place::Silent(holder, age), displaced)
        });
        stranger
    }

    /// Hands out the turns until it is dropped.
    pub async fn grant_turns(&self) {
        let cost = self.room.time_for_a_turn();
        let mut spent_until = Instant::now();
        loop {
            let greeted = self.greeted.notified();
            if !self.state.lock().unwrap().line.serve() {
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
        state.silent.len + state.line.waiting.len() + state.answered.len
    }
}

struct Held {
    place: Place,
    notice: oneshot::Receiver<()>,
}

/// One connection that has not proved the password. Its place ends when this is dropped.
pub struct Stranger {
    all: Arc<Strangers>,
    address: IpAddr,
    /// What the address says.
    source: Guesser,
    /// Whom the guess counts for.
    guesser: Guesser,
    held: Option<Held>,
}

impl Stranger {
    /// Does `work` while the connection may stay. Returns `None` if it had to give way before that
    /// was done.
    pub async fn unless_displaced<T>(
        &mut self,
        work: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let held = self.held.as_mut()?;
        tokio::select! {
            biased;
            done = work => Some(done),
            _ = &mut held.notice => None,
        }
    }

    /// Who the connection counts for if it has no ticket.
    pub fn source(&self) -> Guesser {
        self.source
    }

    /// The household that the connection comes from, if its address says one.
    pub fn home(&self) -> Option<Guesser> {
        home_of(self.address)
    }

    /// Waits in line until the connection may be answered. Returns false if it had to give way. Its
    /// guess counts for `guesser` in any case.
    pub async fn turn(&mut self, guesser: Guesser) -> bool {
        self.guesser = guesser;
        let address = self.source;
        self.enter(|state, age, notice, room| {
            let source = match guesser {
                Guesser::Viewer(_) if !state.line.goes_ahead(guesser) => address,
                _ => guesser,
            };
            let (rank, displaced) = state.line.enter(source, age, notice, room.in_line);
            (Place::InLine(rank), displaced)
        });
        self.all.greeted.notify_one();
        let granted = match self.held.as_mut() {
            Some(held) => (&mut held.notice).await.is_ok(),
            None => false,
        };
        self.leave();
        granted
    }

    /// The connection gets its answer now and has to prove the password.
    pub fn answered(&mut self) {
        let holder = match self.guesser {
            viewer @ Guesser::Viewer(_) => (viewer, Some(self.source)),
            guesser => (guesser, None),
        };
        self.enter(|state, age, notice, room| {
            let displaced = state.answered.enter(holder, age, notice, room.answered);
            (Place::Answered(holder, age), displaced)
        });
    }

    /// The proof is here. The connection no longer has to give way.
    pub fn stay(&mut self) {
        self.leave();
    }

    fn enter(
        &mut self,
        stage: impl FnOnce(&mut State, u64, Notice, &Room) -> (Place, Option<Guesser>),
    ) {
        self.leave();
        let (sender, notice) = oneshot::channel();
        let mut state = self.all.state.lock().unwrap();
        state.newest += 1;
        let age = state.newest;
        let (place, displaced) = stage(&mut state, age, sender, &self.all.room);
        drop(state);
        self.held = Some(Held { place, notice });
        if let Some(displaced) = displaced {
            let address = match displaced {
                Guesser::Address(address) => address,
                Guesser::Home(network) | Guesser::Provider(network) => network.into(),
                Guesser::Viewer(_) => self.address,
            };
            crate::server::note_security_event(crate::server::SecurityEvent::Shed, address);
        }
    }

    /// This also finds a place that is already gone, because the connection gave way or had its turn.
    fn leave(&mut self) {
        let Some(Held { place, .. }) = self.held.take() else {
            return;
        };
        let mut state = self.all.state.lock().unwrap();
        match place {
            Place::Silent(holder, age) => state.silent.leave(holder, age),
            Place::InLine(rank) => {
                state.line.leave(rank);
            }
            Place::Answered(holder, age) => state.answered.leave(holder, age),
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
        in_line: 8,
        answered: 8,
    };

    fn source(index: u32) -> IpAddr {
        Ipv4Addr::from(0xc633_6400 + index).into()
    }

    /// Whoever has seen the ticket of the owner comes with it from everywhere.
    #[test]
    fn a_ticket_that_others_have_seen_keeps_its_owner_waiting_no_longer_than_none() {
        const TICKET: u32 = 1_000_000;
        let all = Strangers::new(Room {
            silent: 64,
            in_line: 64,
            answered: 64,
        });
        let greet_from = |address: u32| {
            let mut stranger = all.admit(source(address));
            assert!(matches!(stranger.turn(who(TICKET)).now_or_never(), None | Some(false)));
            (address, stranger)
        };
        let mut flood = Vec::new();
        let greet_all = |flood: &mut Vec<(u32, Stranger)>| {
            flood.extend((0..200).map(greet_from));
            flood.retain_mut(|(_, stranger)| still_waits(stranger));
        };
        // Until each address has had a turn.
        for _ in 0..400 {
            greet_all(&mut flood);
            assert!(serve(&all));
        }
        for owner in 1000..1020 {
            let (_, mut owner) = greet_from(owner);
            let mut turns = 0;
            while owner.held.as_mut().unwrap().notice.try_recv().is_err() {
                assert!(still_waits(&mut owner), "the owner had to give way");
                greet_all(&mut flood);
                assert!(serve(&all));
                turns += 1;
            }
            assert!(turns <= 5, "{turns}");
        }
        // Without them, he is soon ahead of the others again.
        drop(flood);
        all.state.lock().unwrap().line.turn += TIMES_AHEAD * AHEAD_AGAIN_AFTER;
        let mut waiting: Vec<_> = [1, 2].map(|n| greet(&all, n)).into();
        waiting.push(greet_from(2000));
        assert_eq!(turns(&all, &mut waiting), [2000, 1, 2]);
    }

    /// Many who prove nothing have one place each. Then two with one ticket would be the most.
    #[test]
    fn nobody_pushes_out_a_viewer_with_its_own_ticket_from_another_address() {
        const TICKET: u32 = 1_000_000;
        let all = Strangers::new(ROOM);
        let answered = |address: u32, guesser: u32| {
            let mut stranger = all.admit(source(address));
            stranger.guesser = who(guesser);
            stranger.answered();
            stranger
        };
        let mut flood: Vec<_> = (0..8).map(|index| answered(index, index)).collect();
        let mut owner = answered(1000, TICKET);
        // As many have to come after him as there are places.
        for index in 100..107 {
            flood.push(answered(index, TICKET));
            assert!(!gave_way(&mut owner), "{index}");
        }
        // His own older connection makes room for his next one, as for everybody.
        let mut second = answered(1000, TICKET);
        assert!(gave_way(&mut owner) && !gave_way(&mut second));
        // Behind one router with them, he is still somebody else.
        flood.extend((0..50).map(|_| answered(1000, 1000)));
        assert!(!gave_way(&mut second));
        drop((flood, owner, second));
        assert_eq!(all.count(), 0);
    }

    /// From a million on they have a ticket.
    fn who(index: u32) -> Guesser {
        match index {
            0..=999_999 => Guesser::Address(source(index)),
            _ => Guesser::Viewer(u128::from(index).to_be_bytes()),
        }
    }

    fn gave_way(stranger: &mut Stranger) -> bool {
        let nothing = std::future::pending::<()>();
        stranger.unless_displaced(nothing).now_or_never().is_some()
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
        // Of a source that has two, the older one goes, although others have an older one.
        let mut second = all.admit(source(19));
        assert!(gave_way(&mut strangers[19]));
        assert!(!gave_way(&mut second) && !gave_way(&mut strangers[12]));
    }

    /// The owner may share his address with a stranger, for example behind one router.
    #[test]
    fn a_new_connection_of_a_flooding_source_stays_until_as_many_newer_ones_have_come() {
        let all = Strangers::new(ROOM);
        let mut flood: Vec<_> = (0..50).map(|_| all.admit(source(1))).collect();
        let mut owner = all.admit(source(1));
        flood.extend((0..7).map(|_| all.admit(source(1))));
        assert!(!gave_way(&mut owner));
        flood.push(all.admit(source(1)));
        assert!(gave_way(&mut owner));
        drop((flood, owner));
        let state = all.state.lock().unwrap();
        assert!(state.silent.sources.is_empty() && state.silent.order.is_empty());
    }

    #[test]
    fn what_has_arrived_counts_although_the_connection_had_to_give_way() {
        let all = Strangers::new(ROOM);
        let mut early = all.admit(source(1));
        let _flood: Vec<_> = (2..20).map(|n| all.admit(source(n))).collect();
        assert!(gave_way(&mut early));
        let arrived = early.unless_displaced(std::future::ready(7));
        assert_eq!(arrived.now_or_never(), Some(Some(7)));
    }

    /// Stands in line without waiting for the turn.
    fn greet(all: &Arc<Strangers>, index: u32) -> (u32, Stranger) {
        let mut stranger = all.admit(source(index));
        let turn = stranger.turn(who(index)).now_or_never();
        assert!(matches!(turn, None | Some(false)));
        (index, stranger)
    }

    fn still_waits(stranger: &mut Stranger) -> bool {
        let held = stranger.held.as_mut();
        held.map_or(false, |held| {
            held.notice.try_recv() == Err(oneshot::error::TryRecvError::Empty)
        })
    }

    fn serve(all: &Arc<Strangers>) -> bool {
        all.state.lock().unwrap().line.serve()
    }

    /// Whose connections get a turn, in this order, until none waits.
    fn turns(all: &Arc<Strangers>, waiting: &mut Vec<(u32, Stranger)>) -> Vec<u32> {
        let mut order = Vec::new();
        while serve(all) {
            let served = waiting
                .iter_mut()
                .position(|(_, stranger)| {
                    let held = stranger.held.as_mut();
                    held.map_or(false, |held| held.notice.try_recv().is_ok())
                })
                .unwrap();
            order.push(waiting.remove(served).0);
        }
        order
    }

    #[test]
    fn whoever_had_no_turn_for_the_longest_time_comes_first() {
        let all = Strangers::new(ROOM);
        let mut waiting: Vec<_> = [1, 1, 1, 2, 2, 3].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [1, 2, 3, 1, 1, 2]);
        let mut waiting: Vec<_> = [2, 1, 3, 9, 9].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [9, 3, 1, 2, 9]);
    }

    #[test]
    fn the_owner_is_ahead_of_more_addresses_than_there_are_places() {
        const ADDRESSES: u32 = 100;
        let all = Strangers::new(ROOM);
        let mut flood = Vec::new();
        let mut greet_all = |flood: &mut Vec<_>| {
            for n in 0..ADDRESSES {
                flood.push(greet(&all, n));
                flood.push(greet(&all, n));
            }
            flood.retain_mut(|(_, stranger)| still_waits(stranger));
        };
        for _ in 0..2 * ADDRESSES {
            greet_all(&mut flood);
            assert!(serve(&all));
        }
        // He has never been here, or not for as many turns as there are addresses.
        for _ in 0..2 {
            let (_, mut owner) = greet(&all, 1000);
            greet_all(&mut flood);
            assert!(serve(&all));
            assert!(owner.held.as_mut().unwrap().notice.try_recv().is_ok());
            for _ in 0..ADDRESSES {
                greet_all(&mut flood);
                assert!(serve(&all));
            }
        }
        assert_eq!(all.state.lock().unwrap().line.waiting.len(), 7);
    }

    #[test]
    fn a_viewer_with_a_ticket_is_ahead_of_every_address() {
        const VIEWER: u32 = 1_000_000;
        let all = Strangers::new(ROOM);
        let mut waiting: Vec<_> = [1, 2, VIEWER, 3, VIEWER].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [VIEWER, VIEWER, 1, 2, 3]);
        let mut waiting: Vec<_> = [1, VIEWER].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [VIEWER, 1]);
        // Also after a long flood, in which it has had a turn already.
        all.state.lock().unwrap().line.turn = 3 * REMEMBERED_TURNS;
        for newcomers in [[11, 12], [13, 14]] {
            let [first, second] = newcomers;
            let mut waiting: Vec<_> = [first, second, VIEWER].map(|n| greet(&all, n)).into();
            assert_eq!(turns(&all, &mut waiting), [VIEWER, first, second]);
        }
    }

    #[test]
    fn the_new_networks_of_one_provider_stand_in_line_one_behind_the_other() {
        let network = |provider: u16, index: u16| {
            let address = Ipv6Addr::new(0x2a01, provider, index, 0, 0, 0, 0, 1);
            Guesser::Address(source_of(address.into()))
        };
        let mut line = Line::default();
        let mut notices = Vec::new();
        let mut age = 0;
        let mut enter = |line: &mut Line, source| {
            let (notice, turn) = oneshot::channel();
            notices.push(turn);
            age += 1;
            line.enter(source, age, notice, 8).0
        };
        // A provider with many networks has filled the line, and the owner comes from another one.
        let flood: Vec<_> = (0..8).map(|index| enter(&mut line, network(1, index))).collect();
        let owner = enter(&mut line, network(2, 1));
        assert!(flood[0] < owner && flood[1..].iter().all(|rank| owner < *rank));
        assert!(line.waiting.contains_key(&owner), "the owner had to give way");
        // Those who had a turn are known, and the next new one stands behind them.
        while line.serve() {}
        let known = enter(&mut line, network(2, 1));
        let new = enter(&mut line, network(1, 100));
        let first_of_another = enter(&mut line, network(3, 1));
        assert!(first_of_another < known && known < new);
        while line.serve() {}
        assert!(line.visitors.values().all(|visitor| visitor.waiting == 0));
    }

    #[test]
    fn coming_and_going_sends_nobody_at_the_same_address_to_the_end() {
        let all = Strangers::new(ROOM);
        for n in 1..=5 {
            let _stranger = greet(&all, n);
            assert!(serve(&all));
        }
        for _ in 0..1000 {
            drop(greet(&all, 1));
            drop(greet(&all, 7));
        }
        let mut waiting: Vec<_> = [2, 3, 1].map(|n| greet(&all, n)).into();
        assert_eq!(turns(&all, &mut waiting), [1, 2, 3]);
        let state = all.state.lock().unwrap();
        assert_eq!(
            state.line.visitors.len(),
            5,
            "only who had a turn is remembered"
        );
    }

    #[test]
    fn only_the_last_visitors_are_remembered() {
        let all = Strangers::new(ROOM);
        for n in 0..5 * REMEMBERED_TURNS as u32 {
            let _stranger = greet(&all, n);
            assert!(serve(&all));
            let state = all.state.lock().unwrap();
            assert!(state.line.visitors.len() <= 2 * REMEMBERED_TURNS as usize);
        }
    }

    #[tokio::test]
    async fn the_turns_come_at_a_bounded_rate() {
        let all = Strangers::new(Room {
            silent: 8,
            in_line: 100_000,
            answered: 4096,
        });
        let server = tokio::spawn({
            let all = Arc::clone(&all);
            async move { all.grant_turns().await }
        });
        let started = Instant::now();
        let mut waiting: Vec<_> = (0..3 * 1024).map(|n| all.admit(source(n))).collect();
        let turns = waiting
            .iter_mut()
            .zip(0..)
            .map(|(stranger, n)| stranger.turn(who(n)));
        hbb_common::futures::future::join_all(turns).await;
        let took = started.elapsed();
        assert!((2.9..4.0).contains(&took.as_secs_f32()), "{took:?}");
        // Without a crowd nobody waits.
        let started = Instant::now();
        assert!(all.admit(source(1)).turn(who(1)).await);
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
        assert_eq!(parse("2001:db8:1:2::1"), parse("2001:db8:1:ffff::1"));
        assert_eq!(parse("64:ff9b::198.51.100.7"), IpAddr::from(host));
        assert_ne!(parse("64:ff9b::198.51.100.7"), parse("64:ff9b::198.51.100.8"));
        assert_eq!(parse("64:ff9b:1::1"), parse("64:ff9b:1:2::2"));
        let home = |address: &str| home_of(address.parse().unwrap());
        assert_eq!(home("2001:db8:1:2::1"), home("2001:db8:1:ff::9"));
        assert_ne!(home("2001:db8:1:2::1"), home("2001:db8:1:100::1"));
        for address in ["198.51.100.7", "::ffff:198.51.100.7", "64:ff9b::198.51.100.7", "::1"] {
            assert_eq!(home(address), None);
        }
        assert_ne!(parse("2001:db8:1:2::1"), parse("2001:db8:2:2::1"));
    }

    #[test]
    fn few_descriptors_leave_room_for_the_sessions_and_time_for_the_proof() {
        for descriptors in [256, 1024, 16_384, usize::MAX] {
            let room = Room::within(descriptors);
            let places = room.silent + room.in_line + room.answered;
            assert!(places <= descriptors / 4 * 3 && places <= 8192);
            assert!(room.silent >= 48 && room.in_line >= 48);
            assert!(room.time_for_a_turn() * room.answered as u32 >= Duration::from_millis(3999));
        }
    }
}
