use crate::{
    client::*,
    flutter_ffi::{EventToUI, SessionID},
    ui_session_interface::{InvokeUiSession, Session},
};
use flutter_rust_bridge::StreamSink;
use scrap::picture_memory::Held;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::libloading::{Library, Symbol};
use hbb_common::{
    anyhow::anyhow, bail, config::LocalConfig, get_version_number, log, message_proto::*,
    rendezvous_proto::ConnType, ResultType,
};
use serde::Serialize;
use serde_json::json;
#[cfg(windows)]
use std::ffi::CStr;
#[cfg(target_os = "linux")]
use std::io::{Error as IoError, ErrorKind as IoErrorKind};
#[cfg(any(target_os = "android", test))]
use std::sync::{mpsc, Condvar, Mutex};
use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    ffi::CString,
    os::raw::{c_char, c_int, c_void},
    str::FromStr,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, RwLock,
    },
};

pub mod taken_frames;

/// tag "main" for [Desktop Main Page] and [Mobile (Client and Server)] (the mobile don't need multiple windows, only one global event stream is needed)
/// tag "cm" only for [Desktop CM Page]
pub(crate) const APP_TYPE_MAIN: &str = "main";
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const APP_TYPE_CM: &str = "cm";
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) const APP_TYPE_CM: &str = "main";

// Do not remove the following constants.
// Uncomment them when they are used.
// pub(crate) const APP_TYPE_DESKTOP_REMOTE: &str = "remote";
// pub(crate) const APP_TYPE_DESKTOP_FILE_TRANSFER: &str = "file transfer";
// pub(crate) const APP_TYPE_DESKTOP_PORT_FORWARD: &str = "port forward";

/// Real cursors have at most 256 pixels on a side. The window systems end the program, or freeze it, over very long ones.
const MAX_REMOTE_CURSOR_SIDE: usize = 1024;
const MAX_REMOTE_CURSOR_PIXELS: usize = MAX_REMOTE_CURSOR_SIDE * MAX_REMOTE_CURSOR_SIDE;
const MAX_REMOTE_CURSOR_RGBA_BYTES: usize = MAX_REMOTE_CURSOR_PIXELS * 4;
const CURSOR_SHAPE_CACHE_MAX_ENTRIES: usize = 64;
const CURSOR_SHAPE_CACHE_MAX_RGBA_BYTES: usize = 16 * 1024 * 1024;
// A terminal service holds at most this many sessions (`MAX_SESSIONS_PER_SERVICE`), so a longer
// restore list can only come from a peer that does not follow the protocol.
const MAX_RESTORED_TERMINAL_SESSIONS: usize = 64;
/// The most terminal output in one message. Our hosts send at most 256 KiB.
const MAX_TERMINAL_OUTPUT_BYTES: usize = 1024 * 1024;

pub type FlutterSession = Arc<Session<FlutterHandler>>;

lazy_static::lazy_static! {
    pub(crate) static ref CUR_SESSION_ID: RwLock<SessionID> = Default::default(); // For desktop only
    static ref GLOBAL_EVENT_STREAM: RwLock<HashMap<String, StreamSink<String>>> = Default::default(); // rust to dart event channel
}

#[cfg(any(target_os = "android", test))]
lazy_static::lazy_static! {
    static ref ANDROID_CLIENT_OWNER: RwLock<AndroidClientOwnerState> = Default::default();
}

#[derive(Default)]
struct AndroidClientOwnerState {
    generation: u64,
    session_id: Option<SessionID>,
    drain_barrier: u64,
}

impl AndroidClientOwnerState {
    fn begin(&mut self, drain_barrier: u64) -> Option<(u64, Option<SessionID>)> {
        let generation = self.generation.checked_add(1)?;
        if generation > i64::MAX as u64 {
            return None;
        }
        self.generation = generation;
        self.drain_barrier = drain_barrier;
        Some((generation, self.session_id.take()))
    }

    fn bind(&mut self, generation: u64, session_id: SessionID) -> bool {
        if generation != self.generation {
            return false;
        }
        match self.session_id {
            Some(current) => current == session_id,
            None => {
                self.session_id = Some(session_id);
                true
            }
        }
    }

    fn resume(&self, generation: u64, session_id: SessionID) -> Option<u64> {
        if generation == 0
            || generation > self.generation
            || self.session_id.as_ref() != Some(&session_id)
        {
            return None;
        }
        // The UUID names the Flutter isolate. If this is still the current isolate, return the
        // authoritative native generation even if Android interrupted the previous JNI response
        // before Kotlin recorded it; needlessly advancing here would drain this owner's sessions.
        Some(self.generation)
    }

    fn allows(&self, session_id: &SessionID) -> bool {
        self.session_id.as_ref() == Some(session_id)
    }

    fn admission_barrier(&self, session_id: &SessionID) -> Option<(u64, u64)> {
        self.allows(session_id)
            .then_some((self.generation, self.drain_barrier))
    }

    fn retire(&mut self, generation: u64, session_id: &SessionID) -> bool {
        if generation != self.generation || self.session_id.as_ref() != Some(session_id) {
            return false;
        }
        self.session_id = None;
        true
    }
}

fn remote_cursor_rgba_len(width: i32, height: i32) -> Option<usize> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    if width == 0
        || height == 0
        || width > MAX_REMOTE_CURSOR_SIDE
        || height > MAX_REMOTE_CURSOR_SIDE
    {
        return None;
    }
    Some(width * height * 4)
}

fn remote_cursor_rgba_for_ui(cd: &CursorData) -> Option<Vec<u8>> {
    let expected = remote_cursor_rgba_len(cd.width, cd.height)?;
    if cd.hotx < 0 || cd.hoty < 0 || cd.hotx >= cd.width || cd.hoty >= cd.height {
        log::warn!(
            "dropping remote cursor with invalid hotspot before Flutter handoff: hotx={}, hoty={}, width={}, height={}",
            cd.hotx,
            cd.hoty,
            cd.width,
            cd.height
        );
        return None;
    }
    let colors = match hbb_common::compress::try_decompress_with_limit(&cd.colors, expected) {
        Ok(colors) => colors,
        Err(err) => {
            log::warn!(
                "dropping compressed remote cursor before Flutter handoff: {}",
                err
            );
            return None;
        }
    };
    if colors.len() != expected || colors.len() > MAX_REMOTE_CURSOR_RGBA_BYTES {
        log::warn!(
            "dropping invalid remote cursor payload before Flutter handoff: width={}, height={}, bytes={}, expected={}, max={}",
            cd.width,
            cd.height,
            colors.len(),
            expected,
            MAX_REMOTE_CURSOR_RGBA_BYTES
        );
        return None;
    }
    Some(colors)
}

#[cfg(target_os = "windows")]
lazy_static::lazy_static! {
    pub static ref TEXTURE_RGBA_RENDERER_PLUGIN: ResultType<Library> = load_plugin_in_app_path("texture_rgba_renderer_plugin.dll");
}

#[cfg(target_os = "linux")]
lazy_static::lazy_static! {
    pub static ref TEXTURE_RGBA_RENDERER_PLUGIN: ResultType<Library> = load_linux_texture_plugin();
}

#[cfg(target_os = "macos")]
lazy_static::lazy_static! {
    pub static ref TEXTURE_RGBA_RENDERER_PLUGIN: ResultType<Library> =
        Ok(hbb_common::libloading::os::unix::Library::this().into());
}

#[cfg(target_os = "linux")]
const LINUX_TEXTURE_RGBA_RENDERER_PLUGIN: &str = "libtexture_rgba_renderer_plugin.so";

#[cfg(target_os = "linux")]
fn linux_texture_plugin_path(executable: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    if !executable.is_absolute()
        || executable.file_name().is_none()
        || !executable.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return Err(IoError::new(
            IoErrorKind::InvalidInput,
            "RustDesk executable path is not a clean absolute file path",
        ));
    }
    let parent = executable.parent().ok_or_else(|| {
        IoError::new(
            IoErrorKind::InvalidInput,
            "RustDesk executable path has no application directory",
        )
    })?;
    Ok(parent.join("lib").join(LINUX_TEXTURE_RGBA_RENDERER_PLUGIN))
}

#[cfg(target_os = "linux")]
fn load_linux_texture_plugin() -> ResultType<Library> {
    let path = linux_texture_plugin_path(&std::env::current_exe()?)?;
    Ok(unsafe { Library::new(path) }?)
}

#[cfg(all(target_os = "linux", test))]
mod linux_texture_plugin_path_tests {
    use super::*;

    #[test]
    fn r_s11gf_linux_texture_plugin_is_exactly_application_relative() {
        assert_eq!(
            linux_texture_plugin_path(std::path::Path::new("/usr/share/rustdesk/rustdesk"))
                .unwrap(),
            std::path::Path::new("/usr/share/rustdesk/lib/libtexture_rgba_renderer_plugin.so")
        );
        assert_eq!(
            linux_texture_plugin_path(std::path::Path::new("/tmp/bundle/rustdesk")).unwrap(),
            std::path::Path::new("/tmp/bundle/lib/libtexture_rgba_renderer_plugin.so")
        );
    }

    #[test]
    fn r_s11gf_linux_texture_plugin_rejects_ambient_or_unclean_roots() {
        assert!(linux_texture_plugin_path(std::path::Path::new("rustdesk")).is_err());
        assert!(linux_texture_plugin_path(std::path::Path::new(
            "/usr/share/rustdesk/../attacker/rustdesk"
        ))
        .is_err());
        assert!(linux_texture_plugin_path(std::path::Path::new("/")).is_err());
    }
}

// Move this function into `src/platform/windows.rs` if there're more calls to load plugins.
// Load dll with full path.
#[cfg(target_os = "windows")]
fn load_plugin_in_app_path(dll_name: &str) -> ResultType<Library> {
    let executable = std::env::current_exe()?;
    let Some(directory) = executable.parent() else {
        bail!("Invalid exe parent for {}", executable.display());
    };
    let path = directory.join(dll_name);
    if !path.exists() {
        bail!("{dll_name} not found");
    }
    Ok(unsafe { Library::new(path) }?)
}

