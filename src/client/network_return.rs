//! How a session of the viewer goes on when the network was away (R-F5).
//!
//! TCP waits twice as long after each failed attempt, and does not notice that the network is back.
//! So the viewer looks for the computer itself while nothing arrives: it opens a new connection every
//! half second and proves the password on it. The session then goes on there
//! (`hbb_common::moving_session`). If the old connection speaks first, it has to deliver what has waited in
//! it, and TCP begins that slowly and can fall silent again. So the viewer asks something on it, and the
//! answer comes behind all that. Until then the search goes on, and the faster one wins.

use super::{needs_user, silence::Silence, ViewerKeyingError, WRONG};
use crate::common::moving_kind;
use hbb_common::{
    bytes::BytesMut,
    cpace::{HandshakeError, Ticket},
    futures::{future::BoxFuture, stream::FuturesUnordered, StreamExt},
    log,
    message_proto::{message, Message, TestDelay},
    moving_session::is_answer,
    protobuf::Message as _,
    rendezvous_proto::ConnType,
    config::is_behind_proxy,
    socket_client::{addresses_of, connect_in_search},
    sodiumoxide::crypto::hash::sha256,
    tcp::{
        moving::{Answer, Kind, SIGN_OF_LIFE},
        FramedStream,
    },
    tokio::{
        self,
        sync::{Notify, Semaphore, SemaphorePermit},
        time::{interval, sleep, sleep_until, timeout, Duration, Instant, Interval, MissedTickBehavior},
    },
    ResultType, Stream,
};
use std::{
    collections::BTreeMap,
    io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, Weak,
    },
};

/// A connection gets so long, for a slow network. So several of them are on their way at once.
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const MOST_CONNECTING: usize = 12;
/// The password needs two round trips. If the network goes away again meanwhile, nothing says so.
const KEY_LIMIT: Duration = Duration::from_secs(4);
/// One attempt of each search waits longer, for a host that is flooded by strangers or a network that is
/// slower still. The handshake has limits of its own.
const PATIENT_KEY_LIMIT: Duration = Duration::from_secs(30);
/// The limits of the handshake end it before.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(60);
/// So long the others wait for the first answer to the password. If it is wrong, one mistake is enough:
/// after five of them the host lets this address wait.
const FIRST_PROOF: Duration = Duration::from_secs(1);
/// The answer of the host to the question whether the session goes on. It needs one round trip.
const ANSWER_LIMIT: Duration = Duration::from_secs(4);
/// The old connection is asked again after this time, because a question or an answer can be dropped.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// Between two attempts to look up a name. The system asks for several seconds itself, and one thread at a
/// time waits for it.
const BETWEEN_LOOKUPS: Duration = Duration::from_secs(2);
/// Between two attempts of a search that others have woken.
const BETWEEN_WOKEN: Duration = Duration::from_millis(100);

/// Between two attempts of `others` and this one, when the computer has been away for so long. It may be
/// switched off until tomorrow.
fn pause(away: Duration, others: u32) -> Duration {
    let alone = match away.as_secs() {
        0..=59 => Duration::from_millis(500),
        60..=299 => Duration::from_secs(1),
        300..=1799 => Duration::from_secs(5),
        _ => Duration::from_secs(15),
    };
    alone + alone / 4 * others.saturating_sub(3)
}

/// Those that prove the same password to the same computer: the connections of a tunnel, of which there can be a hundred,
/// and other windows. Each session keeps it, so what the computer has answered is known to its next connection.
#[derive(Debug)]
pub(super) struct Provers {
    /// How many search. Together they do not make many more attempts than one session, and as soon as one succeeds the others
    /// try at once.
    searching: AtomicUsize,
    /// One has a connection or has proved the password, or a refusal is believed.
    news: Notify,
    answers: Mutex<Answers>,
    /// Whoever has it proves the password, and the others wait for the answer.
    turn: Semaphore,
}

