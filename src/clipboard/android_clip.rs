//! Bounds what a peer may put on Android's clipboard, and how often the user hears about a refusal.

use hbb_common::{
    compress::try_decompress_with_limit,
    message_proto::{Clipboard, ClipboardFormat},
};
use std::{
    io,
    time::{Duration, Instant},
};

/// The most that one clip may take in a Binder transaction.
///
/// The clip crosses Binder whole, to the clipboard service and again to every app that pastes it.
/// All transactions into one process share a buffer of 1 MiB less two pages, and a clip that does
/// not fit makes `setPrimaryClip` throw. Half of the buffer leaves room for the others.
const MAX_CLIP_BYTES: usize = 512 * 1024;
/// More than the description, the MIME types, the mark of a peer's clip and the item take.
const CLIP_OVERHEAD_BYTES: usize = 4 * 1024;
/// The user hears at most this often that a clip did not arrive, however often a peer sends one.
const NOTICE_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PeerClipRefusal {
    TooLarge,
    NoText,
    Invalid(String),
}

impl std::fmt::Display for PeerClipRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the clip exceeds {MAX_CLIP_BYTES} bytes"),
            Self::NoText => write!(f, "the clip has no text"),
            Self::Invalid(error) => write!(f, "the clip is invalid: {error}"),
        }
    }
}

/// The text of a peer's clip and its HTML form, if both together fit on Android's clipboard.
pub(crate) fn admit_peer_clip(
    clipboards: &[Clipboard],
) -> Result<(String, Option<String>), PeerClipRefusal> {
    let text = first_part(clipboards, ClipboardFormat::Text)?.ok_or(PeerClipRefusal::NoText)?;
    let html = first_part(clipboards, ClipboardFormat::Html)?;
    if clip_bytes(&text, html.as_deref()) > MAX_CLIP_BYTES {
        return Err(PeerClipRefusal::TooLarge);
    }
    Ok((text, html))
}

/// The first non-empty item of `format`.
fn first_part(
    clipboards: &[Clipboard],
    format: ClipboardFormat,
) -> Result<Option<String>, PeerClipRefusal> {
    let Some(item) = clipboards
        .iter()
        .find(|item| item.format.enum_value() == Ok(format) && !item.content.is_empty())
    else {
        return Ok(None);
    };
    let bytes = if item.compress {
        try_decompress_with_limit(&item.content, MAX_CLIP_BYTES).map_err(|error| {
            // This kind is only used for output beyond the limit.
            if error.kind() == io::ErrorKind::InvalidData {
                PeerClipRefusal::TooLarge
            } else {
                PeerClipRefusal::Invalid(error.to_string())
            }
        })?
    } else if item.content.len() > MAX_CLIP_BYTES {
        return Err(PeerClipRefusal::TooLarge);
    } else {
        item.content.to_vec()
    };
    let value =
        String::from_utf8(bytes).map_err(|error| PeerClipRefusal::Invalid(error.to_string()))?;
    Ok((!value.is_empty()).then_some(value))
}

/// An upper bound for the size of a clip in a Binder transaction. Android writes these strings as
/// UTF-8 or, in other calls and versions, as UTF-16, so the larger form of each one counts.
fn clip_bytes(text: &str, html: Option<&str>) -> usize {
    [Some(text), html]
        .into_iter()
        .flatten()
        .map(|part| {
            part.len()
                .max(part.encode_utf16().count().saturating_mul(2))
        })
        .fold(CLIP_OVERHEAD_BYTES, usize::saturating_add)
}

