#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::keyboard::input_source::{change_input_source, get_cur_session_input_source};
use crate::{
    client::file_trait::FileManager,
    common::{make_fd_to_json, make_vec_fd_to_json},
    flutter::{
        self, session_add, session_add_existed, session_start_, sessions, try_sync_peer_option,
    },
    input::*,
    ui_interface::{self, *},
};
use flutter_rust_bridge::{StreamSink, SyncReturn};
use hbb_common::anyhow::{anyhow, Result};
use hbb_common::{
    bail,
    config::{self, LocalConfig, PeerConfig},
    fs, lazy_static, log,
    rendezvous_proto::ConnType,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex,
    },
    time::SystemTime,
};

// FRB 1.80.1's temporary cbindgen stubs resolve `Dart_Handle` through this module. Re-export
// dart-sys's canonical opaque handle instead of declaring a second, incompatible C pointer type.
pub use dart_sys::Dart_Handle;
pub use crate::password_mutation::PasswordMutationOutcome;
pub use crate::public_port_change::PublicPortChange;
pub use crate::wake_outcome::{WakeAnswer, WakeOutcome};
pub use crate::incoming_recording_status::{RecordingSettingChange, RecordingSettingOutcome};

pub type SessionID = uuid::Uuid;

lazy_static::lazy_static! {
    static ref TEXTURE_RENDER_KEY: Arc<AtomicI32> = Arc::new(AtomicI32::new(0));
    static ref MOBILE_SESSION_ADD_TRANSACTION: Mutex<()> = Mutex::new(());
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[no_mangle]
unsafe extern "C" fn rustdesk_set_mobile_at_rest_storage_key(key: *const u8, len: usize) -> bool {
    if key.is_null() {
        log::error!("Rejected null mobile at-rest storage key");
        return false;
    }
    if len != hbb_common::MOBILE_AT_REST_STORAGE_KEY_LEN {
        log::error!("Rejected mobile at-rest storage key with invalid length: {len}");
        return false;
    }
    let key = std::slice::from_raw_parts(key, len);
    match hbb_common::set_mobile_at_rest_storage_key(key) {
        Ok(()) => true,
        Err(err) => {
            log::error!("Rejected mobile at-rest storage key: {err}");
            false
        }
    }
}

fn initialize(app_dir: &str, custom_client_config: &str) {
    // `APP_DIR` is set in `main_get_data_dir_ios()` on iOS.
    // Android installs its exact Context-owned app directory from MainApplication before any
    // Activity, receiver, or Service can run. Dart is not an authority for that process root.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        *config::APP_DIR.write().unwrap() = app_dir.to_owned();
    }
    #[cfg(target_os = "android")]
    {
        let _ = app_dir;
        if let Err(error) = config::android_app_dir() {
            log::error!("Android app directory was not initialized: {error}");
            return;
        }
    }
    // core_main's load_custom_client does not work for flutter since it is only applied to its load_library in main.c
    if custom_client_config.is_empty() {
        crate::load_custom_client();
    } else {
        crate::read_custom_client(custom_client_config);
    }
    #[cfg(target_os = "android")]
    {
        // flexi_logger can't work when android_logger initialized.
        #[cfg(debug_assertions)]
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Debug) // limit log level
                .with_tag("ffi"), // logs will show under mytag tag
        );
        // Log files go there, and only this call makes the directory known.
        scrap::android::own_storage_dir();
        #[cfg(not(debug_assertions))]
        hbb_common::init_log(false, "");
    }
    #[cfg(target_os = "ios")]
    {
        use hbb_common::env_logger::*;
        init_from_env(Env::default().filter_or(DEFAULT_FILTER_ENV, "debug"));
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = crate::common::global_init();
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        // core_main's init_log does not work for flutter since it is only applied to its load_library in main.c
        hbb_common::init_log(false, "flutter_ffi");
        // The connection manager views nobody.
        if !crate::common::is_cm() {
            crate::clipboard::clipboard_listener::watch();
        }
    }
}

#[inline]
pub fn start_global_event_stream(s: StreamSink<String>, app_type: String) -> Result<()> {
    super::flutter::start_global_event_stream(s, app_type)
}

#[inline]
pub fn stop_global_event_stream(app_type: String) {
    super::flutter::stop_global_event_stream(app_type)
}
pub enum EventToUI {
    Event(String),
    Rgba(usize, u64),              // (display, exact publication)
    Texture(usize),                // display
    CursorPosition(i32, i32, u64), // (x, y, exact publication)
    CursorData(String, u64, i32, i32, i32, i32, Vec<u8>, u64),
    // (id, revision, hotx, hoty, width, height, rgba, exact publication)
    CursorId(String, u64, u64),     // (id, revision, exact publication)
    CursorUnavailable(String, u64), // (id, exact publication)
}

// This function is only used to count the number of control sessions.
pub fn peer_get_sessions_count(id: String, conn_type: i32) -> SyncReturn<usize> {
    let conn_type = if conn_type == ConnType::VIEW_CAMERA as i32 {
        ConnType::VIEW_CAMERA
    } else if conn_type == ConnType::FILE_TRANSFER as i32 {
        ConnType::FILE_TRANSFER
    } else if conn_type == ConnType::PORT_FORWARD as i32 {
        ConnType::PORT_FORWARD
    } else if conn_type == ConnType::RDP as i32 {
        ConnType::RDP
    } else if conn_type == ConnType::TERMINAL as i32 {
        ConnType::TERMINAL
    } else {
        ConnType::DEFAULT_CONN
    };
    SyncReturn(sessions::get_session_count(id, conn_type))
}

pub fn session_add_existed_sync(
    id: String,
    session_id: SessionID,
    client_owner_id: SessionID,
    displays: Vec<i32>,
    is_view_camera: bool,
) -> SyncReturn<String> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return SyncReturn("Existing-session attachment is unavailable on mobile".to_owned());
    }
    if let Err(e) = session_add_existed(
        id.clone(),
        session_id,
        client_owner_id,
        displays,
        is_view_camera,
    ) {
        SyncReturn(format!("Failed to add session with id {}, {}", &id, e))
    } else {
        SyncReturn("".to_owned())
    }
}

pub fn session_add_existed_for_move_sync(
    peer_id: String,
    session_id: SessionID,
    client_owner_id: SessionID,
    source_session_id: SessionID,
    source_client_owner_id: SessionID,
    displays: Vec<i32>,
    is_view_camera: bool,
) -> SyncReturn<String> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return SyncReturn("Desktop tab transfer is unavailable on mobile".to_owned());
    }
    match flutter::session_add_existed_for_move(
        peer_id,
        session_id,
        client_owner_id,
        source_session_id,
        source_client_owner_id,
        displays,
        is_view_camera,
    ) {
        Ok(()) => SyncReturn(String::new()),
        Err(error) => SyncReturn(format!("Failed to move desktop tab: {error}")),
    }
}

pub fn session_add_sync(
    session_id: SessionID,
    client_owner_id: SessionID,
    id: String,
    is_file_transfer: bool,
    is_view_camera: bool,
    is_port_forward: bool,
    is_rdp: bool,
    is_terminal: bool,
    password: String,
    conn_token: Option<String>,
) -> SyncReturn<String> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return SyncReturn("Synchronous session preparation is unavailable on mobile".to_owned());
    }
    let add_res = session_add(
        &session_id,
        &client_owner_id,
        &id,
        is_file_transfer,
        is_view_camera,
        is_port_forward,
        is_rdp,
        is_terminal,
        password,
        conn_token,
    );

    if let Err(e) = add_res {
        SyncReturn(format!("Failed to add session with id {}, {}", &id, e))
    } else {
        SyncReturn("".to_owned())
    }
}

pub fn session_add_mobile(
    session_id: SessionID,
    client_owner_id: SessionID,
    id: String,
    is_file_transfer: bool,
    is_view_camera: bool,
    is_port_forward: bool,
    is_rdp: bool,
    is_terminal: bool,
    password: String,
    conn_token: Option<String>,
) -> Result<()> {
    if !cfg!(any(target_os = "android", target_os = "ios")) {
        bail!("Mobile session preparation is unavailable on desktop");
    }
    let _transaction = MOBILE_SESSION_ADD_TRANSACTION
        .lock()
        .map_err(|_| hbb_common::anyhow::anyhow!("mobile session preparation lock was poisoned"))?;
    #[cfg(target_os = "android")]
    flutter::wait_for_android_client_owner_drain(&client_owner_id)?;
    session_add(
        &session_id,
        &client_owner_id,
        &id,
        is_file_transfer,
        is_view_camera,
        is_port_forward,
        is_rdp,
        is_terminal,
        password,
        conn_token,
    )?;
    Ok(())
}

pub fn session_start(
    events2ui: StreamSink<EventToUI>,
    session_id: SessionID,
    client_owner_id: SessionID,
    id: String,
) -> Result<()> {
    session_start_(&session_id, &client_owner_id, &id, events2ui)
}

pub fn session_get_remember(session_id: SessionID) -> Option<bool> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_remember())
    } else {
        None
    }
}

pub fn session_get_toggle_option(session_id: SessionID, arg: String) -> Option<bool> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_toggle_option(arg))
    } else {
        None
    }
}

pub fn session_get_toggle_option_sync(session_id: SessionID, arg: String) -> SyncReturn<bool> {
    let res = session_get_toggle_option(session_id, arg) == Some(true);
    SyncReturn(res)
}

pub fn session_get_option(session_id: SessionID, arg: String) -> Option<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_option(arg))
    } else {
        None
    }
}

pub fn session_get_option_sync(session_id: SessionID, arg: String) -> SyncReturn<Option<String>> {
    SyncReturn(session_get_option(session_id, arg))
}

pub fn session_login(session_id: SessionID, password: String, remember: bool) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.login(password, remember);
    }
}

pub fn session_close(session_id: SessionID, client_owner_id: SessionID) {
    let removed = sessions::remove_session_by_exact_ui_owner(&session_id, &client_owner_id);
    // A closed window must not keep the keyboard, even if its page never said that it left.
    #[cfg(target_os = "linux")]
    if sessions::get_session_by_session_id(&session_id).is_none() {
        crate::keyboard::grab::enter_or_leave(session_id, false);
    }
    if let Some(session) = removed {
        // `release_remote_keys` is not required for mobile platforms in common cases.
        // But we still call it to make the code more stable.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        crate::keyboard::release_remote_keys("map");
        session.close_and_join();
    }
}

pub fn session_refresh(session_id: SessionID, client_owner_id: SessionID) -> Result<()> {
    sessions::request_video_refresh_for_exact_ui_owner(&session_id, &client_owner_id)
}

pub fn session_take_screenshot(session_id: SessionID, display: usize) {
    if let Some(s) = sessions::get_session_by_session_id(&session_id) {
        if s.ui_handler.begin_screenshot_request(&session_id) {
            s.take_screenshot(display as _, session_id.to_string());
        }
    }
}

pub fn session_handle_screenshot(
    session_id: SessionID,
    screenshot_id: String,
    action: String,
) -> String {
    let Some(session) = sessions::get_session_by_session_id(&session_id) else {
        return "No cached screenshot".to_owned();
    };
    let Some(data) = session
        .ui_handler
        .take_screenshot(&session_id, &screenshot_id)
    else {
        return "No cached screenshot".to_owned();
    };
    crate::client::screenshot::handle_screenshot(data, action)
}

pub fn session_is_multi_ui_session(session_id: SessionID) -> SyncReturn<bool> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(session.is_multi_ui_session())
    } else {
        SyncReturn(false)
    }
}

pub fn session_record_screen(session_id: SessionID, start: bool) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.record_screen(start);
    }
}

