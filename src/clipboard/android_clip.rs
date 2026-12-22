//! Bounds what a peer may put on Android's clipboard, and how often the user hears about a refusal.

use hbb_common::{
    compress::try_decompress_with_limit,
    message_proto::{Clipboard, ClipboardFormat},
};
use std::{
    io,
    time::{Duration, Instant},
};

/// More than this can never go to Android's clipboard.
///
/// The clip crosses Binder whole, and all transactions into one process share a buffer of 1 MiB less
/// two pages. Whether a smaller clip fits depends on the others, so Android decides: a clip that does
/// not fit makes `setPrimaryClip` throw, which the caller handles.
const MAX_CLIP_BYTES: usize = 1024 * 1024;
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

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PeerClip {
    pub text: String,
    /// The same text with its formatting, if there is any and both fit.
    pub html: Option<String>,
    pub sensitive: bool,
}

/// The text of a peer's clip. It comes whole or not at all.
pub(crate) fn admit_peer_clip(clipboards: &[Clipboard]) -> Result<PeerClip, PeerClipRefusal> {
    let text = first_part(clipboards, ClipboardFormat::Text)?.ok_or(PeerClipRefusal::NoText)?;
    if clip_bytes(&text) > MAX_CLIP_BYTES {
        return Err(PeerClipRefusal::TooLarge);
    }
    // The formatting is an addition. The text must arrive without it if it does not fit or is broken.
    let html = first_part(clipboards, ClipboardFormat::Html)
        .unwrap_or_else(|refusal| {
            hbb_common::log::warn!("leaving out the formatting of a peer's clip: {refusal}");
            None
        })
        .filter(|html| clip_bytes(&text).saturating_add(clip_bytes(html)) <= MAX_CLIP_BYTES);
    Ok(PeerClip {
        text,
        html,
        sensitive: clipboards.iter().any(|clipboard| clipboard.sensitive),
    })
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

/// The size of a string in a Binder transaction. Since Android 11 `ClipData` writes its strings with
/// `Parcel.writeString8`: as UTF-8, but with two bytes for a zero character.
fn clip_bytes(part: &str) -> usize {
    part.len() + part.bytes().filter(|byte| *byte == 0).count()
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

    fn admitted(text: &str, html: Option<&str>) -> Result<PeerClip, PeerClipRefusal> {
        Ok(PeerClip {
            text: text.to_owned(),
            html: html.map(str::to_owned),
            sensitive: false,
        })
    }

    #[test]
    fn only_text_that_can_never_fit_is_refused() {
        use ClipboardFormat::Text;
        for form in [item, compressed] {
            for (text, length) in [("a", MAX_CLIP_BYTES), ("\u{4e2d}", MAX_CLIP_BYTES / 3)] {
                let fits = text.repeat(length);
                assert_eq!(admit_peer_clip(&[form(Text, &fits)]), admitted(&fits, None));
                let exceeds = text.repeat(length + 1);
                assert_eq!(
                    admit_peer_clip(&[form(Text, &exceeds)]),
                    Err(PeerClipRefusal::TooLarge)
                );
            }
        }
        assert_eq!(
            admit_peer_clip(&[compressed(Text, &"a".repeat(8 * MAX_CLIP_BYTES))]),
            Err(PeerClipRefusal::TooLarge)
        );
        assert_eq!(clip_bytes("\u{1f600}"), 4);
        assert_eq!(clip_bytes("a\0b"), 4);
    }

    #[test]
    fn the_text_arrives_whole_when_its_formatting_does_not_fit() {
        use ClipboardFormat::{Html, Text};
        let half = "a".repeat(MAX_CLIP_BYTES / 2);
        assert_eq!(
            admit_peer_clip(&[item(Text, &half), item(Html, &half)]),
            admitted(&half, Some(&half))
        );
        let malformed = Clipboard {
            compress: true,
            ..item(Html, "not a zstd frame")
        };
        for html in [
            item(Html, &(half.clone() + "a")),
            item(Html, &"a".repeat(MAX_CLIP_BYTES + 1)),
            compressed(Html, &"a".repeat(8 * MAX_CLIP_BYTES)),
            malformed,
        ] {
            assert_eq!(
                admit_peer_clip(&[item(Text, &half), html]),
                admitted(&half, None)
            );
        }
    }

    #[test]
    fn the_mark_of_a_sensitive_clip_is_kept() {
        let marked = Clipboard {
            sensitive: true,
            ..item(ClipboardFormat::Text, "password")
        };
        let clip = admit_peer_clip(&[marked]).unwrap();
        assert!(clip.sensitive);
        assert_eq!(clip.text, "password");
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
        assert_eq!(admit_peer_clip(&clip), admitted("first", None));
        assert_eq!(
            admit_peer_clip(&[item(Html, "<b>")]),
            Err(PeerClipRefusal::NoText)
        );
        assert_eq!(admit_peer_clip(&[]), Err(PeerClipRefusal::NoText));
        for invalid in [
            Clipboard {
                content: vec![0xff].into(),
                ..item(Text, "")
            },
            Clipboard {
                compress: true,
                ..item(Text, "not a zstd frame")
            },
        ] {
            assert!(matches!(
                admit_peer_clip(&[invalid]),
                Err(PeerClipRefusal::Invalid(_))
            ));
        }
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
