use crate::{
    common::{default_keyboard_mode, is_keyboard_mode_supported},
    input::{
        MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT, MOUSE_TYPE_DOWN, MOUSE_TYPE_MASK,
        MOUSE_TYPE_TRACKPAD, MOUSE_TYPE_UP, MOUSE_TYPE_WHEEL,
    },
    ui_interface::use_texture_render,
};
use async_trait::async_trait;
use hbb_common::anyhow::anyhow;
#[cfg(all(target_os = "windows", not(feature = "flutter")))]
use hbb_common::config::keys;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::config::MAX_OWNED_PORT_FORWARD_MAPPINGS;
use hbb_common::ResultType;
use hbb_common::{
    allow_err, bail,
    config::{Config, LocalConfig, PeerConfig},
    get_version_number, log,
    message_proto::*,
    path_style::{self, ChangedNames, PathStyle},
    rendezvous_proto::ConnType,
    tokio::{
        self,
        sync::mpsc,
        time::{Duration as TokioDuration, Instant},
    },
    whoami, Stream,
};
use rdev::{Event, EventType::*, KeyCode};
use std::{
    future::Future,
    ops::{Deref, DerefMut},
    str::FromStr,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, RwLock,
    },
    time::SystemTime,
};
use uuid::Uuid;

use crate::client::io_loop::{
    viewer_video_refresh_channel, Remote, ViewerVideoRefreshAdmissionError,
    ViewerVideoRefreshReceiver, ViewerVideoRefreshRequest, ViewerVideoRefreshSender,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::client::PortForwardTarget;
use crate::client::{
    handle_login_error, handle_login_from_ui, handle_test_delay, send_mouse,
    send_pointer_device_event, viewer_command_channel, DisplaySelectionCommand,
    DisplaySelectionRefresh, DisplaySelectionSwitch, FileManager, Key, LoginConfigHandler,
    QualityStatus, ViewerCommandAdmissionError, ViewerCommandSender, KEY_MAP,
};
use crate::keyboard;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::port_forward::{
    ensure_port_forward_owner_reaper, join_port_forward_supervisor_off_runtime,
    port_forward_control, reap_port_forward_supervisor, PortForwardControl,
    PortForwardControlReceiver, PortForwardMappingPermit, PreparedPortForwardListener,
    RdpLaunchRequest,
};
use crate::{client::Data, client::Interface};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::collections::{HashMap, HashSet};

const CHANGE_RESOLUTION_VALID_TIMEOUT_SECS: u64 = 15;

#[derive(Clone, Default)]
pub struct Session<T: InvokeUiSession> {
    pub password: String,
    pub lc: Arc<RwLock<LoginConfigHandler>>,
    pub(crate) sender: Arc<RwLock<Option<ViewerCommandSender>>>,
    pub(crate) video_refresh_sender: Arc<RwLock<Option<ViewerVideoRefreshSender>>>,
    pub thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    pub ui_handler: T,
    pub server_keyboard_enabled: Arc<RwLock<bool>>,
    pub server_file_transfer_enabled: Arc<RwLock<bool>>,
    pub server_clipboard_enabled: Arc<RwLock<bool>>,
    pub last_change_display: Arc<Mutex<ChangeDisplayRecord>>,
    pub(crate) connection_round_owner: Arc<ConnectionRoundOwner>,
    // Final session teardown must also cancel a connection that has not installed its command
    // sender yet. This flag + notifier close that gap and let Client::start be interrupted instead
    // of leaving an orphan connection attempt after its UI owner has gone away.
    pub close_requested: Arc<AtomicBool>,
    pub close_notify: Arc<tokio::sync::Notify>,
    pub(crate) terminal_output: Arc<crate::terminal_flow::ShownOutput>,
    /// The app of a phone is in the background. That often costs the connection, and the next one has to know it as well.
    pub(crate) pictures_unseen: Arc<AtomicBool>,
    /// The next round begins as soon as the network is back.
    pub(crate) again: Arc<Mutex<Option<Again>>>,
    // Indicate whether the session is reconnected.
    // Used to auto start file transfer after reconnection.
    pub reconnect_count: Arc<AtomicUsize>,
    pub last_audit_note: Arc<Mutex<String>>,
    pub audit_guid: Arc<Mutex<String>>,
    #[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
    pub(crate) flutter_keyboard: Arc<Mutex<crate::flutter_keyboard::FlutterKeyboardState>>,
}

/// A session that was lost with the network: where its computer was, and since when.
pub(crate) struct Again {
    pub last: Option<std::net::SocketAddr>,
    pub since: Instant,
}

pub(crate) struct PreparedKeyboardInput {
    pub events: Vec<KeyEvent>,
    pub physical: Option<rdev::Key>,
}

impl PreparedKeyboardInput {
    fn empty() -> Self { Self { events: Vec::new(), physical: None } }
}

#[derive(Clone)]
pub struct SessionPermissionConfig {
    pub lc: Arc<RwLock<LoginConfigHandler>>,
    pub server_keyboard_enabled: Arc<RwLock<bool>>,
    pub server_file_transfer_enabled: Arc<RwLock<bool>>,
    pub server_clipboard_enabled: Arc<RwLock<bool>>,
}

pub struct ChangeDisplayRecord {
    time: Instant,
    display: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConnectionState {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CredentialReplacementState {
    Inactive,
    Required { prompt_round: u64 },
    AttemptInFlight { prompt_round: u64 },
}

struct ConnectionRoundState {
    round: u64,
    state: ConnectionState,
    credential_replacement: CredentialReplacementState,
    retired: bool,
}

impl Default for ConnectionRoundState {
    fn default() -> Self {
        Self {
            round: 0,
            state: ConnectionState::Disconnected,
            credential_replacement: CredentialReplacementState::Inactive,
            retired: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct ConnectionRoundOwner {
    state: Mutex<ConnectionRoundState>,
    cancel_start: tokio::sync::Notify,
}

impl ConnectionRoundOwner {
    pub(crate) fn with_connected<R>(&self, admitted: impl FnOnce() -> R) -> Option<R> {
        let state = self.state.lock().unwrap();
        if state.retired || state.state != ConnectionState::Connected {
            return None;
        }
        Some(admitted())
    }

    fn begin(&self) -> Option<(ConnectionState, u64)> {
        self.begin_after(None)
    }

    /// Begins a round, or none if `former` is given and is not the last one any more.
    fn begin_after(&self, former: Option<u64>) -> Option<(ConnectionState, u64)> {
        let mut state = self.state.lock().unwrap();
        if state.retired
            || state.credential_replacement != CredentialReplacementState::Inactive
            || former.map_or(false, |former| former != state.round)
        {
            return None;
        }
        let round = state.round.checked_add(1)?;
        let previous = state.state;
        state.round = round;
        state.state = ConnectionState::Connecting;
        Some((previous, round))
    }

    fn begin_credential_replacement(
        &self,
        expected_prompt_round: u64,
    ) -> Option<(ConnectionState, u64)> {
        let mut state = self.state.lock().unwrap();
        if state.retired {
            return None;
        }
        match state.credential_replacement {
            CredentialReplacementState::Required { prompt_round }
                if prompt_round == expected_prompt_round => {}
            _ => return None,
        }
        let round = state.round.checked_add(1)?;
        let previous = state.state;
        state.round = round;
        state.state = ConnectionState::Connecting;
        state.credential_replacement = CredentialReplacementState::AttemptInFlight {
            prompt_round: expected_prompt_round,
        };
        Some((previous, round))
    }

    fn require_credential_replacement(&self) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        if state.retired {
            return None;
        }
        match state.credential_replacement {
            CredentialReplacementState::Inactive => {
                let prompt_round = state.round;
                state.credential_replacement =
                    CredentialReplacementState::Required { prompt_round };
                Some(prompt_round)
            }
            CredentialReplacementState::Required { prompt_round } => Some(prompt_round),
            CredentialReplacementState::AttemptInFlight { .. } => None,
        }
    }

    fn waits_for_credential(&self, prompt_round: u64) -> bool {
        let state = self.state.lock().unwrap();
        !state.retired
            && state.credential_replacement == (CredentialReplacementState::Required { prompt_round })
    }

    /// The round goes on with the password that was entered.
    fn credential_is_there(&self) {
        self.state.lock().unwrap().credential_replacement = CredentialReplacementState::Inactive;
    }

    fn cancel_connecting_start(&self) {
        self.cancel_start.notify_waiters();
    }

    fn retire(&self) {
        self.state.lock().unwrap().retired = true;
    }

    pub(crate) async fn run_start<F, T, E>(
        &self,
        round: u64,
        close_requested: &AtomicBool,
        close_notify: &tokio::sync::Notify,
        start: F,
    ) -> Option<Result<T, E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        // Construct both waiters before checking durable state. Tokio guarantees that an existing
        // Notified observes notify_waiters even before its first poll; the current-round check
        // covers cancellation that happened before either waiter existed.
        let close_notified = close_notify.notified();
        let round_cancelled = self.cancel_start.notified();
        tokio::pin!(close_notified);
        tokio::pin!(round_cancelled);
        close_notified.as_mut().enable();
        round_cancelled.as_mut().enable();

        let start_cancelled = {
            let state = self.state.lock().unwrap();
            close_requested.load(Ordering::Acquire) || state.retired || state.round != round
        };
        if start_cancelled {
            return None;
        }

        tokio::select! {
            biased;
            _ = &mut close_notified => None,
            _ = &mut round_cancelled => None,
            result = start => Some(result),
        }
    }

    pub(crate) fn admit_connected<R>(&self, round: u64, admitted: impl FnOnce() -> R) -> Option<R> {
        // Keep the synchronous publication inside the same critical section as admission so a
        // reconnect or final retirement cannot cross the current-round check. This closure must
        // not await or re-enter ConnectionRoundOwner.
        let mut state = self.state.lock().unwrap();
        if state.retired || state.round != round {
            return None;
        }
        state.state = ConnectionState::Connected;
        state.credential_replacement = CredentialReplacementState::Inactive;
        Some(admitted())
    }

    pub(crate) fn with_current_establish_error<R>(
        &self,
        round: u64,
        requires_credential_replacement: bool,
        current: impl FnOnce(Option<u64>) -> R,
    ) -> Option<R> {
        // Mark credential recovery under the same lock that admits error publication. A
        // concurrent generic retry therefore either wins first (and makes this round stale) or is
        // refused before the credential prompt can be published; there is no unguarded interval.
        let mut state = self.state.lock().unwrap();
        if state.retired || state.round != round {
            return None;
        }
        let prompt_round = requires_credential_replacement.then_some(round);
        if let Some(prompt_round) = prompt_round {
            state.credential_replacement =
                CredentialReplacementState::Required { prompt_round };
        }
        Some(current(prompt_round))
    }

    pub(crate) fn with_current<R>(&self, round: u64, current: impl FnOnce() -> R) -> Option<R> {
        // Error publication has the same ordering requirement as successful readiness.
        let state = self.state.lock().unwrap();
        (!state.retired && state.round == round).then(current)
    }

    pub(crate) fn finish(&self, round: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.round != round {
            return false;
        }
        state.state = ConnectionState::Disconnected;
        if matches!(
            state.credential_replacement,
            CredentialReplacementState::AttemptInFlight { .. }
        ) {
            // A prompt authority is single-use. A credential-class failure above minted a new
            // prompt bound to this round; every other terminal outcome consumes the old prompt
            // and returns ordinary reconnect ownership to the session.
            state.credential_replacement = CredentialReplacementState::Inactive;
        }
        true
    }
}

impl Default for ChangeDisplayRecord {
    fn default() -> Self {
        Self {
            time: Instant::now()
                - TokioDuration::from_secs(CHANGE_RESOLUTION_VALID_TIMEOUT_SECS + 1),
            display: 0,
            width: 0,
            height: 0,
        }
    }
}

impl ChangeDisplayRecord {
    fn new(display: i32, width: i32, height: i32) -> Self {
        Self {
            time: Instant::now(),
            display,
            width,
            height,
        }
    }

    pub fn is_the_same_record(&self, display: i32, width: i32, height: i32) -> bool {
        self.time.elapsed().as_secs() < CHANGE_RESOLUTION_VALID_TIMEOUT_SECS
            && self.display == display
            && self.width == width
            && self.height == height
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl SessionPermissionConfig {
    pub fn is_text_clipboard_required(&self) -> bool {
        *self.server_clipboard_enabled.read().unwrap()
            && *self.server_keyboard_enabled.read().unwrap()
            && self.lc.read().unwrap().text_clipboard_allowed()
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    pub fn is_file_clipboard_required(&self) -> bool {
        *self.server_keyboard_enabled.read().unwrap()
            && *self.server_file_transfer_enabled.read().unwrap()
            && self.lc.read().unwrap().file_clipboard_allowed()
    }

    /// Whether the peer gets anything of a copy, or without `file_peers`, anything but files.
    pub fn waits_for_copy(&self, file_peers: bool) -> bool {
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        let files = self.is_file_clipboard_required();
        #[cfg(not(any(target_os = "windows", feature = "unix-file-copy-paste")))]
        let files = false;
        if files {
            file_peers
        } else {
            self.is_text_clipboard_required()
        }
    }
}

/// A host refuses a text of more than 1024 bytes. A letter, and the two signs that end a line on Windows, stay in one piece.
fn typed_pieces(mut text: &str) -> impl Iterator<Item = &str> {
    const LONGEST: usize = 1024;
    std::iter::from_fn(move || {
        let mut end = text.len().min(LONGEST);
        while !text.is_char_boundary(end) || (text[..end].ends_with('\r') && text[end..].starts_with('\n')) {
            end -= 1;
        }
        let (piece, rest) = text.split_at(end);
        text = rest;
        (!piece.is_empty()).then_some(piece)
    })
}

impl<T: InvokeUiSession> Session<T> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn get_permission_config(&self) -> SessionPermissionConfig {
        SessionPermissionConfig {
            lc: self.lc.clone(),
            server_keyboard_enabled: self.server_keyboard_enabled.clone(),
            server_file_transfer_enabled: self.server_file_transfer_enabled.clone(),
            server_clipboard_enabled: self.server_clipboard_enabled.clone(),
        }
    }

    pub fn is_file_transfer(&self) -> bool {
        self.lc
            .read()
            .unwrap()
            .conn_type
            .eq(&ConnType::FILE_TRANSFER)
    }

    pub fn is_default(&self) -> bool {
        self.lc
            .read()
            .unwrap()
            .conn_type
            .eq(&ConnType::DEFAULT_CONN)
    }

    pub fn is_view_camera(&self) -> bool {
        self.lc.read().unwrap().conn_type.eq(&ConnType::VIEW_CAMERA)
    }

    pub fn is_terminal(&self) -> bool {
        self.lc.read().unwrap().conn_type.eq(&ConnType::TERMINAL)
    }

    pub fn is_port_forward(&self) -> bool {
        let conn_type = self.lc.read().unwrap().conn_type;
        conn_type == ConnType::PORT_FORWARD || conn_type == ConnType::RDP
    }

    /// Whether somebody sees the pictures. Without that they rest.
    #[cfg(feature = "flutter")]
    pub fn set_pictures_seen(&self, seen: bool) {
        self.pictures_unseen.store(!seen, Ordering::Release);
        // A connection that is only being made looks for itself when it begins.
        self.send(Data::PicturesSeen);
    }

    pub(crate) fn bind_initial_display_owner(
        &self,
        current_display: i32,
        display_count: usize,
    ) -> ResultType<()> {
        if self.is_file_transfer() || self.is_port_forward() || self.is_terminal() {
            return Ok(());
        }
        self.ui_handler
            .bind_initial_display_owner(current_display, display_count)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn is_rdp(&self) -> bool {
        self.lc.read().unwrap().conn_type.eq(&ConnType::RDP)
    }

    #[cfg(feature = "flutter")]
    pub fn is_multi_ui_session(&self) -> bool {
        self.ui_handler.is_multi_ui_session()
    }

    pub fn get_view_style(&self) -> String {
        self.lc.read().unwrap().view_style.clone()
    }

    pub fn get_scroll_style(&self) -> ResultType<String> {
        self.lc.read().unwrap().scroll_style()
    }

    pub fn get_edge_scroll_edge_thickness(&self) -> ResultType<i32> {
        self.lc.read().unwrap().edge_scroll_edge_thickness()
    }

    pub fn get_image_quality(&self) -> String {
        self.lc.read().unwrap().image_quality.clone()
    }

    pub fn get_custom_image_quality(&self) -> Vec<i32> {
        self.lc.read().unwrap().custom_image_quality.clone()
    }

    pub fn get_peer_version(&self) -> i64 {
        self.lc.read().unwrap().version.clone()
    }

    pub fn get_trackpad_speed(&self) -> i32 {
        self.lc.read().unwrap().trackpad_speed
    }

    pub fn fallback_keyboard_mode(&self) -> String {
        default_keyboard_mode(self.get_peer_version(), &self.peer_platform()).to_string()
    }

    // Caution: This function must be called after peer info is received.
    pub fn get_keyboard_mode(&self) -> String {
        let mode = self.lc.read().unwrap().keyboard_mode.clone();
        let keyboard_mode = KeyboardMode::from_str(&mode);

        // Note: peer_version is 0 before peer info is received.
        let peer_version = self.get_peer_version();
        let platform = self.peer_platform();

        // Saved keyboard mode still exists in this version.
        if let Ok(mode) = keyboard_mode {
            if is_keyboard_mode_supported(&mode, peer_version, &platform) {
                return mode.to_string();
            }
        }
        self.fallback_keyboard_mode()
    }

    pub fn is_keyboard_mode_supported(&self, mode: String) -> bool {
        if let Ok(mode) = KeyboardMode::from_str(&mode[..]) {
            crate::common::is_keyboard_mode_supported(
                &mode,
                self.get_peer_version(),
                &self.peer_platform(),
            )
        } else {
            false
        }
    }

    pub fn save_keyboard_mode(&self, value: String) -> ResultType<String> {
        self.lc.write().unwrap().save_keyboard_mode(value)
    }

    pub fn get_reverse_mouse_wheel(&self) -> ResultType<bool> {
        self.lc.read().unwrap().reverse_mouse_wheel()
    }

    pub fn get_displays_as_individual_windows(&self) -> String {
        self.lc
            .read()
            .unwrap()
            .displays_as_individual_windows
            .clone()
    }

    pub fn get_use_all_my_displays_for_the_remote_session(&self) -> String {
        self.lc
            .read()
            .unwrap()
            .use_all_my_displays_for_the_remote_session
            .clone()
    }

    pub fn save_reverse_mouse_wheel(&self, value: bool) -> ResultType<bool> {
        self.lc.write().unwrap().save_reverse_mouse_wheel(value)?;
        Ok(value)
    }

    pub fn save_displays_as_individual_windows(&self, value: String) {
        self.lc
            .write()
            .unwrap()
            .save_displays_as_individual_windows(value);
    }

    pub fn save_use_all_my_displays_for_the_remote_session(&self, value: String) {
        self.lc
            .write()
            .unwrap()
            .save_use_all_my_displays_for_the_remote_session(value);
    }

    pub fn save_view_style(&self, value: String) -> ResultType<String> {
        self.lc.write().unwrap().save_view_style(&value)?;
        Ok(value)
    }

    pub fn save_scroll_style(&self, value: String) -> ResultType<String> {
        self.lc.write().unwrap().save_scroll_style(&value)?;
        Ok(value)
    }

    pub fn save_edge_scroll_edge_thickness(&self, value: i32) -> ResultType<i32> {
        self.lc
            .write()
            .unwrap()
            .save_edge_scroll_edge_thickness(value)?;
        Ok(value)
    }

    pub fn custom_scale_percent(&self) -> ResultType<i32> {
        self.lc.read().unwrap().custom_scale_percent()
    }

    pub fn save_custom_scale_percent(&self, percent: i32) -> ResultType<i32> {
        self.lc.write().unwrap().save_custom_scale_percent(percent)?;
        Ok(percent)
    }

    pub fn saved_canvas(&self) -> ResultType<String> {
        self.lc.read().unwrap().saved_canvas()
    }

    pub fn save_saved_canvas(&self, value: String) -> ResultType<String> {
        self.lc.write().unwrap().save_saved_canvas(&value)?;
        Ok(value)
    }

    pub fn save_audio_muted(&self, muted: bool) -> ResultType<bool> {
        let mut handler = self.lc.write().unwrap();
        let message = handler.save_audio_muted(muted)?;
        // Keep preference publication and command submission ordered across writers.
        // This confirms the local preference, not remote delivery or speaker output.
        self.send(Data::Message(message));
        Ok(muted)
    }

    pub fn toggle_option(&self, name: String) {
        let (msg, saved) = self.lc.write().unwrap().toggle_option(name.clone());
        #[cfg(all(target_os = "windows", not(feature = "flutter")))]
        if name == keys::OPTION_ENABLE_FILE_COPY_PASTE {
            self.send(Data::ToggleClipboardFile);
        }
        if let Some(msg) = msg {
            self.send(Data::Message(msg));
        }
        if let Err(err) = saved {
            log::error!("A setting of this host was not saved: {err}");
            self.msgbox("custom-error", "Settings", &err.to_string(), "");
        }
    }

    pub fn toggle_privacy_mode(&self, impl_key: String, on: bool) {
        let mut misc = Misc::new();
        misc.set_toggle_privacy_mode(TogglePrivacyMode {
            impl_key,
            on,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        self.send(Data::Message(msg_out));
    }

    pub fn get_toggle_option(&self, name: String) -> bool {
        self.lc.read().unwrap().get_toggle_option(&name)
    }

    #[cfg(not(feature = "flutter"))]
    pub fn is_privacy_mode_supported(&self) -> bool {
        self.lc.read().unwrap().is_privacy_mode_supported()
    }

    #[cfg(not(target_os = "ios"))]
    pub fn is_text_clipboard_required(&self) -> bool {
        *self.server_clipboard_enabled.read().unwrap()
            && *self.server_keyboard_enabled.read().unwrap()
            && self.lc.read().unwrap().text_clipboard_allowed()
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    pub fn is_file_clipboard_required(&self) -> bool {
        *self.server_keyboard_enabled.read().unwrap()
            && *self.server_file_transfer_enabled.read().unwrap()
            && self.lc.read().unwrap().file_clipboard_allowed()
    }

    fn request_video_refresh(&self, request: ViewerVideoRefreshRequest) -> ResultType<()> {
        let sender = self.video_refresh_sender.read().unwrap();
        let sender = sender.as_ref().ok_or_else(|| {
            hbb_common::anyhow::anyhow!("viewer video refresh mailbox is unavailable")
        })?;
        sender.request(request).map_err(|error| match error {
            ViewerVideoRefreshAdmissionError::Capacity => {
                hbb_common::anyhow::anyhow!("viewer video refresh mailbox reached its display cap")
            }
            ViewerVideoRefreshAdmissionError::Closed => {
                hbb_common::anyhow::anyhow!("viewer video refresh network round is closed")
            }
        })
    }

    /// The wish of the user: the host begins its capture anew.
    pub fn refresh_video(&self, display: i32) -> ResultType<()> {
        self.request_picture(display, ViewerVideoRefreshRequest::Display)
    }

    /// The decoder of `display` cannot go on without one.
    pub(crate) fn request_key_frame(&self, display: usize) -> ResultType<()> {
        self.request_picture(display as _, ViewerVideoRefreshRequest::KeyFrame)
    }

    fn request_picture(&self, display: i32, request: fn(usize) -> ViewerVideoRefreshRequest) -> ResultType<()> {
        let lc = self.lc.read().unwrap();
        if !matches!(lc.conn_type, ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA) {
            bail!("viewer video refresh requires a remote-desktop or camera session");
        }
        #[cfg(feature = "flutter")]
        let request = {
            let display = usize::try_from(display).map_err(|_| {
                hbb_common::anyhow::anyhow!("viewer video refresh display is negative")
            })?;
            let display_count = lc
                .peer_info
                .as_ref()
                .ok_or_else(|| {
                    hbb_common::anyhow::anyhow!(
                        "viewer video refresh peer display inventory is unavailable"
                    )
                })?
                .displays
                .len();
            if display >= display_count {
                // The decoder of a removed display may still ask. No view shows that display, and
                // the peer refuses such a request by closing the connection, so nothing is sent.
                // The list that brings the display back requests a frame for its decoder.
                log::debug!("no frame requested for display {display}, which was removed");
                return Ok(());
            }
            if crate::common::is_support_multi_ui_session_num(lc.version) {
                request(display)
            } else {
                ViewerVideoRefreshRequest::All
            }
        };
        #[cfg(not(feature = "flutter"))]
        let request = {
            let _ = (display, request);
            ViewerVideoRefreshRequest::All
        };
        self.request_video_refresh(request)
    }

    fn refresh_all_video(&self) -> ResultType<()> {
        let conn_type = self.lc.read().unwrap().conn_type;
        if !matches!(conn_type, ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA) {
            bail!("viewer video refresh requires a remote-desktop or camera session");
        }
        self.request_video_refresh(ViewerVideoRefreshRequest::All)
    }

    pub fn toggle_virtual_display(&self, index: i32, on: bool) {
        let mut misc = Misc::new();
        misc.set_toggle_virtual_display(ToggleVirtualDisplay {
            display: index,
            on,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        self.send(Data::Message(msg_out));
    }

    pub fn record_screen(&self, start: bool) {
        self.send(Data::RecordScreen(start));
    }

    pub fn is_screenshot_supported(&self) -> bool {
        crate::common::is_support_screenshot_num(self.lc.read().unwrap().version)
    }

    pub fn take_screenshot(&self, display: i32, sid: String) {
        self.send(Data::TakeScreenshot((display, sid)));
    }

    pub fn recording_status(&self) -> crate::client::recording::RecordingStatus {
        self.lc.read().unwrap().record_state
    }

    pub fn save_custom_image_quality(&self, custom_image_quality: i32) -> ResultType<i32> {
        let msg = self
            .lc
            .write()
            .unwrap()
            .save_custom_image_quality(custom_image_quality)?;
        self.send(Data::Message(msg));
        Ok(custom_image_quality)
    }

    pub fn save_image_quality_preset(&self, value: String) -> ResultType<String> {
        let msg = self
            .lc
            .write()
            .unwrap()
            .save_image_quality_preset(&value)?;
        self.send(Data::Message(msg));
        Ok(value)
    }

    pub fn save_trackpad_speed(&self, trackpad_speed: i32) -> ResultType<i32> {
        self.lc.write().unwrap().save_trackpad_speed(trackpad_speed)
    }

    pub fn set_custom_fps(&self, custom_fps: i32) -> ResultType<i32> {
        let msg = self.lc.write().unwrap().set_custom_fps(custom_fps, true)?;
        self.send(Data::Message(msg));
        Ok(custom_fps)
    }

    pub fn get_remember(&self) -> bool {
        self.lc.read().unwrap().remember
    }

    #[cfg(not(feature = "flutter"))]
    pub fn set_write_override(
        &mut self,
        job_id: i32,
        file_num: i32,
        is_override: bool,
        remember: bool,
        is_upload: bool,
    ) -> bool {
        self.send(Data::SetConfirmOverrideFile((
            job_id,
            file_num,
            is_override,
            remember,
            is_upload,
        )));
        true
    }

    pub fn is_vp8_available(&self) -> bool {
        let (mark_unsupported, vp8_encoding) = {
            let lc = self.lc.read().unwrap();
            (lc.mark_unsupported.clone(), lc.supported_encoding.vp8)
        };
        let decoder = scrap::codec::Decoder::supported_decodings(None, &mark_unsupported);
        decoder.ability_vp8 > 0 && vp8_encoding
    }

    pub fn update_supported_decodings(&self) {
        let msg = self.lc.write().unwrap().update_supported_decodings();
        self.send(Data::Message(msg));
    }

    pub fn use_texture_render_changed(&self) {
        self.send(Data::ResetDecoder(None));
        self.update_supported_decodings();
        if let Err(err) = self.refresh_all_video() {
            log::error!("failed to refresh video after changing renderer: {err}");
        }
    }

    pub fn restart_remote_device(&self) -> ResultType<()> {
        if self.lc.read().unwrap().conn_type != ConnType::DEFAULT_CONN {
            bail!("Remote restart requires a remote-control session");
        }
        let sender = self.sender.read().unwrap();
        let sender = sender
            .as_ref()
            .ok_or_else(|| anyhow!("No active viewer connection round"))?;
        sender
            .request_remote_restart()
            .map_err(|error| anyhow!(error.to_string()))
    }

    pub fn send_note(&self, note: String) {
        // R-SV6(a) / R-G4 / §18 (dial nobody): the session note was POSTed to the audit server
        // (the free `send_note` -> post_request, now removed). A serverless direct-IP fork has no
        // audit server to send it to; keep the note locally (last shown), send nothing.
        *self.last_audit_note.lock().unwrap() = note;
    }

    #[cfg(not(feature = "flutter"))]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn is_xfce(&self) -> bool {
        crate::platform::is_xfce()
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn remove_port_forward(&self, port: i32) -> ResultType<()> {
        self.change_saved_port_forward(SavedPortForwardChange::Remove(port))
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn add_port_forward(
        &self,
        port: i32,
        remote_host: String,
        remote_port: i32,
    ) -> ResultType<()> {
        if !(1..=u16::MAX as i32).contains(&port) {
            bail!("Invalid local port-forward port");
        }
        PortForwardTarget::new(remote_host.clone(), remote_port)?;
        self.change_saved_port_forward(SavedPortForwardChange::Add((
            port,
            remote_host,
            remote_port,
        )))
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn change_saved_port_forward(&self, change: SavedPortForwardChange) -> ResultType<()> {
        if !self.is_port_forward() || self.is_rdp() {
            bail!("Saved tunnel settings require their port-forward session");
        }
        let (completed, result) = std::sync::mpsc::sync_channel(1);
        self.try_send(Data::SavedPortForward(SavedPortForwardRequest {
            change,
            completed,
        }))?;
        // These synchronous FFI operations run on the bridge worker pool. Only
        // the reply wait belongs here; the async owner performs and drains I/O.
        match result.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(anyhow!(
                "Tunnel setting outcome is not yet known; the operation may still finish"
            )),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(anyhow!("Tunnel setting outcome is unavailable"))
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn apply_saved_port_forward(
        &self,
        change: SavedPortForwardChange,
        supervisor: &PortForwardSupervisorOwner,
    ) -> ResultType<()> {
        let lc = Arc::clone(&self.lc);
        let change = tokio::task::spawn_blocking(move || {
            let mut lc = lc.write().unwrap();
            match &change {
                SavedPortForwardChange::Add(mapping) => lc.add_port_forward(mapping)?,
                SavedPortForwardChange::Remove(port) => lc.remove_port_forward(*port)?,
            }
            Ok::<_, hbb_common::anyhow::Error>(change)
        })
        .await
        .map_err(|err| anyhow!("Tunnel setting writer failed: {err}"))??;
        let applied = match change {
            SavedPortForwardChange::Add(mapping) => supervisor.add(mapping.into()).await,
            SavedPortForwardChange::Remove(port) => supervisor.remove(port).await,
        };
        applied.map_err(|err| anyhow!("Tunnel setting was saved but could not be applied: {err}"))
    }

    pub fn get_option(&self, k: String) -> String {
        if k.eq("remote_dir") {
            return self.lc.read().unwrap().get_remote_dir();
        }
        self.lc.read().unwrap().get_option(&k)
    }

    pub fn set_option(&self, k: String, mut v: String) {
        let mut lc = self.lc.write().unwrap();
        if k.eq("remote_dir") {
            v = lc.get_all_remote_dir(v);
        }
        lc.set_option(k, v);
    }

    pub fn is_restarting_remote_device(&self) -> bool {
        self.sender
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|sender| sender.restart_requested())
    }

    /// The user leaves the picture, perhaps to paste somewhere else what was copied in it. A computer has
    /// sent that already, but a phone hears of no copy and looks only when it is asked.
    #[cfg(feature = "flutter")]
    pub fn ask_for_phone_clip(&self) {
        let is_phone = self.peer_platform() == whoami::Platform::Android.to_string();
        if is_phone && self.lc.read().unwrap().text_clipboard_allowed() {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let wanted = crate::clipboard::wire::wanted(crate::clipboard::age::of_own_clip());
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let wanted = crate::clipboard::wire::news(clipboard_news::Kind::Wanted);
            self.send(Data::Message(wanted));
        }
    }

    #[inline]
    pub fn peer_platform(&self) -> String {
        self.lc.read().unwrap().info.platform.clone()
    }

    pub fn get_platform(&self, is_remote: bool) -> String {
        if is_remote {
            self.peer_platform()
        } else {
            whoami::platform().to_string()
        }
    }

    fn path_style(&self, is_remote: bool) -> PathStyle {
        if is_remote {
            PathStyle::new(self.peer_platform() == crate::PLATFORM_WINDOWS)
        } else {
            PathStyle::LOCAL
        }
    }

    /// Where the item at `source` goes when the user transfers it into `directory`. With
    /// `is_remote` the item comes from the peer, which also chose its name.
    pub fn transfer_destination(
        &self,
        source: &str,
        directory: &str,
        is_remote: bool,
    ) -> ResultType<String> {
        Ok(path_style::item_destination(
            source,
            self.path_style(is_remote),
            directory,
            self.path_style(!is_remote),
        )?)
    }

    /// Where `nested`, a directory inside the transferred item at `source`, goes.
    pub fn nested_transfer_destination(
        &self,
        source: &str,
        nested: &str,
        directory: &str,
        is_remote: bool,
    ) -> ResultType<String> {
        Ok(path_style::nested_destination(
            source,
            nested,
            self.path_style(is_remote),
            directory,
            self.path_style(!is_remote),
        )?)
    }

    /// The systems from which and to which files are transferred.
    pub fn path_styles(&self, is_remote: bool) -> (PathStyle, PathStyle) {
        (self.path_style(is_remote), self.path_style(!is_remote))
    }

    /// What `transfer_destination` changed in the name of the item.
    pub fn changed_destination(
        &self,
        source: &str,
        destination: &str,
        is_remote: bool,
    ) -> Option<ChangedNames> {
        path_style::changed_destination(
            source,
            self.path_style(is_remote),
            destination,
            self.path_style(!is_remote),
        )
    }

    /// Adapts the names of a transferred item's files to the system that will create them.
    pub fn adapt_transferred_files(
        &self,
        files: &mut [FileEntry],
        is_remote: bool,
    ) -> ResultType<Option<ChangedNames>> {
        Ok(path_style::adapt_listed_files(
            files,
            self.path_style(is_remote),
            self.path_style(!is_remote),
        )?)
    }

    pub fn get_path_sep(&self, is_remote: bool) -> &'static str {
        let p = self.get_platform(is_remote);
        if &p == crate::PLATFORM_WINDOWS {
            return "\\";
        } else {
            return "/";
        }
    }

    pub fn click_for_picture(&self) {
        self.send(Data::WakingClick);
    }

    /// Types it where the cursor is on the other computer, like any other text (R-S18). There is no Enter: if the cursor
    /// is not in the field for a password, but in a chat, it would be sent off.
    pub fn type_system_password(&self, password: &str) -> ResultType<()> {
        if !self.is_default() || self.lc.read().unwrap().view_only.v || !*self.server_keyboard_enabled.read().unwrap() {
            bail!("this window cannot type on the remote computer");
        }
        if self.sender.read().unwrap().is_none() {
            bail!("there is no connection at the moment");
        }
        self.input_string(password)
    }

    // R-B6: the Sciter `inline` chatbox (crate::ui::inline) is deleted with `mod ui`; the only
    // non-flutter build is now headless, so this returns empty. The Flutter front-end carries chat.
    #[cfg(not(feature = "flutter"))]
    pub fn get_chatbox(&self) -> String {
        "".to_owned()
    }

    pub fn swap_modifier_key(&self, msg: &mut KeyEvent) {
        let allow_swap_key = self.get_toggle_option("allow_swap_key".to_string());
        if allow_swap_key {
            if let Some(key_event::Union::ControlKey(ck)) = msg.union {
                let ck = ck.enum_value_or_default();
                let ck = match ck {
                    ControlKey::Control => ControlKey::Meta,
                    ControlKey::Meta => ControlKey::Control,
                    ControlKey::RControl => ControlKey::Meta,
                    ControlKey::RWin => ControlKey::Control,
                    _ => ck,
                };
                msg.set_control_key(ck);
            }
            msg.modifiers = msg
                .modifiers
                .iter()
                .map(|ck| {
                    let ck = ck.enum_value_or_default();
                    let ck = match ck {
                        ControlKey::Control => ControlKey::Meta,
                        ControlKey::Meta => ControlKey::Control,
                        ControlKey::RControl => ControlKey::Meta,
                        ControlKey::RWin => ControlKey::Control,
                        _ => ck,
                    };
                    hbb_common::protobuf::EnumOrUnknown::new(ck)
                })
                .collect();

            let code = msg.chr();
            if code != 0 {
                let mut peer = self.peer_platform().to_lowercase();
                peer.retain(|c| !c.is_whitespace());

                let key = match peer.as_str() {
                    "windows" => {
                        let key = rdev::win_key_from_scancode(code);
                        let key = match key {
                            rdev::Key::ControlLeft => rdev::Key::MetaLeft,
                            rdev::Key::MetaLeft => rdev::Key::ControlLeft,
                            rdev::Key::ControlRight => rdev::Key::MetaLeft,
                            rdev::Key::MetaRight => rdev::Key::ControlLeft,
                            _ => key,
                        };
                        rdev::win_scancode_from_key(key).unwrap_or_default()
                    }
                    "macos" => {
                        let key = rdev::macos_key_from_code(code as _);
                        let key = match key {
                            rdev::Key::ControlLeft => rdev::Key::MetaLeft,
                            rdev::Key::MetaLeft => rdev::Key::ControlLeft,
                            rdev::Key::ControlRight => rdev::Key::MetaLeft,
                            rdev::Key::MetaRight => rdev::Key::ControlLeft,
                            _ => key,
                        };
                        rdev::macos_keycode_from_key(key).unwrap_or_default() as _
                    }
                    _ => {
                        let key = rdev::linux_key_from_code(code);
                        let key = match key {
                            rdev::Key::ControlLeft => rdev::Key::MetaLeft,
                            rdev::Key::MetaLeft => rdev::Key::ControlLeft,
                            rdev::Key::ControlRight => rdev::Key::MetaLeft,
                            rdev::Key::MetaRight => rdev::Key::ControlLeft,
                            _ => key,
                        };
                        rdev::linux_keycode_from_key(key).unwrap_or_default()
                    }
                };
                msg.set_chr(key);
            }
        }
    }

    pub fn send_key_event(&self, evt: &KeyEvent) {
        // mode: legacy(0), map(1), translate(2), auto(3)

        let mut msg = evt.clone();
        self.swap_modifier_key(&mut msg);
        let mut msg_out = Message::new();
        msg_out.set_key_event(msg);
        self.send(Data::Message(msg_out));
    }

    pub fn send_chat(&self, text: String) {
        let mut misc = Misc::new();
        misc.set_chat_message(ChatMessage {
            text,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        self.send(Data::Message(msg_out));
    }

    // Terminal methods
    pub fn open_terminal(&self, terminal_id: i32, rows: u32, cols: u32) {
        let mut action = TerminalAction::new();
        action.set_open(OpenTerminal {
            terminal_id,
            rows,
            cols,
            reports_shown_output: true,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_terminal_action(action);
        self.send(Data::Message(msg_out));
    }

    pub fn send_terminal_input(&self, terminal_id: i32, data: String) {
        let mut action = TerminalAction::new();
        action.set_data(TerminalData {
            terminal_id,
            data: bytes::Bytes::from(data.into_bytes()),
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_terminal_action(action);
        self.send(Data::Message(msg_out));
    }

    pub fn resize_terminal(&self, terminal_id: i32, rows: u32, cols: u32) {
        let mut action = TerminalAction::new();
        action.set_resize(ResizeTerminal {
            terminal_id,
            rows,
            cols,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_terminal_action(action);
        self.send(Data::Message(msg_out));
    }

    pub fn close_terminal(&self, terminal_id: i32) {
        let mut action = TerminalAction::new();
        action.set_close(CloseTerminal {
            terminal_id,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_terminal_action(action);
        self.send(Data::Message(msg_out));
    }

    pub fn try_capture_displays_with_commit<F>(&self, set: Vec<i32>, commit: F) -> ResultType<()>
    where
        F: FnOnce(),
    {
        let command = DisplaySelectionCommand::capture_set(set)?;
        let sender = self
            .sender
            .read()
            .unwrap()
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow!("no active viewer connection round"))?;
        sender
            .send_display_selection_with_commit(command, commit)
            .map_err(|err| anyhow!(err.to_string()))
    }

    pub fn try_select_displays<F>(
        &self,
        switch_display: Option<i32>,
        capture_set: Vec<i32>,
        refresh: DisplaySelectionRefresh,
        commit: F,
    ) -> ResultType<()>
    where
        F: FnOnce(),
    {
        let switch_display = if let Some(display) = switch_display {
            let (width, height) = self
                .lc
                .read()
                .unwrap()
                .get_custom_resolution(display)
                .unwrap_or_default();
            Some(DisplaySelectionSwitch::new(display, width, height))
        } else {
            None
        };
        let command = DisplaySelectionCommand::selection(switch_display, capture_set, refresh)?;
        let sender = self
            .sender
            .read()
            .unwrap()
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow!("no active viewer connection round"))?;
        sender
            .send_display_selection_with_commit(command, commit)
            .map_err(|err| anyhow!(err.to_string()))
    }

    // flutter only TODO new input
    pub(crate) fn prepare_legacy_key(
        &self,
        name: &str,
        down: bool,
        press: bool,
        alt: bool,
        ctrl: bool,
        shift: bool,
        command: bool,
    ) -> PreparedKeyboardInput {
        let chars: Vec<char> = name.chars().collect();
        if chars.len() == 1 {
            let key = Key::_Raw(chars[0] as _);
            self.legacy_key_event(key, down, press, alt, ctrl, shift, command)
        } else {
            if let Some(key) = KEY_MAP.get(name) {
                self.legacy_key_event(key.clone(), down, press, alt, ctrl, shift, command)
            } else {
                PreparedKeyboardInput::empty()
            }
        }
    }

    pub fn input_string(&self, value: &str) -> ResultType<()> {
        // The host ends the session if more is waiting for its keyboard than it has room for.
        if value.len() > 64 * 1024 {
            bail!("The text is too long to be typed. Copy it, or send it as a file.");
        }
        for piece in typed_pieces(value) {
            let mut key_event = KeyEvent::new();
            key_event.set_seq(piece.to_owned());
            // A host of hardened.6 types nothing without it.
            key_event.down = true;
            let mut msg_out = Message::new();
            msg_out.set_key_event(key_event);
            self.send(Data::Message(msg_out));
        }
        Ok(())
    }

    #[cfg(any(target_os = "ios"))]
    pub(crate) fn prepare_flutter_raw_key_event(
        &self,
        _keyboard_mode: &str,
        _name: &str,
        _platform_code: i32,
        _position_code: i32,
        _lock_modes: i32,
        _down_or_up: bool,
    ) -> ResultType<PreparedKeyboardInput> {
        Ok(PreparedKeyboardInput::empty())
    }

    #[cfg(not(any(target_os = "ios")))]
    pub(crate) fn prepare_flutter_raw_key_event(
        &self,
        keyboard_mode: &str,
        name: &str,
        platform_code: i32,
        position_code: i32,
        lock_modes: i32,
        down_or_up: bool,
    ) -> ResultType<PreparedKeyboardInput> {
        if name == "flutter_key" {
            Ok(self.flutter_simulated_key(platform_code, down_or_up))
        } else {
            self.prepare_raw_key(
                keyboard_mode,
                platform_code,
                position_code,
                lock_modes,
                down_or_up,
            )
        }
    }

    #[cfg(not(any(target_os = "ios")))]
    fn prepare_raw_key(
        &self,
        keyboard_mode: &str,
        platform_code: i32,
        position_code: i32,
        lock_modes: i32,
        down_or_up: bool,
    ) -> ResultType<PreparedKeyboardInput> {
        if position_code < 0 || platform_code < 0 {
            return Ok(PreparedKeyboardInput::empty());
        }
        let platform_code: u32 = platform_code as _;
        let position_code: KeyCode = position_code as _;

        #[cfg(not(target_os = "windows"))]
        let key = rdev::key_from_code(position_code) as rdev::Key;
        // Windows requires special handling
        #[cfg(target_os = "windows")]
        let key = rdev::get_win_key(platform_code, position_code);

        let event_type = if down_or_up {
            KeyPress(key)
        } else {
            KeyRelease(key)
        };
        let event = Event {
            time: SystemTime::now(),
            unicode: None,
            platform_code,
            position_code: position_code as _,
            event_type,
            usb_hid: 0,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            extra_data: 0,
        };
        let events = keyboard::flutter_key_events(self.peer_platform().to_lowercase(), &event, keyboard_mode, lock_modes)?;
        Ok(PreparedKeyboardInput { events, physical: Some(key) })
    }

    pub(crate) fn prepare_flutter_key_event(
        &self,
        keyboard_mode: &str,
        character: &str,
        usb_hid: i32,
        lock_modes: i32,
        down_or_up: bool,
    ) -> ResultType<PreparedKeyboardInput> {
        if character == "flutter_key" {
            Ok(self.flutter_simulated_key(usb_hid, down_or_up))
        } else {
            self.prepare_key(
                keyboard_mode,
                character,
                usb_hid,
                lock_modes,
                down_or_up,
            )
        }
    }

    fn flutter_simulated_key(
        &self,
        platform_code: i32,
        down_or_up: bool,
    ) -> PreparedKeyboardInput {
        // https://github.com/flutter/flutter/blob/master/packages/flutter/lib/src/services/keyboard_key.g.dart#L4356
        let ctrl_key = match platform_code {
            0x007f => Some(ControlKey::VolumeMute),
            0x0080 => Some(ControlKey::VolumeUp),
            0x0081 => Some(ControlKey::VolumeDown),
            0x0066 => Some(ControlKey::Power),
            _ => None,
        };
        let Some(ctrl_key) = ctrl_key else { return PreparedKeyboardInput::empty() };
        let mut key_event = KeyEvent {
            mode: KeyboardMode::Translate.into(),
            down: down_or_up,
            ..Default::default()
        };
        key_event.set_control_key(ctrl_key);
        PreparedKeyboardInput { events: vec![key_event], physical: None }
    }

    fn prepare_key(
        &self,
        keyboard_mode: &str,
        character: &str,
        usb_hid: i32,
        lock_modes: i32,
        down_or_up: bool,
    ) -> ResultType<PreparedKeyboardInput> {
        let key = rdev::usb_hid_key_from_code(usb_hid as _);

        #[cfg(any(target_os = "android", target_os = "ios"))]
        let position_code: KeyCode = 0;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let platform_code: KeyCode = 0;

        #[cfg(target_os = "windows")]
        let platform_code: u32 = rdev::win_code_from_key(key).unwrap_or(0);
        #[cfg(target_os = "windows")]
        let position_code: KeyCode = rdev::win_scancode_from_key(key).unwrap_or(0) as _;

        #[cfg(not(any(target_os = "windows", target_os = "android", target_os = "ios")))]
        let position_code: KeyCode = rdev::code_from_key(key).unwrap_or(0) as _;
        #[cfg(not(any(
            target_os = "windows",
            target_os = "android",
            target_os = "ios",
            target_os = "linux"
        )))]
        let platform_code: u32 = position_code as _;
        // For translate mode.
        // We need to set the platform code (keysym) if is AltGr.
        // https://github.com/rustdesk/rustdesk/blob/07cf1b4db5ef2f925efd3b16b87c33ce03c94809/src/keyboard.rs#L1029
        // https://github.com/flutter/flutter/issues/153811
        #[cfg(target_os = "linux")]
        let platform_code: u32 = position_code as _;

        let event_type = if down_or_up {
            KeyPress(key)
        } else {
            KeyRelease(key)
        };
        let event = Event {
            time: SystemTime::now(),
            unicode: if character.is_empty() {
                None
            } else {
                Some(rdev::UnicodeInfo {
                    name: Some(character.to_string()),
                    unicode: character.encode_utf16().collect(),
                    // is_dead: is not correct here, because flutter cannot detect deadcode for now.
                    is_dead: false,
                })
            },
            platform_code,
            position_code: position_code as _,
            event_type,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            usb_hid: usb_hid as _,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            usb_hid: 0,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            extra_data: 0,
        };
        let events = keyboard::flutter_key_events(self.peer_platform().to_lowercase(), &event, keyboard_mode, lock_modes)?;
        Ok(PreparedKeyboardInput { events, physical: Some(key) })
    }

    // flutter only TODO new input
    fn legacy_key_event(
        &self,
        key: Key,
        down: bool,
        press: bool,
        alt: bool,
        ctrl: bool,
        shift: bool,
        command: bool,
    ) -> PreparedKeyboardInput {
        let v = if press {
            3
        } else if down {
            1
        } else {
            0
        };
        let mut key_event = KeyEvent::new();
        match key {
            Key::Chr(chr) => {
                key_event.set_chr(chr);
            }
            Key::ControlKey(key) => {
                key_event.set_control_key(key.clone());
            }
            Key::_Raw(raw) => {
                key_event.set_chr(raw);
            }
        }

        if v == 1 {
            key_event.down = true;
        } else if v == 3 {
            key_event.press = true;
        }
        keyboard::client::legacy_modifiers(&mut key_event, alt, ctrl, shift, command);
        key_event.mode = KeyboardMode::Legacy.into();

        let physical = match &key_event.union {
            Some(key_event::Union::ControlKey(key)) => match key.enum_value().ok() {
                Some(ControlKey::Shift) => Some(rdev::Key::ShiftLeft),
                Some(ControlKey::RShift) => Some(rdev::Key::ShiftRight),
                Some(ControlKey::Control) => Some(rdev::Key::ControlLeft),
                Some(ControlKey::RControl) => Some(rdev::Key::ControlRight),
                Some(ControlKey::Alt) => Some(rdev::Key::Alt),
                Some(ControlKey::RAlt) => Some(rdev::Key::AltGr),
                Some(ControlKey::Meta) => Some(rdev::Key::MetaLeft),
                Some(ControlKey::RWin) => Some(rdev::Key::MetaRight),
                _ => None,
            },
            _ => None,
        };
        PreparedKeyboardInput { events: vec![key_event], physical }
    }

    pub fn send_touch_scale(&self, scale: i32, alt: bool, ctrl: bool, shift: bool, command: bool) {
        let scale_evt = TouchScaleUpdate {
            scale,
            ..Default::default()
        };
        let mut touch_evt = TouchEvent::new();
        touch_evt.set_scale_update(scale_evt);
        let mut evt = PointerDeviceEvent::new();
        evt.set_touch_event(touch_evt);
        send_pointer_device_event(evt, alt, ctrl, shift, command, self);
    }

    pub fn send_touch_pan_event(
        &self,
        event: &str,
        x: i32,
        y: i32,
        alt: bool,
        ctrl: bool,
        shift: bool,
        command: bool,
    ) {
        let mut touch_evt = TouchEvent::new();
        match event {
            "pan_start" => {
                touch_evt.set_pan_start(TouchPanStart {
                    x,
                    y,
                    ..Default::default()
                });
            }
            "pan_update" => {
                let (x, y) = self.get_scroll_xy((x, y));
                touch_evt.set_pan_update(TouchPanUpdate {
                    x,
                    y,
                    ..Default::default()
                });
            }
            "pan_end" => {
                touch_evt.set_pan_end(TouchPanEnd {
                    x,
                    y,
                    ..Default::default()
                });
            }
            _ => {
                log::warn!("unknown touch pan event: {}", event);
                return;
            }
        };
        let mut evt = PointerDeviceEvent::new();
        evt.set_touch_event(touch_evt);
        send_pointer_device_event(evt, alt, ctrl, shift, command, self);
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn is_scroll_reverse_mode(&self) -> bool {
        self.lc.read().unwrap().reverse_mouse_wheel.eq("Y")
    }

    #[inline]
    fn get_scroll_xy(&self, xy: (i32, i32)) -> (i32, i32) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if self.is_scroll_reverse_mode() {
            return (-xy.0, -xy.1);
        }
        xy
    }

    pub fn send_mouse(
        &self,
        mut mask: i32,
        x: i32,
        y: i32,
        alt: bool,
        ctrl: bool,
        shift: bool,
        command: bool,
    ) {
        #[cfg(windows)]
        let command = if command {
            true
        } else {
            match crate::client::keyboard_state() {
                Ok(state) => state.modifier_family_down(enigo::ModifierKey::Meta),
                Err(err) => {
                    log::error!("Could not construct mouse event: {err}");
                    return;
                }
            }
        };

        // Compute event type once using MOUSE_TYPE_MASK for reuse
        let event_type = mask & MOUSE_TYPE_MASK;
        let (x, y) = if event_type == MOUSE_TYPE_WHEEL || event_type == MOUSE_TYPE_TRACKPAD {
            self.get_scroll_xy((x, y))
        } else {
            (x, y)
        };

        // #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let (alt, ctrl, shift, command) =
            keyboard::client::get_modifiers_state(alt, ctrl, shift, command);
        let is_left = (mask & (MOUSE_BUTTON_LEFT << 3)) > 0;
        let is_right = (mask & (MOUSE_BUTTON_RIGHT << 3)) > 0;
        if is_left ^ is_right {
            let swap_lr = self.get_toggle_option("swap-left-right-mouse".to_string());
            if swap_lr {
                if is_left {
                    mask = (mask & (!(MOUSE_BUTTON_LEFT << 3))) | (MOUSE_BUTTON_RIGHT << 3);
                } else {
                    mask = (mask & (!(MOUSE_BUTTON_RIGHT << 3))) | (MOUSE_BUTTON_LEFT << 3);
                }
            }
        }

        send_mouse(mask, x, y, alt, ctrl, shift, command, self);
        // on macos, ctrl + left button down = right button down, up won't emit, so we need to
        // emit up myself if peer is not macos
        // to-do: how about ctrl + left from win to macos
        if cfg!(target_os = "macos") {
            let buttons = mask >> 3;
            if buttons == MOUSE_BUTTON_LEFT
                && event_type == MOUSE_TYPE_DOWN
                && ctrl
                && self.peer_platform() != "Mac OS"
            {
                self.send_mouse(
                    (MOUSE_BUTTON_LEFT << 3 | MOUSE_TYPE_UP) as _,
                    x,
                    y,
                    alt,
                    ctrl,
                    shift,
                    command,
                );
            }
        }
    }

    /// Logs in again by itself after `lost_round` has lost the network, unless the person has done
    /// something else meanwhile.
    /// The computer was at `last` and has said nothing `since`.
    pub(crate) fn go_on_after(
        &self,
        lost_round: u64,
        last: Option<std::net::SocketAddr>,
        since: Instant,
    ) {
        *self.again.lock().unwrap() = Some(Again { last, since });
        let session = self.clone();
        // The new round waits for the end of the thread that calls this.
        let started = std::thread::Builder::new()
            .name("rustdesk-viewer-again".to_owned())
            .spawn(move || session.reconnect_with_credential(None, Some(lost_round)));
        if let Err(err) = started {
            log::error!("The viewer cannot connect again by itself: {err}");
            self.connection_error("Reset by the peer", true);
        }
    }

    fn reconnect_with_credential(
        &self,
        credential: Option<(u64, String, bool)>,
        after: Option<u64>,
    ) -> bool {
        // The worker slot serializes explicit replacement against initial start and final owner
        // teardown. Recheck retirement after acquiring it so a queued reconnect cannot revive a
        // session whose owner closed while this caller was waiting.
        let mut thread_lock = self.thread.lock().unwrap();
        if self.close_requested.load(Ordering::Acquire) {
            log::warn!("refusing to reconnect a viewer session whose owner has retired");
            return false;
        }

        let connection_round = if let Some((prompt_round, _, _)) = credential.as_ref() {
            self.connection_round_owner
                .begin_credential_replacement(*prompt_round)
        } else {
            self.connection_round_owner.begin_after(after)
        };
        let Some((previous_state, round)) = connection_round else {
            if credential.is_some() {
                log::warn!(
                    "refusing a duplicate or unauthorized viewer credential-replacement attempt"
                );
            } else {
                log::warn!(
                    "refusing generic viewer reconnect while credential replacement or owner retirement has authority"
                );
            }
            return false;
        };
        if let Some((_, password, remember)) = credential {
            self.keep_entered_password(password, remember);
        }
        if thread_lock.is_some() {
            *self.video_refresh_sender.write().unwrap() = None;
            match previous_state {
                ConnectionState::Connecting => {
                    self.connection_round_owner.cancel_connecting_start()
                }
                ConnectionState::Connected => self.send(Data::Close),
                ConnectionState::Disconnected => {}
            }
            if let Some(thread) = thread_lock.take() {
                if thread.join().is_err() {
                    log::error!("outgoing viewer I/O worker terminated by panic during reconnect");
                }
            }
        }
        if self.close_requested.load(Ordering::Acquire) {
            self.connection_round_owner.finish(round);
            log::warn!("refusing to reconnect a viewer session whose owner retired during drain");
            return false;
        }
        self.lc.write().unwrap().peer_info = None;
        self.reconnect_count.fetch_add(1, Ordering::SeqCst);
        let (video_refresh_sender, video_refresh_receiver) = viewer_video_refresh_channel();
        match Self::spawn_io_thread(self.clone(), round) {
            Ok((thread, start)) => match self.activate_video_refresh_round(
                video_refresh_sender,
                video_refresh_receiver,
                start,
            ) {
                Ok(()) => {
                    *thread_lock = Some(thread);
                    return true;
                }
                Err(err) => {
                    if thread.join().is_err() {
                        log::error!(
                            "outgoing viewer I/O worker terminated by panic before reconnect publication"
                        );
                    }
                    self.connection_round_owner.finish(round);
                    log::error!("failed to publish outgoing viewer reconnect round: {err}");
                }
            },
            Err(err) => {
                self.connection_round_owner.finish(round);
                log::error!("failed to start outgoing viewer I/O worker: {err}");
            }
        }
        false
    }

    pub fn reconnect(&self) {
        self.again.lock().unwrap().take();
        let _ = self.reconnect_with_credential(None, None);
    }

    fn activate_video_refresh_round(
        &self,
        sender: ViewerVideoRefreshSender,
        receiver: ViewerVideoRefreshReceiver,
        start: std::sync::mpsc::SyncSender<ViewerVideoRefreshReceiver>,
    ) -> std::io::Result<()> {
        let mut slot = self.video_refresh_sender.write().unwrap();
        if self.close_requested.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "viewer owner retired before refresh-round publication",
            ));
        }
        *slot = Some(sender);
        if start.send(receiver).is_err() {
            *slot = None;
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "viewer I/O worker closed its refresh start gate",
            ));
        }
        Ok(())
    }

    fn spawn_io_thread(
        session: Self,
        round: u64,
    ) -> std::io::Result<(
        std::thread::JoinHandle<()>,
        std::sync::mpsc::SyncSender<ViewerVideoRefreshReceiver>,
    )> {
        let (start, wait_for_start) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("rustdesk-viewer-io".to_owned())
            .spawn(move || {
                let Ok(video_refresh) = wait_for_start.recv() else {
                    return;
                };
                io_loop(session, round, video_refresh);
            })?;
        Ok((thread, start))
    }

    pub(crate) fn start_io_thread_with_lock(
        &self,
        thread_lock: &mut std::sync::MutexGuard<
            '_,
            Option<std::thread::JoinHandle<()>>,
        >,
    ) -> std::io::Result<bool> {
        if thread_lock.is_some() || self.close_requested.load(Ordering::Acquire) {
            return Ok(false);
        }
        let Some((_, round)) = self.connection_round_owner.begin() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "viewer owner retired or connection round counter exhausted",
            ));
        };
        let (video_refresh_sender, video_refresh_receiver) = viewer_video_refresh_channel();
        match Self::spawn_io_thread(self.clone(), round) {
            Ok((thread, start)) => match self.activate_video_refresh_round(
                video_refresh_sender,
                video_refresh_receiver,
                start,
            ) {
                Ok(()) => {
                    **thread_lock = Some(thread);
                    Ok(true)
                }
                Err(err) => {
                    if thread.join().is_err() {
                        log::error!(
                            "outgoing viewer I/O worker terminated by panic before initial publication"
                        );
                    }
                    self.connection_round_owner.finish(round);
                    Err(err)
                }
            },
            Err(err) => {
                self.connection_round_owner.finish(round);
                Err(err)
            }
        }
    }

    pub fn start_io_thread(&self) -> std::io::Result<bool> {
        let mut thread_lock = self.thread.lock().unwrap();
        self.start_io_thread_with_lock(&mut thread_lock)
    }

    /// R-S13/A3 (prompt-before-keying): set the connect-time password entered into the
    /// pre-keying `connect-password-prompt` dialog, then reconnect. The reconnect feeds the
    /// password to the CPace handshake via `get_connect_password` -> `key_initiator`;
    /// `remember` flows to the lch so a successful onboarding persists the PRS (A2). This is
    /// how a bare-ID first connect to a not-yet-remembered peer provides its password.
    pub fn set_connect_password_and_reconnect(
        &self,
        prompt_round: u64,
        password: String,
        remember: bool,
    ) -> bool {
        self.again.lock().unwrap().take();
        if self.is_port_forward() {
            // Each program logs in with a connection of its own. A restart would end those that run, and wait for
            // a thread that ends only with the window.
            if !self.connection_round_owner.waits_for_credential(prompt_round) {
                return false;
            }
            self.keep_entered_password(password, remember);
            self.connection_round_owner.credential_is_there();
            return true;
        }
        self.reconnect_with_credential(Some((prompt_round, password, remember)), None)
    }

    fn keep_entered_password(&self, password: String, remember: bool) {
        let mut lc = self.lc.write().unwrap();
        lc.connect_password = password;
        lc.refused_prs.clear();
        lc.lost_proofs = Default::default();
        lc.remember = remember;
    }

    pub fn login(&self, password: String, remember: bool) {
        self.send(Data::Login((password, remember)));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn request_rdp_launch(&self) -> ResultType<RdpLaunchRequest> {
        if !self.is_rdp() {
            bail!("RDP launch requests require their RDP session");
        }
        // The bridge worker waits for the owning async manager's admission result.
        let (completed, result) = std::sync::mpsc::sync_channel(1);
        self.try_send(Data::RequestRdpLaunch(RdpLaunchCommand { completed }))?;
        match result.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(anyhow!(
                "RDP launch request outcome is not yet known; the request may still be admitted"
            )),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(anyhow!("RDP launch request outcome is unavailable"))
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn handle_rdp_launch_request(
        &self,
        request: RdpLaunchCommand,
        supervisor: &PortForwardSupervisorOwner,
    ) {
        let result = if self.is_rdp() {
            supervisor.launch_rdp(0).await.map_err(|err| anyhow!(err))
        } else {
            Err(anyhow!("RDP launch requests require their RDP session"))
        };
        if let Err(err) = request.completed.try_send(result) {
            log::debug!("RDP launch request result could not be delivered: {err}");
        }
    }

    pub fn close(&self) {
        // Serialize retirement with sender publication and worker-gate release. Activation
        // therefore completes wholly before retirement or observes the retired flag and never
        // releases its worker.
        let mut video_refresh_sender = self.video_refresh_sender.write().unwrap();
        self.connection_round_owner.retire();
        self.close_requested.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        *video_refresh_sender = None;
        drop(video_refresh_sender);
        self.send(Data::Close);
    }

    /// Retire the session and wait until its exact I/O worker (and therefore all of that worker's
    /// owned media children) has completed. Holding the worker slot across close+join prevents an
    /// initial start or reconnect from crossing final owner teardown.
    pub fn close_and_join(&self) -> bool {
        let mut thread_lock = self.thread.lock().unwrap();
        self.close();
        let Some(thread) = thread_lock.take() else {
            return false;
        };
        if thread.join().is_err() {
            log::error!("outgoing viewer I/O worker terminated by panic during final teardown");
        }
        true
    }

    fn try_auto_start_job_str(is_reconnected: bool, job_str: &str) -> Option<String> {
        if is_reconnected {
            let job_str = job_str.trim();
            if let Some(stripped) = job_str.strip_suffix('}') {
                format!(r#"{},"auto_start": true}}"#, stripped).into()
            } else {
                // unreachable in normal cases
                log::warn!("a saved transfer job is not an object, auto start is ignored on flutter");
                Some(job_str.to_owned())
            }
        } else {
            None
        }
    }

    pub fn load_last_jobs(&self) {
        self.clear_all_jobs();
        let pc = match PeerConfig::load(&self.get_id()) {
            Ok(config) => config,
            Err(err) => {
                log::error!("Saved transfers were not restored: {err}");
                return;
            }
        };
        if pc.transfer.write_jobs.is_empty() && pc.transfer.read_jobs.is_empty() {
            // no last jobs
            return;
        }
        let reconnect_count_thr = if cfg!(feature = "flutter") { 0 } else { 1 };
        let is_reconnected = self.reconnect_count.load(Ordering::SeqCst) > reconnect_count_thr;
        if is_reconnected {
            // They go on under the numbers that they have.
            for job in pc.transfer.read_jobs.iter().chain(&pc.transfer.write_jobs) {
                if let Ok(job) = serde_json::from_str::<hbb_common::fs::TransferJobMeta>(job) {
                    hbb_common::fs::keep_job_id(job.id);
                }
            }
        }
        // TODO: can add a confirm dialog
        let mut cnt = 1;
        for job_str in pc.transfer.read_jobs.iter() {
            if !job_str.is_empty() {
                self.load_last_job(
                    cnt,
                    Self::try_auto_start_job_str(is_reconnected, job_str)
                        .as_deref()
                        .unwrap_or(job_str),
                    is_reconnected,
                );
                cnt += 1;
                log::info!("restored a saved upload");
            }
        }
        for job_str in pc.transfer.write_jobs.iter() {
            if !job_str.is_empty() {
                self.load_last_job(
                    cnt,
                    Self::try_auto_start_job_str(is_reconnected, job_str)
                        .as_deref()
                        .unwrap_or(job_str),
                    is_reconnected,
                );
                cnt += 1;
                log::info!("restored a saved download");
            }
        }
        self.update_transfer_list();
    }

    // R-S18 / R-X9: elevate_direct (peer-triggered UAC elevation) + elevate_with_logon (peer OS creds) are both excised.

    fn set_custom_resolution(&self, display: &SwitchDisplay) {
        if display.width == display.original_resolution.width
            && display.height == display.original_resolution.height
        {
            self.lc
                .write()
                .unwrap()
                .set_custom_resolution(display.display, None);
        } else {
            let last_change_display = self.last_change_display.lock().unwrap();
            if last_change_display.display == display.display {
                let wh = if last_change_display.is_the_same_record(
                    display.display,
                    display.width,
                    display.height,
                ) {
                    Some((display.width, display.height))
                } else {
                    // display origin is changed, or some other events.
                    None
                };
                self.lc
                    .write()
                    .unwrap()
                    .set_custom_resolution(display.display, wh);
            }
        }
    }

    #[inline]
    pub fn handle_peer_switch_display(&self, display: &SwitchDisplay) {
        self.ui_handler.switch_display(display);
        self.set_custom_resolution(display);
    }

    #[inline]
    pub fn change_resolution(&self, display: i32, width: i32, height: i32) {
        *self.last_change_display.lock().unwrap() =
            ChangeDisplayRecord::new(display, width, height);
        self.do_change_resolution(display, width, height);
    }

    #[inline]
    fn try_change_init_resolution(&self, display: i32) {
        let Some((w, h)) = self.lc.read().unwrap().get_custom_resolution(display) else {
            return;
        };
        self.change_resolution(display, w, h);
    }

    fn do_change_resolution(&self, display: i32, width: i32, height: i32) {
        let mut misc = Misc::new();
        let resolution = Resolution {
            width,
            height,
            ..Default::default()
        };
        if crate::common::is_support_multi_ui_session_num(self.lc.read().unwrap().version) {
            misc.set_change_display_resolution(DisplayResolution {
                display,
                resolution: Some(resolution).into(),
                ..Default::default()
            });
        } else {
            misc.set_change_resolution(resolution);
        }
        let mut msg = Message::new();
        msg.set_misc(misc);
        self.send(Data::Message(msg));
    }

    #[inline]
    pub fn request_voice_call(&self) {
        #[cfg(target_os = "linux")]
        std::thread::spawn(crate::ipc::start_pa);
        self.send(Data::NewVoiceCall);
    }

    #[inline]
    pub fn close_voice_call(&self) {
        self.send(Data::CloseVoiceCall);
    }

    pub fn send_selected_session_id(&self, sid: String) {
        if let Ok(sid) = sid.parse::<u32>() {
            self.lc.write().unwrap().selected_windows_session_id = Some(sid);
            let mut misc = Misc::new();
            misc.set_selected_sid(sid);
            let mut msg = Message::new();
            msg.set_misc(misc);
            self.send(Data::Message(msg));
            let pi = self.lc.read().unwrap().peer_info.clone();
            if let Some(pi) = pi {
                if pi.windows_sessions.current_sid == sid {
                    if self.is_file_transfer() {
                        // Same Windows-only "no console user" semantics as handle_peer_info: a unix
                        // peer serves file transfer at service privilege, so only an empty console
                        // user on a Windows peer blocks it.
                        let peer_is_windows =
                            pi.platform == hbb_common::whoami::Platform::Windows.to_string();
                        if peer_is_windows && pi.username.is_empty() {
                            self.on_error(
                                "No active console user logged on, please connect and logon first.",
                            );
                        } else {
                            #[cfg(not(feature = "flutter"))]
                            {
                                let remote_dir = self.get_option("remote_dir".to_string());
                                let show_hidden =
                                    !self.get_option("remote_show_hidden".to_string()).is_empty();
                                if let Err(err) = self.read_remote_dir(remote_dir, show_hidden) {
                                    self.on_error(&format!(
                                        "failed to request the remote directory: {err}"
                                    ));
                                }
                            }
                        }
                    } else if !self.is_terminal() {
                        self.msgbox(
                            "success",
                            "Successful",
                            "Connected, waiting for image...",
                            "",
                        );
                    }
                }
            }
        } else {
            log::error!("selected invalid sid: {}", sid);
        }
    }

    #[inline]
    pub fn request_init_msgs(&self, display: usize) {
        self.send_message_query(display);
    }

    fn send_message_query(&self, display: usize) {
        let mut misc = Misc::new();
        misc.set_message_query(MessageQuery {
            switch_display: display as _,
            ..Default::default()
        });
        let mut msg = Message::new();
        msg.set_misc(misc);
        self.send(Data::Message(msg));
    }

    pub fn get_conn_token(&self) -> Option<String> {
        self.lc.read().unwrap().get_conn_token()
    }
}

pub trait InvokeUiSession: Send + Sync + Clone + 'static + Sized + Default {
    fn set_cursor_data(&self, cd: CursorData);
    fn set_cursor_id(&self, id: String);
    fn set_cursor_position(&self, cp: CursorPosition);
    fn set_display(&self, x: i32, y: i32, w: i32, h: i32, cursor_embedded: bool, scale: f64);
    fn switch_display(&self, display: &SwitchDisplay);
    fn bind_initial_display_owner(
        &self,
        current_display: i32,
        display_count: usize,
    ) -> ResultType<()>;
    fn set_peer_info(&self, peer_info: &PeerInfo); // flutter
    fn set_displays(&self, displays: &Vec<DisplayInfo>);
    fn set_platform_additions(&self, data: &str);
    fn on_connected(&self, conn_type: ConnType);
    fn update_privacy_mode(&self);
    fn set_permission(&self, name: &str, value: bool);
    fn close_success(&self);
    fn update_quality_status(&self, qs: QualityStatus);
    fn set_connection_type(&self, stream_type: &str);
    fn job_error(&self, id: i32, err: String, file_num: i32);
    fn job_done(&self, id: i32, file_num: i32);
    /// Something the user should know about a job that ends now.
    fn job_note(&self, _id: i32, _note: &str) {}
    fn clear_all_jobs(&self);
    fn new_message(&self, msg: String);
    fn update_transfer_list(&self);
    fn load_last_job(&self, cnt: i32, job_json: &str, auto_start: bool);
    fn update_folder_files(
        &self,
        id: i32,
        entries: &Vec<FileEntry>,
        path: String,
        is_local: bool,
        // There are more files than these.
        more: bool,
    );
    /// The number and the size of the files of a transfer, as far as they are `complete`.
    fn update_job_totals(&self, id: i32, files: usize, size: u64, complete: bool);
    fn confirm_delete_files(&self, id: i32, i: i32, name: String);
    fn override_file_confirm(
        &self,
        id: i32,
        file_num: i32,
        to: String,
        is_upload: bool,
    );
    fn update_block_input_state(&self, on: bool);
    fn job_progress(&self, id: i32, file_num: i32, speed: f64, finished_size: f64);
    fn adapt_size(&self);
    /// Fails if a window has no memory to show it.
    fn on_rgba(&self, display: usize, rgba: &mut scrap::ImageRgb) -> scrap::Result<()>;
    /// Whether no window has taken the last picture of this display yet.
    fn picture_waits(&self, _display: usize) -> bool { false }
    fn msgbox(&self, msgtype: &str, title: &str, text: &str, link: &str, retry: bool);
    fn connect_password_prompt(&self, text: &str, prompt_round: u64) {
        let _ = prompt_round;
        self.msgbox(
            "connect-password-prompt",
            "Password Required",
            text,
            "",
            false,
        );
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn clipboard(&self, content: String);
    fn cancel_msgbox(&self, tag: &str);
    // R-X9 (slices 2-4): `portable_service_running` (the viewer-side portable-service
    // status callback for the excised proto field 20) is removed from the Interface.
    /// The remote computer has not answered for so many seconds, or answers again.
    fn show_silence(&self, _seconds: Option<u32>) {}
    /// Why this display gets no new picture, on the display itself. `None`: it has one.
    fn picture_note(&self, _display: usize, _note: Option<&str>) {}
    /// A short hint that goes away by itself.
    fn toast(&self, _text: &str) {}
    fn on_voice_call_started(&self);
    fn on_voice_call_closed(&self, reason: &str);
    fn on_voice_call_waiting(&self);
    fn on_voice_call_incoming(&self);
    fn set_multiple_windows_session(&self, sessions: Vec<WindowsSession>);
    fn set_current_display(&self, disp_idx: i32);
    #[cfg(feature = "flutter")]
    fn is_multi_ui_session(&self) -> bool;
    fn update_record_status(&self, status: crate::client::recording::RecordingStatus);
    fn update_empty_dirs(&self, _res: ReadEmptyDirsResponse) {}
    fn folder_error(&self, _folder: &str, _error: &str) {}
    fn handle_screenshot_resp(
        &self,
        sid: String,
        request_id: String,
        data: Option<bytes::Bytes>,
        msg: String,
    );
    /// Returns what the response counts until the window has dealt with it.
    fn handle_terminal_response(&self, response: TerminalResponse) -> u64;
}

impl<T: InvokeUiSession> Deref for Session<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.ui_handler
    }
}

impl<T: InvokeUiSession> DerefMut for Session<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ui_handler
    }
}

impl<T: InvokeUiSession> FileManager for Session<T> {}

/// Before somebody has logged on, a Windows computer has no user whose files these could be: its login screen belongs to the
/// system. Everywhere else, files are served without that. A peer that lies about its system keeps only itself waiting.
pub(crate) fn waits_for_logon(pi: &PeerInfo) -> bool {
    pi.platform == hbb_common::whoami::Platform::Windows.to_string()
        && pi.username.is_empty() && pi.windows_sessions.sessions.is_empty()
}

#[async_trait]
impl<T: InvokeUiSession> Interface for Session<T> {
    fn get_lch(&self) -> Arc<RwLock<LoginConfigHandler>> {
        return self.lc.clone();
    }

    fn send(&self, data: Data) {
        let Some(sender) = self.sender.read().unwrap().as_ref().cloned() else {
            log::debug!("viewer command rejected because no connection round is published");
            return;
        };
        if let Err(err) = sender.send(data) {
            match err {
                ViewerCommandAdmissionError::Failed(_) => {
                    log::error!("viewer command admission failed and retired its round: {err}")
                }
                ViewerCommandAdmissionError::Closed | ViewerCommandAdmissionError::ReceiverGone => {
                    log::debug!("viewer command rejected after its connection round retired: {err}")
                }
            }
        }
    }

    fn try_send(&self, data: Data) -> ResultType<()> {
        let sender = self
            .sender
            .read()
            .unwrap()
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow!("no active viewer connection round"))?;
        sender.send(data).map_err(|err| anyhow!(err.to_string()))
    }

    fn require_credential_replacement(&self) -> Option<u64> {
        self.connection_round_owner.require_credential_replacement()
    }

    fn connect_password_prompt(&self, text: &str, prompt_round: u64) {
        self.ui_handler
            .connect_password_prompt(text, prompt_round);
    }

    fn msgbox(&self, msgtype: &str, title: &str, text: &str, link: &str) {
        self.ui_handler.msgbox(msgtype, title, text, link, false);
    }

    fn connection_error(&self, text: &str, passes: bool) {
        self.ui_handler.msgbox("error", "Connection Error", text, "", passes);
    }

    fn handle_login_error(&self, err: &str) -> bool {
        handle_login_error(err, self)
    }

    fn set_multiple_windows_session(&self, sessions: Vec<WindowsSession>) {
        self.ui_handler.set_multiple_windows_session(sessions);
    }

    fn handle_peer_info(&self, mut pi: PeerInfo) {
        log::debug!(
            "peer info: platform={}, version={}, displays={}, current_display={}, windows_sessions={}",
            hbb_common::log_field(&pi.platform),
            hbb_common::log_field(&pi.version),
            pi.displays.len(),
            pi.current_display,
            pi.windows_sessions.sessions.len()
        );
        self.lc.write().unwrap().peer_info = Some(pi.clone());
        if pi.current_display as usize >= pi.displays.len() {
            pi.current_display = 0;
        }
        if get_version_number(&pi.version) < get_version_number("1.1.10") {
            self.set_permission("restart", false);
        }
        if self.is_file_transfer() {
            if waits_for_logon(&pi) {
                // After a restart, somebody is logged on soon. The transfers go on then, and nothing asks for a click.
                self.connection_error("No active console user logged on, please connect and logon first.", true);
                return;
            }
        } else if !self.is_port_forward() && !self.is_terminal() {
            // Without a display the login has already ended.
            let Some(current) = pi.displays.get(pi.current_display as usize) else { return };
            self.try_change_init_resolution(pi.current_display);
            self.set_display(
                current.x,
                current.y,
                current.width,
                current.height,
                current.cursor_embedded,
                current.scale,
            );
        }
        self.update_privacy_mode();
        // Clear audit_guid when connection is established successfully
        *self.audit_guid.lock().unwrap() = String::new();
        *self.last_audit_note.lock().unwrap() = String::new();
        // Save recent peers, then push event to flutter. So flutter can refresh peer page.
        self.lc.write().unwrap().handle_peer_info(&pi);
        self.set_peer_info(&pi);
        if self.is_file_transfer() {
            self.close_success();
        } else if !self.is_port_forward() && !self.is_terminal() {
            self.msgbox(
                "success",
                "Successful",
                "Connected, waiting for image...",
                "",
            );
        }
        self.on_connected(self.lc.read().unwrap().conn_type);
        // For the menu of the icon in the taskbar, which the installed program has. It opens such a file.
        #[cfg(windows)]
        if !hbb_common::config::keeps_nothing() {
            let name = hbb_common::direct_address::to_file_name(&self.get_id());
            let extension = crate::get_app_name().to_lowercase();
            let path = std::env::temp_dir().join(format!("{name}.{extension}"));
            let marker_ready = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => true,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => true,
                Err(err) => {
                    log::warn!("Failed to create recent connection marker: {err}");
                    false
                }
            };
            if marker_ready {
                if let Some(path) = path.to_str() {
                    crate::platform::windows::add_recent_document(&path);
                }
            }
        }
        if !pi.windows_sessions.sessions.is_empty() {
            let selected = self
                .lc
                .read()
                .unwrap()
                .selected_windows_session_id
                .to_owned();
            if selected == Some(pi.windows_sessions.current_sid) {
                self.send_selected_session_id(pi.windows_sessions.current_sid.to_string());
            } else {
                self.set_multiple_windows_session(pi.windows_sessions.sessions.clone());
            }
        }
    }

    fn get_connect_password(&self) -> String {
        // R-S16: the live connect-time password feeding the CPace PRS at `Client::start`.
        // Prefer the password entered for the current prompt; otherwise use the explicit
        // construction-time session password. Stored CPace PRSs are selected separately.
        let cp = self.lc.read().unwrap().connect_password.clone();
        if !cp.is_empty() {
            cp
        } else {
            self.password.clone()
        }
    }

    async fn handle_login_from_ui(&self, password: String, remember: bool, peer: &mut Stream) {
        handle_login_from_ui(self.lc.clone(), password, remember, peer).await;
    }

    async fn handle_test_delay(&self, t: TestDelay, peer: &mut Stream) {
        if !t.from_client {
            self.update_quality_status(QualityStatus {
                delay: Some(t.last_delay as _),
                target_bitrate: Some(t.target_bitrate as _),
                ..Default::default()
            });
            handle_test_delay(t, peer).await;
        }
    }

    fn swap_modifier_mouse(&self, msg: &mut hbb_common::protos::message::MouseEvent) {
        let allow_swap_key = self.get_toggle_option("allow_swap_key".to_string());
        if allow_swap_key {
            msg.modifiers = msg
                .modifiers
                .iter()
                .map(|ck| {
                    let ck = ck.enum_value_or_default();
                    let ck = match ck {
                        ControlKey::Control => ControlKey::Meta,
                        ControlKey::Meta => ControlKey::Control,
                        ControlKey::RControl => ControlKey::Meta,
                        ControlKey::RWin => ControlKey::Control,
                        _ => ck,
                    };
                    hbb_common::protobuf::EnumOrUnknown::new(ck)
                })
                .collect();
        };
    }
}

impl<T: InvokeUiSession> Session<T> {
    pub fn lock_screen(&self) {
        self.send_key_event(&crate::keyboard::client::event_lock_screen());
    }
    pub fn ctrl_alt_del(&self) {
        self.send_key_event(&crate::keyboard::client::event_ctrl_alt_del());
    }
}

pub(crate) fn io_loop<T: InvokeUiSession>(
    handler: Session<T>,
    round: u64,
    video_refresh_receiver: ViewerVideoRefreshReceiver,
) {
    let lc = handler.lc.clone();
    let saved = match run_io_runtime(handler, round, video_refresh_receiver) {
        Ok(Some(transfer)) => lc.write().unwrap().save_transfer(transfer),
        Ok(None) => Ok(()),
        Err(err) => Err(err),
    };
    if let Err(err) = saved {
        log::error!("Failed to save file-transfer checkpoint: {err}");
    }
}

#[tokio::main(flavor = "current_thread")]
async fn run_io_runtime<T: InvokeUiSession>(
    handler: Session<T>,
    round: u64,
    video_refresh_receiver: ViewerVideoRefreshReceiver,
) -> ResultType<Option<hbb_common::config::TransferSerde>> {
    let (sender, mut receiver) = viewer_command_channel();
    *handler.sender.write().unwrap() = Some(sender.clone());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if handler.is_port_forward() {
        let supervisor = match PortForwardSupervisorOwner::start(handler.clone()) {
            Ok(supervisor) => supervisor,
            Err(err) => {
                handler.on_error(&err);
                return Ok(None);
            }
        };

        if handler.is_rdp() {
            let port = handler
                .get_option("rdp_port".to_owned())
                .parse::<i32>()
                .unwrap_or(3389);
            log::info!("Remote rdp port: {}", port);
            if let Err(err) = supervisor
                .add(PortForwardMappingSpec {
                    port: 0,
                    remote_host: "localhost".to_owned(),
                    remote_port: port,
                })
                .await
            {
                handler.on_error(&err);
            } else {
                loop {
                    match receiver.recv().await {
                        Some(Ok(Data::RequestRdpLaunch(request))) => {
                            handler.handle_rdp_launch_request(request, &supervisor).await;
                        }
                        Some(Ok(Data::Close)) | None => break,
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            let err = format!("viewer command channel failed: {err}");
                            log::error!("{err}");
                            handler.on_error(&err);
                            break;
                        }
                    }
                }
            }
        } else {
            start_saved_port_forwards(&handler, &supervisor).await;
            loop {
                match receiver.recv().await {
                    Some(Ok(Data::SavedPortForward(request))) => {
                        let result = handler
                            .apply_saved_port_forward(request.change, &supervisor)
                            .await;
                        if let Err(err) = request.completed.try_send(result) {
                            log::debug!("tunnel setting result could not be delivered: {err}");
                        }
                    }
                    Some(Ok(Data::Close)) | None => {
                        break;
                    }
                    Some(Ok(_)) => {
                        log::warn!("ignoring non-lifecycle command in port-forward manager");
                    }
                    Some(Err(err)) => {
                        let err = format!("viewer command channel failed: {err}");
                        log::error!("{err}");
                        handler.on_error(&err);
                        break;
                    }
                }
            }
        }
        if let Err(err) = supervisor.close_and_join().await {
            handler.on_error(&err);
        }
        return Ok(None);
    }
    let mut remote = Remote::new(handler, receiver, sender, video_refresh_receiver);
    remote.io_loop(round).await;
    remote.transfer_checkpoint()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub struct SavedPortForwardRequest {
    change: SavedPortForwardChange,
    completed: std::sync::mpsc::SyncSender<ResultType<()>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum SavedPortForwardChange {
    Add((i32, String, i32)),
    Remove(i32),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl SavedPortForwardRequest {
    pub(crate) fn payload_bytes(&self) -> usize {
        match &self.change {
            SavedPortForwardChange::Add((_, host, _)) => host.len(),
            SavedPortForwardChange::Remove(_) => 0,
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub struct RdpLaunchCommand {
    completed: std::sync::mpsc::SyncSender<ResultType<RdpLaunchRequest>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct OwnedPortForwardMapping {
    spec: PortForwardMappingSpec,
    control: PortForwardControl,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, PartialEq, Eq)]
struct PortForwardMappingSpec {
    port: i32,
    remote_host: String,
    remote_port: i32,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl From<(i32, String, i32)> for PortForwardMappingSpec {
    fn from((port, remote_host, remote_port): (i32, String, i32)) -> Self {
        Self {
            port,
            remote_host,
            remote_port,
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum PortForwardSupervisorCommand {
    Add {
        mapping: PortForwardMappingSpec,
        completed: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    Remove {
        port: i32,
        completed: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    LaunchRdp {
        port: i32,
        completed: tokio::sync::oneshot::Sender<Result<RdpLaunchRequest, String>>,
    },
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PortForwardSupervisorOwner {
    commands: Option<mpsc::Sender<PortForwardSupervisorCommand>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PortForwardSupervisorOwner {
    fn start<T: InvokeUiSession>(handler: Session<T>) -> Result<Self, String> {
        ensure_port_forward_owner_reaper();
        let (commands, receiver) =
            mpsc::channel::<PortForwardSupervisorCommand>(MAX_OWNED_PORT_FORWARD_MAPPINGS);
        let (started, startup) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("rustdesk-port-forward-owner".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = started.send(Err(format!(
                            "Failed to create port-forward owner runtime: {err}"
                        )));
                        return;
                    }
                };
                if started.send(Ok(())).is_err() {
                    return;
                }
                runtime.block_on(run_port_forward_supervisor(handler, receiver));
            })
            .map_err(|err| format!("Failed to start port-forward owner thread: {err}"))?;

        match startup.recv() {
            Ok(Ok(())) => Ok(Self {
                commands: Some(commands),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                reap_port_forward_supervisor(thread);
                Err(err)
            }
            Err(err) => {
                reap_port_forward_supervisor(thread);
                Err(format!("Port-forward owner startup failed: {err}"))
            }
        }
    }

    async fn add(&self, mapping: PortForwardMappingSpec) -> Result<(), String> {
        let (completed, result) = tokio::sync::oneshot::channel();
        self.sender()?
            .send(PortForwardSupervisorCommand::Add { mapping, completed })
            .await
            .map_err(|_| "Port-forward supervisor is closed".to_owned())?;
        result
            .await
            .map_err(|_| "Port-forward supervisor dropped an add result".to_owned())?
    }

    async fn remove(&self, port: i32) -> Result<(), String> {
        let (completed, result) = tokio::sync::oneshot::channel();
        self.sender()?
            .send(PortForwardSupervisorCommand::Remove { port, completed })
            .await
            .map_err(|_| "Port-forward supervisor is closed".to_owned())?;
        result
            .await
            .map_err(|_| "Port-forward supervisor dropped a remove result".to_owned())?
    }

    async fn launch_rdp(&self, port: i32) -> Result<RdpLaunchRequest, String> {
        let (completed, result) = tokio::sync::oneshot::channel();
        self.sender()?
            .send(PortForwardSupervisorCommand::LaunchRdp { port, completed })
            .await
            .map_err(|_| "Port-forward supervisor is closed".to_owned())?;
        result
            .await
            .map_err(|_| "Port-forward supervisor dropped an RDP result".to_owned())?
    }

    fn sender(&self) -> Result<&mpsc::Sender<PortForwardSupervisorCommand>, String> {
        self.commands
            .as_ref()
            .ok_or_else(|| "Port-forward supervisor is closed".to_owned())
    }

    async fn close_and_join(mut self) -> Result<(), String> {
        self.commands.take();
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        join_port_forward_supervisor_off_runtime(thread).await
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for PortForwardSupervisorOwner {
    fn drop(&mut self) {
        self.commands.take();
        let Some(thread) = self.thread.take() else {
            return;
        };
        reap_port_forward_supervisor(thread);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl OwnedPortForwardMapping {
    fn request_close(&self) {
        self.control.close();
    }

    async fn wait(self) {
        if let Err(err) = self.task.await {
            log::error!("port-forward mapping task failed while draining: {}", err);
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn ensure_mapping_capacity<T>(mappings: &HashMap<i32, T>, port: i32) -> Result<(), String> {
    if !mappings.contains_key(&port) && mappings.len() >= MAX_OWNED_PORT_FORWARD_MAPPINGS {
        return Err(format!(
            "Port-forward mapping limit ({MAX_OWNED_PORT_FORWARD_MAPPINGS}) reached"
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn add_owned_port_forward<T: InvokeUiSession>(
    mappings: &mut HashMap<i32, OwnedPortForwardMapping>,
    handler: &Session<T>,
    mapping: PortForwardMappingSpec,
) -> Result<(), String> {
    let port = mapping.port;
    let valid_local_port = if handler.is_rdp() {
        port == 0
    } else {
        (1..=u16::MAX as i32).contains(&port)
    };
    if !valid_local_port {
        return Err("Invalid local port-forward port".to_owned());
    }
    PortForwardTarget::new(mapping.remote_host.clone(), mapping.remote_port)
        .map_err(|err| err.to_string())?;
    ensure_mapping_capacity(mappings, port)?;
    if mappings
        .get(&port)
        .is_some_and(|existing| existing.spec == mapping && !existing.task.is_finished())
    {
        return Ok(());
    }
    drain_replaced_port_forward(mappings, port).await;
    let process_permit = PortForwardMappingPermit::try_acquire()?;
    let listener = PreparedPortForwardListener::bind(
        port,
        mapping.remote_host.clone(),
        mapping.remote_port,
    )
    .await
    .map_err(|err| err.to_string())?;
    let (control, mapping_receiver) = port_forward_control();
    let mapping_handler = handler.clone();
    let task = tokio::spawn(async move {
        start_admitted_port_forward(
            mapping_handler,
            port,
            mapping_receiver,
            process_permit,
            listener,
        )
        .await;
    });
    mappings.insert(
        port,
        OwnedPortForwardMapping {
            spec: mapping,
            control,
            task,
        },
    );
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn remove_owned_port_forward(
    mappings: &mut HashMap<i32, OwnedPortForwardMapping>,
    port: i32,
) {
    if let Some(mapping) = mappings.remove(&port) {
        mapping.request_close();
        mapping.wait().await;
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn drain_replaced_port_forward(
    mappings: &mut HashMap<i32, OwnedPortForwardMapping>,
    port: i32,
) {
    if let Some(previous) = mappings.remove(&port) {
        previous.request_close();
        previous.wait().await;
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn drain_owned_port_forwards(mappings: &mut HashMap<i32, OwnedPortForwardMapping>) {
    for mapping in mappings.values() {
        mapping.request_close();
    }
    for (_, mapping) in mappings.drain() {
        mapping.wait().await;
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn run_port_forward_supervisor<T: InvokeUiSession>(
    handler: Session<T>,
    mut commands: mpsc::Receiver<PortForwardSupervisorCommand>,
) {
    let mut mappings = HashMap::<i32, OwnedPortForwardMapping>::new();
    while let Some(command) = commands.recv().await {
        reap_finished_port_forwards(&mut mappings).await;
        match command {
            PortForwardSupervisorCommand::Add { mapping, completed } => {
                let result = add_owned_port_forward(&mut mappings, &handler, mapping).await;
                if completed.send(result).is_err() {
                    log::debug!("port-forward add requester closed before completion");
                }
            }
            PortForwardSupervisorCommand::Remove { port, completed } => {
                remove_owned_port_forward(&mut mappings, port).await;
                if completed.send(Ok(())).is_err() {
                    log::debug!("port-forward remove requester closed before completion");
                }
            }
            PortForwardSupervisorCommand::LaunchRdp { port, completed } => {
                let result = mappings
                    .get(&port)
                    .ok_or_else(|| format!("Port-forward mapping {port} is not active"))
                    .and_then(|mapping| mapping.control.launch_rdp());
                if completed.send(result).is_err() {
                    log::debug!("port-forward RDP requester closed before completion");
                }
            }
        }
    }
    drain_owned_port_forwards(&mut mappings).await;
}

/// One tunnel that cannot start keeps none of the others back.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn start_saved_port_forwards<T: InvokeUiSession>(
    handler: &Session<T>,
    supervisor: &PortForwardSupervisorOwner,
) {
    let pfs = {
        let lc = handler.lc.read().unwrap();
        (lc.port_forwards.len() <= MAX_OWNED_PORT_FORWARD_MAPPINGS)
            .then(|| lc.port_forwards.clone())
    };
    if let Some(pfs) = pfs {
        let mut seen = HashSet::new();
        let duplicates: HashSet<_> = pfs
            .iter()
            .filter_map(|entry| (!seen.insert(entry.0)).then_some(entry.0))
            .collect();
        for d in pfs {
            let port = d.0;
            let result = if duplicates.contains(&port) {
                Err("Duplicate saved tunnel mapping".to_owned())
            } else {
                supervisor.add(d.into()).await
            };
            if let Err(err) = result {
                handler.on_error(&format!(
                    "Failed to start tunnel on local port {port}: {err}"
                ));
            }
        }
    } else {
        handler.on_error(&format!(
            "Saved tunnel mapping limit ({MAX_OWNED_PORT_FORWARD_MAPPINGS}) exceeded"
        ));
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn reap_finished_port_forwards(mappings: &mut HashMap<i32, OwnedPortForwardMapping>) {
    let finished: Vec<i32> = mappings
        .iter()
        .filter_map(|(port, mapping)| mapping.task.is_finished().then_some(*port))
        .collect();
    for port in finished {
        if let Some(mapping) = mappings.remove(&port) {
            mapping.wait().await;
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "ui_session_interface/saved_tunnel_tests.rs"]
mod saved_tunnel_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "ui_session_interface/lost_session_tests.rs"]
mod lost_session_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "ui_session_interface/upload_loop_tests.rs"]
mod upload_loop_tests;

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod port_forward_mapping_tests {
    use super::*;

    fn owned_mapping(finished: Arc<AtomicUsize>) -> OwnedPortForwardMapping {
        let (control, receiver) = port_forward_control();
        let task = tokio::spawn(async move {
            receiver.wait_closed().await;
            finished.fetch_add(1, Ordering::SeqCst);
        });
        OwnedPortForwardMapping {
            spec: (21120, "localhost".to_owned(), 22).into(),
            control,
            task,
        }
    }

    #[test]
    fn configured_and_live_mapping_adds_share_one_capacity_boundary() {
        let mut mappings = HashMap::<i32, ()>::new();
        for port in 1..=MAX_OWNED_PORT_FORWARD_MAPPINGS as i32 {
            ensure_mapping_capacity(&mappings, port)
                .expect("configured mapping within limit must be admitted");
            mappings.insert(port, ());
        }
        assert!(ensure_mapping_capacity(&mappings, 1).is_ok());
        assert!(
            ensure_mapping_capacity(&mappings, MAX_OWNED_PORT_FORWARD_MAPPINGS as i32 + 1).is_err(),
            "live add beyond the same configured-mapping boundary must be rejected"
        );
    }

    #[tokio::test]
    async fn duplicate_replacement_drains_old_mapping_before_returning() {
        let finished = Arc::new(AtomicUsize::new(0));
        let mut mappings = HashMap::new();
        mappings.insert(21120, owned_mapping(finished.clone()));

        drain_replaced_port_forward(&mut mappings, 21120).await;
        assert_eq!(
            finished.load(Ordering::SeqCst),
            1,
            "replacement must not be created before the old mapping drains"
        );
        mappings.insert(21120, owned_mapping(finished.clone()));

        assert_eq!(finished.load(Ordering::SeqCst), 1);
        assert!(mappings.contains_key(&21120));
        drain_owned_port_forwards(&mut mappings).await;
        assert_eq!(finished.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn supervisor_cleanup_signals_all_mappings_before_draining() {
        let finished = Arc::new(AtomicUsize::new(0));
        let mut mappings = HashMap::new();
        mappings.insert(21120, owned_mapping(finished.clone()));
        mappings.insert(21121, owned_mapping(finished.clone()));

        drain_owned_port_forwards(&mut mappings).await;

        assert_eq!(finished.load(Ordering::SeqCst), 2);
        assert!(mappings.is_empty());
    }

    #[test]
    fn outer_owner_drop_closes_and_drains_independent_runtime_mappings() {
        let finished = Arc::new(AtomicUsize::new(0));
        let task_finished = finished.clone();
        let (commands, mut receiver) = mpsc::channel::<PortForwardSupervisorCommand>(1);
        let (drained, completion) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("port-forward-owner-drop-test".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test owner runtime");
                runtime.block_on(async move {
                    let mut mappings = HashMap::new();
                    mappings.insert(21120, owned_mapping(task_finished));
                    while receiver.recv().await.is_some() {}
                    drain_owned_port_forwards(&mut mappings).await;
                    drained.send(()).expect("drain observer");
                });
            })
            .expect("test owner thread");
        let owner = PortForwardSupervisorOwner {
            commands: Some(commands),
            thread: Some(thread),
        };

        drop(owner);
        completion
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("independent owner must drain after outer drop");
        assert_eq!(finished.load(Ordering::SeqCst), 1);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn start_admitted_port_forward<T: InvokeUiSession>(
    handler: Session<T>,
    port: i32,
    receiver: PortForwardControlReceiver,
    mapping_permit: PortForwardMappingPermit,
    listener: PreparedPortForwardListener,
) {
    if let Err(err) = crate::port_forward::listen_admitted(
        handler.get_id(),
        handler.clone(),
        receiver,
        listener,
        &mapping_permit,
    )
    .await
    {
        handler.on_error(&format!("Failed to listen on {}: {}", port, err));
    }
    log::info!("port forward (:{}) exit", port);
}

// R-SV6(a)/R-G4: the free `send_note` (the audit-server POST) is removed — see `Session::send_note`.

#[cfg(all(test, feature = "flutter"))]
mod scroll_direction_tests {
    use super::*;
    use hbb_common::futures::FutureExt;

    #[test]
    fn saved_preference_controls_emitted_scroll_commands() {
        #[cfg(target_os = "android")]
        hbb_common::config::initialize_android_app_dir(
            std::env::var("RUSTDESK_SCROLL_TEST_ROOT").unwrap(),
        ).unwrap();
        let session = Session::<crate::flutter::FlutterHandler>::default();
        let (sender, mut receiver) = viewer_command_channel();
        *session.sender.write().unwrap() = Some(sender);
        let mut mismatches = Vec::new();
        let mut observed = 0;
        for (phase, reversed) in [false, true, false].into_iter().enumerate() {
            session.lc.write().unwrap().get_config().reverse_mouse_wheel =
                if reversed { "Y" } else { "N" }.into();
            assert_eq!(session.get_reverse_mouse_wheel().unwrap(), reversed);
            for mask in [MOUSE_TYPE_WHEEL, MOUSE_TYPE_TRACKPAD, 0] {
                for (x, y) in [(3, 0), (-3, 0), (0, 7), (0, -7), (3, -7), (-3, 7)] {
                    session.send_mouse(mask, x, y, true, true, true, true);
                    let command = receiver.recv().now_or_never().unwrap().unwrap().unwrap();
                    let Data::Message(message) = command else {
                        panic!("unexpected command type");
                    };
                    let Some(message::Union::MouseEvent(event)) = message.union else {
                        panic!("missing emitted mouse event");
                    };
                    assert_eq!(event.mask, mask);
                    assert_eq!(event.modifiers.iter().map(|key| key.enum_value_or_default())
                        .collect::<Vec<_>>(),
                        [ControlKey::Alt, ControlKey::Shift, ControlKey::Control, ControlKey::Meta]);
                    let expected = if reversed && mask != 0 { (-x, -y) } else { (x, y) };
                    if (event.x, event.y) != expected {
                        mismatches.push((phase, mask, (x, y), (event.x, event.y), expected));
                    }
                    observed += 1;
                    assert!(receiver.recv().now_or_never().is_none());
                }
            }
        }
        assert!(session.thread.lock().unwrap().is_none());
        session.sender.write().unwrap().take();
        assert!(receiver.recv().now_or_never().unwrap().unwrap().is_err());
        assert_eq!(observed, 54);
        assert!(mismatches.is_empty(), "scroll direction mismatches: {mismatches:?}");
    }
}

#[cfg(test)]
mod connection_round_ownership_tests {
    use super::*;

    #[cfg(feature = "flutter")]
    #[test]
    fn r_s11ff_retired_owner_never_releases_the_refresh_worker_start_gate() {
        let session = Session::<crate::flutter::FlutterHandler>::default();
        session.close_requested.store(true, Ordering::Release);
        let (sender, receiver) = viewer_video_refresh_channel();
        let closed_round_probe = sender.clone();
        let (thread, start) =
            Session::spawn_io_thread(session.clone(), 1).expect("the gated test worker must spawn");

        let error = session
            .activate_video_refresh_round(sender, receiver, start)
            .expect_err("a retired owner cannot publish a refresh round");
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
        assert!(session.video_refresh_sender.read().unwrap().is_none());
        assert_eq!(
            closed_round_probe.request(ViewerVideoRefreshRequest::All),
            Err(ViewerVideoRefreshAdmissionError::Closed)
        );
        thread
            .join()
            .expect("the unreleased gated worker must exit without entering the I/O loop");
    }

    #[tokio::test]
    async fn explicit_reconnect_cancels_an_exact_connecting_round() {
        let owner = Arc::new(ConnectionRoundOwner::default());
        let close_requested = Arc::new(AtomicBool::new(false));
        let close_notify = Arc::new(tokio::sync::Notify::new());
        let (previous, first_round) = owner.begin().expect("first connection round");
        assert_eq!(previous, ConnectionState::Disconnected);

        let (start_observed, start_wait) = tokio::sync::oneshot::channel();
        let task_owner = owner.clone();
        let task_close_requested = close_requested.clone();
        let task_close_notify = close_notify.clone();
        let first = tokio::spawn(async move {
            task_owner
                .run_start(
                    first_round,
                    &task_close_requested,
                    &task_close_notify,
                    async move {
                        start_observed.send(()).expect("start observer");
                        std::future::pending::<Result<(), ()>>().await
                    },
                )
                .await
        });
        start_wait.await.expect("connecting round reached start");

        let (previous, replacement_round) = owner.begin().expect("replacement round");
        assert_eq!(previous, ConnectionState::Connecting);
        owner.cancel_connecting_start();
        let first_result = tokio::time::timeout(TokioDuration::from_secs(1), first)
            .await
            .expect("connecting round cancellation deadline")
            .expect("connecting round task");
        assert!(first_result.is_none());

        let replacement_result = owner
            .run_start(replacement_round, &close_requested, &close_notify, async {
                Ok::<_, ()>(())
            })
            .await;
        assert_eq!(replacement_result, Some(Ok(())));
        assert!(owner.admit_connected(replacement_round, || ()).is_some());
        assert!(owner.finish(replacement_round));
    }

    #[test]
    fn credential_prompt_revokes_every_generic_reconnect() {
        let owner = ConnectionRoundOwner::default();
        let (_, failed_round) = owner.begin().expect("initial connection round");

        let prompt_round = owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("credential prompt authority");
        assert!(owner.begin().is_none());

        let (_, replacement_round) = owner
            .begin_credential_replacement(prompt_round)
            .expect("one explicit replacement attempt");
        assert!(owner.begin().is_none());
        assert!(owner
            .begin_credential_replacement(prompt_round)
            .is_none());

        assert!(owner.admit_connected(replacement_round, || ()).is_some());
        assert!(owner.begin().is_some());
    }

    #[test]
    fn credential_post_admission_failure_revokes_every_generic_reconnect() {
        let owner = ConnectionRoundOwner::default();
        let (_, failed_round) = owner.begin().expect("initial connection round");
        assert!(owner.admit_connected(failed_round, || ()).is_some());

        let prompt_round = owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("credential prompt authority");
        assert!(owner.begin().is_none());

        let (previous, replacement_round) = owner
            .begin_credential_replacement(prompt_round)
            .expect("one explicit replacement attempt");
        assert_eq!(previous, ConnectionState::Connected);
        assert!(owner.begin().is_none());
        assert!(owner
            .begin_credential_replacement(prompt_round)
            .is_none());

        assert!(owner.admit_connected(replacement_round, || ()).is_some());
        assert!(owner.begin().is_some());
    }

    #[test]
    fn credential_stale_round_cannot_rearm_recovery() {
        let owner = ConnectionRoundOwner::default();
        let (_, failed_round) = owner.begin().expect("initial connection round");
        let prompt_round = owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("current credential failure");
        let (_, replacement_round) = owner
            .begin_credential_replacement(prompt_round)
            .expect("replacement round");

        assert!(owner
            .with_current_establish_error(failed_round, true, |_| ())
            .is_none());
        assert!(owner.admit_connected(replacement_round, || ()).is_some());
        assert!(owner.begin().is_some());
    }

    #[test]
    fn noncredential_replacement_failure_consumes_prompt_authority() {
        let owner = ConnectionRoundOwner::default();
        let (_, failed_round) = owner.begin().expect("initial connection round");
        let prompt_round = owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("current credential failure");
        let (_, replacement_round) = owner
            .begin_credential_replacement(prompt_round)
            .expect("replacement round");

        assert!(owner.finish(replacement_round));
        assert!(owner
            .begin_credential_replacement(prompt_round)
            .is_none());
        assert!(owner.begin().is_some());
    }

    #[test]
    fn credential_failed_replacement_requires_a_fresh_prompt_attempt() {
        let owner = ConnectionRoundOwner::default();
        let (_, failed_round) = owner.begin().expect("initial connection round");
        let first_prompt = owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("initial credential prompt authority");
        let (_, replacement_round) = owner
            .begin_credential_replacement(first_prompt)
            .expect("replacement round");
        let second_prompt = owner
            .with_current_establish_error(replacement_round, true, |prompt| prompt)
            .flatten()
            .expect("replacement credential prompt authority");
        assert_ne!(first_prompt, second_prompt);
        assert!(owner.finish(replacement_round));

        assert!(owner
            .begin_credential_replacement(first_prompt)
            .is_none());
        assert!(owner
            .begin_credential_replacement(second_prompt)
            .is_some());
    }

    #[cfg(feature = "flutter")]
    #[test]
    fn credential_stale_prompt_cannot_mutate_session_or_start_worker() {
        let session = Session::<crate::flutter::FlutterHandler>::default();
        {
            let mut lc = session.lc.write().unwrap();
            lc.connect_password = "current-password".to_owned();
            lc.remember = false;
        }
        let (_, failed_round) = session
            .connection_round_owner
            .begin()
            .expect("initial connection round");
        let stale_prompt = session
            .connection_round_owner
            .with_current_establish_error(failed_round, true, |prompt| prompt)
            .flatten()
            .expect("initial credential prompt authority");
        let (_, replacement_round) = session
            .connection_round_owner
            .begin_credential_replacement(stale_prompt)
            .expect("replacement round");
        let current_prompt = session
            .connection_round_owner
            .with_current_establish_error(replacement_round, true, |prompt| prompt)
            .flatten()
            .expect("replacement credential prompt authority");
        assert_ne!(stale_prompt, current_prompt);
        assert!(session.connection_round_owner.finish(replacement_round));

        assert!(!session.set_connect_password_and_reconnect(
            stale_prompt,
            "stale-password".to_owned(),
            true,
        ));
        let lc = session.lc.read().unwrap();
        assert_eq!(lc.connect_password, "current-password");
        assert!(!lc.remember);
        drop(lc);
        assert_eq!(session.reconnect_count.load(Ordering::Acquire), 0);
        assert!(session.thread.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn stale_start_completion_cannot_publish_success_or_failure() {
        let owner = ConnectionRoundOwner::default();
        let close_requested = AtomicBool::new(false);
        let close_notify = tokio::sync::Notify::new();
        let (_, first_round) = owner.begin().expect("first connection round");

        let completed = owner
            .run_start(first_round, &close_requested, &close_notify, async {
                Ok::<_, ()>(())
            })
            .await;
        assert_eq!(completed, Some(Ok(())));
        let (previous, replacement_round) = owner.begin().expect("replacement round");
        assert_eq!(previous, ConnectionState::Connecting);

        let success_published = AtomicBool::new(false);
        assert!(owner
            .admit_connected(first_round, || {
                success_published.store(true, Ordering::Release)
            })
            .is_none());
        assert!(!success_published.load(Ordering::Acquire));

        let failure_published = AtomicBool::new(false);
        assert!(owner
            .with_current(first_round, || {
                failure_published.store(true, Ordering::Release)
            })
            .is_none());
        assert!(!failure_published.load(Ordering::Acquire));

        assert!(owner.admit_connected(replacement_round, || ()).is_some());
        assert!(owner.finish(replacement_round));
    }

    #[tokio::test]
    async fn cancellation_before_waiter_creation_is_observed_from_round_state() {
        let owner = ConnectionRoundOwner::default();
        let close_requested = AtomicBool::new(false);
        let close_notify = tokio::sync::Notify::new();
        let (_, first_round) = owner.begin().expect("first connection round");
        let (_, replacement_round) = owner.begin().expect("replacement round");
        owner.cancel_connecting_start();

        let result = tokio::time::timeout(
            TokioDuration::from_secs(1),
            owner.run_start(
                first_round,
                &close_requested,
                &close_notify,
                std::future::pending::<Result<(), ()>>(),
            ),
        )
        .await
        .expect("stale pre-registration cancellation deadline");
        assert!(result.is_none());
        assert!(owner.finish(replacement_round));
    }

    #[tokio::test]
    async fn final_retirement_rejects_completed_start_publication() {
        let owner = ConnectionRoundOwner::default();
        let close_requested = AtomicBool::new(false);
        let close_notify = tokio::sync::Notify::new();
        let (_, round) = owner.begin().expect("connection round");

        let completed = owner
            .run_start(round, &close_requested, &close_notify, async {
                Ok::<_, ()>(())
            })
            .await;
        assert_eq!(completed, Some(Ok(())));

        owner.retire();
        close_requested.store(true, Ordering::Release);
        close_notify.notify_waiters();
        let published = AtomicBool::new(false);
        assert!(owner
            .admit_connected(round, || published.store(true, Ordering::Release))
            .is_none());
        assert!(!published.load(Ordering::Acquire));
        assert!(owner.begin().is_none());
    }
}