/// Nobody can prove a refusal, because whoever refuses does not know this password. It may be a false computer
/// that stands at the address for a moment. So a session that has proved the password already believes only the
/// last of so many, each on a connection of its own, and some time after the one before.
const REFUSALS: usize = 3;
const BETWEEN_REFUSALS: Duration = Duration::from_secs(2);
/// On a bad line a connection can end without a word at the wrong moment. A few of these in an hour are no refusals. This
/// is twice the longest pause of a host.
const REFUSALS_FORGOTTEN: Duration = Duration::from_secs(1200);
/// The same is true if the computer says that it takes no password for a while.
const LONGEST_PAUSE: Duration = Duration::from_secs(5);
/// After a right proof the connections of a tunnel do not wait for each other for so long.
const TRUSTED: Duration = Duration::from_secs(30);

/// What the computer has said to a password.
#[derive(Debug, Default)]
struct Answers {
    right: Option<Instant>,
    refusals: Vec<Instant>,
    /// Nobody proves the password before.
    not_before: Option<Instant>,
    /// Whoever began before this has his answer. Whoever comes later may try once.
    believed: Option<(Instant, ViewerKeyingError)>,
}

impl Answers {
    fn was_right(&mut self, now: Instant) {
        *self = Self { right: Some(now), ..Default::default() };
    }

    /// Whether `error` is believed now.
    fn was_refused(&mut self, error: ViewerKeyingError, now: Instant) -> bool {
        self.right = None;
        if !self.must_wait(now) {
            self.refusals.retain(|at| now.duration_since(*at) < REFUSALS_FORGOTTEN);
            self.refusals.push(now);
            self.not_before = Some(now + BETWEEN_REFUSALS);
        }
        let is_believed = self.refusals.len() >= REFUSALS;
        if is_believed {
            self.believed = Some((now, error));
        }
        is_believed
    }

    fn wait(&mut self, seconds: u32, now: Instant) {
        let pause = Duration::from_secs(seconds.into()).min(LONGEST_PAUSE);
        self.not_before = self.not_before.max(Some(now + pause));
    }

    fn must_wait(&self, now: Instant) -> bool {
        self.not_before.map_or(false, |at| now < at)
    }

    /// Each wrong proof is a mistake for the host, and after five of them it lets this address wait. So only one at a time
    /// tries it.
    fn is_doubtful(&self, now: Instant) -> bool {
        self.refusals.iter().any(|at| now.duration_since(*at) < REFUSALS_FORGOTTEN)
    }

    fn is_trusted(&self, now: Instant) -> bool {
        self.right.map_or(false, |at| now.duration_since(at) < TRUSTED)
    }

    fn believed_since(&self, begun: Instant) -> Option<ViewerKeyingError> {
        self.believed.filter(|(at, _)| *at >= begun).map(|(_, error)| error)
    }
}

/// Whether the other side has refused the password, or answers like nobody who knows it.
fn is_refusal(error: ViewerKeyingError) -> bool {
    use HandshakeError::{Confirmation, Pake, PeerConfirmationUnavailable, Protocol};
    matches!(
        error,
        ViewerKeyingError::Handshake(Confirmation | PeerConfirmationUnavailable | Protocol | Pake)
    )
}

type Target = (String, sha256::Digest);

static PROVERS: Mutex<BTreeMap<Target, Weak<Provers>>> = Mutex::new(BTreeMap::new());

struct Searching(Arc<Provers>);

impl Searching {
    fn begin(target: &str, password: &str) -> Self {
        let provers = Provers::of(target, password);
        if provers.searching.fetch_add(1, Ordering::Relaxed) == 0 {
            // The password may have been changed while the network was away.
            provers.answers.lock().unwrap().right = None;
        }
        Self(provers)
    }

    fn pause(&self, started: Instant) -> Duration {
        let others = self.0.searching.load(Ordering::Relaxed).saturating_sub(1);
        pause(started.elapsed(), others as u32)
    }
}

impl Drop for Searching {
    fn drop(&mut self) {
        self.0.searching.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The right to prove the password now. Alone, if nothing speaks for it.
struct Turn<'a> {
    _alone: Option<SemaphorePermit<'a>>,
    /// How long the others wait for the answer.
    lasts: Duration,
}

impl Provers {
    pub(super) fn of(target: &str, password: &str) -> Arc<Self> {
        let target = (target.to_owned(), sha256::hash(password.as_bytes()));
        let mut all = PROVERS.lock().unwrap();
        all.retain(|_, provers| provers.strong_count() > 0);
        if let Some(known) = all.get(&target).and_then(Weak::upgrade) {
            return known;
        }
        let new = Arc::new(Self {
            searching: AtomicUsize::new(0),
            news: Notify::new(),
            answers: Default::default(),
            turn: Semaphore::new(1),
        });
        all.insert(target, Arc::downgrade(&new));
        new
    }

