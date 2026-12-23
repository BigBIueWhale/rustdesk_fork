#[cfg(any(target_os = "android", target_os = "ios"))]
use hbb_common::password_security;
#[cfg(feature = "flutter")]
use hbb_common::config::PeerListInfo;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::sleep;
use hbb_common::{
    bytes::Bytes,
    config::{self, keys::*, Config, LocalConfig, PeerConfig, CONNECT_TIMEOUT},
    directories_next,
    futures::future::join_all,
    log, tokio,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use crate::password_mutation::PasswordMutationOutcome;

#[path = "ui_interface/recording_setting.rs"]
pub(crate) mod recording_setting;

#[cfg(not(any(target_os = "ios")))]
use crate::ipc;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
lazy_static::lazy_static! {
    static ref OPTION_SYNCED: Arc<Mutex<bool>> = Default::default();
    static ref OPTIONS : Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(Config::get_options()));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static OPTION_STATUS_SYNC: std::sync::Once = std::sync::Once::new();

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static INCOMING_RECORDING_STATUS: Mutex<Option<crate::incoming_recording_status::IncomingRecordingStatus>> = Mutex::new(None);

pub fn incoming_recording_status() -> Option<crate::incoming_recording_status::IncomingRecordingStatus> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    { *INCOMING_RECORDING_STATUS.lock().unwrap() }
    #[cfg(target_os = "android")]
    { Some(crate::server::incoming_recording::snapshot()) }
    #[cfg(target_os = "ios")]
    { None }
}

#[cfg(target_os = "windows")]
lazy_static::lazy_static! {
    pub static ref IS_FILE_TRANSFER_ENABLED: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
}

// R-X1 / R-SV2 (§18): ui_interface::update_me (the cross-platform self-updater dispatch) is excised —
// there is no self-update path; the fork ships SHA-pinned releases (R-B2), never fetch-and-run.

#[inline]
pub fn refresh_options() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        *OPTIONS.lock().unwrap() = Config::get_options();
    }
}

#[inline]
pub fn get_option<T: AsRef<str>>(key: T) -> String {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let map = OPTIONS.lock().unwrap();
        if let Some(v) = map.get(key.as_ref()) {
            v.to_owned()
        } else {
            "".to_owned()
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Config::get_option(key.as_ref())
    }
}

#[inline]
pub fn use_texture_render() -> bool {
    #[cfg(target_os = "android")]
    return false;
    #[cfg(target_os = "ios")]
    return false;

    #[cfg(target_os = "macos")]
    return cfg!(feature = "flutter")
        && LocalConfig::get_option(config::keys::OPTION_TEXTURE_RENDER) == "Y";

    #[cfg(target_os = "linux")]
    return cfg!(feature = "flutter")
        && LocalConfig::get_option(config::keys::OPTION_TEXTURE_RENDER) != "N";

    #[cfg(target_os = "windows")]
    {
        if !cfg!(feature = "flutter") {
            return false;
        }
        // https://learn.microsoft.com/en-us/windows/win32/sysinfo/targeting-your-application-at-windows-8-1
        #[cfg(debug_assertions)]
        let default_texture = true;
        #[cfg(not(debug_assertions))]
        let default_texture = crate::platform::is_win_10_or_greater();
        if default_texture {
            LocalConfig::get_option(config::keys::OPTION_TEXTURE_RENDER) != "N"
        } else {
            return LocalConfig::get_option(config::keys::OPTION_TEXTURE_RENDER) == "Y";
        }
    }
}

