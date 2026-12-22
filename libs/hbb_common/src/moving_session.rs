//! A session that goes on when its connection is gone (R-F5).
//!
//! TCP notices late that the network is back, and never if the address has changed. So the viewer
//! opens a new connection, proves the password on it, and says which session it continues. This is
//! the state of one side of a session, without any input or output: `Half`. The connections, the
//! clock and the bounds of the memory are in `tcp`.
//!
//! Both sides number the messages that they send, over all connections. Each keeps a message until
//! the other side has said that it has received it. On a new connection both say how many they have,
//! and send the rest again, in the same order. So every message arrives once, except those that are
//! worth nothing later, pictures and sound: they are not kept, and their numbers are skipped.
//!
//! What a hostile peer can name is a count, and a count selects only whole messages of the queue. It
//! is never below what the peer has confirmed before, nor above what it was given. Everything else
//! ends the connection that brought it, and the session stays as it was.
//!
//! The connections of a session have ascending numbers, its generations. A side listens to one of
//! them at most. What arrives on another one is ignored, so a session never goes on in two places:
//!
//! - The viewer leaves its connection at the moment when it asks to continue on another one.
//! - The host leaves its connection when it agrees. It agrees only once to each generation, and never
//!   to one that is older than one it has agreed to.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use sodiumoxide::{crypto::auth::hmacsha256, utils::memcmp};
use std::collections::VecDeque;

fn derive(viewer_to_host: &[u8; 32], host_to_viewer: &[u8; 32], purpose: &[u8]) -> [u8; 32] {
    let mut keys = [0; 64];
    keys[..32].copy_from_slice(viewer_to_host);
    keys[32..].copy_from_slice(host_to_viewer);
    let key = hmacsha256::Key(hmacsha256::authenticate(&keys, &hmacsha256::Key([0; 32])).0);
    hmacsha256::authenticate(purpose, &key).0
}

/// What only the two sides of a session know. It comes from the keys of its first connection, and it
/// never travels, not even encrypted: another computer may have the address by now, and it may know
/// the same password.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Secret([u8; 32]);

/// Stands for one connection in the proofs. So a proof is worth nothing on another connection.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Channel([u8; 32]);

/// Tells the host which session is meant. It opens nothing.
pub type Id = [u8; 16];
type Proof = [u8; 32];

impl Secret {
    /// From the keys of the first connection of a session, in the order of their directions.
    pub fn of(viewer_to_host: &[u8; 32], host_to_viewer: &[u8; 32]) -> Self {
        Self(derive(viewer_to_host, host_to_viewer, b"rustdesk moving session"))
    }

    pub fn id(&self) -> Id {
        let mut id = [0; 16];
        id.copy_from_slice(&self.mac(b"id")[..16]);
        id
    }

    fn mac(&self, text: &[u8]) -> Proof {
        hmacsha256::authenticate(text, &hmacsha256::Key(self.0)).0
    }

    fn proof(&self, role: Role, channel: Channel, generation: u32, kind: u8, received: u64) -> Proof {
        let mut text = BytesMut::with_capacity(48);
        text.put_u8(match role {
            Role::Viewer => b'v',
            Role::Host => b'h',
        });
        text.put_slice(&channel.0);
        text.put_u32(generation);
        text.put_u8(kind);
        text.put_u64(received);
        self.mac(&text)
    }
}

impl Channel {
    pub fn of(viewer_to_host: &[u8; 32], host_to_viewer: &[u8; 32]) -> Self {
        Self(derive(viewer_to_host, host_to_viewer, b"rustdesk channel"))
    }
}

macro_rules! hide {
    ($($secret:ident),*) => {$(
        impl std::fmt::Debug for $secret {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(stringify!($secret))
            }
        }
    )*};
}
hide!(Secret, Channel);

