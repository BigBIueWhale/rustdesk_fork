//! Clips and lists of copied files on their way between two computers. They can be far larger than a
//! message may be, and must never cost the session, the input or the picture anything.
//!
//! The newest copy wins, whatever it is and however long an older one takes.

use super::{gate::Gate, limits::MAX_NATIVE_CLIPBOARD_TOTAL_BYTES};
use hbb_common::{
    bytes::Bytes,
    compress::{compress, try_decompress_with_limit},
    log,
    message_proto::{
        cliprdr, clipboard_news::Kind, message, ClipAge, Clipboard, ClipboardFormat, ClipboardNews,
        ClipboardPart, Cliprdr, CliprdrServerFormatDataResponse, Message, MultiClipboards,
    },
    protobuf::Message as _,
    tcp::WriterReceipt,
    ResultType, Stream,
};
use std::{
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

/// What this program announces in `clipboard_parts_version`.
pub(crate) const CLIPBOARD_PARTS_VERSION: u32 = 1;

/// The most that a clip may have on the wire. It limits what a hostile peer can make us keep.
const MAX_CLIP_BYTES: usize = MAX_NATIVE_CLIPBOARD_TOTAL_BYTES + 64 * 1024;

#[cfg(feature = "unix-file-copy-paste")]
const _: () = assert!(clipboard::MAX_UNIX_FILE_LIST_BYTES <= MAX_CLIP_BYTES);

/// The most that this computer takes. Phones put only text on their clipboard.
const MAX_ARRIVING_BYTES: usize = if cfg!(any(target_os = "android", target_os = "ios")) {
    8 * 1024 * 1024
} else {
    MAX_CLIP_BYTES
};

/// The most that a peer without `ClipboardPart` takes in one message.
const MAX_MESSAGE_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET - 1024;

/// Between two parts other messages are sent, so this decides how long they may have to wait.
/// On a line of 10 Mbit/s that is a twentieth of a second.
const PART_BYTES: usize = 64 * 1024;

/// Tells the user why a paste does not bring everything that was copied.
const INCOMPLETE: &str = "What was copied is too large, so a part of it is missing.";

/// Tells the user why files cannot be pasted.
const TOO_MANY_FILES: &str =
    "Too many files were copied at once. Copy fewer, or use the file transfer.";

/// Some programs copy files together with a text or a picture. What arrives this soon after the files
/// belongs to the same copy.
const ONE_COPY: Duration = Duration::from_secs(1);

const RESPONSE_OK: i32 = 1;
const RESPONSE_FAIL: i32 = 2;

/// What a peer can do with a clip.
#[derive(Clone, Copy, Default)]
pub(crate) struct Peer {
    pub(crate) takes_parts: bool,
    /// Phones put nothing but text on their clipboard.
    phone: bool,
}

impl Peer {
    pub(crate) fn new(parts_version: u32, platform: &str) -> Self {
        Self {
            takes_parts: parts_version >= CLIPBOARD_PARTS_VERSION,
            phone: ["Android", "iOS"].contains(&platform),
        }
    }
}

/// What one peer gets of a clip.
struct Outgoing {
    clip: Option<Wire>,
    /// Something had to be left out that the peer cannot get in another form.
    incomplete: bool,
}

enum Wire {
    Whole(Message),
    Parts(Parts),
}

/// Prepares a clip for one peer.
fn for_peer(clips: &MultiClipboards, peer: Peer) -> Outgoing {
    let takes_parts = peer.takes_parts;
    // The contents are shared, not copied.
    let mut clips = clips.clone();
    if peer.phone {
        use ClipboardFormat::{Html, Text};
        clips.clipboards.retain(|clip| matches!(clip.format.enum_value(), Ok(Text | Html)));
    }
    let limit = if takes_parts { MAX_CLIP_BYTES } else { MAX_MESSAGE_BYTES };
    if takes_parts {
        // The peer makes the pixels from the PNG itself.
        remove_one_picture(&mut clips.clipboards, ClipboardFormat::ImageRgba);
    }
    let mut incomplete = false;
    while size(&clips) > limit && !clips.clipboards.is_empty() {
        let pixels = position(&clips.clipboards, ClipboardFormat::ImageRgba);
        let png = position(&clips.clipboards, ClipboardFormat::ImagePng);
        if let (Some(pixels), Some(png)) = (pixels, png) {
            // An older peer needs the pixels more, because Windows programs do not know its PNG.
            let without_png = size(&clips) - clips.clipboards[png].content.len();
            let redundant = if without_png <= limit { png } else { pixels };
            clips.clipboards.remove(redundant);
        } else {
            let largest = (0..clips.clipboards.len()).max_by_key(|i| clips.clipboards[*i].content.len());
            clips.clipboards.remove(largest.unwrap_or(0));
            incomplete = true;
        }
    }
    if clips.clipboards.is_empty() {
        return Outgoing { clip: None, incomplete };
    }
    if takes_parts && size(&clips) > PART_BYTES {
        let parts = Parts::of_clip(&clips);
        incomplete |= parts.is_none();
        return Outgoing { clip: parts.map(Wire::Parts), incomplete };
    }
    let mut message = Message::new();
    message.set_multi_clipboards(clips);
    Outgoing { clip: Some(Wire::Whole(message)), incomplete }
}

/// The size of a clip on the wire.
fn size(clips: &MultiClipboards) -> usize {
    usize::try_from(clips.compute_size()).unwrap_or(usize::MAX)
}

/// Whether a message can be sent at all. A larger one ends the session.
fn fits(message: &Message) -> bool {
    usize::try_from(message.compute_size()).is_ok_and(|size| size <= MAX_MESSAGE_BYTES)
}

pub(crate) fn news(kind: Kind) -> Message {
    let mut message = Message::new();
    message.set_clipboard_news(ClipboardNews { kind: kind.into(), ..Default::default() });
    message
}

/// The news of a copy that was made some time ago.
pub(crate) fn news_of_copy(age: ClipAge) -> Message {
    let mut message = news(Kind::Copied);
    message.mut_clipboard_news().age = Some(age).into();
    message
}

/// Asks the host for its clip. `age` is that of the clip that the viewer has.
pub(crate) fn wanted(age: ClipAge) -> Message {
    let mut message = news(Kind::Wanted);
    message.mut_clipboard_news().age = Some(age).into();
    message
}

/// The answer to `wanted` without a clip. `age` is that of a clip that is there but cannot be sent.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn nothing_to_give(age: Option<ClipAge>) -> Message {
    let mut message = news(Kind::Nothing);
    message.mut_clipboard_news().age = age.into();
    message
}

