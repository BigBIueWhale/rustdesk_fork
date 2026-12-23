//! A `FramedStream` that goes on with another connection (`moving_session`).
//!
//! After the login every frame begins with its form. The program notices nothing of a lost
//! connection: what it sends is kept or, if it is worth nothing later, dropped, and nothing arrives
//! until the session has moved. One task owns the stream, so a move is one step for everybody.

use super::*;
use crate::{
    config::{Config, PermanentPasswordInForce},
    log,
    message_proto::{message::Union, misc, Message as Msg},
    moving_session::{cost, Ask, Broken, Channel, Frame, Half, Id, Role, Secret, ASK, FLEETING, MESSAGE},
};
use bytes::Buf;
use std::{
    any::Any,
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::{
    sync::Notify,
    time::{sleep_until, Instant},
};

/// The peer learns so soon what this side has, and can forget it.
const REPORT_BYTES: usize = 64 * 1024;
/// Whoever sends something so long wants to know how fast the line is, and sends the next one when this one has arrived.
pub const REPORT_MESSAGE: usize = 8 * 1024;
const REPORT_DELAY: Duration = Duration::from_millis(100);
/// The host sends something at least so often. Otherwise the viewer of a tunnel would not notice that
/// the network is away.
pub const SIGN_OF_LIFE: Duration = Duration::from_secs(5);
/// Sound that is sent faster than the network takes it is dropped.
const SOUND_FRAMES_WAITING: usize = 64;
/// So many frames wait for a writer that is busy with a long one. Nobody points or types so much. A peer
/// that takes nothing for so long is gone.
const MOST_FRAMES_WAITING: usize = 1 << 17;
/// The longest message in a tunnel. One read from a program gives 8 KB, and never more than 64.
pub const TUNNEL_MESSAGE: usize = 1 << 20;

/// How much the connections of this process keep. Each may always keep `SMALL`, so one that is
/// stuck does not stop the others, and up to `LARGE` as long as all of them together have more than
/// `SMALL` by no more than `SHARED`. With 16 sessions and 256 tunnels that is some 125 MB, and on a phone
/// 25. While they wait for the network there is a sealed copy too. What waits in a tunnel for its program to
/// take it can be as much again: the peer keeps no more either.
const MOBILE: bool = cfg!(any(target_os = "android", target_os = "ios"));
const SMALL: usize = if MOBILE { 64 * 1024 } else { 256 * 1024 };
const LARGE: usize = if MOBILE { 2 << 20 } else { LARGE_ON_A_COMPUTER };
const LARGE_ON_A_COMPUTER: usize = 8 << 20;
/// A peer that waits for confirmations sends no more than this without one, apart from what cannot wait.
pub const MOST_UNCONFIRMED: usize = LARGE_ON_A_COMPUTER;
const SHARED: usize = if MOBILE { 8 << 20 } else { 56 << 20 };
/// What cannot wait, such as a key or an answer, may exceed `LARGE` by this: some small messages, and one
/// that is as long as any can be, such as the list of a large folder. A session that needs more is
/// broken.
const RESERVE: usize = (1 << 20) + crate::cpace::MAX_SESSION_PACKET;

/// How much a tunnel reads that its program does not take. A peer that waits for room as this side does
/// never has more than this unconfirmed, on any platform. So this side always reads on, and sees what the
/// peer has confirmed behind it. Otherwise two programs that both write first would wait for ever.
const INBOX: usize = LARGE_ON_A_COMPUTER + TUNNEL_MESSAGE + 1024;

/// What all connections together keep beyond `SMALL`.
static KEPT: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct Share {
    own: usize,
}

impl Share {
    fn set(&mut self, own: usize) {
        let before = self.own.saturating_sub(SMALL);
        let after = own.saturating_sub(SMALL);
        self.own = own;
        if after > before {
            KEPT.fetch_add(after - before, Ordering::Relaxed);
        } else {
            KEPT.fetch_sub(before - after, Ordering::Relaxed);
        }
    }

    fn has_room(&self) -> bool {
        self.own < SMALL || self.own < LARGE && KEPT.load(Ordering::Relaxed) < SHARED
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.set(0);
    }
}

/// What the program has to know of its stream without holding it.
#[derive(Clone)]
pub struct Signals(Arc<State>);

struct State {
    has_room: AtomicBool,
    room: Notify,
    /// How many bytes the peer has not confirmed, without what is fleeting.
    unconfirmed: AtomicUsize,
    confirmed: Notify,
    is_delivered: AtomicBool,
    delivered: Notify,
    moved: Notify,
}

/// Of a session that does not move: there is always room.
impl Default for Signals {
    fn default() -> Self {
        Self(Arc::new(State {
            has_room: AtomicBool::new(true),
            room: Notify::new(),
            unconfirmed: AtomicUsize::new(0),
            confirmed: Notify::new(),
            is_delivered: AtomicBool::new(true),
            delivered: Notify::new(),
            moved: Notify::new(),
        }))
    }
}

impl Signals {
    /// Returns when the stream can keep more. Files and tunnels read their source only then.
    pub async fn room(&self) {
        loop {
            let changed = self.0.room.notified();
            if self.0.has_room.load(Ordering::Acquire) {
                return;
            }
            changed.await;
        }
    }

    /// How much the peer has not confirmed yet, without what is worth nothing later, such as pictures. In a session that
    /// does not move nobody knows it, and it is zero.
    pub fn unconfirmed(&self) -> usize {
        self.0.unconfirmed.load(Ordering::Acquire)
    }

    /// Returns when no more than this is unconfirmed.
    pub async fn confirmed_up_to(&self, bytes: usize) {
        loop {
            let changed = self.0.confirmed.notified();
            if self.unconfirmed() <= bytes {
                return;
            }
            changed.await;
        }
    }

    fn set_unconfirmed(&self, bytes: usize) {
        if self.0.unconfirmed.swap(bytes, Ordering::AcqRel) > bytes {
            self.0.confirmed.notify_waiters();
        }
    }

    /// Whether the peer's program has taken everything that has to arrive.
    pub fn is_delivered(&self) -> bool {
        self.0.is_delivered.load(Ordering::Acquire)
    }

    /// Returns when `is_delivered`. Until then the end of the session would lose something.
    pub async fn delivered(&self) {
        loop {
            let changed = self.0.delivered.notified();
            if self.is_delivered() {
                return;
            }
            changed.await;
        }
    }

    fn set_delivered(&self, is_delivered: bool) {
        self.0.is_delivered.store(is_delivered, Ordering::Release);
        if is_delivered {
            self.0.delivered.notify_waiters();
        }
    }

    /// Returns once after each time that the session has gone on with another connection.
    pub async fn moved(&self) {
        self.0.moved.notified().await;
    }

    fn set_room(&self, has_room: bool) {
        if self.0.has_room.swap(has_room, Ordering::AcqRel) != has_room && has_room {
            self.0.room.notify_waiters();
        }
    }
}

/// The type of a session, and what follows from it.
#[derive(Clone, Copy)]
pub struct Kind {
    pub number: u8,
    /// How long the host waits for the viewer.
    pub keep: Duration,
    /// Something is written only as fast as the network takes it, because pictures go the same way.
    pub is_live: bool,
}

/// A viewer that has proved the password on a new connection, and asks for a session there.
struct Arrival {
    stream: FramedStream,
    ask: Ask,
    credential_generation: u64,
}

enum Entry {
    Live(mpsc::Sender<Arrival>),
    /// Somebody has ended it at the host, so the viewer does not log in again by itself.
    Ended(Instant),
}

const REMEMBER_ENDED: Duration = Duration::from_secs(300);

lazy_static::lazy_static! {
    static ref SESSIONS: Mutex<HashMap<Id, Entry>> = Default::default();
}

struct Registration {
    id: Id,
    ended_on_purpose: bool,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut sessions = SESSIONS.lock().unwrap();
        sessions.remove(&self.id);
        sessions.retain(|_, entry| match entry {
            Entry::Live(_) => true,
            Entry::Ended(at) => at.elapsed() < REMEMBER_ENDED,
        });
        if self.ended_on_purpose {
            sessions.insert(self.id, Entry::Ended(Instant::now()));
        }
    }
}

