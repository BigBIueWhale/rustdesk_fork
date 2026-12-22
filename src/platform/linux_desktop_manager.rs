use super::linux::*;
use crate::client::{
    LOGIN_MSG_DESKTOP_NO_DESKTOP, LOGIN_MSG_DESKTOP_SESSION_NOT_READY,
    LOGIN_MSG_DESKTOP_XORG_NOT_FOUND,
};
use std::{ffi::OsStr, path::Path};

// R-X14 / R-S18 (Appendix C #17): the os_login -> PAM desktop-session-start is EXCISED. Upstream let a
// network peer's LoginRequest.os_login{username,password} drive a real PAM credential check + session
// setup and a root window-manager-launch script, spawning an X session as an arbitrary OS account — on
// the plaintext direct path this ran BEFORE the password check, making it a remote, rate-limited,
// root-context PAM oracle on an internet-exposed box (a second OS credential the PAKE does not subsume).
// The fork is one always-hardened build (R-R2b), so the ENTIRE X-session-spawn + PAM subsystem is
// removed from the tree, not merely gated: the per-user session starter, the Xorg and window-manager
// launchers, the xauth-cookie writer, the fixed /tmp/.Xauthority fallback, the PAM client, and the
// child-process tracking are all gone. What remains is existing-session DISCOVERY only — the seat0
// capture-session lookup the controlled side needs (R-S14) — which never checks a peer credential and
// never spawns anything. The peer's os_login is ignored.

const XORG_CANDIDATE_PATHS: [&str; 5] = [
    "/usr/libexec/Xorg",
    "/usr/lib/xorg/Xorg",
    "/usr/lib/xorg-server/Xorg",
    "/usr/lib/Xorg",
    "/usr/bin/Xorg",
];
const XSESSIONS_DIR: &str = "/usr/share/xsessions";

fn detect_headless() -> Option<&'static str> {
    if find_xorg_path().is_none() {
        return Some(LOGIN_MSG_DESKTOP_XORG_NOT_FOUND);
    }

    if !has_xsession_desktop_entry() {
        return Some(LOGIN_MSG_DESKTOP_NO_DESKTOP);
    }

    None
}

fn find_xorg_path() -> Option<&'static str> {
    XORG_CANDIDATE_PATHS
        .iter()
        .copied()
        .find(|path| Path::new(path).is_file())
}

fn has_xsession_desktop_entry() -> bool {
    has_xsession_desktop_entry_in(Path::new(XSESSIONS_DIR))
}

fn has_xsession_desktop_entry_in(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_file()
            && entry.path().extension() == Some(OsStr::new("desktop"))
        {
            return true;
        }
    }
    false
}

// R-X14: collapsed to existing-session-DISCOVERY only. The peer-supplied os_login is ignored (never
// checked, never used to spawn a session); this only reports whether a usable seat0 desktop session
// exists for the controlled side to capture.
pub fn try_start_desktop(_username: &str, _passsword: &str) -> String {
    debug_assert!(crate::is_server());
    let username = get_username();
    if username.is_empty() {
        if let Some(msg) = detect_headless() {
            msg
        } else {
            LOGIN_MSG_DESKTOP_SESSION_NOT_READY
        }
    } else {
        ""
    }
    .to_owned()
}

/// Asks logind. Nobody does this as long as `allow-linux-headless` is pinned off.
pub fn is_headless() -> bool {
    get_username().is_empty()
}

pub fn get_username() -> String {
    // The session and the name of its user.
    let mut values = get_values_of_seat0(&[0, 2]);
    if values[0].is_empty() {
        return String::new();
    }
    values.swap_remove(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_s11c10_desktop_manager_xorg_candidates_are_absolute() {
        assert!(XORG_CANDIDATE_PATHS
            .iter()
            .all(|path| Path::new(path).is_absolute()));
        assert!(!XORG_CANDIDATE_PATHS.iter().any(|path| *path == "Xorg"));
    }

    #[test]
    fn r_s11c10_desktop_manager_xsession_entries_are_desktop_files() {
        let dir = std::env::temp_dir().join(format!(
            "rustdesk_xsessions_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();

        std::fs::write(dir.join("README"), "").unwrap();
        assert!(!has_xsession_desktop_entry_in(&dir));

        std::fs::write(dir.join("test.desktop"), "[Desktop Entry]\n").unwrap();
        assert!(has_xsession_desktop_entry_in(&dir));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