/// Whether the peer has a clip that it cannot send.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn keeps_clip(message: &Message) -> bool {
    is_nothing(message) && matches!(&message.union, Some(message::Union::ClipboardNews(news)) if news.age.is_some())
}

/// Whether the peer has nothing to send.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn is_nothing(message: &Message) -> bool {
    matches!(&message.union, Some(message::Union::ClipboardNews(news)) if news.kind.enum_value() == Ok(Kind::Nothing))
}

/// Whether a password manager has emptied the clipboard. That matters to whoever has the secret, and to nobody
/// else.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn is_taken_back(message: &Message) -> bool {
    matches!(&message.union, Some(message::Union::MultiClipboards(clips))
        if clips.clipboards.iter().all(|clip| clip.sensitive && clip.content.is_empty()))
}

/// Whether a clip or files come to the clipboard with this message.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn brings_copy(message: &Message) -> bool {
    is_clip(message) || is_file_announcement(message)
}

/// Whether the message announces a copy, and how old that is if it says so.
pub(crate) fn age_of_copy(message: &Message) -> Option<Option<ClipAge>> {
    match &message.union {
        Some(message::Union::ClipboardNews(news)) if news.kind.enum_value() == Ok(Kind::Copied) => {
            Some(news.age.as_ref().cloned())
        }
        _ => None,
    }
}

/// Whether the peer has copied something, or brings it.
#[cfg(target_os = "android")]
pub(crate) fn tells_of_copy(message: &Message) -> bool {
    match &message.union {
        Some(message::Union::ClipboardNews(news)) => news.kind.enum_value() == Ok(Kind::Copied),
        Some(message::Union::ClipboardPart(_)) => true,
        _ => is_clip(message),
    }
}

/// Whether a message brings a clip.
pub(crate) fn is_clip(message: &Message) -> bool {
    use message::Union::{Clipboard, MultiClipboards};
    matches!(message.union, Some(MultiClipboards(_) | Clipboard(_)))
}

/// Whether nothing more comes of a copy when this message was handled. Files only begin with their
/// announcement if this computer asks for the list.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn ends_copy(message: &Message, asks_for_files: bool) -> bool {
    is_clip(message)
        || is_file_announcement(message) && !asks_for_files
        || matches!(
            &message.union,
            Some(message::Union::Cliprdr(Cliprdr {
                union: Some(cliprdr::Union::FormatDataResponse(_)),
                ..
            }))
        )
}

/// The clip that a message carries, if it carries one.
fn clip_of(message: &Message) -> Option<&MultiClipboards> {
    match &message.union {
        Some(message::Union::MultiClipboards(clips)) => Some(clips),
        _ => None,
    }
}

fn position(clips: &[Clipboard], format: ClipboardFormat) -> Option<usize> {
    clips.iter().position(|clip| clip.format.enum_value() == Ok(format))
}

/// Removes `format` if the clip has the same picture in the other format.
fn remove_one_picture(clips: &mut Vec<Clipboard>, format: ClipboardFormat) {
    if position(clips, ClipboardFormat::ImagePng).is_some()
        && position(clips, ClipboardFormat::ImageRgba).is_some()
    {
        clips.retain(|clip| clip.format.enum_value() != Ok(format));
    }
}

fn file_list_message(msg_flags: i32, format_data: Bytes) -> Message {
    let mut message = Message::new();
    message.set_cliprdr(Cliprdr {
        union: Some(cliprdr::Union::FormatDataResponse(CliprdrServerFormatDataResponse {
            msg_flags,
            format_data,
            ..Default::default()
        })),
        ..Default::default()
    });
    message
}

/// Whether a message says that files were copied. Nothing else is announced this way.
fn is_file_announcement(message: &Message) -> bool {
    matches!(
        &message.union,
        Some(message::Union::Cliprdr(Cliprdr {
            union: Some(cliprdr::Union::FormatList(_)),
            ..
        }))
    )
}

