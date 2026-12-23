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
        ClipboardPart, Cliprdr, CliprdrFileContentsResponse, CliprdrServerFormatDataResponse, Message, MultiClipboards,
    },
    protobuf::Message as _,
    tcp::{moving::{Signals, REPORT_MESSAGE}, WriterReceipt},
    ResultType, Stream,
};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

/// What this program announces in `clipboard_parts_version`: 1 for clips and lists of files, 2 for the content of files too.
pub(crate) const CLIPBOARD_PARTS_VERSION: u32 = 2;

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
/// On a line of 10 Mbit/s that is a twentieth of a second. On a slow one the parts are smaller, see `Way::piece`.
const PART_BYTES: usize = 64 * 1024;

/// The most that an answer with the content of a file has on the wire: `clipboard::MAX_FILE_CONTENTS_BYTES`, and its header.
const MAX_CONTENTS_BYTES: usize = 8 * 1024 * 1024 + 1024;

/// The most of copied files that waits here. A peer that asks for more at once is refused.
const MAX_WAITING_CONTENTS: usize = 4 * MAX_CONTENTS_BYTES;

/// This program has at most 64 requests open (`exchange.rs`). A peer that asks for so many more without taking the answers only
/// wants to fill our memory.
const MAX_WAITING_ANSWERS: usize = 256;

/// Tells the user why a paste does not bring everything that was copied.
const INCOMPLETE: &str = "What was copied is too large, so a part of it is missing.";

/// Tells the user why files cannot be pasted.
const TOO_MANY_FILES: &str =
    "Too many files were copied at once. Copy fewer, or use the file transfer.";

/// Some programs copy files together with a text or a picture. What arrives this soon after the files
/// belongs to the same copy.
const ONE_COPY: Duration = Duration::from_secs(1);

/// Often enough for whoever waits for 30 seconds.
const NEWS_OF_FILES_EVERY: Duration = Duration::from_secs(1);

/// Tells the viewer's user why the session has ended.
pub(crate) const FLOODED: &str = "Too many copied files were asked for at once, so the connection was closed.";

const RESPONSE_OK: i32 = 1;
const RESPONSE_FAIL: i32 = 2;

/// What a peer can do with a clip.
#[derive(Clone, Copy, Default)]
pub(crate) struct Peer {
    pub(crate) takes_parts: bool,
    /// Also of the content of files. Such a program also reports each part as soon as it has it (`REPORT_MESSAGE`).
    takes_contents: bool,
    /// Phones put nothing but text on their clipboard.
    phone: bool,
}

