//! Clips and lists of copied files on their way between two computers. They can be far larger than a
//! message may be, and must never cost the session, the input or the picture anything.
//!
//! The newest copy wins, whatever it is and however long an older one takes.

use super::limits::MAX_NATIVE_CLIPBOARD_TOTAL_BYTES;
use hbb_common::{
    bytes::Bytes,
    compress::{compress, try_decompress_with_limit},
    log,
    message_proto::{
        cliprdr, message, Clipboard, ClipboardFormat, ClipboardPart, Cliprdr,
        CliprdrServerFormatDataResponse, Message, MultiClipboards,
    },
    protobuf::Message as _,
    tcp::WriterReceipt,
    ResultType, Stream,
};
use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

/// What this program announces in `clipboard_parts_version`.
pub(crate) const CLIPBOARD_PARTS_VERSION: u32 = 1;

/// The most that a clip may have on the wire. It limits what a hostile peer can make us keep.
const MAX_CLIP_BYTES: usize = MAX_NATIVE_CLIPBOARD_TOTAL_BYTES + 64 * 1024;

/// The most that a peer without `ClipboardPart` takes in one message.
const MAX_MESSAGE_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET - 1024;

/// Between two parts other messages are sent, so this decides how long they may have to wait.
const PART_BYTES: usize = 256 * 1024;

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
fn for_peer(clips: &MultiClipboards, takes_parts: bool, whole: usize) -> Outgoing {
    // The contents are shared, not copied.
    let mut clips = clips.clone();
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
    if takes_parts && size(&clips) > whole {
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

/// Whether a message brings a clip.
pub(crate) fn is_clip(message: &Message) -> bool {
    use message::Union::{Clipboard, MultiClipboards};
    matches!(message.union, Some(MultiClipboards(_) | Clipboard(_)))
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
    /// list of files another list. If the peer takes parts, a clip of up to `whole` bytes still stays
    /// in one message, which keeps its place among the others.
    pub(crate) fn queue(&mut self, message: Message, takes_parts: bool, whole: usize) -> Queued {
        if is_file_announcement(&message) {
            // The files are the newer copy.
            self.clip = None;
        }
        if let Some(clips) = clip_of(&message) {
            let Outgoing { clip, incomplete } = for_peer(clips, takes_parts, whole);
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
        let list = if takes_parts {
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

    /// Gives up what the peer may not have any more. Returns an answer for a list that it waits for.
    pub(crate) fn keep(&mut self, clips: bool, files: bool) -> Option<Message> {
        if !clips {
            self.clip = None;
        }
        if files {
            return None;
        }
        self.file_list.take().map(|_| file_list_refusal())
    }

    fn now_or_later(&mut self, wire: Wire, file_list: bool) -> Option<Message> {
        match wire {
            Wire::Whole(message)
                if message.compute_size() <= PART_BYTES as u64 || self.writer_is_free() =>
            {
                Some(message)
            }
            wire => {
                let place = if file_list { &mut self.file_list } else { &mut self.clip };
                *place = Some(wire);
                None
            }
        }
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

/// Puts together what arrives in parts.
#[derive(Default)]
pub(crate) struct Inbox {
    clip: Incoming,
    file_list: Incoming,
    /// When the peer announced files, unless it has copied something else since.
    files_copied: Option<Instant>,
}

impl Inbox {
    /// Returns every other message as it is, and the parts of a clip or a list as one message when
    /// the last one is there.
    pub(crate) fn receive(&mut self, message: Message) -> Option<Message> {
        self.receive_at(message, Instant::now())
    }

    fn receive_at(&mut self, mut message: Message, now: Instant) -> Option<Message> {
        if is_file_announcement(&message) {
            // The peer has given up a clip that is not complete.
            self.clip.give_up();
            self.files_copied = Some(now);
        } else if is_clip(&message) {
            self.clip.give_up();
            self.clip_begins(now);
        } else if let Some(message::Union::ClipboardPart(part)) = &mut message.union {
            let part = std::mem::take(part);
            if part.file_list {
                let files = self.file_list.add(part)?;
                let files = try_decompress_with_limit(&files, MAX_CLIP_BYTES)
                    .map_err(|error| log::warn!("ignoring a malformed list of files: {error}"));
                message = files
                    .map(|files| file_list_message(RESPONSE_OK, files.into()))
                    .unwrap_or_else(|()| file_list_refusal());
            } else {
                if self.clip.clip != Some(part.clip) {
                    self.clip_begins(now);
                }
                let clips = MultiClipboards::parse_from_tokio_bytes(&self.clip.add(part)?)
                    .map_err(|error| log::warn!("ignoring a malformed clip: {error}"))
                    .ok()?;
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
    }
}

/// A clip or a list that arrives part by part.
#[derive(Default)]
struct Incoming {
    clip: Option<u32>,
    /// What is still missing. Zero also if the rest is ignored.
    missing: usize,
    data: Vec<u8>,
}

impl Incoming {
    /// Adds a part and returns the whole when it is complete. A bad part ends this clip and nothing
    /// else.
    fn add(&mut self, part: ClipboardPart) -> Option<Bytes> {
        if self.clip != Some(part.clip) {
            let size = usize::try_from(part.size).unwrap_or(usize::MAX);
            let fits = size <= MAX_CLIP_BYTES;
            if !fits {
                log::warn!("ignoring a clip of {} bytes", part.size);
            }
            *self = Self {
                clip: Some(part.clip),
                missing: if fits { size } else { 0 },
                data: Vec::new(),
            };
        }
        if self.missing == 0 {
            return None;
        }
        if part.data.len() > self.missing || !self.append(&part.data) {
            log::warn!("ignoring the rest of a clip: too long or no memory");
            self.give_up();
            return None;
        }
        self.missing -= part.data.len();
        (self.missing == 0).then(|| std::mem::take(&mut self.data).into())
    }

    /// Ignores the rest.
    fn give_up(&mut self) {
        self.missing = 0;
        self.data = Vec::new();
    }

    /// Memory grows with what arrives, not with what is announced.
    fn append(&mut self, data: &[u8]) -> bool {
        let len = self.data.len() + data.len();
        if len > self.data.capacity() {
            let capacity = len.max(self.data.capacity() * 2).min(self.data.len() + self.missing);
            if self.data.try_reserve_exact(capacity - self.data.len()).is_err() {
                return false;
            }
        }
        self.data.extend_from_slice(data);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn message_of(clips: MultiClipboards) -> Message {
        let mut message = Message::new();
        message.set_multi_clipboards(clips);
        message
    }

    fn in_parts(outbox: &mut Outbox, message: Message) {
        let queued = outbox.queue(message, true, MIB);
        assert!(queued.now.is_empty() && queued.notice.is_none());
        assert!(!outbox.is_empty());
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
        let mut inbox = Inbox::default();
        let mut received = Vec::new();
        assert!(inbox.receive(announcement()).is_some());
        in_parts(&mut outbox, message_of(clips.clone()));
        let mut count = 0;
        while !outbox.is_empty() {
            let part = outbox.next().await.unwrap();
            assert!(part.compute_size() < PART_BYTES as u64 + 100);
            received.extend(inbox.receive(part));
            count += 1;
            if count == 5 {
                // The answer to a request for files comes in between. Neither spoils the other.
                in_parts(&mut outbox, file_list_message(RESPONSE_OK, files.clone()));
            }
        }
        assert!(count > 13 + 32 * MIB / PART_BYTES);
        assert_eq!(received, [file_list_message(RESPONSE_OK, files), message_of(clips)]);
        assert_eq!(inbox.clip.data.capacity() + inbox.file_list.data.capacity(), 0);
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
            for takes_parts in [false, true] {
                let mut outbox = Outbox::default();
                let queued = outbox.queue(message.clone(), takes_parts, MIB);
                assert!(queued.now == [message.clone()] && queued.notice.is_none());
                assert!(outbox.is_empty());
                let mut inbox = Inbox::default();
                inbox.receive(announcement());
                assert_eq!(inbox.receive(message.clone()).as_ref(), Some(&message));
            }
        }
    }

    #[test]
    fn a_list_that_is_too_long_is_answered() {
        for (takes_parts, len) in [(true, MAX_CLIP_BYTES + 1), (false, MAX_MESSAGE_BYTES)] {
            let mut outbox = Outbox::default();
            let list = file_list_message(RESPONSE_OK, vec![0; len].into());
            let queued = outbox.queue(list, takes_parts, MIB);
            assert_eq!(queued.now, [file_list_refusal()]);
            assert_eq!(queued.notice, Some(TOO_MANY_FILES));
            assert!(outbox.is_empty());
        }
        // A very old peer gets a text in a message of its own.
        let mut text = Message::new();
        text.set_clipboard(item(ClipboardFormat::Text, 33 * MIB));
        let queued = Outbox::default().queue(text, false, MIB);
        assert!(queued.now.is_empty() && queued.notice == Some(INCOMPLETE));
        // An older peer still gets what fits into one message.
        let list = file_list_message(RESPONSE_OK, vec![0; MAX_MESSAGE_BYTES - 100].into());
        let queued = Outbox::default().queue(list.clone(), false, MIB);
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
            let (mut outbox, mut inbox) = (Outbox::default(), Inbox::default());
            in_parts(&mut outbox, picture());
            // One part of the picture has arrived.
            assert!(inbox.receive(outbox.next().await.unwrap()).is_none());
            let now = outbox.queue(newer.clone(), true, MIB).now;
            assert_eq!(deliver(&mut outbox, &mut inbox, now).await, [newer]);
            assert_eq!(inbox.clip.data.capacity(), 0);
        }

        // Files, then a text or a picture, while the list of the files is on its way.
        let files = many_files(MIB);
        for newer in [text(), picture()] {
            for one_copy in [false, true] {
                let (mut outbox, mut inbox) = (Outbox::default(), Inbox::default());
                let copied = Instant::now() - if one_copy { Duration::ZERO } else { ONE_COPY };
                assert!(inbox.receive_at(announcement(), copied).is_some());
                in_parts(&mut outbox, list(&files));
                assert!(inbox.receive(outbox.next().await.unwrap()).is_none());
                let now = outbox.queue(newer.clone(), true, MIB).now;
                let whole = !now.is_empty();
                let received = deliver(&mut outbox, &mut inbox, now).await;
                let old = cfg!(target_os = "linux") && !one_copy && whole;
                let answer = if old { file_list_refusal() } else { list(&files) };
                // What is set last stays.
                let expected = if whole { [newer.clone(), answer] } else { [answer, newer.clone()] };
                assert!(received == expected, "whole {whole}, one copy {one_copy}");
            }
        }

        // Files after files: both requests are answered, the first one with a refusal.
        let (mut outbox, mut inbox) = (Outbox::default(), Inbox::default());
        inbox.receive(announcement());
        in_parts(&mut outbox, list(&files));
        assert!(inbox.receive(outbox.next().await.unwrap()).is_none());
        let newer = many_files(MIB + 1);
        let now = outbox.queue(list(&newer), true, MIB).now;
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
        assert!(outbox.keep(true, true).is_none());
        assert!(outbox.clip.is_some() && outbox.file_list.is_some());
        assert!(outbox.keep(false, true).is_none());
        assert!(outbox.clip.is_none() && outbox.file_list.is_some());
        // Somebody waits for the files.
        assert_eq!(outbox.keep(false, false), Some(file_list_refusal()));
        assert!(outbox.is_empty());
        assert!(outbox.keep(false, false).is_none());
    }

    #[tokio::test]
    async fn only_one_large_message_waits_in_the_writer() {
        use ClipboardFormat::*;
        let old = |outbox: &mut Outbox, format, len| {
            let mut now = outbox.queue(message_of(clip(&[(format, len)])), false, MIB).now;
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
        let new = for_peer(&photo, true, MIB);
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
                false,
                MIB,
            );
            assert_eq!(formats(&old), expected);
            assert!(!old.incomplete);
            let Some(Wire::Whole(message)) = old.clip else { panic!("in parts") };
            assert!((message.compute_size() as usize) < hbb_common::cpace::MAX_SESSION_PACKET - 100);
        }
        // Something is lost here, and the user has to know.
        let old = for_peer(&clip(&[(Text, 1), (ImageRgba, 40 * MIB)]), false, MIB);
        assert_eq!(formats(&old), [Text]);
        assert!(old.incomplete);
        let old = for_peer(&clip(&[(Text, 40 * MIB)]), false, MIB);
        assert!(old.clip.is_none() && old.incomplete);
        assert!(for_peer(&MultiClipboards::default(), false, MIB).clip.is_none());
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
        let mut inbox = Inbox::default();
        let mut add = |part| {
            let mut message = Message::new();
            message.set_clipboard_part(part);
            let received = inbox.receive(message);
            (received, inbox.clip.data.capacity())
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
