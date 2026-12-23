#[cfg(not(target_os = "android"))]
use arboard::{ClipboardData, ClipboardFormat};
// R-X13 (§8): arboard LinuxClipboardKind/SetExtLinux were used only by the removed
// set_with_owner_marker_for_linux (Wayland uinput clipboard-paste SET) — import dropped.
use hbb_common::{log, message_proto::*};
#[cfg(not(target_os = "android"))]
use hbb_common::{bail, ResultType};
#[cfg(not(target_os = "android"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_os = "android"))]
pub(crate) mod age;
#[cfg(any(target_os = "android", test))]
mod android_clip;
#[cfg(target_os = "android")]
pub(crate) mod android_host;
#[cfg(target_os = "android")]
pub(crate) mod android_viewer;
#[cfg(any(target_os = "android", test))]
pub(crate) mod clipboard_session;
pub(crate) mod gate;
pub(crate) mod limits;
#[cfg(any(target_os = "android", test))]
mod phone_clip;
#[cfg(any(target_os = "android", test))]
mod viewer_clip;
pub(crate) mod wire;
#[cfg(not(target_os = "android"))]
mod updates;
#[cfg(not(target_os = "android"))]
mod write_owner;
#[cfg(not(target_os = "android"))]
pub(crate) use write_owner::{
    ClipboardWriteOwner, ClipboardWriter, ViewerClipboardPermission,
    ViewerClipboardPermissionRevision,
};
#[cfg(not(target_os = "android"))]
use write_owner::ClipboardWriteRequest;
#[cfg(all(test, target_os = "linux"))]
mod write_native_tests;
#[cfg(all(test, target_os = "linux"))]
mod write_permission_native_tests;
#[cfg(all(test, target_os = "linux"))]
mod write_screenshot_native_tests;
#[cfg(all(test, target_os = "linux", feature = "unix-file-copy-paste"))]
pub(crate) mod file_exchange_tests;
#[cfg(not(target_os = "android"))]
use limits::{
    clipboard_content_for_native, native_clipboard_payload_within_limit,
    sanitize_multi_clipboards_for_native_proto, CLIPBOARD_FORMAT_EXCEL_XML_SPREADSHEET,
    MAX_NATIVE_CLIPBOARD_ITEMS, MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES,
    MAX_NATIVE_CLIPBOARD_SPECIAL_NAME_BYTES, MAX_NATIVE_CLIPBOARD_TOTAL_BYTES,
};
#[cfg(not(target_os = "android"))]
use std::sync::{
    mpsc::{self, SyncSender},
    OnceLock,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub const CLIPBOARD_NAME: &'static str = "clipboard";
#[cfg(feature = "unix-file-copy-paste")]
pub const FILE_CLIPBOARD_NAME: &'static str = "file-clipboard";
pub const CLIPBOARD_INTERVAL: u64 = 333;

// This format is used to store the flag in the clipboard.
const RUSTDESK_CLIPBOARD_OWNER_FORMAT: &'static str = "dyn.com.rustdesk.owner";
/// When it was copied, see `age::mark`. The starter of the viewer in a single file reads it, too.
#[cfg(not(target_os = "android"))]
const COPIED_FORMAT: &str = "dyn.com.rustdesk.copied";

#[cfg(not(target_os = "android"))]
enum ClipboardUpdateRequest {
    SetMulti {
        multi_clipboards: Vec<Clipboard>,
        side: ClipboardSide,
        owner: ClipboardWriteRequest,
    },
    SetScreenshot {
        png: bytes::Bytes,
        completion: SyncSender<Result<(), String>>,
    },
    /// The clipboard could not be opened: this goes there as soon as it can, unless something else has
    /// got there since.
    Held {
        data: Vec<ClipboardData>,
        side: ClipboardSide,
        owner: ClipboardWriteRequest,
        before: u32,
    },
    /// Runs when everything before it is done.
    Then(Box<dyn FnOnce() + Send>),
    #[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
    SetFiles {
        files: Vec<String>,
        side: ClipboardSide,
    },
    #[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
    TryEmptyFiles { side: ClipboardSide, conn_id: i32 },
}

#[cfg(not(target_os = "android"))]
impl ClipboardUpdateRequest {
    /// Whether it puts something new on the clipboard.
    fn is_copy(&self) -> bool {
        match self {
            Self::SetMulti { .. } | Self::SetScreenshot { .. } | Self::Held { .. } => true,
            #[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
            Self::SetFiles { .. } => true,
            #[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
            Self::TryEmptyFiles { .. } => false,
            Self::Then(_) => false,
        }
    }

    /// A newer copy takes its place, as if it had been set just before that one.
    fn replaced(&self) {
        if let Self::SetScreenshot { completion, .. } = self {
            if completion.send(Ok(())).is_err() {
                log::debug!("screenshot caller retired before a newer copy");
            }
        }
    }

    /// Whether both remove the files of the same connection.
    fn is_same_removal(&self, _other: &Self) -> bool {
        #[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
        if let (
            Self::TryEmptyFiles { side, conn_id },
            Self::TryEmptyFiles { side: other_side, conn_id: other_id },
        ) = (self, _other)
        {
            return side == other_side && conn_id == other_id;
        }
        false
    }
}

/// The peer has copied files. An older clip must not replace them, not even one that is just being
/// decoded.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub(crate) fn files_were_copied() {
    CLIPBOARD_UPDATES.drop_copies();
}

#[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
fn is_linux_file_clipboard_url_for_side(file: &str, side: ClipboardSide) -> bool {
    if file.as_bytes().contains(&0) {
        return false;
    }
    let exclude_path =
        clipboard::platform::unix::fuse::get_exclude_paths(side == ClipboardSide::Client);
    let prefix = exclude_path.as_str();
    let Some(relative) = file
        .strip_prefix(prefix)
        .and_then(|value| value.strip_prefix('/'))
    else {
        return false;
    };
    if relative.is_empty() {
        return false;
    }
    !relative
        .split('/')
        .any(|component| component.is_empty() || component == "." || component == "..")
}

/// Files of another computer that we once put here ourselves and that have gone with their session. Plasma brings the last entry of
/// its clipboard back when it starts, without our mark. While they are still there, somebody may have copied them by hand.
#[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
pub fn is_file_url_set_by_rustdesk(files: &Vec<String>) -> bool {
    are_gone_files_of_ours(files, |file| std::fs::symlink_metadata(file).is_ok())
}

#[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
fn are_gone_files_of_ours(files: &[String], exists: impl Fn(&str) -> bool) -> bool {
    let is_ours = |file: &str| {
        [ClipboardSide::Host, ClipboardSide::Client].into_iter().any(|side| is_linux_file_clipboard_url_for_side(file, side))
    };
    !files.is_empty() && files.iter().all(|file| is_ours(file) && !exists(file))
}

#[cfg(all(test, target_os = "linux", feature = "unix-file-copy-paste"))]
#[test]
fn only_files_of_an_ended_session_are_no_news() {
    let old = [ClipboardSide::Host, ClipboardSide::Client]
        .map(|side| format!("{}/letter.txt", clipboard::platform::unix::fuse::get_exclude_paths(side == ClipboardSide::Client)));
    assert!(are_gone_files_of_ours(&old, |_| false));
    // Copied by hand out of the folder while they are there.
    assert!(!are_gone_files_of_ours(&old, |_| true));
    assert!(!are_gone_files_of_ours(&old, |file| file == old[0]));
    assert!(!are_gone_files_of_ours(&["/home/owner/letter.txt".to_owned()], |_| false));
    assert!(!are_gone_files_of_ours(&[], |_| false));
}

#[cfg(not(target_os = "android"))]
lazy_static::lazy_static! {
    static ref ARBOARD_MTX: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    // For updating in server and getting content in cm.
    // Clipboard on Linux is "server--clients" mode.
    // The clipboard content is owned by the server and passed to the clients when requested.
    // Plain text is the only exception, it does not require the server to be present.
    static ref CLIPBOARD_CTX: Arc<Mutex<Option<ClipboardContext>>> = Arc::new(Mutex::new(None));
}

#[cfg(not(target_os = "android"))]
static CLIPBOARD_UPDATES: updates::Updates = updates::Updates::new();

/// The thread that sets the native clipboard, once it was needed.
#[cfg(not(target_os = "android"))]
static CLIPBOARD_UPDATER: OnceLock<Result<(), String>> = OnceLock::new();

#[cfg(not(target_os = "android"))]
const CLIPBOARD_GET_MAX_RETRY: usize = 3;
#[cfg(not(target_os = "android"))]
const CLIPBOARD_GET_RETRY_INTERVAL_DUR: Duration = Duration::from_millis(33);

/// The format, and its data, with which an app on this system asks clipboard histories not to keep a
/// clip.
#[cfg(target_os = "windows")]
const SENSITIVE_MARK: (&str, &[u8]) = ("ExcludeClipboardContentFromMonitorProcessing", &[0; 4]);
#[cfg(target_os = "macos")]
const SENSITIVE_MARK: (&str, &[u8]) = ("org.nspasteboard.ConcealedType", b"1");
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
const SENSITIVE_MARK: (&str, &[u8]) = ("x-kde-passwordManagerHint", b"secret");

/// What the viewer in a single file has put there. By this, the starter knows at the end what it has to remove
/// (libs/portable/src/viewer_starter.rs).
#[cfg(not(target_os = "android"))]
fn viewer_file_mark() -> ClipboardData {
    ClipboardData::Special(("RustDesk Viewer".to_owned(), vec![1]))
}

/// In the order in which they are read. One read keeps a limited amount, and the picture of a
/// copied spreadsheet must not take the room of its cells.
#[cfg(not(target_os = "android"))]
const SUPPORTED_FORMATS: &[ClipboardFormat] = &[
    ClipboardFormat::Special(SENSITIVE_MARK.0),
    #[cfg(feature = "unix-file-copy-paste")]
    ClipboardFormat::FileUrl,
    ClipboardFormat::Text,
    ClipboardFormat::Special(CLIPBOARD_FORMAT_EXCEL_XML_SPREADSHEET),
    ClipboardFormat::Html,
    ClipboardFormat::ImageSvg,
    ClipboardFormat::Rtf,
    ClipboardFormat::ImageRgba,
    ClipboardFormat::ImagePng,
];

/// The order in which items are sent. The receiver offers them to its programs in this order, and
/// some programs take the first one that they know.
#[cfg(not(target_os = "android"))]
fn sending_order(item: &ClipboardData) -> usize {
    match item {
        ClipboardData::Text(_) => 0,
        ClipboardData::Html(_) => 1,
        ClipboardData::Rtf(_) => 2,
        ClipboardData::Image(arboard::ImageData::Rgba(_)) => 3,
        ClipboardData::Image(arboard::ImageData::Png(_)) => 4,
        ClipboardData::Image(arboard::ImageData::Svg(_)) => 5,
        _ => 6,
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod reading_order_tests {
    use super::*;
    use arboard::ImageData;

    #[test]
    fn pixels_are_made_from_a_png_that_came_alone() {
        let image = |data| arboard::ImageRgba { width: 2, height: 1, bytes: data };
        let pixels = vec![1, 2, 3, 4, 5, 6, 7, 8];
        let mut png = Vec::new();
        repng::encode(&mut png, 2, 1, &pixels).unwrap();
        let text = ClipboardData::Text("text".to_owned());
        let png = ClipboardData::Image(ImageData::png(png.into()));

        let mut data = vec![text.clone(), png.clone()];
        add_pixels_of_png(&mut data);
        assert_eq!(data.len(), 3);
        assert!(matches!(&data[1], ClipboardData::Image(ImageData::Rgba(made))
            if made.bytes[..] == pixels[..] && (made.width, made.height) == (2, 1)));
        // Nothing is added to pixels that came along, or for a file that is no PNG.
        for mut data in [
            vec![ClipboardData::Image(ImageData::Rgba(image(pixels.clone().into()))), png],
            vec![text, ClipboardData::Image(ImageData::png(vec![0; 9].into()))],
        ] {
            add_pixels_of_png(&mut data);
            assert_eq!(data.len(), 2);
        }
    }

    #[test]
    fn only_our_own_mark_makes_a_clipboard_ours() {
        for side in [ClipboardSide::Host, ClipboardSide::Client] {
            assert!(side.is_owner(&ClipboardSide::Host.get_owner_data()));
            assert!(side.is_owner(&ClipboardSide::Client.get_owner_data()));
            assert!(side.is_owner(&[1, 0, 0, 0]));
            for foreign in [&b""[..], b"abc", b"a", &[0], &[3], &[1, 1], &[0, 1]] {
                assert!(!side.is_owner(foreign), "{foreign:?}");
            }
        }
    }

    #[test]
    fn pictures_are_read_last_and_items_are_sent_in_the_usual_order() {
        let read = SUPPORTED_FORMATS.iter().map(|format| match format {
            ClipboardFormat::Text => ClipboardData::Text(String::new()),
            ClipboardFormat::Html => ClipboardData::Html(String::new()),
            ClipboardFormat::Rtf => ClipboardData::Rtf(String::new()),
            ClipboardFormat::ImageRgba => ClipboardData::Image(ImageData::rgba(1, 1, vec![0; 4].into())),
            ClipboardFormat::ImagePng => ClipboardData::Image(ImageData::png(vec![0].into())),
            ClipboardFormat::ImageSvg => ClipboardData::Image(ImageData::svg(String::new())),
            ClipboardFormat::Special(name) => ClipboardData::Special((name.to_string(), vec![0])),
            _ => ClipboardData::None,
        });
        let mut items: Vec<_> =
            read.filter(|item| !matches!(item, ClipboardData::None)).collect();
        assert!(matches!(
            items[items.len() - 2..],
            [ClipboardData::Image(ImageData::Rgba(_)), ClipboardData::Image(ImageData::Png(_))]
        ));
        items.sort_by_key(sending_order);
        assert!(matches!(
            items[..],
            [
                ClipboardData::Text(_),
                ClipboardData::Html(_),
                ClipboardData::Rtf(_),
                ClipboardData::Image(ImageData::Rgba(_)),
                ClipboardData::Image(ImageData::Png(_)),
                ClipboardData::Image(ImageData::Svg(_)),
                ClipboardData::Special(_),
                ClipboardData::Special(_),
            ]
        ));
    }
}

/// The newest copy that the viewer has sent to all sessions, or got from one.
#[cfg(not(target_os = "android"))]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct NewestCopy {
    /// Another copy has another number.
    pub(crate) number: u64,
    /// The session that brought it, or nothing if it was made on this computer.
    pub(crate) session: Option<u64>,
}

#[cfg(not(target_os = "android"))]
static NEWEST_COPY: Mutex<NewestCopy> = Mutex::new(NewestCopy { number: 0, session: None });

#[cfg(not(target_os = "android"))]
pub(crate) fn newest_copy() -> NewestCopy {
    *NEWEST_COPY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Notes a copy that the listener has found, or that a session has brought.
#[cfg(not(target_os = "android"))]
pub(crate) fn found_copy(session: Option<u64>) {
    let mut newest = NEWEST_COPY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *newest = NewestCopy { number: newest.number + 1, session };
}

/// Whether RustDesk itself has put on the clipboard what is there now. This reads nothing.
#[cfg(not(target_os = "android"))]
pub(crate) fn is_set_by_us(ctx: &mut Option<ClipboardContext>) -> bool {
    if ctx.is_none() {
        *ctx = ClipboardContext::new().ok();
    }
    ctx.as_mut()
        .is_some_and(|ctx| ctx.inner.is_set_by_us(RUSTDESK_CLIPBOARD_OWNER_FORMAT))
}

/// Whether the clip is files of another computer. They come without a mark of ours, but a window of ours offers them:
/// that of the viewer, or that of the connection manager, which works for the host. The host runs as the system, and
/// sees the window but no files. Our other windows only copy text.
#[cfg(target_os = "windows")]
fn are_files_by_us() -> bool {
    use winapi::um::winuser::{GetClipboardOwner, GetWindowThreadProcessId, IsClipboardFormatAvailable, CF_UNICODETEXT};
    let mut process = 0;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            return false;
        }
        GetWindowThreadProcessId(GetClipboardOwner(), &mut process);
    }
    process != 0 && crate::ipc::runs_our_program(process)
}