pub fn session_get_recording_status(session_id: SessionID) -> SyncReturn<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(session.recording_status().as_str().to_owned())
    } else {
        SyncReturn(crate::client::recording::RecordingStatus::Stopped.as_str().to_owned())
    }
}

pub fn session_reconnect(session_id: SessionID, by_click: bool) {
    if by_click {
        hbb_common::proxy::may_log_in_again();
    }
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.reconnect();
    }
    session_on_waiting_for_image_dialog_show(session_id);
}

// R-S13/A3 (prompt-before-keying): the `connect-password-prompt` dialog submits the box's
// password here; it is stored as the lch connect-password and the session reconnects, keying
// the CPace handshake with it (the bare-ID first connect to a not-yet-remembered peer).
pub fn session_set_connect_password(
    session_id: SessionID,
    credential_prompt_round: u64,
    password: String,
    remember: bool,
) -> SyncReturn<bool> {
    let accepted = sessions::get_session_by_session_id(&session_id).is_some_and(|session| {
        session.set_connect_password_and_reconnect(credential_prompt_round, password, remember)
    });
    if accepted {
        session_on_waiting_for_image_dialog_show(session_id);
    }
    SyncReturn(accepted)
}

pub fn session_get_audio_muted(
    session_id: SessionID,
    client_owner_id: SessionID,
) -> Result<bool> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    let handler = session.lc.read().unwrap();
    if handler.conn_type != ConnType::DEFAULT_CONN {
        bail!("Audio mute requires a remote-control session");
    }
    Ok(handler.disable_audio.v)
}

pub fn session_set_audio_muted(
    session_id: SessionID,
    client_owner_id: SessionID,
    muted: bool,
) -> Result<bool> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    session.save_audio_muted(muted)
}

pub struct ViewModeState {
    pub view_only: bool,
    pub show_my_cursor: bool,
    pub revision: u64,
}

pub fn session_get_view_mode(
    session_id: SessionID,
    client_owner_id: SessionID,
) -> Result<ViewModeState> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    let handler = session.lc.read().unwrap();
    if handler.conn_type != ConnType::DEFAULT_CONN {
        bail!("View mode requires a remote-control session");
    }
    Ok(ViewModeState {
        view_only: handler.view_only.v,
        show_my_cursor: handler.view_only.v && handler.show_my_cursor.v,
        revision: handler.view_mode_revision,
    })
}

pub fn session_set_view_only(
    session_id: SessionID,
    client_owner_id: SessionID,
    enabled: bool,
) -> Result<ViewModeState> {
    set_view_mode(session_id, client_owner_id, crate::client::ViewModeChange::ViewOnly(enabled))
}

pub fn session_set_show_my_cursor(
    session_id: SessionID,
    client_owner_id: SessionID,
    enabled: bool,
) -> Result<ViewModeState> {
    set_view_mode(session_id, client_owner_id, crate::client::ViewModeChange::ShowMyCursor(enabled))
}

fn set_view_mode(
    session_id: SessionID,
    client_owner_id: SessionID,
    change: crate::client::ViewModeChange,
) -> Result<ViewModeState> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    let sender = session.sender.read().unwrap().as_ref().cloned()
        .ok_or_else(|| anyhow!("No active viewer connection round"))?;
    let mut handler = session.lc.write().unwrap();
    handler.save_view_mode(change, &sender)?;
    let state = ViewModeState {
        view_only: handler.view_only.v,
        show_my_cursor: handler.show_my_cursor.v,
        revision: handler.view_mode_revision,
    };
    drop(handler);
    // Events and replies may arrive in either order. The saved revision prevents
    // either from replacing a newer state, without nesting handler/registry locks.
    session.push_event("sync_peer_option", &[
        ("k", serde_json::json!("view-mode")),
        ("view_only", serde_json::json!(state.view_only)),
        ("show_my_cursor", serde_json::json!(state.show_my_cursor)),
        ("revision", serde_json::json!(state.revision.to_string())),
    ], &[]);
    Ok(state)
}

pub fn session_toggle_option(session_id: SessionID, value: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        log::warn!("toggle option {}", &value);
        session.toggle_option(value.clone());
        try_sync_peer_option(&session, &session_id, &value, None);
    }
    #[cfg(not(target_os = "ios"))]
    if sessions::get_session_by_session_id(&session_id).is_some() && value == "disable-clipboard" {
        crate::flutter::update_text_clipboard_required();
    }
    #[cfg(feature = "unix-file-copy-paste")]
    if sessions::get_session_by_session_id(&session_id).is_some()
        && value == config::keys::OPTION_ENABLE_FILE_COPY_PASTE
    {
        crate::flutter::update_file_clipboard_required();
    }
}

pub fn session_toggle_privacy_mode(session_id: SessionID, impl_key: String, on: bool) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.toggle_privacy_mode(impl_key, on);
    }
}

pub fn session_get_custom_scale_percent(session_id: SessionID) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.custom_scale_percent()
}

pub fn session_set_custom_scale_percent(session_id: SessionID, percent: i32) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_custom_scale_percent(percent)
}

pub fn session_get_saved_canvas(session_id: SessionID) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.saved_canvas()
}

pub fn session_set_saved_canvas(session_id: SessionID, value: String) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_saved_canvas(value)
}

pub fn get_next_texture_key() -> SyncReturn<i32> {
    let k = TEXTURE_RENDER_KEY.fetch_add(1, Ordering::SeqCst) + 1;
    SyncReturn(k)
}

pub fn get_local_flutter_option(k: String) -> SyncReturn<String> {
    SyncReturn(ui_interface::get_local_flutter_option(k))
}

pub fn set_local_flutter_option(k: String, v: String) -> Result<()> {
    ui_interface::set_local_flutter_option(k, v)
}

pub fn get_local_kb_layout_type() -> SyncReturn<String> {
    SyncReturn(ui_interface::get_kb_layout_type())
}

pub fn set_local_kb_layout_type(kb_layout_type: String) -> Result<()> {
    ui_interface::set_kb_layout_type(kb_layout_type)
}

pub fn session_get_view_style(session_id: SessionID) -> Option<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_view_style())
    } else {
        None
    }
}

pub fn session_set_view_style(session_id: SessionID, value: String) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_view_style(value)
}

pub fn session_get_scroll_style(session_id: SessionID) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.get_scroll_style()
}

pub fn session_set_scroll_style(session_id: SessionID, value: String) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_scroll_style(value)
}

pub fn session_get_edge_scroll_edge_thickness(session_id: SessionID) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.get_edge_scroll_edge_thickness()
}

pub fn session_set_edge_scroll_edge_thickness(session_id: SessionID, value: i32) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_edge_scroll_edge_thickness(value)
}

pub fn session_get_image_quality(session_id: SessionID) -> Option<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_image_quality())
    } else {
        None
    }
}

pub fn session_set_image_quality_preset(session_id: SessionID, value: String) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_image_quality_preset(value)
}

pub fn session_get_keyboard_mode(session_id: SessionID) -> Option<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_keyboard_mode())
    } else {
        None
    }
}

pub fn session_set_keyboard_mode(session_id: SessionID, value: String) -> Result<String> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    let value = session.save_keyboard_mode(value)?;
    try_sync_peer_option(&session, &session_id, "keyboard_mode", None);
    #[cfg(windows)]
    crate::keyboard::update_grab_get_key_name(&value);
    Ok(value)
}

pub fn session_get_reverse_mouse_wheel(
    session_id: SessionID,
    client_owner_id: SessionID,
) -> Result<bool> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    session.get_reverse_mouse_wheel()
}

pub fn session_set_reverse_mouse_wheel(
    session_id: SessionID,
    client_owner_id: SessionID,
    value: bool,
) -> Result<bool> {
    let session = sessions::get_session_by_exact_ui_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Session owner is unavailable"))?;
    session.save_reverse_mouse_wheel(value)
}

pub fn session_get_displays_as_individual_windows(
    session_id: SessionID,
) -> SyncReturn<Option<String>> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(Some(session.get_displays_as_individual_windows()))
    } else {
        SyncReturn(None)
    }
}

pub fn session_set_displays_as_individual_windows(session_id: SessionID, value: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.save_displays_as_individual_windows(value);
    }
}

pub fn session_get_use_all_my_displays_for_the_remote_session(
    session_id: SessionID,
) -> SyncReturn<Option<String>> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(Some(
            session.get_use_all_my_displays_for_the_remote_session(),
        ))
    } else {
        SyncReturn(None)
    }
}

pub fn session_set_use_all_my_displays_for_the_remote_session(
    session_id: SessionID,
    value: String,
) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.save_use_all_my_displays_for_the_remote_session(value);
    }
}

pub fn session_get_custom_image_quality(session_id: SessionID) -> Option<Vec<i32>> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_custom_image_quality())
    } else {
        None
    }
}

pub fn session_is_keyboard_mode_supported(session_id: SessionID, mode: String) -> SyncReturn<bool> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(session.is_keyboard_mode_supported(mode))
    } else {
        SyncReturn(false)
    }
}

pub fn session_set_custom_image_quality(session_id: SessionID, value: i32) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_custom_image_quality(value)
}

pub fn session_set_custom_fps(session_id: SessionID, fps: i32) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.set_custom_fps(fps)
}

pub fn session_get_trackpad_speed(session_id: SessionID) -> Option<i32> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        Some(session.get_trackpad_speed())
    } else {
        None
    }
}

pub fn session_set_trackpad_speed(session_id: SessionID, value: i32) -> Result<i32> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| anyhow!("Session is unavailable"))?;
    session.save_trackpad_speed(value)
}

pub fn session_lock_screen(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.lock_screen();
    }
}

pub fn session_ctrl_alt_del(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.ctrl_alt_del();
    }
}

pub fn session_switch_display(
    session_id: SessionID,
    client_owner_id: SessionID,
    value: Vec<i32>,
) -> Result<bool> {
    sessions::session_switch_display(session_id, client_owner_id, value)
}

// Admit keyboard transitions in Flutter call order, before bridge workers can reorder them.
// The existing bounded viewer queue owns network transmission.
pub fn session_handle_flutter_key_event(
    session_id: SessionID,
    client_owner_id: SessionID,
    input_epoch: i64,
    input_round: String,
    input_sequence: i64,
    modifier_slot: Option<i32>,
    character: String,
    usb_hid: i32,
    lock_modes: i32,
    down_or_up: bool,
) -> Result<SyncReturn<()>> {
    let (session, owner) = sessions::get_keyboard_input_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Keyboard UI owner is unavailable"))?;
    crate::flutter_keyboard::dispatch(&session, &owner, input_epoch, &input_round, input_sequence, modifier_slot,
        crate::flutter_keyboard::FlutterKeyboardRequest::Key {
            character: &character, usb_hid, lock_modes, down: down_or_up,
        })?;
    Ok(SyncReturn(()))
}

pub fn session_handle_flutter_raw_key_event(
    session_id: SessionID,
    client_owner_id: SessionID,
    input_epoch: i64,
    input_round: String,
    input_sequence: i64,
    modifier_slot: Option<i32>,
    name: String,
    platform_code: i32,
    position_code: i32,
    lock_modes: i32,
    down_or_up: bool,
) -> Result<SyncReturn<()>> {
    let (session, owner) = sessions::get_keyboard_input_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Keyboard UI owner is unavailable"))?;
    crate::flutter_keyboard::dispatch(&session, &owner, input_epoch, &input_round, input_sequence, modifier_slot,
        crate::flutter_keyboard::FlutterKeyboardRequest::Raw {
            name: &name, platform_code, position_code, lock_modes, down: down_or_up,
        })?;
    Ok(SyncReturn(()))
}