struct Host {
    arrivals: mpsc::Receiver<Arrival>,
    password: PermanentPasswordInForce,
    keep: Duration,
    registration: Registration,
}

pub(super) struct Moving {
    half: Half,
    host: Option<Host>,
    is_live: bool,
    /// The writer of the former connection. The new one begins after its end.
    leaving: Option<JoinHandle<()>>,
    next: Option<(KeyedStream, Option<Frame>)>,
    /// What the writer has no place for yet.
    backlog: VecDeque<(Frame, Option<Completion>)>,
    /// What has arrived while the program could not take it.
    inbox: VecDeque<Frame>,
    inbox_bytes: usize,
    longest_message: Option<usize>,
    /// The peer has said that the session is over.
    has_ended: bool,
    /// This side has said so.
    has_said_end: bool,
    /// Whether the peer's frames have a form already. The viewer says so.
    has_begun: bool,
    unreported: usize,
    report_at: Option<Instant>,
    /// See `withhold_reports`.
    withholds: bool,
    sent_at: Instant,
    share: Share,
    signals: Signals,
    lost_at: Option<Instant>,
    /// `reads` of the former connections.
    reads: u64,
}

/// Tells the program that its message was written. In a session that moves that is certain once the
/// message is kept, and what is not kept does not matter any more.
pub(super) struct Completion {
    pub(super) sender: Option<oneshot::Sender<io::Result<()>>>,
    pub(super) is_certain: bool,
}