    /// `None` if a proof is of no use now.
    async fn turn(&self) -> Option<Turn<'_>> {
        let mut alone = None;
        if !self.answers.lock().unwrap().is_trusted(Instant::now()) {
            alone = timeout(FIRST_PROOF, self.turn.acquire()).await.ok().and_then(Result::ok);
        }
        let (answers, now) = (self.answers.lock().unwrap(), Instant::now());
        if answers.must_wait(now) || answers.is_doubtful(now) && alone.is_none() {
            return None;
        }
        if answers.is_trusted(now) {
            alone = None;
        }
        let lasts = if answers.is_doubtful(now) { KEY_LIMIT } else { FIRST_PROOF };
        Some(Turn { _alone: alone, lasts })
    }

    /// Proves the password on a new connection. `None` if that takes too long, is of no use any more, or is refused and the
    /// refusal not believed yet.
    async fn prove<F>(&self, proof: F, limit: Duration) -> Option<(Stream, Keyed)>
    where
        F: std::future::Future<Output = (Stream, Keyed)>,
    {
        let turn = self.turn().await?;
        let lasts = turn.lasts;
        tokio::pin!(proof);
        let mut proved = timeout(lasts, &mut proof).await;
        // The next one does not begin before the answer is known.
        let turn = proved.is_ok().then_some(turn);
        if proved.is_err() {
            proved = timeout(limit.saturating_sub(lasts), proof).await;
        }
        let proved = proved.ok()?;
        match &proved.1 {
            Ok(_) => {
                self.was_right();
                self.news.notify_waiters();
            }
            Err(ViewerKeyingError::Handshake(HandshakeError::Paused(seconds))) => {
                self.answers.lock().unwrap().wait(*seconds, Instant::now());
            }
            Err(error) if is_refusal(*error) => {
                if !self.answers.lock().unwrap().was_refused(*error, Instant::now()) {
                    return None;
                }
                self.news.notify_waiters();
            }
            Err(_) => {}
        }
        drop(turn);
        Some(proved)
    }

    pub(super) fn was_right(&self) {
        self.answers.lock().unwrap().was_right(Instant::now());
    }

    /// Waits until a new connection is of use. Returns a refusal that is believed meanwhile.
    async fn wait(&self, begun: Instant) -> Option<ViewerKeyingError> {
        let mut is_free = false;
        loop {
            let (believed, not_before, is_doubtful) = {
                let (answers, now) = (self.answers.lock().unwrap(), Instant::now());
                let not_before = answers.not_before.filter(|_| answers.must_wait(now));
                (answers.believed_since(begun), not_before, answers.is_doubtful(now))
            };
            if believed.is_some() {
                return believed;
            }
            if let Some(not_before) = not_before {
                sleep_until(not_before).await;
            } else if is_doubtful && !is_free {
                is_free = timeout(KEY_LIMIT, self.turn.acquire()).await.is_ok();
            } else {
                return None;
            }
        }
    }

    /// Connects once more, for example for a program that uses a tunnel. The session has proved the password before.
    pub(super) async fn connect<C, D, K, F>(&self, connect: C, key: K) -> ResultType<Found>
    where
        C: Fn() -> D,
        D: std::future::Future<Output = ResultType<Stream>>,
        K: Fn(Stream) -> F,
        F: std::future::Future<Output = (Stream, Keyed)>,
    {
        let begun = Instant::now();
        loop {
            if let Some(refusal) = self.wait(begun).await {
                return Ok(Err(refusal));
            }
            let stream = connect().await?;
            if let Some((stream, keyed)) = self.prove(key(stream), HANDSHAKE_LIMIT).await {
                return Ok(keyed.map(|ticket| (stream, ticket)));
            }
        }
    }
}

pub(super) type Keyed = Result<Option<Ticket>, ViewerKeyingError>;
/// A connection on which the password is proved.
type Found = Result<(Stream, Option<Ticket>), ViewerKeyingError>;