#[inline]
pub fn is_option_fixed(key: &str) -> bool {
    config::OVERWRITE_DISPLAY_SETTINGS
        .read()
        .unwrap()
        .contains_key(key)
        || config::OVERWRITE_LOCAL_SETTINGS
            .read()
            .unwrap()
            .contains_key(key)
        || config::OVERWRITE_SETTINGS.read().unwrap().contains_key(key)
        // R-S16(d): a key pinned by the controlled-side policy funnel is ALSO immutable — its writes are
        // rejected by is_option_can_save / the Config::get_option funnel returns the policy verbatim. The
        // OVERWRITE_* maps only fill from a RustDesk-SIGNED config blob a sovereign fork never has, so without
        // this every PINNED control (Access-Mode, the permission checkboxes, Stop-service, enable-terminal, …)
        // rendered EDITABLE and its write then silently no-op'd / snapped back — a control that does nothing.
        // Reporting pinned keys as fixed greys them, matching the enforced policy (R-G4 / R-X7a / R-X8).
        || config::keys::PINNED_SETTINGS.iter().any(|(k, _)| *k == key)
}

#[inline]
pub fn get_local_option(key: String) -> String {
    crate::get_local_option(&key)
}

#[inline]
#[cfg(feature = "flutter")]
pub fn get_hard_option(key: String) -> String {
    config::HARD_SETTINGS
        .read()
        .unwrap()
        .get(&key)
        .cloned()
        .unwrap_or_default()
}

#[inline]
pub fn get_builtin_option(key: &str) -> String {
    crate::get_builtin_option(key)
}

#[inline]
pub fn set_local_option(key: String, value: String) -> hbb_common::ResultType<()> {
    LocalConfig::set_option(key, value)
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn get_local_flutter_option(key: String) -> String {
    LocalConfig::get_flutter_option(&key)
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn set_local_flutter_option(key: String, value: String) -> hbb_common::ResultType<()> {
    LocalConfig::set_flutter_option(key, value)
}

#[cfg(feature = "flutter")]
#[inline]
pub fn get_kb_layout_type() -> String {
    LocalConfig::get_kb_layout_type()
}

#[cfg(feature = "flutter")]
#[inline]
pub fn set_kb_layout_type(kb_layout_type: String) -> hbb_common::ResultType<()> {
    LocalConfig::set_kb_layout_type(kb_layout_type)
}

#[inline]
pub fn get_peer_credential_status(id: String) -> hbb_common::ResultType<config::PeerCredentialStatus> {
    PeerConfig::credential_status(&id)
}

#[inline]
pub fn forget_password(id: String) -> hbb_common::ResultType<()> {
    PeerConfig::forget_password(&id)
}

#[inline]
pub fn get_peer_option(id: String, name: String) -> String {
    match PeerConfig::read_option(&id, &name) {
        Ok(value) => value,
        Err(err) => {
            log::error!("Failed to read peer option: {err}");
            String::new()
        }
    }
}

#[inline]
#[cfg(feature = "flutter")]
pub fn get_peer_flutter_option(id: String, name: String) -> String {
    match PeerConfig::load(&id) {
        Ok(mut config) => config.ui_flutter.remove(&name).unwrap_or_default(),
        Err(err) => {
            log::error!("Failed to read peer option: {err}");
            String::new()
        }
    }
}

#[inline]
#[cfg(feature = "flutter")]
pub fn set_peer_flutter_option(id: String, name: String, value: String) {
    let saved = PeerConfig::load_for_write(&id).and_then(|mut config| {
        if value.is_empty() {
            config.ui_flutter.remove(&name);
        } else {
            config.ui_flutter.insert(name, value);
        }
        config.store(&id)
    });
    if let Err(err) = saved {
        log::error!("Failed to save peer option: {err}");
    }
}

#[inline]
pub fn set_peer_option(id: String, name: String, value: String) -> hbb_common::ResultType<()> {
    PeerConfig::set_option(&id, &name, value)
}

#[inline]
pub fn get_options() -> String {
    let options = {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            OPTIONS.lock().unwrap()
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            Config::get_options()
        }
    };
    let mut m = serde_json::Map::new();
    for (k, v) in options.iter() {
        m.insert(k.into(), v.to_owned().into());
    }
    serde_json::to_string(&m).unwrap_or_default()
}

#[inline]
#[cfg(feature = "flutter")]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn get_sound_inputs() -> Vec<(String, String)> {
    let mut a = Vec::new();
    #[cfg(not(target_os = "linux"))]
    {
        fn get_sound_inputs_() -> Vec<String> {
            let mut out = Vec::new();
            use cpal::traits::{DeviceTrait, HostTrait};
            // Do not use `cpal::host_from_id(cpal::HostId::ScreenCaptureKit)` for feature = "screencapturekit"
            // Because we explicitly handle the "System Sound" device.
            let host = cpal::default_host();
            if let Ok(devices) = host.devices() {
                for device in devices {
                    if device.default_input_config().is_err() {
                        continue;
                    }
                    if let Ok(name) = device.name() {
                        out.push(name);
                    }
                }
            }
            out
        }

        let inputs = Arc::new(Mutex::new(Vec::new()));
        let cloned = inputs.clone();
        // can not call below in UI thread, because conflict with sciter sound com initialization
        std::thread::spawn(move || *cloned.lock().unwrap() = get_sound_inputs_())
            .join()
            .ok();
        for name in inputs.lock().unwrap().drain(..) {
            a.push((name.clone(), name));
        }
    }
    #[cfg(target_os = "linux")]
    {
        a = crate::platform::linux::get_pa_sources();
    }
    a
}