impl Completion {
    pub(super) fn finish(mut self, result: io::Result<()>) {
        let result = if self.is_certain { Ok(()) } else { result };
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(result);
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.is_certain {
            if let Some(sender) = self.sender.take() {
                let _ = sender.send(Ok(()));
            }
        }
    }
}

/// What becomes of a message when the network is slow or goes away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Worth {
    /// It has a number, and is kept until the peer has reported it.
    Kept,
    /// Nobody needs it after the network was away, so it has no number and is dropped then. As long as the
    /// connection lives it arrives, however slow that is: a receipt, the answer to a probe and the end of
    /// a click are sent only once.
    Fleeting,
    /// Nobody needs it later than now.
    Sound,
}

pub(super) fn worth_of(message: &impl Message) -> Worth {
    let message: &dyn Any = message;
    match message.downcast_ref::<Msg>().and_then(|message| message.union.as_ref()) {
        Some(Union::AudioFrame(_)) => Worth::Sound,
        Some(
            Union::VideoFrame(_)
            | Union::VideoFrameReceipt(_)
            | Union::TestDelay(_)
            | Union::CursorPosition(_)
            | Union::MouseEvent(_)
            | Union::PointerDeviceEvent(_),
        ) => Worth::Fleeting,
        Some(Union::Misc(misc)) => match misc.union {
            Some(
                misc::Union::RefreshVideo(_) | misc::Union::RefreshVideoDisplay(_) | misc::Union::NeedsKeyFrame(_),
            ) => Worth::Fleeting,
            _ => Worth::Kept,
        },
        _ => Worth::Kept,
    }
}

/// What came of a question to the host.
pub enum Answer {
    /// The session goes on.
    Moved,
    /// The host does not know it any more. `true` if somebody has ended it there on purpose.
    Refused(bool),
}

/// Gives the connection to the session that `ask` names, if it exists here. Otherwise the host has to
/// send the returned frame on it. The viewer can log in there then.
///
/// A session that has not looked at the last questions yet, or is just ending, takes no more. Whether it
/// goes on is not known then, so this closes the connection without an answer, and the viewer asks again.
pub fn hand_over(
    stream: FramedStream,
    ask: &[u8],
    credential_generation: u64,
) -> Result<(), (FramedStream, Bytes)> {
    let refused = |on_purpose| whole(Frame::Refused(on_purpose));
    let Ok(Frame::Ask(ask)) = Frame::parse(Bytes::copy_from_slice(ask)) else {
        return Err((stream, refused(false)));
    };
    let sessions = SESSIONS.lock().unwrap();
    match sessions.get(&ask.id) {
        Some(Entry::Live(session)) => {
            let arrival = Arrival { stream, ask, credential_generation };
            if let Err(
                mpsc::error::TrySendError::Full(arrival)
                | mpsc::error::TrySendError::Closed(arrival),
            ) = session.try_send(arrival)
            {
                arrival.stream.abandon();
            }
            Ok(())
        }
        Some(Entry::Ended(_)) => Err((stream, refused(true))),
        None => Err((stream, refused(false))),
    }
}

pub fn is_ask(message: &[u8]) -> bool {
    message.first() == Some(&ASK)
}