/// Connects as soon as the computer can be reached, and returns the first connection on which `key`
/// has proved `password`. `last` is where the computer was. This fails if only the user can help, for example because the
/// proxy refuses the login.
pub(super) async fn find<K, F>(
    target: &str,
    password: &str,
    last: Option<SocketAddr>,
    key: K,
) -> ResultType<Found>
where
    K: Fn(Stream) -> F,
    F: std::future::Future<Output = (Stream, Keyed)>,
{
    let searching = Searching::begin(target, password);
    let provers = &*searching.0;
    let started = Instant::now();
    // Where else the computer could be now.
    let mut others = Vec::new();
    let look_up = |pause| async move {
        sleep(pause).await;
        // The proxy looks names up itself.
        if is_behind_proxy() { Ok(Vec::new()) } else { addresses_of(target).await }
    };
    let lookup = look_up(Duration::ZERO);
    tokio::pin!(lookup);
    // The attempts that have a connection.
    let connected = AtomicUsize::new(0);
    let has_patient_one = AtomicBool::new(false);
    let mut attempts = FuturesUnordered::new();
    let mut turn = 0;
    // Without an address, it goes through the proxy.
    let attempt = |address: Option<SocketAddr>| {
        let key = &key;
        let (connected, has_patient_one) = (&connected, &has_patient_one);
        async move {
            let limit = CONNECT_LIMIT.as_millis() as u64;
            let stream = match address {
                Some(address) => Stream::Tcp(FramedStream::new(address, None, limit).await.ok()?),
                // Two more round trips, and the way of the proxy itself.
                None => match connect_in_search(target, 2 * limit).await {
                    Ok(stream) => stream,
                    Err(error) => return needs_user(&error).then_some(Err(error)),
                },
            };
            connected.fetch_add(1, Ordering::Relaxed);
            provers.news.notify_waiters();
            let is_patient = !has_patient_one.swap(true, Ordering::Relaxed);
            let limit = if is_patient { PATIENT_KEY_LIMIT } else { KEY_LIMIT };
            let proved = provers.prove(key(stream), limit).await;
            if is_patient {
                has_patient_one.store(false, Ordering::Relaxed);
            }
            connected.fetch_sub(1, Ordering::Relaxed);
            let (stream, keyed): (Stream, Keyed) = proved?;
            let goes_on = matches!(keyed, Err(ViewerKeyingError::Handshake(HandshakeError::Io | HandshakeError::Paused(_))));
            (!goes_on).then_some(Ok((stream, keyed)))
        }
    };
    let next = sleep(Duration::ZERO);
    tokio::pin!(next);
    // When others have woken this search since its own last turn.
    let mut woken: Option<Instant> = None;
    loop {
        let news = provers.news.notified();
        let believed = provers.answers.lock().unwrap().believed_since(started);
        if let Some(refusal) = believed {
            return Ok(Err(refusal));
        }
        let begins = tokio::select! {
            found = attempts.next(), if !attempts.is_empty() => match found {
                Some(Some(found)) => {
                    let (stream, keyed): (Stream, Keyed) = found?;
                    return Ok(keyed.map(|ticket| (stream, ticket)));
                }
                _ => false,
            },
            found = &mut lookup => {
                if let Ok(mut found) = found {
                    found.retain(|address| Some(*address) != last);
                    others = found;
                }
                lookup.set(look_up(BETWEEN_LOOKUPS.max(searching.pause(started))));
                attempts.is_empty()
            }
            _ = &mut next => {
                woken = None;
                true
            }
            _ = news => {
                let (answers, now) = (provers.answers.lock().unwrap(), Instant::now());
                // Each connection wakes the others. If it ends at once, because nobody may prove the password now or
                // because a router accepts for a computer that is away, they would wake each other without end.
                let is_due = woken.map_or(true, |at| answers.is_trusted(now) && now.duration_since(at) >= BETWEEN_WOKEN);
                // The news may be from an attempt of this search.
                let begins = is_due && !answers.must_wait(now) && connected.load(Ordering::Relaxed) == 0;
                if begins {
                    woken = Some(now);
                }
                begins
            }
        };
        if begins {
            // One that waits for an answer to the password does not keep others from connecting.
            let connecting = attempts.len().saturating_sub(connected.load(Ordering::Relaxed));
            if connecting < MOST_CONNECTING {
                // The user may choose another one, or none, while the network is away.
                if is_behind_proxy() {
                    attempts.push(attempt(None));
                } else {
                    // A name can have ten addresses. The computer is most likely where it was.
                    attempts.extend(last.map(Some).map(&attempt));
                    attempts.extend(others.get(turn % others.len().max(1)).copied().map(Some).map(&attempt));
                    turn += 1;
                }
            }
            next.as_mut().reset(Instant::now() + searching.pause(started));
        }
    }
}