pub fn session_release_flutter_modifiers(
    session_id: SessionID,
    client_owner_id: SessionID,
    input_epoch: i64,
    input_sequence: i64,
    modifier_slot: Option<i32>,
) -> Result<SyncReturn<()>> {
    let (session, owner) = sessions::get_keyboard_input_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Keyboard UI owner is unavailable"))?;
    crate::flutter_keyboard::release(&session, &owner, input_epoch, modifier_slot, input_sequence)?;
    Ok(SyncReturn(()))
}

pub fn session_keyboard_input_round(
    session_id: SessionID,
    client_owner_id: SessionID,
) -> Result<String> {
    let (session, _) = sessions::get_keyboard_input_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Keyboard UI owner is unavailable"))?;
    crate::flutter_keyboard::input_round(&session)
}

// If the cursor jumps between remote page of two connections, leave view and enter view will be called.
// session_enter_or_leave() will be called then.
// As Rust is multi-threaded, enter() can be called before leave().
// The Rust-side grab ownership state filters stale transitions.
// On Linux this only records the latest wish, so that no window waits for the grab.
pub fn session_enter_or_leave(_session_id: SessionID, _enter: bool) -> SyncReturn<()> {
    #[cfg(target_os = "linux")]
    crate::keyboard::grab::enter_or_leave(_session_id, _enter);
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    if let Some(session) = sessions::get_session_by_session_id(&_session_id) {
        let keyboard_mode = session.get_keyboard_mode();
        if _enter {
            set_cur_session_id_(_session_id, &keyboard_mode);
            crate::client::Interface::send(&*session, crate::client::Data::OfferClip);
            crate::keyboard::client::change_grab_status(
                crate::common::GrabState::Run,
                &keyboard_mode,
                _session_id,
            );
        } else {
            crate::keyboard::client::change_grab_status(
                crate::common::GrabState::Wait,
                &keyboard_mode,
                _session_id,
            );
        }
    }
    SyncReturn(())
}

// Flutter reports no enter or leave for a finger. On Linux the grab thread needs to know which presses
// were in a picture; on Windows the focus decides, and macOS has no touch screen.
pub fn session_pointer_in_picture(_session_id: SessionID, _time_us: i64, _is_drag: bool) -> SyncReturn<()> {
    #[cfg(target_os = "linux")]
    crate::keyboard::grab::pointer_in_picture(_session_id, _time_us, _is_drag);
    SyncReturn(())
}

/// The user leaves the picture of a session, or its window. On Linux the keyboard grab also tells it.
pub fn session_ask_for_phone_clip(session_id: SessionID) -> SyncReturn<()> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.ask_for_phone_clip();
    }
    SyncReturn(())
}

/// The app of a phone goes to the background, or comes back. It counts for the connections after this one as well.
pub fn session_set_pictures_seen(session_id: SessionID, seen: bool) -> SyncReturn<()> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.set_pictures_seen(seen);
    }
    SyncReturn(())
}

pub fn session_input_key(
    session_id: SessionID,
    client_owner_id: SessionID,
    input_epoch: i64,
    input_round: String,
    input_sequence: i64,
    modifier_slot: Option<i32>,
    name: String,
    down: bool,
    press: bool,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
) -> Result<SyncReturn<()>> {
    let (session, owner) = sessions::get_keyboard_input_owner(&session_id, &client_owner_id)
        .ok_or_else(|| anyhow!("Keyboard UI owner is unavailable"))?;
    crate::flutter_keyboard::dispatch(&session, &owner, input_epoch, &input_round, input_sequence, modifier_slot,
        crate::flutter_keyboard::FlutterKeyboardRequest::Legacy {
            name: &name, down, press, alt, ctrl, shift, command,
        })?;
    Ok(SyncReturn(()))
}

pub fn session_input_string(session_id: SessionID, value: String) -> Result<()> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.input_string(&value)?;
    }
    Ok(())
}

// chat_client_mode
pub fn session_send_chat(session_id: SessionID, text: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.send_chat(text);
    }
}

// Terminal functions
pub fn session_open_terminal(session_id: SessionID, terminal_id: i32, rows: u32, cols: u32) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.open_terminal(terminal_id, rows, cols);
    } else {
        log::error!(
            "[flutter_ffi] Session not found for session_id: {}",
            session_id
        );
    }
}

pub fn session_terminal_output_shown(session_id: SessionID, cost: usize) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.terminal_output.mark_shown(cost as u64);
    }
}

pub fn session_send_terminal_input(session_id: SessionID, terminal_id: i32, data: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.send_terminal_input(terminal_id, data);
    }
}

pub fn session_resize_terminal(session_id: SessionID, terminal_id: i32, rows: u32, cols: u32) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.resize_terminal(terminal_id, rows, cols);
    }
}

pub fn session_close_terminal(session_id: SessionID, terminal_id: i32) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.close_terminal(terminal_id);
    }
}

pub fn session_peer_option(session_id: SessionID, name: String, value: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.set_option(name, value);
    }
}

pub fn session_get_peer_option(session_id: SessionID, name: String) -> String {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        return session.get_option(name);
    }
    "".to_string()
}

pub fn session_click_for_picture(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.click_for_picture();
    }
}

/// The session of this window, and the computer that it belongs to.
fn session_for_system_password(session_id: &SessionID) -> Result<(crate::flutter::FlutterSession, String)> {
    use crate::client::Interface;

    let session =
        sessions::get_session_by_session_id(session_id).ok_or_else(|| anyhow!("Session is unavailable"))?;
    let computer = session.get_id();
    Ok((session, computer))
}

/// Types the saved password of the system in this session. Only a click of the user leads here. Returns false if there is
/// none. The interface never gets to see it.
pub fn session_type_saved_system_password(session_id: SessionID) -> Result<bool> {
    let (session, computer) = session_for_system_password(&session_id)?;
    match PeerConfig::read_system_password(&computer)? {
        Some(password) => session.type_system_password(&password).map(|()| true),
        None => Ok(false),
    }
}

/// The same with one that the user has just entered, which is saved before if he wants that.
pub fn session_type_system_password(session_id: SessionID, password: String, save: bool) -> Result<()> {
    let (session, computer) = session_for_system_password(&session_id)?;
    config::check_system_password(&password)?;
    if save {
        PeerConfig::save_system_password(&computer, &password)?;
    }
    session.type_system_password(&password)
}

pub fn session_has_system_password(session_id: SessionID) -> Result<bool> {
    Ok(PeerConfig::has_system_password(&session_for_system_password(&session_id)?.1)?)
}

pub fn session_delete_system_password(session_id: SessionID) -> Result<()> {
    Ok(PeerConfig::delete_system_password(&session_for_system_password(&session_id)?.1)?)
}

// File Action
pub fn session_read_remote_dir(
    session_id: SessionID,
    path: String,
    include_hidden: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.read_remote_dir(path, include_hidden)
}

/// Transfers the item at `path` into the directory `to`, keeping its name.
pub fn session_send_files(
    session_id: SessionID,
    act_id: i32,
    path: String,
    to: String,
    file_num: i32,
    include_hidden: bool,
    is_remote: bool,
    _is_dir: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    let to = session.transfer_destination(&path, &to, is_remote)?;
    session.send_files(
        act_id,
        fs::JobType::Generic.into(),
        path,
        to,
        file_num,
        include_hidden,
        is_remote,
    )
}

pub fn session_set_confirm_override_file(
    session_id: SessionID,
    act_id: i32,
    file_num: i32,
    need_override: bool,
    remember: bool,
    is_upload: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.set_confirm_override_file(act_id, file_num, need_override, remember, is_upload)
}

pub fn session_remove_file(
    session_id: SessionID,
    act_id: i32,
    path: String,
    file_num: i32,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.remove_file(act_id, path, file_num, is_remote)
}

pub fn session_read_dir_to_remove_recursive(
    session_id: SessionID,
    act_id: i32,
    path: String,
    is_remote: bool,
    show_hidden: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.remove_dir_all(act_id, path, is_remote, show_hidden)
}

pub fn session_remove_all_empty_dirs(
    session_id: SessionID,
    act_id: i32,
    path: String,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.remove_dir(act_id, path, is_remote)
}

pub fn session_cancel_job(session_id: SessionID, act_id: i32) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.cancel_job(act_id)
}

pub fn session_create_dir(
    session_id: SessionID,
    act_id: i32,
    path: String,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.create_dir(act_id, path, is_remote)
}

/// Creates `nested`, an empty directory listed inside the transferred item at `path`, at its place
/// under the directory `to`. `is_remote` says where the item comes from, as in `session_send_files`.
pub fn session_create_transferred_dir(
    session_id: SessionID,
    act_id: i32,
    path: String,
    nested: String,
    to: String,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    let directory = session.nested_transfer_destination(&path, &nested, &to, is_remote)?;
    session.create_dir(act_id, directory, !is_remote)
}

pub fn session_read_local_dir_sync(
    _session_id: SessionID,
    path: String,
    show_hidden: bool,
) -> Result<String> {
    let fd = fs::read_dir(&fs::get_path(&path), show_hidden)
        .map_err(|error| anyhow!(fs::explain(&error, fs::Task::Read)))?;
    Ok(make_fd_to_json(fd.id, &path, &fd.entries, None))
}

pub fn session_read_local_empty_dirs_recursive_sync(
    _session_id: SessionID,
    path: String,
    include_hidden: bool,
) -> Result<String> {
    let fds = fs::get_empty_dirs_recursive(&path, include_hidden)
        .map_err(|error| anyhow!(fs::explain(&error, fs::Task::Read)))?;
    Ok(make_vec_fd_to_json(&fds))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "flutter_ffi/local_file_listing_tests.rs"]
mod local_file_listing_tests;

pub fn session_read_remote_empty_dirs_recursive_sync(
    session_id: SessionID,
    path: String,
    include_hidden: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.read_empty_dirs(path, include_hidden)
}

pub fn session_get_platform(session_id: SessionID, is_remote: bool) -> String {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        return session.get_platform(is_remote);
    }
    "".to_string()
}

pub fn session_load_last_transfer_jobs(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        return session.load_last_jobs();
    } else {
        // a tip for flutter dev
        eprintln!(
            "cannot load last transfer job from non-existed session. Please ensure session \
        is connected before calling load last transfer jobs."
        );
    }
}

pub fn session_add_job(
    session_id: SessionID,
    act_id: i32,
    path: String,
    to: String,
    file_num: i32,
    include_hidden: bool,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.add_job(
        act_id,
        fs::JobType::Generic.into(),
        path,
        to,
        file_num,
        include_hidden,
        is_remote,
    )
}

pub fn session_resume_job(session_id: SessionID, act_id: i32, is_remote: bool) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.resume_job(act_id, is_remote)
}

pub fn session_rename_file(
    session_id: SessionID,
    act_id: i32,
    path: String,
    new_name: String,
    is_remote: bool,
) -> Result<()> {
    let session = sessions::get_session_by_session_id(&session_id)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("viewer session is not available"))?;
    session.rename_file(act_id, path, new_name, is_remote)
}

// R-S18 / R-X9 (R-A6 §18): session_elevate_with_logon (peer OS creds -> CreateProcessWithLogonW)
// and session_elevate_direct (peer-triggered UAC elevation) are both excised — a peer must not be
// able to drive a SYSTEM-service elevation on the controlled side post-PAKE.

pub fn session_change_resolution(session_id: SessionID, display: i32, width: i32, height: i32) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.change_resolution(display, width, height);
    }
}

pub fn session_set_size(
    session_id: SessionID,
    client_owner_id: SessionID,
    display: usize,
    width: usize,
    height: usize,
) -> Result<()> {
    super::flutter::session_set_size(session_id, client_owner_id, display, width, height)
}

