//! The keyboard and the pointer of a Wayland desktop, in the server process.

use hbb_common::{anyhow::anyhow, bail, message_proto::CursorData, ResultType};
use rdev::{EventType, Key, RawKey};
use scrap::wayland::{self, Pointer};
use std::{
    cell::RefCell,
    hash::{Hash as _, Hasher as _},
};

/// X11 counts the keys from here.
const FIRST_X11_CODE: u32 = 8;

pub(crate) fn simulate_key(event: &EventType) -> ResultType<()> {
    let (key, down) = match event {
        EventType::KeyPress(key) => (*key, true),
        EventType::KeyRelease(key) => (*key, false),
        _ => bail!("not a key"),
    };
    let code = match key {
        Key::RawKey(RawKey::LinuxXorgKeycode(code)) => Some(code as u32),
        key => rdev::linux_keycode_from_key(key),
    };
    let code = code
        .and_then(|code| code.checked_sub(FIRST_X11_CODE))
        .ok_or_else(|| anyhow!("{key:?} is no key of this keyboard"))?;
    rustdesk_screen::client::key(code, down)?;
    Ok(())
}

pub(super) fn cursor_position() -> Option<(i32, i32)> {
    match wayland::pointer() {
        Ok(pointer) => pointer.map(|pointer| pointer.position),
        Err(err) => {
            hbb_common::log::debug!("Failed to read the pointer: {err}");
            None
        }
    }
}

thread_local! {
    /// Between the question for the number of the image and that for the image.
    static IMAGE: RefCell<Option<(u64, Pointer)>> = RefCell::new(None);
}

/// If there is none, or the compositor draws it into the picture, the viewer gets one that cannot be
/// seen. X11 programs hide the pointer in the same way.
fn invisible() -> Pointer {
    Pointer {
        position: (0, 0),
        hotspot: (0, 0),
        width: 1,
        height: 1,
        colors: vec![0; 4],
    }
}

/// The same number means the same image.
pub(super) fn cursor_serial() -> ResultType<Option<u64>> {
    let pointer = wayland::pointer()?.unwrap_or_else(invisible);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (
        pointer.hotspot,
        pointer.width,
        pointer.height,
        &pointer.colors,
    )
        .hash(&mut hasher);
    let serial = hasher.finish();
    IMAGE.with(|image| image.replace(Some((serial, pointer))));
    Ok(Some(serial))
}

pub(super) fn take_cursor(serial: u64) -> ResultType<CursorData> {
    match IMAGE.with(|image| image.take()) {
        Some((taken, pointer)) if taken == serial => Ok(CursorData {
            id: serial,
            hotx: pointer.hotspot.0.clamp(0, pointer.width as i32 - 1),
            hoty: pointer.hotspot.1.clamp(0, pointer.height as i32 - 1),
            width: pointer.width as _,
            height: pointer.height as _,
            colors: pointer.colors.into(),
            ..Default::default()
        }),
        _ => bail!("the pointer was not read before"),
    }
}

/// Letters come as text when the viewer's keyboard has another layout, and from the keyboards on
/// screens. One that this desktop has no key for is left out; it must not end the session.
pub(crate) fn type_text(text: &str) -> ResultType<()> {
    let left = wayland::type_text(text, present_layout())?;
    if !left.is_empty() {
        hbb_common::log::warn!("The keyboard layout of this desktop lacks {} letters of a text", left.chars().count());
    }
    Ok(())
}

/// The number of the present layout in the keymap. Wayland tells it only to the program that has the
/// focus, so the desktop has to be asked in its own way.
fn present_layout() -> u32 {
    kde_layout().or_else(gnome_layout).unwrap_or(0)
}

fn gnome_layout() -> Option<u32> {
    use gtk::{gio, prelude::SettingsExt as _};
    const SCHEMA: &str = "org.gnome.desktop.input-sources";
    /// GNOME Shell puts this many into one keymap (`MAX_LAYOUTS_PER_GROUP`).
    const IN_ONE_KEYMAP: usize = 3;
    // Asking for settings that are not installed would end this process.
    gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    let settings = gio::Settings::new(SCHEMA);
    let sources = |key| settings.value(key).get::<Vec<(String, String)>>().unwrap_or_default();
    let present = sources("mru-sources").into_iter().next();
    let all = sources("sources");
    let index = present.and_then(|present| all.iter().position(|source| *source == present)).unwrap_or(0);
    Some((index % IN_ONE_KEYMAP) as u32)
}

fn kde_layout() -> Option<u32> {
    let connection = dbus::blocking::Connection::new_session().ok()?;
    let limit = std::time::Duration::from_millis(200);
    let layouts = connection.with_proxy("org.kde.keyboard", "/Layouts", limit);
    let (index,): (u32,) = layouts.method_call("org.kde.KeyboardLayouts", "getLayout", ()).ok()?;
    Some(index)
}