fn whole(frame: Frame) -> Bytes {
    let (form, rest) = frame.split();
    let mut bytes = BytesMut::with_capacity(1 + rest.len());
    bytes.extend_from_slice(&[form]);
    bytes.extend_from_slice(&rest);
    bytes.freeze()
}

fn length(frame: &Frame) -> usize {
    match frame {
        Frame::Message(message) | Frame::Fleeting(message) => message.len(),
        _ => 0,
    }
}

fn cost_of(frame: &Frame) -> usize {
    match frame {
        Frame::Message(message) | Frame::Fleeting(message) => cost(message),
        _ => 0,
    }
}

impl KeyedStream {
    fn frames_waiting(&self) -> usize {
        WRITER_CHANNEL_CAP - self.writer_admission.frames.available_permits()
    }

    /// Whether the writer can take a message of this length now. An error means that it has ended.
    fn may_enqueue(&self, length: usize) -> Result<bool, Error> {
        let admission = &self.writer_admission;
        if admission.frames.is_closed() || self.writer_tx.is_closed() {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let bytes = length + sodiumoxide::crypto::secretbox::MACBYTES;
        Ok(admission.frames.available_permits() > 0
            && admission.ciphertext_bytes.available_permits() >= bytes)
    }

    /// The cap of a keyed stream only becomes smaller (R-S7).
    fn expect_at_most(&mut self, message: usize) {
        let codec = self.read.codec_mut();
        let sealed = 1 + message + sodiumoxide::crypto::secretbox::MACBYTES;
        codec.set_max_packet_length(codec.max_packet_length().min(sealed));
    }

    /// Ends this connection now, whatever is still on its way in it.
    fn retire(mut self) -> Option<JoinHandle<()>> {
        self.reset.on_close();
        self.writer_admission.close();
        let writer = self.writer.take();
        if let Some(writer) = &writer {
            writer.abort();
        }
        writer
    }
}

impl FramedStream {
    /// This side is the viewer, and its login has just succeeded.
    pub fn move_as_viewer(&mut self, kind: Kind) -> ResultType<()> {
        // The peer's frames have a form from its answer on.
        self.begin_moving(Role::Viewer, kind, None)
    }

    /// This side is the host, and has just sent the answer to the login. `password` is what the session
    /// authenticated with.
    pub fn move_as_host(
        &mut self,
        kind: Kind,
        password: PermanentPasswordInForce,
    ) -> ResultType<()> {
        self.begin_moving(Role::Host, kind, Some(password))
    }

    fn begin_moving(
        &mut self,
        role: Role,
        kind: Kind,
        password: Option<PermanentPasswordInForce>,
    ) -> ResultType<()> {
        let StreamState::Keyed(connection) = &mut self.state else {
            bail!("only a session with a password can move");
        };
        let Some(secret) = connection.secret.take() else {
            bail!("the session has begun to move already");
        };
        if role == Role::Viewer {
            connection.enqueue(None, &whole(Frame::Begin), None)?;
        }
        let half = Half::new(role, secret, kind.number);
        let host = password.map(|password| {
            // A viewer has one question at a time.
            let (session, arrivals) = mpsc::channel(2);
            let id = half.id();
            SESSIONS.lock().unwrap().insert(id, Entry::Live(session));
            let registration = Registration { id, ended_on_purpose: false };
            Host { arrivals, password, keep: kind.keep, registration }
        });
        self.moving = Some(Box::new(Moving {
            half,
            host,
            is_live: kind.is_live,
            leaving: None,
            next: None,
            backlog: VecDeque::new(),
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            longest_message: None,
            has_ended: false,
            has_said_end: false,
            has_begun: role == Role::Viewer,
            unreported: 0,
            report_at: None,
            withholds: false,
            sent_at: Instant::now(),
            share: Share::default(),
            signals: Signals::default(),
            lost_at: None,
            reads: 0,
        }));
        Ok(())
    }

    /// No later message of the peer is longer than this. If one is, the connection ends before it is read.
    pub fn expect_at_most(&mut self, message: usize) {
        if let StreamState::Keyed(connection) = &mut self.state {
            connection.expect_at_most(message);
        }
        if let Some(moving) = &mut self.moving {
            moving.longest_message = Some(message);
        }
    }

    pub fn can_move(&self) -> bool {
        self.moving.is_some()
    }