pub fn session_set_size_sync(
    session_id: SessionID,
    client_owner_id: SessionID,
    display: usize,
    width: usize,
    height: usize,
) -> SyncReturn<String> {
    SyncReturn(
        session_set_size(
            session_id,
            client_owner_id,
            display,
            width,
            height,
        )
        .err()
        .map_or_else(String::new, |error| error.to_string()),
    )
}

pub fn session_send_selected_session_id(session_id: SessionID, sid: String) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.send_selected_session_id(sid);
    }
}

pub struct SoundInput {
    pub id: String,
    pub label: String,
}

pub fn main_get_sound_inputs() -> Vec<SoundInput> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return get_sound_inputs()
        .into_iter()
        .map(|(id, label)| SoundInput { id, label })
        .collect();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    vec![SoundInput {
        id: String::new(),
        label: String::new(),
    }]
}

// R-G4 / R-SV5 (§19): the Flutter `main_change_id` export and the `main_get_async_status` progress
// FFI are removed with the Change-ID flow — the numeric RustDesk ID is dead under the direct-IP
// model (R-SV5), and the Sciter Change-ID UI it fed is gone (`mod ui` is deleted, src/lib.rs).

pub fn main_get_option(key: String) -> String {
    get_option(key)
}

pub fn main_get_option_sync(key: String) -> SyncReturn<String> {
    SyncReturn(get_option(key))
}

pub fn main_get_error() -> String {
    get_error()
}

pub fn main_set_option(key: String, value: String) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let is_permission_option = key.eq(config::keys::OPTION_ENABLE_CLIPBOARD)
            || key.eq(config::keys::OPTION_ENABLE_FILE_TRANSFER)
            || key.eq(config::keys::OPTION_ENABLE_AUDIO);
        let allow_perm_change_in_accept_window = config::option2bool(
            config::keys::OPTION_ENABLE_PERM_CHANGE_IN_ACCEPT_WINDOW,
            &crate::get_builtin_option(config::keys::OPTION_ENABLE_PERM_CHANGE_IN_ACCEPT_WINDOW),
        );
        if is_permission_option
            && !allow_perm_change_in_accept_window
            && crate::ui_cm_interface::has_active_clients()
        {
            bail!("Permission changes are unavailable while clients are connected");
        }
    }
    set_option(key, value)
}

pub fn main_get_options() -> String {
    get_options()
}

pub fn main_get_options_sync() -> SyncReturn<String> {
    SyncReturn(get_options())
}

pub fn main_get_incoming_recording_status() -> Result<SyncReturn<String>> {
    Ok(SyncReturn(serde_json::to_string(&incoming_recording_status())?))
}

pub fn main_get_incoming_recording_setting() -> Result<SyncReturn<String>> {
    Ok(SyncReturn(serde_json::to_string(&recording_setting::get())?))
}

pub fn main_set_incoming_recording(enabled: bool) -> RecordingSettingChange {
    recording_setting::set(enabled)
}

pub fn main_get_app_name() -> String {
    get_app_name()
}

pub fn main_get_app_name_sync() -> SyncReturn<String> {
    SyncReturn(get_app_name())
}

pub fn main_uri_prefix_sync() -> SyncReturn<String> {
    SyncReturn(crate::get_uri_prefix())
}

pub fn main_get_version() -> String {
    get_version()
}

pub fn main_get_fav() -> Vec<String> {
    get_fav()
}

pub fn main_set_favorites(ids: Vec<String>, favorite: bool) -> Result<()> {
    set_favorites(ids, favorite)
}

pub fn main_get_peer_ui_info(id: String) -> Result<SyncReturn<String>> {
    Ok(SyncReturn(get_peer_ui_info(id)?))
}

pub fn main_start_status_sync() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    start_main_status_sync();
}

/// The proxy for the connections of the viewer. The password stays here.
pub struct ProxyChoice {
    /// `socks5://proxy.example:1080` or `http://proxy.example:3128`, or empty for direct connections.
    pub address: String,
    pub user: String,
    pub has_password: bool,
}

/// Fails if the choice cannot be read. Then nothing connects until there is a new one.
pub fn main_get_proxy() -> Result<ProxyChoice> {
    let settings = config::ProxySettings::saved()?.unwrap_or_default();
    Ok(ProxyChoice { has_password: settings.has_password(), address: settings.address, user: settings.user })
}

/// The user has clicked: a login that the proxy has refused may be sent once more.
pub fn main_try_proxy_again() {
    hbb_common::proxy::may_log_in_again();
}

/// Without a password, the saved one stays if the proxy and the user do.
pub fn main_set_proxy(address: String, user: String, password: Option<String>) -> Result<()> {
    Ok(config::choose_proxy(&address, &user, password.as_deref())?)
}

pub fn main_get_local_option(key: String) -> SyncReturn<String> {
    SyncReturn(get_local_option(key))
}

pub fn main_get_use_texture_render() -> SyncReturn<bool> {
    SyncReturn(use_texture_render())
}

pub fn main_get_env(key: String) -> SyncReturn<String> {
    SyncReturn(std::env::var(key).unwrap_or_default())
}

pub fn main_set_local_option(key: String, value: String) -> Result<()> {
    let is_texture_render_key = key.eq(config::keys::OPTION_TEXTURE_RENDER);
    let is_d3d_render_key = key.eq(config::keys::OPTION_ALLOW_D3D_RENDER);
    set_local_option(key.clone(), value)?;
    if is_texture_render_key {
        let value = get_local_option(key);
        for session in sessions::get_sessions() {
            // Request the frame last. An earlier one could be retired with the old renderer, and
            // a static screen sends no second one.
            session.ui_handler.change_renderer(&value);
            session.use_texture_render_changed();
        }
    }
    if is_d3d_render_key {
        for session in sessions::get_sessions() {
            session.update_supported_decodings();
        }
    }
    Ok(())
}

pub fn main_get_input_source() -> SyncReturn<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let input_source = get_cur_session_input_source();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let input_source = "".to_owned();
    SyncReturn(input_source)
}

pub fn main_set_input_source(session_id: SessionID, value: String) -> Result<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        change_input_source(session_id, value)?;
        if let Some(session) = sessions::get_session_by_session_id(&session_id) {
            try_sync_peer_option(&session, &session_id, "input_source", None);
        }
        Ok(())
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (session_id, value);
        hbb_common::bail!("Input source selection is unavailable on this platform")
    }
}

/// Set cursor position (for pointer lock re-centering).
///
/// # Returns
/// - `true`: cursor position was successfully set
/// - `false`: operation failed or not supported
///
/// # Platform behavior
/// - Windows/macOS/Linux: attempts to move the cursor to (x, y)
/// - Android/iOS: no-op, always returns `false`
pub fn main_set_cursor_position(x: i32, y: i32) -> SyncReturn<bool> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        SyncReturn(crate::set_cursor_pos(x, y))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (x, y);
        SyncReturn(false)
    }
}

/// Clip cursor to a rectangle (for pointer lock).
///
/// When `enable` is true, the cursor is clipped to the rectangle defined by
/// `left`, `top`, `right`, `bottom`. When `enable` is false, the rectangle
/// values are ignored and the cursor is unclipped.
///
/// # Returns
/// - `true`: operation succeeded or no-op completed
/// - `false`: operation failed
///
/// # Platform behavior
/// - Windows: uses ClipCursor API to confine cursor to the specified rectangle
/// - macOS: uses CGAssociateMouseAndMouseCursorPosition for pointer lock effect;
///   the rect coordinates are ignored (only Some/None matters)
/// - Linux: no-op, always returns `true`; use pointer warping for similar effect
/// - Android/iOS: no-op, always returns `false`
pub fn main_clip_cursor(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    enable: bool,
) -> SyncReturn<bool> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let rect = if enable {
            Some((left, top, right, bottom))
        } else {
            None
        };
        SyncReturn(crate::clip_cursor(rect))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (left, top, right, bottom, enable);
        SyncReturn(false)
    }
}

// R-SV5 (Tier-4): `main_get_my_id` (the fetched-but-never-rendered numeric RustDesk ID) is excised
// with the `_serverId`/`fetchID` server-model machinery. The vestigial LOCAL id label survives via
// `Config::get_id()` (there is nothing to display it, and it is not a rendezvous handle).

pub fn main_get_peer_option(id: String, key: String) -> String {
    get_peer_option(id, key)
}

pub fn main_get_peer_option_sync(id: String, key: String) -> SyncReturn<String> {
    SyncReturn(get_peer_option(id, key))
}

// Sometimes we need to get the flutter option of a peer by reading the file.
// Because the session may not be established yet.
pub fn main_get_peer_flutter_option_sync(id: String, k: String) -> SyncReturn<String> {
    SyncReturn(get_peer_flutter_option(id, k))
}

pub fn main_set_peer_flutter_option_sync(id: String, k: String, v: String) -> SyncReturn<()> {
    set_peer_flutter_option(id, k, v);
    SyncReturn(())
}

pub fn main_set_peer_option(id: String, key: String, value: String) -> Result<()> {
    set_peer_option(id, key, value)
}

pub fn main_forget_password(id: String) -> Result<()> {
    forget_password(id)
}

pub struct PeerCredentialStatus {
    pub has_saved_prs: bool,
    pub can_forget: bool,
}

pub fn main_get_peer_credential_status(id: String) -> Result<PeerCredentialStatus> {
    let status = get_peer_credential_status(id)?;
    Ok(PeerCredentialStatus {
        has_saved_prs: status.has_saved_prs,
        can_forget: status.can_forget,
    })
}

pub fn main_peer_exists(id: String) -> bool {
    peer_exists(&id)
}

fn load_recent_peers(
    vec_id_modified_time_path: &Vec<(String, SystemTime, std::path::PathBuf)>,
    to_end: bool,
    all_peers: &mut Vec<HashMap<&str, String>>,
    from: usize,
) -> usize {
    let to = if to_end {
        Some(vec_id_modified_time_path.len())
    } else {
        None
    };
    let mut peers_next = PeerConfig::batch_peers(vec_id_modified_time_path, from, to);
    // There may be less peers than the batch size.
    // But no need to consider this case, because it is a rare case.
    let peers = peers_next.0.drain(..).map(|(id, _, p)| peer_to_map(id, p));
    all_peers.extend(peers);
    peers_next.1
}