/// What the program of a session has to do next.
pub(crate) enum Next {
    /// What the stream returns otherwise.
    Read(Option<Result<BytesMut, io::Error>>),
    /// The session is over. The viewer logs in again.
    LogIn,
    /// Somebody has ended the session at the computer.
    Ended,
    /// It cannot go on, for example because the password was changed.
    Failed(hbb_common::anyhow::Error),
}

type Search = BoxFuture<'static, ResultType<Stream>>;
type Question = BoxFuture<'static, (Stream, Option<BytesMut>)>;

/// Reads from the computer, and moves the session to another connection when nothing arrives.
pub(crate) struct Keeper {
    kind: Kind,
    timer: Interval,
    silence: Silence,
    /// Since when the network is away.
    away_since: Option<Instant>,
    /// The old connection speaks again, and has been asked whether it is current.
    asked: Option<Asked>,
    last_number: i64,
    search: Option<Search>,
    question: Option<Question>,
}

struct Asked {
    /// The number of the first question. The answer to a later one says the same.
    first: i64,
    next: Instant,
}

pub(crate) fn kind_of(conn_type: ConnType) -> Kind {
    match conn_type {
        ConnType::FILE_TRANSFER => moving_kind::FILES,
        ConnType::VIEW_CAMERA => moving_kind::CAMERA,
        ConnType::TERMINAL => moving_kind::TERMINAL,
        ConnType::PORT_FORWARD | ConnType::RDP => moving_kind::TUNNEL,
        _ => moving_kind::CONTROL,
    }
}

impl Keeper {
    pub(crate) fn new(conn_type: ConnType) -> Self {
        let kind = kind_of(conn_type);
        // In a tunnel the host says something only every few seconds.
        let silence = if kind.number == moving_kind::TUNNEL.number {
            Silence::after(SIGN_OF_LIFE + Duration::from_secs(3))
        } else {
            Silence::default()
        };
        let mut timer = interval(super::silence::PERIOD);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self {
            kind,
            timer,
            silence,
            away_since: None,
            asked: None,
            last_number: 0,
            search: None,
            question: None,
        }
    }

    /// Whether the network was away, and what arrives may have waited in the old connection since then.
    pub(crate) fn catches_up(&self) -> bool {
        self.away_since.is_some()
    }

    /// The session goes on: with another connection, or everything that waited in the old one has arrived.
    fn is_current(&mut self) {
        self.away_since = None;
        self.asked = None;
        self.search = None;
    }

    /// Asks the old connection, when it speaks again after the network was away. The host sends this back.
    async fn ask(&mut self, peer: &mut Stream) {
        let Some(asked) = self.asked.as_ref().filter(|asked| Instant::now() >= asked.next) else {
            return;
        };
        let first = asked.first;
        self.last_number += 1;
        let mut message = Message::new();
        message.set_test_delay(TestDelay { time: self.last_number, from_client: true, ..Default::default() });
        // If this is cancelled, the next round asks.
        let next = match peer.send(&message).await {
            Ok(()) => ASK_AGAIN,
            Err(_) => super::silence::PERIOD,
        };
        self.asked = Some(Asked { first, next: Instant::now() + next });
    }

    fn is_answered_by(&self, bytes: &[u8]) -> bool {
        const LONGEST: usize = 64;
        let Some(asked) = self.asked.as_ref().filter(|_| bytes.len() <= LONGEST) else {
            return false;
        };
        let message = Message::parse_from_bytes(bytes).ok().and_then(|message| message.union);
        matches!(message, Some(message::Union::TestDelay(delay)) if delay.from_client && delay.time >= asked.first)
    }