    /// The session has no connection at the moment.
    pub fn is_lost(&self) -> bool {
        self.moving.as_ref().map_or(false, |moving| moving.lost_at.is_some())
    }

    /// Takes the connection away from a program that has given it to another session.
    pub fn take(&mut self) -> Self {
        let gone = Self {
            state: StreamState::Gone,
            local_addr: self.local_addr,
            poison: true,
            remote_addr: None,
            reset: Reset::default(),
            moving: None,
            sent_bytes: 0,
        };
        std::mem::replace(self, gone)
    }

    /// Without a session that moves there is always room, and it never moves.
    pub fn signals(&self) -> Signals {
        match &self.moving {
            Some(moving) => moving.signals.clone(),
            None => Signals::default(),
        }
    }

    /// Somebody ends the session at the host, so the viewer must not log in again by itself.
    pub fn end_on_purpose(&mut self) {
        if let Some(host) = self.moving.as_mut().and_then(|moving| moving.host.as_mut()) {
            host.registration.ended_on_purpose = true;
        }
    }

    /// The viewer asks on `connection` to continue there. It has to send the returned message on it, and
    /// give the answer to `answered`. From now on the former connection is dead.
    pub fn ask(&mut self, connection: &FramedStream) -> Option<Bytes> {
        let StreamState::Keyed(connection) = &connection.state else {
            return None;
        };
        let channel = connection.channel.clone();
        self.lose();
        let (_, ask) = self.moving.as_mut()?.half.ask(channel)?;
        Some(whole(ask))
    }

    /// Leaves a connection on which this side has asked, and has no answer. The host may have agreed, and
    /// learns at once that nobody is there.
    pub fn abandon(self) {
        if let StreamState::Keyed(connection) = self.into_state() {
            connection.retire();
        }
    }

    pub fn answered(&mut self, connection: FramedStream, answer: &[u8]) -> Result<Answer, Broken> {
        let moving = self.moving.as_mut().ok_or(Broken)?;
        let answer = Frame::parse(Bytes::copy_from_slice(answer)).and_then(|answer| {
            let refused = match answer {
                Frame::Refused(on_purpose) => Some(on_purpose),
                _ => None,
            };
            let generation = moving.half.asked().ok_or(Broken)?;
            moving.half.receive(generation, answer)?;
            Ok(refused)
        });
        let refused = match answer {
            Ok(refused) => refused,
            Err(broken) => {
                connection.abandon();
                return Err(broken);
            }
        };
        let StreamState::Keyed(connection) = connection.into_state() else {
            return Err(Broken);
        };
        if let Some(on_purpose) = refused {
            // The peer may be another computer. It must not get what was meant for the first one.
            self.moving = None;
            self.poison = true;
            return Ok(Answer::Refused(on_purpose));
        }
        moving.next = Some((connection, None));
        Ok(Answer::Moved)
    }

    /// The connection has broken, but not the session.
    fn lose(&mut self) {
        if let Some(moving) = &mut self.moving {
            if let Some(link) = moving.half.link() {
                moving.half.lost(link);
            }
        }
        self.disconnect();
    }

    fn disconnect(&mut self) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        if let StreamState::Keyed(connection) =
            std::mem::replace(&mut self.state, StreamState::Gone)
        {
            moving.reads = moving.reads.wrapping_add(connection.read.codec().reads);
            moving.leaving = connection.retire();
            log::info!("A session has lost its connection and waits for another one");
        }
        // The peer sends again what was not taken.
        moving.inbox.clear();
        moving.inbox_bytes = 0;
        moving.backlog.clear();
        moving.report_at = None;
        moving.lost_at.get_or_insert_with(Instant::now);
    }

    pub(super) fn moving_reads(&self) -> u64 {
        self.moving.as_ref().map_or(0, |moving| moving.reads)
    }