pub fn main_load_recent_peers() {
    let push_to_flutter = |peers, ids| {
        let mut data = HashMap::from([("name", "load_recent_peers".to_owned()), ("peers", peers)]);
        if let Some(ids) = ids {
            data.insert("ids", ids);
        }
        let _res = flutter::push_global_event(
            flutter::APP_TYPE_MAIN,
            serde_json::ser::to_string(&data).unwrap_or("".to_owned()),
        );
    };

    // Desktop peer files use Config::path independently of the Documents directory.
    // Only mobile storage requires APP_DIR to have been initialized.
    if !cfg!(any(target_os = "android", target_os = "ios"))
        || !config::APP_DIR.read().unwrap().is_empty()
    {
        let vec_id_modified_time_path = PeerConfig::get_vec_id_modified_time_path(&None);
        if vec_id_modified_time_path.is_empty() {
            push_to_flutter("".to_owned(), None);
            return;
        }

        let load_two_times = vec_id_modified_time_path.len() > PeerConfig::BATCH_LOADING_COUNT
            && cfg!(target_os = "windows");
        let mut all_peers = vec![];
        if load_two_times {
            let next_from = load_recent_peers(&vec_id_modified_time_path, false, &mut all_peers, 0);
            let rest_ids = if next_from < vec_id_modified_time_path.len() {
                Some(
                    vec_id_modified_time_path[next_from..]
                        .iter()
                        .map(|(id, _, _)| id.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            } else {
                None
            };
            push_to_flutter(
                serde_json::ser::to_string(&all_peers).unwrap_or("".to_owned()),
                rest_ids,
            );
            let _ = load_recent_peers(&vec_id_modified_time_path, true, &mut all_peers, next_from);
        } else {
            let _ = load_recent_peers(&vec_id_modified_time_path, true, &mut all_peers, 0);
        }
        // Don't check if `all_peers` is empty, because we need this message to update the state in the flutter side.
        push_to_flutter(
            serde_json::ser::to_string(&all_peers).unwrap_or("".to_owned()),
            None,
        );
    } else {
        push_to_flutter("".to_owned(), None)
    }
}

pub fn main_load_fav_peers() {
    let push_to_flutter = |peers| {
        let data = HashMap::from([("name", "load_fav_peers".to_owned()), ("peers", peers)]);
        let _res = flutter::push_global_event(
            flutter::APP_TYPE_MAIN,
            serde_json::ser::to_string(&data).unwrap_or("".to_owned()),
        );
    };
    if !cfg!(any(target_os = "android", target_os = "ios"))
        || !config::APP_DIR.read().unwrap().is_empty()
    {
        let favs = get_fav();
        // R-X5 / R-D7a: LAN discovery is excised. The former merge of favorite LAN peers
        // (config::LanPeers::load()) is removed with the rest of the lan machinery — nothing
        // populates the _lan_peers store anymore (the discovery listener/querier is gone), so the
        // merge was dead. Favorites come solely from the persisted PeerConfig peers now.
        let recent = PeerConfig::peers(Some(favs.clone()));
        let peers: Vec<HashMap<&str, String>> = recent
            .into_iter()
            .map(|(id, _, p)| peer_to_map(id, p))
            .collect();

        push_to_flutter(serde_json::ser::to_string(&peers).unwrap_or("".to_owned()));
    } else {
        push_to_flutter("".to_owned());
    }
}

fn main_broadcast_message(data: &HashMap<&str, &str>) {
    let event = serde_json::ser::to_string(&data).unwrap_or("".to_owned());
    for app in flutter::get_global_event_channels() {
        if app == flutter::APP_TYPE_MAIN {
            continue;
        }
        let _res = flutter::push_global_event(&app, event.clone());
    }
}

pub fn main_notify_theme_changed() {
    main_broadcast_message(&HashMap::from([("name", "theme")]));
}

pub fn main_change_language(lang: String) {
    main_broadcast_message(&HashMap::from([("name", "language"), ("lang", &lang)]));
}

pub fn main_video_save_directory(root: bool) -> SyncReturn<String> {
    SyncReturn(video_save_directory(root))
}

pub fn main_set_user_default_option(key: String, value: String) -> Result<String> {
    set_user_default_option(key, value)
}

pub fn main_get_user_default_option(key: String) -> SyncReturn<String> {
    SyncReturn(get_user_default_option(key))
}

pub fn main_is_option_fixed(key: String) -> SyncReturn<bool> {
    SyncReturn(is_option_fixed(&key))
}

pub fn main_get_main_display() -> SyncReturn<String> {
    #[cfg(target_os = "ios")]
    let display_info = "".to_owned();
    #[cfg(not(target_os = "ios"))]
    let mut display_info = "".to_owned();
    #[cfg(not(target_os = "ios"))]
    {
        if let Ok(displays) = crate::display_service::try_get_displays() {
            // to-do: Need to detect current display index.
            if let Some(display) = displays.iter().next() {
                display_info = serde_json::to_string(&HashMap::from([
                    ("w", display.width()),
                    ("h", display.height()),
                ]))
                .unwrap_or_default();
            }
        }
    }
    SyncReturn(display_info)
}

// No need to check if is on Wayland in this function.
// The Flutter side gets display information on Wayland using a different method.
pub fn main_get_displays() -> SyncReturn<String> {
    #[cfg(target_os = "ios")]
    let display_info = "".to_owned();
    #[cfg(not(target_os = "ios"))]
    let mut display_info = "".to_owned();
    #[cfg(not(target_os = "ios"))]
    if let Ok(displays) = crate::display_service::try_get_displays() {
        let displays = displays
            .iter()
            .map(|d| {
                HashMap::from([
                    ("x", d.origin().0),
                    ("y", d.origin().1),
                    ("w", d.width() as i32),
                    ("h", d.height() as i32),
                ])
            })
            .collect::<Vec<_>>();
        display_info = serde_json::to_string(&displays).unwrap_or_default();
    }
    SyncReturn(display_info)
}

pub fn session_add_port_forward(
    session_id: SessionID,
    local_port: i32,
    remote_host: String,
    remote_port: i32,
) -> Result<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (session_id, local_port, remote_host, remote_port);
        return Err(hbb_common::anyhow::anyhow!(
            "Port forwarding is unavailable on mobile"
        ));
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if let Some(session) = sessions::get_session_by_session_id(&session_id) {
            session.add_port_forward(local_port, remote_host, remote_port)
        } else {
            Err(hbb_common::anyhow::anyhow!("Unknown session"))
        }
    }
}

pub fn session_remove_port_forward(session_id: SessionID, local_port: i32) -> Result<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (session_id, local_port);
        return Err(hbb_common::anyhow::anyhow!(
            "Port forwarding is unavailable on mobile"
        ));
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if let Some(session) = sessions::get_session_by_session_id(&session_id) {
            session.remove_port_forward(local_port)
        } else {
            Err(hbb_common::anyhow::anyhow!("Unknown session"))
        }
    }
}

pub fn session_request_rdp_launch(session_id: SessionID) -> Result<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = session_id;
        return Err(hbb_common::anyhow::anyhow!(
            "RDP forwarding is unavailable on mobile"
        ));
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if let Some(session) = sessions::get_session_by_session_id(&session_id) {
            session.request_rdp_launch().map(|_| ())
        } else {
            Err(hbb_common::anyhow::anyhow!("Unknown session"))
        }
    }
}

pub fn session_request_voice_call(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.request_voice_call();
    }
}

pub fn session_close_voice_call(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.close_voice_call();
    }
}

pub fn session_get_conn_token(session_id: SessionID) -> SyncReturn<Option<String>> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(session.get_conn_token())
    } else {
        SyncReturn(None)
    }
}

pub fn cm_handle_incoming_voice_call(
    id: i32,
    registry_generation: i64,
    call_id: i64,
    accept: bool,
) -> bool {
    #[cfg(not(target_os = "ios"))]
    return crate::ui_cm_interface::handle_incoming_voice_call(id, registry_generation, call_id, accept);
    // There is no host on iOS.
    #[cfg(target_os = "ios")]
    return false;
}

pub fn cm_close_voice_call(id: i32, registry_generation: i64, call_id: i64) -> bool {
    #[cfg(not(target_os = "ios"))]
    return crate::ui_cm_interface::close_voice_call(id, registry_generation, call_id);
    // There is no host on iOS.
    #[cfg(target_os = "ios")]
    return false;
}

pub fn set_voice_call_input_device(_is_cm: bool, _device: String) -> Result<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if _is_cm {
            crate::ipc::set_voice_call_input_device(_device)
        } else {
            crate::audio_service::set_voice_call_input_device(_device);
            Ok(())
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        bail!("Voice-call input-device selection is unavailable on mobile")
    }
}

pub fn get_voice_call_input_device(_is_cm: bool) -> Result<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if _is_cm {
            crate::ipc::get_config("voice-call-input").map(Option::unwrap_or_default)
        } else {
            Ok(crate::audio_service::get_voice_call_input_device().unwrap_or_default())
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        bail!("Voice-call input-device selection is unavailable on mobile")
    }
}

pub fn main_get_last_remote_id() -> String {
    LocalConfig::get_remote_id()
}

pub fn main_get_home_dir() -> String {
    fs::get_home_as_string()
}

pub fn main_get_langs() -> String {
    get_langs()
}

// R-X7: main_get_temporary_password / main_update_temporary_password removed (OTP excised).

pub fn main_set_permanent_password_with_result(password: String) -> PasswordMutationOutcome {
    ui_interface::set_permanent_password_with_result(password)
}

/// Why this must not become the permanent password, or an empty text if it may.
pub fn main_password_weakness(password: String) -> SyncReturn<String> {
    use crate::password_rules::{names, weakness};
    SyncReturn(weakness(&password, &names()).unwrap_or_default().to_owned())
}

pub fn main_set_public_port(port: i32) -> PublicPortChange {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(port) = u16::try_from(port).ok().filter(|port| *port != 0) {
        return crate::ipc::public_port::change(port).unwrap_or_else(|err| {
            log::warn!("The public port was not changed: {err}");
            PublicPortChange::Failed
        });
    }
    let _ = port;
    PublicPortChange::Denied
}

/// Sends the packet that wakes the computer `id`: from here, or through the computer `helper` if that is
/// not empty. `password` is what was typed for the helper, or empty for the saved one.
pub fn main_wake_computer(
    id: String,
    helper: String,
    password: String,
    remember: bool,
) -> WakeAnswer {
    crate::client::wake::wake_computer(id, helper, password, remember)
}

/// Whether a computer takes connections now. Fails if the user has to do something about the proxy first.
pub fn main_computer_answers(id: String, by_click: bool) -> Result<bool> {
    if by_click {
        hbb_common::proxy::may_log_in_again();
    }
    Ok(crate::client::wake::answers(id)?)
}

/// The saved computers that could send the packet for `id`, as JSON: those that are probably `near` it, and
/// the `others`.
pub fn main_wake_helpers(id: String) -> String {
    let [near, others] = crate::client::wake::helpers(&id);
    serde_json::json!({ "near": near, "others": others }).to_string()
}

/// What is known about waking a computer, as JSON: how many `cards` it has named, and whether one of
/// them `isReady`, which is null if nobody can say. An empty `id` stands for this computer.
pub fn main_wake_readiness(id: String) -> String {
    let ready: Vec<Option<bool>> = if id.is_empty() {
        let cards = hbb_common::wake::cards();
        cards.iter().map(|card| card.is_ready).collect()
    } else {
        let computer = PeerConfig::load(&id).unwrap_or_default();
        computer.network_cards.iter().map(|card| card.is_ready).collect()
    };
    let is_ready = if ready.contains(&Some(true)) {
        Some(true)
    } else if ready.is_empty() || ready.contains(&None) {
        None
    } else {
        Some(false)
    };
    serde_json::json!({ "cards": ready.len(), "isReady": is_ready }).to_string()
}

/// The id of the computer at an address that somebody has typed or that comes from a link.
pub fn main_peer_id_of(address: String) -> SyncReturn<String> {
    SyncReturn(PeerConfig::id_of(&address))
}

pub fn main_suggest_password() -> SyncReturn<String> {
    SyncReturn(crate::password_rules::suggestion())
}

pub fn cm_get_clients_state() -> String {
    #[cfg(not(target_os = "ios"))]
    return crate::ui_cm_interface::get_clients_state();
    // There is no host on iOS.
    #[cfg(target_os = "ios")]
    return "[]".to_owned();
}

pub fn cm_get_clients_length() -> usize {
    #[cfg(not(target_os = "ios"))]
    return crate::ui_cm_interface::get_clients_length();
    // There is no host on iOS.
    #[cfg(target_os = "ios")]
    return 0;
}

pub fn main_init(app_dir: String, custom_client_config: String) {
    initialize(&app_dir, &custom_client_config);
}

pub fn main_device_id(id: String) {
    *crate::common::DEVICE_ID.lock().unwrap() = id;
}

pub fn main_device_name(name: String) {
    *crate::common::DEVICE_NAME.lock().unwrap() = name;
}

pub fn main_remove_peer(id: String) -> Result<()> {
    PeerConfig::remove(&id)?;
    LocalConfig::set_ticket(&id, None)
}