/// The first message of a viewer on a new connection, if it continues a session there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Ask {
    pub id: Id,
    pub generation: u32,
    /// The type of the session (R-S19). It stays the same.
    pub kind: u8,
    /// How many messages of the host the viewer has received.
    pub received: u64,
    /// That the viewer knows the secret of the session, on this connection.
    pub proof: Proof,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Frame {
    Message(Bytes),
    /// So many numbers have no message any more.
    Skip(u64),
    /// How many messages the sender of this has received, with the skipped ones.
    Received(u64),
    Ask(Ask),
    /// The host agrees, and has received so many messages of the viewer. It proves the same.
    Agreed(u64, Proof),
    /// The host does not know the session, or it cannot go on like this.
    Refused,
}

/// The peer has broken the rules, or asks for what is not possible. This ends its connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Broken;

const MESSAGE: u8 = 0;
const SKIP: u8 = 1;
const RECEIVED: u8 = 2;
const ASK: u8 = 3;
const AGREED: u8 = 4;
const REFUSED: u8 = 5;

const AGREED_LENGTH: usize = 8 + 32;
const ASK_LENGTH: usize = 16 + 4 + 1 + 8 + 32;

impl Frame {
    pub fn to_bytes(&self) -> Bytes {
        let mut bytes = BytesMut::with_capacity(1 + ASK_LENGTH);
        match self {
            Self::Message(message) => {
                bytes.reserve(1 + message.len());
                bytes.put_u8(MESSAGE);
                bytes.put_slice(message);
            }
            Self::Skip(count) => {
                bytes.put_u8(SKIP);
                bytes.put_u64(*count);
            }
            Self::Received(count) => {
                bytes.put_u8(RECEIVED);
                bytes.put_u64(*count);
            }
            Self::Agreed(count, proof) => {
                bytes.put_u8(AGREED);
                bytes.put_u64(*count);
                bytes.put_slice(proof);
            }
            Self::Ask(ask) => {
                bytes.put_u8(ASK);
                bytes.put_slice(&ask.id);
                bytes.put_u32(ask.generation);
                bytes.put_u8(ask.kind);
                bytes.put_u64(ask.received);
                bytes.put_slice(&ask.proof);
            }
            Self::Refused => bytes.put_u8(REFUSED),
        }
        bytes.freeze()
    }