    /// Sends a message of the program, or keeps it for the next connection.
    pub(super) fn send_moving(
        &mut self,
        message: Bytes,
        worth: Worth,
        completion: Option<oneshot::Sender<io::Result<()>>>,
    ) -> ResultType<()> {
        let Some(moving) = &mut self.moving else {
            bail!("this session does not move");
        };
        let is_up = matches!(self.state, StreamState::Keyed(_));
        let completion = completion.map(|sender| Completion {
            sender: Some(sender),
            is_certain: true,
        });
        if worth != Worth::Kept {
            let is_late = !moving.backlog.is_empty()
                || matches!(&self.state, StreamState::Keyed(connection)
                    if connection.frames_waiting() >= SOUND_FRAMES_WAITING);
            if !is_up || worth == Worth::Sound && is_late && completion.is_none() {
                return Ok(());
            }
            if moving.backlog.len() >= MOST_FRAMES_WAITING {
                log::warn!("The peer takes nothing any more");
                self.lose();
                return Ok(());
            }
            self.transmit(Frame::Fleeting(message), completion);
            return Ok(());
        }
        if moving.share.own > LARGE + RESERVE {
            bail!("the peer does not take what this side sends");
        }
        let frame = moving.half.send(message);
        moving.keep_account();
        // A file goes on when its part is kept. A clip beside pictures waits until it is written.
        let completion = completion.filter(|_| moving.is_live);
        if let Some(frame) = frame.filter(|_| is_up) {
            self.transmit(frame, completion);
        }
        Ok(())
    }