pub fn get_double_click_time() -> SyncReturn<i32> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        return SyncReturn(crate::platform::get_double_click_time() as _);
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    SyncReturn(500i32)
}

pub fn session_send_pointer(session_id: SessionID, msg: String) {
    super::flutter::session_send_pointer(session_id, msg);
}

/// Send mouse event from Flutter to the remote peer.
///
/// # Relative Mouse Mode Message Contract
///
/// When the message contains a `relative_mouse_mode` field, this function validates
/// and filters activation/deactivation markers.
///
/// **Mode Authority:**
/// The Flutter InputModel is authoritative for relative mouse mode activation/deactivation.
/// The server (via `input_service.rs`) only consumes forwarded delta movements and tracks
/// relative movement processing state, but does NOT control mode activation/deactivation.
///
/// **Deactivation Markers are Local-Only:**
/// Deactivation markers (`relative_mouse_mode: "0"`) are NEVER forwarded to the server.
/// They are handled entirely on the client side to reset local UI state (cursor visibility,
/// pointer lock, etc.). The server does not rely on deactivation markers and should not
/// expect to receive them.
///
/// **Contract (Flutter side MUST adhere to):**
/// 1. `relative_mouse_mode` field is ONLY present on activation/deactivation marker messages,
///    NEVER on normal pointer events (move, button, scroll).
/// 2. Deactivation marker: `{"relative_mouse_mode": "0"}` - local-only, never forwarded.
/// 3. Activation marker: `{"relative_mouse_mode": "1", "type": "move_relative", "x": "0", "y": "0"}`
///    - MUST use `type="move_relative"` with `x="0"` and `y="0"` (safe no-op).
///    - Any other combination is dropped to prevent accidental cursor movement.
///
/// If these assumptions are violated (e.g., `relative_mouse_mode` is added to normal events),
/// legitimate mouse events may be silently dropped by the early-return logic below.
/// Queue admission is synchronous so bridge workers cannot reorder mouse transitions.
/// Network delivery remains owned by the existing bounded viewer command queue.
pub fn session_send_mouse(session_id: SessionID, msg: String) -> SyncReturn<()> {
    if let Ok(m) = serde_json::from_str::<HashMap<String, String>>(&msg) {
        // Relative mouse mode marker validation (Flutter-only).
        // This only validates and filters markers; the server tracks per-connection
        // relative-movement processing state but not mode activation/deactivation.
        // See doc comment above for the message contract.
        if let Some(v) = m.get("relative_mouse_mode") {
            let active = matches!(v.as_str(), "1" | "Y" | "on");

            // Disable marker: local-only, never forwarded to the server.
            // The server does not track mode deactivation; it simply stops receiving
            // relative move events when the client exits relative mouse mode.
            if !active {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                crate::keyboard::set_relative_mouse_mode_state(false);
                return SyncReturn(());
            }

            // Enable marker: validate BEFORE setting state to avoid desync.
            // This ensures we only mark as active if the marker will actually be forwarded.

            // Enable marker is allowed to go through only if it's a safe no-op relative move.
            // This avoids accidentally moving the remote cursor (e.g. if type/x/y are missing).
            let msg_type = m.get("type").map(|t| t.as_str());
            if msg_type != Some("move_relative") {
                log::warn!(
                    "relative_mouse_mode activation marker has invalid type: {:?}, expected 'move_relative'. Dropping.",
                    msg_type
                );
                return SyncReturn(());
            }
            let x_marker = m
                .get("x")
                .map(|x| x.parse::<i32>().unwrap_or(0))
                .unwrap_or(0);
            let y_marker = m
                .get("y")
                .map(|y| y.parse::<i32>().unwrap_or(0))
                .unwrap_or(0);
            if x_marker != 0 || y_marker != 0 {
                log::warn!(
                    "relative_mouse_mode activation marker has non-zero coordinates: x={}, y={}. Dropping.",
                    x_marker, y_marker
                );
                return SyncReturn(());
            }

            // Guard against unexpected fields that could turn this no-op into a real event.
            if m.contains_key("buttons")
                || m.contains_key("alt")
                || m.contains_key("ctrl")
                || m.contains_key("shift")
                || m.contains_key("command")
            {
                log::warn!(
                    "relative_mouse_mode activation marker contains unexpected fields (buttons/alt/ctrl/shift/command). Dropping."
                );
                return SyncReturn(());
            }

            // All validation passed - marker will be forwarded as a no-op relative move.
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            crate::keyboard::set_relative_mouse_mode_state(true);
        }

        let alt = m.get("alt").is_some();
        let ctrl = m.get("ctrl").is_some();
        let shift = m.get("shift").is_some();
        let command = m.get("command").is_some();
        let x = m
            .get("x")
            .map(|x| x.parse::<i32>().unwrap_or(0))
            .unwrap_or(0);
        let y = m
            .get("y")
            .map(|x| x.parse::<i32>().unwrap_or(0))
            .unwrap_or(0);
        let mut mask = 0;
        if let Some(_type) = m.get("type") {
            mask = match _type.as_str() {
                "down" => MOUSE_TYPE_DOWN,
                "up" => MOUSE_TYPE_UP,
                "wheel" => MOUSE_TYPE_WHEEL,
                "trackpad" => MOUSE_TYPE_TRACKPAD,
                "move_relative" => MOUSE_TYPE_MOVE_RELATIVE,
                _ => 0,
            };
        }
        if let Some(buttons) = m.get("buttons") {
            mask |= match buttons.as_str() {
                "left" => MOUSE_BUTTON_LEFT,
                "right" => MOUSE_BUTTON_RIGHT,
                "wheel" => MOUSE_BUTTON_WHEEL,
                "back" => MOUSE_BUTTON_BACK,
                "forward" => MOUSE_BUTTON_FORWARD,
                _ => 0,
            } << 3;
        }
        if let Some(session) = sessions::get_session_by_session_id(&session_id) {
            session.send_mouse(mask, x, y, alt, ctrl, shift, command);
        }
    }
    SyncReturn(())
}

pub fn session_restart_remote_device(
    session_id: SessionID,
    client_owner_id: SessionID,
) -> Result<()> {
    sessions::request_remote_restart_for_exact_ui_owner(&session_id, &client_owner_id)
}

pub fn session_get_conn_session_id(session_id: SessionID) -> SyncReturn<String> {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        SyncReturn(session.lc.read().unwrap().session_id.to_string())
    } else {
        SyncReturn("".to_owned())
    }
}

pub fn session_alternative_codecs(session_id: SessionID) -> String {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        let msg = HashMap::from([("vp8", session.is_vp8_available())]);
        serde_json::ser::to_string(&msg).unwrap_or("".to_owned())
    } else {
        String::new()
    }
}

pub fn session_change_prefer_codec(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.update_supported_decodings();
    }
}

pub fn session_on_waiting_for_image_dialog_show(session_id: SessionID) {
    super::flutter::session_on_waiting_for_image_dialog_show(session_id);
}

pub fn session_toggle_virtual_display(session_id: SessionID, index: i32, on: bool) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.toggle_virtual_display(index, on);
        flutter::session_update_virtual_display(&session, index, on);
    }
}

/// On Android `MainApplication` sets it, because a service that starts at boot runs without Dart.
pub fn main_set_home_dir(_home: String) {
    #[cfg(target_os = "ios")]
    {
        *config::APP_HOME_DIR.write().unwrap() = _home;
    }
}

// This is a temporary method to get data dir for ios
pub fn main_get_data_dir_ios(app_dir: String) -> SyncReturn<String> {
    *config::APP_DIR.write().unwrap() = app_dir;
    let data_dir = config::Config::path("data");
    if !data_dir.exists() {
        if let Err(e) = std::fs::create_dir_all(&data_dir) {
            log::warn!("Failed to create data dir {}", e);
        }
    }
    SyncReturn(data_dir.to_string_lossy().to_string())
}

pub fn main_create_shortcut(_id: String) {
    #[cfg(windows)]
    create_shortcut(_id);
}

pub fn cm_send_chat(conn_id: i32, registry_generation: i64, msg: String) {
    #[cfg(not(any(target_os = "ios")))]
    crate::ui_cm_interface::send_chat(conn_id, registry_generation, msg);
}

pub fn cm_close_connection(conn_id: i32, registry_generation: i64) -> bool {
    #[cfg(not(any(target_os = "ios")))]
    {
        crate::ui_cm_interface::close(conn_id, registry_generation)
    }
    #[cfg(target_os = "ios")]
    {
        false
    }
}

pub fn cm_remove_disconnected_connection(conn_id: i32, registry_generation: i64) -> bool {
    #[cfg(not(any(target_os = "ios")))]
    {
        crate::ui_cm_interface::remove(conn_id, registry_generation)
    }
    #[cfg(target_os = "ios")]
    {
        false
    }
}

pub fn cm_should_hide() -> Result<bool> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        return Ok(crate::ipc::get_config("hide_cm")?
            .as_deref()
            .is_some_and(|value| value == "true"));
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Ok(crate::common::is_custom_client() && hbb_common::password_security::hide_cm())
    }
}

pub fn main_get_build_date() -> String {
    crate::BUILD_DATE.to_string()
}

pub fn translate(name: String, locale: String) -> SyncReturn<String> {
    SyncReturn(crate::client::translate_locale(name, &locale))
}

/// The number of the picture (`flutter::taken_frames`), or zero. Dart has to release it.
pub fn session_take_latest_rgba(
    session_id: SessionID,
    display: usize,
    publication: u64,
) -> SyncReturn<usize> {
    let frame = super::flutter::session_take_latest_rgba(session_id, display, publication);
    SyncReturn(frame.map_or(0, super::flutter::taken_frames::keep))
}

pub fn taken_rgba_address(number: usize) -> SyncReturn<usize> {
    SyncReturn(super::flutter::taken_frames::address(number))
}

pub fn taken_rgba_length(number: usize) -> SyncReturn<usize> {
    SyncReturn(super::flutter::taken_frames::length(number))
}

/// The native function that releases a picture by its number.
pub fn taken_rgba_release() -> SyncReturn<usize> {
    SyncReturn(super::flutter::taken_frames::release as usize)
}

pub fn session_take_cursor_position(
    session_id: SessionID,
    client_owner_id: SessionID,
    x: i32,
    y: i32,
    publication: u64,
) -> SyncReturn<bool> {
    SyncReturn(super::flutter::session_take_cursor_position(
        session_id,
        client_owner_id,
        x,
        y,
        publication,
    ))
}

pub fn session_take_cursor_shape(
    session_id: SessionID,
    client_owner_id: SessionID,
    id: String,
    revision: u64,
    publication: u64,
    accepted: bool,
) -> SyncReturn<bool> {
    SyncReturn(super::flutter::session_take_cursor_shape(
        session_id,
        client_owner_id,
        id,
        revision,
        publication,
        accepted,
    ))
}

pub fn session_register_pixelbuffer_texture(
    session_id: SessionID,
    client_owner_id: SessionID,
    display: usize,
    ptr: usize,
    register: bool,
) -> SyncReturn<bool> {
    SyncReturn(super::flutter::session_register_pixelbuffer_texture(
        session_id,
        client_owner_id,
        display,
        ptr,
        register,
    ))
}

pub fn version_to_number(v: String) -> SyncReturn<i64> {
    SyncReturn(hbb_common::get_version_number(&v))
}

pub fn option_synced() -> bool {
    crate::ui_interface::option_synced()
}

pub fn main_is_installed() -> SyncReturn<bool> {
    SyncReturn(is_installed())
}

pub fn main_init_input_source() -> SyncReturn<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::keyboard::input_source::init_input_source();
    SyncReturn(())
}

pub fn main_is_installed_lower_version() -> SyncReturn<bool> {
    SyncReturn(is_installed_lower_version())
}