    /// The next message of the computer. `find` looks for it (`Client::find_again`). If the program cannot
    /// take a message now (`takes_message`), this only goes on with what has to be done. It can be
    /// cancelled at any time.
    pub(crate) async fn next(
        &mut self,
        peer: &mut Stream,
        takes_message: bool,
        find: impl Fn() -> Search,
    ) -> Next {
        loop {
            self.ask(peer).await;
            tokio::select! {
                biased;
                answer = async {
                    match self.question.as_mut() {
                        Some(question) => question.await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.question = None;
                    let (connection, answer) = answer;
                    let Stream::Tcp(connection) = connection;
                    let answer = match answer {
                        Some(answer) => Some(peer.tcp().answered(connection, &answer)),
                        None => {
                            connection.abandon();
                            None
                        }
                    };
                    match answer {
                        Some(Ok(Answer::Moved)) => {
                            self.is_current();
                            self.silence.is_back();
                        }
                        Some(Ok(Answer::Refused(true))) => return Next::Ended,
                        Some(Ok(Answer::Refused(false))) => return Next::LogIn,
                        // The network has gone again, or the host has given a wrong answer. The search
                        // begins anew until the host has given up waiting.
                        Some(Err(_)) | None => {}
                    }
                }
                found = async {
                    match self.search.as_mut() {
                        Some(search) => search.await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.search = None;
                    let mut connection = match found {
                        Ok(connection) => connection,
                        // The session lives.
                        Err(_) if self.asked.is_some() => continue,
                        Err(error) => return Next::Failed(error),
                    };
                    let Some(question) = peer.tcp().ask(connection.tcp()) else {
                        return Next::LogIn;
                    };
                    self.question = Some(Box::pin(async move {
                        let answer = timeout(ANSWER_LIMIT, async {
                            connection.send_bytes(question).await.ok()?;
                            loop {
                                let message = connection.next().await?.ok()?;
                                // Before its answer a host sends what every new connection gets.
                                if is_answer(&message) {
                                    return Some(message);
                                }
                            }
                        });
                        let answer = answer.await.ok().flatten();
                        (connection, answer)
                    }));
                }
                result = async {
                    if takes_message {
                        peer.next().await
                    } else {
                        Some(Err(peer.tcp().keep_up().await))
                    }
                } => {
                    if let Some(Ok(bytes)) = &result {
                        if self.is_answered_by(bytes) {
                            self.is_current();
                        }
                    }
                    return Next::Read(result);
                }
                _ = self.timer.tick(), if peer.can_move() => {
                    if let Some(next) = self.look(peer, &find) {
                        return next;
                    }
                }
            }
        }
    }

    /// Once in each period. Begins to look for the computer when nothing arrives, and asks the old connection
    /// when that speaks again.
    fn look(&mut self, peer: &mut Stream, find: &impl Fn() -> Search) -> Option<Next> {
        self.silence.tick(Some(peer.reads()));
        if !peer.is_lost() && !self.silence.hears_nothing() {
            // Everything in a tunnel, a transfer and a terminal is kept until the peer has it, so another connection would have to
            // carry again what waits in this one.
            let is_shown_live = [moving_kind::CONTROL.number, moving_kind::CAMERA.number].contains(&self.kind.number);
            let shows_silence = is_shown_live || self.kind.number == moving_kind::TERMINAL.number;
            if !is_shown_live && self.question.is_none() {
                self.search = None;
            }
            if !shows_silence {
                if self.question.is_none() {
                    self.is_current();
                }
            } else if self.away_since.is_some() && self.asked.is_none() {
                self.asked = Some(Asked { first: self.last_number + 1, next: Instant::now() });
            }
            return None;
        }
        if self.asked.take().is_some() {
            // It is silent once more. The answer would come behind what is from before the first time only.
            self.away_since = None;
        }
        let away_since = *self.away_since.get_or_insert_with(Instant::now);
        if away_since.elapsed() >= self.kind.keep {
            // The host has given up too.
            return Some(Next::LogIn);
        }
        if self.search.is_none() && self.question.is_none() {
            log::info!("The remote computer does not answer; looking for it");
            self.search = Some(find());
        }
        None
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "network_return_tests.rs"]
mod tests;