    fn transmit(&mut self, frame: Frame, completion: Option<Completion>) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        moving.sent_at = Instant::now();
        moving.backlog.push_back((frame, completion));
        self.write_backlog();
    }

    /// Gives the writer what it has a place for. A connection that cannot take a message with a number
    /// is lost, because the peer counts what it gets.
    fn write_backlog(&mut self) {
        let (Some(moving), StreamState::Keyed(connection)) = (&mut self.moving, &mut self.state)
        else {
            return;
        };
        while let Some((frame, _)) = moving.backlog.front() {
            match connection.may_enqueue(length(frame) + 1) {
                Ok(true) => {}
                Ok(false) => return,
                Err(_) => return self.lose(),
            }
            let Some((frame, completion)) = moving.backlog.pop_front() else {
                return;
            };
            let (form, rest) = frame.split();
            if let Err(error) = connection.enqueue(Some(form), &rest, completion) {
                log::warn!("A message could not be sent: {error}");
                return self.lose();
            }
        }
    }

    fn report(&mut self) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        moving.report_at = None;
        moving.unreported = 0;
        let report = if moving.withholds { moving.half.repeat_report() } else { moving.half.report() };
        if let Some(report) = report {
            self.transmit(report, None);
        }
    }

    /// While the program has more than it can work on, the peer does not learn what has arrived. So it sends only what may
    /// exceed its limit, such as a cancellation or an answer, and no files. The program still takes all of it.
    pub fn withhold_reports(&mut self, withholds: bool) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        if moving.withholds && !withholds && moving.half.has_news() {
            moving.report_at = Some(Instant::now());
        }
        moving.withholds = withholds;
    }

    /// The next message for the program.
    pub(super) async fn next_moving(&mut self) -> Option<Result<BytesMut, Error>> {
        loop {
            let moving = self.moving.as_mut()?;
            if let Some(frame) = moving.inbox.pop_front() {
                let length = length(&frame);
                moving.inbox_bytes -= cost_of(&frame);
                let has_number = matches!(frame, Frame::Message(_));
                let link = moving.half.link();
                let message = link.map_or(Ok(None), |link| moving.half.receive(link, frame));
                if has_number && !moving.withholds {
                    moving.unreported += length;
                    let soon = Instant::now() + REPORT_DELAY;
                    moving.report_at.get_or_insert(soon);
                    if moving.unreported >= REPORT_BYTES || length >= REPORT_MESSAGE {
                        self.report();
                    }
                }
                if let Ok(Some(message)) = message {
                    return Some(Ok(BytesMut::from(message)));
                }
                continue;
            }
            if moving.has_ended {
                // This side can still answer with its own end. Otherwise the peer would wait for it.
                return None;
            }
            if let Err(error) = self.step().await {
                self.poison = true;
                self.lose();
                return Some(Err(error));
            }
        }
    }

    /// Reads on while the program cannot take a message, for example because the program behind a
    /// tunnel does not read. What this side has sent is confirmed behind such messages. Returns only
    /// if the session has broken.
    pub async fn keep_up(&mut self) -> Error {
        loop {
            match &self.moving {
                Some(moving) if moving.inbox_bytes <= INBOX && !moving.has_ended => {}
                _ => std::future::pending().await,
            }
            if let Err(error) = self.step().await {
                self.poison = true;
                self.lose();
                return error;
            }
        }
    }

    /// One event of the connection or of the clock. It can be cancelled at any time.
    async fn step(&mut self) -> Result<(), Error> {
        let Some(moving) = &mut self.moving else {
            return Err(ErrorKind::NotConnected.into());
        };
        if let Some(leaving) = &mut moving.leaving {
            let _ = leaving.await;
            moving.leaving = None;
        }
        if let Some((connection, first)) = moving.next.take() {
            self.go_on(connection, first);
            return Ok(());
        }
        let waiting = moving.backlog.front().map(|(frame, _)| length(frame) + 1);
        let keep = moving.host.as_ref().map(|host| host.keep);
        let is_up = matches!(self.state, StreamState::Keyed(_));
        let wake = if is_up {
            // A host whose viewer reads nothing of this looks for room again after a while.
            let sign = keep.map(|_| moving.sent_at + SIGN_OF_LIFE);
            let look = (!moving.share.has_room()).then(|| Instant::now() + REPORT_DELAY);
            [moving.report_at, sign, look].iter().flatten().min().copied()
        } else {
            moving.lost_at.zip(keep).map(|(lost_at, keep)| lost_at + keep)
        };
        tokio::select! {
            result = read_frame(&mut self.state, waiting) => match result {
                Ok(Input::Frame(bytes)) => self.arrived(bytes),
                Ok(Input::WriterIsReady) => self.write_backlog(),
                Err(error) => {
                    log::info!("The connection of a session has broken: {error}");
                    self.lose();
                }
            },
            arrival = async {
                match &mut moving.host {
                    Some(host) => host.arrivals.recv().await,
                    None => std::future::pending().await,
                }
            } => if let Some(arrival) = arrival {
                self.continue_on(arrival);
            },
            _ = async {
                match wake {
                    Some(wake) => sleep_until(wake).await,
                    None => std::future::pending().await,
                }
            } => {
                if !is_up {
                    return Err(Error::new(ErrorKind::TimedOut, "The viewer did not come back"));
                }
                let now = Instant::now();
                if moving.report_at.map_or(false, |at| at <= now)
                    || keep.is_some() && moving.sent_at + SIGN_OF_LIFE <= now
                {
                    self.report();
                } else {
                    moving.keep_account();
                }
            }
        }
        Ok(())
    }

    fn arrived(&mut self, mut bytes: BytesMut) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        let frame = if moving.has_begun {
            Frame::parse(bytes.freeze())
        } else if let Ok(Frame::Begin) = Frame::parse(Bytes::copy_from_slice(&bytes[..bytes.len().min(2)])) {
            moving.has_begun = true;
            return;
        } else {
            // From before the viewer knew of its login.
            Ok(Frame::Fleeting(bytes.split().freeze()))
        };
        let result = match frame {
            Ok(frame @ (Frame::Message(_) | Frame::Fleeting(_))) => {
                moving.inbox_bytes += cost_of(&frame);
                moving.inbox.push_back(frame);
                Ok(())
            }
            Ok(Frame::End) => {
                moving.has_ended = true;
                Ok(())
            }
            Ok(frame) => match moving.half.link() {
                Some(link) => moving.half.receive(link, frame).map(|_| ()),
                None => Ok(()),
            },
            Err(broken) => Err(broken),
        };
        moving.keep_account();
        if result.is_err() {
            log::warn!("A peer has broken the rules of a session that moves");
            self.lose();
        }
    }

    /// The host's side of a move.
    fn continue_on(&mut self, arrival: Arrival) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        let Arrival { stream, ask, credential_generation } = arrival;
        let agreed = match (&stream.state, &moving.host) {
            (StreamState::Keyed(connection), Some(host)) => {
                // No password can change between the look at it and the agreement.
                let channel = &connection.channel;
                Config::with_same_permanent_password(credential_generation, host.password, || {
                    moving.half.agree(&ask, channel)
                })
            }
            _ => None,
        };
        let Some(Ok(agreed)) = agreed else {
            log::warn!("A viewer has asked for a session that it cannot continue");
            let mut stream = stream;
            tokio::spawn(async move {
                if stream.send_bytes(whole(Frame::Refused(false))).await.is_ok() {
                    let _ = stream.flush_writer().await;
                }
            });
            return;
        };
        self.disconnect();
        if let (Some(moving), StreamState::Keyed(connection)) =
            (&mut self.moving, stream.into_state())
        {
            moving.has_begun = true;
            moving.next = Some((connection, Some(agreed)));
        }
    }

    fn go_on(&mut self, mut connection: KeyedStream, first: Option<Frame>) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        if let Some(longest) = moving.longest_message {
            connection.expect_at_most(longest);
        }
        moving.lost_at = None;
        moving.unreported = 0;
        moving.sent_at = Instant::now();
        moving.backlog.extend(first.map(|frame| (frame, None)));
        let rest = moving.half.send_rest();
        log::info!("A session goes on with another connection and sends {} messages again", rest.len());
        moving.backlog.extend(rest.into_iter().map(|frame| (frame, None)));
        if moving.has_said_end {
            moving.backlog.push_back((Frame::End, None));
        }
        moving.signals.0.moved.notify_one();
        self.state = StreamState::Keyed(connection);
        self.write_backlog();
    }

    #[cfg(test)]
    async fn send_with_receipt_for_test(&mut self, bytes: Bytes) -> WriterReceipt {
        let (completion, receipt) = oneshot::channel();
        let length = bytes.len();
        self.send_payload(|| Ok(length), || Ok(bytes), Some(completion), Worth::Kept).await.unwrap();
        receipt
    }

    /// Says that the session is over, behind all that was sent. It goes on until the program drops it, so that
    /// this arrives, on another connection if necessary.
    pub fn say_end(&mut self) {
        if let Some(moving) = &mut self.moving {
            let is_first = !std::mem::replace(&mut moving.has_said_end, true);
            if is_first && matches!(self.state, StreamState::Keyed(_)) {
                self.transmit(Frame::End, None);
            }
        }
    }

    /// Writes what is waiting and that the session is over, as far as that takes no time. The program ends it now.
    pub(super) async fn flush_moving(&mut self) -> ResultType<()> {
        self.say_end();
        let written = async {
            loop {
                match (&self.moving, &mut self.state) {
                    (Some(moving), StreamState::Keyed(connection)) if !moving.backlog.is_empty() => {
                        let waiting = moving.backlog.front().map_or(0, |(frame, _)| length(frame));
                        connection.writer_admission.clone().has_place(waiting + 1).await;
                    }
                    (_, StreamState::Keyed(connection)) => return connection.drain().await,
                    // The peer learns of the end when it asks for the session.
                    _ => return Ok(()),
                }
                self.write_backlog();
            }
        };
        tokio::time::timeout(WRITER_DRAIN_TIMEOUT, written).await?
    }
}