/// Ends the wait of a program that pastes.
fn file_list_refusal() -> Message {
    file_list_message(RESPONSE_FAIL, Bytes::new())
}

/// The list of copied files that a message carries, if it carries one.
fn file_list_of(message: &Message) -> Option<&Bytes> {
    match &message.union {
        Some(message::Union::Cliprdr(Cliprdr {
            union: Some(cliprdr::Union::FormatDataResponse(response)),
            ..
        })) if response.msg_flags == RESPONSE_OK => Some(&response.format_data),
        _ => None,
    }
}

/// A clip or a list that is sent part by part.
struct Parts {
    clip: u32,
    file_list: bool,
    data: Bytes,
    sent: usize,
}

impl Parts {
    /// Returns `None` if there is no memory for the encoded clip.
    fn of_clip(clips: &MultiClipboards) -> Option<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(size(clips)).ok()?;
        clips.write_to_vec(&mut data).ok()?;
        Some(Self::new(data.into(), false))
    }

    fn new(data: Bytes, file_list: bool) -> Self {
        static CLIP: AtomicU32 = AtomicU32::new(1);
        Self { clip: CLIP.fetch_add(1, Ordering::Relaxed), file_list, data, sent: 0 }
    }

    /// The next part, and whether another one follows.
    fn take(&mut self) -> (Message, bool) {
        let end = self.data.len().min(self.sent + PART_BYTES);
        let mut message = Message::new();
        message.set_clipboard_part(ClipboardPart {
            clip: self.clip,
            size: self.data.len() as u64,
            data: self.data.slice(self.sent..end),
            file_list: self.file_list,
            ..Default::default()
        });
        self.sent = end;
        (message, end < self.data.len())
    }
}

/// What has to happen for a message at once.
#[derive(Default)]
pub(crate) struct Queued {
    /// Keep their place before the messages that follow.
    pub(crate) now: Vec<Message>,
    /// What the viewer's user has to know.
    pub(crate) notice: Option<&'static str>,
}

/// The clips and lists on their way to one peer. At most one large message of them is in the writer:
/// a writer that is full ends the session.
#[derive(Default)]
pub(crate) struct Outbox {
    clip: Option<Wire>,
    file_list: Option<Wire>,
    in_writer: Option<WriterReceipt>,
}

impl Outbox {
    /// Takes a message of the clipboard. A clip replaces one that has not been sent to its end, and a
    /// list of files another list.
    pub(crate) fn queue(&mut self, message: Message, peer: Peer) -> Queued {
        if is_file_announcement(&message) {
            // The files are the newer copy.
            self.clip = None;
        }
        if let Some(clips) = clip_of(&message) {
            let Outgoing { clip, incomplete } = for_peer(clips, peer);
            self.clip = None;
            let now = clip.and_then(|clip| self.now_or_later(clip, false));
            return Queued {
                now: now.into_iter().collect(),
                notice: incomplete.then_some(INCOMPLETE),
            };
        }
        let files = file_list_of(&message).filter(|files| files.len() > PART_BYTES).cloned();
        let Some(files) = files else {
            if !fits(&message) {
                return Queued { notice: Some(INCOMPLETE), ..Default::default() };
            }
            return Queued { now: vec![message], notice: None };
        };
        // Every request gets an answer, also the one whose list is given up now.
        let mut now: Vec<_> = self.file_list.take().map(|_| file_list_refusal()).into_iter().collect();
        let list = if peer.takes_parts {
            // Most of a list are zeros.
            let packed = (files.len() <= MAX_CLIP_BYTES).then(|| compress(&files));
            packed.and_then(Result::ok).map(|packed| Wire::Parts(Parts::new(packed.into(), true)))
        } else {
            fits(&message).then(|| Wire::Whole(message))
        };
        let Some(list) = list else {
            now.push(file_list_refusal());
            return Queued { now, notice: Some(TOO_MANY_FILES) };
        };
        now.extend(self.now_or_later(list, true));
        Queued { now, notice: None }
    }

    /// Gives up what the peer may not have any more. Returns what it has to know about that.
    pub(crate) fn keep(&mut self, clips: bool, files: bool) -> Vec<Message> {
        let mut now = Vec::new();
        if !clips {
            if let Some(Wire::Parts(_)) = self.clip.take() {
                // An empty clip ends the unfinished one, and no paste waits for it.
                now.push(Parts::new(Bytes::new(), false).take().0);
            }
        }
        if !files {
            now.extend(self.file_list.take().map(|_| file_list_refusal()));
        }
        now
    }

    /// How much of the clip has been sent, and how much it has. `None` if nothing is left of it.
    pub(crate) fn progress(&self) -> Option<(usize, usize)> {
        match &self.clip {
            Some(Wire::Parts(parts)) => Some((parts.sent, parts.data.len())),
            _ => None,
        }
    }