#[cfg(all(test, target_os = "linux", feature = "flutter"))]
#[path = "ui_interface/option_tests.rs"]
mod option_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", feature = "flutter"))]
#[path = "ui_interface/keep_nothing_tests.rs"]
mod keep_nothing_tests;
#[cfg(all(test, target_os = "linux", feature = "flutter"))]
#[path = "ui_interface/system_password_tests.rs"]
mod system_password_tests;

#[inline]
pub fn set_option(key: String, value: String) -> hbb_common::ResultType<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let effective = if config::keeps_nothing() {
            Config::set_option(key.clone(), value)?;
            Config::get_option(&key)
        } else {
            ipc::set_option(&key, &value)?
        };
        {
            let mut options = OPTIONS.lock().unwrap();
            if effective.is_empty() {
                options.remove(&key);
            } else {
                options.insert(key.clone(), effective);
            }
        }
        if key == "audio-input" {
            crate::audio_service::restart();
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let audio_input = key == "audio-input";
        Config::set_option(key, value)?;
        if audio_input {
            #[cfg(not(target_os = "ios"))]
            crate::audio_service::restart();
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[inline]
pub fn is_installed() -> bool {
    crate::platform::is_installed()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[inline]
pub fn is_installed() -> bool {
    false
}

#[inline]
pub fn can_request_share_rdp_change() -> bool {
    #[cfg(windows)]
    {
        return match crate::platform::windows::can_request_service_owned_share_rdp_change() {
            Ok(available) => available,
            Err(err) => {
                log::warn!(
                    "Failed to prove local availability of the Windows RDP-sharing request: {err}"
                );
                false
            }
        };
    }
    #[cfg(not(windows))]
    false
}

#[inline]
pub fn is_share_rdp() -> bool {
    #[cfg(windows)]
    return crate::platform::windows::is_share_rdp();
    #[cfg(not(windows))]
    return false;
}

#[inline]
pub fn set_share_rdp(_enable: bool) -> hbb_common::ResultType<()> {
    #[cfg(windows)]
    {
        return crate::ipc::set_service_owned_share_rdp(_enable);
    }
    #[cfg(not(windows))]
    Err(hbb_common::anyhow::anyhow!(
        "RDP session sharing is available only on Windows"
    ))
}

#[inline]
pub fn is_installed_lower_version() -> bool {
    #[cfg(not(windows))]
    return false;
    #[cfg(windows)]
    {
        let b = crate::platform::windows::installed_build_date();
        return crate::BUILD_DATE.cmp(&b).is_gt();
    }
}

// R-X7: temporary_password()/update_temporary_password() removed with the OTP credential.

#[inline]
/// `None` if the server does not answer.
pub fn is_permanent_password_set() -> Option<bool> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    return Some(Config::has_permanent_password());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        ipc::is_permanent_password_set()
    }
}

/// hardened.1 also put the password of the computer into the settings of the user who had set it, where each of
/// his programs can read it. It goes there as soon as the service of this release has it.
#[cfg(windows)]
pub fn forget_password_of_service() {
    if !Config::keeps_password() || !crate::platform::is_installed() {
        return;
    }
    std::thread::spawn(|| loop {
        // On an installed computer, only the service answers this.
        if ipc::is_permanent_password_set() == Some(true) {
            match Config::forget_password_of_service() {
                Ok(()) => return log::info!("The password of the service is no longer in the settings of the user"),
                Err(err) => log::error!("The password of the service stays in the settings of the user: {err}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
}

pub fn can_set_user_owned_permanent_password() -> bool {
    if config::Config::is_disable_change_permanent_password() {
        return false;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        return true;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        crate::ipc::can_set_user_owned_permanent_password()
    }
}

pub fn can_set_permanent_password() -> bool {
    if config::Config::is_disable_change_permanent_password() {
        return false;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        return true;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        crate::ipc::can_set_permanent_password()
    }
}

pub fn set_permanent_password_with_result(password: String) -> PasswordMutationOutcome {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let result = {
        if !can_set_permanent_password() {
            return PasswordMutationOutcome::Denied;
        }
        #[cfg(target_os = "android")]
        let _change = match crate::before_unlock::PasswordChange::begin() {
            Ok(change) => change,
            Err(error) => {
                log::error!("The password stays as it is: {error}");
                return PasswordMutationOutcome::Failed;
            }
        };
        config::Config::set_permanent_password_persisted(&password).map(|accepted| {
            if accepted {
                PasswordMutationOutcome::Applied
            } else {
                PasswordMutationOutcome::Denied
            }
        })
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let result = {
        let password = crate::ipc::SensitivePassword::new(password);
        crate::ipc::set_permanent_password_sensitive(password)
    };
    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            log::warn!("Failed to set permanent password: {err}");
            PasswordMutationOutcome::Failed
        }
    }
}

#[inline]
pub fn get_peer_ui_info(id: String) -> hbb_common::ResultType<String> {
    PeerConfig::ui_info_json(&id)
}

#[inline]
pub fn get_fav() -> Vec<String> {
    LocalConfig::get_fav()
}

#[inline]
pub fn set_favorites(ids: Vec<String>, favorite: bool) -> hbb_common::ResultType<()> {
    LocalConfig::set_favorites(ids, favorite)
}

#[inline]
pub fn is_process_trusted(_prompt: bool) -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::macos::is_process_trusted(_prompt);
    #[cfg(not(target_os = "macos"))]
    return true;
}

#[inline]
pub fn is_can_screen_recording(_prompt: bool) -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::macos::is_can_screen_recording(_prompt);
    #[cfg(not(target_os = "macos"))]
    return true;
}

#[inline]
pub fn is_installed_daemon(_prompt: bool) -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::macos::is_installed_daemon(_prompt);
    #[cfg(not(target_os = "macos"))]
    return true;
}

#[inline]
#[cfg(feature = "flutter")]
pub fn is_can_input_monitoring(_prompt: bool) -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::macos::is_can_input_monitoring(_prompt);
    #[cfg(not(target_os = "macos"))]
    return true;
}

#[inline]
pub fn get_error() -> String {
    #[cfg(not(any(feature = "cli")))]
    #[cfg(target_os = "linux")]
    {
        let dtype = crate::platform::linux::get_display_server();
        if dtype != crate::platform::linux::DISPLAY_SERVER_X11 {
            return format!(
                "{} {}, {}",
                crate::client::translate("Unsupported display server".to_owned()),
                dtype,
                crate::client::translate("x11 expected".to_owned()),
            );
        }
    }
    return "".to_owned();
}

#[inline]
pub fn current_is_wayland() -> bool {
    #[cfg(target_os = "linux")]
    return crate::platform::linux::has_wayland_windows();
    #[cfg(not(target_os = "linux"))]
    return false;
}

#[inline]
pub fn get_version() -> String {
    crate::VERSION.to_owned()
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn get_app_name() -> String {
    crate::get_app_name()
}

#[cfg(windows)]
#[inline]
pub fn create_shortcut(_id: String) {
    if let Err(err) = crate::platform::windows::create_shortcut(&_id) {
        log::error!("Failed to create shortcut: {err}");
    }
}

#[cfg(feature = "flutter")]
pub fn peer_to_map(id: String, p: PeerListInfo) -> HashMap<&'static str, String> {
    HashMap::<&str, String>::from_iter([
        ("id", id),
        ("username", p.info.username),
        ("hostname", p.info.hostname),
        ("platform", p.info.platform),
        ("alias", p.alias),
    ])
}

#[cfg(feature = "flutter")]
pub fn peer_exists(id: &str) -> bool {
    PeerConfig::exists(id)
}

// R-SV5 / R-G4: the numeric-RustDesk-ID change flow (`change_id` + the `async_job_status`
// progress mechanism it was the sole user of) is excised — the fork connects by direct address,
// not by a mutable numeric ID (there is no rendezvous to register a new ID with), and the Sciter
// Change-ID UI + the `main_change_id`/`main_get_async_status` FFIs are gone.

#[inline]
pub fn get_langs() -> String {
    use serde_json::json;
    let mut x: Vec<(&str, String)> = crate::lang::LANGS
        .iter()
        .map(|a| (a.0, format!("{} ({})", a.1, a.0)))
        .collect();
    x.sort_by(|a, b| a.0.cmp(b.0));
    json!(x).to_string()
}

/// A recording shows what was on a screen, so it goes where no other app can read it.
#[cfg(target_os = "android")]
pub fn video_save_directory(_root: bool) -> String {
    let own = scrap::android::own_storage_dir();
    if own.is_empty() {
        return String::new();
    }
    let path = std::path::Path::new(&own).join("ScreenRecord");
    if let Err(error) = std::fs::create_dir_all(&path) {
        log::error!("Failed to create the directory for recordings: {error}");
        return String::new();
    }
    path.to_string_lossy().into_owned()
}

#[cfg(not(target_os = "android"))]
#[inline]
pub fn video_save_directory(root: bool) -> String {
    let appname = crate::get_app_name();
    // ui process can show it correctly Once vidoe process created it.
    let try_create = |path: &std::path::Path| {
        if !path.exists() && !config::keeps_nothing() {
            std::fs::create_dir_all(path).ok();
        }
        // Whoever only looks at the settings leaves no folder behind then. A recording creates it.
        let can_come = config::keeps_nothing() && path.parent().is_some_and(|parent| parent.is_dir());
        if path.exists() || can_come {
            path.to_string_lossy().to_string()
        } else {
            "".to_string()
        }
    };

    if root {
        // Currently, only installed windows run as root
        #[cfg(windows)]
        {
            return match crate::platform::windows::program_data_dir() {
                Ok(program_data) => program_data
                    .join(&appname)
                    .join("recording")
                    .to_string_lossy()
                    .to_string(),
                Err(err) => {
                    log::error!("Failed to resolve ProgramData recording directory: {err}");
                    String::new()
                }
            };
        }
    }
    // Get directory from config file otherwise --server will use the old value from global var.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let dir = LocalConfig::get_option_from_file(OPTION_VIDEO_SAVE_DIRECTORY);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let dir = LocalConfig::get_option(OPTION_VIDEO_SAVE_DIRECTORY);
    if !dir.is_empty() {
        return dir;
    }
    #[cfg(target_os = "ios")]
    if let Ok(home) = config::APP_HOME_DIR.read() {
        let mut path = home.to_owned();
        path.push_str(format!("/{appname}/ScreenRecord").as_str());
        let dir = try_create(&std::path::Path::new(&path));
        if !dir.is_empty() {
            return dir;
        }
    }

    if let Some(user) = directories_next::UserDirs::new() {
        if let Some(video_dir) = user.video_dir() {
            let dir = try_create(&video_dir.join(&appname));
            if !dir.is_empty() {
                return dir;
            }
            if video_dir.exists() {
                return video_dir.to_string_lossy().to_string();
            }
        }
        if let Some(desktop_dir) = user.desktop_dir() {
            if desktop_dir.exists() {
                return desktop_dir.to_string_lossy().to_string();
            }
        }
        let home = user.home_dir();
        if home.exists() {
            return home.to_string_lossy().to_string();
        }
    }

    // same order as above
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(home) = crate::platform::get_active_user_home() {
        let name = if cfg!(target_os = "macos") {
            "Movies"
        } else {
            "Videos"
        };
        let video_dir = home.join(name);
        let dir = try_create(&video_dir.join(&appname));
        if !dir.is_empty() {
            return dir;
        }
        if video_dir.exists() {
            return video_dir.to_string_lossy().to_string();
        }
        let desktop_dir = home.join("Desktop");
        if desktop_dir.exists() {
            return desktop_dir.to_string_lossy().to_string();
        }
        if home.exists() {
            return home.to_string_lossy().to_string();
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let dir = try_create(&parent.join("videos"));
            if !dir.is_empty() {
                return dir;
            }
            // basically exist
            return parent.to_string_lossy().to_string();
        }
    }
    Default::default()
}

#[inline]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn start_main_status_sync() {
    if config::keeps_nothing() {
        *OPTION_SYNCED.lock().unwrap() = true;
        return;
    }
    OPTION_STATUS_SYNC.call_once(|| {
        let receiver = recording_setting::desktop::channel();
        if let Err(err) = std::thread::Builder::new()
            .name("main-ipc-status".to_owned())
            .spawn(move || sync_main_status(receiver))
        {
            log::error!("Failed to start main IPC status synchronization: {err}");
        }
    });
}

