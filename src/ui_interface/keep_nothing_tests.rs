//! The interface of the viewer that keeps nothing, in a process that cannot change a file without ending.

use super::*;
use crate::flutter_ffi as ffi;
use hbb_common::{libc, message_proto::PeerInfo};
use std::path::Path;

#[path = "../../libs/hbb_common/src/config/no_file_changes.rs"]
mod no_file_changes;

const NAME: &str = "ui_interface::keep_nothing_tests::the_interface_changes_no_file_and_asks_no_service";
const ROOT: &str = "RUSTDESK_KEEP_NOTHING_TEST_ROOT";
const COMPUTER: &str = "192.0.2.7";

#[test]
fn the_interface_changes_no_file_and_asks_no_service() {
    if let Some(root) = std::env::var_os(ROOT) {
        return use_everything(Path::new(&root));
    }
    let root = std::env::temp_dir().join(format!("keep-nothing-{}", hbb_common::uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("Videos")).unwrap();
    std::fs::write(root.join("user-dirs.dirs"), format!("XDG_VIDEOS_DIR=\"{}\"\n", root.join("Videos").display())).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([NAME, "--exact", "--color", "never", "--test-threads=1", "--nocapture"])
        .env(ROOT, &root)
        .env("XDG_CONFIG_HOME", &root)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "no test has the name {NAME}");
}

fn use_everything(root: &Path) {
    // The installed program of this account.
    let installed = config::Config2::file();
    assert!(installed.starts_with(root));
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, "[options]\nenable-abr = 'installed'\n").unwrap();

    config::keep_nothing().unwrap();
    no_file_changes::forbid();
    hbb_common::init_log(false, "viewer");
    start_main_status_sync();
    assert!(option_synced());

    assert_eq!(ffi::main_get_option_sync("enable-abr".into()).0, "");
    ffi::main_set_option("enable-abr".into(), "N".into()).unwrap();
    assert_eq!(ffi::main_get_option_sync("enable-abr".into()).0, "N");
    ffi::main_set_option("enable-abr".into(), String::new()).unwrap();
    assert_eq!(ffi::main_get_option_sync("enable-abr".into()).0, "");
    ffi::main_set_local_option("theme".into(), "dark".into()).unwrap();
    assert_eq!(get_local_option("theme".into()), "dark");
    ffi::main_set_user_default_option("view_style".into(), "adaptive".into()).unwrap();
    ffi::main_set_favorites(vec![COMPUTER.into()], true).unwrap();
    assert_eq!(ffi::main_get_fav(), [COMPUTER]);

    // A window opens, somebody logs in and changes how it looks.
    let (id, owner) = (ffi::SessionID::new_v4(), ffi::SessionID::new_v4());
    let refusal = ffi::session_add_sync(
        id, owner, COMPUTER.into(), false, false, false, false, false, "a password".into(), None,
    );
    assert_eq!(refusal.0, "");
    assert_eq!(ffi::main_get_last_remote_id(), COMPUTER);
    let session = crate::flutter::sessions::get_session_by_session_id(&id).unwrap();
    let computer = PeerInfo { username: "me".into(), platform: "Linux".into(), ..Default::default() };
    session.lc.write().unwrap().handle_peer_info(&computer);
    ffi::session_set_view_style(id, "original".into()).unwrap();
    ffi::session_set_image_quality_preset(id, "best".into()).unwrap();
    ffi::session_peer_option(id, "show-remote-cursor".into(), "Y".into());
    ffi::main_set_peer_option(COMPUTER.into(), "alias".into(), "mine".into()).unwrap();
    assert_eq!(ffi::main_get_peer_option(COMPUTER.into(), "alias".into()), "mine");
    assert!(ffi::main_peer_exists(COMPUTER.into()));
    assert_eq!(PeerConfig::peers(None)[0].0, COMPUTER);
    crate::flutter::sessions::remove_session_by_exact_ui_owner(&id, &owner).unwrap();
    ffi::main_remove_peer(COMPUTER.into()).unwrap();
    assert!(!ffi::main_peer_exists(COMPUTER.into()));

    // What is copied on the other computer goes into no history here, and the starter finds it at the end.
    let copied = hbb_common::message_proto::Clipboard { content: "text".into(), ..Default::default() };
    let formats: Vec<_> = crate::clipboard::native_clipboard_data_from_multi_clipboards(vec![copied])
        .into_iter()
        .filter_map(|data| if let arboard::ClipboardData::Special((format, _)) = data { Some(format) } else { None })
        .collect();
    assert_eq!(formats, ["x-kde-passwordManagerHint", "RustDesk Viewer"]);

    let recordings = root.join("Videos").join(crate::get_app_name());
    assert_eq!(ffi::main_video_save_directory(false).0, recordings.to_string_lossy());
    assert!(!recordings.exists());

    // Nobody can control this computer with it, and the installed program does not hear of it.
    assert_eq!(ffi::main_set_permanent_password_with_result("a password".into()), PasswordMutationOutcome::Failed);
    assert!(crate::direct_service::open_public_port(0).is_err());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        assert!(ipc::new_listener("").await.is_err());
        assert!(ipc::connect(1000, "").await.err().unwrap().to_string().contains("keeps nothing"));
        assert!(ipc::connect_service(1000).await.err().unwrap().to_string().contains("keeps nothing"));
    });
    assert_eq!(std::fs::read_to_string(installed).unwrap(), "[options]\nenable-abr = 'installed'\n");
}