pub fn main_is_installed_daemon(prompt: bool) -> SyncReturn<bool> {
    SyncReturn(is_installed_daemon(prompt))
}

pub fn main_is_process_trusted(prompt: bool) -> SyncReturn<bool> {
    SyncReturn(is_process_trusted(prompt))
}

pub fn main_is_can_screen_recording(prompt: bool) -> SyncReturn<bool> {
    SyncReturn(is_can_screen_recording(prompt))
}

pub fn main_is_can_input_monitoring(prompt: bool) -> SyncReturn<bool> {
    SyncReturn(is_can_input_monitoring(prompt))
}

pub fn main_is_share_rdp() -> SyncReturn<bool> {
    SyncReturn(is_share_rdp())
}

/// Whether the password of the service has to be changed in the window for administrators. Only on Windows.
pub fn main_needs_administrator_window() -> bool {
    #[cfg(windows)]
    return is_installed() && !crate::ipc::current_process_is_administrator().unwrap_or(false);
    #[cfg(not(windows))]
    false
}

/// Copies a password without leaving it in a clipboard history.
pub fn main_copy_secret(text: String) -> Result<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return Ok(crate::clipboard::copy_secret(text)?);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    Err(hbb_common::anyhow::anyhow!("the application copies this itself: {} characters", text.len()))
}

/// Opens it after Windows has asked. Returns false if the person at the screen does not agree.
pub fn main_open_administrator_window() -> Result<bool> {
    #[cfg(windows)]
    return Ok(crate::platform::windows::open_administrator_window()?);
    #[cfg(not(windows))]
    Ok(false)
}

pub fn main_can_request_share_rdp_change() -> bool {
    can_request_share_rdp_change()
}

pub fn main_set_share_rdp(enable: bool) -> Result<()> {
    set_share_rdp(enable)
}

pub fn set_cur_session_id(session_id: SessionID) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        set_cur_session_id_(session_id, &session.get_keyboard_mode())
    }
}

fn set_cur_session_id_(session_id: SessionID, _keyboard_mode: &str) {
    super::flutter::set_cur_session_id(session_id);
    #[cfg(windows)]
    crate::keyboard::update_grab_get_key_name(_keyboard_mode);
}

pub fn main_on_main_window_close() {
    // may called more than one times
    // R-X9 (slices 2-4): the portable-service shared-memory teardown
    // (drop_portable_service_shared_memory) is excised — the portable run-mode and its
    // shared memory no longer exist, so there is nothing to release on window close.
}

pub fn main_current_is_wayland() -> SyncReturn<bool> {
    SyncReturn(current_is_wayland())
}

pub fn main_hide_dock() -> SyncReturn<bool> {
    #[cfg(target_os = "macos")]
    crate::platform::macos::hide_dock();
    SyncReturn(true)
}

pub fn main_has_file_clipboard() -> SyncReturn<bool> {
    let ret = cfg!(any(target_os = "windows", feature = "unix-file-copy-paste",));
    SyncReturn(ret)
}

pub fn cm_init() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::flutter::connection_manager::cm_init();
}

/// Start an ipc server for receiving the url scheme.
///
/// * Should only be called in the main flutter window.
pub fn main_start_ipc_url_server() {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    std::thread::spawn(move || crate::server::start_ipc_url_server());
}

pub fn main_test_wallpaper(_second: u64) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    std::thread::spawn(move || match crate::platform::WallPaperRemover::new() {
        Ok(_remover) => {
            std::thread::sleep(std::time::Duration::from_secs(_second));
        }
        Err(e) => {
            log::info!("create wallpaper remover failed: {:?}", e);
        }
    });
}

pub fn main_support_remove_wallpaper() -> bool {
    support_remove_wallpaper()
}

pub fn is_incoming_only() -> SyncReturn<bool> {
    SyncReturn(config::is_incoming_only())
}

pub fn is_outgoing_only() -> SyncReturn<bool> {
    SyncReturn(config::is_outgoing_only())
}

pub fn is_custom_client() -> SyncReturn<bool> {
    SyncReturn(crate::common::is_custom_client())
}

pub fn is_disable_settings() -> SyncReturn<bool> {
    SyncReturn(config::is_disable_settings())
}

// R-G4 / R-SV6 (§19): the account / address-book / "Accessible devices" (group) subsystem is EXCISED
// from the front-end and its models, so the `is_disable_ab` / `is_disable_account` /
// `is_disable_group_panel` FFI resolvers (whose only Dart callers were the now-deleted ab/group
// models) are removed — the feature is deleted, not runtime-gated behind a disable-* option.

/// Send a url scheme through the ipc.
#[allow(unused_variables)]
pub fn send_url_scheme(_url: String) {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    std::thread::spawn(move || crate::handle_url_scheme(_url));
}

pub fn is_support_multi_ui_session(version: String) -> SyncReturn<bool> {
    SyncReturn(crate::common::is_support_multi_ui_session(&version))
}

pub fn is_selinux_enforcing() -> SyncReturn<bool> {
    #[cfg(target_os = "linux")]
    {
        SyncReturn(crate::platform::linux::is_selinux_enforcing())
    }
    #[cfg(not(target_os = "linux"))]
    {
        SyncReturn(false)
    }
}

pub fn main_supported_privacy_mode_impls() -> SyncReturn<String> {
    SyncReturn(
        serde_json::to_string(&crate::privacy_mode::get_supported_privacy_mode_impl())
            .unwrap_or_default(),
    )
}

pub fn main_supported_input_source() -> SyncReturn<String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        SyncReturn("".to_owned())
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        SyncReturn(
            serde_json::to_string(&crate::keyboard::input_source::get_supported_input_source())
                .unwrap_or_default(),
        )
    }
}

// R-X7 / §18: the 2FA/Telegram-bot machinery is FULLY excised. The Flutter setup FFI
// (main_generate2fa / main_verify2fa / main_has_valid_2fa_sync / main_verify_bot /
// main_has_valid_bot_sync) was removed first (dbbb152); the Sciter-coupled remainder — the
// ui_interface backends, the ui.rs/remote.rs FFI, src/auth_2fa.rs, the totp-rs + qrcode-generator
// deps, and the Auth2FA proto field + viewer-side send2fa sender — are now gone too. No 2FA
// second-authentication path survives on either side or on the wire (R-X7 complete).

pub fn main_get_hard_option(key: String) -> SyncReturn<String> {
    SyncReturn(get_hard_option(key))
}

pub fn main_get_buildin_option(key: String) -> SyncReturn<String> {
    SyncReturn(get_builtin_option(&key))
}

pub fn main_max_encrypt_len() -> SyncReturn<usize> {
    SyncReturn(max_encrypt_len())
}

pub fn session_request_new_display_init_msgs(session_id: SessionID, display: usize) {
    if let Some(session) = sessions::get_session_by_session_id(&session_id) {
        session.request_init_msgs(display);
    }
}

pub fn main_audio_support_loopback() -> SyncReturn<bool> {
    #[cfg(target_os = "windows")]
    let is_surpport = true;
    #[cfg(feature = "screencapturekit")]
    let is_surpport = crate::audio_service::is_screen_capture_kit_available();
    #[cfg(not(any(target_os = "windows", feature = "screencapturekit")))]
    let is_surpport = false;
    SyncReturn(is_surpport)
}

pub fn main_next_file_job_id() -> Result<SyncReturn<i32>> {
    Ok(SyncReturn(hbb_common::fs::get_next_job_id()?))
}

#[cfg(test)]
mod file_job_id_tests {
    use super::*;

    #[test]
    fn typed_file_job_ids_use_the_process_allocator() {
        let first = main_next_file_job_id().expect("allocate the first native file-job ID").0;
        let second = main_next_file_job_id().expect("allocate the next native file-job ID").0;
        assert!(first > 0);
        assert_eq!(second, first + 1);
    }
}

pub fn main_get_common(key: String) -> String {
    if key == "has-gnome-shortcuts-inhibitor-permission" {
        #[cfg(target_os = "linux")]
        return crate::platform::linux::has_gnome_shortcuts_inhibitor_permission().to_string();
        #[cfg(not(target_os = "linux"))]
        return false.to_string();
    } else if key == "desktop-ending" {
        #[cfg(target_os = "linux")]
        return crate::platform::linux::is_desktop_ending().to_string();
        #[cfg(not(target_os = "linux"))]
        return false.to_string();
    } else if key == "viewer-file" {
        // Empty for the installed program.
        use config::SettingsBeside::*;
        return match config::settings_beside() {
            _ if !config::keeps_nothing() => "",
            Impossible => "alone",
            No => "nothing",
            Yes => "beside",
            OfAnotherCopy => "of-another-copy",
            OnlyRead => "only-read",
            Failed => "failed",
            StillThere => "still-there",
        }
        .to_owned();
    } else if key == "permanent-password-is-common" {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        return crate::ipc::is_permanent_password_common()
            .map_or_else(String::new, |common| common.to_string());
        #[cfg(any(target_os = "android", target_os = "ios"))]
        return "".to_owned();
    } else if key == "permanent-password-set" {
        return ui_interface::is_permanent_password_set()
            .map_or_else(String::new, |set| set.to_string());
    } else if key == "permanent-password-user-owned-writable" {
        return ui_interface::can_set_user_owned_permanent_password().to_string();
    } else if key == "permanent-password-writable" {
        return ui_interface::can_set_permanent_password().to_string();
    } else if key == "failed-update" {
        #[cfg(any(windows, target_os = "linux"))]
        return crate::trial::failed_update().unwrap_or_default();
        #[cfg(not(any(windows, target_os = "linux")))]
        return "".to_owned();
    } else if key == "direct-listener-bound" {
        // T1 / BR-4: on the desktop the GUI is a SEPARATE process from the `--server` that binds
        // :21118, so reading its own atomic would always be false. Query the daemon's real
        // atomic over the main "" IPC channel; a dead/wedged service (no IPC) honestly reads as
        // NOT bound, so the desktop status reflects a wedge instead of the old green lie.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        return crate::ipc::get_direct_listener_state().to_owned();
        #[cfg(any(target_os = "android", target_os = "ios"))]
        return false.to_string();
    } else if key == "public-port" {
        // Empty if nobody says it.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        return crate::ipc::public_port::current().map_or_else(
            |err| {
                log::trace!("The public port is not known: {err}");
                String::new()
            },
            |report| serde_json::to_string(&report).unwrap_or_default(),
        );
        #[cfg(any(target_os = "android", target_os = "ios"))]
        return String::new();
    } else if key == "direct-listener-state" {
        // R-D7a / R-G1: Android runs the listener in this process, so this is the state of the
        // socket itself and, while the port is closed, the reason.
        #[cfg(target_os = "android")]
        return crate::direct_service::android_listener_ui_state();
        #[cfg(not(target_os = "android"))]
        return "".to_owned();
    } else {
        "".to_owned()
    }
}

pub fn main_get_common_sync(key: String) -> SyncReturn<String> {
    SyncReturn(main_get_common(key))
}

pub fn main_set_common(_key: String, _value: String) {
    if _key == "viewer-file-keeps-settings" {
        let result = match _value.as_str() {
            "Y" => config::keep_settings_beside(),
            "N" => config::delete_settings_beside(),
            "again" => config::finish_settings_beside(),
            // For somebody who has not expected to find any.
            _ => config::leave_settings_beside(),
        };
        if let Err(err) = result {
            log::error!("The settings beside the viewer stay as they are: {err}");
        }
        return;
    }
    #[cfg(target_os = "linux")]
    if _key == "clear-gnome-shortcuts-inhibitor-permission" {
        std::thread::spawn(move || {
            let (success, msg) =
                match crate::platform::linux::clear_gnome_shortcuts_inhibitor_permission() {
                    Ok(_) => (true, "".to_owned()),
                    Err(e) => (false, e.to_string()),
                };
            let data = HashMap::from([
                (
                    "name",
                    serde_json::json!("clear-gnome-shortcuts-inhibitor-permission-res"),
                ),
                ("success", serde_json::json!(success)),
                ("msg", serde_json::json!(msg)),
            ]);
            let _res = flutter::push_global_event(
                flutter::APP_TYPE_MAIN,
                serde_json::ser::to_string(&data).unwrap_or("".to_owned()),
            );
        });
    }
}