#[cfg(feature = "flutter")]
pub fn set_user_default_option(key: String, value: String) -> hbb_common::ResultType<String> {
    use hbb_common::config::UserDefaultConfig;
    UserDefaultConfig::set_option(key, value)
}

#[cfg(feature = "flutter")]
pub fn get_user_default_option(key: String) -> String {
    use hbb_common::config::UserDefaultConfig;
    UserDefaultConfig::get_option(&key)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
async fn sync_main_status(receiver: tokio::sync::mpsc::Receiver<recording_setting::desktop::Command>) {
    tokio::join!(sync_main_status_loop(), recording_setting::desktop::run(receiver));
}

/// Tells a connection manager when its server is lost. Every session ends with the manager, so it has to
/// stay as long as the server only answers late, for example while the computer swaps or its disk is slow.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct CmServer {
    has_answered: bool,
    /// Since the last answer.
    failures: u32,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl CmServer {
    const MAX_FAILURES: u32 = 10;

    fn answered(&mut self) {
        *self = Self { has_answered: true, failures: 0 };
    }

    /// Returns whether the server is lost.
    fn failed(&mut self) -> bool {
        self.failures = self.failures.saturating_add(1);
        self.has_answered && self.failures >= Self::MAX_FAILURES
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
#[test]
fn a_connection_manager_stays_while_its_server_only_answers_late() {
    let mut server = CmServer::default();
    for _ in 0..100 {
        assert!(!server.failed(), "it may still be starting");
    }
    for _ in 0..3 {
        server.answered();
        for _ in 0..9 {
            assert!(!server.failed());
        }
    }
    assert!(server.failed(), "it is stuck");
}

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
async fn a_connection_manager_asks_its_server_only_during_sessions() {
    use std::cell::Cell;
    let (asked, has_session) = (Cell::new(0), Cell::new(false));
    let ask = || {
        asked.set(asked.get() + 1);
        let recording = crate::incoming_recording_status::IncomingRecordingStatus::default();
        let answer = serde_json::json!({
            "options": [], "file_transfer_enabled": null, "incoming_recording": recording,
        });
        async { Ok(serde_json::from_value(answer)?) }
    };
    let sessions = async {
        sleep(2.5).await;
        assert_eq!(asked.get(), 1, "until the first answer");
        has_session.set(true);
        crate::ui_cm_interface::SESSION_BEGINS.notify_one();
        sleep(0.2).await;
        assert_eq!(asked.get(), 2, "at once");
        sleep(1.2).await;
        assert_eq!(asked.get(), 3);
        has_session.set(false);
        sleep(2.5).await;
        assert_eq!(asked.get(), 3);
    };
    tokio::select! {
        () = sync_status(true, || has_session.get(), ask) => unreachable!(),
        () = sessions => {}
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn sync_main_status_loop() {
    let has_session = crate::ui_cm_interface::has_active_clients;
    sync_status(crate::common::is_cm(), has_session, || ipc::get_main_status_snapshot(1000)).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn sync_status<A>(is_cm: bool, has_session: impl Fn() -> bool, ask: impl Fn() -> A)
where
    A: std::future::Future<Output = hbb_common::ResultType<ipc::MainStatusSnapshot>>,
{
    /// On Linux the kernel ends the manager together with its server. Elsewhere the manager looks for its end.
    const SERVER_LOOK: f32 = if cfg!(target_os = "linux") { 60. } else { 1. };
    let mut server = CmServer::default();

    loop {
        // The next server would answer as well, but it has a manager of its own.
        if is_cm && ipc::cm_launch_parent_has_ended() {
            log::info!("The server of this connection manager has ended");
            crate::ui_cm_interface::quit_cm();
            return;
        }
        // The manager stays between two sessions. Nobody uses the answers then, and nobody waits for a server
        // that hangs.
        if is_cm && server.has_answered && !has_session() {
            server.answered();
            tokio::select! {
                _ = crate::ui_cm_interface::SESSION_BEGINS.notified() => {}
                _ = sleep(SERVER_LOOK) => {}
            }
            continue;
        }
        match ask().await {
            Ok(snapshot) => {
                server.answered();
                let options = match snapshot.options.into_map() {
                    Ok(options) => options,
                    Err(err) => {
                        log::error!("Main IPC returned invalid status options: {err}");
                        *INCOMING_RECORDING_STATUS.lock().unwrap() = None;
                        sleep(1.).await;
                        continue;
                    }
                };
                *OPTIONS.lock().unwrap() = options;
                *INCOMING_RECORDING_STATUS.lock().unwrap() = Some(snapshot.incoming_recording);
                *OPTION_SYNCED.lock().unwrap() = true;
                #[cfg(target_os = "windows")]
                if let Some(enabled) = snapshot.file_transfer_enabled {
                    let mut current = IS_FILE_TRANSFER_ENABLED.lock().unwrap();
                    if *current != Some(enabled) {
                        clipboard::ContextSend::enable(enabled);
                        *current = Some(enabled);
                    }
                }
            }
            Err(err) => {
                log::trace!("Main IPC status transaction failed: {err}");
                *INCOMING_RECORDING_STATUS.lock().unwrap() = None;
                if is_cm && server.failed() {
                    log::warn!("The server has not answered {} times: {err}", server.failures);
                    crate::ui_cm_interface::quit_cm();
                    return;
                }
            }
        };
        sleep(1.).await;
    }
}

#[allow(dead_code)]
pub fn option_synced() -> bool {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        OPTION_SYNCED.lock().unwrap().clone()
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        true
    }
}

// R-G6/R-SV4: relay-route suffixes (`/r`, `/r@server`) are dead on this direct-only fork (no relay).
// The `handle_relay_id` identity shim + its `main_handle_relay_id` FFI are excised — there is no
// Change-ID / relay-address UI left to feed them.

pub fn support_remove_wallpaper() -> bool {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return crate::platform::WallPaperRemover::support();
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    return false;
}

#[cfg(feature = "flutter")]
pub fn max_encrypt_len() -> usize {
    hbb_common::config::ENCRYPT_MAX_LEN
}