impl Moving {
    fn keep_account(&mut self) {
        self.share.set(self.half.kept_bytes());
        self.signals.set_room(self.share.has_room());
        self.signals.set_delivered(self.half.kept_bytes() == 0);
        self.signals.set_unconfirmed(self.half.kept_bytes());
    }
}

impl WriterAdmission {
    /// Returns when `may_enqueue` does.
    async fn has_place(self, length: usize) {
        let bytes = length + sodiumoxide::crypto::secretbox::MACBYTES;
        let _ = tokio::join!(
            self.frames.acquire(),
            self.ciphertext_bytes.acquire_many(u32::try_from(bytes).unwrap_or(u32::MAX))
        );
    }
}

enum Input {
    Frame(BytesMut),
    WriterIsReady,
}

/// `waiting` is the length of a message that the writer had no place for.
async fn read_frame(state: &mut StreamState, waiting: Option<usize>) -> Result<Input, Error> {
    let StreamState::Keyed(connection) = state else {
        return std::future::pending().await;
    };
    let writer = connection.writer_tx.clone();
    let admission = connection.writer_admission.clone();
    tokio::select! {
        biased;
        _ = writer.closed() => Err(Error::new(ErrorKind::BrokenPipe, "TCP writer terminated")),
        frame = connection.read.next() => match frame {
            Some(frame) => frame.map(Input::Frame),
            // After a reset it looks like this too, if the writer was the first to learn of that.
            None => Err(Error::new(ErrorKind::UnexpectedEof, "It has ended")),
        },
        _ = async {
            match waiting {
                Some(length) => admission.has_place(length).await,
                None => std::future::pending().await,
            }
        } => Ok(Input::WriterIsReady),
    }
}

#[cfg(test)]
#[path = "moving_tests.rs"]
mod tests;