    /// The first part of a large clip goes at once, so that the peer knows about it before the input
    /// that follows.
    fn now_or_later(&mut self, wire: Wire, file_list: bool) -> Option<Message> {
        let (now, later) = match wire {
            Wire::Parts(mut parts) => {
                let (first, more) = parts.take();
                (Some(first), more.then_some(Wire::Parts(parts)))
            }
            Wire::Whole(message)
                if message.compute_size() <= PART_BYTES as u64 || self.writer_is_free() =>
            {
                (Some(message), None)
            }
            whole => (None, Some(whole)),
        };
        let place = if file_list { &mut self.file_list } else { &mut self.clip };
        *place = later;
        now
    }

    fn writer_is_free(&mut self) -> bool {
        use hbb_common::tokio::sync::oneshot::error::TryRecvError;
        if let Some(receipt) = self.in_writer.as_mut() {
            if matches!(receipt.try_recv(), Err(TryRecvError::Empty)) {
                return false;
            }
        }
        self.in_writer = None;
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.clip.is_none() && self.file_list.is_none()
    }

    /// Waits until the writer has written the previous message, and returns the next one. `None`
    /// means that nothing is left. Can be cancelled at any time.
    pub(crate) async fn next(&mut self) -> Option<Message> {
        if let Some(receipt) = self.in_writer.as_mut() {
            // If the writer has failed, sending the next message says so.
            receipt.await.ok();
            self.in_writer = None;
        }
        // Somebody is waiting for the files, and their list is usually the smaller one.
        let place = if self.file_list.is_some() { &mut self.file_list } else { &mut self.clip };
        match place.take()? {
            Wire::Whole(message) => Some(message),
            Wire::Parts(mut parts) => {
                let (message, more) = parts.take();
                if more {
                    *place = Some(Wire::Parts(parts));
                }
                Some(message)
            }
        }
    }

    pub(crate) async fn send(&mut self, message: &Message, peer: &mut Stream) -> ResultType<()> {
        self.in_writer = Some(peer.send_with_receipt(message).await?);
        Ok(())
    }
}

/// The memory for what arrives in parts. A computer has one clipboard, and the newest copy wins. So one
/// clip and one list are enough for all sessions together, whatever hostile peers send.
#[derive(Default)]
struct Shelf {
    /// Whose clip this is: the inbox, and the number that the peer gave the clip.
    owner: (u64, u32),
    data: Vec<u8>,
}

#[derive(Default)]
struct Shelves {
    clip: Mutex<Shelf>,
    file_list: Mutex<Shelf>,
}

lazy_static::lazy_static! {
    static ref SHELVES: Arc<Shelves> = Default::default();
}

fn lock(shelf: &Mutex<Shelf>) -> MutexGuard<'_, Shelf> {
    shelf.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Puts together what arrives in parts.
pub(crate) struct Inbox {
    id: u64,
    shelves: Arc<Shelves>,
    clip: Incoming,
    file_list: Incoming,
    /// When the peer announced files, unless it has copied something else since.
    files_copied: Option<Instant>,
    /// What a paste on this computer waits for.
    gate: Gate,
}

impl Default for Inbox {
    fn default() -> Self {
        Self::with(Gate::default(), Arc::clone(&SHELVES))
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.clip.give_up(&self.shelves.clip, self.id);
        self.file_list.give_up(&self.shelves.file_list, self.id);
    }
}

impl Inbox {
    pub(crate) fn new(gate: Gate) -> Self {
        Self::with(gate, Arc::clone(&SHELVES))
    }

    fn with(gate: Gate, shelves: Arc<Shelves>) -> Self {
        static INBOX: AtomicU64 = AtomicU64::new(1);
        Self {
            id: INBOX.fetch_add(1, Ordering::Relaxed),
            shelves,
            clip: Default::default(),
            file_list: Default::default(),
            files_copied: None,
            gate,
        }
    }

    /// Returns every other message as it is, and the parts of a clip or a list as one message when
    /// the last one is there.
    pub(crate) fn receive(&mut self, message: Message) -> Option<Message> {
        self.receive_at(message, Instant::now())
    }

    fn receive_at(&mut self, mut message: Message, now: Instant) -> Option<Message> {
        if is_file_announcement(&message) {
            // The peer has given up a clip that is not complete.
            self.clip.give_up(&self.shelves.clip, self.id);
            self.files_copied = Some(now);
            self.gate.on_its_way();
        } else if is_clip(&message) {
            self.clip.give_up(&self.shelves.clip, self.id);
            self.clip_begins(now);
        } else if let Some(message::Union::ClipboardNews(news)) = &message.union {
            match news.kind.enum_value() {
                Ok(Kind::Copied) => self.gate.announced(),
                Ok(Kind::Nothing) => self.gate.nothing(),
                // For the viewer, or `Wanted` for a phone.
                _ => return Some(message),
            }
            return None;
        } else if let Some(message::Union::ClipboardPart(part)) = &mut message.union {
            let part = std::mem::take(part);
            self.gate.heard();
            if part.file_list {
                let files = match self.file_list.add(part, &self.shelves.file_list, self.id)? {
                    Arrived::Whole(files) => try_decompress_with_limit(&files, MAX_CLIP_BYTES)
                        .map_err(|error| log::warn!("ignoring a malformed list of files: {error}"))
                        .ok(),
                    Arrived::Lost => None,
                };
                message = match files {
                    Some(files) => file_list_message(RESPONSE_OK, files.into()),
                    None => file_list_refusal(),
                };
            } else {
                if self.clip.clip != Some(part.clip) {
                    self.clip_begins(now);
                }
                let clips = match self.clip.add(part, &self.shelves.clip, self.id)? {
                    Arrived::Whole(clips) => MultiClipboards::parse_from_tokio_bytes(&clips)
                        .map_err(|error| log::warn!("ignoring a malformed clip: {error}"))
                        .ok(),
                    Arrived::Lost => None,
                };
                let Some(clips) = clips else {
                    self.gate.given_up();
                    return None;
                };
                message.set_multi_clipboards(clips);
            }
        }
        // Linux asks for the list at once and puts the files on the clipboard when it comes. Elsewhere a
        // program that pastes has asked.
        if cfg!(target_os = "linux") && self.files_copied.is_none() && file_list_of(&message).is_some() {
            return Some(file_list_refusal());
        }
        Some(message)
    }