/// Whether the user should hear about a refusal at `now`. `last` is when that was last the case.
pub(crate) fn notice_is_due(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|last| now.saturating_duration_since(last) < NOTICE_INTERVAL) {
        return false;
    }
    *last = Some(now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::compress::compress;

    const TEXT_LIMIT: usize = (MAX_CLIP_BYTES - CLIP_OVERHEAD_BYTES) / 2;

    fn item(format: ClipboardFormat, value: &str) -> Clipboard {
        Clipboard {
            format: format.into(),
            content: value.as_bytes().to_vec().into(),
            ..Default::default()
        }
    }

    fn compressed(format: ClipboardFormat, value: &str) -> Clipboard {
        Clipboard {
            compress: true,
            content: compress(value.as_bytes()).unwrap().into(),
            ..item(format, "")
        }
    }

    #[test]
    fn the_limit_counts_utf16_and_utf8() {
        use ClipboardFormat::Text;
        // One byte in UTF-8 and two in UTF-16.
        assert!(admit_peer_clip(&[item(Text, &"a".repeat(TEXT_LIMIT))]).is_ok());
        assert_eq!(
            admit_peer_clip(&[item(Text, &"a".repeat(TEXT_LIMIT + 1))]),
            Err(PeerClipRefusal::TooLarge)
        );
        // Three bytes in UTF-8 and two in UTF-16.
        let limit = (MAX_CLIP_BYTES - CLIP_OVERHEAD_BYTES) / 3;
        assert!(admit_peer_clip(&[item(Text, &"\u{4e2d}".repeat(limit))]).is_ok());
        assert_eq!(
            admit_peer_clip(&[item(Text, &"\u{4e2d}".repeat(limit + 1))]),
            Err(PeerClipRefusal::TooLarge)
        );
        // Four bytes in either.
        assert_eq!(clip_bytes("\u{1f600}", None), CLIP_OVERHEAD_BYTES + 4);
    }

    #[test]
    fn text_and_html_share_the_limit() {
        use ClipboardFormat::{Html, Text};
        let half = "a".repeat(TEXT_LIMIT / 2);
        let fits = [item(Text, &half), item(Html, &half)];
        assert_eq!(
            admit_peer_clip(&fits),
            Ok((half.clone(), Some(half.clone())))
        );
        let exceeds = [item(Text, &half), item(Html, &(half.clone() + "a"))];
        assert_eq!(admit_peer_clip(&exceeds), Err(PeerClipRefusal::TooLarge));
        // Nothing is cut or left out to make a clip fit.
        let text_fits = [item(Text, "a"), item(Html, &"a".repeat(TEXT_LIMIT))];
        assert_eq!(admit_peer_clip(&text_fits), Err(PeerClipRefusal::TooLarge));
    }

    #[test]
    fn a_compressed_clip_has_the_same_limit() {
        use ClipboardFormat::Text;
        let fits = "a".repeat(TEXT_LIMIT);
        assert_eq!(
            admit_peer_clip(&[compressed(Text, &fits)]),
            Ok((fits, None))
        );
        for length in [TEXT_LIMIT + 1, MAX_CLIP_BYTES + 1, 8 * MAX_CLIP_BYTES] {
            assert_eq!(
                admit_peer_clip(&[compressed(Text, &"a".repeat(length))]),
                Err(PeerClipRefusal::TooLarge)
            );
        }
        let malformed = Clipboard {
            compress: true,
            ..item(Text, "not a zstd frame")
        };
        assert!(matches!(
            admit_peer_clip(&[malformed]),
            Err(PeerClipRefusal::Invalid(_))
        ));
    }

    #[test]
    fn only_text_and_its_html_are_used() {
        use ClipboardFormat::{Html, ImagePng, Rtf, Text};
        let clip = [
            item(ImagePng, "png"),
            item(Rtf, "rtf"),
            item(Text, ""),
            item(Text, "first"),
            item(Text, "second"),
            item(Html, ""),
        ];
        assert_eq!(admit_peer_clip(&clip), Ok(("first".to_owned(), None)));
        assert_eq!(
            admit_peer_clip(&[item(Html, "<b>")]),
            Err(PeerClipRefusal::NoText)
        );
        assert_eq!(admit_peer_clip(&[]), Err(PeerClipRefusal::NoText));
        let invalid = Clipboard {
            content: vec![0xff].into(),
            ..item(Text, "")
        };
        assert!(matches!(
            admit_peer_clip(&[invalid]),
            Err(PeerClipRefusal::Invalid(_))
        ));
    }

    #[test]
    fn notices_are_rare_however_many_clips_are_refused() {
        let start = Instant::now();
        let mut last = None;
        let shown = (0..120)
            .filter(|second| notice_is_due(&mut last, start + Duration::from_secs(*second)))
            .collect::<Vec<_>>();
        assert_eq!(shown, [0, 30, 60, 90]);
    }
}
