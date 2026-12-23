//! A session that goes on when its connection is gone (R-F5).
//!
//! TCP notices late that the network is back, and never if the address has changed. So the viewer
//! opens a new connection, proves the password on it, and says which session it continues. This is
//! the state of one side of a session, without any input or output: `Half`. The connections, the
//! clock and the bounds of the memory are in `tcp::moving`.
//!
//! Both sides number the messages that they send after the login, over all connections. Each keeps a
//! message until the other side has said that it has received it. On a new connection both say how
//! many they have, and send the rest again, in the same order. So every message arrives once. What is
//! worth nothing later, such as pictures and sound, has no number and is not kept.
//!
//! What a hostile peer can name is a count, and a count selects only whole messages of the queue. It
//! is never below what the peer has confirmed before, nor above what was sent. Everything else ends
//! the connection that brought it, and the session stays as it was.
//!
//! The connections of a session have ascending numbers, its generations. A side listens to one of
//! them at most. What arrives on another one is ignored, so a session never goes on in two places:
//!
//! - The viewer leaves its connection at the moment when it asks to continue on another one.
//! - The host leaves its connection when it agrees. It agrees only once to each generation, and never
//!   to one that is older than one it has agreed to.

use crate::cpace::DirectionalKeys;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use sodiumoxide::{
    crypto::auth::hmacsha256,
    utils::{memcmp, memzero},
};
use std::collections::VecDeque;

/// What only the two sides of a session know. It comes from the keys of its first connection, and it
/// never travels, not even encrypted: another computer may have the address by now, and it may know
/// the same password.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Secret([u8; 32]);

/// Stands for one connection in the proofs. So a proof is worth nothing on another connection.
#[cfg_attr(test, derive(PartialEq, Eq, Hash))]
#[derive(Clone)]
pub struct Channel([u8; 32]);

/// Tells the host which session is meant. It opens nothing.
pub type Id = [u8; 16];
type Proof = [u8; 32];

fn derive(keys: &DirectionalKeys, purpose: &[u8]) -> [u8; 32] {
    // Both sides have the same two keys, in different roles.
    let (first, second) = if keys.send < keys.recv {
        (&keys.send, &keys.recv)
    } else {
        (&keys.recv, &keys.send)
    };
    let mut both = [0; 64];
    both[..32].copy_from_slice(first);
    both[32..].copy_from_slice(second);
    // The types of the library wipe themselves.
    let key = hmacsha256::Key(hmacsha256::authenticate(&both, &hmacsha256::Key([0; 32])).0);
    memzero(&mut both);
    hmacsha256::authenticate(purpose, &key).0
}

impl Secret {
    /// From the keys of the first connection of a session.
    pub fn of(keys: &DirectionalKeys) -> Self {
        Self(derive(keys, b"rustdesk moving session"))
    }

    pub fn id(&self) -> Id {
        let mut id = [0; 16];
        id.copy_from_slice(&self.mac(b"id")[..16]);
        id
    }

    fn mac(&self, text: &[u8]) -> Proof {
        hmacsha256::authenticate(text, &hmacsha256::Key(self.0)).0
    }

    fn proof(&self, role: Role, channel: &Channel, generation: u32, kind: u8, count: u64) -> Proof {
        let mut text = BytesMut::with_capacity(46);
        text.put_u8(match role {
            Role::Viewer => b'v',
            Role::Host => b'h',
        });
        text.put_slice(&channel.0);
        text.put_u32(generation);
        text.put_u8(kind);
        text.put_u64(count);
        self.mac(&text)
    }
}

impl Channel {
    pub fn of(keys: &DirectionalKeys) -> Self {
        Self(derive(keys, b"rustdesk channel"))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        memzero(&mut self.0);
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        memzero(&mut self.0);
    }
}

/// The first message of a viewer on a new connection, if it continues a session there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Hash))]
pub struct Ask {
    pub id: Id,
    generation: u32,
    /// How many messages of the host the viewer has received.
    received: u64,
    /// That the viewer knows the secret and the type of the session, on this connection.
    proof: Proof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Hash))]
pub enum Frame {
    /// A message with a number.
    Message(Bytes),
    /// A message without one.
    Fleeting(Bytes),
    /// How many messages with a number the sender of this has received.
    Received(u64),
    Ask(Ask),
    /// The host agrees, and has received so many messages of the viewer. It proves the same.
    Agreed(u64, Proof),
    /// The host does not go on with this session. `true` if somebody has ended it there on purpose.
    Refused(bool),
    /// The viewer has seen that its login has succeeded. After this it sends only such frames.
    Begin,
    /// The sender has ended the session. The end of a connection alone, regular or not, says nothing about
    /// the session: a router, a proxy or a killed program causes it too.
    End,
}

/// The peer has broken the rules, or asks for what is not possible. This ends its connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