pub fn session_get_common_sync(
    session_id: SessionID,
    key: String,
    param: String,
) -> SyncReturn<Option<String>> {
    SyncReturn(session_get_common(session_id, key, param))
}

pub fn session_get_common(
    session_id: SessionID,
    key: String,
    #[allow(unused_variables)] param: String,
) -> Option<String> {
    if let Some(s) = sessions::get_session_by_session_id(&session_id) {
        let v = if key == "is_screenshot_supported" {
            s.is_screenshot_supported().to_string()
        } else {
            "".to_owned()
        };
        Some(v)
    } else {
        None
    }
}

#[cfg(target_os = "android")]
pub mod server_side {
    use super::SessionID;
    use hbb_common::{config, log};
    use jni::{
        errors::{Error as JniError, Result as JniResult},
        objects::{JByteArray, JClass, JObject, JString},
        sys::{jboolean, jint, jlong, jstring},
        JNIEnv,
    };

    use crate::start_server;

    struct AndroidDirectServerWorkerGuard(u64);

    impl Drop for AndroidDirectServerWorkerGuard {
        fn drop(&mut self) {
            if crate::direct_service::android_note_worker_exit(self.0) {
                if let Err(error) =
                    scrap::android::call_main_service_listener_worker_stopped_for_generation(self.0)
                {
                    log::error!(
                        "Could not publish Android listener worker convergence for generation {}: {error}",
                        self.0
                    );
                }
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_setMobileAtRestStorageKey(
        env: JNIEnv,
        _class: JClass,
        key: JByteArray,
    ) -> jboolean {
        let mut env = env;
        let key = match env.convert_byte_array(&key) {
            Ok(key) => key,
            Err(err) => {
                log::error!("Failed to receive Android at-rest storage key: {err}");
                return jboolean::from(false);
            }
        };
        match hbb_common::set_mobile_at_rest_storage_key(&key) {
            Ok(()) => jboolean::from(true),
            Err(err) => {
                log::error!("Rejected Android at-rest storage key: {err}");
                jboolean::from(false)
            }
        }
    }

    /// The shared storage, where file transfers begin.
    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_setSharedStorageDirectory(
        mut env: JNIEnv,
        _class: JClass,
        path: JString,
    ) {
        match env.get_string(&path) {
            Ok(path) => *config::APP_HOME_DIR.write().unwrap() = path.into(),
            Err(error) => log::error!("Failed to receive the shared storage directory: {error}"),
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_startServer(
        env: JNIEnv,
        _class: JClass,
        service: JObject,
    ) -> jlong {
        log::debug!("startServer from jvm");
        if let Err(error) = config::android_app_dir() {
            log::error!("startServer refused an uninitialized Android app directory: {error}");
            return 0;
        }
        // Before the callback owner is locked below: the last report of the old worker needs it.
        crate::direct_service::android_wait_for_ended_worker();
        // R-D7a/R-S11hq: reserve and bind a fresh exact Service generation, but do not spawn the
        // direct listener yet. Kotlin must first complete its screen/status/voice transaction and
        // open controlled-callback admission; activateServer then proves this same object and
        // generation before the listener thread can exist. This removes the pre-admission accept
        // window while retaining the exact captured generation used by the server thread.
        let Some(generation) = scrap::android::bind_main_service_generation(
            &env,
            &service,
            crate::direct_service::android_begin_generation,
            |generation| {
                let _ = crate::direct_service::android_request_stop(generation);
            },
        ) else {
            log::error!("startServer could not reserve an exact MainService generation");
            return 0;
        };
        generation as jlong
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_activateServer(
        env: JNIEnv,
        _class: JClass,
        service: JObject,
        generation: jlong,
    ) -> jboolean {
        if generation <= 0 || service.is_null() {
            log::error!("activateServer rejected invalid generation {generation}");
            return jboolean::from(false);
        }
        let generation = generation as u64;
        if !scrap::android::claim_main_service_listener_start(&env, &service, generation) {
            log::error!(
                "activateServer rejected an unowned or already-started generation {generation}"
            );
            return jboolean::from(false);
        }
        if !crate::direct_service::android_activate_generation(generation) {
            log::error!(
                "activateServer could not activate reserved listener generation {generation}"
            );
            let _ = scrap::android::deactivate_main_service_generation(
                &env,
                &service,
                generation,
                crate::direct_service::android_request_stop,
            );
            return jboolean::from(false);
        }
        let (start_tx, start_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let listener_cancellation = hbb_common::tokio_util::sync::CancellationToken::new();
        let worker_cancellation = listener_cancellation.clone();
        match std::thread::Builder::new()
            .name("android-direct-service".to_owned())
            .spawn(move || {
                let _worker_guard = AndroidDirectServerWorkerGuard(generation);
                if start_rx.recv().is_ok() {
                    start_server(true, generation, worker_cancellation);
                }
            }) {
            Ok(worker) => {
                if let Err(worker) = crate::direct_service::android_register_worker(
                    generation,
                    worker,
                    listener_cancellation,
                ) {
                    drop(start_tx);
                    if worker.join().is_err() {
                        log::warn!(
                            "Unregistered Android listener worker generation {generation} panicked while stopping"
                        );
                    }
                    let _ = scrap::android::deactivate_main_service_generation(
                        &env,
                        &service,
                        generation,
                        crate::direct_service::android_request_stop,
                    );
                    return jboolean::from(false);
                }
                if start_tx.send(()).is_err() {
                    log::error!(
                        "Android listener worker generation {generation} exited before its start gate"
                    );
                    let _ = scrap::android::deactivate_main_service_generation(
                        &env,
                        &service,
                        generation,
                        crate::direct_service::android_request_stop,
                    );
                    return jboolean::from(false);
                }
                jboolean::from(true)
            }
            Err(error) => {
                log::error!(
                    "activateServer could not spawn listener generation {generation}: {error}"
                );
                let _ = crate::direct_service::android_note_worker_start_failed(generation);
                let _ = scrap::android::deactivate_main_service_generation(
                    &env,
                    &service,
                    generation,
                    crate::direct_service::android_request_stop,
                );
                jboolean::from(false)
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_isServerGenerationActive(
        env: JNIEnv,
        _class: JClass,
        service: JObject,
        generation: jlong,
    ) -> jboolean {
        if generation <= 0 || service.is_null() {
            return jboolean::from(false);
        }
        let generation = generation as u64;
        jboolean::from(
            scrap::android::owns_main_service_generation(&env, &service, generation)
                && crate::direct_service::android_generation_is_active(generation),
        )
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_deactivateServer(
        env: JNIEnv,
        _class: JClass,
        service: JObject,
        generation: jlong,
    ) -> jboolean {
        log::debug!("deactivateServer from jvm");
        if generation <= 0 || service.is_null() {
            log::error!("deactivateServer rejected invalid generation {generation}");
            return jboolean::from(false);
        }
        let generation = generation as u64;
        // Do not deactivate past an accepted Service callback whose registry owner has not yet
        // committed and published. Kotlin retires its controlled resources only after this
        // barrier returns, so no old-generation add can appear after that retirement.
        let retired = crate::ui_cm_interface::with_cm_admission_barrier(|| {
            scrap::android::deactivate_main_service_generation(
                &env,
                &service,
                generation,
                crate::direct_service::android_request_stop,
            )
        });
        if !retired {
            log::warn!(
                "deactivateServer could not stop the exact owned MainService listener generation {generation}"
            );
        }
        jboolean::from(retired)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_retireServerGeneration(
        env: JNIEnv,
        _class: JClass,
        service: JObject,
        generation: jlong,
    ) -> jboolean {
        log::debug!("retireServerGeneration from jvm");
        if generation <= 0 || service.is_null() {
            log::error!("retireServerGeneration rejected invalid generation {generation}");
            return jboolean::from(false);
        }
        let generation = generation as u64;
        let retired = scrap::android::retire_main_service_generation(
            &env,
            &service,
            generation,
            crate::direct_service::android_generation_is_inactive,
        );
        if !retired {
            log::warn!(
                "retireServerGeneration could not finalize the exact inactive MainService generation {generation}"
            );
        }
        jboolean::from(retired)
    }

    fn parse_client_session_owner(env: &mut JNIEnv, value: &JString) -> Option<SessionID> {
        let value: String = env.get_string(value).ok()?.into();
        SessionID::parse_str(&value).ok()
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_beginClientSessionOwner(
        _env: JNIEnv,
        _class: JClass,
    ) -> jlong {
        match crate::flutter::begin_android_client_owner() {
            Some(generation) => generation as jlong,
            None => {
                log::error!("Android client owner generation space is exhausted");
                0
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_registerClientSessionOwner(
        env: JNIEnv,
        _class: JClass,
        generation: jlong,
        session_id: JString,
    ) -> jboolean {
        let Ok(generation) = u64::try_from(generation) else {
            return jboolean::from(false);
        };
        if generation == 0 {
            return jboolean::from(false);
        }
        let mut env = env;
        let Some(session_id) = parse_client_session_owner(&mut env, &session_id) else {
            log::warn!("Rejected malformed Android client session owner UUID");
            return jboolean::from(false);
        };
        jboolean::from(crate::flutter::bind_android_client_owner(
            generation, session_id,
        ))
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_resumeClientSessionOwner(
        env: JNIEnv,
        _class: JClass,
        generation: jlong,
        session_id: JString,
    ) -> jlong {
        let Ok(generation) = u64::try_from(generation) else {
            return 0;
        };
        if generation == 0 {
            return 0;
        }
        let mut env = env;
        let Some(session_id) = parse_client_session_owner(&mut env, &session_id) else {
            log::warn!("Rejected malformed Android client session owner UUID at Activity resume");
            return 0;
        };
        crate::flutter::resume_android_client_owner(generation, session_id)
            .and_then(|generation| jlong::try_from(generation).ok())
            .unwrap_or(0)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_retireClientSessions(
        env: JNIEnv,
        _class: JClass,
        generation: jlong,
        session_id: JString,
    ) -> jint {
        let Ok(generation) = u64::try_from(generation) else {
            return 0;
        };
        if generation == 0 {
            return 0;
        }
        let mut env = env;
        let Some(session_id) = parse_client_session_owner(&mut env, &session_id) else {
            log::warn!("Ignored malformed Android client session owner UUID at teardown");
            return 0;
        };
        let (peer_count, ui_count) =
            crate::flutter::retire_android_client_owner(generation, &session_id);
        if peer_count != 0 || ui_count != 0 {
            log::info!(
                "Retired {peer_count} Android client peer session(s) ({ui_count} UI handler(s)) into the exact background drain for Activity owner generation {generation}"
            );
        }
        i32::try_from(peer_count).unwrap_or(i32::MAX)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_ffi_FFI_translateLocale(
        env: JNIEnv,
        _class: JClass,
        locale: JString,
        input: JString,
    ) -> jstring {
        let mut env = env;
        let res = if let (Ok(input), Ok(locale)) = (env.get_string(&input), env.get_string(&locale))
        {
            let input: String = input.into();
            let locale: String = locale.into();
            crate::client::translate_locale(input, &locale)
        } else {
            "".into()
        };
        return env.new_string(res).unwrap_or(input).into_raw();
    }
}