    fn clip_begins(&mut self, now: Instant) {
        self.files_copied = self.files_copied.filter(|copied| now < *copied + ONE_COPY);
        self.gate.on_its_way();
    }
}

/// A clip or a list that arrives part by part.
#[derive(Default)]
struct Incoming {
    clip: Option<u32>,
    /// What is still missing. Zero also if the rest is ignored.
    missing: usize,
}

enum Arrived {
    Whole(Bytes),
    /// It does not come, or something newer took its place.
    Lost,
}

impl Incoming {
    /// Adds a part and returns the whole when it is complete. A bad part ends this clip and nothing
    /// else.
    fn add(&mut self, part: ClipboardPart, shelf: &Mutex<Shelf>, inbox: u64) -> Option<Arrived> {
        let mut shelf = lock(shelf);
        let owner = (inbox, part.clip);
        if self.clip != Some(part.clip) {
            self.give_up_locked(&mut shelf, inbox);
            self.clip = Some(part.clip);
            let size = usize::try_from(part.size).unwrap_or(usize::MAX);
            if size == 0 || size > MAX_ARRIVING_BYTES {
                if size != 0 {
                    log::warn!("ignoring a clip of {} bytes", part.size);
                }
                return Some(Arrived::Lost);
            }
            self.missing = size;
            *shelf = Shelf { owner, data: Vec::new() };
        }
        if self.missing == 0 {
            return None;
        }
        let is_ours = shelf.owner == owner;
        if part.data.len() > self.missing
            || is_ours && !append(&mut shelf.data, &part.data, self.missing)
        {
            log::warn!("ignoring the rest of a clip: too long or no memory");
            self.give_up_locked(&mut shelf, inbox);
            return Some(Arrived::Lost);
        }
        self.missing -= part.data.len();
        if self.missing > 0 {
            return None;
        }
        Some(if is_ours {
            Arrived::Whole(std::mem::take(&mut *shelf).data.into())
        } else {
            Arrived::Lost
        })
    }

    /// Ignores the rest.
    fn give_up(&mut self, shelf: &Mutex<Shelf>, inbox: u64) {
        self.give_up_locked(&mut lock(shelf), inbox);
    }

    fn give_up_locked(&mut self, shelf: &mut Shelf, inbox: u64) {
        self.missing = 0;
        if shelf.owner.0 == inbox {
            *shelf = Shelf::default();
        }
    }
}