pub const MESSAGE: u8 = 0;
pub const FLEETING: u8 = 1;
const RECEIVED: u8 = 2;
/// No other message of this program begins with it, so a host knows it on a connection without a login.
pub const ASK: u8 = 3;
const AGREED: u8 = 4;
const REFUSED: u8 = 5;
const BEGIN: u8 = 6;
const END: u8 = 7;

/// Whether a host answers a question with this. Before that it may send messages of a connection
/// without a login, and no such message begins like this.
pub fn is_answer(message: &[u8]) -> bool {
    matches!(message.first(), Some(&AGREED | &REFUSED))
}

const AGREED_LENGTH: usize = 8 + 32;
const ASK_LENGTH: usize = 16 + 4 + 8 + 32;

impl Frame {
    /// The form and the rest. Only the messages of the program can be long, and they are not copied.
    pub fn split(self) -> (u8, Bytes) {
        let mut rest = BytesMut::with_capacity(ASK_LENGTH);
        let form = match self {
            Self::Message(message) => return (MESSAGE, message),
            Self::Fleeting(message) => return (FLEETING, message),
            Self::Received(count) => {
                rest.put_u64(count);
                RECEIVED
            }
            Self::Ask(ask) => {
                rest.put_slice(&ask.id);
                rest.put_u32(ask.generation);
                rest.put_u64(ask.received);
                rest.put_slice(&ask.proof);
                ASK
            }
            Self::Agreed(count, proof) => {
                rest.put_u64(count);
                rest.put_slice(&proof);
                AGREED
            }
            Self::Refused(on_purpose) => {
                rest.put_u8(on_purpose.into());
                REFUSED
            }
            Self::Begin => BEGIN,
            Self::End => END,
        };
        (form, rest.freeze())
    }

    /// Reads one frame that has passed the authentication. Every form has exactly one length.
    pub fn parse(mut bytes: Bytes) -> Result<Self, Broken> {
        fn array<const LENGTH: usize>(bytes: &mut Bytes) -> [u8; LENGTH] {
            let mut array = [0; LENGTH];
            bytes.copy_to_slice(&mut array);
            array
        }
        if bytes.is_empty() {
            return Err(Broken);
        }
        let form = bytes.get_u8();
        Ok(match (form, bytes.len()) {
            (MESSAGE, _) => Self::Message(bytes),
            (FLEETING, _) => Self::Fleeting(bytes),
            (RECEIVED, 8) => Self::Received(bytes.get_u64()),
            (AGREED, AGREED_LENGTH) => Self::Agreed(bytes.get_u64(), array(&mut bytes)),
            (REFUSED, 1) => Self::Refused(bytes.get_u8() != 0),
            (BEGIN, 0) => Self::Begin,
            (END, 0) => Self::End,
            (ASK, ASK_LENGTH) => Self::Ask(Ask {
                id: array(&mut bytes),
                generation: bytes.get_u32(),
                received: bytes.get_u64(),
                proof: array(&mut bytes),
            }),
            _ => return Err(Broken),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Hash))]
pub enum Role {
    Viewer,
    Host,
}

/// One side of a session, from its login on.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Half {
    role: Role,
    secret: Secret,
    /// The type of the session (R-S19). It is part of the proofs, so it stays the same.
    kind: u8,
    /// The connection that this side listens to.
    link: Option<u32>,
    /// The viewer has asked to continue there, and has no answer yet.
    asked: Option<(u32, Channel)>,
    /// The highest number that a connection of this session has had.
    newest: u32,
    is_over: bool,
    /// The messages that the peer has not confirmed, in their order.
    kept: VecDeque<Bytes>,
    kept_bytes: usize,
    /// The number of the last message that the peer has confirmed.
    confirmed: u64,
    /// The number of the last message that was sent. Later ones wait for a connection.
    sent: u64,
    received: u64,
    /// How many of them the peer knows of.
    reported: u64,
}

/// The memory that a message takes while it waits.
pub fn cost(message: &Bytes) -> usize {
    message.len() + 2 * std::mem::size_of::<Bytes>()
}

impl Half {
    /// The side of a session that has just logged in on its first connection, generation 0.
    pub fn new(role: Role, secret: Secret, kind: u8) -> Self {
        Self {
            role,
            secret,
            kind,
            link: Some(0),
            asked: None,
            newest: 0,
            is_over: false,
            kept: VecDeque::new(),
            kept_bytes: 0,
            confirmed: 0,
            sent: 0,
            received: 0,
            reported: 0,
        }
    }

    /// Under which the host finds the session.
    pub fn id(&self) -> Id {
        self.secret.id()
    }

    /// The connection that this side listens to.
    pub fn link(&self) -> Option<u32> {
        self.link
    }

    /// The connection on which the viewer waits for an answer.
    pub fn asked(&self) -> Option<u32> {
        self.asked.as_ref().map(|(asked, _)| *asked)
    }

