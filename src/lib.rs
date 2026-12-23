mod keyboard;
/// cbindgen:ignore
pub mod platform;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use platform::{
    clip_cursor, get_cursor, get_cursor_data, get_cursor_pos, get_focused_display, set_cursor_pos,
    start_os_service,
};
#[cfg(not(any(target_os = "ios")))]
/// cbindgen:ignore
mod server;
#[cfg(not(any(target_os = "ios")))]
pub use self::server::*;
mod client;
mod peer_text;
// On Linux the sound server moves a stream to another device.
#[cfg(any(not(target_os = "linux"), test))]
mod sound_device;

/// Tests that press keys, play sounds or change the clipboard must never meet the desktop of a developer.
/// `scripts/native-tests.py` gives them an X server and a sound server of their own, in a VM.
#[cfg(test)]
pub(crate) fn require_native_test_vm() {
    assert_eq!(std::env::var("RUSTDESK_NATIVE_TESTS").as_deref(), Ok("1"), "runs only in the VM: --native-tests");
}
mod incoming_recording_status;
// R-X5 / R-SV1 / R-D7a: LAN discovery is fully removed (the `mod lan` no-op stubs — discover()
// and send_wol() — are gone, along with the sciter Discovered-tab UI, ui_interface get_lan_peers/
// remove_discovered, and config::LanPeers). The discovery LISTENER/querier was already excised
// (322aebb); this completes the "removed not disabled" excision cross-harness.
// R-D4 Stage 3 / R-SV10: the rendezvous mediator is excised; what survives is the direct-only
// service path (start_direct_only -> direct_server, the single PAKE-gated v4 TCP listener), so the
// module is honestly named `direct_service` — the inherited mediator module name is grep-absent.
#[cfg(not(any(target_os = "ios")))]
mod direct_service;
#[cfg(any(target_os = "android", test))]
mod android_listener_lifecycle;
#[cfg(target_os = "android")]
mod before_unlock;
#[cfg(not(any(target_os = "ios")))]
pub use self::direct_service::*;
/// cbindgen:ignore
pub mod common;
#[cfg(not(any(target_os = "ios")))]
pub mod ipc;
// R-B6/R-R2: the legacy Sciter UI (`mod ui`, src/ui.rs + src/ui/*.tis) is DELETED, not merely
// cfg-gated out of the shipped (--flutter) artifacts. Flutter is the sole front-end (§19). The
// non-flutter, non-cli build is now headless (a core compile/verify target + the `--server` runtime),
// so it no longer carries a second UI stack, the `sciter-rs` fork dependency, or the .tis tree.
mod version {
    include!(concat!(env!("OUT_DIR"), "/version.rs"));
}
pub use version::*;
#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
mod bridge_generated;
#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
pub mod flutter;
#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
pub mod flutter_ffi;
#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
mod flutter_keyboard;
use common::*;
#[cfg(feature = "cli")]
pub mod cli;
#[cfg(any(feature = "cli", test))]
pub mod cli_command;
#[cfg(not(target_os = "ios"))]
mod clipboard;
/// What both ends of a session need. The app itself sets the clipboard of iOS.
#[cfg(target_os = "ios")]
mod clipboard {
    pub(crate) mod gate;
    pub(crate) mod limits;
    pub(crate) mod wire;
}
#[cfg(not(any(target_os = "android", target_os = "ios", feature = "cli")))]
pub mod core_main;
// R-X4: mod custom_server removed (the custom-rendezvous-server-from-exe-name parser).
mod lang;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod port_forward;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod tray;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod whiteboard;

#[cfg(not(target_os = "ios"))]
mod ui_cm_interface;
mod ui_interface;
mod password_mutation;
mod public_port_change;
#[cfg(all(feature = "flutter", any(windows, test)))]
mod viewer_file;
mod wake_outcome;
pub mod password_rules;
mod terminal_flow;
#[cfg(any(windows, target_os = "linux"))]
mod trial;
mod ui_session_interface;
#[cfg(test)]
mod receive_test;
#[cfg(all(test, target_os = "linux"))]
mod wake_ups;
#[cfg(all(test, target_os = "linux"))]
mod viewer_pipeline_smoke_tests;

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub mod clipboard_file;

pub mod privacy_mode;

#[cfg(windows)]
pub mod virtual_display_manager;

#[cfg(all(target_os = "windows", feature = "windows-cm-lifecycle-probe"))]
#[doc(hidden)]
pub mod windows_cm_lifecycle_probe;

#[cfg(all(target_os = "linux", feature = "linux-whiteboard-lifecycle-probe"))]
#[doc(hidden)]
pub mod linux_whiteboard_lifecycle_probe;