    /// Reads one frame that has passed the authentication. Every form has exactly one length.
    pub fn parse(mut bytes: Bytes) -> Result<Self, Broken> {
        if bytes.is_empty() {
            return Err(Broken);
        }
        let form = bytes.get_u8();
        fn array<const LENGTH: usize>(bytes: &mut Bytes) -> [u8; LENGTH] {
            let mut array = [0; LENGTH];
            bytes.copy_to_slice(&mut array);
            array
        }
        Ok(match (form, bytes.len()) {
            (MESSAGE, _) => Self::Message(bytes),
            (SKIP, 8) => Self::Skip(bytes.get_u64()),
            (RECEIVED, 8) => Self::Received(bytes.get_u64()),
            (AGREED, AGREED_LENGTH) => Self::Agreed(bytes.get_u64(), array(&mut bytes)),
            (REFUSED, 0) => Self::Refused,
            (ASK, ASK_LENGTH) => Self::Ask(Ask {
                id: array(&mut bytes),
                generation: bytes.get_u32(),
                kind: bytes.get_u8(),
                received: bytes.get_u64(),
                proof: array(&mut bytes),
            }),
            _ => return Err(Broken),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Kept {
    Whole(Bytes),
    /// So many messages in a row that nobody needs any more.
    Obsolete(u64),
}

/// The messages that the peer has not confirmed, in their order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Outbox {
    kept: VecDeque<Kept>,
    /// How many entries of `kept` were given to the connection. They are the first ones.
    given: usize,
    /// The number of the last message that the peer has confirmed.
    confirmed: u64,
    /// The number of the last message that was given to the connection.
    sent: u64,
    /// The memory for all this.
    bytes: usize,
}

fn cost(message: &Bytes) -> usize {
    // Together with the entry of obsolete ones that may follow it.
    message.len() + 2 * std::mem::size_of::<Kept>()
}

impl Outbox {
    /// Takes `count` more messages without content, given to the connection or not.
    fn push_obsolete(&mut self, given: bool) {
        let last_was_given = self.given == self.kept.len();
        match self.kept.back_mut() {
            Some(Kept::Obsolete(count)) if last_was_given == given => *count += 1,
            _ => {
                self.kept.push_back(Kept::Obsolete(1));
                self.given += usize::from(given);
            }
        }
        self.sent += u64::from(given);
    }

    fn push(&mut self, message: Bytes) {
        self.bytes += cost(&message);
        self.kept.push_back(Kept::Whole(message));
    }

    fn next(&mut self) -> Option<Frame> {
        let frame = match self.kept.get(self.given)? {
            Kept::Whole(message) => {
                self.sent += 1;
                Frame::Message(message.clone())
            }
            Kept::Obsolete(count) => {
                self.sent += count;
                Frame::Skip(*count)
            }
        };
        self.given += 1;
        Some(frame)
    }

    fn may_confirm(&self, count: u64) -> Result<(), Broken> {
        if (self.confirmed..=self.sent).contains(&count) {
            Ok(())
        } else {
            Err(Broken)
        }
    }

    fn confirm(&mut self, count: u64) -> Result<(), Broken> {
        self.may_confirm(count)?;
        while self.confirmed < count {
            let open = count - self.confirmed;
            let done = match self.kept.front_mut() {
                Some(Kept::Obsolete(obsolete)) if *obsolete > open => {
                    *obsolete -= open;
                    self.confirmed = count;
                    break;
                }
                Some(Kept::Obsolete(obsolete)) => *obsolete,
                Some(Kept::Whole(message)) => {
                    self.bytes -= cost(message);
                    1
                }
                // What was given is in the queue until it is confirmed.
                None => return Err(Broken),
            };
            self.kept.pop_front();
            self.given -= 1;
            self.confirmed += done;
        }
        Ok(())
    }

    /// Begins with the message after `count` on another connection.
    fn restart(&mut self, count: u64) -> Result<(), Broken> {
        self.confirm(count)?;
        self.given = 0;
        self.sent = self.confirmed;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Viewer,
    Host,
}

/// One side of a session.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Half {
    role: Role,
    secret: Secret,
    /// The type of the session, once the host has agreed to the login. Before that nothing can be
    /// continued.
    kind: Option<u8>,
    /// The connection that this side listens to.
    link: Option<u32>,
    /// The viewer has asked to continue there, and has no answer yet.
    asked: Option<(u32, Channel)>,
    /// The highest number that a connection of this session has had.
    newest: u32,
    is_over: bool,
    outbox: Outbox,
    received: u64,
    /// How many of them the peer knows of.
    reported: u64,
}

impl Half {
    /// The side of a session that begins on its first connection, generation 0.
    pub fn new(role: Role, secret: Secret) -> Self {
        Self {
            role,
            secret,
            kind: None,
            link: Some(0),
            asked: None,
            newest: 0,
            is_over: false,
            outbox: Outbox::default(),
            received: 0,
            reported: 0,
        }
    }

    /// Under which the host finds the session.
    pub fn id(&self) -> Id {
        self.secret.id()
    }

    /// The login has succeeded as this type. It happens once.
    pub fn settle(&mut self, kind: u8) {
        self.kind.get_or_insert(kind);
    }

    /// The connection that this side listens to.
    pub fn link(&self) -> Option<u32> {
        self.link
    }

    /// The host has refused to continue. The viewer has to log in again.
    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// The memory of the messages that are kept.
    pub fn kept_bytes(&self) -> usize {
        self.outbox.bytes
    }

    /// Takes a message of the program. `next_frame` gives it to the connection.
    pub fn send(&mut self, message: Bytes) {
        self.outbox.push(message);
    }

    /// Takes a picture or sound. Returns whether the caller has to send it now, or drop it: it is not
    /// kept, because there is a newer one when the connection has caught up. `ready` says whether the
    /// connection can take it at once.
    pub fn send_fleeting(&mut self, ready: bool) -> bool {
        let now = ready && self.link.is_some() && self.outbox.given == self.outbox.kept.len();
        self.outbox.push_obsolete(now);
        now
    }

    /// The next frame for the connection, once that can take one.
    pub fn next_frame(&mut self) -> Option<Frame> {
        self.link?;
        self.outbox.next()
    }

    /// What the peer has to know, so that it can forget what it keeps.
    pub fn report(&mut self) -> Option<Frame> {
        self.link?;
        if self.reported == self.received {
            return None;
        }
        self.reported = self.received;
        Some(Frame::Received(self.received))
    }

    /// Takes a frame from the connection `generation`, and returns the message in it. After an error the
    /// caller closes that connection and calls `lost`.
    pub fn receive(&mut self, generation: u32, frame: Frame) -> Result<Option<Bytes>, Broken> {
        if let Some((asked, channel)) = self.asked {
            if asked == generation {
                return self.answered(generation, channel, frame).map(|()| None);
            }
        }
        if self.link != Some(generation) {
            return Ok(None);
        }
        match frame {
            Frame::Message(message) => {
                self.received = self.received.checked_add(1).ok_or(Broken)?;
                return Ok(Some(message));
            }
            Frame::Skip(count) if count > 0 => {
                self.received = self.received.checked_add(count).ok_or(Broken)?;
            }
            Frame::Received(count) => self.outbox.confirm(count)?,
            _ => return Err(Broken),
        }
        Ok(None)
    }

    /// The connection `generation` has ended, or nothing comes from it any more.
    pub fn lost(&mut self, generation: u32) {
        if self.link == Some(generation) {
            self.link = None;
        }
        if self.asked.map_or(false, |(asked, _)| asked == generation) {
            self.asked = None;
        }
    }

    /// The viewer continues on a new connection, whose first frame this is. It never listens to an
    /// earlier one again, because the host may agree, and nobody may learn that.
    pub fn ask(&mut self, channel: Channel) -> Option<Ask> {
        if self.role != Role::Viewer || self.is_over {
            return None;
        }
        let kind = self.kind?;
        self.newest = self.newest.checked_add(1)?;
        self.link = None;
        self.asked = Some((self.newest, channel));
        let received = self.received;
        let proof = self.secret.proof(Role::Viewer, channel, self.newest, kind, received);
        Some(Ask {
            id: self.id(),
            generation: self.newest,
            kind,
            received,
            proof,
        })
    }

    fn answered(&mut self, generation: u32, channel: Channel, answer: Frame) -> Result<(), Broken> {
        match answer {
            Frame::Agreed(received, proof) => {
                let kind = self.kind.ok_or(Broken)?;
                let right = self.secret.proof(Role::Host, channel, generation, kind, received);
                if !memcmp(&proof, &right) {
                    return Err(Broken);
                }
                self.outbox.restart(received)?;
                self.reported = self.received;
                self.asked = None;
                self.link = Some(generation);
            }
            Frame::Refused => {
                self.asked = None;
                self.is_over = true;
            }
            _ => return Err(Broken),
        }
        Ok(())
    }

    /// The host continues on the connection `channel`, which has brought `ask`. That connection is then
    /// `link`, and the returned frame is its first one. After an error everything is as before.
    pub fn agree(&mut self, ask: &Ask, channel: Channel) -> Result<Frame, Broken> {
        let Ask { generation, kind, received, .. } = *ask;
        let right = self.secret.proof(Role::Viewer, channel, generation, kind, received);
        let may_go_on = self.role == Role::Host
            && memcmp(&ask.proof, &right)
            && self.kind == Some(kind)
            && generation > self.newest;
        if !may_go_on {
            return Err(Broken);
        }
        self.outbox.restart(received)?;
        self.newest = generation;
        self.link = Some(generation);
        self.reported = self.received;
        let proof = self.secret.proof(Role::Host, channel, generation, kind, self.received);
        Ok(Frame::Agreed(self.received, proof))
    }
}

#[cfg(test)]
#[path = "moving_session_tests.rs"]
mod tests;
