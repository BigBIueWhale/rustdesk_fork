#[cfg(quartz)]
extern crate block;
#[macro_use]
extern crate cfg_if;
pub use hbb_common::libc;
#[cfg(dxgi)]
extern crate winapi;

pub use common::*;

#[cfg(quartz)]
pub mod quartz;

#[cfg(x11)]
pub mod x11;

// R-X12 (§8): `pub mod wayland` (the xdg-portal ScreenCast / pipewire capture + restore-token
// persistence) is EXCISED — X11 is the compile-pinned sole capture backend (is_x11()==true), the
// scrap `wayland` feature is dropped, and libs/scrap/src/wayland/ is removed.

#[cfg(dxgi)]
pub mod dxgi;

#[cfg(target_os = "android")]
pub mod android;

#[cfg(all(test, not(target_os = "android")))]
#[path = "android/frame_raw_generation.rs"]
mod android_frame_raw_generation_tests;

#[cfg(all(test, not(target_os = "android")))]
#[path = "android/main_service_generation.rs"]
mod android_main_service_generation_tests;

#[cfg(all(test, not(target_os = "android")))]
#[path = "android/pointer_input.rs"]
mod android_pointer_input_tests;

mod common;

// The file below belongs to the application and names this crate from outside.
#[cfg(test)]
extern crate self as scrap;

#[cfg(all(test, target_os = "linux"))]
#[path = "../../../src/peer_text.rs"]
mod peer_text;

#[cfg(all(test, target_os = "linux"))]
#[path = "../../../src/server/screenshot_png.rs"]
mod screenshot_png;

#[cfg(all(test, target_os = "linux"))]
mod screenshot_png_tests;

#[cfg(all(test, target_os = "linux"))]
mod test_allocator;

#[cfg(all(test, target_os = "linux"))]
mod decoded_image_tests;

#[cfg(all(test, target_os = "linux"))]
mod capture_metadata_tests;

#[cfg(all(test, target_os = "linux"))]
mod yuv_storage_tests;
