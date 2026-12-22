//! The session of the server process, and whether it is the one on display.

use crate::{kernel, rights};
use std::{
    ffi::CString,
    fs::File,
    io::{self, Read as _},
    os::{
        fd::{AsFd as _, FromRawFd as _},
        unix::fs::FileExt as _,
    },
    time::{Duration, Instant},
};

const SEAT: &str = "/run/systemd/seats/seat0";

pub struct Session {
    id: String,
    /// `tty2` for example, and where the kernel tells which one is displayed. The kernel knows it at
    /// once, and logind knows whose session that is.
    terminal: Option<(String, File)>,
}

impl Session {
    pub fn new(id: &str, vt: &str) -> io::Result<Self> {
        let vt: u32 = vt.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
        // A seat without virtual terminals has the number 0.
        let terminal = match vt {
            0 => None,
            vt => Some((
                format!("tty{vt}"),
                File::open("/sys/class/tty/tty0/active")?,
            )),
        };
        Ok(Self {
            id: id.to_owned(),
            terminal,
        })
    }

    pub fn is_shown(&self) -> bool {
        if let Some((name, active)) = &self.terminal {
            let mut text = [0u8; 16];
            match active.read_at(&mut text, 0) {
                Ok(length) if text[..length].strip_suffix(b"\n") == Some(name.as_bytes()) => {}
                _ => return false,
            }
        }
        // `sd_seat_get_active` reads the same file.
        value(SEAT, "ACTIVE=").as_ref() == Some(&self.id)
    }

    /// Ctrl+Alt+F3 leads to a text console, and from there no key of ours leads back. As long as only
    /// its prompt is there, and nobody's session, whoever controls the desktop gets it back.
    pub fn bring_back(&self, consoles: &File) -> io::Result<()> {
        let Some(terminal) = self
            .terminal
            .as_ref()
            .and_then(|(name, _)| name[3..].parse().ok())
        else {
            return Ok(());
        };
        if self.is_shown() || value(SEAT, "ACTIVE=").map_or(false, |session| !session.is_empty()) {
            return Ok(());
        }
        kernel::set(consoles.as_fd(), kernel::VT_ACTIVATE, terminal)?;
        // The compositor takes a moment.
        let end = Instant::now() + Duration::from_secs(1);
        while !self.is_shown() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    /// Whether the compositor controls this card. Some get their devices from `seatd` instead of
    /// logind, which then knows nothing: `None`.
    pub fn controls(&self, card: usize) -> Option<bool> {
        let file = format!("/run/systemd/sessions/{}", self.id);
        if value(&file, "CONTROLLER=").is_none() {
            let has_seatd = std::fs::symlink_metadata("/run/seatd.sock").is_ok();
            return if has_seatd && is_on_our_seat(card) {
                None
            } else {
                Some(false)
            };
        }
        let devices = value(&file, "DEVICES=").unwrap_or_default();
        let card = format!("226:{card}");
        Some(devices.split_whitespace().any(|device| device == card))
    }
}

/// A computer can have several seats, each with its own cards.
fn is_on_our_seat(card: usize) -> bool {
    let file = format!("/run/udev/data/c226:{card}");
    value(&file, "E:ID_SEAT=").map_or(true, |seat| seat == "seat0")
}

/// logind and udev replace their files as a whole, so none is read half written.
pub fn value(path: &str, name: &str) -> Option<String> {
    let mut text = String::new();
    open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    Some(line.to_owned())
}

fn open(path: &str) -> io::Result<File> {
    let path = CString::new(path)?;
    let fd = unsafe { libc::open(path.as_ptr(), rights::OPEN) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