/// What a program of ours has noted about its clip. Another clip has no such mark, and is not read.
#[cfg(not(target_os = "android"))]
fn read_mark(ctx: &mut Option<ClipboardContext>) -> Option<Vec<u8>> {
    if ctx.is_none() {
        *ctx = ClipboardContext::new().ok();
    }
    let read = ctx.as_mut()?.inner.get_formats(&[ClipboardFormat::Special(COPIED_FORMAT)]).ok()?;
    read.into_iter().find_map(|item| match item {
        ClipboardData::Special((format, mark)) if format == COPIED_FORMAT => Some(mark),
        _ => None,
    })
}

/// Whether nothing is on the clipboard. This reads nothing.
#[cfg(not(any(target_os = "android", target_os = "linux")))]
fn is_empty(ctx: &mut Option<ClipboardContext>) -> bool {
    if ctx.is_none() {
        *ctx = ClipboardContext::new().ok();
    }
    ctx.as_mut().is_some_and(|ctx| ctx.inner.is_empty())
}

#[cfg(not(target_os = "android"))]
pub fn check_clipboard(
    ctx: &mut Option<ClipboardContext>,
    side: ClipboardSide,
    force: bool,
) -> Option<Message> {
    let (msg, _) = read_clipboard_message(ctx, side, force)?;
    found_copy(None);
    Some(msg)
}

/// The clip that is here, whoever has copied it, for a viewer that asks for it.
#[cfg(not(any(target_os = "android", target_os = "windows")))]
pub(crate) fn read_for_viewer(ctx: &mut Option<ClipboardContext>) -> Option<Message> {
    read_clipboard_message(ctx, ClipboardSide::Host, true).map(|(msg, _)| msg)
}

/// What only programs with the same clipboard have in common. Each user who is logged in has one. Windows counts its
/// changes, and on Linux it is the socket of the desktop.
#[cfg(target_os = "windows")]
fn same_clipboard() -> Option<String> {
    Some(unsafe { winapi::um::winuser::GetClipboardSequenceNumber() }.to_string())
}

#[cfg(target_os = "linux")]
fn same_clipboard() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let socket = match variable("WAYLAND_DISPLAY") {
        // A full path stands for itself.
        Some(name) => std::path::PathBuf::from(variable("XDG_RUNTIME_DIR")?).join(name),
        None => socket_of_x11(variable("DISPLAY")?.to_str()?)?,
    };
    let socket = std::fs::metadata(socket).ok()?;
    Some(format!("{}:{}:{}", socket.dev(), socket.ino(), socket.ctime()))
}

/// Of a display on this computer, like `:0` or `:0.0`.
#[cfg(target_os = "linux")]
fn socket_of_x11(display: &str) -> Option<std::path::PathBuf> {
    let number: u16 = display.strip_prefix(':')?.split('.').next()?.parse().ok()?;
    Some(format!("/tmp/.X11-unix/X{number}").into())
}

/// What this host tells a viewer on the same computer: since when the clip is there. It runs from the login on, and a
/// viewer mostly from the moment in which its user wants to connect. Neither Windows nor Wayland says it, and on X11
/// not every program does.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn told_mark() -> Option<String> {
    #[cfg(not(target_os = "macos"))]
    return Some(format!("{} {}", same_clipboard()?, crate::encode64(age::mark_of_clip()?)));
    #[cfg(target_os = "macos")]
    None
}

/// What the host on this computer says, if it means the same clipboard.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn ask_host_for_mark() -> Option<Vec<u8>> {
    if crate::common::is_server() {
        return None;
    }
    let told = crate::ipc::get_config(crate::ipc::CLIP_MARK_CONFIG_NAME).ok()??;
    let (clipboard, mark) = told.split_once(' ')?;
    (same_clipboard()? == clipboard).then(|| crate::decode64(mark).ok()).flatten()
}

/// Whether nothing is on the clipboard. Not for the host itself, see `has_local_files`.
#[cfg(target_os = "windows")]
pub(crate) fn has_nothing() -> bool { is_empty(&mut None) }

/// Whether files of this computer are on the clipboard. This reads nothing. The host itself must not ask: it runs as
/// the system, and to that Windows shows a clipboard with files as an empty one. Its connection manager can.
#[cfg(target_os = "windows")]
pub(crate) fn has_local_files() -> bool {
    use winapi::um::winuser::{IsClipboardFormatAvailable, CF_HDROP};
    unsafe { IsClipboardFormatAvailable(CF_HDROP) != 0 }
}

#[cfg(target_os = "linux")]
pub fn peek_clipboard(
    ctx: &mut Option<ClipboardContext>,
    side: ClipboardSide,
    force: bool,
) -> Option<Message> {
    let (msg, _) = read_clipboard_message(ctx, side, force)?;
    Some(msg)
}

#[cfg(not(target_os = "android"))]
fn read_clipboard_message(
    ctx: &mut Option<ClipboardContext>,
    side: ClipboardSide,
    force: bool,
) -> Option<(Message, MultiClipboards)> {
    if ctx.is_none() {
        *ctx = ClipboardContext::new().ok();
    }
    let ctx2 = ctx.as_mut()?;
    let changes = clipboard_listener::changes();
    match ctx2.get(side, force) {
        Ok(content) => {
            if !content.is_empty() {
                let mut msg = Message::new();
                let clipboards = match proto::create_multi_clipboards(content) {
                    Ok(clipboards) => clipboards,
                    Err(err) => {
                        log::warn!("Clipboard compression failed: {err}");
                        return None;
                    }
                };
                // It took a while to read and compress a large picture. If something else was copied
                // since, the listener comes again, and this clip must not follow that one.
                if !force && clipboard_listener::changes() != changes {
                    return None;
                }
                msg.set_multi_clipboards(clipboards.clone());
                return Some((msg, clipboards));
            }
        }
        Err(e) => {
            log::error!("Failed to get clipboard content. {}", e);
        }
    }
    None
}

#[cfg(all(feature = "unix-file-copy-paste", target_os = "macos"))]
pub fn is_file_url_set_by_rustdesk(url: &Vec<String>) -> bool {
    if url.len() != 1 {
        return false;
    }
    url.iter()
        .next()
        .map(|s| {
            for prefix in &["file:///tmp/.rustdesk_", "//tmp/.rustdesk_"] {
                if s.starts_with(prefix) {
                    return s[prefix.len()..].parse::<uuid::Uuid>().is_ok();
                }
            }
            false
        })
        .unwrap_or(false)
}

#[cfg(feature = "unix-file-copy-paste")]
pub fn check_clipboard_files(
    ctx: &mut Option<ClipboardContext>,
    side: ClipboardSide,
    force: bool,
) -> Option<Vec<String>> {
    if ctx.is_none() {
        *ctx = ClipboardContext::new().ok();
    }
    let ctx2 = ctx.as_mut()?;
    match ctx2.get_files(side, force) {
        Ok(Some(urls)) => {
            if !urls.is_empty() {
                return Some(urls);
            }
        }
        Err(e) => {
            log::error!("Failed to get clipboard file urls. {}", e);
        }
        _ => {}
    }
    None
}

#[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
pub fn update_clipboard_files(files: Vec<String>, side: ClipboardSide) {
    if !files.is_empty() {
        enqueue_clipboard_update(
            ClipboardUpdateRequest::SetFiles { files, side },
        );
    }
}

#[cfg(test)]
mod native_clipboard_limit_tests {
    use super::{
        native_clipboard_payload_within_limit, sanitize_multi_clipboards_for_native_proto,
        CLIPBOARD_FORMAT_EXCEL_XML_SPREADSHEET, MAX_NATIVE_CLIPBOARD_ITEMS,
        MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES, MAX_NATIVE_CLIPBOARD_SPECIAL_NAME_BYTES,
        MAX_NATIVE_CLIPBOARD_TOTAL_BYTES, RUSTDESK_CLIPBOARD_OWNER_FORMAT,
    };
    use hbb_common::message_proto::{Clipboard, ClipboardFormat};

