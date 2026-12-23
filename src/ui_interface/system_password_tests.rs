//! A click types the system password: into its own session, once, and without Enter.

use super::*;
use crate::{
    client::{viewer_command_channel, Data, ViewModeChange, ViewerCommandReceiver},
    flutter_ffi as ffi,
};
use hbb_common::{
    futures::FutureExt as _,
    message_proto::{key_event, message},
};

const NAME: &str = "ui_interface::system_password_tests::a_click_types_it_into_its_own_session_and_nothing_else_does";
const ROOT: &str = "RUSTDESK_SYSTEM_PASSWORD_TEST_ROOT";
const PASSWORD: &str = "Türschloss 17 ☂";

#[test]
fn a_click_types_it_into_its_own_session_and_nothing_else_does() {
    if std::env::var_os(ROOT).is_some() {
        return click();
    }
    let root = std::env::temp_dir().join(format!("system-password-{}", hbb_common::uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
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

fn open(computer: &str) -> (ffi::SessionID, ViewerCommandReceiver) {
    let (id, owner) = (ffi::SessionID::new_v4(), ffi::SessionID::new_v4());
    let refusal = ffi::session_add_sync(
        id, owner, computer.into(), false, false, false, false, false, "connection password".into(), None,
    );
    assert_eq!(refusal.0, "");
    let (sender, receiver) = viewer_command_channel();
    let session = crate::flutter::sessions::get_session_by_session_id(&id).unwrap();
    *session.sender.write().unwrap() = Some(sender);
    (id, receiver)
}

/// Everything that the session would send now.
fn typed(receiver: &mut ViewerCommandReceiver) -> Vec<String> {
    let mut texts = Vec::new();
    while let Some(Some(Ok(command))) = receiver.recv().now_or_never() {
        let Data::Message(message) = command else { panic!("another command") };
        let Some(message::Union::KeyEvent(event)) = message.union else { panic!("no key") };
        assert!(event.down && !event.press && event.modifiers.is_empty(), "the host does not type it");
        let Some(key_event::Union::Seq(text)) = event.union else { panic!("a key instead of text") };
        texts.push(text);
    }
    texts
}

fn click() {
    let ((mine, mut here), (_other, mut there)) = (open("192.0.2.7"), open("192.0.2.8"));
    // To open a session, to log in and to read any setting types nothing.
    let session = crate::flutter::sessions::get_session_by_session_id(&mine).unwrap();
    assert!(!ffi::session_type_saved_system_password(mine).unwrap());
    assert!(typed(&mut here).is_empty());

    // Once, and not saved.
    ffi::session_type_system_password(mine, PASSWORD.into(), false).unwrap();
    assert_eq!(typed(&mut here), [PASSWORD]);
    assert!(!ffi::session_has_system_password(mine).unwrap());

    ffi::session_type_system_password(mine, PASSWORD.into(), true).unwrap();
    assert_eq!(typed(&mut here), [PASSWORD]);
    assert!(ffi::session_type_saved_system_password(mine).unwrap());
    assert_eq!(typed(&mut here), [PASSWORD]);
    // A host takes 1024 bytes at once. No letter and no end of a line is cut.
    let long = format!("{}\r\n{}é", "x".repeat(1023), "y".repeat(1023)).repeat(3);
    ffi::session_input_string(mine, long.clone()).unwrap();
    let pieces = typed(&mut here);
    assert!(pieces.iter().all(|piece| piece.len() <= 1024 && !piece.ends_with('\r')), "{pieces:?}");
    assert_eq!(pieces.concat(), long);
    assert!(ffi::session_input_string(mine, "x".repeat(65 * 1024)).is_err());
    assert!(typed(&mut here).is_empty());
    let computer = hbb_common::message_proto::PeerInfo { platform: "Linux".into(), ..Default::default() };
    session.lc.write().unwrap().handle_peer_info(&computer);
    assert!(typed(&mut here).is_empty());

    // Whoever only looks on types nothing, and neither does a window without a connection.
    let only_look = |yes| {
        let (sender, _receiver) = viewer_command_channel();
        session.lc.write().unwrap().save_view_mode(ViewModeChange::ViewOnly(yes), &sender).unwrap();
    };
    only_look(true);
    assert!(ffi::session_type_saved_system_password(mine).is_err());
    only_look(false);
    *session.server_keyboard_enabled.write().unwrap() = false;
    assert!(ffi::session_type_saved_system_password(mine).is_err());
    *session.server_keyboard_enabled.write().unwrap() = true;
    assert!(ffi::session_type_system_password(mine, "two\nlines".into(), true).is_err());
    assert!(typed(&mut here).is_empty());
    let sender = session.sender.write().unwrap().take();
    assert!(ffi::session_type_saved_system_password(mine).is_err());
    *session.sender.write().unwrap() = sender;

    ffi::session_delete_system_password(mine).unwrap();
    assert!(!ffi::session_type_saved_system_password(mine).unwrap());
    assert!(typed(&mut here).is_empty() && typed(&mut there).is_empty());
}
