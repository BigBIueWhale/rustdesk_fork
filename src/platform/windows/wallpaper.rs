//! Hides the wallpaper of the session as long as a viewer controls it, if the owner has chosen that.
//!
//! The change is not saved. So the picture that the user has chosen stays in his settings, and the next logon
//! shows it whatever happens. If the server is killed meanwhile, a mark in the session outlives it, and the next
//! server shows the picture again.

use super::{get_current_process_session_id, wide_string};
use crate::ipc;
use hbb_common::{anyhow::anyhow, bail, log, ResultType};
use std::{
    io,
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use winapi::um::{
    winbase::{GlobalAddAtomW, GlobalDeleteAtom, GlobalFindAtomW},
    winuser::{SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETDESKWALLPAPER},
};
use winreg::{enums::*, RegKey};

/// The name of a global atom. Windows keeps it with the session and not with the process.
const MARK: &str = "RustDesk hides the wallpaper";

pub struct WallPaperRemover {
    shown: String,
}

impl WallPaperRemover {
    pub fn new() -> ResultType<Self> {
        let shown = shown()?;
        // A server that was killed may have hidden it.
        if shown.is_empty() && !is_marked() {
            bail!("already solid color");
        }
        mark()?;
        if let Err(err) = show("") {
            unmark();
            return Err(err);
        }
        Ok(Self { shown })
    }

    pub fn support() -> bool {
        shown().is_ok()
    }

    /// Shows the wallpaper again that a server has hidden which was killed.
    pub fn recover() {
        if is_marked() {
            log::info!("The wallpaper is still hidden and is shown again");
            show_again("");
        }
    }
}

impl Drop for WallPaperRemover {
    fn drop(&mut self) {
        show_again(&self.shown);
    }
}

/// `before` is what was shown when it was hidden, if this is known.
fn show_again(before: &str) {
    // Otherwise the user has chosen another one meanwhile.
    if shown().map_or(true, |shown| shown.is_empty()) {
        let user = match user_settings() {
            Ok(user) => Some(user),
            Err(err) => {
                log::warn!("The settings of the user cannot be read: {err}");
                None
            }
        };
        let value = |key: &str, name: &str| -> Option<String> {
            user.as_ref()?.open_subkey_with_flags(key, KEY_READ).ok()?.get_value(name).ok()
        };
        let chosen = value("Control Panel\\Desktop", "WallPaper").unwrap_or_default();
        let copy = value("Volatile Environment", "APPDATA").map(copy_of_windows);
        let Some(picture) = first_local_file([PathBuf::from(chosen), before.into()].into_iter().chain(copy)) else {
            log::error!("No wallpaper is found that could be shown again");
            return unmark();
        };
        if let Err(err) = show(&picture.to_string_lossy()) {
            // The next server tries again.
            log::error!("The wallpaper is not shown again: {err}");
            return;
        }
    }
    unmark();
}

/// Windows shows the picture from this copy, also if the original is on a drive that is gone.
fn copy_of_windows(app_data: String) -> PathBuf {
    Path::new(&app_data).join("Microsoft\\Windows\\Themes\\TranscodedWallpaper")
}

/// The server runs as LocalSystem and must not log in at another computer because of a name from the settings
/// of a user.
fn first_local_file(files: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let is_local = |file: &PathBuf| {
        matches!(file.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            && file.is_absolute()
    };
    files.filter(is_local).find(|file| file.is_file())
}

fn user_settings() -> ResultType<RegKey> {
    if !super::is_root() {
        return Ok(RegKey::predef(HKEY_CURRENT_USER));
    }
    let session = get_current_process_session_id().ok_or_else(|| anyhow!("no session"))?;
    let user = ipc::session_user_sid(session)?;
    Ok(RegKey::predef(HKEY_USERS).open_subkey_with_flags(user, KEY_READ)?)
}

fn shown() -> ResultType<String> {
    wallpaper::get().map_err(|err| anyhow!("{err}"))
}

fn show(picture: &str) -> ResultType<()> {
    let picture = wide_string(picture);
    let is_done = unsafe {
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, picture.as_ptr() as _, SPIF_SENDCHANGE)
    };
    if is_done == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn is_marked() -> bool {
    unsafe { GlobalFindAtomW(wide_string(MARK).as_ptr()) != 0 }
}

fn mark() -> ResultType<()> {
    if !is_marked() && unsafe { GlobalAddAtomW(wide_string(MARK).as_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn unmark() {
    // Another program of the session could have added it too, so this must end.
    for _ in 0..100 {
        match unsafe { GlobalFindAtomW(wide_string(MARK).as_ptr()) } {
            0 => return,
            atom => unsafe { GlobalDeleteAtom(atom) },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_can_be_set_and_taken_back() {
        unmark();
        assert!(!is_marked());
        mark().unwrap();
        mark().unwrap();
        assert!(is_marked());
        unmark();
        assert!(!is_marked());
    }

    #[test]
    fn only_a_picture_on_this_computer_is_shown_again() {
        let picture = std::env::temp_dir().join(format!("wallpaper-{}.jpg", std::process::id()));
        std::fs::write(&picture, b"").unwrap();
        let share = PathBuf::from("\\\\127.0.0.1\\c$\\Windows\\win.ini");
        let others = ["", "picture.jpg", "\\\\?\\C:\\Windows\\win.ini", "C:\\this file is not there.jpg", "C:\\Windows"];
        let files = || others.map(PathBuf::from).into_iter().chain([share.clone()]);
        assert_eq!(first_local_file(files()), None);
        assert_eq!(first_local_file(files().chain([picture.clone()])), Some(picture.clone()));
        std::fs::remove_file(&picture).unwrap();
    }
}