    #[cfg(target_os = "linux")]
    #[test]
    fn the_mark_of_a_sensitive_clip_crosses_from_one_native_clipboard_to_another() {
        use super::ClipboardData;
        let text = || ClipboardData::Text("password".to_owned());
        let html = || ClipboardData::Html("<b>password</b>".to_owned());
        let mark = |data: &[u8]| {
            let format = "x-kde-passwordManagerHint".to_owned();
            ClipboardData::Special((format, data.to_vec()))
        };
        for (sensitive, copied, expected) in [
            (false, vec![text(), html()], vec![text(), html()]),
            (true, vec![mark(b"secret"), text(), html()], vec![text(), html(), mark(b"secret")]),
            // The program answers a request for any format with its text.
            (false, vec![mark(b"password"), text(), html()], vec![text(), html()]),
        ] {
            let sent = super::proto::create_multi_clipboards(copied).unwrap();
            assert_eq!(sent.clipboards.len(), 2);
            assert!(sent.clipboards.iter().all(|clip| clip.sensitive == sensitive));
            let received = sanitize_multi_clipboards_for_native_proto(sent.clipboards).unwrap();
            let pasted = super::native_clipboard_data_from_multi_clipboards(received.clipboards);
            assert_eq!(format!("{pasted:?}"), format!("{expected:?}"));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_display_of_another_computer_has_no_socket_here() {
        for (display, socket) in [(":0", Some("/tmp/.X11-unix/X0")), (":15.0", Some("/tmp/.X11-unix/X15")),
            ("localhost:10.0", None), ("", None), (":", None), (":../../run/x", None)] {
            assert_eq!(super::socket_of_x11(display), socket.map(Into::into), "{display}");
        }
    }

    /// Only one test at a time can use the clipboard of Windows.
    #[cfg(target_os = "windows")]
    static REAL_CLIPBOARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Two viewers of one host: what the first one has brought is the newest copy for the second one, if it asks.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_viewer_that_asks_gets_what_another_one_has_brought() {
        let _turn = REAL_CLIPBOARD.lock().unwrap();
        let text = vec![super::ClipboardData::Text("of the first viewer".to_owned())];
        super::set_native_clipboard_data(text, super::ClipboardSide::Host).unwrap();
        assert!(super::check_clipboard_cm(false).unwrap().clipboards.is_empty(), "nobody has copied anything here");
        let clips = super::check_clipboard_cm(true).unwrap().clipboards;
        assert!(matches!(&clips[..], [clip] if clip.format.enum_value() == Ok(ClipboardFormat::Text)), "{clips:?}");
    }

    /// The window belongs to this program. Nobody else gets the clipboard meanwhile, because it stays open.
    #[cfg(target_os = "windows")]
    #[test]
    fn files_of_another_computer_are_known_by_the_window_that_offers_them() {
        let _turn = REAL_CLIPBOARD.lock().unwrap();
        use std::ptr::null_mut;
        use winapi::um::winuser::*;
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let begin = |owner| {
            let is_open = (0..200).any(|_| unsafe { OpenClipboard(owner) } != 0
                || { std::thread::sleep(std::time::Duration::from_millis(20)); false });
            assert!(is_open && unsafe { EmptyClipboard() } != 0);
        };
        unsafe {
            let files = RegisterClipboardFormatW(wide("FileGroupDescriptorW").as_ptr());
            let window = CreateWindowExW(0, wide("STATIC").as_ptr(), null_mut(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(),
                null_mut(), null_mut());
            assert!(files != 0 && !window.is_null());
            // As files are offered: they are only made when somebody pastes.
            begin(window);
            SetClipboardData(files, null_mut());
            assert!(super::are_files_by_us());
            // A viewer beside this program has brought them. They are not older than the clip before, and perhaps not new.
            assert_eq!(super::clipboard_listener::change_by_somebody(|_| None), super::age::Change::TakenOver);
            // Copied from a field of our window.
            SetClipboardData(CF_UNICODETEXT, null_mut());
            assert!(!super::are_files_by_us());
            CloseClipboard();
            begin(null_mut());
            SetClipboardData(files, null_mut());
            assert!(!super::are_files_by_us());
            CloseClipboard();
            DestroyWindow(window);
        }
    }

    /// The password manager empties the clipboard after some seconds.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_secret_that_is_taken_back_does_not_stay_on_the_other_computer() {
        use super::{wire, ClipboardData};
        use hbb_common::message_proto::Message;
        let empty = || ClipboardData::Text(String::new());
        let mark = || ClipboardData::Special((super::SENSITIVE_MARK.0.to_owned(), super::SENSITIVE_MARK.1.to_vec()));
        let mut data = vec![empty()];
        super::drop_empty_text(&mut data);
        assert!(data.is_empty());
        let mut data = vec![mark(), empty()];
        super::drop_empty_text(&mut data);
        let mut message = Message::new();
        message.set_multi_clipboards(super::proto::create_multi_clipboards(data).unwrap());
        assert!(wire::is_taken_back(&message) && wire::brings_copy(&message));
        let received = sanitize_multi_clipboards_for_native_proto(message.take_multi_clipboards().clipboards).unwrap();
        let there = super::native_clipboard_data_from_multi_clipboards(received.clipboards);
        assert_eq!(format!("{there:?}"), format!("{:?}", [empty(), mark()]));
        let secret = vec![mark(), ClipboardData::Text("password".to_owned())];
        message.set_multi_clipboards(super::proto::create_multi_clipboards(secret).unwrap());
        assert!(!wire::is_taken_back(&message));
    }

    #[test]
    fn accepts_bounded_text_payload() {
        assert!(native_clipboard_payload_within_limit(
            ClipboardFormat::Text,
            0,
            0,
            MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES
        ));
    }

    #[test]
    fn rejects_payload_over_native_clipboard_cap() {
        assert!(!native_clipboard_payload_within_limit(
            ClipboardFormat::Text,
            0,
            0,
            MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES + 1
        ));
    }

    #[test]
    fn rejects_rgba_with_invalid_dimensions_or_length() {
        assert!(native_clipboard_payload_within_limit(
            ClipboardFormat::ImageRgba,
            2,
            3,
            2 * 3 * 4
        ));
        assert!(!native_clipboard_payload_within_limit(
            ClipboardFormat::ImageRgba,
            2,
            3,
            2 * 3 * 4 - 1
        ));
        assert!(!native_clipboard_payload_within_limit(
            ClipboardFormat::ImageRgba,
            0,
            3,
            0
        ));
    }

    #[test]
    fn rejects_too_many_clipboard_items_before_native_handoff() {
        let clips = (0..=MAX_NATIVE_CLIPBOARD_ITEMS)
            .map(|_| Clipboard {
                content: vec![b'a'].into(),
                format: ClipboardFormat::Text.into(),
                ..Default::default()
            })
            .collect();
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn rejects_aggregate_clipboard_payload_over_cap() {
        let half = MAX_NATIVE_CLIPBOARD_TOTAL_BYTES / 2 + 1;
        let clips = vec![
            Clipboard {
                content: vec![b'a'; half].into(),
                format: ClipboardFormat::Text.into(),
                ..Default::default()
            },
            Clipboard {
                content: vec![b'b'; half].into(),
                format: ClipboardFormat::Text.into(),
                ..Default::default()
            },
        ];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn rejects_unallowlisted_special_clipboard_format_before_native_handoff() {
        let clips = vec![Clipboard {
            content: vec![b'a'].into(),
            format: ClipboardFormat::Special.into(),
            special_name: "attacker-native-format".to_owned(),
            ..Default::default()
        }];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn rejects_peer_supplied_owner_marker_before_native_handoff() {
        let clips = vec![Clipboard {
            content: vec![b'a'].into(),
            format: ClipboardFormat::Special.into(),
            special_name: RUSTDESK_CLIPBOARD_OWNER_FORMAT.to_owned(),
            ..Default::default()
        }];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn rejects_oversized_special_clipboard_name_before_native_handoff() {
        let clips = vec![Clipboard {
            content: vec![b'a'].into(),
            format: ClipboardFormat::Special.into(),
            special_name: "x".repeat(MAX_NATIVE_CLIPBOARD_SPECIAL_NAME_BYTES + 1),
            ..Default::default()
        }];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn accepts_allowlisted_excel_special_clipboard_format() {
        let clips = vec![Clipboard {
            content: vec![b'a'].into(),
            format: ClipboardFormat::Special.into(),
            special_name: CLIPBOARD_FORMAT_EXCEL_XML_SPREADSHEET.to_owned(),
            ..Default::default()
        }];
        let sanitized = sanitize_multi_clipboards_for_native_proto(clips)
            .expect("allowlisted Excel clipboard format should survive");
        assert_eq!(sanitized.clipboards.len(), 1);
        assert_eq!(
            sanitized.clipboards[0].special_name,
            CLIPBOARD_FORMAT_EXCEL_XML_SPREADSHEET
        );
    }

    #[test]
    fn strips_irrelevant_special_name_from_non_special_clipboard_format() {
        let clips = vec![Clipboard {
            content: vec![b'a'].into(),
            format: ClipboardFormat::Text.into(),
            special_name: "attacker-native-format".to_owned(),
            ..Default::default()
        }];
        let sanitized = sanitize_multi_clipboards_for_native_proto(clips)
            .expect("bounded text clipboard should survive");
        assert_eq!(sanitized.clipboards.len(), 1);
        assert!(sanitized.clipboards[0].special_name.is_empty());
    }

    #[test]
    fn r_s7_malformed_compressed_clipboard_refuses_the_complete_update() {
        let clips = vec![
            Clipboard {
                content: b"valid text".to_vec().into(),
                format: ClipboardFormat::Text.into(),
                ..Default::default()
            },
            Clipboard {
                content: b"not a zstd frame".to_vec().into(),
                compress: true,
                format: ClipboardFormat::Html.into(),
                ..Default::default()
            },
        ];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn r_s7_truncated_compressed_clipboard_refuses_native_handoff() {
        let mut compressed = hbb_common::compress::compress(b"clipboard text")
            .expect("compress clipboard fixture");
        assert!(!compressed.is_empty());
        compressed.truncate(compressed.len() / 2);
        let clips = vec![Clipboard {
            content: compressed.into(),
            compress: true,
            format: ClipboardFormat::Text.into(),
            ..Default::default()
        }];
        assert!(sanitize_multi_clipboards_for_native_proto(clips).is_none());
    }

    #[test]
    fn r_s7_valid_compressed_clipboard_preserves_text_and_empty_content() {
        let clips = [
            (ClipboardFormat::Text, &b"clipboard text"[..]),
            (ClipboardFormat::Html, &b""[..]),
        ]
        .into_iter()
        .map(|(format, content)| {
            let compressed = hbb_common::compress::compress(content)
                .expect("compress clipboard fixture");
            assert!(!compressed.is_empty());
            Clipboard {
                content: compressed.into(),
                compress: true,
                format: format.into(),
                ..Default::default()
            }
        })
        .collect();
        let sanitized = sanitize_multi_clipboards_for_native_proto(clips)
            .expect("valid compressed clipboard content must survive");
        assert_eq!(sanitized.clipboards.len(), 2);
        assert_eq!(&sanitized.clipboards[0].content[..], b"clipboard text");
        assert!(sanitized.clipboards[1].content.is_empty());
        assert!(sanitized.clipboards.iter().all(|item| !item.compress));
    }
}

#[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
pub fn try_empty_clipboard_files(_side: ClipboardSide, _conn_id: i32) {
    enqueue_clipboard_update(
        ClipboardUpdateRequest::TryEmptyFiles {
            side: _side,
            conn_id: _conn_id,
        },
    );
}

#[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
fn try_empty_clipboard_files_(_side: ClipboardSide, _conn_id: i32) {
    #[cfg(target_os = "linux")]
    {
        use clipboard::platform::unix;
        if unix::fuse::empty_local_files(_side == ClipboardSide::Client, _conn_id) {
            match ClipboardContext::new() {
                Ok(mut ctx) => ctx.try_empty_clipboard_files(_side),
                Err(e) => log::debug!("Failed to empty file clipboard: {}", e),
            }
        }
        return;
    }

    #[cfg(target_os = "macos")]
    {
        // Only the connection whose files are on the pasteboard may take them off.
        let mut offered = true;
        if let Err(error) = clipboard::ContextSend::proc(|context| -> ResultType<()> {
            offered = context.empty_clipboard(_conn_id)?;
            Ok(())
        }) {
            log::error!("Failed to empty the macOS file clipboard: {error}");
        }
        if !offered {
            return;
        }
        let mut ctx = CLIPBOARD_CTX.lock().unwrap();
        if ctx.is_none() {
            match ClipboardContext::new() {
                Ok(x) => {
                    *ctx = Some(x);
                }
                Err(e) => {
                    log::error!("Failed to create clipboard context: {}", e);
                    return;
                }
            }
        }
        #[allow(unused_mut)]
        if let Some(mut ctx) = ctx.as_mut() {
            ctx.try_empty_clipboard_files(_side);
        }
    }
}

#[cfg(target_os = "windows")]
pub fn try_empty_clipboard_files(side: ClipboardSide, conn_id: i32) {
    log::debug!("try to empty {} cliprdr for conn_id {}", side, conn_id);
    let _ = clipboard::ContextSend::proc(|context| -> ResultType<()> {
        context.empty_clipboard(conn_id)?;
        Ok(())
    });
}

/// What a viewer has brought here counts only if `also_brought` is set.
#[cfg(target_os = "windows")]
pub fn check_clipboard_cm(also_brought: bool) -> ResultType<MultiClipboards> {
    let mut ctx = CLIPBOARD_CTX.lock().unwrap();
    if ctx.is_none() {
        match ClipboardContext::new() {
            Ok(x) => {
                *ctx = Some(x);
            }
            Err(e) => {
                hbb_common::bail!("Failed to create clipboard context: {}", e);
            }
        }
    }
    if let Some(ctx) = ctx.as_mut() {
        let content = ctx.get(ClipboardSide::Host, also_brought)?;
        let clipboards = proto::create_multi_clipboards(content)?;
        Ok(clipboards)
    } else {
        hbb_common::bail!("Failed to create clipboard context");
    }
}

/// How often a clipboard that cannot be opened is tried again. Somebody who unlocks a computer pastes right after.
#[cfg(not(target_os = "android"))]
const HELD_RETRY: Duration = Duration::from_millis(250);

/// Windows counts the changes of its clipboard, also while it is closed to everybody. Nobody else needs this,
/// because only Windows closes it. 0 means that Windows does not say.
#[cfg(not(target_os = "android"))]
fn clipboard_number() -> u32 {
    #[cfg(target_os = "windows")]
    return unsafe { winapi::um::winuser::GetClipboardSequenceNumber() };
    #[cfg(not(target_os = "windows"))]
    0
}

/// Whether Windows lets a program at the clipboard now. A locked computer lets none, and neither does another
/// program that holds it.
#[cfg(target_os = "windows")]
pub(crate) fn is_accessible() -> bool {
    use winapi::um::winuser::{CloseClipboard, OpenClipboard};
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        CloseClipboard();
    }
    true
}

#[cfg(not(target_os = "android"))]
fn update_clipboard_(
    multi_clipboards: Vec<Clipboard>,
    side: ClipboardSide,
    owner: ClipboardWriteRequest,
    copy: u64,
) {
    if !owner.is_live() || !CLIPBOARD_UPDATES.is_newest(copy) {
        return;
    }
    let Some(multi_clipboards) = sanitize_multi_clipboards_for_native_proto(multi_clipboards)
    else {
        return;
    };
    let data = native_clipboard_data_from_multi_clipboards(multi_clipboards.clipboards);
    let data = append_owner_marker(data, side);
    put_or_hold(data, side, owner, copy, clipboard_number(), true);
}

/// Whether something else has been put on the clipboard between two numbers. Without one, nobody can say, and a
/// copy that waits is not thrown away for that.
#[cfg(not(target_os = "android"))]
fn has_changed(before: u32, now: u32) -> bool {
    before != 0 && now != 0 && before != now
}

/// Puts a copy of a peer on the clipboard. A locked Windows lets no program at it: the copy is kept and tried
/// again until it gets there, its session ends, or something newer is copied. Only Windows closes its clipboard:
/// X11 says "occupied" when its connection is dead, and then nothing gets there any more.
#[cfg(not(target_os = "android"))]
fn put_or_hold(
    data: Vec<ClipboardData>,
    side: ClipboardSide,
    owner: ClipboardWriteRequest,
    copy: u64,
    before: u32,
    is_first: bool,
) {
    match set_native_clipboard_data_(&data, side, Some(&owner), Some(copy)) {
        Ok(()) if is_first => {}
        Ok(()) => log::info!("The copy that waited is on the clipboard now, after change {}.", clipboard_number()),
        Err(error) if cfg!(target_os = "windows") && matches!(error.downcast_ref(), Some(arboard::Error::ClipboardOccupied)) => {
            if is_first {
                log::info!("The clipboard cannot be opened now, after change {before}. The copy goes there as soon as it can.");
            }
            let held = ClipboardUpdateRequest::Held { data, side, owner, before };
            CLIPBOARD_UPDATES.again(copy, held, HELD_RETRY);
        }
        Err(error) => log::warn!("failed to set native clipboard: {}", error),
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn set_native_clipboard_data(
    to_update_data: Vec<ClipboardData>,
    side: ClipboardSide,
) -> ResultType<()> {
    set_native_clipboard_data_(&append_owner_marker(to_update_data, side), side, None, None)
}

/// `data` has our marks.
#[cfg(not(target_os = "android"))]
fn set_native_clipboard_data_(
    data: &[ClipboardData],
    side: ClipboardSide,
    owner: Option<&ClipboardWriteRequest>,
    copy: Option<u64>,
) -> ResultType<()> {
    let mut ctx = CLIPBOARD_CTX.lock().unwrap();
    let _lock = ARBOARD_MTX.lock().unwrap();
    // A large picture took its time until here.
    if copy.is_some_and(|copy| !CLIPBOARD_UPDATES.is_newest(copy)) {
        return Ok(());
    }
    let _permit = match owner {
        Some(owner) => match owner.begin()? {
            Some(permit) => Some(permit),
            None => return Ok(()),
        },
        None => None,
    };
    if ctx.is_none() {
        *ctx = Some(ClipboardContext::new()?);
    }
    if let Some(ctx) = ctx.as_mut() {
        ctx.set_marked(data)?;
        log::debug!("{} updated on {}", CLIPBOARD_NAME, side);
        Ok(())
    } else {
        bail!("Failed to create clipboard context");
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn native_clipboard_data_from_multi_clipboards(
    multi_clipboards: Vec<Clipboard>,
) -> Vec<ClipboardData> {
    let keeps_nothing = hbb_common::config::keeps_nothing();
    let sensitive = keeps_nothing || multi_clipboards.iter().any(|clipboard| clipboard.sensitive);
    let mut data = proto::from_multi_clipboards(multi_clipboards);
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        add_pixels_of_png(&mut data);
    }
    if sensitive && !data.is_empty() {
        mark_as_sensitive(&mut data);
    }
    if keeps_nothing && !data.is_empty() {
        data.push(viewer_file_mark());
    }
    data
}

#[cfg(not(target_os = "android"))]
fn mark_as_sensitive(data: &mut Vec<ClipboardData>) {
    let mut mark = |(format, value): (&str, &[u8])| data.push(ClipboardData::Special((format.to_owned(), value.to_vec())));
    mark(SENSITIVE_MARK);
    #[cfg(target_os = "windows")]
    for format in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
        mark((format, &[0; 4]));
    }
}

/// Nobody has copied an empty text. But a password manager puts one in the place of its secret after a while,
/// and the secret must not stay on the other computer then.
#[cfg(not(target_os = "android"))]
fn drop_empty_text(data: &mut Vec<ClipboardData>) {
    if !data.iter().any(|item| sensitive_mark(item) == Some(true)) {
        data.retain(|item| !matches!(item, ClipboardData::Text(text) if text.is_empty()));
    }
}

/// Copies a password of ours, and asks clipboard histories and the cloud not to keep it. In the viewer in a single file,
/// everything that is copied in its windows goes this way.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn copy_secret(text: String) -> ResultType<()> {
    age::brings(age::just_now());
    let data = secret_of_ours(text);
    let mut ctx = CLIPBOARD_CTX.lock().unwrap();
    let _lock = ARBOARD_MTX.lock().unwrap();
    if ctx.is_none() {
        *ctx = Some(ClipboardContext::new()?);
    }
    match ctx.as_mut() {
        Some(ctx) => Ok(ctx.set_marked(&data)?),
        None => bail!("there is no clipboard"),
    }
}

/// Without the owner's mark, because the other computers may have it. But the mark of an earlier clip of ours must
/// not stay for another program of ours.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn secret_of_ours(text: String) -> Vec<ClipboardData> {
    let mut data = vec![ClipboardData::Text(text)];
    mark_as_sensitive(&mut data);
    data.push(ClipboardData::Special((COPIED_FORMAT.to_owned(), age::mark())));
    if hbb_common::config::keeps_nothing() {
        data.push(viewer_file_mark());
    }
    data
}

/// A sender leaves out the pixels of a picture that it also has as a PNG. Many programs on Windows
/// and macOS take only pixels.
#[cfg(not(target_os = "android"))]
fn add_pixels_of_png(data: &mut Vec<ClipboardData>) {
    use arboard::ImageData::{Png, Rgba};
    if data.iter().any(|item| matches!(item, ClipboardData::Image(Rgba(_)))) {
        return;
    }
    let png = data.iter().position(|item| matches!(item, ClipboardData::Image(Png(_))));
    let Some((index, ClipboardData::Image(Png(png)))) = png.map(|index| (index, &data[index])) else {
        return;
    };
    match arboard::decode_png(png) {
        Ok(image) => data.insert(index, ClipboardData::Image(Rgba(image))),
        Err(error) => log::warn!("only programs that take a PNG can paste this picture: {error}"),
    }
}

/// Whether an item in the format of the mark is the mark, or `None` for any other item.
#[cfg(not(target_os = "android"))]
fn sensitive_mark(item: &ClipboardData) -> Option<bool> {
    match item {
        // On Windows and macOS the format alone is the mark. On Linux the data counts, because some
        // programs answer a request for any format with what they have.
        ClipboardData::Special((format, data)) if format == SENSITIVE_MARK.0 => {
            Some(cfg!(any(target_os = "windows", target_os = "macos")) || data == SENSITIVE_MARK.1)
        }
        _ => None,
    }
}

#[cfg(not(target_os = "android"))]
fn append_owner_marker(mut data: Vec<ClipboardData>, side: ClipboardSide) -> Vec<ClipboardData> {
    data.push(ClipboardData::Special((
        RUSTDESK_CLIPBOARD_OWNER_FORMAT.to_owned(),
        side.get_owner_data(),
    )));
    data.push(ClipboardData::Special((COPIED_FORMAT.to_owned(), age::mark())));
    data
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl ClipboardWriter {
    pub(crate) fn update_controlled(&self, multi_clipboards: Vec<Clipboard>) {
        Self::enqueue(
            multi_clipboards,
            ClipboardSide::Host,
            ClipboardWriteRequest::controlled(self),
        );
    }

    pub(crate) fn update_viewer(
        &self,
        multi_clipboards: Vec<Clipboard>,
        permission: ViewerClipboardPermission,
    ) {
        Self::enqueue(
            multi_clipboards,
            ClipboardSide::Client,
            ClipboardWriteRequest::viewer(self, permission),
        );
    }

    fn enqueue(
        multi_clipboards: Vec<Clipboard>,
        side: ClipboardSide,
        owner: ClipboardWriteRequest,
    ) {
        if !owner.is_live() {
            return;
        }
        enqueue_clipboard_update(
            ClipboardUpdateRequest::SetMulti {
                multi_clipboards,
                side,
                owner,
            },
        )
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn copy_screenshot_to_clipboard(png: bytes::Bytes) -> ResultType<()> {
    if png.len() > MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES {
        bail!("screenshot exceeds the native clipboard payload limit");
    }
    let (completion, result) = mpsc::sync_channel(1);
    try_enqueue_clipboard_update(ClipboardUpdateRequest::SetScreenshot { png, completion })?;
    result
        .recv()
        .map_err(|error| {
            hbb_common::anyhow::anyhow!(
                "native clipboard dispatcher stopped before screenshot completion: {error}"
            )
        })?
        .map_err(|error| hbb_common::anyhow::anyhow!(error))
}

/// Runs `action` when all copies that were handed over until now are on the clipboard, or are not needed
/// any more.
#[cfg(not(target_os = "android"))]
pub(crate) fn after_clipboard_updates(action: impl FnOnce() + Send + 'static) {
    enqueue_clipboard_update(ClipboardUpdateRequest::Then(Box::new(action)));
}

#[cfg(not(target_os = "android"))]
fn enqueue_clipboard_update(request: ClipboardUpdateRequest) {
    if let Err(error) = try_enqueue_clipboard_update(request) {
        log::warn!("{error}");
    }
}

#[cfg(not(target_os = "android"))]
fn try_enqueue_clipboard_update(request: ClipboardUpdateRequest) -> ResultType<()> {
    let updater = CLIPBOARD_UPDATER.get_or_init(|| {
        std::thread::Builder::new()
            .name("rd-native-clipboard-dispatch".to_owned())
            .spawn(|| loop {
                let (copy, request) = CLIPBOARD_UPDATES.next();
                handle_clipboard_update_request(copy, request);
            })
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    if let Err(error) = updater {
        bail!("no thread sets the native clipboard: {error}");
    }
    CLIPBOARD_UPDATES.add(request);
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn handle_clipboard_update_request(copy: u64, request: ClipboardUpdateRequest) {
    match request {
        ClipboardUpdateRequest::SetMulti {
            multi_clipboards,
            side,
            owner,
        } => update_clipboard_(multi_clipboards, side, owner, copy),
        ClipboardUpdateRequest::Held { data, side, owner, before } => {
            let now = clipboard_number();
            if owner.is_live() && !has_changed(before, now) {
                put_or_hold(data, side, owner, copy, before, false);
            } else {
                log::debug!("a copy that waited for the clipboard is not wanted any more: change {before}, now {now}");
            }
        }
        ClipboardUpdateRequest::SetScreenshot { png, completion } => {
            age::brings(age::just_now());
            let result = set_native_clipboard_data(
                vec![ClipboardData::Image(arboard::ImageData::png(
                    png.to_vec().into(),
                ))],
                ClipboardSide::Client,
            )
            .map_err(|error| error.to_string());
            if completion.send(result).is_err() {
                log::debug!("screenshot caller retired before native clipboard completion");
            }
        }
        ClipboardUpdateRequest::Then(action) => action(),
        #[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
        ClipboardUpdateRequest::SetFiles { files, side } => {
            if !files.iter().all(|file| is_linux_file_clipboard_url_for_side(file, side)) {
                log::warn!("refusing copied files that are not all from the peer");
            } else if let Err(e) = set_native_clipboard_data_(
                &append_owner_marker(vec![ClipboardData::FileUrl(files)], side),
                side,
                None,
                Some(copy),
            ) {
                log::warn!("Failed to set file clipboard: {}", e);
            }
        }
        #[cfg(all(feature = "unix-file-copy-paste", not(target_os = "windows")))]
        ClipboardUpdateRequest::TryEmptyFiles { side, conn_id } => {
            try_empty_clipboard_files_(side, conn_id);
        }
    }
}

#[cfg(not(target_os = "android"))]
pub struct ClipboardContext {
    inner: arboard::Clipboard,
}

#[cfg(not(target_os = "android"))]
#[allow(unreachable_code)]
impl ClipboardContext {
    pub fn new() -> ResultType<ClipboardContext> {
        let board;
        #[cfg(not(target_os = "linux"))]
        {
            board = arboard::Clipboard::new()?;
        }
        #[cfg(target_os = "linux")]
        {
            let mut i = 1;
            loop {
                // Try 5 times to create clipboard
                // Arboard::new() connect to X server or Wayland compositor, which should be OK most times
                // But sometimes, the connection may fail, so we retry here.
                match arboard::Clipboard::new() {
                    Ok(x) => {
                        board = x;
                        break;
                    }
                    Err(e) => {
                        if i == 5 {
                            return Err(e.into());
                        } else {
                            std::thread::sleep(std::time::Duration::from_millis(30 * i));
                        }
                    }
                }
                i += 1;
            }
        }

        Ok(ClipboardContext { inner: board })
    }

    /// `data` has the mark that says when it was copied.
    fn set_marked(&mut self, data: &[ClipboardData]) -> Result<(), arboard::Error> {
        // On X11, only the owner knows what the clip has, and nobody may be asked at each copy: xclip can be told
        // to end after the first question. The X server itself says what is on the window.
        #[cfg(target_os = "linux")]
        for item in data {
            if let ClipboardData::Special((format, mark)) = item {
                if format == COPIED_FORMAT {
                    if let Err(error) = self.inner.note_on_window(COPIED_FORMAT, mark) {
                        log::warn!("Other programs do not learn how old this clip is: {error}");
                    }
                }
            }
        }
        self.inner.set_formats(data)
    }

    /// Returns nothing if a side is given and RustDesk has set this clipboard itself.
    fn get_formats(
        &mut self,
        formats: &[ClipboardFormat],
        skip_ours: Option<ClipboardSide>,
    ) -> ResultType<Vec<ClipboardData>> {
        // If there're multiple threads or processes trying to access the clipboard at the same time,
        // the previous clipboard owner will fail to access the clipboard.
        // `GetLastError()` will return `ERROR_CLIPBOARD_NOT_OPEN` (OSError(1418): Thread does not have a clipboard open) at this time.
        // See https://github.com/rustdesk-org/arboard/blob/747ab2d9b40a5c9c5102051cf3b0bb38b4845e60/src/platform/windows.rs#L34
        //
        // This is a common case on Windows, so we retry here.
        // Related issues:
        // https://github.com/rustdesk/rustdesk/issues/9263
        // https://github.com/rustdesk/rustdesk/issues/9222#issuecomment-2329233175
        for i in 0..CLIPBOARD_GET_MAX_RETRY {
            let data = match skip_ours {
                Some(side) => self
                    .inner
                    .get_formats_unless_ours(
                        RUSTDESK_CLIPBOARD_OWNER_FORMAT,
                        &|data| side.is_owner(data),
                        formats,
                    )
                    .map(Option::unwrap_or_default),
                None => self.inner.get_formats(formats),
            };
            match data {
                Ok(data) => {
                    return Ok(data
                        .into_iter()
                        .filter(|c| !matches!(c, arboard::ClipboardData::None))
                        .collect())
                }
                Err(e) => match e {
                    arboard::Error::ClipboardOccupied => {
                        log::debug!("Failed to get clipboard formats, clipboard is occupied, retrying... {}", i + 1);
                        std::thread::sleep(CLIPBOARD_GET_RETRY_INTERVAL_DUR);
                    }
                    _ => {
                        log::error!("Failed to get clipboard formats, {}", e);
                        return Err(e.into());
                    }
                },
            }
        }
        bail!("Failed to get clipboard formats, clipboard is occupied, {CLIPBOARD_GET_MAX_RETRY} retries failed");
    }

    pub fn get(&mut self, side: ClipboardSide, force: bool) -> ResultType<Vec<ClipboardData>> {
        let mut data = self.get_formats_filter(SUPPORTED_FORMATS, side, force)?;
        data.sort_by_key(sending_order);
        // We have a separate service named `file-clipboard` to handle file copy-paste.
        // We need to read the file urls because file copy may set the other clipboard formats such as text.
        #[cfg(feature = "unix-file-copy-paste")]
        {
            if data.iter().any(|c| matches!(c, ClipboardData::FileUrl(_))) {
                return Ok(vec![]);
            }
        }
        if data.iter().all(|item| sensitive_mark(item).is_some()) {
            return Ok(vec![]);
        }
        Ok(data)
    }

    fn get_formats_filter(
        &mut self,
        formats: &[ClipboardFormat],
        side: ClipboardSide,
        force: bool,
    ) -> ResultType<Vec<ClipboardData>> {
        let _lock = ARBOARD_MTX.lock().unwrap();
        let mut data = self.get_formats(formats, (!force).then_some(side))?;
        drop_empty_text(&mut data);
        Ok(data)
    }

    #[cfg(feature = "unix-file-copy-paste")]
    pub fn get_files(
        &mut self,
        side: ClipboardSide,
        force: bool,
    ) -> ResultType<Option<Vec<String>>> {
        let data = self.get_formats_filter(&[ClipboardFormat::FileUrl], side, force)?;
        Ok(data.into_iter().find_map(|c| match c {
            ClipboardData::FileUrl(urls) => Some(urls),
            _ => None,
        }))
    }

    // R-X13 (§8): set_with_owner_marker_for_linux removed with set_text_clipboard_with_owner_sync
    // (the excised Wayland uinput clipboard-paste SET path).

    #[cfg(all(feature = "unix-file-copy-paste", target_os = "macos"))]
    fn get_file_urls_set_by_rustdesk(
        data: Vec<ClipboardData>,
        _side: ClipboardSide,
    ) -> Vec<String> {
        for item in data.into_iter() {
            if let ClipboardData::FileUrl(urls) = item {
                if is_file_url_set_by_rustdesk(&urls) {
                    return urls;
                }
            }
        }
        vec![]
    }

    #[cfg(all(feature = "unix-file-copy-paste", target_os = "linux"))]
    fn get_file_urls_set_by_rustdesk(data: Vec<ClipboardData>, side: ClipboardSide) -> Vec<String> {
        data.into_iter()
            .filter_map(|c| match c {
                ClipboardData::FileUrl(urls) => Some(
                    urls.into_iter()
                        .filter(|s| is_linux_file_clipboard_url_for_side(s, side))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>()
    }

    #[cfg(feature = "unix-file-copy-paste")]
    pub(crate) fn try_empty_clipboard_files(&mut self, side: ClipboardSide) {
        let _lock = ARBOARD_MTX.lock().unwrap();
        if let Ok(data) = self.get_formats(&[ClipboardFormat::FileUrl], None) {
            let urls = Self::get_file_urls_set_by_rustdesk(data, side);
            if !urls.is_empty() {
                // FIXME:
                // The host-side clear file clipboard `let _ = self.inner.clear();`,
                // does not work on KDE Plasma for the installed version.

                #[cfg(target_os = "linux")]
                let is_kde_x11 = std::env::var_os("WAYLAND_DISPLAY").is_none()
                    && hbb_common::platform::linux::is_kde_session();
                #[cfg(target_os = "macos")]
                let is_kde_x11 = false;
                let clear_holder_text = if is_kde_x11 {
                    "RustDesk placeholder to clear the file clipboard"
                } else {
                    ""
                }
                .to_string();
                age::withdraws();
                self.set_marked(&append_owner_marker(vec![ClipboardData::Text(clear_holder_text)], side)).ok();
            }
        }
    }
}

pub fn is_support_multi_clipboard(peer_version: &str, peer_platform: &str) -> bool {
    use hbb_common::get_version_number;
    if get_version_number(peer_version) < get_version_number("1.3.0") {
        return false;
    }
    if ["", &hbb_common::whoami::Platform::Ios.to_string()].contains(&peer_platform) {
        return false;
    }
    if "Android" == peer_platform && get_version_number(peer_version) < get_version_number("1.3.3")
    {
        return false;
    }
    true
}

/// What is on the clipboard when a session begins. The owner of the clipboard may take seconds to
/// answer.
#[cfg(not(target_os = "android"))]
pub fn get_current_clipboard_msg(
    peer_version: &str,
    peer_platform: &str,
    side: ClipboardSide,
) -> Option<Message> {
    let newest = newest_copy();
    // Also what another peer has put here: people copy on one computer, connect to the next one and
    // paste there.
    // What was copied elsewhere before may still be of use.
    let (msg, clipboards) = read_clipboard_message(&mut None, side, true).filter(|(msg, _)| !wire::is_taken_back(msg))?;
    if newest_copy() != newest {
        // The listener has sent a newer clip in the meantime.
        return None;
    }
    if is_support_multi_clipboard(peer_version, peer_platform) {
        return Some(msg);
    }
    get_msg_if_not_support_multi_clip(peer_version, peer_platform, &clipboards)
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum ClipboardSide {
    Host,
    Client,
}

impl ClipboardSide {
    // 01: the clipboard is owned by the host
    // 10: the clipboard is owned by the client
    fn get_owner_data(&self) -> Vec<u8> {
        match self {
            ClipboardSide::Host => vec![0b01],
            ClipboardSide::Client => vec![0b10],
        }
    }

    /// Whether `data` is one of the values above, whichever side set it. Windows may report more bytes
    /// than were stored, and those are zero. Some programs answer a request for any format with their text.
    fn is_owner(&self, data: &[u8]) -> bool {
        matches!(data, [0b01 | 0b10, rest @ ..] if rest.iter().all(|byte| *byte == 0))
    }
}

impl std::fmt::Display for ClipboardSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipboardSide::Host => write!(f, "host"),
            ClipboardSide::Client => write!(f, "client"),
        }
    }
}

pub use proto::get_msg_if_not_support_multi_clip;
mod proto {
    #[cfg(not(target_os = "android"))]
    use arboard::ClipboardData;
    use hbb_common::{
        compress::compress as compress_func,
        log,
        message_proto::{Clipboard, ClipboardFormat, Message, MultiClipboards},
    };
    use std::io;

    fn plain_to_proto(s: String, format: ClipboardFormat) -> io::Result<Clipboard> {
        let compressed = compress_func(s.as_bytes())?;
        let compress = compressed.len() < s.as_bytes().len();
        let content = if compress {
            compressed
        } else {
            s.bytes().collect::<Vec<u8>>()
        };
        Ok(Clipboard {
            compress,
            content: content.into(),
            format: format.into(),
            ..Default::default()
        })
    }

    #[cfg(not(target_os = "android"))]
    fn image_to_proto(a: arboard::ImageData) -> io::Result<Clipboard> {
        Ok(match &a {
            arboard::ImageData::Rgba(rgba) => {
                let compressed = compress_func(&a.bytes())?;
                let compress = compressed.len() < a.bytes().len();
                let content = if compress {
                    compressed
                } else {
                    a.bytes().to_vec()
                };
                Clipboard {
                    compress,
                    content: content.into(),
                    width: rgba.width as _,
                    height: rgba.height as _,
                    format: ClipboardFormat::ImageRgba.into(),
                    ..Default::default()
                }
            }
            arboard::ImageData::Png(png) => Clipboard {
                compress: false,
                content: png.to_owned().to_vec().into(),
                format: ClipboardFormat::ImagePng.into(),
                ..Default::default()
            },
            arboard::ImageData::Svg(_) => {
                let compressed = compress_func(&a.bytes())?;
                let compress = compressed.len() < a.bytes().len();
                let content = if compress {
                    compressed
                } else {
                    a.bytes().to_vec()
                };
                Clipboard {
                    compress,
                    content: content.into(),
                    format: ClipboardFormat::ImageSvg.into(),
                    ..Default::default()
                }
            }
        })
    }

    fn special_to_proto(d: Vec<u8>, s: String) -> io::Result<Clipboard> {
        let compressed = compress_func(&d)?;
        let compress = compressed.len() < d.len();
        let content = if compress { compressed } else { d };
        Ok(Clipboard {
            compress,
            content: content.into(),
            format: ClipboardFormat::Special.into(),
            special_name: s,
            ..Default::default()
        })
    }

    #[cfg(not(target_os = "android"))]
    fn clipboard_data_to_proto(data: ClipboardData) -> io::Result<Option<Clipboard>> {
        let d = match data {
            ClipboardData::Text(s) => plain_to_proto(s, ClipboardFormat::Text)?,
            ClipboardData::Rtf(s) => plain_to_proto(s, ClipboardFormat::Rtf)?,
            ClipboardData::Html(s) => plain_to_proto(s, ClipboardFormat::Html)?,
            ClipboardData::Image(a) => image_to_proto(a)?,
            ClipboardData::Special((s, d)) => special_to_proto(d, s)?,
            _ => return Ok(None),
        };
        Ok(Some(d))
    }

    #[cfg(not(target_os = "android"))]
    pub fn create_multi_clipboards(vec_data: Vec<ClipboardData>) -> io::Result<MultiClipboards> {
        // The mark travels as a flag, because each system has its own.
        let sensitive = vec_data.iter().any(|item| super::sensitive_mark(item) == Some(true));
        let mut clipboards = Vec::new();
        for data in vec_data {
            if super::sensitive_mark(&data).is_some() {
                continue;
            }
            if let Some(mut clipboard) = clipboard_data_to_proto(data)? {
                clipboard.sensitive = sensitive;
                clipboards.push(clipboard);
            }
        }
        Ok(MultiClipboards {
            clipboards,
            ..Default::default()
        })
    }

    #[cfg(not(target_os = "android"))]
    fn from_clipboard(clipboard: Clipboard) -> Option<ClipboardData> {
        let data = match super::clipboard_content_for_native(&clipboard) {
            Ok(data) => data,
            Err(error) => {
                log::warn!("dropping invalid clipboard item before native conversion: {error}");
                return None;
            }
        };
        match clipboard.format.enum_value() {
            Ok(ClipboardFormat::Text) => String::from_utf8(data).ok().map(ClipboardData::Text),
            Ok(ClipboardFormat::Rtf) => String::from_utf8(data).ok().map(ClipboardData::Rtf),
            Ok(ClipboardFormat::Html) => String::from_utf8(data).ok().map(ClipboardData::Html),
            Ok(ClipboardFormat::ImageRgba) => Some(ClipboardData::Image(arboard::ImageData::rgba(
                clipboard.width as _,
                clipboard.height as _,
                data.into(),
            ))),
            Ok(ClipboardFormat::ImagePng) => {
                Some(ClipboardData::Image(arboard::ImageData::png(data.into())))
            }
            Ok(ClipboardFormat::ImageSvg) => Some(ClipboardData::Image(arboard::ImageData::svg(
                std::str::from_utf8(&data).unwrap_or_default(),
            ))),
            Ok(ClipboardFormat::Special) => {
                Some(ClipboardData::Special((clipboard.special_name, data)))
            }
            _ => None,
        }
    }

    #[cfg(not(target_os = "android"))]
    pub fn from_multi_clipboards(multi_clipboards: Vec<Clipboard>) -> Vec<ClipboardData> {
        multi_clipboards
            .into_iter()
            .filter_map(from_clipboard)
            .collect()
    }

    pub fn get_msg_if_not_support_multi_clip(
        version: &str,
        platform: &str,
        multi_clipboards: &MultiClipboards,
    ) -> Option<Message> {
        if crate::clipboard::is_support_multi_clipboard(version, platform) {
            return None;
        }

        // Find the first text clipboard and send it.
        multi_clipboards
            .clipboards
            .iter()
            .find(|c| c.format.enum_value() == Ok(ClipboardFormat::Text))
            .map(|c| {
                let mut msg = Message::new();
                msg.set_clipboard(c.clone());
                msg
            })
    }
}

#[cfg(target_os = "android")]
pub fn handle_msg_clipboard(cb: Clipboard) {
    handle_msg_multi_clipboards(MultiClipboards {
        clipboards: vec![cb],
        ..Default::default()
    });
}

/// Puts a peer's text on this phone's clipboard. The user learns when it could not be done.
#[cfg(target_os = "android")]
pub fn handle_msg_multi_clipboards(mcb: MultiClipboards) {
    let notice = match android_clip::admit_peer_clip(&mcb.clipboards) {
        Ok(clip) => {
            let number = android_viewer::number_peer_clip();
            let set = |html| {
                scrap::android::call_clipboard_manager_set_peer_clip(
                    &clip.text,
                    html,
                    number,
                    clip.sensitive,
                )
            };
            let mut result = set(clip.html.as_deref());
            if result.is_err() && clip.html.is_some() {
                log::warn!("a peer's clip does not fit with its formatting, trying the text alone");
                result = set(None);
            }
            let Err(error) = result else { return };
            log::error!("could not put a peer's clip on the clipboard: {error}");
            "The copied content could not be put on this device's clipboard. It may be too large."
        }
        Err(refusal) => {
            log::warn!("refusing a peer's clip: {refusal}");
            if refusal != android_clip::PeerClipRefusal::TooLarge {
                return;
            }
            "The copied content is too large for this device's clipboard."
        }
    };
    static LAST_NOTICE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    if !android_clip::notice_is_due(&mut LAST_NOTICE.lock().unwrap(), std::time::Instant::now()) {
        return;
    }
    if let Err(error) = scrap::android::call_clipboard_manager_show_notice(notice) {
        log::error!("could not tell the user about a refused clip: {error}");
    }
}

/// The clock with which Android records when a clip was copied.
#[cfg(target_os = "android")]
fn clock_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or(0)
}

/// The message that carries a clip of this phone to a peer.
#[cfg(target_os = "android")]
pub(crate) fn android_clip_message(mut clipboards: MultiClipboards) -> Option<Message> {
    let mut msg = Message::new();
    for c in &mut clipboards.clipboards {
        let compressed = match hbb_common::compress::compress(&c.content) {
            Ok(compressed) => compressed,
            Err(err) => {
                log::warn!("Android clipboard compression failed: {err}");
                return None;
            }
        };
        let compress = compressed.len() < c.content.len();
        if compress {
            c.content = compressed.into();
        }
        c.compress = compress;
    }
    msg.set_multi_clipboards(clipboards);
    Some(msg)
}

// We need this mod to notify multiple subscribers when the clipboard changes.
// Because only one clipboard master(listener) can trigger the clipboard change event multiple listeners are created on Linux(x11).
#[cfg(not(target_os = "android"))]
pub mod clipboard_listener {
    use clipboard_master::{CallbackResult, ClipboardHandler};
    #[cfg(not(target_os = "linux"))]
    use clipboard_master::{Master, Shutdown};
    #[cfg(target_os = "linux")]
    use self::linux::{Master, Shutdown};
    use super::age::{self, Change};
    use hbb_common::{bail, log, ResultType};
    use std::{
        collections::HashMap,
        io,
        sync::atomic::{AtomicU64, Ordering},
        sync::mpsc::{channel, Sender},
        sync::{Arc, Condvar, Mutex},
        thread::JoinHandle,
        time::Duration,
    };

    lazy_static::lazy_static! {
        pub static ref CLIPBOARD_LISTENER: Arc<Mutex<ClipboardListener>> = Default::default();
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::{age::{self, Change}, begins, change_by_somebody, CallbackResult, ClipboardHandler};
        use hbb_common::{libc, platform::x11_display::unix_display_name};
        use std::{
            cell::Cell,
            fs::{File, OpenOptions},
            io::{self, IoSlice, Read, Write},
            os::{fd::{AsRawFd, FromRawFd}, unix::{fs::{MetadataExt, OpenOptionsExt}, net::UnixStream}},
            path::PathBuf,
            sync::{atomic::{AtomicBool, Ordering}, Arc},
            time::{Duration, Instant},
        };
        use x11rb_listener::{
            connection::Connection,
            protocol::{
                xfixes,
                xproto::{AtomEnum, ConnectionExt, CreateWindowAux, EventMask, GetPropertyReply, PropMode, WindowClass},
                Event,
            },
            errors::ConnectionError,
            reexports::x11rb_protocol::{parse_display::{self, ConnectAddress}, xauth},
            rust_connection::{DefaultStream, PollMode, RustConnection, Stream},
            utils::RawFdContainer,
        };
        use wl_clipboard_rs::{
            paste::{Error as WaylandError, Seat},
            watch::{CancelHandle, ClipboardEvent, ClipboardType, Watcher},
        };

        pub enum Master<H> {
            X11(X11Master<H>),
            Wayland(WaylandMaster<H>),
        }

        pub enum Shutdown {
            X11(Arc<Stop>),
            Wayland(CancelHandle),
        }

        /// Ends the listener for X11, also while it waits for the server.
        pub struct Stop {
            is_set: AtomicBool,
            event: File,
        }

        impl Stop {
            fn new() -> io::Result<Self> {
                let descriptor = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
                if descriptor < 0 { return Err(io::Error::last_os_error()); }
                Ok(Self { is_set: AtomicBool::new(false), event: unsafe { File::from_raw_fd(descriptor) } })
            }

            fn is_set(&self) -> bool { self.is_set.load(Ordering::Acquire) }

            fn set(&self) {
                self.is_set.store(true, Ordering::Release);
                // Nobody reads it, so every later wait ends at once too.
                if let Err(error) = (&self.event).write_all(&1u64.to_ne_bytes()) {
                    hbb_common::log::error!("The clipboard listener is not woken to end: {error}");
                }
            }
        }

        impl Drop for Shutdown {
            fn drop(&mut self) {
                match self {
                    Self::X11(stop) => stop.set(),
                    Self::Wayland(handle) => handle.cancel(),
                }
            }
        }

        impl Shutdown {
            pub fn signal(self) {
                drop(self);
            }
        }

        pub struct X11Master<H> {
            connection: RustConnection<NativeStream>,
            root: u32,
            window: u32,
            selection: u32,
            is_wayland: bool,
            /// What the desktop offers for a program, see `is_put_back`.
            formats: Option<Vec<u32>>,
            handler: H,
        }

        fn native_error(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
            io::Error::new(io::ErrorKind::Other, error)
        }

        struct NativeStream {
            stream: DefaultStream,
            startup_deadline: Cell<Option<Instant>>,
            stop: Arc<Stop>,
        }

        fn check_startup_deadline(deadline: Instant) -> io::Result<()> {
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut,
                    "X11 clipboard startup deadline expired"));
            }
            Ok(())
        }

        impl NativeStream {
            fn check_live(&self) -> io::Result<()> {
                if self.stop.is_set() {
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted,
                        "X11 clipboard connection retired"));
                }
                if let Some(deadline) = self.startup_deadline.get() {
                    check_startup_deadline(deadline)?;
                }
                Ok(())
            }
        }

        impl Stream for NativeStream {
            fn poll(&self, mode: PollMode) -> io::Result<()> {
                let mut events = 0;
                if mode.readable() { events |= libc::POLLIN; }
                if mode.writable() { events |= libc::POLLOUT; }
                let mut waits = [
                    libc::pollfd { fd: self.stream.as_raw_fd(), events, revents: 0 },
                    libc::pollfd { fd: self.stop.event.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                ];
                loop {
                    self.check_live()?;
                    // Without a deadline until something happens: an idle computer rests.
                    let timeout = self.startup_deadline.get().map_or(-1, |deadline| {
                        deadline.saturating_duration_since(Instant::now()).as_millis().clamp(1, 60_000) as libc::c_int
                    });
                    let result = unsafe { libc::poll(waits.as_mut_ptr(), waits.len() as _, timeout) };
                    if result > 0 {
                        self.check_live()?;
                        if waits[0].revents & libc::POLLNVAL != 0 {
                            return Err(io::Error::new(io::ErrorKind::BrokenPipe,
                                "X11 clipboard socket is unavailable"));
                        }
                        return Ok(());
                    }
                    if result < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::Interrupted { return Err(error); }
                    }
                }
            }

            fn read(&self, buffer: &mut [u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
                self.check_live()?;
                self.stream.read(buffer, fds)
            }

            fn write(&self, buffer: &[u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
                self.check_live()?;
                self.stream.write(buffer, fds)
            }

            fn write_vectored(&self, buffers: &[IoSlice<'_>], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
                self.check_live()?;
                self.stream.write_vectored(buffers, fds)
            }
        }

        fn connect_unix(path: &str, abstract_socket: bool) -> io::Result<UnixStream> {
            let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            let start = usize::from(abstract_socket);
            if path.is_empty() || path.as_bytes().contains(&0) || path.len() + start >= address.sun_path.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid X11 Unix socket path"));
            }
            let descriptor = unsafe {
                libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0)
            };
            if descriptor < 0 { return Err(io::Error::last_os_error()); }
            // Own the descriptor before any fallible operation, including connect.
            let socket = unsafe { UnixStream::from_raw_fd(descriptor) };
            address.sun_family = libc::AF_UNIX as libc::sa_family_t;
            unsafe {
                std::ptr::copy_nonoverlapping(path.as_ptr(),
                    address.sun_path.as_mut_ptr().add(start).cast::<u8>(), path.len());
            }
            let length = (std::mem::size_of::<libc::sa_family_t>() + path.len() + 1) as libc::socklen_t;
            if unsafe { libc::connect(socket.as_raw_fd(), (&address as *const libc::sockaddr_un).cast(), length) } != 0 {
                // AF_UNIX nonblocking admission returns EAGAIN if the peer's
                // backlog is full. Do not wait, retry, or leave a pending socket.
                return Err(io::Error::last_os_error());
            }
            Ok(socket)
        }

        fn authority_bytes<'a>(input: &mut &'a [u8], count: usize) -> io::Result<&'a [u8]> {
            let bytes = *input;
            if bytes.len() < count {
                return Err(io::Error::new(io::ErrorKind::InvalidData,
                    "Malformed X11 clipboard authority"));
            }
            let (value, remaining) = bytes.split_at(count);
            *input = remaining;
            Ok(value)
        }

        fn authority_u16(input: &mut &[u8]) -> io::Result<u16> {
            let bytes = authority_bytes(input, 2)?;
            Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
        }

        fn authority_field<'a>(input: &mut &'a [u8]) -> io::Result<&'a [u8]> {
            let count = usize::from(authority_u16(input)?);
            authority_bytes(input, count)
        }

        fn native_authority(family: xauth::Family, address: &[u8], display: u16,
                            deadline: Instant) -> io::Result<(Vec<u8>, Vec<u8>)> {
            const MAX_BYTES: usize = 1024 * 1024;
            let too_large = || io::Error::new(io::ErrorKind::InvalidData,
                "X11 clipboard authority exceeds 1 MiB");
            let path = std::env::var_os("XAUTHORITY").map(PathBuf::from).or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".Xauthority"))
            });
            let Some(path) = path else { return Ok((Vec::new(), Vec::new())); };
            check_startup_deadline(deadline)?;
            // Pin the object without opening a FIFO/device for I/O. A regular
            // symlink target is valid; the original pathname is never reopened.
            let pinned = match OpenOptions::new().read(true)
                .custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound =>
                    return Ok((Vec::new(), Vec::new())),
                Err(error) => return Err(error),
            };
            check_startup_deadline(deadline)?;
            let metadata = pinned.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::new(io::ErrorKind::InvalidData,
                    "X11 clipboard authority is not a regular file"));
            }
            if metadata.len() > MAX_BYTES as u64 { return Err(too_large()); }
            check_startup_deadline(deadline)?;
            let file = OpenOptions::new().read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
                .open(format!("/proc/thread-self/fd/{}", pinned.as_raw_fd()))?;
            check_startup_deadline(deadline)?;
            let actual = file.metadata()?;
            if !actual.is_file() || actual.dev() != metadata.dev() || actual.ino() != metadata.ino() {
                return Err(io::Error::new(io::ErrorKind::InvalidData,
                    "X11 clipboard authority object changed"));
            }
            if actual.len() > MAX_BYTES as u64 { return Err(too_large()); }
            drop(pinned);
            // Bound consumption even if the regular file grows after metadata.
            // Kernel filesystem calls themselves are not made deadline-safe by
            // O_NONBLOCK; check the one startup budget between calls and records.
            let mut reader = file.take((MAX_BYTES + 1) as u64);
            let mut contents = Vec::new();
            contents.try_reserve_exact(MAX_BYTES).map_err(native_error)?;
            let mut buffer = [0u8; 8192];
            loop {
                check_startup_deadline(deadline)?;
                let count = match reader.read(&mut buffer) {
                    Ok(count) => count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                };
                if count == 0 { break; }
                if contents.len() + count > MAX_BYTES { return Err(too_large()); }
                contents.extend_from_slice(&buffer[..count]);
            }
            drop(reader);
            let display = display.to_string();
            let mut input = contents.as_slice();
            let mut selected = None;
            while !input.is_empty() {
                check_startup_deadline(deadline)?;
                let entry_family = xauth::Family::from(authority_u16(&mut input)?);
                let entry_address = authority_field(&mut input)?;
                let number = authority_field(&mut input)?;
                let name = authority_field(&mut input)?;
                let data = authority_field(&mut input)?;
                let address_matches = family == xauth::Family::WILD || entry_family == xauth::Family::WILD
                    || (family == entry_family && address == entry_address);
                if selected.is_none() && address_matches
                    && (number.is_empty() || number == display.as_bytes())
                    && name == b"MIT-MAGIC-COOKIE-1" {
                    selected = Some((name, data));
                }
            }
            check_startup_deadline(deadline)?;
            Ok(selected.map(|(name, data)| (name.to_vec(), data.to_vec())).unwrap_or_default())
        }

        fn native_connection(display: &str) -> io::Result<(RustConnection<NativeStream>, usize)> {
            let deadline = Instant::now() + Duration::from_secs(3);
            let parsed = parse_display::parse_display(Some(display)).map_err(native_error)?;
            let mut addresses = parsed.connect_instruction();
            let path = match (addresses.next(), addresses.next()) {
                (Some(ConnectAddress::Socket(path)), None) => path,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "X11 clipboard requires one Unix address")),
            };
            let socket = match connect_unix(&path, true) {
                Ok(socket) => socket,
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) =>
                    connect_unix(&path, false)?,
                Err(error) => return Err(error),
            };
            let (stream, (family, address)) = DefaultStream::from_unix_stream(socket)?;
            let (auth_name, auth_data) = native_authority(family, &address, parsed.display, deadline)?;
            let stream = NativeStream { stream, startup_deadline: Cell::new(Some(deadline)),
                stop: Arc::new(Stop::new()?) };
            stream.check_live()?;
            let screen = usize::from(parsed.screen);
            let connection = RustConnection::connect_to_stream_with_auth_info(stream, screen, auth_name, auth_data)
                .map_err(native_error)?;
            Ok((connection, screen))
        }

        impl<H: ClipboardHandler> Master<H> {
            pub fn new(handler: H) -> io::Result<Self> {
                if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                    // The same way as `arboard`: without this protocol, as in GNOME, through Xwayland.
                    match Watcher::new(ClipboardType::Regular, Seat::Unspecified) {
                        Ok(mut watcher) => {
                            // Copied before anybody listened, so it is no news, as on X11.
                            let was_there = matches!(watcher.present(), Some(ClipboardEvent::Changed { .. }));
                            hbb_common::log::debug!("The desktop tells of copies. Something was there before: {was_there}");
                            return Ok(Self::Wayland(WaylandMaster { watcher, was_there, handler }));
                        }
                        // It is there and may only be slow. Through Xwayland, a session on Plasma would miss most copies.
                        Err(err @ WaylandError::WaylandCommunication(_)) => return Err(native_error(err)),
                        Err(err) => hbb_common::log::debug!("The desktop does not tell of copies itself: {err}"),
                    }
                }
                let display = unix_display_name()?;
                let display = display.to_str().map_err(native_error)?;
                let (connection, screen) = native_connection(display)?;
                let root = connection.setup().roots.get(screen).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "X11 clipboard screen is absent")
                })?.root;
                let version = xfixes::query_version(&connection, 5, 0)
                    .map_err(native_error)?.reply().map_err(native_error)?;
                if version.major_version == 0 {
                    return Err(io::Error::new(io::ErrorKind::Unsupported, "XFixes clipboard events are unavailable"));
                }
                let window = connection.generate_id().map_err(native_error)?;
                connection.create_window(0, window, root, 0, 0, 1, 1, 0,
                    WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE))
                    .map_err(native_error)?.check().map_err(native_error)?;
                let selection = connection.intern_atom(false, b"CLIPBOARD")
                    .map_err(native_error)?.reply().map_err(native_error)?.atom;
                xfixes::select_selection_input(&connection, window, selection,
                    xfixes::SelectionEventMask::SET_SELECTION_OWNER
                        | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE
                        | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY)
                    .map_err(native_error)?.check().map_err(native_error)?;
                connection.stream().check_live()?;
                connection.stream().startup_deadline.set(None);
                let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty());
                Ok(Self::X11(X11Master { connection, root, window, selection, is_wayland, formats: None, handler }))
            }

            pub fn shutdown_channel(&self) -> Shutdown {
                match self {
                    Self::X11(master) => Shutdown::X11(Arc::clone(&master.connection.stream().stop)),
                    Self::Wayland(master) => Shutdown::Wayland(master.watcher.cancel_handle()),
                }
            }

            pub fn run(&mut self) -> io::Result<()> {
                match self {
                    Self::X11(master) => master.run(),
                    Self::Wayland(master) => master.run(),
                }
            }
        }

        pub struct WaylandMaster<H> {
            watcher: Watcher,
            was_there: bool,
            handler: H,
        }

        impl<H: ClipboardHandler> WaylandMaster<H> {
            fn run(&mut self) -> io::Result<()> {
                if self.was_there { begins() } else { age::begins_empty() }
                loop {
                    let is_there = match self.watcher.next_event().map_err(native_error)? {
                        Some(event) => matches!(event, ClipboardEvent::Changed { .. }),
                        None => return Ok(()),
                    };
                    age::changed(if is_there { change_by_somebody(crate::clipboard::read_mark) } else { Change::Gone });
                    match self.handler.on_clipboard_change() {
                        CallbackResult::Next => {}
                        CallbackResult::Stop => return Ok(()),
                        CallbackResult::StopWithError(error) => return Err(error),
                    }
                }
            }
        }

        /// How long this computer has slept since it was started. The clock of the X server stood still then.
        fn slept() -> Option<u64> {
            let millis = |clock| {
                let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                let is_read = unsafe { libc::clock_gettime(clock, &mut time) } == 0;
                is_read.then(|| time.tv_sec as u64 * 1000 + time.tv_nsec as u64 / 1_000_000)
            };
            let awake = millis(libc::CLOCK_MONOTONIC)?;
            Some(millis(libc::CLOCK_BOOTTIME)?.saturating_sub(awake))
        }

        enum Answer {
            /// `None` if it has refused.
            Given(Option<GetPropertyReply>),
            /// It is not the owner any more.
            Changed(xfixes::SelectionNotifyEvent),
        }

        /// GNOME does not tell programs on Wayland about copies. On X11, the desktop itself has whatever a program
        /// copies on Wayland. When that program ends, the desktop keeps only the text or the picture of it, and says so
        /// like a new copy, but with fewer formats.
        fn is_put_back(before: Option<&[u32]>, formats: &[u32]) -> bool {
            before.is_some_and(|before| {
                !formats.is_empty() && formats.len() < before.len() && formats.iter().all(|format| before.contains(format))
            })
        }

        /// What the owner of the clipboard has said.
        enum Since {
            Ago(u32),
            /// Something that keeps clips has one of ours.
            Marked(Vec<u8>),
            Silence,
            /// It is not the owner any more.
            Changed(xfixes::SelectionNotifyEvent),
        }

        impl<H: ClipboardHandler> X11Master<H> {
            fn atom(&self, name: &str) -> io::Result<u32> {
                let atom = self.connection.intern_atom(false, name.as_bytes()).map_err(native_error)?;
                Ok(atom.reply().map_err(native_error)?.atom)
            }

            /// Whether the program that has `window` keeps the clips of others: a clipboard manager, or the desktop.
            fn keeps_clips(&self, window: u32) -> io::Result<bool> {
                let manager = self.connection.get_selection_owner(self.atom("CLIPBOARD_MANAGER")?).map_err(native_error)?
                    .reply().map_err(native_error)?.owner;
                let desktop = self.connection.get_property(false, self.root, self.atom("_NET_SUPPORTING_WM_CHECK")?,
                    AtomEnum::WINDOW, 0, 1).map_err(native_error)?.reply().map_err(native_error)?;
                let desktop = desktop.value32().and_then(|mut windows| windows.next()).unwrap_or(0);
                // The upper bits of the name of a window belong to its program.
                let program = |window: u32| window & !self.connection.setup().resource_id_mask;
                Ok([manager, desktop].into_iter().any(|keeper| keeper != 0 && program(keeper) == program(window)))
            }

            /// Finds out since when the clipboard has what is there now. Only its owner knows that, and not every
            /// program says it. Returns a change that has happened meanwhile.
            fn look_back(&mut self) -> io::Result<Option<xfixes::SelectionNotifyEvent>> {
                let owner = self.connection.get_selection_owner(self.selection).map_err(native_error)?
                    .reply().map_err(native_error)?.owner;
                if owner == 0 {
                    age::begins_empty();
                    return Ok(None);
                }
                if self.mark_of(owner)?.is_some_and(|mark| age::begins_with_mark(&mark)) {
                    return Ok(None);
                }
                // The user may copy something meanwhile, so this must not take long.
                let since = self.soon(|| self.ask_since());
                let is_known = match since {
                    Ok(Since::Ago(millis)) => {
                        let at_least = u64::from(millis);
                        // It may have taken the clip from a program that has ended.
                        let at_most = if self.keeps_clips(owner)? { None } else { slept().map(|slept| at_least + slept) };
                        age::begins_with(at_least, at_most);
                        at_most.is_some()
                    }
                    Ok(Since::Marked(mark)) => age::begins_with_mark(&mark),
                    Ok(Since::Changed(event)) => return Ok(Some(event)),
                    Ok(Since::Silence) => false,
                    Err(ConnectionError::IoError(error)) if error.kind() == io::ErrorKind::TimedOut => false,
                    Err(error) => return Err(native_error(error)),
                };
                if !is_known {
                    if let Some(mark) = crate::clipboard::ask_host_for_mark() {
                        age::begins_with_mark(&mark);
                    }
                }
                if self.is_wayland && self.keeps_clips(owner)? {
                    match self.ask_formats()? {
                        Ok(formats) => self.formats = Some(formats),
                        Err(event) => return Ok(Some(event)),
                    }
                }
                Ok(None)
            }

            /// Nobody waits long for the owner of a clip.
            fn soon<T>(&self, ask: impl FnOnce() -> T) -> T {
                self.connection.stream().startup_deadline.set(Some(Instant::now() + Duration::from_millis(500)));
                let answer = ask();
                self.connection.stream().startup_deadline.set(None);
                answer
            }

            /// The formats that the desktop offers, none if it does not answer, or the change that has happened
            /// meanwhile.
            fn ask_formats(&self) -> io::Result<Result<Vec<u32>, xfixes::SelectionNotifyEvent>> {
                let (targets, answer) = (self.atom("TARGETS")?, self.atom("RUSTDESK_SINCE")?);
                match self.soon(|| self.ask_owner(targets, answer)) {
                    Ok(Answer::Given(reply)) => {
                        Ok(Ok(reply.and_then(|reply| Some(reply.value32()?.collect())).unwrap_or_default()))
                    }
                    Ok(Answer::Changed(event)) => Ok(Err(event)),
                    Err(ConnectionError::IoError(error)) if error.kind() == io::ErrorKind::TimedOut => Ok(Ok(vec![])),
                    Err(error) => Err(native_error(error)),
                }
            }

            /// Asks the owner of the clipboard for `target`.
            fn ask_owner(&self, target: u32, property: u32) -> Result<Answer, ConnectionError> {
                let connection = &self.connection;
                connection.convert_selection(self.window, self.selection, target, property, 0u32)?;
                // Whoever waits for an event has to send the question himself.
                connection.flush()?;
                loop {
                    match connection.wait_for_event()? {
                        Event::XfixesSelectionNotify(event)
                            if event.window == self.window && event.selection == self.selection =>
                        {
                            return Ok(Answer::Changed(event));
                        }
                        Event::SelectionNotify(event) if event.requestor == self.window => {
                            if event.property != property { return Ok(Answer::Given(None)); }
                            // No program has a thousand formats.
                            let value = connection.get_property(true, self.window, property, AtomEnum::ANY, 0, 1000)?;
                            return match value.reply() {
                                Ok(reply) => Ok(Answer::Given(Some(reply))),
                                Err(x11rb_listener::errors::ReplyError::ConnectionError(error)) => Err(error),
                                Err(_) => Ok(Answer::Given(None)),
                            };
                        }
                        _ => {}
                    }
                }
            }

            /// Asks the owner since when it has the clipboard.
            fn ask_since(&self) -> Result<Since, ConnectionError> {
                let connection = &self.connection;
                let atom = |name: &str| -> Result<Option<u32>, ConnectionError> {
                    match connection.intern_atom(false, name.as_bytes())?.reply() {
                        Ok(reply) => Ok(Some(reply.atom)),
                        Err(x11rb_listener::errors::ReplyError::ConnectionError(error)) => Err(error),
                        Err(_) => Ok(None),
                    }
                };
                let (Some(targets), Some(mark), Some(timestamp), Some(answer), Some(clock)) = (atom("TARGETS")?,
                    atom(crate::clipboard::COPIED_FORMAT)?, atom("TIMESTAMP")?, atom("RUSTDESK_SINCE")?, atom("RUSTDESK_CLOCK")?)
                else { return Ok(Since::Silence) };
                let values = |reply: Option<GetPropertyReply>| -> Vec<u32> {
                    reply.and_then(|reply| Some(reply.value32()?.collect())).unwrap_or_default()
                };
                // xclip gives its clip for every format, and waits until all of it was read. So only what is offered.
                let offered = match self.ask_owner(targets, answer)? {
                    Answer::Changed(event) => return Ok(Since::Changed(event)),
                    Answer::Given(reply) => values(reply),
                };
                if offered.contains(&mark) {
                    return Ok(match self.ask_owner(mark, answer)? {
                        Answer::Changed(event) => Since::Changed(event),
                        Answer::Given(reply) => reply.map_or(Since::Silence, |reply| Since::Marked(reply.value)),
                    });
                }
                if !offered.contains(&timestamp) {
                    return Ok(Since::Silence);
                }
                let since = match self.ask_owner(timestamp, answer)? {
                    Answer::Changed(event) => return Ok(Since::Changed(event)),
                    Answer::Given(reply) => match values(reply)[..] {
                        // Zero is no time, but means "now".
                        [since] if since != 0 => since,
                        _ => return Ok(Since::Silence),
                    },
                };
                // Such a change says what the clock of the server shows.
                connection.change_property(PropMode::APPEND, self.window, clock, AtomEnum::STRING, 8, 0, &[])?;
                connection.flush()?;
                loop {
                    match connection.wait_for_event()? {
                        Event::XfixesSelectionNotify(event)
                            if event.window == self.window && event.selection == self.selection =>
                        {
                            return Ok(Since::Changed(event));
                        }
                        Event::PropertyNotify(event) if event.window == self.window && event.atom == clock => {
                            let ago = event.time.wrapping_sub(since);
                            // The clock begins again after 49 days.
                            return Ok(if ago <= i32::MAX as u32 { Since::Ago(ago) } else { Since::Silence });
                        }
                        _ => {}
                    }
                }
            }

            /// Returns a change that has happened meanwhile, and then only that one counts.
            fn note(&mut self, event: &xfixes::SelectionNotifyEvent) -> io::Result<Option<xfixes::SelectionNotifyEvent>> {
                let before = self.formats.take();
                let change = if event.owner == 0 || event.subtype != xfixes::SelectionEvent::SET_SELECTION_OWNER {
                    Change::Gone
                } else if !self.keeps_clips(event.owner)? {
                    let mark = self.mark_of(event.owner)?;
                    change_by_somebody(|_| mark)
                } else if !self.is_wayland {
                    Change::TakenOver
                } else {
                    let formats = match self.ask_formats()? {
                        Ok(formats) => formats,
                        Err(event) => {
                            self.formats = before;
                            return Ok(Some(event));
                        }
                    };
                    let is_put_back = is_put_back(before.as_deref(), &formats);
                    self.formats = Some(formats);
                    if is_put_back { Change::TakenOver } else { Change::Copied }
                };
                age::changed(change);
                Ok(None)
            }

            /// What another program of ours has noted on its window. This asks only the X server.
            fn mark_of(&self, window: u32) -> io::Result<Option<Vec<u8>>> {
                let mark = self.connection.get_property(false, window, self.atom(crate::clipboard::COPIED_FORMAT)?,
                    AtomEnum::STRING, 0, 4).map_err(native_error)?;
                match mark.reply() {
                    Ok(mark) => Ok((mark.format == 8).then_some(mark.value)),
                    Err(x11rb_listener::errors::ReplyError::ConnectionError(error)) => Err(native_error(error)),
                    // The window is gone already.
                    Err(_) => Ok(None),
                }
            }

            fn run(&mut self) -> io::Result<()> {
                let result = self.follow();
                // The end of the connection is no fault then.
                if self.connection.stream().stop.is_set() { return Ok(()); }
                result
            }

            fn follow(&mut self) -> io::Result<()> {
                age::begins();
                let mut found = self.look_back()?;
                loop {
                    let event = match found.take() {
                        Some(event) => Ok(Event::XfixesSelectionNotify(event)),
                        None => self.connection.wait_for_event(),
                    };
                    // Not only in the wait: there may always be another event.
                    if self.connection.stream().stop.is_set() { return Ok(()); }
                    match event.map_err(native_error)? {
                        Event::XfixesSelectionNotify(event)
                            if event.window == self.window && event.selection == self.selection =>
                        {
                            found = self.note(&event)?;
                            if found.is_some() { continue; }
                            match self.handler.on_clipboard_change() {
                                CallbackResult::Next => {},
                                CallbackResult::Stop => return Ok(()),
                                CallbackResult::StopWithError(error) => return Err(error),
                            }
                        }
                        Event::Error(error) => {
                            return Err(io::Error::new(io::ErrorKind::Other,
                                format!("X11 clipboard protocol error: {error:?}")));
                        }
                        _ => {},
                    }
                }
            }
        }

        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::wake_ups;

            /// As GNOME 50 does it: 1 is `UTF8_STRING`, 2 `text/plain;charset=utf-8`, and the others are of programs.
            #[test]
            fn a_copy_on_gnome_is_told_from_what_stays_of_an_ended_program() {
                let editor = [1, 2, 3, 4];
                let files = [1, 2, 5, 6, 7];
                let rest = [2, 1];
                for (before, now, expected) in [
                    (Some(&editor[..]), &editor[..], false),
                    (Some(&editor[..]), &files[..], false),
                    (Some(&files[..]), &editor[..], false),
                    (Some(&editor[..]), &rest[..], true),
                    (Some(&files[..]), &rest[..], true),
                    // A new text of a program that offers no more than that.
                    (Some(&rest[..]), &rest[..], false),
                    // A program for X11 had something, or nothing was there.
                    (None, &rest[..], false),
                    // The desktop has not answered.
                    (Some(&editor[..]), &[][..], false),
                    (Some(&[][..]), &editor[..], false),
                ] {
                    assert_eq!(is_put_back(before, now), expected, "{before:?} {now:?}");
                }
            }

            /// It runs from the start of the program, so it must not look around while nothing happens.
            #[test]
            fn a_listener_without_news_rests_and_ends_at_once() {
                let (socket, _server) = UnixStream::pair().unwrap();
                let (stream, _) = DefaultStream::from_unix_stream(socket).unwrap();
                let stop = Arc::new(Stop::new().unwrap());
                let stream = NativeStream { stream, startup_deadline: Cell::new(None), stop: Arc::clone(&stop) };
                let (sender, thread) = std::sync::mpsc::channel();
                let waiting = std::thread::spawn(move || {
                    sender.send(wake_ups::this_thread()).unwrap();
                    stream.poll(PollMode::Readable).map_err(|error| error.kind())
                });
                let threads = wake_ups::Threads::from([thread.recv().unwrap()]);
                assert_eq!(wake_ups::in_a_second(&threads), 0);
                let begin = Instant::now();
                drop(Shutdown::X11(stop));
                assert_eq!(waiting.join().unwrap(), Err(io::ErrorKind::ConnectionAborted));
                assert!(begin.elapsed() < Duration::from_millis(40), "{:?}", begin.elapsed());
            }
        }
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct SubscriptionIdentity {
        name: String,
        generation: u64,
    }

    enum CallbackTerminal {
        Stop,
        Error(String),
    }

    struct CallbackState {
        change_pending: bool,
        is_woken: bool,
        terminal: Option<CallbackTerminal>,
        receiver_alive: bool,
    }

    struct CallbackMailbox {
        state: Mutex<CallbackState>,
        ready: Condvar,
    }

    #[derive(Clone)]
    struct CallbackSender {
        mailbox: Arc<CallbackMailbox>,
    }

    impl CallbackSender {
        fn notify_change(&self) -> bool {
            let mut state = self.mailbox.state.lock().unwrap();
            if !state.receiver_alive {
                return false;
            }
            if state.terminal.is_none() {
                state.change_pending = true;
                self.mailbox.ready.notify_one();
            }
            true
        }

        fn notify_terminal(&self, terminal: CallbackTerminal) -> bool {
            let mut state = self.mailbox.state.lock().unwrap();
            if !state.receiver_alive {
                return false;
            }
            if state.terminal.is_none() {
                state.change_pending = false;
                state.terminal = Some(terminal);
                self.mailbox.ready.notify_one();
            }
            true
        }
    }

    pub struct CallbackReceiver {
        mailbox: Arc<CallbackMailbox>,
        identity: Option<Arc<SubscriptionIdentity>>,
    }

    /// Ends the wait of a subscriber who has something else to do.
    #[derive(Clone)]
    pub struct Waker(Arc<CallbackMailbox>);

    impl Waker {
        pub fn wake(&self) {
            self.0.state.lock().unwrap().is_woken = true;
            self.0.ready.notify_one();
        }
    }

    impl CallbackReceiver {
        pub fn waker(&self) -> Waker { Waker(Arc::clone(&self.mailbox)) }

        /// Returns `None` also when somebody has woken it.
        pub fn recv_timeout(&self, timeout: Duration) -> Option<CallbackResult> {
            let state = self.mailbox.state.lock().unwrap();
            let (mut state, wait_result) = self
                .mailbox
                .ready
                .wait_timeout_while(state, timeout, |state| {
                    state.receiver_alive && !state.change_pending && !state.is_woken && state.terminal.is_none()
                })
                .unwrap();
            state.is_woken = false;
            if let Some(terminal) = state.terminal.take() {
                return Some(match terminal {
                    CallbackTerminal::Stop => CallbackResult::Stop,
                    CallbackTerminal::Error(message) => {
                        CallbackResult::StopWithError(io::Error::new(io::ErrorKind::Other, message))
                    }
                });
            }
            if state.change_pending {
                state.change_pending = false;
                return Some(CallbackResult::Next);
            }
            if wait_result.timed_out() {
                return None;
            }
            None
        }
    }

    impl Drop for CallbackReceiver {
        fn drop(&mut self) {
            {
                let mut state = self.mailbox.state.lock().unwrap();
                state.receiver_alive = false;
                state.change_pending = false;
                state.terminal = None;
                self.mailbox.ready.notify_all();
            }
            if let Some(identity) = self.identity.take() {
                unsubscribe_exact(&identity);
            }
        }
    }

    pub struct ClipboardSubscription {
        identity: Arc<SubscriptionIdentity>,
    }

    impl ClipboardSubscription {
        pub fn close(&self) {
            unsubscribe_exact(&self.identity);
        }
    }

    impl Drop for ClipboardSubscription {
        fn drop(&mut self) {
            self.close();
        }
    }

    struct Subscriber {
        generation: u64,
        sender: CallbackSender,
    }

    #[derive(Default)]
    struct SubscriberRegistry {
        subscribers: HashMap<String, Subscriber>,
        terminal: Option<String>,
    }

    type Subscribers = Arc<Mutex<SubscriberRegistry>>;

    struct Handler {
        subscribers: Subscribers,
    }

    /// The questions about a change need a connection of their own on Linux, so they are asked only if they matter.
    static CTX: Mutex<Option<crate::clipboard::ClipboardContext>> = Mutex::new(None);

    /// Who has put a clip there that has just come to the clipboard: this program, another one of ours on this
    /// computer, or somebody who has copied something.
    pub(super) fn change_by_somebody(read_mark: impl FnOnce(&mut Option<crate::clipboard::ClipboardContext>) -> Option<Vec<u8>>) -> Change {
        let mut ctx = CTX.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        #[cfg(target_os = "windows")]
        if crate::clipboard::are_files_by_us() {
            // Otherwise a viewer on the same computer has brought them. It takes only what is newer than the clip before.
            return if age::is_coming() { Change::Brought } else { Change::TakenOver };
        }
        if age::is_coming() && crate::clipboard::is_set_by_us(&mut ctx) {
            return Change::Brought;
        }
        read_mark(&mut ctx).and_then(|mark| age::of_mark(&mark)).map_or(Change::Copied, Change::Marked)
    }

    /// Something is there that was copied before the listener has begun. The one for X11 finds out more itself.
    fn begins() {
        age::begins();
        let mark = crate::clipboard::read_mark(&mut CTX.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
        #[cfg(not(target_os = "macos"))]
        let mark = mark.or_else(crate::clipboard::ask_host_for_mark);
        if let Some(mark) = mark {
            age::begins_with_mark(&mark);
        }
    }

    /// Whether nothing is there. The listeners for Linux are told that with the change.
    #[cfg(not(target_os = "linux"))]
    fn is_cleared() -> bool {
        // Windows shows only text to the system, as which the host runs. So it cannot say that nothing is there.
        #[cfg(target_os = "windows")]
        if crate::platform::is_root() {
            return false;
        }
        crate::clipboard::is_empty(&mut CTX.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    const WATCH: &str = "clip-age";

    /// Keeps a listener running, so that this program knows how old a clip is when a session begins. It only
    /// notes when something changes.
    pub(crate) fn watch() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        const LONGEST_PAUSE: Duration = Duration::from_secs(300);
        let work = || {
            let mut pause = Duration::from_secs(1);
            loop {
                match subscribe(WATCH.to_owned()) {
                    Ok((_subscription, receiver)) => {
                        pause = Duration::from_secs(1);
                        while matches!(receiver.recv_timeout(LONGEST_PAUSE), None | Some(CallbackResult::Next)) {}
                    }
                    // There may be no display yet.
                    Err(error) => log::debug!("nobody watches the clipboard: {error}"),
                }
                std::thread::sleep(pause);
                pause = LONGEST_PAUSE.min(pause * 2);
            }
        };
        ONCE.call_once(|| {
            if let Err(error) = std::thread::Builder::new().name("rustdesk-clip-age".to_owned()).spawn(work) {
                log::error!("nobody watches the clipboard: {error}");
            }
        });
    }

    static CHANGES: AtomicU64 = AtomicU64::new(0);

    /// How often the clipboard has changed. Every change also wakes the subscribers.
    pub(crate) fn changes() -> u64 {
        CHANGES.load(Ordering::Relaxed)
    }

    impl ClipboardHandler for Handler {
        fn on_clipboard_change(&mut self) -> CallbackResult {
            // The listeners for Linux have noted it, because they know more.
            #[cfg(not(target_os = "linux"))]
            age::changed(if is_cleared() { Change::Gone } else { change_by_somebody(crate::clipboard::read_mark) });
            CHANGES.fetch_add(1, Ordering::Relaxed);
            let mut registry = self.subscribers.lock().unwrap();
            if registry.terminal.is_some() {
                return CallbackResult::Stop;
            }
            registry
                .subscribers
                .retain(|_, subscriber| subscriber.sender.notify_change());
            CallbackResult::Next
        }

        /// macOS does not tell when the clipboard changes. The user may paste right after the copy. Without a
        /// session only the age of the clip counts.
        fn sleep_interval(&self) -> Duration {
            let is_in_use = self.subscribers.lock().unwrap().subscribers.keys().any(|name| name != WATCH);
            Duration::from_millis(if is_in_use { 100 } else { 1_000 })
        }

        fn on_clipboard_error(&mut self, error: io::Error) -> CallbackResult {
            let msg = format!("Clipboard listener error: {}", error);
            notify_subscribers_terminal(&self.subscribers, &msg);
            CallbackResult::StopWithError(error)
        }
    }

    #[derive(Default)]
    pub struct ClipboardListener {
        subscribers: Subscribers,
        handle: Option<(Shutdown, JoinHandle<()>)>,
        next_generation: u64,
    }

    pub fn subscribe(name: String) -> ResultType<(ClipboardSubscription, CallbackReceiver)> {
        log::info!("Subscribe clipboard listener: {}", &name);
        let mut listener_lock = CLIPBOARD_LISTENER.lock().unwrap();
        let Some(generation) = listener_lock.next_generation.checked_add(1) else {
            bail!("Clipboard listener subscription identity exhausted");
        };
        listener_lock.next_generation = generation;
        let identity;
        let receiver;
        {
            let mut registry = listener_lock.subscribers.lock().unwrap();
            if let Some(error) = registry.terminal.as_ref() {
                bail!(error.clone());
            }
            if registry.subscribers.contains_key(&name) {
                bail!("Clipboard listener subscription already exists: {}", name);
            }
            identity = Arc::new(SubscriptionIdentity { name, generation });
            let (sender, new_receiver) = callback_mailbox(Some(Arc::clone(&identity)));
            receiver = new_receiver;
            registry
                .subscribers
                .insert(identity.name.clone(), Subscriber { generation, sender });
        }

        if listener_lock.handle.is_none() {
            log::info!("Start clipboard listener thread");
            let handler = Handler {
                subscribers: listener_lock.subscribers.clone(),
            };
            let (tx_start_res, rx_start_res) = channel();
            let h = match start_clipboard_master_thread(
                handler,
                listener_lock.subscribers.clone(),
                tx_start_res,
            ) {
                Ok(handle) => handle,
                Err(error) => {
                    remove_exact_subscriber(
                        &mut listener_lock.subscribers.lock().unwrap().subscribers,
                        &identity,
                    );
                    // Receiver retirement reacquires the listener lock.
                    drop(listener_lock);
                    drop(receiver);
                    return Err(error.into());
                }
            };
            let shutdown = match rx_start_res.recv() {
                Ok((Some(s), _)) => s,
                Ok((None, err)) => {
                    remove_exact_subscriber(
                        &mut listener_lock.subscribers.lock().unwrap().subscribers,
                        &identity,
                    );
                    if h.join().is_err() {
                        log::error!("Clipboard listener startup thread terminated by panic");
                    }
                    listener_lock.subscribers.lock().unwrap().terminal = None;
                    drop(listener_lock);
                    drop(receiver);
                    bail!(err);
                }

                Err(e) => {
                    remove_exact_subscriber(
                        &mut listener_lock.subscribers.lock().unwrap().subscribers,
                        &identity,
                    );
                    if h.join().is_err() {
                        log::error!("Clipboard listener startup thread terminated by panic");
                    }
                    listener_lock.subscribers.lock().unwrap().terminal = None;
                    drop(listener_lock);
                    drop(receiver);
                    bail!("Failed to create clipboard listener: {}", e);
                }
            };
            listener_lock.handle = Some((shutdown, h));
            log::info!("Clipboard listener thread started");
        }

        log::info!(
            "Clipboard listener subscribed: {} generation {}",
            identity.name,
            identity.generation
        );
        Ok((ClipboardSubscription { identity }, receiver))
    }

    fn unsubscribe_exact(identity: &SubscriptionIdentity) {
        log::info!(
            "Unsubscribe clipboard listener: {} generation {}",
            identity.name,
            identity.generation
        );
        let mut listener_lock = CLIPBOARD_LISTENER.lock().unwrap();
        let is_empty = {
            let mut registry = listener_lock.subscribers.lock().unwrap();
            if let Some(subscriber) = remove_exact_subscriber(&mut registry.subscribers, identity) {
                subscriber.sender.notify_terminal(CallbackTerminal::Stop);
            }
            registry.subscribers.is_empty()
        };
        if is_empty {
            if let Some((shutdown, h)) = listener_lock.handle.take() {
                log::info!("Stop clipboard listener thread");
                shutdown.signal();
                if h.join().is_err() {
                    log::error!("Clipboard listener thread terminated by panic");
                }
                log::info!("Clipboard listener thread stopped");
            }
            listener_lock.subscribers.lock().unwrap().terminal = None;
        }
        log::info!(
            "Clipboard listener unsubscribed: {} generation {}",
            identity.name,
            identity.generation
        );
    }

    fn callback_mailbox(
        identity: Option<Arc<SubscriptionIdentity>>,
    ) -> (CallbackSender, CallbackReceiver) {
        let mailbox = Arc::new(CallbackMailbox {
            state: Mutex::new(CallbackState {
                change_pending: false,
                is_woken: false,
                terminal: None,
                receiver_alive: true,
            }),
            ready: Condvar::new(),
        });
        (
            CallbackSender {
                mailbox: Arc::clone(&mailbox),
            },
            CallbackReceiver { mailbox, identity },
        )
    }

    fn remove_exact_subscriber(
        subscribers: &mut HashMap<String, Subscriber>,
        identity: &SubscriptionIdentity,
    ) -> Option<Subscriber> {
        let is_current = subscribers
            .get(&identity.name)
            .map(|subscriber| subscriber.generation == identity.generation)
            .unwrap_or(false);
        if is_current {
            subscribers.remove(&identity.name)
        } else {
            None
        }
    }

    fn notify_subscribers_terminal(subscribers: &Subscribers, message: &str) {
        let mut registry = subscribers.lock().unwrap();
        if registry.terminal.is_some() {
            return;
        }
        registry.terminal = Some(message.to_owned());
        registry.subscribers.retain(|_, subscriber| {
            subscriber
                .sender
                .notify_terminal(CallbackTerminal::Error(message.to_owned()))
        });
    }

    struct MasterExit(Subscribers);

    impl Drop for MasterExit {
        fn drop(&mut self) {
            notify_subscribers_terminal(&self.0, "Clipboard listener stopped unexpectedly");
        }
    }

    fn start_clipboard_master_thread(
        handler: impl ClipboardHandler + Send + 'static,
        subscribers: Subscribers,
        tx_start_res: Sender<(Option<Shutdown>, String)>,
    ) -> io::Result<JoinHandle<()>> {
        // https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmessage#:~:text=The%20window%20must%20belong%20to%20the%20current%20thread.
        std::thread::Builder::new().spawn(move || {
            let _exit = MasterExit(Arc::clone(&subscribers));
            match Master::new(handler) {
                Ok(mut master) => {
                    if let Err(retired) = tx_start_res
                        .send((Some(master.shutdown_channel()), "".to_owned()))
                    {
                        // Shutdown's zero-capacity send must not precede receiver destruction.
                        drop(master);
                        drop(retired);
                        log::error!("Clipboard listener startup observer retired");
                        return;
                    }
                    log::debug!("Clipboard listener started");
                    #[cfg(not(target_os = "linux"))]
                    if is_cleared() { age::begins_empty() } else { begins() }
                    let result = master.run();
                    age::ends();
                    if let Err(err) = result {
                        log::error!("Failed to run clipboard listener: {}", err);
                        notify_subscribers_terminal(
                            &subscribers,
                            &format!("Clipboard listener stopped with error: {}", err),
                        );
                    } else {
                        log::debug!("Clipboard listener stopped");
                    }
                }
                Err(err) => {
                    if tx_start_res
                        .send((
                            None,
                            format!("Failed to create clipboard listener: {}", err),
                        ))
                        .is_err()
                    {
                        log::error!("Clipboard listener startup failure observer retired");
                    }
                }
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn clipboard_native_error_is_terminal() {
            let subscribers = Subscribers::default();
            let (sender, receiver) = callback_mailbox(None);
            subscribers.lock().unwrap().subscribers.insert(
                "clipboard".to_owned(),
                Subscriber {
                    generation: 1,
                    sender,
                },
            );
            let mut handler = Handler {
                subscribers: Arc::clone(&subscribers),
            };
            match handler.on_clipboard_error(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "lost native peer",
            )) {
                CallbackResult::StopWithError(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe)
                }
                _ => panic!("native clipboard failure did not stop the master"),
            }
            assert!(matches!(handler.on_clipboard_change(), CallbackResult::Stop));
            assert!(matches!(
                receiver.recv_timeout(Duration::from_millis(1)),
                Some(CallbackResult::StopWithError(_))
            ));
            notify_subscribers_terminal(&subscribers, "later exit");
            assert!(receiver.recv_timeout(Duration::from_millis(1)).is_none());
            assert_eq!(
                subscribers.lock().unwrap().terminal.as_deref(),
                Some("Clipboard listener error: lost native peer")
            );
        }

        #[test]
        fn a_subscriber_can_be_woken_before_and_while_it_waits() {
            let (sender, receiver) = callback_mailbox(None);
            let begin = std::time::Instant::now();
            receiver.waker().wake();
            assert!(receiver.recv_timeout(Duration::from_secs(20)).is_none());
            let waker = receiver.waker();
            let waking = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                waker.wake();
            });
            assert!(receiver.recv_timeout(Duration::from_secs(20)).is_none());
            assert!(begin.elapsed() < Duration::from_secs(10));
            waking.join().unwrap();
            // It loses no change by that, and waits again afterwards.
            receiver.waker().wake();
            assert!(sender.notify_change());
            assert!(matches!(receiver.recv_timeout(Duration::from_secs(20)), Some(CallbackResult::Next)));
            let begin = std::time::Instant::now();
            assert!(receiver.recv_timeout(Duration::from_millis(50)).is_none());
            assert!(begin.elapsed() >= Duration::from_millis(50));
        }

        #[test]
        fn clipboard_master_exit_closes_the_registry() {
            let subscribers = Subscribers::default();
            let (sender, receiver) = callback_mailbox(None);
            subscribers.lock().unwrap().subscribers.insert(
                "clipboard".to_owned(),
                Subscriber {
                    generation: 1,
                    sender,
                },
            );
            drop(MasterExit(Arc::clone(&subscribers)));
            assert!(subscribers.lock().unwrap().terminal.is_some());
            assert!(matches!(
                receiver.recv_timeout(Duration::from_millis(1)),
                Some(CallbackResult::StopWithError(_))
            ));
        }

        #[test]
        fn clipboard_change_wakes_are_coalesced() {
            let (sender, receiver) = callback_mailbox(None);
            for _ in 0..1024 {
                assert!(sender.notify_change());
            }
            assert!(matches!(
                receiver.recv_timeout(Duration::from_millis(1)),
                Some(CallbackResult::Next)
            ));
            assert!(receiver.recv_timeout(Duration::from_millis(1)).is_none());
        }

        #[test]
        fn clipboard_terminal_error_supersedes_pending_change() {
            let (sender, receiver) = callback_mailbox(None);
            assert!(sender.notify_change());
            assert!(sender.notify_terminal(CallbackTerminal::Error("listener failed".to_owned())));
            match receiver.recv_timeout(Duration::from_millis(1)) {
                Some(CallbackResult::StopWithError(err)) => {
                    assert_eq!(err.to_string(), "listener failed");
                }
                _ => panic!("terminal clipboard error was not delivered first"),
            }
            assert!(receiver.recv_timeout(Duration::from_millis(1)).is_none());
        }

        #[test]
        fn clipboard_receiver_retirement_closes_admission() {
            let (sender, receiver) = callback_mailbox(None);
            drop(receiver);
            assert!(!sender.notify_change());
            assert!(!sender.notify_terminal(CallbackTerminal::Stop));
        }

        #[test]
        fn stale_clipboard_identity_cannot_remove_replacement() {
            let (sender, _receiver) = callback_mailbox(None);
            let mut subscribers = HashMap::new();
            subscribers.insert(
                "clipboard".to_owned(),
                Subscriber {
                    generation: 2,
                    sender,
                },
            );
            let stale = SubscriptionIdentity {
                name: "clipboard".to_owned(),
                generation: 1,
            };
            let current = SubscriptionIdentity {
                name: "clipboard".to_owned(),
                generation: 2,
            };
            assert!(remove_exact_subscriber(&mut subscribers, &stale).is_none());
            assert!(subscribers.contains_key("clipboard"));
            assert!(remove_exact_subscriber(&mut subscribers, &current).is_some());
            assert!(subscribers.is_empty());
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod native_tests;
}
