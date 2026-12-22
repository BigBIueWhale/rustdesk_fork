//! How a session of the viewer goes on when the network was away (R-F5).
//!
//! TCP waits twice as long after each failed attempt, and does not notice that the network is back.
//! So the viewer looks for the computer itself while nothing arrives: it opens a new connection every
//! half second and proves the password on it. The session then goes on there
//! (`hbb_common::moving_session`). If the old connection speaks first, nothing has happened.

use super::{silence::Silence, ViewerKeyingError};
use crate::common::moving_kind;
use hbb_common::{
    bytes::BytesMut,
    cpace::{HandshakeError, Ticket},
    futures::{future::BoxFuture, stream::FuturesUnordered, StreamExt},
    log,
    moving_session::is_answer,
    rendezvous_proto::ConnType,
    tcp::{
        moving::{Answer, Kind, SIGN_OF_LIFE},
        FramedStream,
    },
    tokio::{
        self,
        net::lookup_host,
        sync::Notify,
        time::{interval, sleep, timeout, Duration, Instant, Interval, MissedTickBehavior},
    },
    ResultType, Stream,
};
use std::{
    collections::BTreeMap,
    io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, Weak,
    },
};

/// Between two attempts to connect. After the first minute it is twice as long.
const BETWEEN_ATTEMPTS: Duration = Duration::from_millis(500);
/// An attempt gets so long, for a slow network. So several of them are on their way at once.
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const MOST_ATTEMPTS: usize = 6;
/// The answer of the host to the question whether the session goes on. It needs one round trip.
const ANSWER_LIMIT: Duration = Duration::from_secs(4);
/// Between two attempts to look up a name. The system asks for several seconds itself.
const BETWEEN_LOOKUPS: Duration = Duration::from_secs(2);

/// Those that look for the same computer. A tunnel can have a hundred connections. Together they do not
/// make many more attempts than one session, and as soon as one succeeds the others try at once.
#[derive(Default)]
struct Searchers {
    count: AtomicUsize,
    reached: Notify,
}

static SEARCHERS: Mutex<BTreeMap<String, Weak<Searchers>>> = Mutex::new(BTreeMap::new());

struct Searching(Arc<Searchers>);

impl Searching {
    fn begin(target: &str) -> Self {
        let mut all = SEARCHERS.lock().unwrap();
        all.retain(|_, searchers| searchers.strong_count() > 0);
        let known = all.get(target).and_then(Weak::upgrade);
        let searchers = known.unwrap_or_else(|| {
            let new = Arc::<Searchers>::default();
            all.insert(target.to_owned(), Arc::downgrade(&new));
            new
        });
        searchers.count.fetch_add(1, Ordering::Relaxed);
        Self(searchers)
    }

    fn pause(&self, started: Instant) -> Duration {
        let others = self.0.count.load(Ordering::Relaxed).saturating_sub(4) as u32;
        let pause = BETWEEN_ATTEMPTS + BETWEEN_ATTEMPTS / 4 * others;
        if started.elapsed() < Duration::from_secs(60) {
            pause
        } else {
            pause * 2
        }
    }
}

impl Drop for Searching {
    fn drop(&mut self) {
        self.0.count.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) type Keyed = Result<Option<Ticket>, ViewerKeyingError>;

/// Connects as soon as the computer can be reached, and returns the first connection on which `key`
/// has an answer to the password. `last` is where the computer was.
pub(super) async fn find<K, F>(target: &str, last: Option<SocketAddr>, key: K) -> (Stream, Keyed)
where
    K: Fn(Stream) -> F,
    F: std::future::Future<Output = (Stream, Keyed)>,
{
    let searching = Searching::begin(target);
    let reached = &searching.0.reached;
    let started = Instant::now();
    let mut addresses: Vec<SocketAddr> = last.into_iter().collect();
    let look_up = |pause| async move {
        sleep(pause).await;
        lookup_host(target).await.map(|found| found.collect::<Vec<_>>())
    };
    let lookup = look_up(Duration::ZERO);
    tokio::pin!(lookup);
    // An old version closes the connection without a word if the password is wrong, and so does a
    // network that goes away again.
    let without_a_word = AtomicUsize::new(0);
    let mut attempts = FuturesUnordered::new();
    let mut turn = 0;
    let attempt = |address| {
        let (key, without_a_word) = (&key, &without_a_word);
        async move {
            let limit = CONNECT_LIMIT.as_millis() as u64;
            let stream = FramedStream::new(address, None, limit).await.ok()?;
            reached.notify_waiters();
            let (stream, keyed) = key(Stream::Tcp(stream)).await;
            match keyed {
                Err(ViewerKeyingError::Handshake(HandshakeError::Io)) => None,
                Err(ViewerKeyingError::Handshake(HandshakeError::PeerConfirmationUnavailable)) => {
                    let before = without_a_word.fetch_add(1, Ordering::Relaxed);
                    (before > 0).then_some((stream, keyed))
                }
                keyed => Some((stream, keyed)),
            }
        }
    };
    let next = sleep(Duration::ZERO);
    tokio::pin!(next);
    loop {
        let begins = tokio::select! {
            found = attempts.next(), if !attempts.is_empty() => match found {
                Some(Some(found)) => return found,
                _ => false,
            },
            found = &mut lookup => {
                if let Ok(found) = found {
                    addresses = found;
                }
                lookup.set(look_up(BETWEEN_LOOKUPS));
                false
            }
            _ = &mut next => true,
            _ = reached.notified() => true,
        };
        if begins {
            if attempts.len() < MOST_ATTEMPTS && !addresses.is_empty() {
                attempts.push(attempt(addresses[turn % addresses.len()]));
                turn += 1;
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
    search: Option<Search>,
    question: Option<Question>,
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
            search: None,
            question: None,
        }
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
                            self.away_since = None;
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
                } => return Next::Read(result),
                _ = self.timer.tick(), if peer.can_move() => {
                    if let Some(next) = self.look(peer, &find) {
                        return next;
                    }
                }
            }
        }
    }

    /// Once in each period. Begins to look for the computer when nothing arrives, and stops when the old
    /// connection speaks again.
    fn look(&mut self, peer: &mut Stream, find: &impl Fn() -> Search) -> Option<Next> {
        self.silence.tick(Some(peer.reads()));
        if !peer.is_lost() && !self.silence.hears_nothing() {
            if self.question.is_none() {
                self.away_since = None;
                self.search = None;
            }
            return None;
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
