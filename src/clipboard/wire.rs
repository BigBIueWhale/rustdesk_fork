//! Clips on their way between two computers. A clip can be far larger than a message may be, and it
//! must never cost the session, the input or the picture anything.

use super::limits::MAX_NATIVE_CLIPBOARD_TOTAL_BYTES;
use hbb_common::{
    bytes::Bytes,
    log,
    message_proto::{message, Clipboard, ClipboardFormat, ClipboardPart, Message, MultiClipboards},
    protobuf::Message as _,
    tcp::WriterReceipt,
    ResultType, Stream,
};
use std::sync::atomic::{AtomicU32, Ordering};

/// What this program announces in `clipboard_parts_version`.
pub(crate) const CLIPBOARD_PARTS_VERSION: u32 = 1;

/// The most that a clip may have on the wire. It limits what a hostile peer can make us keep.
const MAX_CLIP_BYTES: usize = MAX_NATIVE_CLIPBOARD_TOTAL_BYTES + 64 * 1024;

/// The most that a peer without `ClipboardPart` takes in one message.
const MAX_MESSAGE_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET - 1024;

/// Between two parts other messages are sent, so this decides how long they may have to wait.
const PART_BYTES: usize = 256 * 1024;

/// Tells the user why a paste does not bring everything that was copied.
pub(crate) const INCOMPLETE: &str = "What was copied is too large, so a part of it is missing.";

/// What one peer gets of a clip.
pub(crate) struct Outgoing {
    pub(crate) clip: Option<Wire>,
    /// Something had to be left out that the peer cannot get in another form.
    pub(crate) incomplete: bool,
}

pub(crate) enum Wire {
    Whole(Message),
    Parts(Parts),
}

/// Prepares a clip for one peer. Up to `whole` bytes stay in one message, which keeps its place among
/// the others.
pub(crate) fn for_peer(clips: &MultiClipboards, takes_parts: bool, whole: usize) -> Outgoing {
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
        let parts = Parts::new(&clips);
        incomplete |= parts.is_none();
        return Outgoing { clip: parts.map(Wire::Parts), incomplete };
    }
    let mut message = Message::new();
    message.set_multi_clipboards(clips);
    Outgoing { clip: Some(Wire::Whole(message)), incomplete }
}

/// The size of a clip on the wire.
pub(crate) fn size(clips: &MultiClipboards) -> usize {
    usize::try_from(clips.compute_size()).unwrap_or(usize::MAX)
}

/// Whether a peer that takes no `MultiClipboards` can get this message.
pub(crate) fn fits(message: &Message) -> bool {
    usize::try_from(message.compute_size()).is_ok_and(|size| size <= MAX_MESSAGE_BYTES)
}