/// Memory grows with what arrives, not with what is announced.
fn append(whole: &mut Vec<u8>, part: &[u8], missing: usize) -> bool {
    let len = whole.len() + part.len();
    if len > whole.capacity() {
        let capacity = len.max(whole.capacity() * 2).min(whole.len() + missing);
        if whole.try_reserve_exact(capacity - whole.len()).is_err() {
            return false;
        }
    }
    whole.extend_from_slice(part);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::gate::Waits;
    use hbb_common::tokio;

    const MIB: usize = 1024 * 1024;

    fn item(format: ClipboardFormat, len: usize) -> Clipboard {
        Clipboard {
            content: vec![format as u8; len].into(),
            format: format.into(),
            ..Default::default()
        }
    }

    fn clip(items: &[(ClipboardFormat, usize)]) -> MultiClipboards {
        MultiClipboards {
            clipboards: items.iter().map(|(format, len)| item(*format, *len)).collect(),
            ..Default::default()
        }
    }

    fn formats(outgoing: &Outgoing) -> Vec<ClipboardFormat> {
        let clips = match &outgoing.clip {
            Some(Wire::Whole(message)) => clip_of(message).unwrap().clone(),
            Some(Wire::Parts(parts)) => MultiClipboards::parse_from_bytes(&parts.data).unwrap(),
            None => return Vec::new(),
        };
        clips.clipboards.iter().map(|clip| clip.format.enum_value().unwrap()).collect()
    }

    const NEW: Peer = Peer { takes_parts: true, phone: false };
    const OLD: Peer = Peer { takes_parts: false, phone: false };

    /// An inbox whose shelves are not shared with other tests.
    fn inbox() -> Inbox {
        Inbox::with(Gate::default(), Default::default())
    }

    fn shelved(inbox: &Inbox) -> usize {
        lock(&inbox.shelves.clip).data.capacity() + lock(&inbox.shelves.file_list).data.capacity()
    }

    fn message_of(clips: MultiClipboards) -> Message {
        let mut message = Message::new();
        message.set_multi_clipboards(clips);
        message
    }

    /// Returns the first part, which is sent at once.
    fn in_parts(outbox: &mut Outbox, message: Message) -> Message {
        let mut queued = outbox.queue(message, NEW);
        assert!(queued.now.len() == 1 && queued.notice.is_none());
        assert!(!outbox.is_empty());
        queued.now.remove(0)
    }

    fn announcement() -> Message {
        let mut message = Message::new();
        message.set_cliprdr(Cliprdr {
            union: Some(cliprdr::Union::FormatList(Default::default())),
            ..Default::default()
        });
        message
    }

    /// A list that stays long when it is compressed.
    fn many_files(bytes: usize) -> Bytes {
        let mut state = 1u32;
        std::iter::repeat_with(|| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .take(bytes)
        .collect()
    }

    #[tokio::test]
    async fn a_large_clip_and_a_large_list_reach_a_peer_in_parts() {
        use ClipboardFormat::*;
        let clips = clip(&[(Text, 10), (Html, 3 * MIB + 7)]);
        // More files than one message can hold, even when they are compressed.
        let files = many_files(33 * MIB);
        let mut outbox = Outbox::default();
        let mut inbox = inbox();
        let mut received = Vec::new();
        assert!(inbox.receive(announcement()).is_some());
        let first = in_parts(&mut outbox, message_of(clips.clone()));
        assert!(inbox.receive(first).is_none());
        let mut count = 1;
        while !outbox.is_empty() {
            let part = outbox.next().await.unwrap();
            assert!(part.compute_size() < PART_BYTES as u64 + 100);
            received.extend(inbox.receive(part));
            count += 1;
            if count == 5 {
                // The answer to a request for files comes in between. Neither spoils the other.
                let first = in_parts(&mut outbox, file_list_message(RESPONSE_OK, files.clone()));
                assert!(inbox.receive(first).is_none());
            }
        }
        assert!(count > 35 * MIB / PART_BYTES);
        assert_eq!(received, [file_list_message(RESPONSE_OK, files), message_of(clips)]);
        assert_eq!(shelved(&inbox), 0);
        assert!(outbox.next().await.is_none());
    }

    #[test]
    fn what_is_small_or_no_clip_is_sent_as_it_is() {
        let mut other = Message::new();
        other.set_misc(Default::default());
        for message in [
            message_of(clip(&[(ClipboardFormat::Text, 10)])),
            file_list_message(RESPONSE_OK, vec![7; 10].into()),
            file_list_message(RESPONSE_FAIL, Bytes::new()),
            other,
        ] {
            for peer in [OLD, NEW] {
                let mut outbox = Outbox::default();
                let queued = outbox.queue(message.clone(), peer);
                assert!(queued.now == [message.clone()] && queued.notice.is_none());
                assert!(outbox.is_empty());
                let mut inbox = inbox();
                inbox.receive(announcement());
                assert_eq!(inbox.receive(message.clone()).as_ref(), Some(&message));
            }
        }
    }

    #[test]
    fn a_list_that_is_too_long_is_answered() {
        for (peer, len) in [(NEW, MAX_CLIP_BYTES + 1), (OLD, MAX_MESSAGE_BYTES)] {
            let mut outbox = Outbox::default();
            let list = file_list_message(RESPONSE_OK, vec![0; len].into());
            let queued = outbox.queue(list, peer);
            assert_eq!(queued.now, [file_list_refusal()]);
            assert_eq!(queued.notice, Some(TOO_MANY_FILES));
            assert!(outbox.is_empty());
        }
        // A very old peer gets a text in a message of its own.
        let mut text = Message::new();
        text.set_clipboard(item(ClipboardFormat::Text, 33 * MIB));
        let queued = Outbox::default().queue(text, OLD);
        assert!(queued.now.is_empty() && queued.notice == Some(INCOMPLETE));
        // An older peer still gets what fits into one message.
        let list = file_list_message(RESPONSE_OK, vec![0; MAX_MESSAGE_BYTES - 100].into());
        let queued = Outbox::default().queue(list.clone(), OLD);
        assert!(queued.now == [list] && queued.notice.is_none());
    }

    /// Everything that a peer receives until nothing is left.
    async fn deliver(outbox: &mut Outbox, inbox: &mut Inbox, now: Vec<Message>) -> Vec<Message> {
        let mut received: Vec<_> = now.into_iter().filter_map(|it| inbox.receive(it)).collect();
        while !outbox.is_empty() {
            received.extend(inbox.receive(outbox.next().await.unwrap()));
        }
        received
    }

    #[tokio::test]
    async fn the_newest_copy_wins() {
        use ClipboardFormat::*;
        let picture = || message_of(clip(&[(ImagePng, 3 * MIB)]));
        let text = || message_of(clip(&[(Text, 10)]));
        let list = |files: &Bytes| file_list_message(RESPONSE_OK, files.clone());
        for newer in [announcement(), text(), message_of(clip(&[(ImagePng, 2 * MIB)]))] {
            let (mut outbox, mut inbox) = (Outbox::default(), inbox());
            // One part of the picture has arrived.
            assert!(inbox.receive(in_parts(&mut outbox, picture())).is_none());
            let now = outbox.queue(newer.clone(), NEW).now;
            assert_eq!(deliver(&mut outbox, &mut inbox, now).await, [newer]);
            assert_eq!(shelved(&inbox), 0);
        }

        // Files, then a text or a picture, while the list of the files is on its way.
        let files = many_files(MIB);
        for newer in [text(), picture()] {
            for one_copy in [false, true] {
                let (mut outbox, mut inbox) = (Outbox::default(), inbox());
                let copied = Instant::now() - if one_copy { Duration::ZERO } else { ONE_COPY };
                assert!(inbox.receive_at(announcement(), copied).is_some());
                assert!(inbox.receive(in_parts(&mut outbox, list(&files))).is_none());
                let now = outbox.queue(newer.clone(), NEW).now;
                let whole = is_clip(&now[0]);
                let received = deliver(&mut outbox, &mut inbox, now).await;
                let old = cfg!(target_os = "linux") && !one_copy;
                let answer = if old { file_list_refusal() } else { list(&files) };
                // What is set last stays.
                let expected = if whole { [newer.clone(), answer] } else { [answer, newer.clone()] };
                assert!(received == expected, "whole {whole}, one copy {one_copy}");
            }
        }

        // Files after files: both requests are answered, the first one with a refusal.
        let (mut outbox, mut inbox) = (Outbox::default(), inbox());
        inbox.receive(announcement());
        assert!(inbox.receive(in_parts(&mut outbox, list(&files))).is_none());
        let newer = many_files(MIB + 1);
        let now = outbox.queue(list(&newer), NEW).now;
        let received = deliver(&mut outbox, &mut inbox, now).await;
        assert!(received == [file_list_refusal(), list(&newer)]);
    }

    #[test]
    fn what_was_switched_off_is_not_sent_any_more() {
        let both = || {
            let mut outbox = Outbox::default();
            in_parts(&mut outbox, message_of(clip(&[(ClipboardFormat::Text, 2 * MIB)])));
            in_parts(&mut outbox, file_list_message(RESPONSE_OK, many_files(MIB)));
            outbox
        };
        let mut outbox = both();
        assert!(outbox.keep(true, true).is_empty());
        assert!(outbox.clip.is_some() && outbox.file_list.is_some());
        // The peer frees the memory for the clip, and no paste waits for it.
        let given_up = outbox.keep(false, true);
        assert!(outbox.clip.is_none() && outbox.file_list.is_some());
        let mut inbox = inbox();
        let mut first = Outbox::default();
        inbox.receive(in_parts(&mut first, message_of(clip(&[(ClipboardFormat::Text, 2 * MIB)]))));
        assert!(shelved(&inbox) > 0 && inbox.gate.waits(Instant::now()) == Waits::Yes);
        for message in given_up {
            assert!(inbox.receive(message).is_none());
        }
        assert!(shelved(&inbox) == 0 && inbox.gate.waits(Instant::now()) == Waits::No);
        // Somebody waits for the files.
        assert_eq!(outbox.keep(false, false), [file_list_refusal()]);
        assert!(outbox.is_empty());
        assert!(outbox.keep(false, false).is_empty());
    }

    /// A computer has one clipboard, so hostile peers can fill the memory for one clip, not one each.
    #[tokio::test]
    async fn all_sessions_together_hold_one_clip() {
        use ClipboardFormat::*;
        let shelves = Arc::new(Shelves::default());
        let session = || Inbox::with(Gate::default(), Arc::clone(&shelves));
        let picture = || message_of(clip(&[(ImagePng, 3 * MIB)]));
        let (mut one, mut two) = (session(), session());
        let (mut to_one, mut to_two) = (Outbox::default(), Outbox::default());
        assert!(one.receive(in_parts(&mut to_one, picture())).is_none());
        for _ in 0..20 {
            assert!(one.receive(to_one.next().await.unwrap()).is_none());
        }
        // The second peer copies later, so its clip is the one that counts.
        let first = in_parts(&mut to_two, picture());
        assert!(two.receive(first).is_none());
        assert!(shelved(&two) < 2 * PART_BYTES);
        assert_eq!(deliver(&mut to_one, &mut one, Vec::new()).await, []);
        assert_eq!(one.gate.waits(Instant::now()), Waits::No);
        assert_eq!(deliver(&mut to_two, &mut two, Vec::new()).await, [picture()]);

        // A list that had to make room is still answered, and an end of the session frees the memory.
        let list = || file_list_message(RESPONSE_OK, many_files(MIB));
        one.receive(announcement());
        assert!(one.receive(in_parts(&mut to_one, list())).is_none());
        assert!(two.receive(in_parts(&mut to_two, list())).is_none());
        assert_eq!(deliver(&mut to_one, &mut one, Vec::new()).await, [file_list_refusal()]);
        assert!(shelved(&one) > 0);
        drop(one);
        assert!(shelved(&two) > 0);
        drop(two);
        assert_eq!(lock(&shelves.file_list).data.capacity(), 0);
    }

    #[test]
    fn a_phone_gets_only_text() {
        use ClipboardFormat::*;
        let clips = clip(&[(Text, 1), (Html, 1), (Rtf, 1), (ImagePng, MIB)]);
        for (platform, expected) in [("Android", 2), ("iOS", 2), ("Linux", 4), ("Windows", 4)] {
            assert_eq!(formats(&for_peer(&clips, Peer::new(1, platform))).len(), expected);
        }
        let picture = for_peer(&clip(&[(ImagePng, MIB)]), Peer::new(1, "Android"));
        assert!(picture.clip.is_none() && !picture.incomplete);
    }

    #[tokio::test]
    async fn only_one_large_message_waits_in_the_writer() {
        use ClipboardFormat::*;
        let old = |outbox: &mut Outbox, format, len| {
            let mut now = outbox.queue(message_of(clip(&[(format, len)])), OLD).now;
            assert!(now.len() <= 1);
            now.pop()
        };
        let mut outbox = Outbox::default();
        // Into a free writer a clip goes at once, before the input that follows it.
        assert!(old(&mut outbox, Text, 20 * MIB).is_some());
        let (written, receipt) = tokio::sync::oneshot::channel();
        outbox.in_writer = Some(receipt);
        // The next one waits, and one after that replaces it. A small one never waits.
        assert!(old(&mut outbox, Rtf, 20 * MIB).is_none());
        assert!(old(&mut outbox, Text, 10).is_some());
        assert!(outbox.is_empty());
        assert!(old(&mut outbox, Html, 20 * MIB).is_none());
        let soon = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(soon, outbox.next()).await.is_err());
        assert!(!outbox.is_empty());
        written.send(Ok(())).unwrap();
        let next = outbox.next().await.unwrap();
        assert_eq!(clip_of(&next).unwrap(), &clip(&[(Html, 20 * MIB)]));
        assert!(outbox.is_empty() && outbox.next().await.is_none());
        // A writer that is gone does not hold anything.
        let (written, receipt) = tokio::sync::oneshot::channel();
        outbox.in_writer = Some(receipt);
        drop(written);
        assert!(old(&mut outbox, Text, 20 * MIB).is_some());
    }

    #[test]
    fn a_picture_is_sent_once_and_nothing_is_too_large_for_the_session() {
        use ClipboardFormat::*;
        let photo = clip(&[(Text, 1), (ImageRgba, 25 * MIB), (ImagePng, 15 * MIB)]);
        let new = for_peer(&photo, NEW);
        assert_eq!(formats(&new), [Text, ImagePng]);
        assert!(!new.incomplete);
        // An older peer gets what fits, and the pixels if there is a choice.
        for (rgba, png, expected) in [
            (10, 10, vec![Text, ImageRgba, ImagePng]),
            (25, 15, vec![Text, ImageRgba]),
            (40, 15, vec![Text, ImagePng]),
        ] {
            let old = for_peer(
                &clip(&[(Text, 1), (ImageRgba, rgba * MIB), (ImagePng, png * MIB)]),
                OLD,
            );
            assert_eq!(formats(&old), expected);
            assert!(!old.incomplete);
            let Some(Wire::Whole(message)) = old.clip else { panic!("in parts") };
            assert!((message.compute_size() as usize) < hbb_common::cpace::MAX_SESSION_PACKET - 100);
        }
        // Something is lost here, and the user has to know.
        let old = for_peer(&clip(&[(Text, 1), (ImageRgba, 40 * MIB)]), OLD);
        assert_eq!(formats(&old), [Text]);
        assert!(old.incomplete);
        let old = for_peer(&clip(&[(Text, 40 * MIB)]), OLD);
        assert!(old.clip.is_none() && old.incomplete);
        assert!(for_peer(&MultiClipboards::default(), OLD).clip.is_none());
    }

    #[test]
    fn a_hostile_sender_can_only_spoil_its_own_clip() {
        let part = |clip, size: usize, data: &[u8]| ClipboardPart {
            clip,
            size: size as u64,
            data: data.to_vec().into(),
            ..Default::default()
        };
        let good = clip(&[(ClipboardFormat::Text, 4)]);
        let encoded = good.write_to_bytes().unwrap();
        let mut inbox = inbox();
        let mut add = |part| {
            let mut message = Message::new();
            message.set_clipboard_part(part);
            let received = inbox.receive(message);
            (received, shelved(&inbox))
        };
        // Too large, too long, malformed, empty: each is ignored to its end.
        for (id, size, data) in [
            (1, usize::MAX, &encoded[..]),
            (2, MAX_CLIP_BYTES + 1, &encoded[..]),
            (3, encoded.len() - 1, &encoded[..]),
            (4, 3, &[0xff; 3][..]),
            (5, 0, &[][..]),
        ] {
            assert_eq!(add(part(id, size, data)), (None, 0), "{id}");
            assert_eq!(add(part(id, encoded.len(), &encoded)), (None, 0), "{id}");
        }
        // An announcement alone takes no memory.
        let (received, memory) = add(part(6, MAX_CLIP_BYTES, b"1234"));
        assert!(received.is_none() && memory < 100);
        // The next clip replaces the unfinished one.
        assert!(add(part(7, encoded.len(), &encoded[..2])).0.is_none());
        assert_eq!(add(part(7, encoded.len(), &encoded[2..])), (Some(message_of(good)), 0));
    }
}