    /// The host has refused to continue. The viewer has to log in again.
    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// The memory of the messages that are kept.
    pub fn kept_bytes(&self) -> usize {
        self.kept_bytes
    }

    /// Takes a message of the program, and returns the frame if it has to be sent now. If that is not
    /// possible, the connection is lost: the peer counts what it gets.
    pub fn send(&mut self, message: Bytes) -> Option<Frame> {
        self.kept_bytes += cost(&message);
        self.kept.push_back(message.clone());
        self.link?;
        self.sent += 1;
        Some(Frame::Message(message))
    }

    /// What has to be sent first on a connection that this side has just begun to listen to.
    pub fn send_rest(&mut self) -> Vec<Frame> {
        self.sent = self.confirmed + self.kept.len() as u64;
        self.kept.iter().cloned().map(Frame::Message).collect()
    }

    /// What the peer has to know, so that it can forget what it keeps.
    pub fn report(&mut self) -> Option<Frame> {
        self.link?;
        self.reported = self.received;
        Some(Frame::Received(self.received))
    }

    /// Shows that this side is there, and nothing else.
    pub fn repeat_report(&self) -> Option<Frame> {
        self.link?;
        Some(Frame::Received(self.reported))
    }

    pub fn has_news(&self) -> bool {
        self.reported != self.received
    }

    /// Takes a frame from the connection `generation`, and returns the message in it. After an error the
    /// caller closes that connection and calls `lost`.
    pub fn receive(&mut self, generation: u32, frame: Frame) -> Result<Option<Bytes>, Broken> {
        if matches!(self.asked, Some((asked, _)) if asked == generation) {
            return self.answered(frame).map(|()| None);
        }
        if self.link != Some(generation) {
            return Ok(None);
        }
        match frame {
            Frame::Message(message) => {
                self.received += 1;
                Ok(Some(message))
            }
            Frame::Fleeting(message) => Ok(Some(message)),
            Frame::Received(count) => self.confirm(count).map(|()| None),
            _ => Err(Broken),
        }
    }

    fn confirm(&mut self, count: u64) -> Result<(), Broken> {
        if !(self.confirmed..=self.sent).contains(&count) {
            return Err(Broken);
        }
        for message in self.kept.drain(..(count - self.confirmed) as usize) {
            self.kept_bytes -= cost(&message);
        }
        self.confirmed = count;
        Ok(())
    }

    /// The connection `generation` has ended, or nothing comes from it any more.
    pub fn lost(&mut self, generation: u32) {
        if self.link == Some(generation) {
            self.link = None;
        }
        if matches!(self.asked, Some((asked, _)) if asked == generation) {
            self.asked = None;
        }
    }

    /// The viewer continues on a new connection, whose first frame this is. It never listens to an
    /// earlier one again, because the host may agree, and nobody may learn that.
    pub fn ask(&mut self, channel: Channel) -> Option<(u32, Frame)> {
        if self.role != Role::Viewer || self.is_over {
            return None;
        }
        self.newest = self.newest.checked_add(1)?;
        self.link = None;
        let (generation, received) = (self.newest, self.received);
        let proof = self.secret.proof(Role::Viewer, &channel, generation, self.kind, received);
        self.asked = Some((generation, channel));
        let ask = Ask { id: self.id(), generation, received, proof };
        Some((generation, Frame::Ask(ask)))
    }

    fn answered(&mut self, answer: Frame) -> Result<(), Broken> {
        let (generation, channel) = self.asked.as_ref().ok_or(Broken)?;
        match answer {
            Frame::Agreed(received, proof) => {
                let generation = *generation;
                let right = self.secret.proof(Role::Host, channel, generation, self.kind, received);
                if !memcmp(&proof, &right) {
                    return Err(Broken);
                }
                self.confirm(received)?;
                self.reported = self.received;
                self.asked = None;
                self.link = Some(generation);
            }
            Frame::Refused(_) => {
                self.asked = None;
                self.is_over = true;
            }
            _ => return Err(Broken),
        }
        Ok(())
    }

    /// The host continues on the connection `channel`, which has brought `ask`. That connection is then
    /// `link`, and the returned frame is its first one. After an error everything is as before.
    pub fn agree(&mut self, ask: &Ask, channel: &Channel) -> Result<Frame, Broken> {
        let Ask { generation, received, .. } = *ask;
        let right = self.secret.proof(Role::Viewer, channel, generation, self.kind, received);
        if self.role != Role::Host || !memcmp(&ask.proof, &right) || generation <= self.newest {
            return Err(Broken);
        }
        self.confirm(received)?;
        self.newest = generation;
        self.link = Some(generation);
        self.reported = self.received;
        let proof = self.secret.proof(Role::Host, channel, generation, self.kind, self.received);
        Ok(Frame::Agreed(self.received, proof))
    }
}

#[cfg(test)]
#[path = "moving_session_tests.rs"]
mod tests;
