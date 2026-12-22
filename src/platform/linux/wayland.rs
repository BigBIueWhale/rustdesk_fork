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

/// The service hands the link to `rustdesk-screen` over as a descriptor. Nothing that this process
/// starts inherits it.
pub(crate) fn take_screen_link() -> ResultType<()> {
    use std::os::fd::{FromRawFd as _, OwnedFd};
    let Some(number) = std::env::var_os(crate::common::SERVER_SCREEN_FD_ENV) else {
        return Ok(());
    };
    std::env::remove_var(crate::common::SERVER_SCREEN_FD_ENV);
    let number: i32 = number
        .to_str()
        .and_then(|number| number.parse().ok())
        .filter(|number| *number > 2)
        .ok_or_else(|| anyhow!("the link to the screen has no valid number"))?;
    if unsafe {
        hbb_common::libc::fcntl(
            number,
            hbb_common::libc::F_SETFD,
            hbb_common::libc::FD_CLOEXEC,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: it is open, and its number is known only here.
    rustdesk_screen::client::connect(unsafe { OwnedFd::from_raw_fd(number) })?;
    Ok(())
}