impl Peer {
    pub(crate) fn new(parts_version: u32, platform: &str) -> Self {
        Self {
            takes_parts: parts_version >= 1,
            takes_contents: parts_version >= 2,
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

/// How old the clip is that the peer has but cannot send.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn age_of_kept_clip(message: &Message) -> Option<ClipAge> {
    match &message.union {
        Some(message::Union::ClipboardNews(news)) if is_nothing(message) => news.age.as_ref().cloned(),
        _ => None,
    }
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

/// The content of a copied file that a message carries, or a refusal.
fn contents_of(message: &Message) -> Option<&CliprdrFileContentsResponse> {
    match &message.union {
        Some(message::Union::Cliprdr(Cliprdr { union: Some(cliprdr::Union::FileContentsResponse(contents)), .. })) => {
            Some(contents)
        }
        _ => None,
    }
}

fn contents_message(contents: CliprdrFileContentsResponse) -> Message {
    let mut message = Message::new();
    message.set_cliprdr(Cliprdr {
        union: Some(cliprdr::Union::FileContentsResponse(contents)),
        ..Default::default()
    });
    message
}

/// Ends the wait of a program that reads a pasted file.
fn contents_refusal(stream_id: i32) -> Message {
    contents_message(CliprdrFileContentsResponse { msg_flags: RESPONSE_FAIL, stream_id, ..Default::default() })
}

/// What the parts make up.
#[derive(Clone, Copy, PartialEq)]
enum Whole {
    Clip,
    FileList,
    Contents,
}

/// Something that is sent part by part.
struct Parts {
    clip: u32,
    whole: Whole,
    data: Bytes,
    sent: usize,
}

impl Parts {
    /// Returns `None` if there is no memory for the encoded clip.
    fn of_clip(clips: &MultiClipboards) -> Option<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(size(clips)).ok()?;
        clips.write_to_vec(&mut data).ok()?;
        Some(Self::new(data.into(), Whole::Clip))
    }

    fn new(data: Bytes, whole: Whole) -> Self {
        static CLIP: AtomicU32 = AtomicU32::new(1);
        Self { clip: CLIP.fetch_add(1, Ordering::Relaxed), whole, data, sent: 0 }
    }

    /// The next part of at most so many bytes, and whether another one follows.
    fn take(&mut self, most: usize) -> (Message, bool) {
        let end = self.data.len().min(self.sent + most);
        let mut message = Message::new();
        message.set_clipboard_part(ClipboardPart {
            clip: self.clip,
            size: self.data.len() as u64,
            data: self.data.slice(self.sent..end),
            file_list: self.whole == Whole::FileList,
            file_contents: self.whole == Whole::Contents,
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

/// How much of all this may be on the line. The system takes some megabytes at once, and pictures and input would wait
/// behind them. So the rest waits here until the peer has confirmed what went before.
///
/// Every line fluctuates, so one late piece says nothing. Only if all pieces of a round trip were late, some of them always wait.
pub(crate) struct Way {
    /// How much the line holds without a queue.
    room: usize,
    /// After a rest the line is filled step by step, so that no queue arises at once.
    ramp: usize,
    /// All that was sent so far, and how much of it was on the line at the last look.
    sent: u64,
    on_line: usize,
    /// Whether the peer confirms each piece at once. One up to 1.4.7-hardened.6 waits until 64 KiB have come together, or for a
    /// tenth of a second.
    confirms_pieces: bool,
    /// How large the next pieces are. Whoever types waits for the one that is on the line, so it takes that no longer than
    /// `PIECE_TAKES`, as far as that is possible.
    piece: usize,
    /// How many bytes a second the line has carried when it was full, with the pictures and everything else.
    speed: Option<f64>,
    /// Of all that was ever sent on the connection, how much had to go before the last part that has arrived, and with it.
    passed: u64,
    /// The peer confirms something so long at once, and what is shorter only after a while, so that says nothing. But small
    /// messages that follow each other are confirmed as soon as so much has come together.
    parts: VecDeque<Part>,
    /// How much of small messages was sent since the last part.
    small: usize,
    /// How long a part takes that waits for nothing, and when that was seen.
    fastest: Option<(Duration, Instant)>,
    /// How long the last parts have taken, and by how much that varies, on average. Small pieces are through the line in less time than
    /// the delay of a wireless one fluctuates, and then two or three of them are often all late.
    usual: Option<(Duration, Duration)>,
    /// Until then the room grows fast.
    was_full: bool,
    /// What was sent before this was held up by a pause of the network, and says nothing about the line.
    held_up: Option<u64>,
    round: Option<Round>,
}

struct Part {
    sent: Instant,
    bytes: usize,
    /// Of all that was ever sent on the connection, how much goes before it, and with it.
    total: u64,
    /// How much was sent before it, ever.
    before: u64,
    /// How much was on the line, with this part.
    on_line: usize,
}

/// Ends with the first part that was sent after its beginning.
struct Round {
    began: Instant,
    sent: u64,
    confirmed: u64,
    passed: u64,
    shortest: Duration,
}

impl Default for Way {
    fn default() -> Self {
        Self {
            room: 4 * PART_BYTES,
            ramp: 2 * PART_BYTES,
            sent: 0,
            on_line: 0,
            confirms_pieces: false,
            piece: PART_BYTES,
            speed: None,
            passed: 0,
            parts: VecDeque::new(),
            small: 0,
            fastest: None,
            usual: None,
            was_full: false,
            held_up: None,
            round: None,
        }
    }
}

impl Way {
    const MOST: usize = 8 << 20;
    /// In seconds.
    const PIECE_TAKES: f64 = 0.08;
    /// So much of what the line carries may be on it at the most to get half of it beside the pictures. In seconds as well.
    const CROWDED: f64 = 0.3;
    /// Before anything is known about the line.
    const FIRST_PIECE: usize = PART_BYTES / 2;
    /// Parts that all take so much longer than the fastest one wait for others. Pictures and input wait as long.
    const FULL: Duration = Duration::from_millis(40);
    /// So much longer it takes when the network was away for a moment. If the next parts take as long, it is the line.
    const PAUSE: Duration = Duration::from_secs(1);
    /// Without anything that waits, the line would stand still now and then.
    const WAITS: Duration = Duration::from_millis(15);
    /// The session can have moved to another network, so the fastest part does not count for ever.
    const MEASURED_FOR: Duration = Duration::from_secs(10);
    /// The peer confirms small messages only when so much has come together, or after a tenth of a second. So many small files may
    /// be on the line that it does not have to wait for that.
    const MOST_OF_SMALL: usize = PART_BYTES * 3 / 2;
    /// In seconds.
    const CONFIRMS_SMALL_AFTER: f64 = 0.1;

    /// The peer takes pieces of every size, and confirms each at once.
    pub(crate) fn peer_confirms_pieces(&mut self) {
        if !self.confirms_pieces {
            self.confirms_pieces = true;
            self.piece = Self::FIRST_PIECE;
            self.ramp = self.ramp.min(2 * self.piece);
        }
    }

    pub(crate) fn piece(&self) -> usize { self.piece }

    /// With less than this, the line would stand still between two pieces. The way to the peer counts more if they are small.
    fn least(&self) -> usize {
        // A piece has a header, too.
        if self.piece < PART_BYTES { self.piece * 3 / 2 + 64 } else { PART_BYTES }
    }

    /// `total` is all that was ever sent on the connection, with this.
    pub(crate) fn sends(&mut self, bytes: usize, total: u64, now: Instant) {
        let was_empty = self.parts.is_empty();
        self.on_line += bytes;
        self.small += bytes;
        if self.small >= PART_BYTES || self.confirms_pieces && bytes >= REPORT_MESSAGE {
            let bytes = std::mem::take(&mut self.small);
            self.parts.push_back(Part { sent: now, bytes, total, before: self.sent, on_line: self.on_line });
            if was_empty {
                self.round = Some(self.round_from(now));
            }
        }
        self.sent += bytes as u64;
    }

    fn round_from(&self, now: Instant) -> Round {
        Round { began: now, sent: self.sent, confirmed: self.confirmed(), passed: self.passed, shortest: Duration::MAX }
    }

    fn confirmed(&self) -> u64 { self.sent.saturating_sub(self.on_line as u64) }

    /// The peer has not confirmed so many bytes: the last ones, and maybe some small messages between them.
    pub(crate) fn learn(&mut self, unconfirmed: usize, now: Instant) {
        self.on_line = unconfirmed;
        // Several can arrive together. All of them count, or the next round would seem to have carried more than the paste.
        let arrived = self.parts.iter().take_while(|part| (unconfirmed as u64) < self.sent - part.before).last();
        self.passed = arrived.map_or(self.passed, |part| part.total);
        while self.parts.front().map_or(false, |part| (unconfirmed as u64) < self.sent - part.before) {
            let Some(part) = self.parts.pop_front() else { return };
            if self.held_up.map_or(false, |sent| part.before < sent) {
                self.round = Some(self.round_from(now));
                continue;
            }
            let took = self.as_if_it_was(self.piece, now.saturating_duration_since(part.sent), part.bytes);
            self.ramp = (self.ramp + part.bytes).min(Self::MOST);
            let (is_alone, is_outdated) = (part.on_line < 2 * part.bytes, self.is_outdated(now));
            let fastest = match self.fastest {
                Some((fastest, _)) if took > fastest && !(is_alone && is_outdated) => fastest,
                _ => {
                    self.fastest = Some((took, now));
                    if is_outdated {
                        self.ramp = 2 * self.piece;
                    }
                    took
                }
            };
            // What was on the line before it is a queue of our own, and no whim of the network.
            let queue = self.speed.map_or(0.0, |speed| part.on_line.saturating_sub(part.bytes) as f64 / speed.max(1.0));
            let alone = took.saturating_sub(Duration::from_secs_f64(queue));
            let (mean, varies) = self.usual.unwrap_or((alone, Duration::ZERO));
            let differs = if alone > mean { alone - mean } else { mean - alone };
            self.usual = Some(((mean * 7 + alone) / 8, (varies * 3 + differs) / 4));
            let Some(round) = self.round.as_mut() else { continue };
            round.shortest = round.shortest.min(took);
            if part.before >= round.sent {
                self.end_round(part.on_line, fastest, now);
            }
        }
    }

    fn end_round(&mut self, on_line: usize, fastest: Duration, now: Instant) {
        let Some(round) = self.round.replace(self.round_from(now)) else { return };
        if round.shortest > fastest + Self::PAUSE && self.held_up.is_none() {
            self.held_up = Some(self.sent);
            return;
        }
        self.held_up = None;
        let went = self.confirmed().saturating_sub(round.confirmed);
        let a_second = |bytes: u64| bytes as f64 / now.saturating_duration_since(round.began).as_secs_f64().max(0.000_1);
        // Pictures take a part of the line, and the pieces are as large as the whole of it allows. If they became smaller because the
        // pictures leave less, the pictures would take even more.
        let passed = self.passed.saturating_sub(round.passed).max(went);
        let speed = a_second(passed);
        let varies = self.usual.map_or(Duration::ZERO, |(_, varies)| varies).min(Self::FULL);
        if round.shortest > fastest + Self::FULL + varies * 2 {
            // So much goes through the line in the time of the fastest part, and a little more.
            let holds = (a_second(went) * (fastest + Self::WAITS).as_secs_f64()) as usize;
            self.speed = Some(speed);
            self.cut_pieces(speed, true);
            let is_crowded = self.confirms_pieces && went * 2 < passed;
            self.room = match is_crowded {
                // It is full of pictures. With less on it, the paste would get even less.
                true => (self.room + self.piece).min((speed * Self::CROWDED) as usize),
                false => holds.min(self.room),
            }.max(self.least());
            self.was_full = true;
            return;
        }
        // It carries at least that.
        self.speed = self.speed.map(|before| before.max(speed));
        self.cut_pieces(speed, false);
        if round.shortest <= fastest + Self::WAITS && self.room as u64 <= went.max(on_line as u64) * 8 / 5 {
            let more = if self.was_full { self.room / 8 } else { self.room };
            self.room = (self.room + more).min(Self::MOST).max(self.least());
        }
    }

    /// Makes the next pieces as large as a line with this speed carries in `PIECE_TAKES`.
    fn cut_pieces(&mut self, speed: f64, is_full: bool) {
        let takes = |bytes: usize| bytes as f64 / speed.max(1.0);
        let mut piece = self.piece;
        if !self.confirms_pieces {
            return;
        }
        while is_full && piece > REPORT_MESSAGE && takes(piece) > Self::PIECE_TAKES {
            piece /= 2;
        }
        if piece < PART_BYTES && takes(piece * 2) <= Self::PIECE_TAKES {
            piece *= 2;
        }
        // The fastest one would have taken another time with the new size.
        let (before, speed) = (std::mem::replace(&mut self.piece, piece), self.speed.replace(speed));
        self.fastest = self.fastest.map(|(took, seen)| (self.as_if_it_was(piece, took, before), seen));
        if !is_full {
            self.speed = speed;
        }
    }

    /// How long `size` bytes would have taken, if so many `bytes` took so long.
    fn as_if_it_was(&self, size: usize, took: Duration, bytes: usize) -> Duration {
        let Some(speed) = self.speed.filter(|_| self.confirms_pieces) else { return took };
        let takes = |bytes: usize| Duration::from_secs_f64(bytes as f64 / speed.max(1.0));
        (took + takes(size)).saturating_sub(takes(bytes))
    }

    fn is_outdated(&self, now: Instant) -> bool {
        self.fastest.map_or(false, |(_, seen)| now >= seen + Self::MEASURED_FOR)
    }

    /// What may be unconfirmed when the next message goes. A piece that is alone shows how long the way is now.
    pub(crate) fn limit(&self, is_piece: bool, now: Instant) -> usize {
        // There is always something small on the line.
        let small = self.piece / 2;
        let filled = self.room.min(self.ramp).max(self.least()) - small;
        match (is_piece, self.is_outdated(now)) {
            (true, true) => small,
            (true, false) => filled,
            (false, _) => {
                let until_confirmed = Self::CONFIRMS_SMALL_AFTER + self.fastest.map_or(0.0, |(took, _)| took.as_secs_f64());
                let carries = self.speed.filter(|_| self.confirms_pieces).map(|speed| (speed * until_confirmed) as usize);
                filled.max(carries.map_or(Self::MOST_OF_SMALL, |bytes| bytes.min(Self::MOST_OF_SMALL)))
            }
        }
    }
}

/// The answer to a request for the content of a file.
struct Contents {
    stream_id: i32,
    bytes: usize,
    wire: Wire,
}

/// The clips and lists on their way to one peer, and the content of copied files. At most one large message of them is in
/// the writer: a writer that is full ends the session.
#[derive(Default)]
pub(crate) struct Outbox {
    clip: Option<Wire>,
    file_list: Option<Wire>,
    /// In the order of the requests.
    contents: VecDeque<Contents>,
    /// Whether the clip is next, because a file was the last time.
    clip_is_next: bool,
    is_flooded: bool,
    in_writer: Option<WriterReceipt>,
    way: Way,
}

impl Outbox {
    /// Takes a message of the clipboard. A clip replaces one that has not been sent to its end, and a
    /// list of files another list.
    pub(crate) fn queue(&mut self, message: Message, peer: Peer) -> Queued {
        if peer.takes_contents {
            self.way.peer_confirms_pieces();
        }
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
        if let Some(contents) = contents_of(&message) {
            if contents.requested_data.is_empty() && self.contents.is_empty() {
                return Queued { now: vec![message], notice: None };
            }
            self.queue_contents(contents.clone(), peer);
            return Queued::default();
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
            packed.and_then(Result::ok).map(|packed| Wire::Parts(Parts::new(packed.into(), Whole::FileList)))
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
                now.push(Parts::new(Bytes::new(), Whole::Clip).take(0).0);
            }
        }
        if !files {
            now.extend(self.file_list.take().map(|_| file_list_refusal()));
            now.extend(self.contents.drain(..).map(|contents| contents_refusal(contents.stream_id)));
        }
        now
    }

    /// Every request gets an answer, and in their order.
    fn queue_contents(&mut self, contents: CliprdrFileContentsResponse, peer: Peer) {
        if self.contents.len() >= MAX_WAITING_ANSWERS {
            self.is_flooded = true;
            return;
        }
        let (stream_id, bytes) = (contents.stream_id, contents.requested_data.len());
        let waiting: usize = self.contents.iter().map(|contents| contents.bytes).sum();
        let is_large = bytes > self.way.piece && peer.takes_contents;
        let wire = match contents.write_to_bytes() {
            _ if waiting + bytes > MAX_WAITING_CONTENTS => Wire::Whole(contents_refusal(stream_id)),
            Ok(data) if is_large => Wire::Parts(Parts::new(data.into(), Whole::Contents)),
            _ => Wire::Whole(contents_message(contents)),
        };
        self.contents.push_back(Contents { stream_id, bytes, wire });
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
                let (first, more) = parts.take(self.way.piece);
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

    /// The peer asks for more than anybody needs. The session ends.
    pub(crate) fn is_flooded(&self) -> bool { self.is_flooded }

    pub(crate) fn is_empty(&self) -> bool {
        self.clip.is_none() && self.file_list.is_none() && self.contents.is_empty()
    }

    /// Whether the next message says something about the line, see `Way`.
    fn next_is_piece(&self) -> bool {
        let is_piece = |wire: &Wire| match wire {
            Wire::Whole(message) => message.compute_size() >= self.way.piece as u64,
            Wire::Parts(parts) => parts.data.len() - parts.sent >= self.way.piece,
        };
        match &self.file_list {
            Some(list) => is_piece(list),
            None if self.takes_clip() => self.clip.as_ref().map_or(false, is_piece),
            None => self.contents.front().map_or(false, |contents| is_piece(&contents.wire)),
        }
    }

    /// The content of files can go on for hours, so a clip takes turns with it.
    fn takes_clip(&self) -> bool {
        self.clip.is_some() && (self.contents.is_empty() || self.clip_is_next)
    }

    /// Waits until the line has room and the writer has written the previous message, and returns the next one. `None`
    /// means that nothing is left. Can be cancelled at any time.
    pub(crate) async fn next(&mut self, signals: &Signals) -> Option<Message> {
        signals.room().await;
        self.way.learn(signals.unconfirmed(), Instant::now());
        let is_piece = self.next_is_piece();
        while signals.unconfirmed() > self.way.limit(is_piece, Instant::now()) {
            signals.confirmed_up_to(self.way.limit(is_piece, Instant::now())).await;
            self.way.learn(signals.unconfirmed(), Instant::now());
        }
        if let Some(receipt) = self.in_writer.as_mut() {
            // If the writer has failed, sending the next message says so.
            receipt.await.ok();
            self.in_writer = None;
        }
        // Somebody is waiting for the files, and their list is usually the smaller one.
        if self.file_list.is_none() && !self.takes_clip() {
            self.clip_is_next = true;
            let contents = self.contents.front_mut()?;
            let (message, more) = match &mut contents.wire {
                Wire::Whole(message) => (std::mem::take(message), false),
                Wire::Parts(parts) => parts.take(self.way.piece),
            };
            if !more {
                self.contents.pop_front();
            }
            return Some(message);
        }
        self.clip_is_next = false;
        let place = if self.file_list.is_some() { &mut self.file_list } else { &mut self.clip };
        match place.take()? {
            Wire::Whole(message) => Some(message),
            Wire::Parts(mut parts) => {
                let (message, more) = parts.take(self.way.piece);
                if more {
                    *place = Some(Wire::Parts(parts));
                }
                Some(message)
            }
        }
    }

    /// For the trace: how much may be on the line, and how much is.
    pub(crate) fn describe(&self, signals: &Signals) -> String {
        let fastest = self.way.fastest.map_or(0, |(took, _)| took.as_millis());
        let Way { room, ramp, piece, .. } = &self.way;
        format!("unconfirmed={} room={room} ramp={ramp} piece={piece} fastest_ms={fastest}", signals.unconfirmed())
    }

    pub(crate) async fn send(&mut self, message: &Message, peer: &mut Stream) -> ResultType<()> {
        let bytes = message.compute_size();
        self.way.sends(usize::try_from(bytes)?, peer.sent_bytes() + bytes, Instant::now());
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
    /// The content of a file for a paste on this computer. Each session has a place of its own for it: the peer sends one
    /// after the other, and none is larger than what a request can ask for.
    contents: Incoming,
    contents_shelf: Mutex<Shelf>,
    /// When the last piece came that somebody has to hear of, see `take_news_of_files`.
    news_of_files: Option<Instant>,
    has_news_of_files: bool,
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
            contents: Default::default(),
            contents_shelf: Default::default(),
            news_of_files: None,
            has_news_of_files: false,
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
            if part.file_contents {
                let arrived = self.contents.add(part, &self.contents_shelf, self.id, MAX_CONTENTS_BYTES);
                self.file_grows(self.contents.grew, now);
                let Arrived::Whole(contents) = arrived? else {
                    return None;
                };
                let contents = CliprdrFileContentsResponse::parse_from_tokio_bytes(&contents)
                    .map_err(|error| log::warn!("ignoring a malformed content of a file: {error}"))
                    .ok()?;
                return Some(contents_message(contents));
            }
            self.gate.heard();
            if part.file_list {
                let arrived = self.file_list.add(part, &self.shelves.file_list, self.id, MAX_ARRIVING_BYTES);
                self.file_grows(self.file_list.grew, now);
                let files = match arrived? {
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
                let clips = match self.clip.add(part, &self.shelves.clip, self.id, MAX_ARRIVING_BYTES)? {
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

    fn file_grows(&mut self, grew: bool, now: Instant) {
        if grew && self.news_of_files.map_or(true, |last| now >= last + NEWS_OF_FILES_EVERY) {
            self.news_of_files = Some(now);
            self.has_news_of_files = true;
        }
    }

    /// Whether another piece of a file or of a list has come. A program that pastes waits only so long for an answer, and each
    /// piece shows that it is on its way.
    pub(crate) fn take_news_of_files(&mut self) -> bool { std::mem::take(&mut self.has_news_of_files) }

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
    /// Whether the last part has added something.
    grew: bool,
}

enum Arrived {
    Whole(Bytes),
    /// It does not come, or something newer took its place.
    Lost,
}

impl Incoming {
    /// Adds a part and returns the whole when it is complete. A bad part ends this clip and nothing
    /// else.
    fn add(&mut self, part: ClipboardPart, shelf: &Mutex<Shelf>, inbox: u64, most: usize) -> Option<Arrived> {
        let mut shelf = lock(shelf);
        self.grew = false;
        let owner = (inbox, part.clip);
        if self.clip != Some(part.clip) {
            self.give_up_locked(&mut shelf, inbox);
            self.clip = Some(part.clip);
            let size = usize::try_from(part.size).unwrap_or(usize::MAX);
            if size == 0 || size > most {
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
        self.grew = is_ours && !part.data.is_empty();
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

    const NEW: Peer = Peer { takes_parts: true, takes_contents: true, phone: false };
    const OLD: Peer = Peer { takes_parts: false, takes_contents: false, phone: false };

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
            let part = outbox.next(&Signals::default()).await.unwrap();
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
        assert!(outbox.next(&Signals::default()).await.is_none());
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
            received.extend(inbox.receive(outbox.next(&Signals::default()).await.unwrap()));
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
            assert!(one.receive(to_one.next(&Signals::default()).await.unwrap()).is_none());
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
        assert!(tokio::time::timeout(soon, outbox.next(&Signals::default())).await.is_err());
        assert!(!outbox.is_empty());
        written.send(Ok(())).unwrap();
        let next = outbox.next(&Signals::default()).await.unwrap();
        assert_eq!(clip_of(&next).unwrap(), &clip(&[(Html, 20 * MIB)]));
        assert!(outbox.is_empty() && outbox.next(&Signals::default()).await.is_none());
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
    fn contents(stream_id: i32, bytes: usize) -> Message {
        contents_message(CliprdrFileContentsResponse {
            msg_flags: RESPONSE_OK,
            stream_id,
            requested_data: many_files(bytes),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn the_content_of_files_goes_in_order_and_other_clips_take_turns_with_it() {
        let signals = Signals::default();
        let mut outbox = Outbox::default();
        let mut inbox = inbox();
        let answers = [contents(5, 8 * MIB), contents(6, 10), contents(7, 200_000), contents_refusal(8), contents(9, 0)];
        for answer in &answers {
            let queued = outbox.queue(answer.clone(), NEW);
            assert!(queued.now.is_empty() && queued.notice.is_none());
        }
        let clips = clip(&[(ClipboardFormat::Html, 3 * MIB)]);
        assert!(inbox.receive(in_parts(&mut outbox, message_of(clips.clone()))).is_none());
        let (mut received, mut count) = (Vec::new(), 0);
        while !outbox.is_empty() {
            let part = outbox.next(&signals).await.unwrap();
            assert!(part.compute_size() < PART_BYTES as u64 + 100);
            count += 1;
            if let Some(whole) = inbox.receive(part) {
                if is_clip(&whole) {
                    assert!(count < 7 * MIB / Way::FIRST_PIECE, "the clip waits for the files");
                }
                received.push(whole);
            }
        }
        let place = received.iter().position(is_clip).unwrap();
        assert_eq!(received.remove(place), message_of(clips));
        assert_eq!(received, answers);
        assert!(lock(&inbox.contents_shelf).data.is_empty());

        // An older peer gets each answer as one message, and one that knows parts only of clips as well.
        for peer in [OLD, Peer { takes_contents: false, ..NEW }] {
            outbox.queue(answers[0].clone(), peer);
            assert_eq!(outbox.next(&signals).await.as_ref(), Some(&answers[0]));
        }
        // Whoever asks for too much is refused, and so is everything that waits when files are switched off.
        for stream_id in 0..6 {
            outbox.queue(contents(stream_id, 8 * MIB), NEW);
        }
        assert!(inbox.receive(outbox.next(&signals).await.unwrap()).is_none());
        assert_eq!(outbox.contents.iter().filter(|answer| matches!(answer.wire, Wire::Parts(_))).count(), 4);
        let refused: Vec<_> = (0..6).map(contents_refusal).collect();
        assert_eq!(outbox.keep(true, false), refused);
        assert!(outbox.is_empty());
        // What had begun to come does not spoil the next one.
        for message in refused {
            assert!(inbox.receive(message).is_some());
        }
        outbox.queue(answers[2].clone(), NEW);
        let mut last = None;
        while !outbox.is_empty() {
            last = inbox.receive(outbox.next(&signals).await.unwrap());
        }
        assert_eq!(last.as_ref(), Some(&answers[2]));
    }

    #[test]
    fn a_hostile_peer_gets_no_more_memory_for_a_file_than_a_request_can_ask_for() {
        let mut inbox = inbox();
        let part = |clip, size, bytes: usize| {
            let mut message = Message::new();
            message.set_clipboard_part(ClipboardPart {
                clip, size, data: vec![1; bytes].into(), file_contents: true, ..Default::default()
            });
            message
        };
        let held = |inbox: &Inbox| lock(&inbox.contents_shelf).data.capacity();
        for (clip, size) in [(1, u64::MAX), (2, MAX_CONTENTS_BYTES as u64 + 1), (3, 0)] {
            assert!(inbox.receive(part(clip, size, 10)).is_none());
            assert_eq!(held(&inbox), 0);
        }
        // Each new one takes the place of the last. One that is longer than it said, or no answer at all, is dropped.
        for clip in 4..100 {
            assert!(inbox.receive(part(clip, MAX_CONTENTS_BYTES as u64, 60_000)).is_none());
            assert!(held(&inbox) < 2 * 60_000);
        }
        assert!(inbox.receive(part(99, MAX_CONTENTS_BYTES as u64, MAX_CONTENTS_BYTES)).is_none());
        assert_eq!(held(&inbox), 0);
        assert!(inbox.receive(part(100, 50, 50)).is_none());
        assert_eq!(held(&inbox), 0);
    }

    #[tokio::test]
    async fn a_peer_that_only_asks_ends_the_session_and_one_that_pastes_does_not() {
        let mut outbox = Outbox::default();
        for stream_id in 0..MAX_WAITING_ANSWERS as i32 {
            outbox.queue(contents(stream_id, 100), NEW);
        }
        assert!(!outbox.is_flooded());
        outbox.queue(contents(-1, 100), NEW);
        assert!(outbox.is_flooded());
        assert_eq!(outbox.contents.len(), MAX_WAITING_ANSWERS);
    }

    #[test]
    fn whoever_waits_for_a_file_hears_once_in_a_second_that_it_is_coming() {
        let mut inbox = inbox();
        let start = Instant::now();
        let mut parts = Parts::new(many_files(MIB), Whole::Contents);
        let heard: Vec<_> = (0..12).map(|tenth| {
            inbox.receive_at(parts.take(PART_BYTES).0, start + Duration::from_millis(tenth * 250));
            inbox.take_news_of_files()
        }).collect();
        assert_eq!(heard.iter().filter(|heard| **heard).count(), 3);
        assert!(heard[0] && heard[4] && heard[8]);
        // One without content, one that is refused, and the rest of it say nothing.
        for (clip, size, bytes) in [(900, 100, 0), (901, u64::MAX, 100), (901, u64::MAX, 100)] {
            let mut message = Message::new();
            message.set_clipboard_part(ClipboardPart {
                clip, size, data: vec![1; bytes].into(), file_contents: true, ..Default::default()
            });
            inbox.receive_at(message, start + Duration::from_secs(5));
            assert!(!inbox.take_news_of_files());
        }
        // A clip is no file.
        inbox.receive_at(Parts::new(many_files(MIB), Whole::Clip).take(PART_BYTES).0, start + Duration::from_secs(10));
        assert!(!inbox.take_news_of_files());
    }

    fn way_to(is_old: bool) -> Way {
        let mut way = Way::default();
        if !is_old {
            way.peer_confirms_pieces();
        }
        way
    }

    /// The peer reports what it has at once when 64 KiB have come together, and otherwise after a tenth of a second. Small files,
    /// for which it has asked ahead, follow a large one.
    #[test]
    fn small_files_are_not_slow_after_a_large_one() {
        let mut lines = Vec::new();
        for (is_old, (bytes, mbits, round_trip_ms, least_mbits)) in [true, false].into_iter().flat_map(|is_old| [
            (4_096, 1000.0, 1.0, 100.0),
            (48 * 1024, 1000.0, 1.0, 100.0),
            (4_096, 100.0, 20.0, 25.0),
            (48 * 1024, 10.0, 40.0, 8.0),
            (4_096, 1.0, 40.0, 0.85),
            (12 * 1024, 1.0, 80.0, 0.85),
        ].map(|case| (is_old, case))) {
            let start = Instant::now();
            let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
            let mut way = way_to(is_old);
            // What arrives when, and what the peer has confirmed by when.
            let (mut now, mut free, mut sent) = (0.0f64, 0.0f64, 0usize);
            let (mut unreported, mut first_unreported) = (0usize, 0.0f64);
            let mut arrivals: VecDeque<(f64, usize)> = VecDeque::new();
            let mut reports: VecDeque<(f64, usize)> = VecDeque::new();
            let (mut confirmed, mut small, mut sending) = (0usize, 0usize, 0u32);
            const LARGE_UNTIL: f64 = 5.0;
            while now < 40.0 {
                // The next moment at which the peer hears or reports something, up to `now`.
                while arrivals.front().map_or(false, |(time, _)| *time <= now) {
                    let (time, bytes) = arrivals.pop_front().unwrap();
                    if unreported > 0 && time >= first_unreported + 0.1 {
                        reports.push_back((first_unreported + 0.1 + round_trip_ms / 2000.0, unreported));
                        unreported = 0;
                    }
                    if unreported == 0 { first_unreported = time; }
                    unreported += bytes;
                    if unreported >= PART_BYTES || !is_old && bytes >= REPORT_MESSAGE {
                        reports.push_back((time + round_trip_ms / 2000.0, unreported));
                        unreported = 0;
                    }
                }
                if unreported > 0 && now >= first_unreported + 0.1 {
                    reports.push_back((first_unreported + 0.1 + round_trip_ms / 2000.0, unreported));
                    unreported = 0;
                }
                while reports.front().map_or(false, |(time, _)| *time <= now) {
                    confirmed += reports.pop_front().unwrap().1;
                }
                let is_large = now < LARGE_UNTIL;
                let next = if is_large { way.piece() + 20 } else { bytes };
                way.learn(sent - confirmed, at(now));
                if sent - confirmed > way.limit(is_large, at(now)) {
                    now += 0.000_1;
                    continue;
                }
                sent += next;
                way.sends(next, sent as u64, at(now));
                free = free.max(now) + next as f64 * 8.0 / (mbits * 1e6);
                arrivals.push_back((free + round_trip_ms / 2000.0, next));
                // The last twenty seconds count: the shortest time is outdated then.
                if now > 20.0 { small += next; }
                sending += 1;
                now += 0.000_02;
            }
            let got = small as f64 * 8.0 / 20.0 / 1e6;
            lines.push((got > least_mbits, format!("{bytes} bytes, {mbits} Mbit/s, {round_trip_ms} ms: {got:.2} Mbit/s, {sending} messages, old peer: {is_old}")));
        }
        let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }

    /// The viewer asks for 32 small files ahead, and for the next one when one has come. A paste that has the line for itself
    /// needs hardly longer than without any limit here, and a key does not wait long behind it. At the beginning the line is not
    /// known, so a key can wait longer for some seconds.
    #[test]
    fn a_folder_of_small_files_uses_the_line() {
        const FILES: usize = 3_000;
        const AHEAD: usize = 32;
        const BYTES: usize = 10_600;
        let mut lines = Vec::new();
        for (is_old, (mbits, round_trip_ms, most_ms, first_ms)) in [true, false].into_iter().flat_map(|is_old| [(1000.0, 1.0, 20.0, 20.0),
            (1000.0, 41.0, 20.0, 20.0), (1000.0, 200.0, 20.0, 20.0), (100.0, 20.0, 60.0, 60.0), (100.0, 100.0, 60.0, 60.0),
            (10.0, 40.0, 150.0, 200.0), (2.0, 40.0, if is_old { 600.0 } else { 350.0 }, 1_000.0)].map(|case| (is_old, case))) {
            let way_back = round_trip_ms / 2000.0;
            let takes = BYTES as f64 * 8.0 / (mbits * 1e6);
            // How long it takes, and how long a message waits at the longest before it is on the line, later and at first.
            let paste = |is_limited: bool| {
                let start = Instant::now();
                let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
                let mut way = way_to(is_old);
                let (mut now, mut free, mut longest, mut first) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                let mut arrived: Vec<f64> = Vec::new();
                // What the peer reports when: at once when 64 KiB have come together, and otherwise after a tenth of a second.
                let mut reports: VecDeque<(f64, usize)> = VecDeque::new();
                let (mut unreported, mut first_unreported, mut unconfirmed) = (0usize, 0.0f64, 0usize);
                while arrived.len() < FILES {
                    if unreported > 0 && now >= first_unreported + 0.1 {
                        reports.push_back((first_unreported + 0.1 + way_back, std::mem::take(&mut unreported)));
                    }
                    while reports.front().map_or(false, |(time, _)| *time <= now) {
                        unconfirmed -= reports.pop_front().unwrap().1;
                    }
                    way.learn(unconfirmed, at(now));
                    let is_asked = arrived.len() < AHEAD || arrived[arrived.len() - AHEAD] + way_back <= now;
                    if !is_asked || is_limited && unconfirmed > way.limit(false, at(now)) {
                        now += 0.000_1;
                        continue;
                    }
                    way.sends(BYTES, (arrived.len() * BYTES) as u64, at(now));
                    unconfirmed += BYTES;
                    free = free.max(now) + takes;
                    let waits = if now > 3.0 { &mut longest } else { &mut first };
                    *waits = waits.max(free - now);
                    let arrives = free + way_back;
                    arrived.push(arrives);
                    if unreported > 0 && arrives >= first_unreported + 0.1 {
                        reports.push_back((first_unreported + 0.1 + way_back, std::mem::take(&mut unreported)));
                    }
                    if unreported == 0 { first_unreported = arrives; }
                    unreported += BYTES;
                    if unreported >= PART_BYTES || !is_old && BYTES >= REPORT_MESSAGE { reports.push_back((arrives + way_back, std::mem::take(&mut unreported))); }
                    now += 0.000_02;
                }
                (arrived[FILES - 1], longest * 1000.0, first * 1000.0)
            };
            let (alone, ..) = paste(false);
            let (time, waits, first) = paste(true);
            lines.push((time < alone * 1.15 + 0.3 && waits < most_ms && first < first_ms, format!(
                "{mbits} Mbit/s, {round_trip_ms} ms: {time:.1} s, {alone:.1} without a limit, and a key waits {waits:.0} ms at most, \
                    {first:.0} in the first seconds, old peer: {is_old}")));
        }
        let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }

    /// Nothing but a paste is on a line whose delay fluctuates, as over Wi-Fi, so confirmations come late or several together. Before, a
    /// line of 20 Mbit/s was used to half. And two that came together looked as if pictures took half of the line.
    #[test]
    fn a_delay_that_fluctuates_does_not_slow_a_paste_down() {
        let mut lines = Vec::new();
        for (is_old, mbits, round_trip_ms, fluctuates_ms) in [false, true].into_iter().flat_map(|is_old| [(4.0, 80.0, 0.0), (4.0, 80.0, 20.0),
            (4.0, 80.0, 60.0), (1.0, 80.0, 60.0), (2.0, 40.0, 60.0), (20.0, 80.0, 60.0), (20.0, 20.0, 60.0)].map(|(a, b, c)| (is_old, a, b, c))) {
            for seed in 1..=8u32 {
                let start = Instant::now();
                let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
                let mut way = way_to(is_old);
                let (mut now, mut free, mut unconfirmed, mut total) = (0.0f64, 0.0f64, 0usize, 0u64);
                let (mut most, mut used, mut last, mut random) = (0usize, 0usize, 0.0f64, seed);
                let mut under_way: VecDeque<(f64, usize)> = VecDeque::new();
                while now < 90.0 {
                    while under_way.front().map_or(false, |(time, _)| *time <= now) {
                        unconfirmed -= under_way.pop_front().unwrap().1;
                    }
                    way.learn(unconfirmed, at(now));
                    if now > 10.0 {
                        most = most.max(unconfirmed);
                    }
                    if unconfirmed > way.limit(true, at(now)) {
                        now += 0.000_5;
                        continue;
                    }
                    let bytes = way.piece() + 20;
                    total += bytes as u64;
                    way.sends(bytes, total, at(now));
                    unconfirmed += bytes;
                    used += if now > 10.0 { bytes } else { 0 };
                    free = free.max(now) + bytes as f64 * 8.0 / (mbits * 1e6);
                    random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    // What is late holds up those behind it, and then they come together.
                    last = last.max(free + (round_trip_ms + fluctuates_ms * f64::from(random >> 16) / 65_536.0) / 1000.0);
                    under_way.push_back((last, bytes));
                }
                let holds = (mbits * 125.0 * (round_trip_ms + fluctuates_ms + 200.0)) as usize;
                let share = used as f64 * 8.0 / 80.0 / (mbits * 1e6);
                // One piece for an old peer alone can be too much.
                lines.push(((is_old || most < holds) && share > 0.8, format!("{mbits} Mbit/s, {round_trip_ms} ms and up to {fluctuates_ms}, old {is_old}, {seed}: {:.0} % of the line, {} KB at most, {} would be too much, pieces of {}", share * 100.0, most / 1000, holds / 1000, way.piece())));
            }
        }
        let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
        println!("{text}");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
    }

    /// The parts of a large file on a line that fluctuates, and whose way becomes longer after 20 seconds. How long would a key
    /// have to wait, and how much of the line do the files use?
    #[test]
    fn only_little_of_a_large_file_is_on_a_slow_line() {
        let mut lines = Vec::new();
        for (is_old, mbits, round_trip_ms, later_ms, fluctuates_ms, mostly_ms, longest_ms, least_use) in [
            // A peer that confirms only when 64 KiB have come together.
            (true, 1.0, 40.0, 40.0, 0.0, 1_100.0, 1_100.0, 0.9),
            (true, 10.0, 40.0, 200.0, 0.0, 170.0, 230.0, 0.9),
            (true, 1000.0, 1.0, 1.0, 20.0, 50.0, 90.0, 0.9),
        ].into_iter().chain([
            (0.5, 40.0, 40.0, 0.0, 300.0, 600.0, 0.9),
            (1.0, 40.0, 40.0, 0.0, 300.0, 300.0, 0.9),
            (1.0, 80.0, 80.0, 30.0, 300.0, 350.0, 0.85),
            (1.0, 40.0, 200.0, 0.0, 300.0, 350.0, 0.85),
            (2.0, 80.0, 80.0, 30.0, 300.0, 350.0, 0.85),
            (4.0, 80.0, 80.0, 30.0, 300.0, 350.0, 0.85),
            (10.0, 5.0, 5.0, 0.0, 130.0, 130.0, 0.9),
            (10.0, 5.0, 5.0, 30.0, 170.0, 220.0, 0.85),
            (10.0, 40.0, 200.0, 0.0, 170.0, 230.0, 0.9),
            (10.0, 200.0, 40.0, 30.0, 200.0, 250.0, 0.85),
            (100.0, 20.0, 20.0, 30.0, 90.0, 150.0, 0.9),
            (100.0, 20.0, 150.0, 30.0, 120.0, 200.0, 0.85),
            // No more than 8 MiB may be under way at all, and that is 83 % of this line, or less if it fluctuates.
            (1000.0, 80.0, 80.0, 0.0, 50.0, 80.0, 0.75),
            (1000.0, 80.0, 80.0, 30.0, 50.0, 80.0, 0.5),
            (1000.0, 1.0, 1.0, 20.0, 50.0, 90.0, 0.9),
        ].map(|(mbits, now, later, more, mostly, longest, use_)| (false, mbits, now, later, more, mostly, longest, use_))) {
            const CHANGES: f64 = 20.0;
            const SECONDS: f64 = 60.0;
            // At the beginning, and when the way has changed, it has some seconds to find out.
            let counts = |now: f64| (3.0..CHANGES).contains(&now) || now > CHANGES + 15.0;
            let start = Instant::now();
            let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
            let takes = |bytes: usize| bytes as f64 * 8.0 / (mbits * 1e6);
            let mut way = way_to(is_old);
            // When the peer's confirmation of each message is here. They come in order.
            let mut under_way: VecDeque<(f64, usize)> = VecDeque::new();
            let (mut now, mut free, mut last, mut used, mut unconfirmed) = (0.0f64, 0.0f64, 0.0f64, 0usize, 0usize);
            let (mut waits, mut random, mut first, mut total) = (Vec::new(), 1u32, 0.0f64, 0u64);
            while now < SECONDS {
                while under_way.front().map_or(false, |(time, _)| *time <= now) {
                    unconfirmed -= under_way.pop_front().unwrap().1;
                }
                way.learn(unconfirmed, at(now));
                if unconfirmed > way.limit(true, at(now)) {
                    now = under_way[0].0.max(now);
                    continue;
                }
                let bytes = way.piece() + 20;
                total += bytes as u64;
                way.sends(bytes, total, at(now));
                free = free.max(now) + takes(bytes);
                random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let way_ms = if now < CHANGES { round_trip_ms } else { later_ms } + fluctuates_ms * f64::from(random >> 16) / 65_536.0;
                last = last.max(free + way_ms / 1000.0);
                under_way.push_back((last, bytes));
                unconfirmed += bytes;
                if counts(now) {
                    waits.push((free - now) * 1000.0);
                    used += bytes;
                }
                if now < 3.0 { first = first.max((free - now) * 1000.0); }
                // Reading a piece takes a moment, too.
                now += if mbits < 500.0 { 0.000_1 } else { 0.000_02 };
            }
            waits.sort_by(|one, other| one.partial_cmp(other).unwrap());
            let (mostly, longest) = (waits[waits.len() * 95 / 100], waits[waits.len() - 1]);
            let share = takes(used) / (SECONDS - 18.0);
            let text = format!("{mbits} Mbit/s, {round_trip_ms} and then {later_ms} ms, and up to {fluctuates_ms} more: a key waits {mostly:.0} ms, \
                {longest:.0} at most, {first:.0} in the first seconds, and the line is used to {:.0} %{}", share * 100.0, if is_old { ", with an old peer" } else { "" });
            lines.push((mostly < mostly_ms && longest < longest_ms && share > least_use, text));
        }
        let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }
}