/// The clip that a message carries, if it carries one.
pub(crate) fn clip_of(message: &Message) -> Option<&MultiClipboards> {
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

/// A clip that is sent part by part.
pub(crate) struct Parts {
    clip: u32,
    data: Bytes,
    sent: usize,
}

impl Parts {
    /// Returns `None` if there is no memory for the encoded clip.
    fn new(clips: &MultiClipboards) -> Option<Self> {
        static CLIP: AtomicU32 = AtomicU32::new(1);
        let mut data = Vec::new();
        data.try_reserve_exact(size(clips)).ok()?;
        clips.write_to_vec(&mut data).ok()?;
        Some(Self { clip: CLIP.fetch_add(1, Ordering::Relaxed), data: data.into(), sent: 0 })
    }

    fn take(&mut self) -> Option<Message> {
        let end = self.data.len().min(self.sent + PART_BYTES);
        if self.sent == end {
            return None;
        }
        let mut message = Message::new();
        message.set_clipboard_part(ClipboardPart {
            clip: self.clip,
            size: self.data.len() as u64,
            data: self.data.slice(self.sent..end),
            ..Default::default()
        });
        self.sent = end;
        Some(message)
    }
}

/// The clips on their way to one peer. At most one large message of them is in the writer: a writer
/// that is full ends the session.
#[derive(Default)]
pub(crate) struct Outbox {
    clip: Option<Wire>,
    in_writer: Option<WriterReceipt>,
}

impl Outbox {
    /// Takes a new clip, which replaces one that has not been sent to its end. Returns a message
    /// that has to be sent at once, because it keeps its place before what follows.
    pub(crate) fn put(&mut self, clip: Option<Wire>) -> Option<Message> {
        self.clip = None;
        match clip {
            Some(Wire::Whole(message))
                if message.compute_size() <= PART_BYTES as u64 || self.writer_is_free() =>
            {
                Some(message)
            }
            clip => {
                self.clip = clip;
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
        self.clip.is_none()
    }

    /// Waits until the writer has written the previous message, and returns the next one. `None`
    /// means that nothing is left. Can be cancelled at any time.
    pub(crate) async fn next(&mut self) -> Option<Message> {
        if let Some(receipt) = self.in_writer.as_mut() {
            // If the writer has failed, sending the next message says so.
            receipt.await.ok();
            self.in_writer = None;
        }
        match self.clip.take()? {
            Wire::Whole(message) => Some(message),
            Wire::Parts(mut parts) => {
                let message = parts.take()?;
                self.clip = Some(Wire::Parts(parts));
                Some(message)
            }
        }
    }

    pub(crate) async fn send(&mut self, message: &Message, peer: &mut Stream) -> ResultType<()> {
        self.in_writer = Some(peer.send_with_receipt(message).await?);
        Ok(())
    }
}

/// A clip that arrives part by part.
#[derive(Default)]
pub(crate) struct Incoming {
    clip: Option<u32>,
    /// What is still missing. Zero also if the rest of a clip is ignored.
    missing: usize,
    data: Vec<u8>,
}

impl Incoming {
    /// Adds a part and returns the clip when it is complete. A bad part ends this clip and nothing
    /// else.
    pub(crate) fn add(&mut self, part: ClipboardPart) -> Option<MultiClipboards> {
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
            self.missing = 0;
            self.data = Vec::new();
            return None;
        }
        self.missing -= part.data.len();
        if self.missing > 0 {
            return None;
        }
        let data = Bytes::from(std::mem::take(&mut self.data));
        MultiClipboards::parse_from_tokio_bytes(&data)
            .map_err(|error| log::warn!("ignoring a malformed clip: {error}"))
            .ok()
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

    #[test]
    fn a_large_clip_reaches_a_peer_in_parts() {
        use ClipboardFormat::*;
        let clips = clip(&[(Text, 10), (Html, 3 * MIB + 7)]);
        let Some(Wire::Parts(mut parts)) = for_peer(&clips, true, MIB).clip else {
            panic!("not in parts");
        };
        let mut incoming = Incoming::default();
        let mut received = None;
        let mut count = 0;
        while let Some(message) = parts.take() {
            assert!(received.is_none());
            assert!(message.compute_size() < PART_BYTES as u64 + 100);
            let Some(message::Union::ClipboardPart(part)) = message.union else {
                panic!("no part");
            };
            received = incoming.add(part);
            count += 1;
        }
        assert_eq!(received.unwrap(), clips);
        assert_eq!(count, 13);
        assert_eq!(incoming.data.capacity(), 0);

        // A small one stays whole, for every peer.
        for takes_parts in [false, true] {
            let clip = for_peer(&clip(&[(Text, 10)]), takes_parts, MIB).clip;
            assert!(matches!(clip, Some(Wire::Whole(_))));
        }
    }

    #[tokio::test]
    async fn only_one_large_message_waits_in_the_writer() {
        use ClipboardFormat::*;
        let large = |format| for_peer(&clip(&[(format, 20 * MIB)]), false, MIB).clip;
        let small = || for_peer(&clip(&[(Text, 10)]), false, MIB).clip;
        let mut outbox = Outbox::default();
        // Into a free writer a clip goes at once, before the input that follows it.
        assert!(outbox.put(large(Text)).is_some());
        let (written, receipt) = tokio::sync::oneshot::channel();
        outbox.in_writer = Some(receipt);
        // The next one waits, and one after that replaces it. A small one never waits.
        assert!(outbox.put(large(Rtf)).is_none());
        assert!(outbox.put(small()).is_some());
        assert!(outbox.is_empty());
        assert!(outbox.put(large(Html)).is_none());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), outbox.next()).await.is_err());
        assert!(!outbox.is_empty());
        written.send(Ok(())).unwrap();
        let next = outbox.next().await.unwrap();
        assert_eq!(clip_of(&next).unwrap(), &clip(&[(Html, 20 * MIB)]));
        assert!(outbox.is_empty() && outbox.next().await.is_none());
        // A writer that is gone does not hold anything.
        let (written, receipt) = tokio::sync::oneshot::channel();
        outbox.in_writer = Some(receipt);
        drop(written);
        assert!(outbox.put(large(Text)).is_some());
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
        let mut incoming = Incoming::default();
        // Too large, too long, malformed, empty: each is ignored to its end.
        for (id, size, data) in [
            (1, usize::MAX, &encoded[..]),
            (2, MAX_CLIP_BYTES + 1, &encoded[..]),
            (3, encoded.len() - 1, &encoded[..]),
            (4, 3, &[0xff; 3][..]),
            (5, 0, &[][..]),
        ] {
            assert!(incoming.add(part(id, size, data)).is_none(), "{id}");
            assert!(incoming.add(part(id, encoded.len(), &encoded)).is_none(), "{id}");
            assert_eq!(incoming.data.capacity(), 0, "{id}");
        }
        // An announcement alone takes no memory.
        assert!(incoming.add(part(6, MAX_CLIP_BYTES, b"1234")).is_none());
        assert!(incoming.data.capacity() < 100);
        // The next clip replaces the unfinished one.
        assert!(incoming.add(part(7, encoded.len(), &encoded[..2])).is_none());
        assert_eq!(incoming.add(part(7, encoded.len(), &encoded[2..])).unwrap(), good);
    }
}