/// FFI for rustdesk core's main entry.
/// Return true if the app should continue running with UI(possibly Flutter), false if the app should exit.
#[cfg(not(windows))]
#[no_mangle]
pub extern "C" fn rustdesk_core_main() -> bool {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if crate::core_main::core_main().is_some() {
        return true;
    } else {
        #[cfg(target_os = "macos")]
        std::process::exit(0);
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// In place of `rustdesk_core_main_args`, for the program inside `rustdesk-viewer.exe`.
#[cfg(windows)]
#[no_mangle]
pub extern "C" fn rustdesk_viewer_main_args(args_len: *mut c_int) -> *mut *mut c_char {
    unsafe { std::ptr::write(args_len, 0) };
    let arguments = std::env::args_os().skip(1).map(|argument| argument.to_string_lossy().into_owned());
    match crate::viewer_file::begin(arguments.collect()) {
        Ok(arguments) => {
            if !crate::platform::windows::bootstrap() {
                return std::ptr::null_mut() as _;
            }
            hbb_common::platform::windows::start_cpu_performance_monitor();
            rust_args_to_c_args(arguments, args_len)
        }
        Err(err) => {
            crate::viewer_file::tell(&err.to_string());
            std::ptr::null_mut() as _
        }
    }
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub extern "C" fn handle_applicationShouldOpenUntitledFile() {
    crate::platform::macos::handle_application_should_open_untitled_file();
}

#[cfg(windows)]
#[no_mangle]
pub extern "C" fn rustdesk_core_main_args(args_len: *mut c_int) -> *mut *mut c_char {
    unsafe { std::ptr::write(args_len, 0) };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if let Some(args) = crate::core_main::core_main() {
            return rust_args_to_c_args(args, args_len);
        }
        return std::ptr::null_mut() as _;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    return std::ptr::null_mut() as _;
}

#[cfg(windows)]
#[no_mangle]
pub unsafe extern "C" fn rustdesk_send_url_scheme(url: *const c_char) -> bool {
    if url.is_null() {
        return false;
    }
    let url = match CStr::from_ptr(url).to_str() {
        Ok(url) => url.trim(),
        Err(err) => {
            log::warn!("Rejected non-UTF-8 Windows URL IPC handoff: {}", err);
            return false;
        }
    };
    if url.is_empty() || !url.starts_with(&crate::get_uri_prefix()) {
        return false;
    }
    match crate::ipc::send_url_scheme(url.to_owned()) {
        Ok(()) => true,
        Err(err) => {
            log::debug!("Windows URL IPC handoff failed: {}", err);
            false
        }
    }
}

// https://gist.github.com/iskakaushik/1c5b8aa75c77479c33c4320913eebef6
#[cfg(windows)]
fn rust_args_to_c_args(args: Vec<String>, outlen: *mut c_int) -> *mut *mut c_char {
    let mut v = vec![];

    // Let's fill a vector with null-terminated strings
    for s in args {
        match CString::new(s) {
            Ok(s) => v.push(s),
            Err(_) => return std::ptr::null_mut() as _,
        }
    }

    // Turning each null-terminated string into a pointer.
    // `into_raw` takes ownershop, gives us the pointer and does NOT drop the data.
    let mut out = v.into_iter().map(|s| s.into_raw()).collect::<Vec<_>>();

    // Make sure we're not wasting space.
    out.shrink_to_fit();
    debug_assert!(out.len() == out.capacity());

    // Get the pointer to our vector.
    let len = out.len();
    let ptr = out.as_mut_ptr();
    std::mem::forget(out);

    // Let's write back the length the caller can expect
    unsafe { std::ptr::write(outlen, len as c_int) };

    // Finally return the data
    ptr
}

#[no_mangle]
pub unsafe extern "C" fn free_c_args(ptr: *mut *mut c_char, len: c_int) {
    let len = len as usize;

    // Get back our vector.
    // Previously we shrank to fit, so capacity == length.
    let v = Vec::from_raw_parts(ptr, len, len);

    // Now drop one string at a time.
    for elem in v {
        let s = CString::from_raw(elem);
        std::mem::drop(s);
    }

    // Afterwards the vector will be dropped and thus freed.
}

#[cfg(windows)]
#[no_mangle]
pub unsafe extern "C" fn get_rustdesk_app_name(buffer: *mut u16, length: i32) -> i32 {
    let name = crate::platform::wide_string(&crate::get_app_name());
    if length > name.len() as i32 {
        std::ptr::copy_nonoverlapping(name.as_ptr(), buffer, name.len());
        return 0;
    }
    -1
}

#[derive(Default)]
struct SessionHandler {
    event_stream: Option<StreamSink<EventToUI>>,
    // Mobile keeps one Activity/isolate owner while successive outgoing connections come and go.
    // Keep those identities separate so a delayed close for an old UI route cannot select its
    // replacement merely because both routes were created by the same isolate.
    client_owner_id: Option<SessionID>,
    keyboard_input: crate::flutter_keyboard::FlutterKeyboardRegistration,
    // displays of current session.
    // We need this variable to check if the display is in use before pushing rgba to flutter.
    displays: Vec<usize>,
    // The first video UI route has no caller-selected display yet. Bind the peer's bounded initial
    // display to this exact handler once, before PeerInfo is consumed or published. Existing-window
    // routes arrive with an explicit display selection and never use this marker.
    awaiting_initial_display: bool,
    // Cursor movement is high-rate presentation state, not a generic unbounded Dart event. Keep
    // one exact publication and only its latest successor for this UI stream.
    cursor_position: CursorPositionMailbox,
    // Cursor shape/data follows the same exact UI stream but owns a separate low-rate mailbox so
    // decoding or registering a custom cursor cannot queue unbounded Dart-port work.
    cursor_shape: CursorShapeMailbox,
    // Only an exact Dart acknowledgement proves that this handler has decoded a shape. This
    // bounded mirror decides whether a later reference may use the ID-only typed event.
    known_cursor_shapes: CursorShapeKnowledge,
    renderer: VideoRenderer,
    // One admitted peer screenshot belongs to this exact UI session. It is cleared when a new
    // request starts, consumed only through this session's UUID, and dropped with the handler.
    screenshot: Option<OwnedScreenshot>,
}

struct OwnedScreenshot {
    request_id: String,
    data: bytes::Bytes,
}

#[derive(Clone)]
pub struct FlutterHandler {
    // ui session id -> display handler data
    session_handlers: Arc<RwLock<HashMap<SessionID, SessionHandler>>>,
    // One software-render mailbox per exact UI session and display. A Dart view may keep the
    // publication outstanding until it acknowledges that exact key, so another window must not
    // release or replace it.
    display_rgbas: Arc<RwLock<HashMap<(SessionID, usize), RgbaData>>>,
    // Tokens are never reused within this peer-session handler. They distinguish a current
    // publication from delayed completion of an older Flutter event, including across stream
    // replacement for the same UI session UUID.
    rgba_publication_counter: Arc<AtomicU64>,
    // Counts the frames that UI sessions have requested, before each request is admitted.
    refresh_requests: Arc<AtomicU64>,
    cursor_position_publication_counter: Arc<AtomicU64>,
    cursor_shape_publication_counter: Arc<AtomicU64>,
    cursor_shape_revision_counter: Arc<AtomicU64>,
    cursor_shapes: Arc<RwLock<CursorShapeCache>>,
    current_cursor: Arc<RwLock<CurrentCursorPresentation>>,
    peer_info: Arc<RwLock<PeerInfo>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    hooks: Arc<RwLock<HashMap<String, SessionHook>>>,
    use_texture_render: Arc<AtomicBool>,
}

impl Default for FlutterHandler {
    fn default() -> Self {
        Self {
            session_handlers: Default::default(),
            display_rgbas: Default::default(),
            rgba_publication_counter: Default::default(),
            refresh_requests: Default::default(),
            cursor_position_publication_counter: Default::default(),
            cursor_shape_publication_counter: Default::default(),
            cursor_shape_revision_counter: Default::default(),
            cursor_shapes: Default::default(),
            current_cursor: Default::default(),
            peer_info: Default::default(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            hooks: Default::default(),
            use_texture_render: Arc::new(
                AtomicBool::new(crate::ui_interface::use_texture_render()),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CursorPositionValue {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CursorPositionPublication {
    position: CursorPositionValue,
    publication: u64,
}

#[derive(Default)]
struct CursorPositionMailbox {
    published: Option<CursorPositionPublication>,
    current: Option<CursorPositionValue>,
    delivery_failed: bool,
}

#[derive(Default)]
struct CurrentCursorPresentation {
    shape: Option<CursorShapeValue>,
    position: Option<CursorPositionValue>,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorPositionOffer {
    Pending,
    Published(CursorPositionPublication),
    Exhausted,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorPositionAcknowledgement {
    Ignored,
    Drained,
    Promoted(CursorPositionPublication),
    Exhausted,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorPositionRearm {
    Idle,
    Rearmed(CursorPositionPublication),
    Exhausted,
}

impl CursorPositionMailbox {
    fn offer<F>(
        &mut self,
        position: CursorPositionValue,
        next_publication: F,
    ) -> CursorPositionOffer
    where
        F: FnOnce() -> Option<u64>,
    {
        self.current = Some(position);
        if self.published.is_some() || self.delivery_failed {
            return CursorPositionOffer::Pending;
        }
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorPositionOffer::Exhausted;
        };
        let published = CursorPositionPublication {
            position,
            publication,
        };
        self.published = Some(published);
        CursorPositionOffer::Published(published)
    }

    fn acknowledge<F>(
        &mut self,
        expected: CursorPositionPublication,
        next_publication: F,
    ) -> CursorPositionAcknowledgement
    where
        F: FnOnce() -> Option<u64>,
    {
        if self.published != Some(expected) {
            return CursorPositionAcknowledgement::Ignored;
        }
        self.published = None;
        let Some(position) = self.current else {
            return CursorPositionAcknowledgement::Drained;
        };
        if position == expected.position {
            return CursorPositionAcknowledgement::Drained;
        }
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorPositionAcknowledgement::Exhausted;
        };
        let published = CursorPositionPublication {
            position,
            publication,
        };
        self.published = Some(published);
        CursorPositionAcknowledgement::Promoted(published)
    }

    fn rearm<F>(&mut self, next_publication: F) -> CursorPositionRearm
    where
        F: FnOnce() -> Option<u64>,
    {
        self.delivery_failed = false;
        let Some(position) = self.current else {
            self.published = None;
            return CursorPositionRearm::Idle;
        };
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorPositionRearm::Exhausted;
        };
        let published = CursorPositionPublication {
            position,
            publication,
        };
        self.published = Some(published);
        CursorPositionRearm::Rearmed(published)
    }

    fn invalidate_current(&mut self) {
        self.current = None;
    }

    fn delivery_failed(&mut self) {
        self.published = None;
        self.delivery_failed = true;
    }

    fn retain_current(&mut self, position: CursorPositionValue) {
        self.current = Some(position);
    }

    fn clear(&mut self) {
        self.published = None;
        self.current = None;
        self.delivery_failed = false;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RemoteCursorShape {
    id: String,
    revision: u64,
    hotx: i32,
    hoty: i32,
    width: i32,
    height: i32,
    rgba: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CursorShapeState {
    Available(Arc<RemoteCursorShape>),
    Unavailable(String),
}

impl CursorShapeState {
    fn identity(&self) -> (&str, u64) {
        match self {
            Self::Available(shape) => (&shape.id, shape.revision),
            Self::Unavailable(id) => (id, 0),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorShapeValue {
    state: CursorShapeState,
    include_data: bool,
}

impl CursorShapeValue {
    fn bind_to_knowledge(mut self, known: &mut CursorShapeKnowledge) -> Self {
        if let CursorShapeState::Available(shape) = &self.state {
            self.include_data = !known.contains(shape);
        }
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorShapePublication {
    value: CursorShapeValue,
    publication: u64,
}

#[derive(Default)]
struct CursorShapeMailbox {
    published: Option<CursorShapePublication>,
    current: Option<CursorShapeValue>,
    delivery_failed: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorShapeOffer {
    Pending,
    Published(CursorShapePublication),
    Exhausted,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorShapeAcknowledgement {
    Ignored,
    Drained,
    Promoted(CursorShapePublication),
    Exhausted,
}

#[derive(Debug, Eq, PartialEq)]
enum CursorShapeRearm {
    Idle,
    Rearmed(CursorShapePublication),
    Exhausted,
}

impl CursorShapeMailbox {
    fn offer<F>(&mut self, value: CursorShapeValue, next_publication: F) -> CursorShapeOffer
    where
        F: FnOnce() -> Option<u64>,
    {
        self.current = Some(value.clone());
        if self.published.is_some() || self.delivery_failed {
            return CursorShapeOffer::Pending;
        }
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorShapeOffer::Exhausted;
        };
        let published = CursorShapePublication { value, publication };
        self.published = Some(published.clone());
        CursorShapeOffer::Published(published)
    }

    fn acknowledge<F>(
        &mut self,
        id: &str,
        revision: u64,
        publication: u64,
        next_publication: F,
    ) -> CursorShapeAcknowledgement
    where
        F: FnOnce() -> Option<u64>,
    {
        let Some(published) = self.published.as_ref() else {
            return CursorShapeAcknowledgement::Ignored;
        };
        if published.value.state.identity() != (id, revision)
            || published.publication != publication
        {
            return CursorShapeAcknowledgement::Ignored;
        }
        let acknowledged = published.clone();
        self.published = None;
        let Some(current) = self.current.clone() else {
            return CursorShapeAcknowledgement::Drained;
        };
        if current == acknowledged.value {
            return CursorShapeAcknowledgement::Drained;
        }
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorShapeAcknowledgement::Exhausted;
        };
        let promoted = CursorShapePublication {
            value: current,
            publication,
        };
        self.published = Some(promoted.clone());
        CursorShapeAcknowledgement::Promoted(promoted)
    }

    fn rearm<F>(&mut self, next_publication: F) -> CursorShapeRearm
    where
        F: FnOnce() -> Option<u64>,
    {
        self.delivery_failed = false;
        let Some(current) = self.current.as_mut() else {
            self.published = None;
            return CursorShapeRearm::Idle;
        };
        // Keep this in `current` as well. Its acknowledgement would otherwise look like that of
        // another shape and announce this one again.
        if matches!(&current.state, CursorShapeState::Available(_)) {
            current.include_data = true;
        }
        let current = current.clone();
        let Some(publication) = next_publication() else {
            self.clear();
            return CursorShapeRearm::Exhausted;
        };
        let rearmed = CursorShapePublication {
            value: current,
            publication,
        };
        self.published = Some(rearmed.clone());
        CursorShapeRearm::Rearmed(rearmed)
    }

    fn delivery_failed(&mut self) {
        self.published = None;
        self.delivery_failed = true;
    }

    fn require_data_for(&mut self, publication: &CursorShapePublication) {
        if publication.value.include_data {
            return;
        }
        if let Some(current) = self.current.as_mut() {
            if current.state == publication.value.state {
                current.include_data = true;
            }
        }
    }

    fn retain_current(&mut self, value: CursorShapeValue) {
        self.current = Some(value);
    }

    fn clear(&mut self) {
        self.published = None;
        self.current = None;
        self.delivery_failed = false;
    }
}

struct CursorShapeCacheEntry {
    shape: Arc<RemoteCursorShape>,
    rgba_bytes: usize,
    last_used: u64,
}

#[derive(Default)]
struct CursorShapeCache {
    entries: HashMap<String, CursorShapeCacheEntry>,
    rgba_bytes: usize,
    use_counter: u64,
}

struct CursorShapeKnowledgeEntry {
    revision: u64,
    rgba_bytes: usize,
    last_used: u64,
}

#[derive(Default)]
struct CursorShapeKnowledge {
    entries: HashMap<String, CursorShapeKnowledgeEntry>,
    rgba_bytes: usize,
    use_counter: u64,
}

impl CursorShapeKnowledge {
    fn clear(&mut self) {
        self.entries.clear();
        self.rgba_bytes = 0;
        self.use_counter = 0;
    }

    fn next_use(&mut self) -> u64 {
        let Some(next) = self.use_counter.checked_add(1) else {
            self.clear();
            self.use_counter = 1;
            return 1;
        };
        self.use_counter = next;
        next
    }

    fn contains(&mut self, shape: &RemoteCursorShape) -> bool {
        if !self
            .entries
            .get(&shape.id)
            .is_some_and(|entry| entry.revision == shape.revision)
        {
            return false;
        }
        let last_used = self.next_use();
        let Some(entry) = self.entries.get_mut(&shape.id) else {
            return false;
        };
        entry.last_used = last_used;
        true
    }

    fn remove(&mut self, id: &str, revision: Option<u64>) {
        let should_remove = self
            .entries
            .get(id)
            .is_some_and(|entry| revision.map_or(true, |revision| entry.revision == revision));
        if !should_remove {
            return;
        }
        if let Some(removed) = self.entries.remove(id) {
            self.rgba_bytes = self.rgba_bytes.saturating_sub(removed.rgba_bytes);
        }
    }

    fn insert(&mut self, shape: &RemoteCursorShape) -> bool {
        let rgba_bytes = shape.rgba.len();
        if rgba_bytes == 0 || rgba_bytes > MAX_REMOTE_CURSOR_RGBA_BYTES {
            return false;
        }
        if let Some(previous) = self.entries.remove(&shape.id) {
            self.rgba_bytes = self.rgba_bytes.saturating_sub(previous.rgba_bytes);
        }
        let last_used = self.next_use();
        while self.entries.len() >= CURSOR_SHAPE_CACHE_MAX_ENTRIES
            || self
                .rgba_bytes
                .checked_add(rgba_bytes)
                .map_or(true, |total| total > CURSOR_SHAPE_CACHE_MAX_RGBA_BYTES)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(id, _)| id.clone())
            else {
                return false;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.rgba_bytes = self.rgba_bytes.saturating_sub(removed.rgba_bytes);
            }
        }
        self.rgba_bytes = match self.rgba_bytes.checked_add(rgba_bytes) {
            Some(total) => total,
            None => return false,
        };
        self.entries.insert(
            shape.id.clone(),
            CursorShapeKnowledgeEntry {
                revision: shape.revision,
                rgba_bytes,
                last_used,
            },
        );
        true
    }
}

impl CursorShapeCache {
    fn clear(&mut self) {
        self.entries.clear();
        self.rgba_bytes = 0;
        self.use_counter = 0;
    }

    fn next_use(&mut self) -> u64 {
        let Some(next) = self.use_counter.checked_add(1) else {
            self.clear();
            self.use_counter = 1;
            return 1;
        };
        self.use_counter = next;
        next
    }

    fn get(&mut self, id: &str) -> Option<Arc<RemoteCursorShape>> {
        if !self.entries.contains_key(id) {
            return None;
        }
        let last_used = self.next_use();
        let entry = self.entries.get_mut(id)?;
        entry.last_used = last_used;
        Some(Arc::clone(&entry.shape))
    }

    fn contains(&self, shape: &RemoteCursorShape) -> bool {
        self.entries
            .get(&shape.id)
            .is_some_and(|entry| entry.shape.revision == shape.revision)
    }

    fn remove(&mut self, id: &str, revision: Option<u64>) {
        let should_remove = self.entries.get(id).is_some_and(|entry| {
            revision.map_or(true, |revision| entry.shape.revision == revision)
        });
        if !should_remove {
            return;
        }
        if let Some(removed) = self.entries.remove(id) {
            self.rgba_bytes = self.rgba_bytes.saturating_sub(removed.rgba_bytes);
        }
    }

    fn insert(&mut self, shape: Arc<RemoteCursorShape>) -> bool {
        let rgba_bytes = shape.rgba.len();
        if rgba_bytes == 0 || rgba_bytes > MAX_REMOTE_CURSOR_RGBA_BYTES {
            return false;
        }
        if let Some(previous) = self.entries.remove(&shape.id) {
            self.rgba_bytes = self.rgba_bytes.saturating_sub(previous.rgba_bytes);
        }
        let last_used = self.next_use();
        while self.entries.len() >= CURSOR_SHAPE_CACHE_MAX_ENTRIES
            || self
                .rgba_bytes
                .checked_add(rgba_bytes)
                .map_or(true, |total| total > CURSOR_SHAPE_CACHE_MAX_RGBA_BYTES)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(id, _)| id.clone())
            else {
                return false;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.rgba_bytes = self.rgba_bytes.saturating_sub(removed.rgba_bytes);
            }
        }
        self.rgba_bytes = match self.rgba_bytes.checked_add(rgba_bytes) {
            Some(total) => total,
            None => return false,
        };
        self.entries.insert(
            shape.id.clone(),
            CursorShapeCacheEntry {
                shape,
                rgba_bytes,
                last_used,
            },
        );
        true
    }
}

fn is_cursor_position_topology_barrier(name: &str) -> bool {
    matches!(
        name,
        "peer_info"
            | "sync_peer_info"
            | "sync_platform_additions"
            | "switch_display"
            | "follow_current_display"
            | "use_texture_render"
    )
}

fn post_cursor_position(
    stream: &StreamSink<EventToUI>,
    publication: CursorPositionPublication,
) -> bool {
    stream.add(EventToUI::CursorPosition(
        publication.position.x,
        publication.position.y,
        publication.publication,
    ))
}

fn post_cursor_shape(stream: &StreamSink<EventToUI>, publication: &CursorShapePublication) -> bool {
    match &publication.value.state {
        CursorShapeState::Available(shape) if publication.value.include_data => {
            stream.add(EventToUI::CursorData(
                shape.id.clone(),
                shape.revision,
                shape.hotx,
                shape.hoty,
                shape.width,
                shape.height,
                shape.rgba.clone(),
                publication.publication,
            ))
        }
        CursorShapeState::Available(shape) => stream.add(EventToUI::CursorId(
            shape.id.clone(),
            shape.revision,
            publication.publication,
        )),
        CursorShapeState::Unavailable(id) => stream.add(EventToUI::CursorUnavailable(
            id.clone(),
            publication.publication,
        )),
    }
}

/// Describes one decoded picture. It travels with the pixels because the peer's display list and
/// this viewer's own requests both change independently of the video stream.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct RgbaFrameInfo {
    // The size the decoder gave this picture.
    width: usize,
    height: usize,
    // How many frames this viewer had requested when the picture was decoded. A picture that
    // answers a request always carries a higher count than one decoded before that request.
    refresh_requests: u64,
}

/// Copies one decoded picture into the form Dart takes: width, height and request count as
/// little-endian `u64`, then the pixel rows.
fn ui_rgba_frame(pixels: &[u8], info: RgbaFrameInfo) -> Vec<u8> {
    let header = [info.width as u64, info.height as u64, info.refresh_requests];
    let mut frame = Vec::with_capacity(std::mem::size_of_val(&header) + pixels.len());
    for field in header {
        frame.extend_from_slice(&field.to_le_bytes());
    }
    frame.extend_from_slice(pixels);
    frame
}

/// How many copies of a picture a window can hold when Dart draws it: three here, and in Dart and the engine those that are
/// on their way and the image that is shown.
const IMAGE_COPIES: usize = 8;
/// The same for a native texture: the picture that is being copied or waits, the one that is shown, and the texture itself.
const TEXTURE_COPIES: usize = 3;

#[derive(Default)]
struct RgbaData {
    // `data` is immutable while `valid` is true. The exact publication token atomically takes an
    // owned copy of the newest available bytes through the generated bridge, so Dart never borrows
    // a pointer into this allocation and native ownership does not depend on Flutter painting.
    data: Vec<u8>,
    valid: bool,
    publication: u64,
    // A suspended/throttled UI retains at most the newest frame that arrived while `data` was
    // published. Replacing this slot returns its previous allocation to the decoder immediately.
    pending: Option<Vec<u8>>,
    // Describes the newest bytes: `pending` when present, otherwise `data`.
    info: RgbaFrameInfo,
    // Empty reusable capacity from the previously published frame. This avoids allocating a third
    // frame buffer each time a delayed consumer catches up; it never represents queued work.
    spare: Vec<u8>,
    held: Held,
}

#[derive(Debug, Eq, PartialEq)]
enum RgbaOffer {
    Published(u64),
    Pending,
    Exhausted,
}

#[derive(Debug, Eq, PartialEq)]
enum RgbaRearm {
    Idle,
    Rearmed(u64),
    Exhausted,
}

impl RgbaData {
    fn offer_swap<F>(
        &mut self,
        incoming: &mut Vec<u8>,
        info: RgbaFrameInfo,
        next_publication: F,
    ) -> RgbaOffer
    where
        F: FnOnce() -> Option<u64>,
    {
        if !self.valid {
            let Some(publication) = next_publication() else {
                return RgbaOffer::Exhausted;
            };
            std::mem::swap(incoming, &mut self.data);
            self.info = info;
            self.valid = true;
            self.publication = publication;
            return RgbaOffer::Published(publication);
        }

        self.info = info;
        if let Some(pending) = self.pending.as_mut() {
            std::mem::swap(incoming, pending);
        } else {
            std::mem::swap(incoming, &mut self.spare);
            self.pending = Some(std::mem::take(&mut self.spare));
        }
        RgbaOffer::Pending
    }

    fn offer_copy<F>(
        &mut self,
        incoming: &[u8],
        info: RgbaFrameInfo,
        next_publication: F,
    ) -> RgbaOffer
    where
        F: FnOnce() -> Option<u64>,
    {
        if !self.valid {
            let Some(publication) = next_publication() else {
                return RgbaOffer::Exhausted;
            };
            self.info = info;
            self.valid = true;
            self.publication = publication;
            self.data.clear();
            self.data.extend_from_slice(incoming);
            return RgbaOffer::Published(publication);
        }
        self.info = info;
        if self.pending.is_none() {
            self.pending = Some(std::mem::take(&mut self.spare));
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.clear();
            pending.extend_from_slice(incoming);
        }
        RgbaOffer::Pending
    }

    fn take_latest(&mut self, publication: u64) -> Option<Vec<u8>> {
        if !self.valid || self.publication != publication {
            return None;
        }
        if let Some(mut latest) = self.pending.take() {
            std::mem::swap(&mut self.data, &mut latest);
            latest.clear();
            self.spare = latest;
        }
        self.valid = false;
        self.publication = 0;
        Some(ui_rgba_frame(&self.data, self.info))
    }

    fn rearm<F>(&mut self, next_publication: F) -> RgbaRearm
    where
        F: FnOnce() -> Option<u64>,
    {
        if !self.valid {
            return RgbaRearm::Idle;
        }
        let Some(publication) = next_publication() else {
            self.valid = false;
            self.publication = 0;
            self.pending = None;
            return RgbaRearm::Exhausted;
        };
        if let Some(mut latest) = self.pending.take() {
            std::mem::swap(&mut self.data, &mut latest);
            latest.clear();
            self.spare = latest;
        }
        self.publication = publication;
        RgbaRearm::Rearmed(publication)
    }
}

pub type FlutterRgbaRendererPluginTryOnRgba = unsafe extern "C" fn(
    texture_rgba: *mut c_void,
    buffer: *const u8,
    len: c_int,
    width: c_int,
    height: c_int,
    dst_rgba_stride: c_int,
) -> c_int;

pub type FlutterRgbaRendererPluginTryNotifyPending =
    unsafe extern "C" fn(texture_rgba: *mut c_void) -> c_int;

pub type FlutterRgbaRendererPluginIsPending =
    unsafe extern "C" fn(texture_rgba: *mut c_void) -> c_int;

fn commit_first_texture_notification<F>(
    render_notified: &mut bool,
    frame_admitted: bool,
    notify: F,
) -> bool
where
    F: FnOnce() -> bool,
{
    if !frame_admitted || *render_notified || !notify() {
        return false;
    }
    *render_notified = true;
    true
}

pub(super) type TextureRgbaPtr = usize;

struct DisplaySessionInfo {
    // TextureRgba pointer in flutter native.
    texture_rgba_ptr: TextureRgbaPtr,
    size: (usize, usize),
    render_notified: bool,
    held: Held,
}

// Video Texture Renderer in Flutter
#[derive(Clone)]
struct VideoRenderer {
    map_display_sessions: Arc<RwLock<HashMap<usize, DisplaySessionInfo>>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    on_rgba_func: Option<Symbol<'static, FlutterRgbaRendererPluginTryOnRgba>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    notify_pending_func: Option<Symbol<'static, FlutterRgbaRendererPluginTryNotifyPending>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    is_pending_func: Option<Symbol<'static, FlutterRgbaRendererPluginIsPending>>,
}

/// `T` has to be the type of the function with this name.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn texture_plugin_function<T>(name: &str) -> Option<Symbol<'static, T>> {
    let library = match &*TEXTURE_RGBA_RENDERER_PLUGIN {
        Ok(library) => library,
        Err(error) => {
            log::error!("Failed to load texture rgba renderer plugin, {error}");
            return None;
        }
    };
    unsafe { library.get::<T>(name.as_bytes()) }
        .map_err(|error| log::error!("Failed to find symbol {name}, {error}"))
        .ok()
}

impl Default for VideoRenderer {
    fn default() -> Self {
        Self {
            map_display_sessions: Default::default(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            on_rgba_func: texture_plugin_function("FlutterRgbaRendererPluginTryOnRgba"),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            notify_pending_func: texture_plugin_function("FlutterRgbaRendererPluginTryNotifyPending"),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            is_pending_func: texture_plugin_function("FlutterRgbaRendererPluginIsPending"),
        }
    }
}

impl VideoRenderer {
    /// Registers the size frames of this display must have, and returns whether it replaced a
    /// different one. Frames of the new size may already have been refused under the old one.
    #[inline]
    fn set_size(&mut self, display: usize, width: usize, height: usize) -> bool {
        let mut sessions_lock = self.map_display_sessions.write().unwrap();
        if let Some(info) = sessions_lock.get_mut(&display) {
            let resized = info.size != (0, 0) && info.size != (width, height);
            info.size = (width, height);
            info.render_notified = false;
            resized
        } else {
            sessions_lock.insert(
                display,
                DisplaySessionInfo {
                    texture_rgba_ptr: usize::default(),
                    size: (width, height),
                    render_notified: false,
                    held: Default::default(),
                },
            );
            false
        }
    }

    fn update_pixelbuffer_texture(
        &self,
        display: usize,
        ptr: usize,
        register: bool,
        request_frame: impl FnOnce() -> ResultType<()>,
    ) -> bool {
        if ptr == 0 {
            return false;
        }
        let mut sessions_lock = self.map_display_sessions.write().unwrap();
        if !register {
            let exact = sessions_lock
                .get(&display)
                .map_or(false, |info| info.texture_rgba_ptr == ptr);
            if !exact {
                return false;
            }
            sessions_lock.remove(&display);
            return true;
        }

        if let Some(info) = sessions_lock.get(&display) {
            if info.texture_rgba_ptr == ptr {
                return true;
            }
            if info.texture_rgba_ptr != usize::default() {
                log::error!(
                    "refusing pixelbuffer texture replacement from {} to {} for display {}",
                    info.texture_rgba_ptr,
                    ptr,
                    display
                );
                return false;
            }
        }
        // Frames decoded before publication have no texture destination. Admit a
        // fresh frame through the nonblocking mailbox while holding the publication
        // lock, so its decoder cannot outrun pointer installation. A request is
        // refused only between network rounds. The next round starts with a frame
        // of its own, and nothing would register this texture again.
        if let Err(err) = request_frame() {
            log::info!("texture for display {display} waits for the next network round: {err}");
        }
        if let Some(info) = sessions_lock.get_mut(&display) {
            info.texture_rgba_ptr = ptr;
            info.render_notified = false;
        } else {
            sessions_lock.insert(
                display,
                DisplaySessionInfo {
                    texture_rgba_ptr: ptr,
                    size: (0, 0),
                    render_notified: false,
                    held: Default::default(),
                },
            );
        }
        true
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn on_rgba<F>(
        &self,
        display: usize,
        rgba: &scrap::ImageRgb,
        notify: F,
    ) -> scrap::Result<()>
    where
        F: FnOnce() -> bool,
    {
        let mut write_lock = self.map_display_sessions.write().unwrap();
        let Some(info) = write_lock.get_mut(&display) else {
            return Ok(());
        };
        if info.texture_rgba_ptr == usize::default() {
            return Ok(());
        }

        if info.size.0 != rgba.w || info.size.1 != rgba.h {
            log::error!(
                "width/height mismatch: ({},{}) != ({},{})",
                info.size.0,
                info.size.1,
                rgba.w,
                rgba.h
            );
            // Peer info's handling is async and may be late than video frame's handling
            // Allow peer info not set, but not allow wrong width/height for correct local cursor position
            if info.size != (0, 0) {
                return Ok(());
            }
        }
        let Some(func) = &self.on_rgba_func else {
            return Ok(());
        };
        info.held.resize(rgba.raw.len() * TEXTURE_COPIES)?;
        let frame_admitted = unsafe {
            func(
                info.texture_rgba_ptr as _,
                rgba.raw.as_ptr() as _,
                rgba.raw.len() as _,
                rgba.w as _,
                rgba.h as _,
                rgba.align() as _,
            ) != 0
        };
        commit_first_texture_notification(&mut info.render_notified, frame_admitted, notify);
        Ok(())
    }

    pub fn reset_all_display_notification(&self) {
        let mut write_lock = self.map_display_sessions.write().unwrap();
        write_lock
            .values_mut()
            .map(|v| v.render_notified = false)
            .count();
    }

    /// Whether the texture of this display has a picture that the window has not taken yet. None: it has no texture.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn picture_waits(&self, display: usize) -> Option<bool> {
        let sessions = self.map_display_sessions.read().unwrap();
        let texture = sessions.get(&display)?.texture_rgba_ptr;
        let func = self.is_pending_func.as_ref().filter(|_| texture != usize::default())?;
        // Nobody gives the texture back while this holds the lock.
        Some(unsafe { func(texture as _) } != 0)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn notify_pending_frame(&self, display: usize) -> ResultType<()> {
        let sessions = self.map_display_sessions.read().unwrap();
        let Some(info) = sessions.get(&display) else {
            return Ok(());
        };
        if info.texture_rgba_ptr == usize::default() {
            return Ok(());
        }
        let Some(func) = &self.notify_pending_func else {
            bail!("desktop texture pending-frame notifier is unavailable");
        };
        if unsafe { func(info.texture_rgba_ptr as _) } == 0 {
            bail!("desktop texture pending-frame notification failed");
        }
        Ok(())
    }
}

impl FlutterHandler {
    fn session_handler_for_cursor_state(
        client_owner_id: SessionID,
        current: &CurrentCursorPresentation,
    ) -> SessionHandler {
        let mut handler = SessionHandler {
            client_owner_id: Some(client_owner_id),
            ..Default::default()
        };
        if let Some(shape) = current.shape.clone() {
            handler.cursor_shape.retain_current(shape);
        }
        if let Some(position) = current.position {
            handler.cursor_position.retain_current(position);
        }
        handler
    }

    fn set_exact_owned_display_size(
        &self,
        session_id: &SessionID,
        client_owner_id: &SessionID,
        display: usize,
        width: usize,
        height: usize,
        request_frame: impl FnOnce(),
    ) -> Option<bool> {
        let mut handlers = self.session_handlers.write().unwrap();
        let handler = handlers.get_mut(session_id)?;
        if handler.client_owner_id.as_ref() != Some(client_owner_id) {
            return Some(false);
        }
        Some(handler.set_owned_display_size(display, width, height, request_frame))
    }

    fn update_pixelbuffer_texture(
        &self,
        session_id: &SessionID,
        client_owner_id: &SessionID,
        display: usize,
        ptr: usize,
        register: bool,
        request_frame: impl FnOnce() -> ResultType<()>,
    ) -> Option<bool> {
        let handlers = self.session_handlers.read().unwrap();
        let handler = handlers.get(session_id)?;
        if handler.client_owner_id.as_ref() != Some(client_owner_id) {
            return Some(false);
        }
        if register && !handler.displays.contains(&display) {
            return Some(false);
        }
        Some(
            handler
                .renderer
                .update_pixelbuffer_texture(display, ptr, register, request_frame),
        )
    }
}

impl SessionHandler {
    /// Whether this view presents through native textures. One image can show only one display.
    /// Dart applies the same rule to the same admitted selection (`PeerInfo.forceTextureRender`).
    fn presents_textures(&self, use_texture_render: bool) -> bool {
        use_texture_render || self.displays.len() > 1
    }

    pub fn on_waiting_for_image_dialog_show(&self) {
        self.renderer.reset_all_display_notification();
        // rgba array render will notify every frame
    }

    /// Registers an owned display's size. Both render paths refuse frames of any other size, and a
    /// static screen sends nothing more by itself, so a changed size requests one frame.
    fn set_owned_display_size(
        &mut self,
        display: usize,
        width: usize,
        height: usize,
        request_frame: impl FnOnce(),
    ) -> bool {
        if !self.displays.contains(&display) {
            return false;
        }
        if self.renderer.set_size(display, width, height) {
            request_frame();
        }
        true
    }
}

fn bind_initial_display_owner(
    handlers: &mut HashMap<SessionID, SessionHandler>,
    current_display: i32,
    display_count: usize,
) -> ResultType<()> {
    let display = usize::try_from(current_display)
        .map_err(|_| anyhow!("initial peer display is negative"))?;
    if display >= display_count {
        bail!(
            "initial peer display {display} is outside the peer inventory of {}",
            display_count
        );
    }
    // After a new connection every window shows what it showed before. A display may be gone since then, for example because
    // its monitor was switched off. The window then shows the rest, or the display that the host names.
    for handler in handlers.values_mut().filter(|handler| !handler.displays.is_empty()) {
        handler.displays.retain(|shown| *shown < display_count);
        if handler.displays.is_empty() {
            handler.displays.push(display);
        }
    }
    let pending = handlers
        .iter()
        .filter_map(|(session_id, handler)| handler.awaiting_initial_display.then_some(*session_id))
        .collect::<Vec<_>>();
    if pending.len() > 1 {
        bail!("more than one UI owner is awaiting the initial peer display");
    }
    let Some(session_id) = pending.first() else {
        if handlers.is_empty() || handlers.values().any(|handler| handler.displays.is_empty()) {
            bail!("no explicit UI owner exists for the initial peer display");
        }
        return Ok(());
    };
    if handlers.iter().any(|(other_session_id, handler)| {
        other_session_id != session_id && handler.displays.is_empty()
    }) {
        bail!("an unmarked UI owner has no explicit initial display selection");
    }
    let handler = handlers
        .get_mut(session_id)
        .ok_or_else(|| anyhow!("initial peer display owner disappeared"))?;
    if !handler.displays.is_empty() {
        bail!("initial peer display owner already has an explicit display selection");
    }
    handler.displays.push(display);
    handler.awaiting_initial_display = false;
    Ok(())
}

impl FlutterHandler {
    /// Push an event to all the event queues.
    /// An event is stored as json in the event queues.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the event.
    /// * `event` - Fields of the event content.
    pub fn push_event<V>(&self, name: &str, event: &[(&str, V)], excludes: &[&SessionID])
    where
        V: Sized + Serialize + Clone,
    {
        self.push_event_(name, event, &[], excludes);
    }

    pub fn push_event_to<V>(&self, name: &str, event: &[(&str, V)], include: &[&SessionID])
    where
        V: Sized + Serialize + Clone,
    {
        self.push_event_(name, event, include, &[]);
    }

    pub fn push_event_<V>(
        &self,
        name: &str,
        event: &[(&str, V)],
        includes: &[&SessionID],
        excludes: &[&SessionID],
    ) where
        V: Sized + Serialize + Clone,
    {
        let mut h: HashMap<&str, serde_json::Value> =
            event.iter().map(|(k, v)| (*k, json!(*v))).collect();
        debug_assert!(h.get("name").is_none());
        h.insert("name", json!(name));
        let out = serde_json::ser::to_string(&h).unwrap_or("".to_owned());
        let should_push = |sid: &SessionID| {
            if includes.is_empty() {
                !excludes.contains(&sid)
            } else {
                includes.contains(&sid)
            }
        };
        if is_cursor_position_topology_barrier(name) {
            let mut current_cursor = self.current_cursor.write().unwrap();
            current_cursor.position = None;
            let mut sessions = self.session_handlers.write().unwrap();
            for (sid, session) in sessions.iter_mut() {
                if should_push(sid) {
                    // A retained cursor sample observed before this topology event cannot be
                    // published afterward and interpreted against the new geometry.
                    session.cursor_position.invalidate_current();
                    if let Some(stream) = &session.event_stream {
                        stream.add(EventToUI::Event(out.clone()));
                    }
                }
            }
            drop(sessions);
            drop(current_cursor);
        } else {
            for (sid, session) in self.session_handlers.read().unwrap().iter() {
                if should_push(sid) {
                    if let Some(stream) = &session.event_stream {
                        stream.add(EventToUI::Event(out.clone()));
                    }
                }
            }
        }
    }

    fn next_cursor_position_publication(&self) -> Option<u64> {
        self.cursor_position_publication_counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current
                    .checked_add(1)
                    .filter(|next| *next <= i64::MAX as u64)
            })
            .ok()
            .and_then(|previous| previous.checked_add(1))
    }

    fn next_cursor_shape_publication(&self) -> Option<u64> {
        self.cursor_shape_publication_counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current
                    .checked_add(1)
                    .filter(|next| *next <= i64::MAX as u64)
            })
            .ok()
            .and_then(|previous| previous.checked_add(1))
    }

    fn next_cursor_shape_revision(&self) -> Option<u64> {
        self.cursor_shape_revision_counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current
                    .checked_add(1)
                    .filter(|next| *next <= i64::MAX as u64)
            })
            .ok()
            .and_then(|previous| previous.checked_add(1))
    }

    fn take_cursor_position(
        &self,
        session_id: &SessionID,
        client_owner_id: &SessionID,
        expected: CursorPositionPublication,
    ) -> bool {
        let mut handlers = self.session_handlers.write().unwrap();
        let Some(handler) = handlers
            .get_mut(session_id)
            .filter(|handler| handler.client_owner_id.as_ref() == Some(client_owner_id))
        else {
            return false;
        };
        match handler
            .cursor_position
            .acknowledge(expected, || self.next_cursor_position_publication())
        {
            CursorPositionAcknowledgement::Ignored => false,
            CursorPositionAcknowledgement::Drained => true,
            CursorPositionAcknowledgement::Promoted(next) => {
                if let Some(stream) = &handler.event_stream {
                    if !post_cursor_position(stream, next) {
                        handler.cursor_position.delivery_failed();
                    }
                }
                true
            }
            CursorPositionAcknowledgement::Exhausted => {
                log::error!("cursor-position publication space exhausted");
                true
            }
        }
    }

    fn take_cursor_shape(
        &self,
        session_id: &SessionID,
        client_owner_id: &SessionID,
        id: &str,
        revision: u64,
        publication: u64,
        accepted: bool,
    ) -> bool {
        let mut handlers = self.session_handlers.write().unwrap();
        let Some(handler) = handlers
            .get_mut(session_id)
            .filter(|handler| handler.client_owner_id.as_ref() == Some(client_owner_id))
        else {
            return false;
        };
        let Some(acknowledged) = handler
            .cursor_shape
            .published
            .as_ref()
            .filter(|published| {
                published.value.state.identity() == (id, revision)
                    && published.publication == publication
            })
            .cloned()
        else {
            return false;
        };
        match &acknowledged.value.state {
            CursorShapeState::Available(shape) if accepted => {
                if !handler.known_cursor_shapes.insert(shape) {
                    log::warn!("cursor-shape knowledge cache refused a bounded entry");
                }
            }
            CursorShapeState::Available(shape) => {
                handler
                    .known_cursor_shapes
                    .remove(&shape.id, Some(shape.revision));
                handler.cursor_shape.require_data_for(&acknowledged);
            }
            CursorShapeState::Unavailable(unavailable_id) => {
                handler.known_cursor_shapes.remove(unavailable_id, None);
            }
        }
        match handler
            .cursor_shape
            .acknowledge(id, revision, publication, || {
                self.next_cursor_shape_publication()
            }) {
            CursorShapeAcknowledgement::Ignored => false,
            CursorShapeAcknowledgement::Drained => true,
            CursorShapeAcknowledgement::Promoted(mut next) => {
                next.value = next
                    .value
                    .bind_to_knowledge(&mut handler.known_cursor_shapes);
                if let Some(stream) = &handler.event_stream {
                    if !post_cursor_shape(stream, &next) {
                        handler.cursor_shape.delivery_failed();
                    }
                }
                true
            }
            CursorShapeAcknowledgement::Exhausted => {
                log::error!("cursor-shape publication space exhausted");
                true
            }
        }
    }

    fn offer_cursor_shape(&self, value: CursorShapeValue) {
        let mut current_cursor = self.current_cursor.write().unwrap();
        current_cursor.shape = Some(value.clone());
        for handler in self.session_handlers.write().unwrap().values_mut() {
            let value = value
                .clone()
                .bind_to_knowledge(&mut handler.known_cursor_shapes);
            let Some(stream) = handler.event_stream.as_ref() else {
                handler.cursor_shape.retain_current(value);
                continue;
            };
            match handler
                .cursor_shape
                .offer(value, || self.next_cursor_shape_publication())
            {
                CursorShapeOffer::Pending => {}
                CursorShapeOffer::Published(publication) => {
                    if !post_cursor_shape(stream, &publication) {
                        handler.cursor_shape.delivery_failed();
                    }
                }
                CursorShapeOffer::Exhausted => {
                    log::error!("cursor-shape publication space exhausted");
                    handler.cursor_shape.clear();
                }
            }
        }
        drop(current_cursor);
    }

    pub(crate) fn begin_screenshot_request(&self, session_id: &SessionID) -> bool {
        let mut handlers = self.session_handlers.write().unwrap();
        let Some(handler) = handlers.get_mut(session_id) else {
            return false;
        };
        handler.screenshot = None;
        true
    }

    pub(crate) fn take_screenshot(
        &self,
        session_id: &SessionID,
        request_id: &str,
    ) -> Option<bytes::Bytes> {
        let mut handlers = self.session_handlers.write().unwrap();
        let handler = handlers.get_mut(session_id)?;
        if handler
            .screenshot
            .as_ref()
            .map(|screenshot| screenshot.request_id.as_str())
            != Some(request_id)
        {
            return None;
        }
        handler.screenshot.take().map(|screenshot| screenshot.data)
    }

    fn make_displays_msg(displays: &Vec<DisplayInfo>) -> String {
        let mut msg_vec = Vec::new();
        for ref d in displays.iter() {
            let mut h: HashMap<&str, i32> = Default::default();
            h.insert("x", d.x);
            h.insert("y", d.y);
            h.insert("width", d.width);
            h.insert("height", d.height);
            h.insert("cursor_embedded", if d.cursor_embedded { 1 } else { 0 });
            if let Some(original_resolution) = d.original_resolution.as_ref() {
                h.insert("original_width", original_resolution.width);
                h.insert("original_height", original_resolution.height);
            }
            // Don't convert scale (x 100) to i32 directly.
            // (d.scale * 100.0f64) as i32 may produces inaccuracies.
            //
            // Example: GNOME Wayland with Fractional Scaling enabled:
            // - Physical resolution: 2560x1600
            // - Logical resolution: 1074x1065
            // - Scale factor: 150%
            // Passing physical dimensions and scale factor prevents accurate logical resolution calculation
            // since 2560/1.5 = 1706.666... (rounded to 1706.67) and 1600/1.5 = 1066.666... (rounded to 1066.67)
            // h.insert("scale", (d.scale * 100.0f64) as i32);

            // Send scaled_width for accurate logical scale calculation.
            if d.scale > 0.0 {
                let scaled_width = (d.width as f64 / d.scale).round() as i32;
                h.insert("scaled_width", scaled_width);
            }
            msg_vec.push(h);
        }
        serde_json::ser::to_string(&msg_vec).unwrap_or("".to_owned())
    }

    /// Selects the configured renderer and announces it. The caller then requests a frame.
    pub fn change_renderer(&self, texture_render_option: &str) {
        self.use_texture_render
            .store(crate::ui_interface::use_texture_render(), Ordering::Relaxed);
        self.begin_presentation_round("use_texture_render", &[("v", texture_render_option)]);
    }

    /// Hands every UI over to a new connection round or renderer.
    ///
    /// Software frames of the predecessor are retired before the event. Bytes the UI took before
    /// it therefore belong to the predecessor, and bytes it takes afterwards to the successor. The
    /// first texture frame is announced only once, so that announcement is re-opened after the
    /// event: one that slipped in ahead of it is ignored as the predecessor's.
    fn begin_presentation_round<V>(&self, name: &str, event: &[(&str, V)])
    where
        V: Sized + Serialize + Clone,
    {
        self.display_rgbas.write().unwrap().clear();
        self.push_event(name, event, &[]);
        for handler in self.session_handlers.read().unwrap().values() {
            handler.renderer.reset_all_display_notification();
        }
    }

    fn next_rgba_publication(&self) -> Option<u64> {
        self.rgba_publication_counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current
                    .checked_add(1)
                    .filter(|next| *next <= i64::MAX as u64)
            })
            .ok()
            .and_then(|previous| previous.checked_add(1))
    }

    fn offer_rgba_to_sessions(
        &self,
        session_ids: &[SessionID],
        display: usize,
        incoming: &mut Vec<u8>,
        info: RgbaFrameInfo,
    ) -> Vec<(SessionID, u64)> {
        let Some((last, preceding)) = session_ids.split_last() else {
            return Vec::new();
        };
        let mut mailboxes = self.display_rgbas.write().unwrap();
        let mut notify = Vec::new();
        for session_id in preceding {
            let key = (*session_id, display);
            let offer = mailboxes
                .entry(key)
                .or_default()
                .offer_copy(incoming, info, || self.next_rgba_publication());
            match offer {
                RgbaOffer::Published(publication) => {
                    notify.push((*session_id, publication));
                }
                RgbaOffer::Pending => {}
                RgbaOffer::Exhausted => {
                    mailboxes.remove(&key);
                }
            }
        }
        let key = (*last, display);
        let offer = mailboxes
            .entry(key)
            .or_default()
            .offer_swap(incoming, info, || self.next_rgba_publication());
        match offer {
            RgbaOffer::Published(publication) => {
                notify.push((*last, publication));
            }
            RgbaOffer::Pending => {}
            RgbaOffer::Exhausted => {
                mailboxes.remove(&key);
            }
        }
        notify
    }

    fn take_latest_rgba(
        &self,
        session_id: &SessionID,
        display: usize,
        publication: u64,
    ) -> Option<Vec<u8>> {
        self.display_rgbas
            .write()
            .unwrap()
            .get_mut(&(*session_id, display))
            .and_then(|rgba| rgba.take_latest(publication))
    }

    fn rearm_rgba_for_stream_replacement<F>(
        &self,
        session_id: &SessionID,
        mut notify: F,
    ) -> ResultType<()>
    where
        F: FnMut(usize, u64) -> bool,
    {
        // The caller retains the exact handler-owner write guard while replacing its stream.
        // Rotate every live publication before the new stream can observe it, so an asynchronous
        // acknowledgement from the predecessor stream cannot copy, drain, or promote successor
        // state. Posting is nonblocking and remains under this mailbox guard until every exact
        // display has either committed to the replacement stream or the whole session mailbox is
        // retired on refusal.
        let mut mailboxes = self.display_rgbas.write().unwrap();
        let mut publications = Vec::new();
        let mut failure = None;
        for ((owner, display), mailbox) in mailboxes.iter_mut() {
            if owner != session_id {
                continue;
            }
            match mailbox.rearm(|| self.next_rgba_publication()) {
                RgbaRearm::Idle => {}
                RgbaRearm::Rearmed(publication) => {
                    if publications.len() >= MAX_PEER_VIDEO_DISPLAYS {
                        failure = Some("software RGBA stream replacement exceeded its display cap");
                        break;
                    }
                    publications.push((*display, publication));
                }
                RgbaRearm::Exhausted => {
                    failure = Some("software RGBA stream-replacement publication is exhausted");
                    break;
                }
            }
        }
        if let Some(error) = failure {
            mailboxes.retain(|(owner, _), _| owner != session_id);
            bail!(error);
        }
        publications.sort_unstable_by_key(|(display, _)| *display);
        for (display, publication) in publications {
            if !notify(display, publication) {
                mailboxes.retain(|(owner, _), _| owner != session_id);
                bail!("software RGBA stream replacement was rejected by its exact UI stream");
            }
        }
        Ok(())
    }

    fn rearm_rgba_for_presentation_recovery(
        &self,
        session_id: &SessionID,
        display: usize,
        event_stream: Option<&StreamSink<EventToUI>>,
    ) -> ResultType<()> {
        let rearm = {
            let mut mailboxes = self.display_rgbas.write().unwrap();
            let Some(mailbox) = mailboxes.get_mut(&(*session_id, display)) else {
                return Ok(());
            };
            let result = mailbox.rearm(|| self.next_rgba_publication());
            if result == RgbaRearm::Exhausted {
                mailboxes.remove(&(*session_id, display));
            }
            result
        };
        let RgbaRearm::Rearmed(publication) = rearm else {
            if rearm == RgbaRearm::Exhausted {
                bail!("software RGBA presentation publication is exhausted");
            }
            return Ok(());
        };
        let delivered = event_stream.map_or(false, |stream| {
            stream.add(EventToUI::Rgba(display, publication))
        });
        if delivered {
            return Ok(());
        }
        self.display_rgbas
            .write()
            .unwrap()
            .remove(&(*session_id, display));
        bail!("software RGBA presentation re-arm was rejected by its exact UI stream")
    }

    fn retire_rgba_session(&self, session_id: &SessionID) {
        self.display_rgbas
            .write()
            .unwrap()
            .retain(|(owner, _), _| owner != session_id);
    }

    /// Several displays are shown through textures (`presents_textures`). The images of the one that was shown before would
    /// only take their memory beside them.
    fn retire_rgba_displays_except(&self, session_id: &SessionID, displays: &[i32]) {
        let kept = match displays {
            [display] => usize::try_from(*display).ok(),
            _ => None,
        };
        self.display_rgbas
            .write()
            .unwrap()
            .retain(|(owner, display), _| owner != session_id || Some(*display) == kept);
    }
}

impl InvokeUiSession for FlutterHandler {
    fn set_cursor_data(&self, cd: CursorData) {
        let id = cd.id.to_string();
        let Some(colors) = remote_cursor_rgba_for_ui(&cd) else {
            self.cursor_shapes.write().unwrap().remove(&id, None);
            self.offer_cursor_shape(CursorShapeValue {
                state: CursorShapeState::Unavailable(id),
                include_data: false,
            });
            return;
        };
        let Some(revision) = self.next_cursor_shape_revision() else {
            log::error!("cursor-shape revision space exhausted");
            self.cursor_shapes.write().unwrap().clear();
            self.offer_cursor_shape(CursorShapeValue {
                state: CursorShapeState::Unavailable(id),
                include_data: false,
            });
            return;
        };
        let shape = Arc::new(RemoteCursorShape {
            id,
            revision,
            hotx: cd.hotx,
            hoty: cd.hoty,
            width: cd.width,
            height: cd.height,
            rgba: colors,
        });
        if !self
            .cursor_shapes
            .write()
            .unwrap()
            .insert(Arc::clone(&shape))
        {
            log::warn!("cursor-shape cache refused a bounded entry");
            self.offer_cursor_shape(CursorShapeValue {
                state: CursorShapeState::Unavailable(shape.id.clone()),
                include_data: false,
            });
            return;
        }
        self.offer_cursor_shape(CursorShapeValue {
            state: CursorShapeState::Available(shape),
            include_data: true,
        });
    }

    fn set_cursor_id(&self, id: String) {
        let shape = self.cursor_shapes.write().unwrap().get(&id);
        self.offer_cursor_shape(CursorShapeValue {
            state: match shape {
                Some(shape) => CursorShapeState::Available(shape),
                None => CursorShapeState::Unavailable(id),
            },
            include_data: false,
        });
    }

    fn set_cursor_position(&self, cp: CursorPosition) {
        let position = CursorPositionValue { x: cp.x, y: cp.y };
        let mut current_cursor = self.current_cursor.write().unwrap();
        current_cursor.position = Some(position);
        for handler in self.session_handlers.write().unwrap().values_mut() {
            let Some(stream) = handler.event_stream.as_ref() else {
                handler.cursor_position.retain_current(position);
                continue;
            };
            match handler
                .cursor_position
                .offer(position, || self.next_cursor_position_publication())
            {
                CursorPositionOffer::Pending => {}
                CursorPositionOffer::Published(publication) => {
                    if !post_cursor_position(stream, publication) {
                        handler.cursor_position.delivery_failed();
                    }
                }
                CursorPositionOffer::Exhausted => {
                    log::error!("cursor-position publication space exhausted");
                    handler.cursor_position.clear();
                }
            }
        }
        drop(current_cursor);
    }

    /// unused in flutter, use switch_display or set_peer_info
    fn set_display(&self, _x: i32, _y: i32, _w: i32, _h: i32, _cursor_embedded: bool, _scale: f64) {
    }

    fn update_privacy_mode(&self) {
        self.push_event::<&str>("update_privacy_mode", &[], &[]);
    }

    fn set_permission(&self, name: &str, value: bool) {
        self.push_event("permission", &[(name, &value.to_string())], &[]);
    }

    // unused in flutter
    fn close_success(&self) {}

    fn update_quality_status(&self, status: QualityStatus) {
        const NULL: String = String::new();
        self.push_event(
            "update_quality_status",
            &[
                ("speed", &status.speed.map_or(NULL, |it| it)),
                (
                    "fps",
                    &serde_json::ser::to_string(&status.fps).unwrap_or(NULL.to_owned()),
                ),
                ("delay", &status.delay.map_or(NULL, |it| it.to_string())),
                (
                    "target_bitrate",
                    &status.target_bitrate.map_or(NULL, |it| it.to_string()),
                ),
                (
                    "codec_format",
                    &status.codec_format.map_or(NULL, |it| it.to_string()),
                ),
                ("chroma", &status.chroma.map_or(NULL, |it| it.to_string())),
            ],
            &[],
        );
    }

    fn set_connection_type(&self, stream_type: &str) {
        // R-G3 (Tier-4): the peer's secure/direct wire flags are dropped — the channel is ALWAYS
        // PAKE-keyed + direct, so the viewer consumes only the stream-type badge suffix.
        self.push_event(
            "connection_ready",
            &[("stream_type", &stream_type.to_string())],
            &[],
        );
    }

    fn job_error(&self, id: i32, err: String, file_num: i32) {
        self.push_event(
            "job_error",
            &[
                ("id", &id.to_string()),
                ("err", &err),
                ("file_num", &file_num.to_string()),
            ],
            &[],
        );
    }

    fn job_note(&self, id: i32, note: &str) {
        let (id, note) = (id.to_string(), note.to_owned());
        self.push_event("job_note", &[("id", &id), ("note", &note)], &[]);
    }

    fn job_done(&self, id: i32, file_num: i32) {
        self.push_event(
            "job_done",
            &[("id", &id.to_string()), ("file_num", &file_num.to_string())],
            &[],
        );
    }

    // unused in flutter
    fn clear_all_jobs(&self) {}

    fn load_last_job(&self, _cnt: i32, job_json: &str, _auto_start: bool) {
        self.push_event("load_last_job", &[("value", job_json)], &[]);
    }

    fn update_folder_files(
        &self,
        id: i32,
        entries: &Vec<FileEntry>,
        path: String,
        is_local: bool,
        more: bool,
    ) {
        let list = crate::common::make_fd_to_json(id, &path, entries, Some(more));
        self.push_event(
            "file_dir",
            &[
                ("is_local", &is_local.to_string()),
                ("value", &list),
            ],
            &[],
        );
    }

    fn update_job_totals(&self, id: i32, files: usize, size: u64, complete: bool) {
        let info = json!({"id": id, "num_entries": files, "total_size": size, "more": !complete});
        self.push_event("update_folder_files", &[("info", &info.to_string())], &[]);
    }

    fn folder_error(&self, folder: &str, error: &str) {
        self.push_event("folder_error", &[("path", folder), ("err", error)], &[]);
    }

    fn update_empty_dirs(&self, res: ReadEmptyDirsResponse) {
        self.push_event(
            "empty_dirs",
            &[
                ("is_local", "false"),
                (
                    "value",
                    &crate::common::make_empty_dirs_response_to_json(&res),
                ),
            ],
            &[],
        );
    }

    // unused in flutter
    fn update_transfer_list(&self) {}

    // unused in flutter // TEST flutter
    fn confirm_delete_files(&self, _id: i32, _i: i32, _name: String) {}

    fn override_file_confirm(
        &self,
        id: i32,
        file_num: i32,
        to: String,
        is_upload: bool,
    ) {
        self.push_event(
            "override_file_confirm",
            &[
                ("id", &id.to_string()),
                ("file_num", &file_num.to_string()),
                ("read_path", &to),
                ("is_upload", &is_upload.to_string()),
            ],
            &[],
        );
    }

    fn job_progress(&self, id: i32, file_num: i32, speed: f64, finished_size: f64) {
        self.push_event(
            "job_progress",
            &[
                ("id", &id.to_string()),
                ("file_num", &file_num.to_string()),
                ("speed", &speed.to_string()),
                ("finished_size", &finished_size.to_string()),
            ],
            &[],
        );
    }

    // unused in flutter
    fn adapt_size(&self) {}

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn on_rgba(&self, display: usize, rgba: &mut scrap::ImageRgb) -> scrap::Result<()> {
        let use_texture_render = self.use_texture_render.load(Ordering::Relaxed);
        self.on_rgba_flutter_texture_render(use_texture_render, display, rgba)?;
        if !use_texture_render {
            self.on_rgba_soft_render(display, rgba)?;
        }
        Ok(())
    }

    #[inline]
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn on_rgba(&self, display: usize, rgba: &mut scrap::ImageRgb) -> scrap::Result<()> {
        self.on_rgba_soft_render(display, rgba)
    }

    fn bind_initial_display_owner(
        &self,
        current_display: i32,
        display_count: usize,
    ) -> ResultType<()> {
        bind_initial_display_owner(
            &mut self.session_handlers.write().unwrap(),
            current_display,
            display_count,
        )
    }

    fn picture_waits(&self, display: usize) -> bool {
        let handlers = self.session_handlers.read().unwrap();
        let by_texture = self.use_texture_render.load(Ordering::Relaxed);
        let mut waits = handlers.iter().filter(|(_, handler)| handler.displays.contains(&display) && handler.event_stream.is_some()).map(|(id, handler)| {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if handler.presents_textures(by_texture) {
                return handler.renderer.picture_waits(display).unwrap_or(false);
            }
            self.display_rgbas.read().unwrap().get(&(*id, display)).map_or(false, |image| image.valid)
        });
        // If several windows show it, the fastest one counts. The others may be hidden.
        waits.next().map_or(false, |first| first && waits.all(|waits| waits))
    }

    fn set_peer_info(&self, pi: &PeerInfo) {
        let displays = Self::make_displays_msg(&pi.displays);
        let mut features: HashMap<&str, bool> = Default::default();
        for ref f in pi.features.iter() {
            features.insert("privacy_mode", f.privacy_mode);
            features.insert("file_list_pieces", f.file_list_pieces);
            features.insert("is_administrator", f.is_administrator);
        }
        // compatible with 1.1.9
        if get_version_number(&pi.version) < get_version_number("1.2.0") {
            features.insert("privacy_mode", false);
        }
        let features = serde_json::ser::to_string(&features).unwrap_or("".to_owned());
        let resolutions = serialize_resolutions(&pi.resolutions.resolutions);
        *self.peer_info.write().unwrap() = pi.clone();
        self.begin_presentation_round(
            "peer_info",
            &[
                ("username", &pi.username),
                ("hostname", &pi.hostname),
                ("platform", &pi.platform),
                ("sas_enabled", &pi.sas_enabled.to_string()),
                ("displays", &displays),
                ("version", &pi.version),
                ("features", &features),
                ("no_administrator", &pi.features.no_administrator),
                ("current_display", &pi.current_display.to_string()),
                ("resolutions", &resolutions),
                ("platform_additions", &pi.platform_additions),
            ],
        );
    }

    fn set_displays(&self, displays: &Vec<DisplayInfo>) {
        self.peer_info.write().unwrap().displays = displays.clone();
        self.push_event(
            "sync_peer_info",
            &[("displays", &Self::make_displays_msg(displays))],
            &[],
        );
    }

    fn set_platform_additions(&self, data: &str) {
        self.push_event(
            "sync_platform_additions",
            &[("platform_additions", &data)],
            &[],
        )
    }

    fn set_multiple_windows_session(&self, sessions: Vec<WindowsSession>) {
        let mut msg_vec = Vec::new();
        let mut sessions = sessions;
        for d in sessions.drain(..) {
            let mut h: HashMap<&str, String> = Default::default();
            h.insert("sid", d.sid.to_string());
            h.insert("name", d.name);
            msg_vec.push(h);
        }
        self.push_event(
            "set_multiple_windows_session",
            &[(
                "windows_sessions",
                &serde_json::ser::to_string(&msg_vec).unwrap_or("".to_owned()),
            )],
            &[],
        );
    }

    fn is_multi_ui_session(&self) -> bool {
        self.session_handlers.read().unwrap().len() > 1
    }

    fn set_current_display(&self, disp_idx: i32) {
        if self.is_multi_ui_session() {
            return;
        }
        self.push_event(
            "follow_current_display",
            &[("display_idx", &disp_idx.to_string())],
            &[],
        );
    }

    fn on_connected(&self, _conn_type: ConnType) {}

    fn msgbox(&self, msgtype: &str, title: &str, text: &str, link: &str, retry: bool) {
        let has_retry = if retry { "true" } else { "" };
        self.push_event(
            "msgbox",
            &[
                ("type", msgtype),
                ("title", title),
                ("text", text),
                ("link", link),
                ("hasRetry", has_retry),
            ],
            &[],
        );
    }

    fn connect_password_prompt(&self, text: &str, prompt_round: u64) {
        let prompt_round = prompt_round.to_string();
        self.push_event(
            "msgbox",
            &[
                ("type", "connect-password-prompt"),
                ("title", "Password Required"),
                ("text", text),
                ("link", ""),
                ("hasRetry", ""),
                ("credential_prompt_round", prompt_round.as_str()),
            ],
            &[],
        );
    }

    fn show_silence(&self, seconds: Option<u32>) {
        let seconds = seconds.unwrap_or_default().to_string();
        self.push_event("silence", &[("seconds", &seconds)], &[]);
    }

    fn picture_note(&self, display: usize, note: Option<&str>) {
        let (display, note) = (display.to_string(), note.unwrap_or_default().to_owned());
        self.push_event("picture_note", &[("display", &display), ("text", &note)], &[]);
    }

    fn cancel_msgbox(&self, tag: &str) {
        self.push_event("cancel_msgbox", &[("tag", tag)], &[]);
    }

    fn new_message(&self, msg: String) {
        self.push_event("chat_client_mode", &[("text", &msg)], &[]);
    }

    fn switch_display(&self, display: &SwitchDisplay) {
        let resolutions = serialize_resolutions(&display.resolutions.resolutions);
        self.push_event(
            "switch_display",
            &[
                ("display", &display.display.to_string()),
                ("x", &display.x.to_string()),
                ("y", &display.y.to_string()),
                ("width", &display.width.to_string()),
                ("height", &display.height.to_string()),
                (
                    "cursor_embedded",
                    &{
                        if display.cursor_embedded {
                            1
                        } else {
                            0
                        }
                    }
                    .to_string(),
                ),
                ("resolutions", &resolutions),
                (
                    "original_width",
                    &display.original_resolution.width.to_string(),
                ),
                (
                    "original_height",
                    &display.original_resolution.height.to_string(),
                ),
            ],
            &[],
        );
    }

    fn update_block_input_state(&self, on: bool) {
        self.push_event(
            "update_block_input_state",
            &[("input_state", if on { "on" } else { "off" })],
            &[],
        );
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn clipboard(&self, content: String) {
        self.push_event("clipboard", &[("content", &content)], &[]);
    }

    fn toast(&self, text: &str) {
        self.push_event("toast", &[("text", text)], &[]);
    }

    fn on_voice_call_started(&self) {
        self.push_event::<&str>("on_voice_call_started", &[], &[]);
    }

    fn on_voice_call_closed(&self, reason: &str) {
        let _res = self.push_event("on_voice_call_closed", &[("reason", reason)], &[]);
    }

    fn on_voice_call_waiting(&self) {
        self.push_event::<&str>("on_voice_call_waiting", &[], &[]);
    }

    fn on_voice_call_incoming(&self) {
        self.push_event::<&str>("on_voice_call_incoming", &[], &[]);
    }

    fn update_record_status(&self, status: crate::client::recording::RecordingStatus) {
        self.push_event("record_status", &[("state", status.as_str())], &[]);
    }

    fn handle_screenshot_resp(
        &self,
        sid: String,
        request_id: String,
        data: Option<bytes::Bytes>,
        msg: String,
    ) {
        match SessionID::from_str(&sid) {
            Ok(sid) => {
                {
                    let mut handlers = self.session_handlers.write().unwrap();
                    let Some(handler) = handlers.get_mut(&sid) else {
                        log::debug!("dropping screenshot response for retired UI session {sid}");
                        return;
                    };
                    handler.screenshot = data.map(|data| OwnedScreenshot {
                        request_id: request_id.clone(),
                        data,
                    });
                }
                self.push_event_to(
                    "screenshot",
                    &[("msg", json!(msg)), ("screenshot_id", json!(request_id))],
                    &[&sid],
                );
            }
            Err(e) => {
                // Unreachable!
                log::error!("Failed to parse sid \"{}\", {}", sid, e);
            }
        }
    }

    fn handle_terminal_response(&self, response: TerminalResponse) -> u64 {
        use hbb_common::message_proto::terminal_response::Union;

        let mut cost = crate::terminal_flow::output_cost(0);
        let mut event: Vec<(&str, serde_json::Value)> = match response.union {
            Some(Union::Opened(opened)) => {
                let mut event = vec![
                    ("type", json!("opened")),
                    ("terminal_id", json!(opened.terminal_id)),
                    ("success", json!(opened.success)),
                    ("message", json!(crate::peer_text::bound_peer_notification_details(opened.message))),
                    ("pid", json!(opened.pid)),
                    ("service_id", json!(hbb_common::config::bound_peer_config_string(&opened.service_id))),
                    (
                        "replay_terminal_output",
                        json!(opened.replay_terminal_output),
                    ),
                ];
                if !opened.persistent_sessions.is_empty() {
                    let listed = &opened.persistent_sessions;
                    let restored = &listed[..listed.len().min(MAX_RESTORED_TERMINAL_SESSIONS)];
                    if restored.len() < listed.len() {
                        log::warn!(
                            "peer listed {} persistent terminals; restoring {}",
                            listed.len(),
                            restored.len()
                        );
                    }
                    event.push(("persistent_sessions", json!(restored)));
                }
                event
            }
            Some(Union::Data(data)) => {
                let output = if data.compressed {
                    hbb_common::compress::try_decompress_with_limit(
                        &data.data,
                        MAX_TERMINAL_OUTPUT_BYTES,
                    )
                    .map(Into::into)
                } else if data.data.len() > MAX_TERMINAL_OUTPUT_BYTES {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "output exceeds limit",
                    ))
                } else {
                    Ok(data.data)
                };
                match output {
                    Ok(output) => {
                        cost = crate::terminal_flow::output_cost(output.len());
                        vec![
                            ("type", json!("data")),
                            ("terminal_id", json!(data.terminal_id)),
                            ("data", json!(crate::encode64(&output))),
                        ]
                    }
                    Err(err) => {
                        log::warn!("refusing output for terminal {}: {}", data.terminal_id, err);
                        vec![
                            ("type", json!("error")),
                            ("terminal_id", json!(data.terminal_id)),
                            ("message", json!("Failed to decode terminal output")),
                        ]
                    }
                }
            }
            Some(Union::Closed(closed)) => vec![
                ("type", json!("closed")),
                ("terminal_id", json!(closed.terminal_id)),
                ("exit_code", json!(closed.exit_code)),
            ],
            Some(Union::Error(error)) => vec![
                ("type", json!("error")),
                ("terminal_id", json!(error.terminal_id)),
                ("message", json!(crate::peer_text::bound_peer_notification_details(error.message))),
            ],
            None => return 0,
            Some(_) => {
                log::warn!("Unhandled terminal response type");
                return 0;
            }
        };
        event.push(("cost", json!(cost)));
        self.push_event_("terminal_response", &event, &[], &[]);
        let has_window = self
            .session_handlers
            .read()
            .unwrap()
            .values()
            .any(|handler| handler.event_stream.is_some());
        if has_window {
            cost
        } else {
            0
        }
    }
}

impl FlutterHandler {
    #[inline]
    fn on_rgba_soft_render(
        &self,
        display: usize,
        rgba: &mut scrap::ImageRgb,
    ) -> scrap::Result<()> {
        // Give a chance for plugins or etc to hook a rgba data.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        for (key, hook) in self.hooks.read().unwrap().iter() {
            match hook {
                SessionHook::OnSessionRgba(cb) => {
                    cb(key.to_owned(), rgba);
                }
            }
        }
        let handlers = self.session_handlers.read().unwrap();
        let session_ids = handlers
            .iter()
            .filter_map(|(session_id, handler)| {
                if handler.presents_textures(false) {
                    return None;
                }
                // A decoded frame is presentation-authorized only for an exact handler that owns
                // this display, regardless of handler count or peer version.
                if !handler.displays.contains(&display) {
                    return None;
                }
                handler.event_stream.as_ref().map(|_| *session_id)
            })
            .collect::<Vec<_>>();
        let info = RgbaFrameInfo {
            width: rgba.w,
            height: rgba.h,
            refresh_requests: self.refresh_requests.load(Ordering::Acquire),
        };
        for session_id in &session_ids {
            let key = (*session_id, display);
            let mut mailboxes = self.display_rgbas.write().unwrap();
            let held = &mut mailboxes.entry(key).or_default().held;
            if let Err(error) = held.resize(rgba.raw.len() * IMAGE_COPIES) {
                mailboxes.remove(&key);
                return Err(error);
            }
        }
        let notifications = self.offer_rgba_to_sessions(&session_ids, display, &mut rgba.raw, info);
        if notifications.is_empty() {
            return Ok(());
        }

        let mut failed = Vec::new();
        for (session_id, publication) in notifications {
            let Some(stream) = handlers
                .get(&session_id)
                .and_then(|handler| handler.event_stream.as_ref())
            else {
                failed.push(session_id);
                continue;
            };
            let delivered = stream.add(EventToUI::Rgba(display, publication));
            if !delivered {
                failed.push(session_id);
            }
        }
        drop(handlers);
        if !failed.is_empty() {
            let mut mailboxes = self.display_rgbas.write().unwrap();
            for session_id in failed {
                mailboxes.remove(&(session_id, display));
            }
        }
        Ok(())
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn on_rgba_flutter_texture_render(
        &self,
        use_texture_render: bool,
        display: usize,
        rgba: &mut scrap::ImageRgb,
    ) -> scrap::Result<()> {
        for (_, session) in self.session_handlers.read().unwrap().iter() {
            if !session.displays.contains(&display) {
                continue;
            }
            if session.presents_textures(use_texture_render) {
                let Some(stream) = &session.event_stream else {
                    continue;
                };
                session
                    .renderer
                    .on_rgba(display, rgba, || stream.add(EventToUI::Texture(display)))?;
            }
        }
        Ok(())
    }
}

// This function is only used for the default connection session.
pub fn session_add_existed(
    peer_id: String,
    session_id: SessionID,
    client_owner_id: SessionID,
    displays: Vec<i32>,
    is_view_camera: bool,
) -> ResultType<()> {
    #[cfg(target_os = "android")]
    let owner_admission = acquire_android_client_owner(&client_owner_id)?;

    let conn_type = if is_view_camera {
        ConnType::VIEW_CAMERA
    } else {
        ConnType::DEFAULT_CONN
    };
    let result = sessions::replace_peer_session_display_owner(
        peer_id,
        conn_type,
        session_id,
        client_owner_id,
        displays,
        None,
    );
    #[cfg(target_os = "android")]
    drop(owner_admission);
    result
}

/// Admit a new desktop UI owner only while the exact source tab is still live.
/// The peer connection is shared, but the destination never inherits the old
/// Flutter engine's handler, stream, or native texture pointer.
pub fn session_add_existed_for_move(
    peer_id: String,
    session_id: SessionID,
    client_owner_id: SessionID,
    source_session_id: SessionID,
    source_client_owner_id: SessionID,
    displays: Vec<i32>,
    is_view_camera: bool,
) -> ResultType<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    bail!("Desktop tab transfer is unavailable on mobile");

    let conn_type = if is_view_camera {
        ConnType::VIEW_CAMERA
    } else {
        ConnType::DEFAULT_CONN
    };
    sessions::replace_peer_session_display_owner(
        peer_id,
        conn_type,
        session_id,
        client_owner_id,
        displays,
        Some((source_session_id, source_client_owner_id)),
    )
}

/// Create a new remote session with the given id.
///
/// # Arguments
///
/// * `id` - The identifier of the remote session with prefix. Regex: [\w]*[\_]*[\d]+
/// * `is_file_transfer` - If the session is used for file transfer.
/// * `is_view_camera` - If the session is used for view camera.
/// * `is_port_forward` - If the session is used for port forward.
pub fn session_add(
    session_id: &SessionID,
    client_owner_id: &SessionID,
    id: &str,
    is_file_transfer: bool,
    is_view_camera: bool,
    is_port_forward: bool,
    is_rdp: bool,
    is_terminal: bool,
    password: String,
    conn_token: Option<String>,
) -> ResultType<FlutterSession> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if is_port_forward || is_rdp {
        bail!("Port forwarding is unavailable on mobile");
    }

    let conn_type = if is_file_transfer {
        ConnType::FILE_TRANSFER
    } else if is_view_camera {
        ConnType::VIEW_CAMERA
    } else if is_terminal {
        ConnType::TERMINAL
    } else if is_port_forward {
        if is_rdp {
            ConnType::RDP
        } else {
            ConnType::PORT_FORWARD
        }
    } else {
        ConnType::DEFAULT_CONN
    };
    hbb_common::proxy::may_log_in_again();

    // Mobile has one isolate-wide owner UUID but every outgoing connection has its own UUID.
    // Android's foreground service deliberately keeps the Rust process alive when the Flutter
    // Activity/task goes away, and Flutter does not await State.dispose(). Retire every prior
    // mobile connection before insertion. A late close still carries the retired connection UUID
    // and therefore cannot select the replacement connection.
    #[cfg(target_os = "android")]
    let previous_mobile_client_sessions =
        take_previous_android_mobile_client_sessions(client_owner_id, session_id)?;
    #[cfg(target_os = "ios")]
    let previous_mobile_client_sessions =
        sessions::take_mobile_sessions_except(client_owner_id, session_id);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let (peer_count, ui_count) = close_client_owner_drain(previous_mobile_client_sessions);
        if peer_count != 0 {
            log::warn!(
                "Closed {peer_count} prior mobile client peer session(s) ({ui_count} UI handler(s)) before starting a replacement connection"
            );
        }
    }

    // Android may change Activity authority while the off-component preparation above waits for
    // exact predecessor finality. Reacquire and revalidate only after that wait, then keep the
    // read guard through insertion so a lifecycle transition cannot cross the new live session.
    #[cfg(target_os = "android")]
    let owner_admission = acquire_android_client_owner(client_owner_id)?;

    let session: Session<FlutterHandler> = Session {
        password,
        server_keyboard_enabled: Arc::new(RwLock::new(true)),
        server_file_transfer_enabled: Arc::new(RwLock::new(true)),
        server_clipboard_enabled: Arc::new(RwLock::new(true)),
        reconnect_count: Arc::new(AtomicUsize::new(0)),
        ..Default::default()
    };

    session
        .lc
        .write()
        .unwrap()
        .initialize(id.to_owned(), conn_type, conn_token);

    let candidate = Arc::new(session.clone());
    let session = sessions::insert_session(
        session_id.to_owned(),
        *client_owner_id,
        conn_type,
        candidate,
    )?;
    if let Err(error) = LocalConfig::set_remote_id(id) {
        log::warn!("Failed to remember the last remote peer: {error}");
    }

    #[cfg(target_os = "android")]
    drop(owner_admission);
    Ok(session)
}

fn admit_session_start(
    is_video_session: bool,
    has_ui_stream: bool,
    is_first_ui_session: bool,
    is_unselected_ui_session: bool,
    is_awaiting_initial_display: bool,
) -> ResultType<bool> {
    let starts_peer_connection = !has_ui_stream
        && is_first_ui_session
        && is_unselected_ui_session
        && !is_awaiting_initial_display;
    if is_video_session
        && is_unselected_ui_session
        && !starts_peer_connection
        && !is_awaiting_initial_display
    {
        bail!("Outgoing video UI session has no explicit display owner");
    }
    Ok(starts_peer_connection)
}

/// start a session with the given id.
///
/// # Arguments
///
/// * `id` - The identifier of the remote session with prefix. Regex: [\w]*[\_]*[\d]+
/// * `events2ui` - The events channel to ui.
pub fn session_start_(
    session_id: &SessionID,
    client_owner_id: &SessionID,
    id: &str,
    event_stream: StreamSink<EventToUI>,
) -> ResultType<()> {
    #[cfg(target_os = "android")]
    let owner_admission = acquire_android_client_owner(client_owner_id)?;

    if !sessions::session_has_client_owner(session_id, client_owner_id) {
        bail!("Outgoing session is not owned by the active mobile/desktop client owner");
    }

    let mut is_found = false;
    let mut start_failure = None;
    for s in sessions::get_sessions() {
        // This unlocked association probe is only a routing optimization. The exact owner is
        // rechecked after taking the worker slot and handler-owner guard below.
        if !s.session_handlers.read().unwrap().contains_key(session_id) {
            continue;
        }
        let is_video_session = !s.is_file_transfer() && !s.is_port_forward() && !s.is_terminal();
        // Reconnect/final teardown also owns this slot while it joins the old worker. Take it
        // before the handler map so that worker event delivery can never invert these locks.
        let mut thread_lock = s.thread.lock().unwrap();
        let mut handlers = s.session_handlers.write().unwrap();
        let is_first_ui_session = handlers.len() == 1;
        if let Some(h) = handlers.get_mut(session_id) {
            if h.client_owner_id.as_ref() != Some(client_owner_id) {
                bail!("Outgoing session is not owned by the active mobile/desktop client owner");
            }
            let starts_peer_connection = match admit_session_start(
                is_video_session,
                h.event_stream.is_some(),
                is_first_ui_session,
                h.displays.is_empty(),
                h.awaiting_initial_display,
            ) {
                Ok(starts_peer_connection) => starts_peer_connection,
                Err(error) => {
                    start_failure = Some(error);
                    is_found = true;
                    break;
                }
            };
            try_send_close_event(&h.event_stream);
            h.event_stream = Some(event_stream);
            h.known_cursor_shapes.clear();
            match h
                .cursor_shape
                .rearm(|| s.ui_handler.next_cursor_shape_publication())
            {
                CursorShapeRearm::Idle => {}
                CursorShapeRearm::Rearmed(publication) => {
                    let delivered = h
                        .event_stream
                        .as_ref()
                        .is_some_and(|stream| post_cursor_shape(stream, &publication));
                    if !delivered {
                        h.cursor_shape.delivery_failed();
                        start_failure = Some(anyhow!(
                            "Outgoing session event stream rejected current cursor shape"
                        ));
                    }
                }
                CursorShapeRearm::Exhausted => {
                    start_failure = Some(anyhow!(
                        "Outgoing session cursor-shape publication is exhausted"
                    ));
                }
            }
            if start_failure.is_none() {
                match h
                    .cursor_position
                    .rearm(|| s.ui_handler.next_cursor_position_publication())
                {
                    CursorPositionRearm::Idle => {}
                    CursorPositionRearm::Rearmed(publication) => {
                        let delivered = h
                            .event_stream
                            .as_ref()
                            .is_some_and(|stream| post_cursor_position(stream, publication));
                        if !delivered {
                            h.cursor_position.delivery_failed();
                            start_failure = Some(anyhow!(
                                "Outgoing session event stream rejected current cursor position"
                            ));
                        }
                    }
                    CursorPositionRearm::Exhausted => {
                        start_failure = Some(anyhow!(
                            "Outgoing session cursor-position publication is exhausted"
                        ));
                    }
                }
            }
            if start_failure.is_none() {
                if let Some(stream) = h.event_stream.as_ref() {
                    if let Err(error) = s
                        .ui_handler
                        .rearm_rgba_for_stream_replacement(session_id, |display, publication| {
                            stream.add(EventToUI::Rgba(display, publication))
                        })
                    {
                        start_failure = Some(error);
                    }
                } else {
                    start_failure = Some(anyhow!("Outgoing session event stream is unavailable"));
                }
            }
            if start_failure.is_none() && starts_peer_connection && is_video_session {
                h.awaiting_initial_display = true;
            }
            if start_failure.is_none() && starts_peer_connection {
                log::info!(
                    "Session {} start, use texture render: {}",
                    id,
                    s.use_texture_render.load(Ordering::Relaxed)
                );
                match s.start_io_thread_with_lock(&mut thread_lock) {
                    Ok(true) => {}
                    Ok(false) => {
                        start_failure = Some(anyhow!(
                            "Outgoing viewer session is already active or has retired"
                        ));
                    }
                    Err(error) => start_failure = Some(error.into()),
                }
            }
            is_found = true;
            break;
        }
    }
    if !is_found {
        bail!(
            "No session with peer id {}, session id: {}",
            id,
            session_id.to_string()
        );
    }
    if let Some(error) = start_failure {
        rollback_failed_session_start(session_id, client_owner_id);
        return Err(error);
    }

    #[cfg(target_os = "android")]
    drop(owner_admission);
    Ok(())
}

fn rollback_failed_session_start(session_id: &SessionID, client_owner_id: &SessionID) {
    if let Some(session) = sessions::remove_session_by_exact_ui_owner(session_id, client_owner_id) {
        session.close_and_join();
    }
}

#[inline]
fn try_send_close_event(event_stream: &Option<StreamSink<EventToUI>>) {
    if let Some(stream) = &event_stream {
        stream.add(EventToUI::Event("close".to_owned()));
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn update_text_clipboard_required() {
    let is_required = sessions::get_sessions()
        .iter()
        .any(|s| s.is_text_clipboard_required());
    Client::set_is_text_clipboard_required(is_required);
}

#[cfg(target_os = "android")]
pub fn update_text_clipboard_required() {
    crate::clipboard::android_viewer::sessions_changed();
}

/// The connection rounds that are logged in and may get what the user copies.
#[cfg(target_os = "android")]
pub(crate) fn clipboard_sessions() -> Vec<crate::clipboard::clipboard_session::ClipboardSession> {
    sessions::get_sessions()
        .iter()
        .filter_map(|session| crate::clipboard::clipboard_session::ClipboardSession::of(session))
        .collect()
}

#[cfg(feature = "unix-file-copy-paste")]
pub fn update_file_clipboard_required() {
    let is_required = sessions::get_sessions()
        .iter()
        .any(|s| s.is_file_clipboard_required());
    Client::set_is_file_clipboard_required(is_required);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn tell_about_copy(kind: clipboard_news::Kind, file_peers: bool) {
    for session in sessions::get_sessions() {
        if session.get_permission_config().waits_for_copy(file_peers) {
            session.send(Data::Message(crate::clipboard::wire::news(kind)));
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn send_clipboard_msg(msg: Message, _is_file: bool) {
    for s in sessions::get_sessions() {
        #[cfg(feature = "unix-file-copy-paste")]
        if _is_file {
            if crate::is_support_file_copy_paste_num(s.lc.read().unwrap().version)
                && s.is_file_clipboard_required()
            {
                s.send(Data::Message(msg.clone()));
            }
            continue;
        }
        if s.is_text_clipboard_required() {
            // Check if the client supports multi clipboards
            if let Some(message::Union::MultiClipboards(multi_clipboards)) = &msg.union {
                let version = s.ui_handler.peer_info.read().unwrap().version.clone();
                let platform = s.ui_handler.peer_info.read().unwrap().platform.clone();
                if let Some(msg_out) = crate::clipboard::get_msg_if_not_support_multi_clip(
                    &version,
                    &platform,
                    multi_clipboards,
                ) {
                    s.send(Data::Message(msg_out));
                    continue;
                }
            }
            s.send(Data::Message(msg.clone()));
        }
    }
}

// Server Side
#[cfg(not(any(target_os = "ios")))]
pub mod connection_manager {
    use std::collections::HashMap;

    use hbb_common::log;
    #[cfg(target_os = "android")]
    use hbb_common::{bail, ResultType};
    #[cfg(any(target_os = "android"))]
    use scrap::android::{
        call_main_service_admit_controlled_connection_for_generation,
        call_main_service_set_by_name_for_generation,
    };
    use serde_json::json;

    use crate::ui_cm_interface::InvokeUiCM;

    use super::GLOBAL_EVENT_STREAM;

    #[derive(Clone)]
    struct FlutterHandler {
        #[cfg(target_os = "android")]
        service_generation: u64,
    }

    impl InvokeUiCM for FlutterHandler {
        //TODO port_forward
        fn admit_connection(&self, client: &crate::ui_cm_interface::Client) -> Result<(), String> {
            #[cfg(target_os = "android")]
            {
                let client_json = serde_json::to_string(client).map_err(|error| error.to_string())?;
                match call_main_service_admit_controlled_connection_for_generation(
                    self.service_generation,
                    &client_json,
                ) {
                    Ok(true) => {}
                    Ok(false) => return Err("MainService rejected the controlled connection".to_owned()),
                    Err(error) => return Err(format!("MainService admission callback failed: {error}")),
                }
            }
            #[cfg(not(target_os = "android"))]
            let _ = client;
            Ok(())
        }

        fn publish_connection(&self, client: &crate::ui_cm_interface::Client) {
            let client_json = match serde_json::to_string(client) {
                Ok(json) => json,
                Err(error) => {
                    log::error!("cannot publish admitted CM client to Flutter: {error}");
                    return;
                }
            };
            self.push_event("add_connection", &[("client", &client_json)]);
        }

        fn remove_connection(&self, id: i32, registry_generation: i64, close: bool) {
            #[cfg(target_os = "android")]
            {
                let id = id.to_string();
                let registry_generation = registry_generation.to_string();
                if let Err(e) = call_main_service_set_by_name_for_generation(
                    self.service_generation,
                    "remove_connection",
                    Some(&id),
                    Some(&registry_generation),
                ) {
                    // The service still counts this connection, so it may go on capturing the screen.
                    log::error!("could not remove connection {id} from the Android service: {e}");
                }
            }
            self.push_event(
                "on_client_remove",
                &[
                    ("id", &id.to_string()),
                    ("registry_generation", &registry_generation.to_string()),
                    ("close", &close.to_string()),
                ],
            );
        }

        fn new_message(&self, id: i32, registry_generation: i64, text: String) {
            self.push_event(
                "chat_server_mode",
                &[
                    ("id", &id.to_string()),
                    ("registry_generation", &registry_generation.to_string()),
                    ("text", &text),
                ],
            );
        }

        fn change_theme(&self, dark: String) {
            self.push_event("theme", &[("dark", &dark)]);
        }

        fn change_language(&self) {
            self.push_event::<&str>("language", &[]);
        }

        fn update_voice_call_state(&self, client: &crate::ui_cm_interface::Client) {
            let client_json = serde_json::to_string(&client).unwrap_or("".into());
            // send to Android service, active notification no matter UI is shown or not.
            #[cfg(target_os = "android")]
            if let Err(e) = call_main_service_set_by_name_for_generation(
                self.service_generation,
                "update_voice_call_state",
                Some(&client_json),
                None,
            ) {
                log::debug!("call_main_service_set_by_name fail,{}", e);
            }
            self.push_event("update_voice_call_state", &[("client", &client_json)]);
        }

        fn file_transfer_log(&self, id: i32, registry_generation: i64, action: &str, log: &str) {
            let id = id.to_string();
            let registry_generation = registry_generation.to_string();
            self.push_event(
                "cm_file_transfer_log",
                &[
                    ("id", id.as_str()),
                    ("registry_generation", registry_generation.as_str()),
                    ("action", action),
                    ("log", log),
                ],
            );
        }
    }

    impl FlutterHandler {
        fn push_event<V>(&self, name: &str, event: &[(&str, V)])
        where
            V: Sized + serde::Serialize + Clone,
        {
            let mut h: HashMap<&str, serde_json::Value> =
                event.iter().map(|(k, v)| (*k, json!(*v))).collect();
            debug_assert!(h.get("name").is_none());
            h.insert("name", json!(name));

            if let Some(s) = GLOBAL_EVENT_STREAM.read().unwrap().get(super::APP_TYPE_CM) {
                s.add(serde_json::ser::to_string(&h).unwrap_or("".to_owned()));
            } else {
                println!(
                    "Push event {} failed. No {} event stream found.",
                    name,
                    super::APP_TYPE_CM
                );
            };
        }
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn start_listen_ipc_thread() {
        start_listen_ipc(true);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn start_listen_ipc(new_thread: bool) {
        use crate::ui_cm_interface::{start_ipc, ConnectionManager};

        #[cfg(target_os = "linux")]
        std::thread::spawn(crate::ipc::start_pa);

        let cm = ConnectionManager::new(
            FlutterHandler {
                #[cfg(target_os = "android")]
                service_generation: 0,
            },
            0,
        );
        if new_thread {
            std::thread::spawn(move || start_ipc(cm));
        } else {
            start_ipc(cm);
        }
    }

    #[inline]
    pub fn cm_init() {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        start_listen_ipc_thread();
    }

    #[cfg(target_os = "android")]
    use hbb_common::tokio::sync::mpsc::Receiver;

    #[cfg(target_os = "android")]
    pub async fn run_channel(
        rx: Receiver<crate::ipc::Data>,
        terminal: hbb_common::tokio::sync::oneshot::Receiver<
            crate::ui_cm_interface::CmConnectionTerminal,
        >,
        tx: crate::ui_cm_interface::CmEgressSender,
        service_generation: u64,
    ) -> ResultType<()> {
        use crate::ui_cm_interface::start_listen;
        if service_generation == 0 {
            bail!("refusing to run Android CM channel without a service generation");
        }
        let cm = crate::ui_cm_interface::ConnectionManager::new(
            FlutterHandler { service_generation },
            service_generation,
        );
        start_listen(cm, rx, terminal, tx).await;
        Ok(())
    }
}

pub fn get_cur_session_id() -> SessionID {
    CUR_SESSION_ID.read().unwrap().clone()
}

pub fn get_cur_peer_id() -> String {
    sessions::get_peer_id_by_session_id(&get_cur_session_id(), ConnType::DEFAULT_CONN)
        .unwrap_or("".to_string())
}

pub fn set_cur_session_id(session_id: SessionID) {
    if get_cur_session_id() != session_id {
        *CUR_SESSION_ID.write().unwrap() = session_id;
    }
}

#[inline]
fn serialize_resolutions(resolutions: &Vec<Resolution>) -> String {
    #[derive(Debug, serde::Serialize)]
    struct ResolutionSerde {
        width: i32,
        height: i32,
    }

    let mut v = vec![];
    resolutions
        .iter()
        .map(|r| {
            v.push(ResolutionSerde {
                width: r.width,
                height: r.height,
            })
        })
        .count();
    serde_json::ser::to_string(&v).unwrap_or("".to_string())
}

pub fn session_take_latest_rgba(
    session_id: SessionID,
    display: usize,
    publication: u64,
) -> Option<Vec<u8>> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        return session
            .ui_handler
            .take_latest_rgba(&session_id, display, publication);
    }
    None
}

pub fn session_take_cursor_position(
    session_id: SessionID,
    client_owner_id: SessionID,
    x: i32,
    y: i32,
    publication: u64,
) -> bool {
    sessions::get_session_by_session_id(&session_id).is_some_and(|session| {
        session.ui_handler.take_cursor_position(
            &session_id,
            &client_owner_id,
            CursorPositionPublication {
                position: CursorPositionValue { x, y },
                publication,
            },
        )
    })
}

pub fn session_take_cursor_shape(
    session_id: SessionID,
    client_owner_id: SessionID,
    id: String,
    revision: u64,
    publication: u64,
    accepted: bool,
) -> bool {
    sessions::get_session_by_session_id(&session_id).is_some_and(|session| {
        session.ui_handler.take_cursor_shape(
            &session_id,
            &client_owner_id,
            &id,
            revision,
            publication,
            accepted,
        )
    })
}

#[inline]
pub fn session_set_size(
    session_id: SessionID,
    client_owner_id: SessionID,
    display: usize,
    width: usize,
    height: usize,
) -> ResultType<()> {
    for s in sessions::get_sessions() {
        if let Some(admitted) = s.ui_handler.set_exact_owned_display_size(
            &session_id,
            &client_owner_id,
            display,
            width,
            height,
            || {
                // Refused only between network rounds. The next round starts with a frame of its
                // own.
                let requested = i32::try_from(display)
                    .map_err(|error| anyhow!(error))
                    .and_then(|display| s.refresh_video(display));
                if let Err(error) = requested {
                    log::warn!("resized display {display} could not request a frame: {error}");
                }
            },
        ) {
            if admitted {
                return Ok(());
            }
            bail!(
                "renderer size is not owned by this UI client or display for session {session_id}"
            );
        }
    }
    bail!("renderer-size session {session_id} is no longer active")
}

#[inline]
pub fn session_register_pixelbuffer_texture(
    session_id: SessionID,
    client_owner_id: SessionID,
    display: usize,
    ptr: usize,
    register: bool,
) -> bool {
    for s in sessions::get_sessions() {
        if let Some(admitted) = s.ui_handler.update_pixelbuffer_texture(
            &session_id,
            &client_owner_id,
            display,
            ptr,
            register,
            || {
                let display = i32::try_from(display)
                    .map_err(|_| anyhow!("pixelbuffer display is invalid"))?;
                s.refresh_video(display)
            },
        ) {
            if !admitted {
                log::debug!("Refusing pixelbuffer texture operation for session {session_id}");
            }
            return admitted;
        }
    }
    false
}

#[inline]
pub fn push_session_event(session_id: &SessionID, name: &str, event: Vec<(&str, &str)>) {
    if let Some(s) = sessions::get_session_by_session_id(session_id) {
        s.push_event(name, &event, &[]);
    }
}

#[inline]
pub fn push_global_event(channel: &str, event: String) -> Option<bool> {
    Some(GLOBAL_EVENT_STREAM.read().unwrap().get(channel)?.add(event))
}

#[inline]
pub fn get_global_event_channels() -> Vec<String> {
    GLOBAL_EVENT_STREAM
        .read()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

pub fn start_global_event_stream(s: StreamSink<String>, app_type: String) -> ResultType<()> {
    let app_type_values = app_type.split(",").collect::<Vec<&str>>();
    let mut lock = GLOBAL_EVENT_STREAM.write().unwrap();
    if !lock.contains_key(app_type_values[0]) {
        lock.insert(app_type_values[0].to_string(), s);
    } else {
        if let Some(_) = lock.insert(app_type.clone(), s) {
            log::warn!(
                "Global event stream of type {} is started before, but now removed",
                app_type
            );
        }
    }
    Ok(())
}

pub fn stop_global_event_stream(app_type: String) {
    let _ = GLOBAL_EVENT_STREAM.write().unwrap().remove(&app_type);
}

#[inline]
fn session_send_touch_scale(
    session_id: SessionID,
    v: &serde_json::Value,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
) {
    match v.get("v").and_then(|s| s.as_i64()) {
        Some(scale) => {
            if let Some(session) = sessions::get_session_by_session_id(&session_id) {
                session.send_touch_scale(scale as _, alt, ctrl, shift, command);
            }
        }
        None => {}
    }
}

#[inline]
fn session_send_touch_pan(
    session_id: SessionID,
    v: &serde_json::Value,
    pan_event: &str,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
) {
    match v.get("v") {
        Some(v) => match (
            v.get("x").and_then(|x| x.as_i64()),
            v.get("y").and_then(|y| y.as_i64()),
        ) {
            (Some(x), Some(y)) => {
                if let Some(session) = sessions::get_session_by_session_id(&session_id) {
                    session
                        .send_touch_pan_event(pan_event, x as _, y as _, alt, ctrl, shift, command);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

fn session_send_touch_event(
    session_id: SessionID,
    v: &serde_json::Value,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
) {
    match v.get("t").and_then(|t| t.as_str()) {
        Some("scale") => session_send_touch_scale(session_id, v, alt, ctrl, shift, command),
        Some(pan_event) => {
            session_send_touch_pan(session_id, v, pan_event, alt, ctrl, shift, command)
        }
        _ => {}
    }
}

pub fn session_send_pointer(session_id: SessionID, msg: String) {
    if let Ok(m) = serde_json::from_str::<HashMap<String, serde_json::Value>>(&msg) {
        let alt = m.get("alt").is_some();
        let ctrl = m.get("ctrl").is_some();
        let shift = m.get("shift").is_some();
        let command = m.get("command").is_some();
        match (m.get("k"), m.get("v")) {
            (Some(k), Some(v)) => match k.as_str() {
                Some("touch") => session_send_touch_event(session_id, v, alt, ctrl, shift, command),
                _ => {}
            },
            _ => {}
        }
    }
}

#[inline]
pub fn session_on_waiting_for_image_dialog_show(session_id: SessionID) {
    for s in sessions::get_sessions() {
        if let Some(h) = s.session_handlers.write().unwrap().get_mut(&session_id) {
            h.on_waiting_for_image_dialog_show();
        }
    }
}

/// Hooks for session.
#[derive(Clone)]
pub enum SessionHook {
    OnSessionRgba(fn(String, &mut scrap::ImageRgb)),
}

#[inline]
pub fn get_cur_session() -> Option<FlutterSession> {
    sessions::get_session_by_session_id(&*CUR_SESSION_ID.read().unwrap())
}

#[inline]
pub fn try_sync_peer_option(
    session: &FlutterSession,
    cur_id: &SessionID,
    key: &str,
    _value: Option<serde_json::Value>,
) {
    let mut event = Vec::new();
    if ["keyboard_mode", "input_source"].contains(&key) {
        event = vec![("k", json!(key.to_string())), ("v", json!(""))];
    }
    if !event.is_empty() {
        session.push_event("sync_peer_option", &event, &[cur_id]);
    }
}

pub(super) fn session_update_virtual_display(session: &FlutterSession, index: i32, on: bool) {
    let virtual_display_key = "virtual-display";
    let displays = session.get_option(virtual_display_key.to_owned());
    if !on {
        if index == -1 {
            if !displays.is_empty() {
                session.set_option(virtual_display_key.to_owned(), "".to_owned());
            }
        } else {
            let mut vdisplays = displays.split(',').collect::<Vec<_>>();
            let len = vdisplays.len();
            if index == 0 {
                // 0 means we can't toggle the virtual display by index.
                vdisplays.remove(vdisplays.len() - 1);
            } else {
                if let Some(i) = vdisplays.iter().position(|&x| x == index.to_string()) {
                    vdisplays.remove(i);
                }
            }
            if vdisplays.len() != len {
                session.set_option(
                    virtual_display_key.to_owned(),
                    vdisplays.join(",").to_owned(),
                );
            }
        }
    } else {
        let mut vdisplays = displays
            .split(',')
            .map(|x| x.to_string())
            .collect::<Vec<_>>();
        let len = vdisplays.len();
        if index == 0 {
            vdisplays.push(index.to_string());
        } else {
            if !vdisplays.iter().any(|x| *x == index.to_string()) {
                vdisplays.push(index.to_string());
            }
        }
        if vdisplays.len() != len {
            session.set_option(
                virtual_display_key.to_owned(),
                vdisplays.join(",").to_owned(),
            );
        }
    }
}

// sessions mod is used to avoid the big lock of sessions' map.
pub mod sessions {

    use super::*;

    pub(super) struct ClientOwnerDrain {
        pub(super) sessions: Vec<FlutterSession>,
        pub(super) handlers: Vec<SessionHandler>,
    }

    lazy_static::lazy_static! {
        // peer -> peer session, peer session -> ui sessions
        static ref SESSIONS: RwLock<HashMap<(String, ConnType), FlutterSession>> = Default::default();
    }

    #[inline]
    pub fn get_session_count(peer_id: String, conn_type: ConnType) -> usize {
        SESSIONS
            .read()
            .unwrap()
            .get(&(peer_id, conn_type))
            .map(|s| s.ui_handler.session_handlers.read().unwrap().len())
            .unwrap_or(0)
    }

    #[inline]
    pub fn get_peer_id_by_session_id(id: &SessionID, conn_type: ConnType) -> Option<String> {
        SESSIONS
            .read()
            .unwrap()
            .iter()
            .find_map(|((peer_id, t), s)| {
                if *t == conn_type
                    && s.ui_handler
                        .session_handlers
                        .read()
                        .unwrap()
                        .contains_key(id)
                {
                    Some(peer_id.clone())
                } else {
                    None
                }
            })
    }

    #[inline]
    pub fn get_session_by_session_id(id: &SessionID) -> Option<FlutterSession> {
        SESSIONS
            .read()
            .unwrap()
            .values()
            .find(|s| {
                s.ui_handler
                    .session_handlers
                    .read()
                    .unwrap()
                    .contains_key(id)
            })
            .cloned()
    }

    #[inline]
    pub fn get_session_by_exact_ui_owner(
        id: &SessionID,
        client_owner_id: &SessionID,
    ) -> Option<FlutterSession> {
        SESSIONS
            .read()
            .unwrap()
            .values()
            .find(|session| {
                session.ui_handler.session_handlers.read().unwrap().get(id)
                    .is_some_and(|handler| handler.client_owner_id.as_ref() == Some(client_owner_id))
            })
            .cloned()
    }

    pub(crate) fn get_keyboard_input_owner(
        id: &SessionID, client_owner_id: &SessionID,
    ) -> Option<(FlutterSession, Arc<crate::flutter_keyboard::FlutterKeyboardOwner>)> {
        let sessions = SESSIONS.read().unwrap();
        for session in sessions.values() {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            if let Some(handler) = handlers.get(id) {
                if handler.client_owner_id.as_ref() != Some(client_owner_id) { return None; }
                handler.keyboard_input.attach(session);
                return Some((session.clone(), handler.keyboard_input.clone()));
            }
        }
        None
    }

    #[inline]
    pub fn get_session_by_peer_id(peer_id: String, conn_type: ConnType) -> Option<FlutterSession> {
        SESSIONS.read().unwrap().get(&(peer_id, conn_type)).cloned()
    }

    #[inline]
    pub fn remove_session_by_exact_ui_owner(
        id: &SessionID,
        client_owner_id: &SessionID,
    ) -> Option<FlutterSession> {
        // Handler retirement and last-handler peer retirement are one registry transaction.
        // Keeping this guard through `sessions.remove` prevents a same-peer attachment from
        // entering after emptiness was observed and then being removed as part of the old round.
        let mut sessions = SESSIONS.write().unwrap();
        let mut remove_peer_key = None;
        let mut displaced_handlers = Vec::new();
        let mut retired_handler = None;
        for (peer_key, session) in sessions.iter_mut() {
            let mut handlers = session.ui_handler.session_handlers.write().unwrap();
            let Some(handler) = handlers.get(id) else {
                continue;
            };
            if handler.client_owner_id.as_ref() != Some(client_owner_id) {
                return None;
            }

            let remains_displays = match remaining_displays(Some(id), &handlers) {
                Ok(displays) => displays,
                Err(error) => {
                    log::error!(
                        "viewer handler retirement found an invalid remaining capture set; retiring the peer: {error}"
                    );
                    drain_peer_handlers(session, &mut handlers, Some(id), &mut displaced_handlers);
                    remove_peer_key = Some(peer_key.clone());
                    break;
                }
            };
            let mut retire_exact_handler = || {
                let Some(_handler) = handlers.remove(id) else {
                    log::error!("exact viewer handler disappeared during its retirement commit");
                    std::process::abort();
                };
                _handler.keyboard_input.mark_retired();
                retired_handler = Some(_handler);
                session.ui_handler.retire_rgba_session(id);
            };
            let retirement = if remains_displays.is_empty() {
                retire_exact_handler();
                Ok(())
            } else {
                session.try_capture_displays_with_commit(remains_displays, retire_exact_handler)
            };
            if let Err(error) = retirement {
                log::error!(
                    "viewer handler retirement could not update its terminal command round; retiring the peer: {error}"
                );
                drain_peer_handlers(session, &mut handlers, Some(id), &mut displaced_handlers);
                remove_peer_key = Some(peer_key.clone());
            } else if handlers.is_empty() {
                remove_peer_key = Some(peer_key.clone());
            }
            break;
        }
        let session = remove_peer_key.and_then(|key| sessions.remove(&key));
        drop(sessions);
        drop(retired_handler);
        for handler in displaced_handlers {
            super::try_send_close_event(&handler.event_stream);
        }
        session
    }

    pub(super) fn remaining_displays(
        excluded: Option<&SessionID>,
        handlers: &HashMap<SessionID, SessionHandler>,
    ) -> ResultType<Vec<i32>> {
        let mut remains_displays = HashSet::new();
        for (k, h) in handlers.iter() {
            if excluded == Some(k) {
                continue;
            }
            remains_displays.extend(h.displays.iter().copied());
        }
        let mut remains_displays = remains_displays
            .into_iter()
            .map(|display| {
                i32::try_from(display)
                    .map_err(|_| anyhow!("viewer display index does not fit the peer protocol"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        remains_displays.sort_unstable();
        Ok(remains_displays)
    }

    fn remaining_displays_after_retiring(
        retiring_session_ids: &[SessionID],
        handlers: &HashMap<SessionID, SessionHandler>,
    ) -> ResultType<Vec<i32>> {
        let retiring_session_ids = retiring_session_ids.iter().copied().collect::<HashSet<_>>();
        let retained_handlers = handlers.iter().filter_map(|(session_id, handler)| {
            (!retiring_session_ids.contains(session_id)).then_some(handler)
        });
        let mut remains_displays = HashSet::new();
        for handler in retained_handlers {
            remains_displays.extend(handler.displays.iter().copied());
        }
        let mut remains_displays = remains_displays
            .into_iter()
            .map(|display| {
                i32::try_from(display)
                    .map_err(|_| anyhow!("viewer display index does not fit the peer protocol"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        remains_displays.sort_unstable();
        Ok(remains_displays)
    }

    fn retire_handlers_after_capture_admission(
        session: &FlutterSession,
        handlers: &mut HashMap<SessionID, SessionHandler>,
        retiring_session_ids: &[SessionID],
    ) -> ResultType<Vec<SessionHandler>> {
        if retiring_session_ids
            .iter()
            .any(|session_id| !handlers.contains_key(session_id))
        {
            bail!("viewer handler disappeared before its retirement transaction");
        }
        let remains_displays = remaining_displays_after_retiring(retiring_session_ids, handlers)?;
        let mut removed_handlers = Vec::with_capacity(retiring_session_ids.len());
        let mut commit = || {
            for session_id in retiring_session_ids {
                let Some(handler) = handlers.remove(session_id) else {
                    log::error!("viewer handler disappeared during its retirement commit");
                    std::process::abort();
                };
                handler.keyboard_input.mark_retired();
                session.ui_handler.retire_rgba_session(session_id);
                removed_handlers.push(handler);
            }
        };
        if remains_displays.is_empty() {
            commit();
        } else {
            session.try_capture_displays_with_commit(remains_displays, commit)?;
        }
        Ok(removed_handlers)
    }

    fn drain_peer_handlers(
        session: &FlutterSession,
        handlers: &mut HashMap<SessionID, SessionHandler>,
        silent_session_id: Option<&SessionID>,
        displaced_handlers: &mut Vec<SessionHandler>,
    ) {
        for (session_id, handler) in handlers.drain() {
            session.ui_handler.retire_rgba_session(&session_id);
            if silent_session_id != Some(&session_id) {
                displaced_handlers.push(handler);
            }
        }
    }

    /// Validates a selection, or returns `None` if the peer has since announced fewer displays.
    fn validate_display_selection(
        session: &FlutterSession,
        value: &[i32],
    ) -> ResultType<Option<Vec<usize>>> {
        if value.is_empty() {
            bail!("viewer display selection is empty");
        }
        let mut seen = HashSet::with_capacity(value.len());
        let displays = value
            .iter()
            .map(|display| {
                let display = usize::try_from(*display)
                    .map_err(|_| anyhow!("viewer display selection is negative"))?;
                if !seen.insert(display) {
                    bail!("viewer display selection repeats display {display}");
                }
                Ok(display)
            })
            .collect::<ResultType<Vec<_>>>()?;
        let display_count = session.ui_handler.peer_info.read().unwrap().displays.len();
        let announced = displays.iter().all(|display| *display < display_count);
        Ok(announced.then_some(displays))
    }

    pub(super) fn ordered_display_selection_refresh(
        session: &FlutterSession,
        displays: &[usize],
    ) -> DisplaySelectionRefresh {
        if crate::common::is_support_multi_ui_session_num(session.lc.read().unwrap().version) {
            DisplaySelectionRefresh::Displays(displays.to_vec().into_boxed_slice())
        } else {
            DisplaySelectionRefresh::All
        }
    }

    /// Admits the complete display selection of one UI session.
    ///
    /// Returns `false` if the selection was overtaken: the peer has announced fewer displays, or
    /// the network round or the session has ended. Nothing changed then, and the UI is told about
    /// the successor by an event of its own, so this is not an error.
    pub fn session_switch_display(
        session_id: SessionID,
        client_owner_id: SessionID,
        value: Vec<i32>,
    ) -> ResultType<bool> {
        for s in SESSIONS.read().unwrap().values() {
            let mut write_lock = s.ui_handler.session_handlers.write().unwrap();
            if let Some(handler) = write_lock.get(&session_id) {
                if handler.client_owner_id.as_ref() != Some(&client_owner_id) {
                    bail!("viewer display selection is not owned by this UI client");
                }
                let Some(displays) = validate_display_selection(s, &value)? else {
                    log::info!("display selection {value:?} was overtaken by a newer display list");
                    return Ok(false);
                };

                let switch_display = (value.len() == 1).then_some(value[0]);
                // Capture ownership follows the native session inventory on every
                // platform; a caller-supplied platform flag must not be able to drop
                // displays retained by another live UI owner.
                let mut capture_set = remaining_displays(Some(&session_id), &write_lock)?;
                capture_set.extend(value.iter().copied());
                capture_set.sort_unstable();
                capture_set.dedup();
                // When switching display, we also need to send "Refresh display" message.
                // On the controlled side:
                // 1. If this display is not currently captured -> Refresh -> Message "Refresh display" is not required.
                // One more key frame (first frame) will be sent because the refresh message.
                // 2. If this display is currently captured -> Not refresh -> Message "Refresh display" is required.
                // Without the message, the control side cannot see the latest display image.
                let refresh = ordered_display_selection_refresh(s, &displays);

                let handler = write_lock
                    .get_mut(&session_id)
                    .ok_or_else(|| anyhow!("viewer display selection owner disappeared"))?;
                // Reserve the exact command round first, commit local renderer
                // ownership while the command is still invisible, then publish it.
                let round = s.sender.read().unwrap().clone();
                let admission = s.try_select_displays(switch_display, capture_set, refresh, || {
                    handler.displays = displays;
                    s.ui_handler
                        .retire_rgba_displays_except(&session_id, &value);
                });
                if let Err(error) = admission {
                    if round.map_or(false, |round| round.is_open()) {
                        return Err(error);
                    }
                    log::info!("display selection {value:?} was overtaken: {error}");
                    return Ok(false);
                }
                return Ok(true);
            }
        }
        log::info!("display selection {value:?} outlived its viewer session");
        Ok(false)
    }

    #[inline]
    pub fn insert_session(
        session_id: SessionID,
        client_owner_id: SessionID,
        conn_type: ConnType,
        session: FlutterSession,
    ) -> ResultType<FlutterSession> {
        let mut sessions = SESSIONS.write().unwrap();
        if sessions.values().any(|peer| {
            peer.ui_handler
                .session_handlers
                .read()
                .unwrap()
                .contains_key(&session_id)
        }) {
            bail!("viewer UI session identity is already active");
        }
        let peer_session = sessions
            .entry((session.get_id(), conn_type))
            .or_insert(session);
        let current_cursor = peer_session.ui_handler.current_cursor.read().unwrap();
        let handler =
            FlutterHandler::session_handler_for_cursor_state(client_owner_id, &current_cursor);
        let mut handlers = peer_session.session_handlers.write().unwrap();
        match handlers.entry(session_id) {
            Entry::Vacant(entry) => {
                entry.insert(handler);
            }
            Entry::Occupied(_) => bail!("viewer UI session identity became active twice"),
        }
        let peer_session = peer_session.clone();
        drop(handlers);
        drop(current_cursor);
        Ok(peer_session)
    }

    #[inline]
    pub fn replace_peer_session_display_owner(
        peer_id: String,
        conn_type: ConnType,
        session_id: SessionID,
        client_owner_id: SessionID,
        displays: Vec<i32>,
        source_owner: Option<(SessionID, SessionID)>,
    ) -> ResultType<()> {
        let sessions = SESSIONS.write().unwrap();
        if sessions.values().any(|peer| {
            peer.ui_handler
                .session_handlers
                .read()
                .unwrap()
                .contains_key(&session_id)
        }) {
            bail!("viewer UI session identity is already active");
        }
        if let Some(s) = sessions.get(&(peer_id, conn_type)) {
            let validated_displays = validate_display_selection(s, &displays)?
                .ok_or_else(|| anyhow!("viewer display selection is outside the peer inventory"))?;
            let current_cursor = s.ui_handler.current_cursor.read().unwrap();
            let mut h =
                FlutterHandler::session_handler_for_cursor_state(client_owner_id, &current_cursor);
            let mut handlers = s.ui_handler.session_handlers.write().unwrap();
            if let Some((source_session_id, source_client_owner_id)) = source_owner {
                if source_session_id == session_id || source_client_owner_id == client_owner_id {
                    bail!("viewer tab transfer must create a distinct UI owner");
                }
                let source = handlers
                    .get(&source_session_id)
                    .ok_or_else(|| anyhow!("viewer tab transfer source is no longer active"))?;
                if source.client_owner_id != Some(source_client_owner_id)
                    || source.event_stream.is_none()
                    || source.displays.is_empty()
                {
                    bail!("viewer tab transfer source owner is no longer live");
                }
            }
            let mut capture_set = remaining_displays(Some(&session_id), &handlers)?;
            capture_set.extend(displays.iter().copied());
            capture_set.sort_unstable();
            capture_set.dedup();
            let refresh = ordered_display_selection_refresh(s, &validated_displays);
            h.displays = validated_displays;
            let entry = match handlers.entry(session_id) {
                Entry::Vacant(entry) => entry,
                Entry::Occupied(_) => bail!("viewer UI session identity became active twice"),
            };
            s.try_select_displays(None, capture_set, refresh, || {
                entry.insert(h);
                s.ui_handler
                    .retire_rgba_displays_except(&session_id, &displays);
            })?;
            drop(handlers);
            drop(current_cursor);
            Ok(())
        } else {
            bail!("existing viewer peer session is no longer active")
        }
    }

    #[inline]
    pub fn get_sessions() -> Vec<FlutterSession> {
        SESSIONS.read().unwrap().values().cloned().collect()
    }

    #[inline]
    pub fn session_has_client_owner(session_id: &SessionID, client_owner_id: &SessionID) -> bool {
        SESSIONS.read().unwrap().values().any(|session| {
            session
                .session_handlers
                .read()
                .unwrap()
                .get(session_id)
                .and_then(|handler| handler.client_owner_id.as_ref())
                == Some(client_owner_id)
        })
    }

    pub fn request_remote_restart_for_exact_ui_owner(
        session_id: &SessionID,
        client_owner_id: &SessionID,
    ) -> ResultType<()> {
        let sessions = SESSIONS.read().unwrap();
        for session in sessions.values() {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            if let Some(handler) = handlers.get(session_id) {
                if handler.client_owner_id.as_ref() != Some(client_owner_id) {
                    bail!("Remote restart is not owned by this UI client");
                }
                // Keep the owner registered until the command's admission has completed.
                return session.restart_remote_device();
            }
        }
        bail!("Remote restart session is no longer active")
    }

    pub fn request_video_refresh_for_exact_ui_owner(
        session_id: &SessionID,
        client_owner_id: &SessionID,
    ) -> ResultType<()> {
        let sessions = SESSIONS.read().unwrap();
        for session in sessions.values() {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            if let Some(handler) = handlers.get(session_id) {
                if handler.client_owner_id.as_ref() != Some(client_owner_id) {
                    bail!("viewer video refresh is not owned by this UI client");
                }
                // Keep the exact UI-owner read guard until nonblocking admission has
                // linearized. Concurrent replacement therefore wins wholly before or after
                // this request; a stale owner cannot select its successor.
                if handler.displays.is_empty() {
                    bail!("viewer video refresh has no exact UI-owner displays");
                }
                session
                    .ui_handler
                    .refresh_requests
                    .fetch_add(1, Ordering::AcqRel);
                for display in &handler.displays {
                    session.ui_handler.rearm_rgba_for_presentation_recovery(
                        session_id,
                        *display,
                        handler.event_stream.as_ref(),
                    )?;
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    handler.renderer.notify_pending_frame(*display)?;
                }
                // `refresh_video` ignores removed displays for the sake of their decoders. A view
                // that still selects one cannot be refreshed as a whole and must learn that.
                let announced = session
                    .lc
                    .read()
                    .unwrap()
                    .peer_info
                    .as_ref()
                    .map(|peer_info| peer_info.displays.len());
                for display in &handler.displays {
                    if announced.map_or(false, |announced| *display >= announced) {
                        bail!("viewer video refresh display {display} is not announced");
                    }
                    let display = i32::try_from(*display)
                        .map_err(|_| anyhow!("viewer video refresh display is invalid"))?;
                    session.refresh_video(display)?;
                }
                return Ok(());
            }
        }
        bail!("viewer video refresh session is no longer active")
    }

    #[inline]
    pub(super) fn take_mobile_sessions_except(
        client_owner_id: &SessionID,
        session_id: &SessionID,
    ) -> ClientOwnerDrain {
        let mut sessions = SESSIONS.write().unwrap();
        let mut removed_keys = Vec::new();
        let mut removed_handlers = Vec::new();

        for (key, session) in sessions.iter() {
            let mut handlers = session.session_handlers.write().unwrap();
            let stale_handler_ids = handlers
                .iter()
                .filter_map(|(handler_session_id, handler)| {
                    (handler_session_id != session_id
                        || handler.client_owner_id.as_ref() != Some(client_owner_id))
                    .then_some(*handler_session_id)
                })
                .collect::<Vec<_>>();
            if stale_handler_ids.is_empty() {
                continue;
            }
            match retire_handlers_after_capture_admission(
                session,
                &mut handlers,
                &stale_handler_ids,
            ) {
                Ok(retired_handlers) => removed_handlers.extend(retired_handlers),
                Err(error) => {
                    log::error!(
                        "mobile replacement could not update its terminal command round; retiring the peer: {error}"
                    );
                    drain_peer_handlers(session, &mut handlers, None, &mut removed_handlers);
                }
            }
            if handlers.is_empty() {
                removed_keys.push(key.clone());
            }
        }

        let removed_sessions = removed_keys
            .into_iter()
            .filter_map(|key| sessions.remove(&key))
            .collect();
        ClientOwnerDrain {
            sessions: removed_sessions,
            handlers: removed_handlers,
        }
    }

    #[inline]
    pub(super) fn take_sessions_owned_by(client_owner_id: &SessionID) -> ClientOwnerDrain {
        let mut sessions = SESSIONS.write().unwrap();
        let mut removed_keys = Vec::new();
        let mut removed_handlers = Vec::new();

        for (key, session) in sessions.iter() {
            let mut handlers = session.session_handlers.write().unwrap();
            let owned_handler_ids = handlers
                .iter()
                .filter_map(|(session_id, handler)| {
                    (handler.client_owner_id.as_ref() == Some(client_owner_id))
                        .then_some(*session_id)
                })
                .collect::<Vec<_>>();
            if owned_handler_ids.is_empty() {
                continue;
            }
            match retire_handlers_after_capture_admission(
                session,
                &mut handlers,
                &owned_handler_ids,
            ) {
                Ok(retired_handlers) => removed_handlers.extend(retired_handlers),
                Err(error) => {
                    log::error!(
                        "client-owner retirement could not update its terminal command round; retiring the peer: {error}"
                    );
                    drain_peer_handlers(session, &mut handlers, None, &mut removed_handlers);
                }
            }
            if handlers.is_empty() {
                removed_keys.push(key.clone());
            }
        }

        let removed_sessions = removed_keys
            .into_iter()
            .filter_map(|key| sessions.remove(&key))
            .collect();
        ClientOwnerDrain {
            sessions: removed_sessions,
            handlers: removed_handlers,
        }
    }

    #[cfg(test)]
    pub(super) fn contains_peer(peer_id: &str, conn_type: ConnType) -> bool {
        SESSIONS
            .read()
            .unwrap()
            .contains_key(&(peer_id.to_owned(), conn_type))
    }

    #[cfg(test)]
    pub(super) fn insert_test_session(
        session_id: SessionID,
        peer_id: &str,
        conn_type: ConnType,
    ) -> FlutterSession {
        let session: FlutterSession = Arc::new(Session::default());
        session.session_handlers.write().unwrap().insert(
            session_id,
            SessionHandler {
                client_owner_id: Some(session_id),
                ..Default::default()
            },
        );
        SESSIONS
            .write()
            .unwrap()
            .insert((peer_id.to_owned(), conn_type), session.clone());
        session
    }

    #[cfg(test)]
    pub(super) fn insert_test_session_for_owner(
        session_id: SessionID,
        client_owner_id: SessionID,
        peer_id: &str,
        conn_type: ConnType,
    ) -> FlutterSession {
        let session: FlutterSession = Arc::new(Session::default());
        session.session_handlers.write().unwrap().insert(
            session_id,
            SessionHandler {
                client_owner_id: Some(client_owner_id),
                ..Default::default()
            },
        );
        SESSIONS
            .write()
            .unwrap()
            .insert((peer_id.to_owned(), conn_type), session.clone());
        session
    }

    #[cfg(test)]
    pub(super) fn clear_for_test() {
        for session in std::mem::take(&mut *SESSIONS.write().unwrap()).into_values() {
            session.close_and_join();
        }
    }
}

fn close_client_owner_drain(
    sessions::ClientOwnerDrain { sessions, handlers }: sessions::ClientOwnerDrain,
) -> (usize, usize) {
    let peer_count = sessions.len();
    let ui_count = handlers.len();

    for handler in handlers {
        try_send_close_event(&handler.event_stream);
    }
    for session in sessions {
        session.close_and_join();
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    if ui_count != 0 {
        crate::keyboard::release_remote_keys("map");
    }

    (peer_count, ui_count)
}

#[cfg(any(target_os = "android", test))]
const ANDROID_CLIENT_DRAIN_QUEUE_CAPACITY: usize = 1;

#[cfg(any(target_os = "android", test))]
#[derive(Default)]
struct AndroidClientDrainProgress {
    issued: u64,
    completed: u64,
}

#[cfg(any(target_os = "android", test))]
struct AndroidClientDrainRequest {
    ticket: u64,
    drain: sessions::ClientOwnerDrain,
}

#[cfg(any(target_os = "android", test))]
struct AndroidClientDrainCoordinator {
    sender: mpsc::SyncSender<AndroidClientDrainRequest>,
    progress: Arc<(Mutex<AndroidClientDrainProgress>, Condvar)>,
    _worker: std::thread::JoinHandle<()>,
}

#[cfg(any(target_os = "android", test))]
impl AndroidClientDrainCoordinator {
    fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel(ANDROID_CLIENT_DRAIN_QUEUE_CAPACITY);
        let progress = Arc::new((
            Mutex::new(AndroidClientDrainProgress::default()),
            Condvar::new(),
        ));
        let worker_progress = Arc::clone(&progress);
        let worker = match std::thread::Builder::new()
            .name("rustdesk-android-client-drain".to_owned())
            .spawn(move || run_android_client_drain_worker(receiver, worker_progress))
        {
            Ok(worker) => worker,
            Err(error) => {
                log::error!("failed to create Android client drain worker: {error}");
                std::process::abort();
            }
        };
        Self {
            sender,
            progress,
            _worker: worker,
        }
    }

    fn lock_progress(&self) -> std::sync::MutexGuard<'_, AndroidClientDrainProgress> {
        match self.progress.0.lock() {
            Ok(progress) => progress,
            Err(_) => {
                log::error!("Android client drain progress lock was poisoned");
                std::process::abort();
            }
        }
    }

    fn latest_ticket(&self) -> u64 {
        self.lock_progress().issued
    }

    fn handoff(&self, drain: sessions::ClientOwnerDrain) -> ((usize, usize), u64) {
        let counts = (drain.sessions.len(), drain.handlers.len());
        if counts == (0, 0) {
            return (counts, self.latest_ticket());
        }

        let ticket = {
            let mut progress = self.lock_progress();
            let Some(ticket) = progress.issued.checked_add(1) else {
                log::error!("Android client drain ticket space exhausted");
                std::process::abort();
            };
            progress.issued = ticket;
            ticket
        };
        if self
            .sender
            .try_send(AndroidClientDrainRequest { ticket, drain })
            .is_err()
        {
            log::error!("Android client drain ownership handoff failed");
            std::process::abort();
        }
        (counts, ticket)
    }

    fn wait(&self, ticket: u64) -> ResultType<()> {
        let (progress_lock, completed) = &*self.progress;
        let mut progress = match progress_lock.lock() {
            Ok(progress) => progress,
            Err(_) => {
                log::error!("Android client drain progress lock was poisoned");
                std::process::abort();
            }
        };
        if ticket > progress.issued {
            bail!("Android client drain barrier is not owned by this process");
        }
        while progress.completed < ticket {
            progress = match completed.wait(progress) {
                Ok(progress) => progress,
                Err(_) => {
                    log::error!("Android client drain progress lock was poisoned");
                    std::process::abort();
                }
            };
        }
        Ok(())
    }
}

#[cfg(any(target_os = "android", test))]
fn run_android_client_drain_worker(
    receiver: mpsc::Receiver<AndroidClientDrainRequest>,
    progress: Arc<(Mutex<AndroidClientDrainProgress>, Condvar)>,
) -> ! {
    loop {
        let request = match receiver.recv() {
            Ok(request) => request,
            Err(_) => {
                log::error!("Android client drain worker lost its process-lifetime owner");
                std::process::abort();
            }
        };
        let ticket = request.ticket;
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            close_client_owner_drain(request.drain)
        }))
        .is_err()
        {
            log::error!("Android client drain worker panicked before exact finality");
            std::process::abort();
        }

        let (progress_lock, completed) = &*progress;
        let mut progress = match progress_lock.lock() {
            Ok(progress) => progress,
            Err(_) => {
                log::error!("Android client drain progress lock was poisoned");
                std::process::abort();
            }
        };
        if progress.completed.checked_add(1) != Some(ticket) || ticket > progress.issued {
            log::error!("Android client drain completion order was corrupted");
            std::process::abort();
        }
        progress.completed = ticket;
        completed.notify_all();
    }
}

#[cfg(any(target_os = "android", test))]
lazy_static::lazy_static! {
    static ref ANDROID_CLIENT_DRAIN_COORDINATOR: AndroidClientDrainCoordinator =
        AndroidClientDrainCoordinator::new();
}

#[cfg(any(target_os = "android", test))]
fn take_previous_android_mobile_client_sessions(
    client_owner_id: &SessionID,
    session_id: &SessionID,
) -> ResultType<sessions::ClientOwnerDrain> {
    let owner_admission = acquire_android_client_owner(client_owner_id)?;
    let drain = sessions::take_mobile_sessions_except(client_owner_id, session_id);
    drop(owner_admission);
    Ok(drain)
}

#[cfg(test)]
fn close_previous_mobile_client_sessions(
    client_owner_id: &SessionID,
    session_id: &SessionID,
) -> (usize, usize) {
    close_client_owner_drain(sessions::take_mobile_sessions_except(
        client_owner_id,
        session_id,
    ))
}

#[cfg(test)]
fn close_sessions_owned_by(client_owner_id: &SessionID) -> (usize, usize) {
    close_client_owner_drain(sessions::take_sessions_owned_by(client_owner_id))
}

#[cfg(any(target_os = "android", test))]
pub fn begin_android_client_owner() -> Option<u64> {
    let drain_coordinator = &*ANDROID_CLIENT_DRAIN_COORDINATOR;
    // Admission takes the owner and session-table locks in this order. Keep the owner write lock
    // through exact table removal and bounded handoff so no obsolete add/start can land after the
    // transition and no replacement can observe an unregistered predecessor drain.
    let mut owner = ANDROID_CLIENT_OWNER.write().unwrap();
    let (generation, previous_owner) = owner.begin(drain_coordinator.latest_ticket())?;
    if let Some(previous_owner) = previous_owner {
        let previous_drain = sessions::take_sessions_owned_by(&previous_owner);
        let ((peer_count, ui_count), drain_barrier) = drain_coordinator.handoff(previous_drain);
        owner.drain_barrier = drain_barrier;
        if peer_count != 0 || ui_count != 0 {
            log::info!(
                "Retired {peer_count} superseded Android client peer session(s) ({ui_count} UI handler(s)) into exact drain ticket {drain_barrier} before creating Activity owner generation {generation}"
            );
        }
    }
    drop(owner);
    Some(generation)
}

#[cfg(any(target_os = "android", test))]
pub fn bind_android_client_owner(generation: u64, session_id: SessionID) -> bool {
    ANDROID_CLIENT_OWNER
        .write()
        .unwrap()
        .bind(generation, session_id)
}

#[cfg(any(target_os = "android", test))]
pub fn resume_android_client_owner(generation: u64, session_id: SessionID) -> Option<u64> {
    // A stopped Activity can remain in Android's back stack while another MainActivity becomes the
    // owner. Resuming that obsolete Activity must not drain or replace the current isolate. Only the
    // already-current UUID may reconcile a JNI response that Kotlin did not record.
    ANDROID_CLIENT_OWNER
        .read()
        .unwrap()
        .resume(generation, session_id)
}

#[cfg(any(target_os = "android", test))]
fn acquire_android_client_owner(
    session_id: &SessionID,
) -> ResultType<std::sync::RwLockReadGuard<'static, AndroidClientOwnerState>> {
    let owner = ANDROID_CLIENT_OWNER.read().unwrap();
    if !owner.allows(session_id) {
        bail!("Android client session owner is no longer active");
    }
    Ok(owner)
}

#[cfg(any(target_os = "android", test))]
pub fn wait_for_android_client_owner_drain(session_id: &SessionID) -> ResultType<()> {
    let (generation, drain_barrier) = ANDROID_CLIENT_OWNER
        .read()
        .unwrap()
        .admission_barrier(session_id)
        .ok_or_else(|| anyhow!("Android client session owner is no longer active"))?;

    ANDROID_CLIENT_DRAIN_COORDINATOR.wait(drain_barrier)?;

    let owner = ANDROID_CLIENT_OWNER.read().unwrap();
    if owner.generation != generation
        || owner.admission_barrier(session_id) != Some((generation, drain_barrier))
    {
        bail!("Android client session owner changed while its predecessor drained");
    }
    Ok(())
}

#[cfg(any(target_os = "android", test))]
pub fn retire_android_client_owner(generation: u64, session_id: &SessionID) -> (usize, usize) {
    let drain_coordinator = &*ANDROID_CLIENT_DRAIN_COORDINATOR;
    let mut owner = ANDROID_CLIENT_OWNER.write().unwrap();
    if !owner.retire(generation, session_id) {
        return (0, 0);
    }
    let retired_drain = sessions::take_sessions_owned_by(session_id);
    let (retired, _) = drain_coordinator.handoff(retired_drain);
    drop(owner);
    retired
}

#[cfg(test)]
mod compressed_ui_handoff_tests {
    use super::*;
    use flutter_rust_bridge::ffi::io::{
        ffi::{DartCObject, DartCObjectType},
        store_dart_post_cobject,
    };
    use std::{cell::RefCell, ffi::CStr, sync::Once};

    const TEST_PORT: i64 = 17_000_001;
    static INSTALL_POST_CALLBACK: Once = Once::new();
    thread_local! {
        static POSTS: RefCell<Vec<Option<serde_json::Value>>> = RefCell::new(Vec::new());
    }

    // Borrow only the live bridge-owned graph. Both envelopes are [tag, value]:
    // Rust2Dart success, then the generated EventToUI::Event variant.
    unsafe fn event_from_post(mut object: *mut DartCObject) -> Option<serde_json::Value> {
        for _ in 0..2 {
            let envelope = object.as_ref()?;
            if envelope.ty != DartCObjectType::DartArray {
                return None;
            }
            let array = envelope.value.as_array;
            if array.length != 2 || array.values.is_null() {
                return None;
            }
            let tag = (*array.values).as_ref()?;
            if tag.ty != DartCObjectType::DartInt32 || tag.value.as_int32 != 0 {
                return None;
            }
            object = *array.values.add(1);
        }
        let event = object.as_ref()?;
        if event.ty != DartCObjectType::DartString || event.value.as_string.is_null() {
            return None;
        }
        serde_json::from_str(CStr::from_ptr(event.value.as_string).to_str().ok()?).ok()
    }

    unsafe extern "C" fn record_post(port: i64, object: *mut DartCObject) -> bool {
        if port != TEST_PORT {
            return false;
        }
        // No unwind crosses the native callback; no graph pointer escapes it.
        std::panic::catch_unwind(|| {
            let event = event_from_post(object);
            let recognized = event.is_some();
            POSTS.with(|posts| posts.borrow_mut().push(event));
            recognized
        })
        .unwrap_or(false)
    }

    fn terminal_handler() -> FlutterHandler {
        // This process never starts a Dart VM. Install one permanent recorder and
        // keep observations thread-local so other tests' ports retain refusal.
        INSTALL_POST_CALLBACK.call_once(|| unsafe { store_dart_post_cobject(record_post) });
        POSTS.with(|posts| posts.borrow_mut().clear());
        let handler = FlutterHandler::default();
        handler.session_handlers.write().unwrap().insert(
            SessionID::new_v4(),
            SessionHandler {
                event_stream: Some(StreamSink::new(
                    flutter_rust_bridge::rust2dart::Rust2Dart::new(TEST_PORT),
                )),
                ..Default::default()
            },
        );
        handler
    }

    fn terminal_data(handler: &FlutterHandler, data: Vec<u8>, compressed: bool) {
        let mut response = TerminalResponse::new();
        response.set_data(TerminalData {
            terminal_id: 23,
            data: data.into(),
            compressed,
            ..Default::default()
        });
        handler.handle_terminal_response(response);
    }

    fn assert_terminal_decode_error() {
        POSTS.with(|posts| {
            let mut posts = posts.borrow_mut();
            assert_eq!(posts.len(), 1, "the owning terminal receives the decode failure");
            let event = posts.pop().unwrap().expect("real terminal event envelope");
            assert_eq!(event["name"], "terminal_response");
            assert_eq!(event["type"], "error");
            assert_eq!(event["terminal_id"], 23);
            assert!(event["message"].as_str().is_some_and(|message| !message.is_empty()));
            assert!(event.get("data").is_none(), "no successful output on failure");
        });
    }

    #[test]
    fn malformed_terminal_output_does_not_post_a_success_event() {
        let handler = terminal_handler();
        terminal_data(&handler, b"not a zstd frame".to_vec(), true);
        assert_terminal_decode_error();
    }

    #[test]
    fn truncated_terminal_output_does_not_post_a_success_event() {
        let handler = terminal_handler();
        let mut encoded = hbb_common::compress::compress(b"terminal output")
            .expect("compress terminal fixture");
        assert!(encoded.pop().is_some());
        assert!(hbb_common::compress::try_decompress(&encoded).is_err());
        terminal_data(&handler, encoded, true);
        assert_terminal_decode_error();
    }

    #[test]
    fn terminal_output_of_one_message_is_limited() {
        let handler = terminal_handler();
        let output = vec![b'x'; MAX_TERMINAL_OUTPUT_BYTES + 1];
        let compressed = hbb_common::compress::compress(&output).expect("compress terminal fixture");
        for (data, compressed) in [(output, false), (compressed, true)] {
            terminal_data(&handler, data, compressed);
            assert_terminal_decode_error();
        }
    }

    #[test]
    fn valid_terminal_output_preserves_binary_and_empty_events() {
        let handler = terminal_handler();
        for compressed in [false, true] {
            for payload in [&b"\x00\xffterminal\r\n"[..], &b""[..]] {
                let encoded = if compressed {
                    hbb_common::compress::compress(payload).expect("compress terminal fixture")
                } else {
                    payload.to_vec()
                };
                terminal_data(&handler, encoded, compressed);
                POSTS.with(|posts| {
                    let mut posts = posts.borrow_mut();
                    assert_eq!(posts.len(), 1, "one real bridge post per valid response");
                    assert_eq!(
                        posts.pop().unwrap(),
                        Some(json!({
                            "name": "terminal_response",
                            "type": "data",
                            "terminal_id": 23,
                            "data": crate::encode64(payload),
                            "cost": payload.len() + 1024,
                        }))
                    );
                });
            }
        }
    }

    #[test]
    fn cursor_decode_refuses_malformed_truncated_and_wrong_size_payloads() {
        let mut cursor = CursorData {
            width: 1,
            height: 1,
            colors: hbb_common::compress::compress(&[1, 2, 3, 4])
                .expect("compress cursor fixture")
                .into(),
            ..Default::default()
        };
        assert_eq!(remote_cursor_rgba_for_ui(&cursor), Some(vec![1, 2, 3, 4]));
        // Few pixels, but X11 ends a program over such a side.
        for (width, height, accepted) in [(1, 1024, true), (1, 40_000, false), (40_000, 1, false)] {
            let colors = hbb_common::compress::compress(&vec![0; (width * height * 4) as usize]);
            let long = CursorData {
                width,
                height,
                colors: colors.expect("compress cursor fixture").into(),
                ..Default::default()
            };
            assert_eq!(remote_cursor_rgba_for_ui(&long).is_some(), accepted, "{width}x{height}");
        }
        let mut truncated = cursor.colors.to_vec();
        assert!(truncated.pop().is_some());
        for encoded in [
            b"not a zstd frame".to_vec(),
            truncated,
            hbb_common::compress::compress(&[]).expect("compress cursor fixture"),
            hbb_common::compress::compress(&[1, 2, 3, 4, 5])
                .expect("compress cursor fixture"),
        ] {
            cursor.colors = encoded.into();
            assert!(remote_cursor_rgba_for_ui(&cursor).is_none());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod viewer_credential_bridge_tests {
    use super::*;
    use hbb_common::config::PeerConfig;

    #[test]
    fn explicit_password_survives_all_session_factories_and_exact_retirement() {
        let root = std::env::temp_dir().join(format!("viewer-credential-factory-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::env::set_var("XDG_CONFIG_HOME", &root);
        assert!(!hbb_common::at_rest_storage_key().unwrap().is_empty());
        assert!(sessions::get_sessions().is_empty());

        let kinds = [
            (ConnType::DEFAULT_CONN, false, false, false, false, false),
            (ConnType::FILE_TRANSFER, true, false, false, false, false),
            (ConnType::VIEW_CAMERA, false, true, false, false, false),
            (ConnType::PORT_FORWARD, false, false, true, false, false),
            (ConnType::RDP, false, false, true, true, false),
            (ConnType::TERMINAL, false, false, false, false, true),
        ];
        for (index, (kind, files, camera, forward, rdp, terminal)) in kinds.into_iter().enumerate() {
            for (input_index, input) in ["explicit-operator-password", ""].into_iter().enumerate() {
                let peer = format!("127.0.0.1:{}", 24000 + index * 2 + input_index);
                let mut config = PeerConfig::default();
                config.password_prs = b"stored-peer-prs".to_vec();
                config.store(&peer).unwrap();
                assert_eq!(PeerConfig::load(&peer).unwrap().password_prs, config.password_prs);

                let session_id = SessionID::new_v4();
                let client_owner_id = SessionID::new_v4();
                let result = crate::flutter_ffi::session_add_sync(
                    session_id,
                    client_owner_id,
                    peer.clone(),
                    files,
                    camera,
                    forward,
                    rdp,
                    terminal,
                    input.to_owned(),
                    None,
                );
                assert!(result.0.is_empty(), "session preparation failed: {}", result.0);
                let session = sessions::get_session_by_session_id(&session_id).unwrap();
                assert_eq!(session.lc.read().unwrap().conn_type, kind);
                assert_eq!(session.get_connect_password(), input);
                assert!(session.sender.read().unwrap().is_none());
                assert!(sessions::session_has_client_owner(&session_id, &client_owner_id));

                session.lc.write().unwrap().connect_password = "prompt-override".to_owned();
                assert_eq!(session.get_connect_password(), "prompt-override");
                assert_eq!(PeerConfig::load(&peer).unwrap().password_prs, config.password_prs);

                let retired = sessions::remove_session_by_exact_ui_owner(&session_id, &client_owner_id)
                    .expect("the final exact UI owner retires its peer");
                assert!(Arc::ptr_eq(&retired, &session));
                assert!(sessions::get_session_by_session_id(&session_id).is_none());
                drop(retired);
                drop(session);
            }
        }
        assert!(sessions::get_sessions().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "flutter_keyboard_tests.rs"]
mod keyboard_input_tests;

#[cfg(test)]
#[path = "flutter_restart_tests.rs"]
mod restart_tests;

#[cfg(test)]
mod mobile_session_lifecycle_tests {
    use super::*;
    use crate::client::io_loop::{viewer_video_refresh_channel, ViewerVideoRefreshRequest};
    use hbb_common::tokio;
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::Duration;

    pub(super) static TEST_LOCK: Mutex<()> = Mutex::new(());
    const TEST_RGBA_INFO: RgbaFrameInfo = RgbaFrameInfo {
        width: 2,
        height: 2,
        refresh_requests: 0,
    };

    fn test_ui_frame(pixels: Vec<u8>) -> Option<Vec<u8>> {
        Some(ui_rgba_frame(&pixels, TEST_RGBA_INFO))
    }

    fn rgba_info(width: usize, height: usize, refresh_requests: u64) -> RgbaFrameInfo {
        RgbaFrameInfo {
            width,
            height,
            refresh_requests,
        }
    }

    fn initialized_test_session(peer_id: &str, conn_type: ConnType) -> FlutterSession {
        let session: FlutterSession = Arc::new(Session::default());
        session
            .lc
            .write()
            .unwrap()
            .initialize(peer_id.to_owned(), conn_type, None);
        session
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11ex_desktop_tab_move_requires_live_source_and_preserves_peer_on_old_close() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let source_id = SessionID::new_v4();
        let source_owner = SessionID::new_v4();
        let destination_id = SessionID::new_v4();
        let destination_owner = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            source_id,
            source_owner,
            "desktop-tab-move-host",
            ConnType::DEFAULT_CONN,
        );
        let mut peer_info = PeerInfo::new();
        peer_info.version = "1.4.7".to_owned();
        peer_info.displays = vec![DisplayInfo::new()];
        *session.ui_handler.peer_info.write().unwrap() = peer_info;
        session.lc.write().unwrap().version = hbb_common::get_version_number("1.4.7");
        {
            let mut handlers = session.session_handlers.write().unwrap();
            let source = handlers.get_mut(&source_id).unwrap();
            source.displays = vec![0];
            source.event_stream = Some(StreamSink::new(
                flutter_rust_bridge::rust2dart::Rust2Dart::new(1),
            ));
        }
        let (sender, _receiver) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);

        let move_tab = |old_id, old_owner, new_owner| {
            session_add_existed_for_move(
                "desktop-tab-move-host".to_owned(),
                destination_id,
                new_owner,
                old_id,
                old_owner,
                vec![0],
                false,
            )
        };
        assert!(move_tab(source_id, SessionID::new_v4(), destination_owner).is_err());
        assert!(move_tab(SessionID::new_v4(), source_owner, destination_owner).is_err());
        assert!(move_tab(source_id, source_owner, source_owner).is_err());
        assert!(!sessions::session_has_client_owner(&destination_id, &destination_owner));

        move_tab(source_id, source_owner, destination_owner)
            .expect("exact live source admits a fresh destination owner");
        assert!(sessions::session_has_client_owner(&source_id, &source_owner));
        assert!(sessions::session_has_client_owner(&destination_id, &destination_owner));
        assert!(sessions::remove_session_by_exact_ui_owner(&source_id, &source_owner).is_none());
        assert!(sessions::contains_peer("desktop-tab-move-host", ConnType::DEFAULT_CONN));
        assert!(sessions::session_has_client_owner(&destination_id, &destination_owner));

        let retired = sessions::remove_session_by_exact_ui_owner(
            &destination_id,
            &destination_owner,
        )
        .expect("last exact destination owner retires the peer");
        retired.close_and_join();
        sessions::clear_for_test();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11go_display_selection_is_exact_owned_ordered_and_commit_after_admission() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let session_id = SessionID::new_v4();
        let current_owner = SessionID::new_v4();
        let stale_owner = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            session_id,
            current_owner,
            "display-selection-host",
            ConnType::DEFAULT_CONN,
        );
        let mut peer_info = PeerInfo::new();
        peer_info.version = "1.4.7".to_owned();
        peer_info.displays = (0..3).map(|_| DisplayInfo::new()).collect();
        *session.ui_handler.peer_info.write().unwrap() = peer_info.clone();
        {
            let mut lc = session.lc.write().unwrap();
            lc.version = hbb_common::get_version_number("1.4.7");
            // Live topology belongs to FlutterHandler::peer_info. Keep the
            // login snapshot deliberately stale so the regression proves
            // display selection does not validate against it.
            lc.peer_info = Some(PeerInfo::new());
        }

        let mut old_frame = vec![1; 4];
        session
            .ui_handler
            .offer_rgba_to_sessions(&[session_id], 0, &mut old_frame, TEST_RGBA_INFO);
        let mut selected_frame = vec![2; 4];
        session.ui_handler.offer_rgba_to_sessions(
            &[session_id],
            1,
            &mut selected_frame,
            TEST_RGBA_INFO,
        );

        assert!(sessions::session_switch_display(session_id, stale_owner, vec![1]).is_err());
        assert!(sessions::session_switch_display(session_id, current_owner, vec![-1]).is_err());
        assert!(sessions::session_switch_display(session_id, current_owner, vec![1, 1],).is_err());
        // Overtaken by a shorter display list, and by the end of the network round.
        assert!(
            !sessions::session_switch_display(session_id, current_owner, vec![3])
                .expect("a selection from a longer list is not an error")
        );
        assert!(
            !sessions::session_switch_display(session_id, current_owner, vec![1])
                .expect("a selection without a network round is not an error")
        );
        {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            assert!(handlers.get(&session_id).unwrap().displays.is_empty());
        }
        {
            let mailboxes = session.ui_handler.display_rgbas.read().unwrap();
            assert!(mailboxes.contains_key(&(session_id, 0)));
            assert!(mailboxes.contains_key(&(session_id, 1)));
        }

        let (sender, mut receiver) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);
        assert!(
            sessions::session_switch_display(session_id, current_owner, vec![1])
                .expect("the exact current owner may admit one ordered display selection")
        );

        let command = receiver
            .recv()
            .await
            .expect("the admitted display selection remains owned by its round")
            .expect("the viewer command round remains healthy");
        let Data::DisplaySelection(command) = command else {
            panic!("display selection must use its typed ordered command");
        };
        let (switch_display, capture_set, refresh) = command.into_parts();
        assert_eq!(switch_display.map(DisplaySelectionSwitch::display), Some(1));
        assert_eq!(&*capture_set, &[1]);
        assert!(matches!(
            refresh,
            Some(DisplaySelectionRefresh::Displays(displays)) if &*displays == [1]
        ));
        {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            assert_eq!(handlers.get(&session_id).unwrap().displays, vec![1]);
        }
        {
            let mailboxes = session.ui_handler.display_rgbas.read().unwrap();
            assert!(!mailboxes.contains_key(&(session_id, 0)));
            assert!(mailboxes.contains_key(&(session_id, 1)));
        }

        let second_session_id = SessionID::new_v4();
        let second_owner = SessionID::new_v4();
        let invalid_session_id = SessionID::new_v4();
        let replacement_owner = SessionID::new_v4();
        let admitted_sender = session
            .sender
            .write()
            .unwrap()
            .take()
            .expect("the test round sender is installed");
        assert!(session_add_existed(
            "display-selection-host".to_owned(),
            session_id,
            replacement_owner,
            vec![2],
            false,
        )
        .is_err());
        {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            let handler = handlers.get(&session_id).unwrap();
            assert_eq!(handler.client_owner_id, Some(current_owner));
            assert_eq!(handler.displays, vec![1]);
        }
        *session.sender.write().unwrap() = Some(admitted_sender);
        assert!(session_add_existed(
            "display-selection-host".to_owned(),
            invalid_session_id,
            second_owner,
            vec![-1],
            false,
        )
        .is_err());
        session_add_existed(
            "display-selection-host".to_owned(),
            second_session_id,
            second_owner,
            vec![2],
            false,
        )
        .expect("a valid second exact UI owner may admit its startup capture");
        assert!(sessions::session_switch_display(second_session_id, stale_owner, vec![2]).is_err());

        let command = receiver
            .recv()
            .await
            .expect("the ordered capture selection remains owned by its round")
            .expect("the viewer command round remains healthy");
        let Data::DisplaySelection(command) = command else {
            panic!("startup capture selection must use its typed ordered command");
        };
        let (switch_display, capture_set, refresh) = command.into_parts();
        assert!(switch_display.is_none());
        assert_eq!(&*capture_set, &[1, 2]);
        assert!(matches!(
            refresh,
            Some(DisplaySelectionRefresh::Displays(displays)) if &*displays == [2]
        ));
        {
            let handlers = session.ui_handler.session_handlers.read().unwrap();
            assert!(!handlers.contains_key(&invalid_session_id));
            assert_eq!(handlers.get(&second_session_id).unwrap().displays, vec![2]);
        }

        session.lc.write().unwrap().version = 0;
        assert_eq!(
            sessions::ordered_display_selection_refresh(&session, &[2]),
            DisplaySelectionRefresh::All
        );

        sessions::clear_for_test();
    }

    #[test]
    fn r_s11gt_initial_peer_info_binds_one_exact_display_owner_once() {
        let initial_session = SessionID::new_v4();
        let explicit_session = SessionID::new_v4();
        let mut handlers = HashMap::new();
        handlers.insert(
            initial_session,
            SessionHandler {
                awaiting_initial_display: true,
                ..Default::default()
            },
        );
        handlers.insert(
            explicit_session,
            SessionHandler {
                displays: vec![0],
                ..Default::default()
            },
        );
        let mut peer_info = PeerInfo::new();
        peer_info.displays = (0..3).map(|_| DisplayInfo::new()).collect();
        peer_info.current_display = 2;

        bind_initial_display_owner(
            &mut handlers,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .expect("the bounded initial display binds to the sole marked UI owner");
        assert_eq!(handlers.get(&initial_session).unwrap().displays, vec![2]);
        assert!(
            !handlers
                .get(&initial_session)
                .unwrap()
                .awaiting_initial_display
        );
        assert_eq!(handlers.get(&explicit_session).unwrap().displays, vec![0]);

        peer_info.current_display = 1;
        bind_initial_display_owner(
            &mut handlers,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .expect("a reconnect preserves every already-explicit native display owner");
        assert_eq!(handlers.get(&initial_session).unwrap().displays, vec![2]);
        assert_eq!(handlers.get(&explicit_session).unwrap().displays, vec![0]);
    }

    #[test]
    fn r_s11gt_initial_display_binding_refuses_ambiguous_or_invalid_authority() {
        let first = SessionID::new_v4();
        let second = SessionID::new_v4();
        let mut peer_info = PeerInfo::new();
        peer_info.displays = (0..2).map(|_| DisplayInfo::new()).collect();

        let mut ambiguous = HashMap::new();
        for session_id in [first, second] {
            ambiguous.insert(
                session_id,
                SessionHandler {
                    awaiting_initial_display: true,
                    ..Default::default()
                },
            );
        }
        assert!(bind_initial_display_owner(
            &mut ambiguous,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .is_err());
        assert!(ambiguous
            .values()
            .all(|handler| handler.displays.is_empty()));

        let mut missing = HashMap::from([(first, SessionHandler::default())]);
        assert!(bind_initial_display_owner(
            &mut missing,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .is_err());
        assert!(missing.get(&first).unwrap().displays.is_empty());

        let mut unmarked_empty = HashMap::from([
            (
                first,
                SessionHandler {
                    awaiting_initial_display: true,
                    ..Default::default()
                },
            ),
            (second, SessionHandler::default()),
        ]);
        assert!(bind_initial_display_owner(
            &mut unmarked_empty,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .is_err());
        assert!(unmarked_empty
            .values()
            .all(|handler| handler.displays.is_empty()));

        let mut outside_inventory = HashMap::new();
        outside_inventory.insert(
            first,
            SessionHandler {
                awaiting_initial_display: true,
                ..Default::default()
            },
        );
        peer_info.current_display = 2;
        assert!(bind_initial_display_owner(
            &mut outside_inventory,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .is_err());
        assert!(outside_inventory.get(&first).unwrap().displays.is_empty());

        let mut negative = HashMap::new();
        negative.insert(
            first,
            SessionHandler {
                awaiting_initial_display: true,
                ..Default::default()
            },
        );
        assert!(bind_initial_display_owner(&mut negative, -1, peer_info.displays.len()).is_err());
        assert!(negative.get(&first).unwrap().displays.is_empty());

        let mut conflicting = HashMap::new();
        conflicting.insert(
            first,
            SessionHandler {
                displays: vec![0],
                awaiting_initial_display: true,
                ..Default::default()
            },
        );
        peer_info.current_display = 0;
        assert!(bind_initial_display_owner(
            &mut conflicting,
            peer_info.current_display,
            peer_info.displays.len(),
        )
        .is_err());
        assert_eq!(conflicting.get(&first).unwrap().displays, vec![0]);
    }

    #[test]
    fn r_s11gt_reconnect_preserves_explicit_display_owners_without_rebinding() {
        let first = SessionID::new_v4();
        let second = SessionID::new_v4();
        let mut handlers = HashMap::from([
            (
                first,
                SessionHandler {
                    displays: vec![2],
                    ..Default::default()
                },
            ),
            (
                second,
                SessionHandler {
                    displays: vec![0, 1],
                    ..Default::default()
                },
            ),
        ]);

        bind_initial_display_owner(&mut handlers, 1, 3)
            .expect("a reconnect with complete explicit ownership is admissible");
        assert_eq!(handlers.get(&first).unwrap().displays, vec![2]);
        assert_eq!(handlers.get(&second).unwrap().displays, vec![0, 1]);
        assert!(handlers
            .values()
            .all(|handler| !handler.awaiting_initial_display));
    }

    #[test]
    fn windows_go_on_when_the_host_comes_back_with_fewer_displays() {
        let windows: Vec<_> = [vec![2], vec![0, 1, 2], vec![0]]
            .into_iter()
            .map(|displays| {
                let handler = SessionHandler {
                    displays,
                    ..Default::default()
                };
                (SessionID::new_v4(), handler)
            })
            .collect();
        let ids: Vec<_> = windows.iter().map(|(id, _)| *id).collect();
        let mut handlers: HashMap<_, _> = windows.into_iter().collect();
        let shown = |handlers: &HashMap<SessionID, SessionHandler>| -> Vec<Vec<usize>> {
            ids.iter().map(|id| handlers[id].displays.clone()).collect()
        };

        bind_initial_display_owner(&mut handlers, 1, 2).unwrap();
        assert_eq!(shown(&handlers), [vec![1], vec![0, 1], vec![0]]);
        bind_initial_display_owner(&mut handlers, 0, 1).unwrap();
        assert_eq!(shown(&handlers), [vec![0], vec![0], vec![0]]);
    }

    #[test]
    fn r_s11gt_session_start_requires_fresh_or_explicit_display_authority() {
        assert!(admit_session_start(true, false, true, true, false)
            .expect("a first fresh video UI route starts the peer connection"));
        assert!(!admit_session_start(true, true, true, true, true)
            .expect("a marker-bearing pre-PeerInfo stream replacement may attach"));
        assert!(!admit_session_start(true, false, true, true, true)
            .expect("a marker-bearing streamless attachment cannot restart peer I/O"));
        assert!(!admit_session_start(true, false, false, true, true)
            .expect("a pending initial owner remains attachable beside an explicit owner"));
        assert!(!admit_session_start(true, false, false, false, false)
            .expect("an explicitly selected existing video UI route may attach"));
        assert!(admit_session_start(true, false, false, true, false).is_err());
        assert!(admit_session_start(true, true, true, true, false).is_err());
        assert!(!admit_session_start(false, false, false, true, false)
            .expect("a second nonvideo UI route does not require display ownership"));
    }

    #[test]
    fn r_s11gt_capture_authority_excludes_renderer_resource_keys() {
        let session_id = SessionID::new_v4();
        let mut handler = SessionHandler {
            displays: vec![1],
            ..Default::default()
        };
        assert!(!handler.set_owned_display_size(4, 640, 480, || {
            panic!("an unowned display requested a frame")
        }));
        assert!(handler
            .renderer
            .map_display_sessions
            .read()
            .unwrap()
            .is_empty());
        assert!(handler
            .renderer
            .update_pixelbuffer_texture(4, 41, true, || Ok(())));
        let handlers = HashMap::from([(session_id, handler)]);

        assert_eq!(
            sessions::remaining_displays(None, &handlers)
                .expect("the exact native handler display set is protocol-representable"),
            vec![1]
        );
    }

    #[test]
    fn r_s11gt_renderer_size_requires_exact_current_ui_owner() {
        let flutter = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let current_owner = SessionID::new_v4();
        let stale_owner = SessionID::new_v4();
        flutter.session_handlers.write().unwrap().insert(
            session_id,
            SessionHandler {
                client_owner_id: Some(current_owner),
                displays: vec![1],
                ..Default::default()
            },
        );

        assert_eq!(
            flutter.set_exact_owned_display_size(&session_id, &stale_owner, 1, 320, 240, || {}),
            Some(false)
        );
        assert_eq!(
            flutter.set_exact_owned_display_size(&session_id, &current_owner, 4, 320, 240, || {}),
            Some(false)
        );
        assert!(flutter
            .session_handlers
            .read()
            .unwrap()
            .get(&session_id)
            .unwrap()
            .renderer
            .map_display_sessions
            .read()
            .unwrap()
            .is_empty());

        assert_eq!(
            flutter.set_exact_owned_display_size(&session_id, &current_owner, 1, 640, 480, || {}),
            Some(true)
        );
        assert_eq!(
            flutter.set_exact_owned_display_size(&session_id, &stale_owner, 1, 800, 600, || {}),
            Some(false)
        );
        let handlers = flutter.session_handlers.read().unwrap();
        let renderer = handlers
            .get(&session_id)
            .unwrap()
            .renderer
            .map_display_sessions
            .read()
            .unwrap();
        assert_eq!(renderer.get(&1).unwrap().size, (640, 480));
    }

    #[test]
    fn r_s11ff_r_s11gs_video_refresh_derives_the_current_exact_ui_owner_displays() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let session_id = SessionID::new_v4();
        let current_owner = SessionID::new_v4();
        let stale_owner = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            session_id,
            current_owner,
            "refresh-host",
            ConnType::DEFAULT_CONN,
        );
        {
            let mut peer_info = PeerInfo::new();
            peer_info.displays = (0..5).map(|_| DisplayInfo::new()).collect();
            let mut lc = session.lc.write().unwrap();
            lc.version = hbb_common::get_version_number("1.4.7");
            lc.peer_info = Some(peer_info);
        }
        let (sender, receiver) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(sender);

        assert!(
            sessions::request_video_refresh_for_exact_ui_owner(&session_id, &stale_owner,).is_err()
        );
        assert_eq!(receiver.try_recv(), None);

        assert!(
            sessions::request_video_refresh_for_exact_ui_owner(&session_id, &current_owner,)
                .is_err()
        );
        assert_eq!(receiver.try_recv(), None);

        {
            let mut handlers = session.ui_handler.session_handlers.write().unwrap();
            handlers.get_mut(&session_id).unwrap().displays = vec![5];
        }
        assert!(
            sessions::request_video_refresh_for_exact_ui_owner(&session_id, &current_owner,)
                .is_err()
        );
        assert_eq!(receiver.try_recv(), None);

        {
            let mut handlers = session.ui_handler.session_handlers.write().unwrap();
            handlers.get_mut(&session_id).unwrap().displays = vec![1, 4];
        }
        sessions::request_video_refresh_for_exact_ui_owner(&session_id, &current_owner)
            .expect("the current exact UI owner may admit a refresh");
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(1))
        );
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(4))
        );

        sessions::clear_for_test();
    }

    #[test]
    fn r_s11fc_texture_notification_commits_only_after_native_and_ui_admission() {
        let mut render_notified = false;
        let mut notification_attempts = 0;

        assert!(!commit_first_texture_notification(
            &mut render_notified,
            false,
            || {
                notification_attempts += 1;
                true
            },
        ));
        assert!(!render_notified);
        assert_eq!(notification_attempts, 0);

        assert!(!commit_first_texture_notification(
            &mut render_notified,
            true,
            || {
                notification_attempts += 1;
                false
            },
        ));
        assert!(!render_notified);
        assert_eq!(notification_attempts, 1);

        assert!(commit_first_texture_notification(
            &mut render_notified,
            true,
            || {
                notification_attempts += 1;
                true
            },
        ));
        assert!(render_notified);
        assert_eq!(notification_attempts, 2);

        assert!(!commit_first_texture_notification(
            &mut render_notified,
            true,
            || {
                notification_attempts += 1;
                true
            },
        ));
        assert_eq!(notification_attempts, 2);
    }

    #[test]
    fn r_s11gu_cursor_position_mailbox_retains_one_publication_and_only_the_latest_successor() {
        let first = CursorPositionValue { x: 10, y: 20 };
        let second = CursorPositionValue { x: 30, y: 40 };
        let latest = CursorPositionValue { x: 50, y: 60 };
        let mut mailbox = CursorPositionMailbox::default();

        let CursorPositionOffer::Published(first_publication) = mailbox.offer(first, || Some(1))
        else {
            panic!("first cursor position was not published");
        };
        assert_eq!(
            mailbox.offer(second, || Some(2)),
            CursorPositionOffer::Pending
        );
        assert_eq!(
            mailbox.offer(latest, || Some(3)),
            CursorPositionOffer::Pending
        );
        assert_eq!(mailbox.published, Some(first_publication));
        assert_eq!(mailbox.current, Some(latest));

        assert_eq!(
            mailbox.acknowledge(
                CursorPositionPublication {
                    position: second,
                    publication: 1,
                },
                || Some(2),
            ),
            CursorPositionAcknowledgement::Ignored
        );
        assert_eq!(
            mailbox.acknowledge(
                CursorPositionPublication {
                    position: first,
                    publication: first_publication.publication + 1,
                },
                || Some(2),
            ),
            CursorPositionAcknowledgement::Ignored
        );
        let CursorPositionAcknowledgement::Promoted(latest_publication) =
            mailbox.acknowledge(first_publication, || Some(2))
        else {
            panic!("latest cursor position was not promoted");
        };
        assert_eq!(latest_publication.position, latest);
        assert_eq!(latest_publication.publication, 2);
        assert_eq!(
            mailbox.acknowledge(latest_publication, || Some(3)),
            CursorPositionAcknowledgement::Drained
        );
        assert!(mailbox.published.is_none());
        assert_eq!(mailbox.current, Some(latest));
        let CursorPositionRearm::Rearmed(replayed) = mailbox.rearm(|| Some(3)) else {
            panic!("the acknowledged current position was not replayed");
        };
        assert_eq!(replayed.position, latest);
        assert_eq!(replayed.publication, 3);
    }

    #[test]
    fn r_s11gu_cursor_topology_barrier_discards_only_pre_topology_pending_state() {
        let before = CursorPositionValue { x: 10, y: 20 };
        let pre_topology_pending = CursorPositionValue { x: 30, y: 40 };
        let after = CursorPositionValue { x: 50, y: 60 };
        let mut mailbox = CursorPositionMailbox::default();
        let CursorPositionOffer::Published(before_publication) = mailbox.offer(before, || Some(1))
        else {
            panic!("first cursor position was not published");
        };
        assert_eq!(
            mailbox.offer(pre_topology_pending, || Some(2)),
            CursorPositionOffer::Pending
        );
        mailbox.invalidate_current();
        assert_eq!(mailbox.published, Some(before_publication));
        assert!(mailbox.current.is_none());

        assert_eq!(
            mailbox.offer(after, || Some(2)),
            CursorPositionOffer::Pending
        );
        let CursorPositionAcknowledgement::Promoted(after_publication) =
            mailbox.acknowledge(before_publication, || Some(2))
        else {
            panic!("post-topology cursor position was not promoted");
        };
        assert_eq!(after_publication.position, after);
        assert!(is_cursor_position_topology_barrier("peer_info"));
        assert!(is_cursor_position_topology_barrier("switch_display"));
        assert!(!is_cursor_position_topology_barrier("clipboard"));
    }

    #[test]
    fn r_s11gu_cursor_stream_rearm_replaces_the_token_and_keeps_only_latest_state() {
        let first = CursorPositionValue { x: 10, y: 20 };
        let latest = CursorPositionValue { x: 50, y: 60 };
        let mut mailbox = CursorPositionMailbox::default();
        let CursorPositionOffer::Published(first_publication) = mailbox.offer(first, || Some(1))
        else {
            panic!("first cursor position was not published");
        };
        assert_eq!(
            mailbox.offer(latest, || Some(2)),
            CursorPositionOffer::Pending
        );
        let CursorPositionRearm::Rearmed(rearmed) = mailbox.rearm(|| Some(2)) else {
            panic!("cursor position was not re-armed for the replacement stream");
        };
        assert_eq!(rearmed.position, latest);
        assert_eq!(rearmed.publication, 2);
        assert_eq!(
            mailbox.acknowledge(first_publication, || Some(3)),
            CursorPositionAcknowledgement::Ignored
        );
        assert_eq!(
            mailbox.acknowledge(rearmed, || Some(3)),
            CursorPositionAcknowledgement::Drained
        );
        assert_eq!(mailbox.current, Some(latest));

        let CursorPositionRearm::Rearmed(replayed_after_drain) = mailbox.rearm(|| Some(3)) else {
            panic!("the current cursor position was not replayed after acknowledgement");
        };
        assert_eq!(replayed_after_drain.position, latest);
        assert_eq!(
            mailbox.acknowledge(replayed_after_drain, || Some(4)),
            CursorPositionAcknowledgement::Drained
        );

        let CursorPositionOffer::Published(exhausted_publication) =
            mailbox.offer(first, || Some(4))
        else {
            panic!("cursor position was not republished after drain");
        };
        assert_eq!(
            mailbox.offer(latest, || Some(4)),
            CursorPositionOffer::Pending
        );
        assert_eq!(
            mailbox.acknowledge(exhausted_publication, || None),
            CursorPositionAcknowledgement::Exhausted
        );
        assert!(mailbox.published.is_none());
        assert!(mailbox.current.is_none());

        assert_eq!(
            mailbox.offer(first, || None),
            CursorPositionOffer::Exhausted
        );
        assert!(mailbox.published.is_none());
        assert!(mailbox.current.is_none());

        let CursorPositionOffer::Published(_) = mailbox.offer(first, || Some(4)) else {
            panic!("cursor position was not published before re-arm exhaustion");
        };
        assert_eq!(
            mailbox.offer(latest, || Some(5)),
            CursorPositionOffer::Pending
        );
        assert_eq!(mailbox.rearm(|| None), CursorPositionRearm::Exhausted);
        assert!(mailbox.published.is_none());
        assert!(mailbox.current.is_none());
    }

    fn test_cursor_shape(id: &str, revision: u64, byte: u8) -> Arc<RemoteCursorShape> {
        Arc::new(RemoteCursorShape {
            id: id.to_owned(),
            revision,
            hotx: 0,
            hoty: 0,
            width: 1,
            height: 1,
            rgba: vec![byte; 4],
        })
    }

    #[test]
    fn r_s11gv_cursor_shape_mailbox_is_exact_latest_wins_and_replayable() {
        let first = test_cursor_shape("1", 1, 1);
        let superseded = test_cursor_shape("2", 2, 2);
        let latest = test_cursor_shape("3", 3, 3);
        let mut mailbox = CursorShapeMailbox::default();
        let CursorShapeOffer::Published(first_publication) = mailbox.offer(
            CursorShapeValue {
                state: CursorShapeState::Available(Arc::clone(&first)),
                include_data: true,
            },
            || Some(1),
        ) else {
            panic!("the first cursor shape was not published");
        };
        assert_eq!(
            mailbox.offer(
                CursorShapeValue {
                    state: CursorShapeState::Available(superseded),
                    include_data: true,
                },
                || Some(2),
            ),
            CursorShapeOffer::Pending
        );
        assert_eq!(
            mailbox.offer(
                CursorShapeValue {
                    state: CursorShapeState::Available(Arc::clone(&latest)),
                    include_data: false,
                },
                || Some(3),
            ),
            CursorShapeOffer::Pending
        );
        assert_eq!(
            mailbox.acknowledge("2", 1, first_publication.publication, || Some(2)),
            CursorShapeAcknowledgement::Ignored
        );
        assert_eq!(
            mailbox.acknowledge("1", 1, first_publication.publication + 1, || Some(2)),
            CursorShapeAcknowledgement::Ignored
        );
        let CursorShapeAcknowledgement::Promoted(latest_publication) =
            mailbox.acknowledge("1", 1, first_publication.publication, || Some(2))
        else {
            panic!("the latest cursor shape was not promoted");
        };
        assert_eq!(latest_publication.value.state.identity(), ("3", 3));
        assert!(!latest_publication.value.include_data);
        assert_eq!(
            mailbox.acknowledge("3", 3, latest_publication.publication, || Some(3)),
            CursorShapeAcknowledgement::Drained
        );
        assert!(mailbox.published.is_none());

        let CursorShapeRearm::Rearmed(replayed) = mailbox.rearm(|| Some(3)) else {
            panic!("the acknowledged cursor shape was not replayed");
        };
        assert_eq!(replayed.value.state.identity(), ("3", 3));
        assert!(replayed.value.include_data);
        assert_eq!(
            mailbox.acknowledge("3", 3, replayed.publication, || Some(4)),
            CursorShapeAcknowledgement::Drained
        );
        assert_eq!(
            mailbox.current.as_ref().map(|value| value.state.identity()),
            Some(("3", 3))
        );
    }

    #[test]
    fn r_s11gv_cursor_shape_mailbox_bounds_failure_unavailable_and_exhaustion() {
        let shape = test_cursor_shape("1", 1, 1);
        let mut mailbox = CursorShapeMailbox::default();
        let CursorShapeOffer::Published(first) = mailbox.offer(
            CursorShapeValue {
                state: CursorShapeState::Available(shape),
                include_data: true,
            },
            || Some(1),
        ) else {
            panic!("the cursor shape was not published");
        };
        mailbox.delivery_failed();
        assert!(mailbox.published.is_none());
        assert!(mailbox.current.is_some());
        assert_eq!(
            mailbox.acknowledge("1", 1, first.publication, || Some(2)),
            CursorShapeAcknowledgement::Ignored
        );
        assert_eq!(
            mailbox.offer(
                CursorShapeValue {
                    state: CursorShapeState::Unavailable("missing".to_owned()),
                    include_data: false,
                },
                || Some(2),
            ),
            CursorShapeOffer::Pending
        );
        let CursorShapeRearm::Rearmed(unavailable) = mailbox.rearm(|| Some(2)) else {
            panic!("the latest unavailable cursor state was not rearmed");
        };
        assert_eq!(unavailable.value.state.identity(), ("missing", 0));
        assert_eq!(
            mailbox.acknowledge("missing", 0, unavailable.publication, || None),
            CursorShapeAcknowledgement::Drained
        );
        assert_eq!(mailbox.rearm(|| None), CursorShapeRearm::Exhausted);
        assert!(mailbox.current.is_none());
    }

    #[test]
    fn r_s11gv_negative_id_ack_republishes_full_data_exactly_once() {
        let shape = test_cursor_shape("known", 7, 7);
        let mut mailbox = CursorShapeMailbox::default();
        let CursorShapeOffer::Published(id_only) = mailbox.offer(
            CursorShapeValue {
                state: CursorShapeState::Available(shape),
                include_data: false,
            },
            || Some(1),
        ) else {
            panic!("the ID-only cursor shape was not published");
        };
        mailbox.require_data_for(&id_only);
        let CursorShapeAcknowledgement::Promoted(full_data) =
            mailbox.acknowledge("known", 7, id_only.publication, || Some(2))
        else {
            panic!("the rejected ID-only shape was not repaired with full data");
        };
        assert!(full_data.value.include_data);
        assert_eq!(
            mailbox.acknowledge("known", 7, full_data.publication, || Some(3)),
            CursorShapeAcknowledgement::Drained
        );
    }

    #[test]
    fn r_s11gv_cursor_shape_cache_evicts_by_count_bytes_and_recency() {
        let mut cache = CursorShapeCache::default();
        for revision in 1..=CURSOR_SHAPE_CACHE_MAX_ENTRIES as u64 {
            let id = revision.to_string();
            assert!(cache.insert(test_cursor_shape(&id, revision, revision as u8)));
        }
        assert_eq!(cache.entries.len(), CURSOR_SHAPE_CACHE_MAX_ENTRIES);
        assert!(cache.get("1").is_some());
        assert!(cache.insert(test_cursor_shape("replacement", 65, 65)));
        assert!(cache.get("2").is_none());
        assert!(cache.get("1").is_some());
        assert!(cache.get("replacement").is_some());
        assert_eq!(cache.entries.len(), CURSOR_SHAPE_CACHE_MAX_ENTRIES);
        assert_eq!(cache.rgba_bytes, CURSOR_SHAPE_CACHE_MAX_ENTRIES * 4);

        cache.use_counter = u64::MAX;
        assert!(cache.get("1").is_none());
        assert!(cache.entries.is_empty());
        assert_eq!(cache.rgba_bytes, 0);
    }

    #[test]
    fn r_s11gv_cursor_shape_id_is_used_only_after_exact_decoded_knowledge() {
        let shape = test_cursor_shape("known", 7, 7);
        let id_reference = CursorShapeValue {
            state: CursorShapeState::Available(Arc::clone(&shape)),
            include_data: false,
        };
        let mut known = CursorShapeKnowledge::default();

        assert!(
            id_reference
                .clone()
                .bind_to_knowledge(&mut known)
                .include_data
        );
        assert!(known.insert(&shape));
        assert!(
            !id_reference
                .clone()
                .bind_to_knowledge(&mut known)
                .include_data
        );

        known.remove(&shape.id, Some(shape.revision + 1));
        assert!(
            !id_reference
                .clone()
                .bind_to_knowledge(&mut known)
                .include_data
        );
        known.remove(&shape.id, Some(shape.revision));
        assert!(id_reference.bind_to_knowledge(&mut known).include_data);
    }

    #[test]
    fn r_s11gv_cursor_shape_knowledge_is_metadata_only_and_bounded() {
        let mut known = CursorShapeKnowledge::default();
        for revision in 1..=CURSOR_SHAPE_CACHE_MAX_ENTRIES as u64 {
            let shape = RemoteCursorShape {
                id: revision.to_string(),
                revision,
                hotx: 0,
                hoty: 0,
                width: 1,
                height: 1,
                rgba: vec![revision as u8; 4],
            };
            assert!(known.insert(&shape));
        }
        assert_eq!(known.entries.len(), CURSOR_SHAPE_CACHE_MAX_ENTRIES);
        assert_eq!(known.rgba_bytes, CURSOR_SHAPE_CACHE_MAX_ENTRIES * 4);

        let first = RemoteCursorShape {
            id: "1".to_owned(),
            revision: 1,
            hotx: 0,
            hoty: 0,
            width: 1,
            height: 1,
            rgba: vec![1; 4],
        };
        assert!(known.contains(&first));

        let replacement = RemoteCursorShape {
            id: "replacement".to_owned(),
            revision: 65,
            hotx: 0,
            hoty: 0,
            width: 1,
            height: 1,
            rgba: vec![65; 4],
        };
        assert!(known.insert(&replacement));
        assert!(known.entries.contains_key("1"));
        assert!(!known.entries.contains_key("2"));
        assert!(known.contains(&replacement));
        assert_eq!(known.entries.len(), CURSOR_SHAPE_CACHE_MAX_ENTRIES);
        assert_eq!(known.rgba_bytes, CURSOR_SHAPE_CACHE_MAX_ENTRIES * 4);
    }

    #[test]
    fn r_s11gv_new_ui_handler_inherits_current_shape_and_position_for_replay() {
        let flutter = FlutterHandler::default();
        let shape = test_cursor_shape("current", 9, 9);
        let mut current = flutter.current_cursor.write().unwrap();
        current.shape = Some(CursorShapeValue {
            state: CursorShapeState::Available(Arc::clone(&shape)),
            include_data: false,
        });
        current.position = Some(CursorPositionValue { x: 31, y: 47 });

        let owner = SessionID::new_v4();
        let mut handler = FlutterHandler::session_handler_for_cursor_state(owner, &current);
        drop(current);
        assert_eq!(handler.client_owner_id, Some(owner));
        assert_eq!(
            handler
                .cursor_shape
                .current
                .as_ref()
                .map(|value| value.state.identity()),
            Some(("current", 9))
        );
        assert!(handler
            .cursor_shape
            .current
            .as_ref()
            .is_some_and(|value| !value.include_data));
        assert_eq!(
            handler.cursor_position.current,
            Some(CursorPositionValue { x: 31, y: 47 })
        );

        let CursorShapeRearm::Rearmed(replayed_shape) = handler.cursor_shape.rearm(|| Some(1))
        else {
            panic!("the inherited cursor shape was not replayable");
        };
        assert!(replayed_shape.value.include_data);
        let CursorPositionRearm::Rearmed(replayed_position) =
            handler.cursor_position.rearm(|| Some(2))
        else {
            panic!("the inherited cursor position was not replayable");
        };
        assert_eq!(
            replayed_position.position,
            CursorPositionValue { x: 31, y: 47 }
        );
    }

    #[test]
    fn r_s11ew_rgba_mailbox_keeps_published_frame_stable_and_promotes_only_latest() {
        let mut mailbox = RgbaData::default();
        let mut first = vec![1; 16];
        assert_eq!(
            mailbox.offer_swap(&mut first, TEST_RGBA_INFO, || Some(1)),
            RgbaOffer::Published(1)
        );
        assert_eq!(mailbox.data, vec![1; 16]);
        let published_ptr = mailbox.data.as_ptr();

        let mut second = vec![2; 16];
        assert_eq!(
            mailbox.offer_swap(&mut second, TEST_RGBA_INFO, || Some(2)),
            RgbaOffer::Pending
        );
        let mut latest = vec![3; 16];
        assert_eq!(
            mailbox.offer_swap(&mut latest, TEST_RGBA_INFO, || Some(3)),
            RgbaOffer::Pending
        );
        assert_eq!(mailbox.data.as_ptr(), published_ptr);
        assert_eq!(mailbox.data, vec![1; 16]);
        assert_eq!(mailbox.pending.as_deref(), Some(&[3; 16][..]));
        assert_eq!(mailbox.take_latest(2), None);
        assert_eq!(mailbox.take_latest(1), test_ui_frame(vec![3; 16]));
        assert_eq!(mailbox.data, vec![3; 16]);
        assert!(!mailbox.valid);
        assert_eq!(mailbox.publication, 0);
        assert!(mailbox.pending.is_none());
        assert!(mailbox.spare.is_empty());
        assert_eq!(mailbox.take_latest(1), None);

        let mut next = vec![4; 16];
        assert_eq!(
            mailbox.offer_swap(&mut next, TEST_RGBA_INFO, || Some(2)),
            RgbaOffer::Published(2)
        );
        assert_eq!(mailbox.take_latest(2), test_ui_frame(vec![4; 16]));
    }

    #[test]
    fn r_s11fr_rgba_rearm_replaces_the_token_and_promotes_only_the_latest_frame() {
        let mut mailbox = RgbaData::default();
        let mut first = vec![1; 16];
        assert_eq!(
            mailbox.offer_swap(&mut first, TEST_RGBA_INFO, || Some(1)),
            RgbaOffer::Published(1)
        );

        assert_eq!(mailbox.rearm(|| Some(2)), RgbaRearm::Rearmed(2));
        assert_eq!(mailbox.take_latest(1), None);

        let mut second = vec![2; 16];
        assert_eq!(
            mailbox.offer_swap(&mut second, TEST_RGBA_INFO, || Some(3)),
            RgbaOffer::Pending
        );
        let mut latest = vec![3; 16];
        assert_eq!(
            mailbox.offer_swap(&mut latest, TEST_RGBA_INFO, || Some(4)),
            RgbaOffer::Pending
        );
        assert_eq!(mailbox.rearm(|| Some(3)), RgbaRearm::Rearmed(3));
        assert_eq!(mailbox.data, vec![3; 16]);
        assert!(mailbox.pending.is_none());
        assert_eq!(mailbox.take_latest(2), None);
        assert_eq!(mailbox.take_latest(3), test_ui_frame(vec![3; 16]));
        assert!(!mailbox.valid);
    }

    #[test]
    fn r_s11fr_rgba_rearm_is_idle_without_a_publication_and_fails_closed_on_exhaustion() {
        let mut mailbox = RgbaData::default();
        let mut publication_requested = false;
        assert_eq!(
            mailbox.rearm(|| {
                publication_requested = true;
                Some(1)
            }),
            RgbaRearm::Idle
        );
        assert!(!publication_requested);

        let mut first = vec![1; 8];
        assert_eq!(
            mailbox.offer_swap(&mut first, TEST_RGBA_INFO, || Some(1)),
            RgbaOffer::Published(1)
        );
        let mut pending = vec![2; 8];
        assert_eq!(
            mailbox.offer_swap(&mut pending, TEST_RGBA_INFO, || Some(2)),
            RgbaOffer::Pending
        );
        assert_eq!(mailbox.rearm(|| None), RgbaRearm::Exhausted);
        assert!(!mailbox.valid);
        assert_eq!(mailbox.publication, 0);
        assert!(mailbox.pending.is_none());
        assert_eq!(mailbox.take_latest(1), None);
    }

    #[test]
    fn r_s11fr_failed_rgba_rearm_retires_the_exact_mailbox() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let mut frame = vec![1; 8];
        assert_eq!(
            handler
                .offer_rgba_to_sessions(&[session_id], 4, &mut frame, TEST_RGBA_INFO)
                .len(),
            1
        );

        assert!(handler
            .rearm_rgba_for_presentation_recovery(&session_id, 4, None)
            .is_err());
        assert!(!handler
            .display_rgbas
            .read()
            .unwrap()
            .contains_key(&(session_id, 4)));
    }

    #[test]
    fn r_s11iw_stream_replacement_rotates_rgba_and_rejects_predecessor_take() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let other_session_id = SessionID::new_v4();
        let mut first = vec![1; 8];
        let first_publication = handler
            .offer_rgba_to_sessions(&[session_id], 4, &mut first, TEST_RGBA_INFO)
            .first()
            .expect("the predecessor stream receives one publication")
            .1;
        let mut newest = vec![2; 8];
        assert!(handler
            .offer_rgba_to_sessions(&[session_id], 4, &mut newest, TEST_RGBA_INFO)
            .is_empty());
        let mut stable = vec![4; 8];
        let stable_publication = handler
            .offer_rgba_to_sessions(&[session_id], 9, &mut stable, TEST_RGBA_INFO)
            .first()
            .expect("the predecessor stream receives its second display publication")
            .1;
        let mut other = vec![3; 8];
        let other_publication = handler
            .offer_rgba_to_sessions(&[other_session_id], 7, &mut other, TEST_RGBA_INFO)
            .first()
            .expect("the unrelated stream receives one publication")
            .1;

        let mut replacement_publications = Vec::new();
        handler
            .rearm_rgba_for_stream_replacement(&session_id, |display, publication| {
                replacement_publications.push((display, publication));
                true
            })
            .expect("the replacement stream accepts its fresh publication");
        assert_eq!(replacement_publications.len(), 2);
        assert_eq!(
            replacement_publications
                .iter()
                .map(|(display, _)| *display)
                .collect::<Vec<_>>(),
            vec![4, 9]
        );
        let replacement_publication = replacement_publications[0].1;
        assert_eq!(replacement_publications[0].0, 4);
        assert!(replacement_publication > first_publication);
        let replacement_stable_publication = replacement_publications[1].1;
        assert!(replacement_stable_publication > stable_publication);
        assert_eq!(
            handler.take_latest_rgba(&session_id, 4, first_publication),
            None
        );
        assert_eq!(
            handler.take_latest_rgba(&other_session_id, 7, other_publication),
            test_ui_frame(vec![3; 8])
        );
        assert_eq!(
            handler.take_latest_rgba(&session_id, 4, replacement_publication),
            test_ui_frame(vec![2; 8])
        );
        assert_eq!(
            handler.take_latest_rgba(&session_id, 4, replacement_publication),
            None
        );
        assert_eq!(
            handler.take_latest_rgba(&session_id, 9, stable_publication),
            None
        );
        assert_eq!(
            handler.take_latest_rgba(&session_id, 9, replacement_stable_publication),
            test_ui_frame(vec![4; 8])
        );
    }

    #[test]
    fn r_s11iw_stream_replacement_refusal_retires_only_its_exact_rgba_session() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let other_session_id = SessionID::new_v4();
        let mut first = vec![1; 8];
        handler.offer_rgba_to_sessions(&[session_id], 4, &mut first, TEST_RGBA_INFO);
        let mut second = vec![3; 8];
        handler.offer_rgba_to_sessions(&[session_id], 9, &mut second, TEST_RGBA_INFO);
        let mut other = vec![2; 8];
        let other_publication = handler
            .offer_rgba_to_sessions(&[other_session_id], 7, &mut other, TEST_RGBA_INFO)
            .first()
            .expect("the unrelated stream receives one publication")
            .1;

        assert!(handler
            .rearm_rgba_for_stream_replacement(&session_id, |_, _| false)
            .is_err());
        assert!(!handler
            .display_rgbas
            .read()
            .unwrap()
            .contains_key(&(session_id, 4)));
        assert!(!handler
            .display_rgbas
            .read()
            .unwrap()
            .contains_key(&(session_id, 9)));
        assert_eq!(
            handler.take_latest_rgba(&other_session_id, 7, other_publication),
            test_ui_frame(vec![2; 8])
        );
    }

    #[test]
    fn r_s11ew_rgba_mailboxes_are_exact_per_ui_session_and_display() {
        let handler = FlutterHandler::default();
        let first = SessionID::new_v4();
        let second = SessionID::new_v4();
        let mut initial = vec![10; 8];
        let publications =
            handler.offer_rgba_to_sessions(&[first, second], 4, &mut initial, TEST_RGBA_INFO);
        assert_eq!(
            publications
                .iter()
                .map(|(session_id, _)| *session_id)
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        let first_publication = publications[0].1;
        let second_publication = publications[1].1;
        assert_eq!(
            handler.take_latest_rgba(&SessionID::new_v4(), 4, first_publication),
            None
        );

        let mut replacement = vec![20; 8];
        assert!(handler
            .offer_rgba_to_sessions(&[first, second], 4, &mut replacement, TEST_RGBA_INFO)
            .is_empty());
        assert_eq!(
            handler.take_latest_rgba(&first, 4, first_publication),
            test_ui_frame(vec![20; 8])
        );
        {
            let mailboxes = handler.display_rgbas.read().unwrap();
            let second_mailbox = mailboxes
                .get(&(second, 4))
                .expect("second exact RGBA mailbox");
            assert_eq!(second_mailbox.data, vec![10; 8]);
            assert_eq!(second_mailbox.pending.as_deref(), Some(&[20; 8][..]));
        }
        assert_eq!(
            handler.take_latest_rgba(&second, 4, second_publication),
            test_ui_frame(vec![20; 8])
        );

        handler.retire_rgba_session(&first);
        assert_eq!(handler.take_latest_rgba(&first, 4, first_publication), None);
        let mailboxes = handler.display_rgbas.read().unwrap();
        assert!(!mailboxes.contains_key(&(first, 4)));
        assert!(mailboxes.contains_key(&(second, 4)));
    }

    #[test]
    fn r_s11ew_rgba_without_a_live_consumer_retains_no_frame() {
        let handler = FlutterHandler::default();
        let mut incoming = vec![7; 8];
        assert!(handler
            .offer_rgba_to_sessions(&[], 0, &mut incoming, TEST_RGBA_INFO)
            .is_empty());
        assert_eq!(incoming, vec![7; 8]);
        assert!(handler.display_rgbas.read().unwrap().is_empty());
    }

    #[test]
    fn r_s11ew_display_switch_retires_only_obsolete_exact_mailboxes() {
        let handler = FlutterHandler::default();
        let current = SessionID::new_v4();
        let other = SessionID::new_v4();
        let mut frame = vec![1; 4];
        handler.offer_rgba_to_sessions(&[current], 0, &mut frame, TEST_RGBA_INFO);
        let mut frame = vec![2; 4];
        handler.offer_rgba_to_sessions(&[current], 1, &mut frame, TEST_RGBA_INFO);
        let mut frame = vec![3; 4];
        handler.offer_rgba_to_sessions(&[other], 0, &mut frame, TEST_RGBA_INFO);

        handler.retire_rgba_displays_except(&current, &[1]);
        let mailboxes = handler.display_rgbas.read().unwrap();
        assert!(!mailboxes.contains_key(&(current, 0)));
        assert!(mailboxes.contains_key(&(current, 1)));
        assert!(mailboxes.contains_key(&(other, 0)));
        drop(mailboxes);

        // Textures show both displays, so the image of this one is of no use any more.
        handler.retire_rgba_displays_except(&current, &[0, 1]);
        let mailboxes = handler.display_rgbas.read().unwrap();
        assert!(mailboxes.keys().eq([&(other, 0)]));
    }

    #[test]
    fn r_s11ex_retired_desktop_ui_owner_cannot_replace_or_clear_texture() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let old_owner = SessionID::new_v4();
        let replacement_owner = SessionID::new_v4();
        {
            let mut handlers = handler.session_handlers.write().unwrap();
            handlers.insert(
                session_id,
                SessionHandler {
                    client_owner_id: Some(old_owner),
                    displays: vec![0],
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &old_owner, 0, 41, true, || Ok(())),
            Some(true)
        );

        // Tab-to-window transfer reuses the connection UUID but replaces the
        // exact UI owner and its renderer.
        {
            let mut handlers = handler.session_handlers.write().unwrap();
            handlers.insert(
                session_id,
                SessionHandler {
                    client_owner_id: Some(replacement_owner),
                    displays: vec![0],
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            handler.update_pixelbuffer_texture(
                &session_id, &replacement_owner, 0, 84, true, || Ok(())
            ),
            Some(true)
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &old_owner, 0, 99, true, || {
                panic!("stale owner requested a frame")
            }),
            Some(false),
            "a late old create must not replace the new texture"
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &old_owner, 0, 41, false, || {
                panic!("teardown requested a frame")
            }),
            Some(false),
            "a late old teardown must not clear the new texture"
        );

        let handlers = handler.session_handlers.read().unwrap();
        let current = handlers.get(&session_id).unwrap();
        let displays = current.renderer.map_display_sessions.read().unwrap();
        assert_eq!(displays.get(&0).unwrap().texture_rgba_ptr, 84);
    }

    #[test]
    fn r_s11iv_pixelbuffer_publication_is_display_and_pointer_exact() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let owner = SessionID::new_v4();
        handler.session_handlers.write().unwrap().insert(
            session_id,
            SessionHandler {
                client_owner_id: Some(owner),
                displays: vec![4],
                ..Default::default()
            },
        );

        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 5, 41, true, || {
                panic!("unowned display requested a frame")
            }),
            Some(false),
            "publication cannot create presentation state for an unowned display"
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 4, 41, true, || Ok(())),
            Some(true)
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 4, 84, true, || {
                panic!("replacement pointer requested a frame")
            }),
            Some(false),
            "a live exact pointer cannot be replaced"
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 4, 84, false, || {
                panic!("teardown requested a frame")
            }),
            Some(false),
            "a stale pointer cannot unpublish the current texture"
        );
        {
            let handlers = handler.session_handlers.read().unwrap();
            let renderer = handlers.get(&session_id).unwrap();
            let displays = renderer.renderer.map_display_sessions.read().unwrap();
            assert_eq!(displays.get(&4).unwrap().texture_rgba_ptr, 41);
        }
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 4, 41, false, || {
                panic!("teardown requested a frame")
            }),
            Some(true)
        );
        assert_eq!(
            handler.update_pixelbuffer_texture(&session_id, &owner, 4, 41, false, || {
                panic!("teardown requested a frame")
            }),
            Some(false),
            "exact unpublication is single-use"
        );
    }

    #[test]
    fn pixelbuffer_publication_admits_a_fresh_frame_before_exposing_the_pointer() {
        let mut renderer = VideoRenderer::default();
        renderer.set_size(0, 640, 360);
        let (sender, receiver) = viewer_video_refresh_channel();
        assert!(renderer.update_pixelbuffer_texture(0, 41, true, || {
            assert!(renderer.map_display_sessions.try_write().is_err());
            sender.request(ViewerVideoRefreshRequest::Display(0)).unwrap();
            Ok(())
        }));
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(0))
        );
        {
            let displays = renderer.map_display_sessions.read().unwrap();
            let display = displays.get(&0).unwrap();
            assert_eq!(display.texture_rgba_ptr, 41);
            assert_eq!(display.size, (640, 360));
            assert!(!display.render_notified);
        }
        assert!(renderer.update_pixelbuffer_texture(0, 41, true, || {
            panic!("duplicate registration requested a frame")
        }));
        assert_eq!(receiver.try_recv(), None);
        assert!(renderer.update_pixelbuffer_texture(0, 41, false, || {
            panic!("teardown requested a frame")
        }));
        assert!(renderer.map_display_sessions.read().unwrap().is_empty());
    }

    #[test]
    fn pixelbuffer_publication_in_a_closed_round_is_kept_for_the_next_round() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();
        let session_id = SessionID::new_v4();
        let owner = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            session_id,
            owner,
            "texture-camera",
            ConnType::VIEW_CAMERA,
        );
        {
            let mut lc = session.lc.write().unwrap();
            let mut peer_info = PeerInfo::new();
            peer_info.displays = vec![DisplayInfo::new()];
            lc.peer_info = Some(peer_info);
            lc.version = hbb_common::get_version_number("1.4.7");
        }
        session
            .session_handlers
            .write()
            .unwrap()
            .get_mut(&session_id)
            .unwrap()
            .displays = vec![0];
        let (sender, receiver) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(sender);
        assert!(session_register_pixelbuffer_texture(
            session_id, owner, 0, 41, true
        ));
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(0))
        );
        assert!(session_register_pixelbuffer_texture(
            session_id, owner, 0, 41, false
        ));
        drop(receiver);
        for size in [None, Some((640, 360))] {
            if let Some((width, height)) = size {
                assert_eq!(
                    session.ui_handler.set_exact_owned_display_size(
                        &session_id,
                        &owner,
                        0,
                        width,
                        height,
                        || {}
                    ),
                    Some(true)
                );
            }
            // Nothing registers this texture again after a reconnect.
            assert!(session_register_pixelbuffer_texture(
                session_id, owner, 0, 84, true
            ));
            {
                let handlers = session.session_handlers.read().unwrap();
                let renderer = &handlers.get(&session_id).unwrap().renderer;
                let displays = renderer.map_display_sessions.read().unwrap();
                let display = displays.get(&0).unwrap();
                assert_eq!(display.texture_rgba_ptr, 84);
                assert_eq!(display.size, size.unwrap_or_default());
                // The next round's first frame is announced.
                assert!(!display.render_notified);
            }
            assert!(session_register_pixelbuffer_texture(
                session_id, owner, 0, 84, false
            ));
        }

        sessions::clear_for_test();
    }

    #[test]
    fn rgba_take_returns_the_newest_pixels_with_their_own_description() {
        let mut mailbox = RgbaData::default();
        assert_eq!(
            mailbox.offer_swap(&mut vec![1; 8], rgba_info(2, 1, 0), || Some(1)),
            RgbaOffer::Published(1)
        );
        // The display changed size, and a frame was requested, while the first one was untaken.
        assert_eq!(
            mailbox.offer_copy(&[2; 4], rgba_info(1, 1, 7), || panic!(
                "an untaken frame was announced twice"
            )),
            RgbaOffer::Pending
        );
        assert_eq!(
            mailbox.take_latest(1),
            Some(vec![
                1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2, 2
            ])
        );

        let info = rgba_info(1, 2, 8);
        assert_eq!(
            mailbox.offer_copy(&[3; 8], info, || Some(2)),
            RgbaOffer::Published(2)
        );
        assert_eq!(mailbox.rearm(|| Some(3)), RgbaRearm::Rearmed(3));
        assert_eq!(mailbox.take_latest(3), Some(ui_rgba_frame(&[3; 8], info)));
    }

    #[test]
    fn the_renderer_follows_the_admitted_selection_in_both_directions() {
        for (displays, use_texture_render, textures) in [
            (vec![0], false, false),
            (vec![0, 1], false, true),
            (vec![0], false, false),
            (vec![0], true, true),
            (vec![0, 1], true, true),
        ] {
            let handler = SessionHandler {
                displays,
                ..Default::default()
            };
            assert_eq!(handler.presents_textures(use_texture_render), textures);
        }
    }

    #[test]
    fn a_connection_round_or_renderer_change_retires_every_predecessor_frame() {
        let handler = FlutterHandler::default();
        let session_id = SessionID::new_v4();
        let mut renderer = VideoRenderer::default();
        renderer.set_size(4, 640, 480);
        renderer
            .map_display_sessions
            .write()
            .unwrap()
            .get_mut(&4)
            .unwrap()
            .render_notified = true;
        handler.session_handlers.write().unwrap().insert(
            session_id,
            SessionHandler {
                displays: vec![4],
                renderer: renderer.clone(),
                ..Default::default()
            },
        );
        let notified = || {
            renderer
                .map_display_sessions
                .read()
                .unwrap()
                .get(&4)
                .unwrap()
                .render_notified
        };

        let old_publication =
            handler.offer_rgba_to_sessions(&[session_id], 4, &mut vec![1; 16], TEST_RGBA_INFO)[0].1;
        handler.set_peer_info(&PeerInfo::new());
        assert_eq!(
            handler.take_latest_rgba(&session_id, 4, old_publication),
            None
        );
        assert!(
            !notified(),
            "the new round's first texture frame must be announced"
        );

        // The successor's first frame is announced even though the predecessor's was never taken.
        let publication =
            handler.offer_rgba_to_sessions(&[session_id], 4, &mut vec![2; 16], TEST_RGBA_INFO)[0].1;
        assert!(publication > old_publication);
        renderer
            .map_display_sessions
            .write()
            .unwrap()
            .get_mut(&4)
            .unwrap()
            .render_notified = true;
        handler.change_renderer("");
        assert_eq!(handler.take_latest_rgba(&session_id, 4, publication), None);
        assert!(!notified());
    }

    #[test]
    fn a_changed_renderer_size_requests_exactly_one_frame() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();
        let session_id = SessionID::new_v4();
        let owner = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            session_id,
            owner,
            "resized-host",
            ConnType::DEFAULT_CONN,
        );
        {
            let mut peer_info = PeerInfo::new();
            peer_info.displays = vec![DisplayInfo::new()];
            let mut lc = session.lc.write().unwrap();
            lc.version = hbb_common::get_version_number("1.4.7");
            lc.peer_info = Some(peer_info);
        }
        session
            .session_handlers
            .write()
            .unwrap()
            .get_mut(&session_id)
            .unwrap()
            .displays = vec![0];
        let (sender, receiver) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(sender);

        session_set_size(session_id, owner, 0, 640, 480).expect("first registration");
        session_set_size(session_id, owner, 0, 640, 480).expect("unchanged registration");
        assert_eq!(receiver.try_recv(), None);

        session_set_size(session_id, owner, 0, 800, 600).expect("changed registration");
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(0))
        );
        assert_eq!(receiver.try_recv(), None);

        // A closed network round cannot fail the topology change that registered the size.
        drop(receiver);
        session_set_size(session_id, owner, 0, 1024, 768).expect("registration after close");
        sessions::clear_for_test();
    }

    #[test]
    fn r_s11ew_rgba_publication_exhaustion_fails_closed() {
        let mut mailbox = RgbaData::default();
        let mut frame = vec![1; 4];
        assert_eq!(
            mailbox.offer_swap(&mut frame, TEST_RGBA_INFO, || None),
            RgbaOffer::Exhausted
        );
        assert!(!mailbox.valid);
        assert!(mailbox.data.is_empty());

        assert_eq!(
            mailbox.offer_swap(&mut frame, TEST_RGBA_INFO, || Some(1)),
            RgbaOffer::Published(1)
        );
        let mut pending = vec![2; 4];
        assert_eq!(
            mailbox.offer_swap(&mut pending, TEST_RGBA_INFO, || Some(2)),
            RgbaOffer::Pending
        );
        assert_eq!(mailbox.take_latest(1), test_ui_frame(vec![2; 4]));
        assert!(!mailbox.valid);
        assert_eq!(mailbox.publication, 0);
        assert!(mailbox.pending.is_none());

        let handler = FlutterHandler::default();
        handler
            .rgba_publication_counter
            .store(i64::MAX as u64, Ordering::Relaxed);
        let first = SessionID::new_v4();
        let second = SessionID::new_v4();
        let mut frame = vec![3; 4];
        assert!(handler
            .offer_rgba_to_sessions(&[first, second], 7, &mut frame, TEST_RGBA_INFO)
            .is_empty());
        assert_eq!(frame, vec![3; 4]);
        assert!(handler.display_rgbas.read().unwrap().is_empty());
    }

    #[test]
    fn r_s11e149_screenshot_data_is_owned_by_the_exact_ui_session() {
        let handler = FlutterHandler::default();
        let first = SessionID::new_v4();
        let second = SessionID::new_v4();
        {
            let mut handlers = handler.session_handlers.write().unwrap();
            handlers.insert(first, SessionHandler::default());
            handlers.insert(second, SessionHandler::default());
        }

        let first_data = bytes::Bytes::from_static(b"first-session-screenshot");
        handler.handle_screenshot_resp(
            first.to_string(),
            "first-request".to_owned(),
            Some(first_data.clone()),
            String::new(),
        );
        assert!(
            handler.take_screenshot(&second, "first-request").is_none(),
            "another live UI session must not consume the first session's screenshot"
        );
        assert!(
            handler.take_screenshot(&first, "wrong-request").is_none(),
            "a stale callback must not consume the exact session's replacement screenshot"
        );
        assert_eq!(
            handler.take_screenshot(&first, "first-request"),
            Some(first_data)
        );
        assert!(
            handler.take_screenshot(&first, "first-request").is_none(),
            "the exact session may consume an admitted screenshot only once"
        );

        handler.handle_screenshot_resp(
            first.to_string(),
            "stale-request".to_owned(),
            Some(bytes::Bytes::from_static(b"stale-screenshot")),
            String::new(),
        );
        assert!(handler.begin_screenshot_request(&first));
        assert!(
            handler.take_screenshot(&first, "stale-request").is_none(),
            "a new exact-session request must retire its previous screenshot"
        );

        handler.handle_screenshot_resp(
            first.to_string(),
            "retired-request".to_owned(),
            Some(bytes::Bytes::from_static(b"retired-screenshot")),
            String::new(),
        );
        handler.session_handlers.write().unwrap().remove(&first);
        assert!(
            handler.take_screenshot(&first, "retired-request").is_none(),
            "removing the exact UI session must destroy its screenshot authority"
        );
    }

    #[test]
    fn new_mobile_owner_closes_stale_peer_before_reusing_it() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let stale_session_id = SessionID::new_v4();
        let stale_owner_id = SessionID::new_v4();
        let stale = sessions::insert_test_session_for_owner(
            stale_session_id,
            stale_owner_id,
            "host-a",
            ConnType::DEFAULT_CONN,
        );
        let replacement_owner_id = SessionID::new_v4();
        let replacement_session_id = SessionID::new_v4();
        assert_eq!(
            close_previous_mobile_client_sessions(&replacement_owner_id, &replacement_session_id),
            (1, 1)
        );
        assert!(!sessions::contains_peer("host-a", ConnType::DEFAULT_CONN));
        assert!(stale.close_requested.load(Ordering::Acquire));
        sessions::clear_for_test();
    }

    #[test]
    fn mobile_cleanup_preserves_only_the_exact_current_connection() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let current_owner = SessionID::new_v4();
        let current_session = SessionID::new_v4();
        let current = sessions::insert_test_session_for_owner(
            current_session,
            current_owner,
            "host-a",
            ConnType::DEFAULT_CONN,
        );
        let stale_files = sessions::insert_test_session_for_owner(
            SessionID::new_v4(),
            current_owner,
            "host-b",
            ConnType::FILE_TRANSFER,
        );
        let stale_control = sessions::insert_test_session_for_owner(
            SessionID::new_v4(),
            SessionID::new_v4(),
            "host-c",
            ConnType::DEFAULT_CONN,
        );

        assert_eq!(
            close_previous_mobile_client_sessions(&current_owner, &current_session),
            (2, 2)
        );
        assert!(sessions::contains_peer("host-a", ConnType::DEFAULT_CONN));
        assert!(!sessions::contains_peer("host-b", ConnType::FILE_TRANSFER));
        assert!(!sessions::contains_peer("host-c", ConnType::DEFAULT_CONN));
        assert!(!current.close_requested.load(Ordering::Acquire));
        assert!(stale_files.close_requested.load(Ordering::Acquire));
        assert!(stale_control.close_requested.load(Ordering::Acquire));
        assert_eq!(close_sessions_owned_by(&current_owner), (1, 1));
        sessions::clear_for_test();
    }

    #[test]
    fn stale_mobile_session_close_cannot_select_replacement_from_same_owner() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let client_owner_id = SessionID::new_v4();
        let stale_session_id = SessionID::new_v4();
        let replacement_session_id = SessionID::new_v4();
        let stale = sessions::insert_test_session_for_owner(
            stale_session_id,
            client_owner_id,
            "same-host",
            ConnType::DEFAULT_CONN,
        );

        assert_eq!(
            close_previous_mobile_client_sessions(&client_owner_id, &replacement_session_id),
            (1, 1)
        );
        assert!(stale.close_requested.load(Ordering::Acquire));

        let replacement = sessions::insert_test_session_for_owner(
            replacement_session_id,
            client_owner_id,
            "same-host",
            ConnType::DEFAULT_CONN,
        );
        assert!(
            sessions::remove_session_by_exact_ui_owner(&stale_session_id, &client_owner_id,)
                .is_none()
        );
        assert!(sessions::contains_peer("same-host", ConnType::DEFAULT_CONN));
        assert!(!replacement.close_requested.load(Ordering::Acquire));
        assert!(sessions::session_has_client_owner(
            &replacement_session_id,
            &client_owner_id
        ));

        sessions::clear_for_test();
    }

    #[test]
    fn r_s11hu_registry_admission_returns_the_installed_peer_and_refuses_duplicate_identity() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let first_session_id = SessionID::new_v4();
        let first_owner_id = SessionID::new_v4();
        let first_candidate = initialized_test_session("registry-host", ConnType::DEFAULT_CONN);
        let installed = sessions::insert_session(
            first_session_id,
            first_owner_id,
            ConnType::DEFAULT_CONN,
            first_candidate.clone(),
        )
        .expect("first UI session admission");
        assert!(Arc::ptr_eq(&installed, &first_candidate));

        let second_session_id = SessionID::new_v4();
        let second_owner_id = SessionID::new_v4();
        let unused_candidate = initialized_test_session("registry-host", ConnType::DEFAULT_CONN);
        let reused = sessions::insert_session(
            second_session_id,
            second_owner_id,
            ConnType::DEFAULT_CONN,
            unused_candidate.clone(),
        )
        .expect("same-peer UI session admission");
        assert!(Arc::ptr_eq(&reused, &installed));
        assert!(!Arc::ptr_eq(&reused, &unused_candidate));

        let duplicate_candidate =
            initialized_test_session("different-registry-host", ConnType::FILE_TRANSFER);
        assert!(sessions::insert_session(
            first_session_id,
            SessionID::new_v4(),
            ConnType::FILE_TRANSFER,
            duplicate_candidate,
        )
        .is_err());
        assert!(!sessions::contains_peer(
            "different-registry-host",
            ConnType::FILE_TRANSFER,
        ));
        assert!(sessions::session_has_client_owner(
            &first_session_id,
            &first_owner_id,
        ));
        assert!(sessions::session_has_client_owner(
            &second_session_id,
            &second_owner_id,
        ));

        sessions::clear_for_test();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11hu_registry_retirement_requires_exact_owner_and_removes_last_peer_atomically() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let first_session_id = SessionID::new_v4();
        let first_owner_id = SessionID::new_v4();
        let peer = initialized_test_session("retirement-host", ConnType::DEFAULT_CONN);
        let installed = sessions::insert_session(
            first_session_id,
            first_owner_id,
            ConnType::DEFAULT_CONN,
            peer,
        )
        .expect("first UI session admission");
        let second_session_id = SessionID::new_v4();
        let second_owner_id = SessionID::new_v4();
        sessions::insert_session(
            second_session_id,
            second_owner_id,
            ConnType::DEFAULT_CONN,
            initialized_test_session("retirement-host", ConnType::DEFAULT_CONN),
        )
        .expect("second UI session admission");
        {
            let mut handlers = installed.session_handlers.write().unwrap();
            handlers.get_mut(&first_session_id).unwrap().displays = vec![0];
            handlers.get_mut(&second_session_id).unwrap().displays = vec![1];
        }
        let (sender, mut receiver) = viewer_command_channel();
        *installed.sender.write().unwrap() = Some(sender);

        assert!(sessions::remove_session_by_exact_ui_owner(
            &first_session_id,
            &SessionID::new_v4(),
        )
        .is_none());
        assert!(sessions::session_has_client_owner(
            &first_session_id,
            &first_owner_id,
        ));

        assert!(
            sessions::remove_session_by_exact_ui_owner(&first_session_id, &first_owner_id,)
                .is_none()
        );
        assert!(!sessions::session_has_client_owner(
            &first_session_id,
            &first_owner_id,
        ));
        assert!(sessions::contains_peer(
            "retirement-host",
            ConnType::DEFAULT_CONN,
        ));
        let command = receiver
            .recv()
            .await
            .expect("the admitted capture shrink remains owned by its round")
            .expect("the viewer command round remains healthy");
        let Data::DisplaySelection(command) = command else {
            panic!("non-last retirement must publish one typed capture shrink");
        };
        let (switch_display, capture_set, refresh) = command.into_parts();
        assert!(switch_display.is_none());
        assert_eq!(&*capture_set, &[1]);
        assert!(refresh.is_none());

        let retired =
            sessions::remove_session_by_exact_ui_owner(&second_session_id, &second_owner_id)
                .expect("last exact UI owner retires the peer");
        assert!(Arc::ptr_eq(&retired, &installed));
        assert!(!sessions::contains_peer(
            "retirement-host",
            ConnType::DEFAULT_CONN,
        ));
        retired.close_and_join();

        sessions::clear_for_test();
    }

    #[test]
    fn r_s11hu_exact_retirement_evicts_the_peer_when_capture_shrink_cannot_be_admitted() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let first_session_id = SessionID::new_v4();
        let first_owner_id = SessionID::new_v4();
        let peer = initialized_test_session("terminal-retirement-host", ConnType::DEFAULT_CONN);
        let installed = sessions::insert_session(
            first_session_id,
            first_owner_id,
            ConnType::DEFAULT_CONN,
            peer,
        )
        .expect("first UI session admission");
        let second_session_id = SessionID::new_v4();
        let second_owner_id = SessionID::new_v4();
        sessions::insert_session(
            second_session_id,
            second_owner_id,
            ConnType::DEFAULT_CONN,
            initialized_test_session("terminal-retirement-host", ConnType::DEFAULT_CONN),
        )
        .expect("second UI session admission");
        {
            let mut handlers = installed.session_handlers.write().unwrap();
            handlers.get_mut(&first_session_id).unwrap().displays = vec![0];
            handlers.get_mut(&second_session_id).unwrap().displays = vec![1];
        }
        let (sender, receiver) = viewer_command_channel();
        drop(receiver);
        *installed.sender.write().unwrap() = Some(sender);

        let retired =
            sessions::remove_session_by_exact_ui_owner(&first_session_id, &first_owner_id)
                .expect("capture-shrink refusal retires the exact terminal peer");
        assert!(Arc::ptr_eq(&retired, &installed));
        assert!(!sessions::contains_peer(
            "terminal-retirement-host",
            ConnType::DEFAULT_CONN,
        ));
        assert!(retired.session_handlers.read().unwrap().is_empty());
        retired.close_and_join();

        sessions::clear_for_test();
    }

    #[test]
    fn r_s11hu_bulk_owner_retirement_evicts_the_peer_when_capture_shrink_is_terminal() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let first_session_id = SessionID::new_v4();
        let first_owner_id = SessionID::new_v4();
        let peer = initialized_test_session("bulk-retirement-host", ConnType::DEFAULT_CONN);
        let installed = sessions::insert_session(
            first_session_id,
            first_owner_id,
            ConnType::DEFAULT_CONN,
            peer,
        )
        .expect("first UI session admission");
        let second_session_id = SessionID::new_v4();
        let second_owner_id = SessionID::new_v4();
        sessions::insert_session(
            second_session_id,
            second_owner_id,
            ConnType::DEFAULT_CONN,
            initialized_test_session("bulk-retirement-host", ConnType::DEFAULT_CONN),
        )
        .expect("second UI session admission");
        {
            let mut handlers = installed.session_handlers.write().unwrap();
            handlers.get_mut(&first_session_id).unwrap().displays = vec![0];
            handlers.get_mut(&second_session_id).unwrap().displays = vec![1];
        }
        let (sender, receiver) = viewer_command_channel();
        drop(receiver);
        *installed.sender.write().unwrap() = Some(sender);

        assert_eq!(close_sessions_owned_by(&first_owner_id), (1, 2));
        assert!(!sessions::contains_peer(
            "bulk-retirement-host",
            ConnType::DEFAULT_CONN,
        ));
        assert!(installed.session_handlers.read().unwrap().is_empty());

        sessions::clear_for_test();
    }

    #[test]
    fn android_lifecycle_retirement_is_nonblocking_and_replacement_waits_for_exact_drain() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let generation = begin_android_client_owner().unwrap();
        let owner = SessionID::new_v4();
        assert!(bind_android_client_owner(generation, owner));
        let session_id = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            session_id,
            owner,
            "host-control",
            ConnType::DEFAULT_CONN,
        );
        let close_requested = session.close_requested.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let finished_by_worker = finished.clone();
        let (worker_reached_close_tx, worker_reached_close_rx) = mpsc::channel();
        let (release_worker_tx, release_worker_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            while !close_requested.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_reached_close_tx.send(()).unwrap();
            release_worker_rx.recv().unwrap();
            finished_by_worker.store(true, Ordering::Release);
        });
        *session.thread.lock().unwrap() = Some(worker);

        let (transition_done_tx, transition_done_rx) = mpsc::channel();
        let transition = std::thread::spawn(move || {
            transition_done_tx
                .send(begin_android_client_owner())
                .unwrap();
        });
        let replacement_generation = transition_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("Activity owner transition blocked on predecessor finality")
            .expect("replacement Activity owner generation");
        worker_reached_close_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("exact drain did not close the predecessor worker");
        transition.join().unwrap();
        assert!(!finished.load(Ordering::Acquire));

        let replacement_owner = SessionID::new_v4();
        assert!(bind_android_client_owner(
            replacement_generation,
            replacement_owner
        ));
        let (wait_started_tx, wait_started_rx) = mpsc::channel();
        let (wait_done_tx, wait_done_rx) = mpsc::channel();
        let wait = std::thread::spawn(move || {
            wait_started_tx.send(()).unwrap();
            wait_done_tx
                .send(wait_for_android_client_owner_drain(&replacement_owner))
                .unwrap();
        });
        wait_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("replacement drain waiter did not start");
        assert!(
            wait_done_rx
                .recv_timeout(Duration::from_millis(100))
                .is_err(),
            "replacement admission crossed an incomplete predecessor drain"
        );

        release_worker_tx.send(()).unwrap();
        wait_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("replacement drain barrier did not complete")
            .expect("replacement owner changed while predecessor drained");
        wait.join().unwrap();
        assert!(finished.load(Ordering::Acquire));
        assert!(session.thread.lock().unwrap().is_none());
        assert_eq!(
            retire_android_client_owner(replacement_generation, &replacement_owner),
            (0, 0)
        );
        sessions::clear_for_test();
    }

    #[test]
    fn android_lifecycle_transition_does_not_wait_for_mobile_replacement_drain() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let generation = begin_android_client_owner().unwrap();
        let owner = SessionID::new_v4();
        assert!(bind_android_client_owner(generation, owner));
        let predecessor_session_id = SessionID::new_v4();
        let session = sessions::insert_test_session_for_owner(
            predecessor_session_id,
            owner,
            "host-control",
            ConnType::DEFAULT_CONN,
        );
        let close_requested = session.close_requested.clone();
        let (worker_reached_close_tx, worker_reached_close_rx) = mpsc::channel();
        let (release_worker_tx, release_worker_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            while !close_requested.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_reached_close_tx.send(()).unwrap();
            release_worker_rx.recv().unwrap();
        });
        *session.thread.lock().unwrap() = Some(worker);

        let replacement_session_id = SessionID::new_v4();
        let predecessor_drain =
            take_previous_android_mobile_client_sessions(&owner, &replacement_session_id)
                .expect("active Android owner");
        let cleanup = std::thread::spawn(move || close_client_owner_drain(predecessor_drain));
        worker_reached_close_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("mobile replacement drain did not close its predecessor worker");

        let (transition_done_tx, transition_done_rx) = mpsc::channel();
        let transition = std::thread::spawn(move || {
            transition_done_tx
                .send(begin_android_client_owner())
                .unwrap();
        });
        transition_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("Activity owner transition waited on mobile replacement finality")
            .expect("replacement Activity owner generation");
        transition.join().unwrap();

        release_worker_tx.send(()).unwrap();
        assert_eq!(cleanup.join().unwrap(), (1, 1));
        sessions::clear_for_test();
    }

    #[test]
    fn failed_session_start_rolls_back_and_joins_only_the_exact_session() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let owner = SessionID::new_v4();
        let failed_session_id = SessionID::new_v4();
        let replacement_session_id = SessionID::new_v4();
        let failed = sessions::insert_test_session_for_owner(
            failed_session_id,
            owner,
            "host-failed",
            ConnType::DEFAULT_CONN,
        );
        let replacement = sessions::insert_test_session_for_owner(
            replacement_session_id,
            owner,
            "host-replacement",
            ConnType::FILE_TRANSFER,
        );
        let close_requested = failed.close_requested.clone();
        rollback_failed_session_start(&failed_session_id, &SessionID::new_v4());
        assert!(sessions::contains_peer(
            "host-failed",
            ConnType::DEFAULT_CONN
        ));
        assert!(!close_requested.load(Ordering::Acquire));
        let (worker_reached_close_tx, worker_reached_close_rx) = mpsc::channel();
        let (release_worker_tx, release_worker_rx) = mpsc::channel();
        *failed.thread.lock().unwrap() = Some(std::thread::spawn(move || {
            while !close_requested.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_reached_close_tx.send(()).unwrap();
            release_worker_rx.recv().unwrap();
        }));

        let (rollback_done_tx, rollback_done_rx) = mpsc::channel();
        let rollback = std::thread::spawn(move || {
            rollback_failed_session_start(&failed_session_id, &owner);
            rollback_done_tx.send(()).unwrap();
        });
        worker_reached_close_rx.recv().unwrap();
        assert!(
            rollback_done_rx.try_recv().is_err(),
            "failed-start rollback returned before the exact worker joined"
        );
        assert!(!replacement.close_requested.load(Ordering::Acquire));

        release_worker_tx.send(()).unwrap();
        rollback_done_rx.recv().unwrap();
        rollback.join().unwrap();
        assert!(!sessions::contains_peer(
            "host-failed",
            ConnType::DEFAULT_CONN
        ));
        assert!(sessions::contains_peer(
            "host-replacement",
            ConnType::FILE_TRANSFER
        ));
        assert!(!replacement.close_requested.load(Ordering::Acquire));
        sessions::clear_for_test();
    }

    #[test]
    fn delayed_android_owner_callbacks_cannot_retire_or_close_the_replacement_owner() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let mut owners = AndroidClientOwnerState::default();
        let old_session_id = SessionID::new_v4();
        let new_session_id = SessionID::new_v4();
        let (old_generation, previous) = owners.begin(0).unwrap();
        assert!(previous.is_none());
        assert!(owners.bind(old_generation, old_session_id));
        assert!(owners.allows(&old_session_id));

        let old_control = sessions::insert_test_session(
            old_session_id,
            "host-old-control",
            ConnType::DEFAULT_CONN,
        );
        let old_files = sessions::insert_test_session(
            old_session_id,
            "host-old-files",
            ConnType::FILE_TRANSFER,
        );
        let (new_generation, previous) = owners.begin(0).unwrap();
        assert_eq!(previous, Some(old_session_id));
        assert_eq!(close_sessions_owned_by(&previous.unwrap()), (2, 2));
        assert!(old_control.close_requested.load(Ordering::Acquire));
        assert!(old_files.close_requested.load(Ordering::Acquire));
        assert!(!owners.allows(&old_session_id));
        assert!(!owners.bind(old_generation, old_session_id));
        assert!(owners.bind(new_generation, new_session_id));

        let new_control = sessions::insert_test_session(
            new_session_id,
            "host-new-control",
            ConnType::DEFAULT_CONN,
        );
        assert!(!owners.retire(old_generation, &old_session_id));
        assert!(owners.allows(&new_session_id));
        assert!(!new_control.close_requested.load(Ordering::Acquire));
        assert!(sessions::contains_peer(
            "host-new-control",
            ConnType::DEFAULT_CONN
        ));
        assert!(owners.allows(&new_session_id));
        assert_eq!(close_sessions_owned_by(&old_session_id), (0, 0));

        assert!(owners.retire(new_generation, &new_session_id));
        assert_eq!(close_sessions_owned_by(&new_session_id), (1, 1));
        assert!(new_control.close_requested.load(Ordering::Acquire));
        sessions::clear_for_test();
    }

    #[test]
    fn android_owner_admission_excludes_a_generation_transition() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let generation = begin_android_client_owner().unwrap();
        let session_id = SessionID::new_v4();
        assert!(bind_android_client_owner(generation, session_id));

        let admission = acquire_android_client_owner(&session_id).unwrap();
        assert!(ANDROID_CLIENT_OWNER.try_write().is_err());
        drop(admission);

        let next_generation = begin_android_client_owner().unwrap();
        assert!(next_generation > generation);
        assert!(acquire_android_client_owner(&session_id).is_err());
        sessions::clear_for_test();
    }

    #[test]
    fn stale_android_activity_cannot_reclaim_the_replacement_owner() {
        let _guard = TEST_LOCK.lock().unwrap();
        sessions::clear_for_test();

        let first_generation = begin_android_client_owner().unwrap();
        let first_session_id = SessionID::new_v4();
        assert!(bind_android_client_owner(
            first_generation,
            first_session_id
        ));

        let second_generation = begin_android_client_owner().unwrap();
        let second_session_id = SessionID::new_v4();
        assert!(bind_android_client_owner(
            second_generation,
            second_session_id
        ));
        let second_control = sessions::insert_test_session(
            second_session_id,
            "host-second-control",
            ConnType::DEFAULT_CONN,
        );

        assert_eq!(
            resume_android_client_owner(first_generation, first_session_id),
            None
        );
        assert!(!second_control.close_requested.load(Ordering::Acquire));
        assert!(sessions::contains_peer(
            "host-second-control",
            ConnType::DEFAULT_CONN
        ));
        assert!(acquire_android_client_owner(&first_session_id).is_err());
        assert!(acquire_android_client_owner(&second_session_id).is_ok());
        assert_eq!(
            resume_android_client_owner(first_generation, second_session_id),
            Some(second_generation)
        );
        assert_eq!(
            resume_android_client_owner(second_generation + 1, second_session_id),
            None
        );
        assert!(!second_control.close_requested.load(Ordering::Acquire));

        sessions::clear_for_test();
    }
}
