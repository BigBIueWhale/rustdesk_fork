//! Files that the other computer has listed and then cannot read, for example because a program there has locked them. A paste
//! on Windows goes on with the others, and the user hears at its end which ones are missing. The Explorer cannot say it: it
//! would end the paste at the first of them.

use crate::LeftOut;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// Between two files the Explorer takes less. Nothing says when a paste has ended.
const REST: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Pastes {
    /// When a program has last waited for something from this connection.
    waited: BTreeMap<i32, Instant>,
    unread: BTreeMap<i32, LeftOut>,
}

impl Pastes {
    /// Returns whether it is the first one, so that somebody has to see to the end of the paste.
    fn add(&mut self, conn_id: i32, name: &str, is_begun: bool, now: Instant) -> bool {
        let reason = if is_begun {
            "the other computer cannot read it to the end, so only its beginning is here"
        } else {
            "the other computer cannot read it, so it is empty here"
        };
        self.waited.insert(conn_id, now);
        let is_first = !self.unread.contains_key(&conn_id);
        self.unread.entry(conn_id).or_default().add(name, reason);
        is_first
    }

    /// What was missing in a paste that has ended.
    fn take(&mut self, conn_id: i32, now: Instant) -> Option<LeftOut> {
        let waited = self.waited.get(&conn_id)?;
        if now.saturating_duration_since(*waited) < REST { return None; }
        self.waited.remove(&conn_id);
        self.unread.remove(&conn_id)
    }
}

static PASTES: Mutex<Pastes> = Mutex::new(Pastes { waited: BTreeMap::new(), unread: BTreeMap::new() });

/// The C code calls this all the time while a program waits.
pub(crate) fn paste_is_waiting(conn_id: i32) {
    if let Some(waited) = PASTES.lock().unwrap().waited.get_mut(&conn_id) { *waited = Instant::now(); }
}

fn name_of(units: &[u16]) -> String {
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// See cliprdr.h.
///
/// # Safety
/// `name` has `units` units.
#[no_mangle]
pub(crate) unsafe extern "C" fn cliprdr_file_is_unread(conn_id: u32, name: *const u16, units: u32, is_begun: i32) {
    let name = name_of(std::slice::from_raw_parts(name, units as usize));
    let conn_id = conn_id as i32;
    if !PASTES.lock().unwrap().add(conn_id, &name, is_begun != 0, Instant::now()) { return; }
    std::thread::spawn(move || {
        let left_out = loop {
            std::thread::sleep(REST / 6);
            if let Some(left_out) = PASTES.lock().unwrap().take(conn_id, Instant::now()) { break left_out; }
        };
        hbb_common::log::warn!("{left_out}");
        #[cfg(windows)]
        if let Err(error) = crate::send_data(conn_id, left_out.notice()) {
            hbb_common::log::debug!("nobody hears which files are missing: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_files_are_named_once_and_when_their_paste_has_ended() {
        let begin = Instant::now();
        let at = |seconds: u64| begin + Duration::from_secs(seconds);
        let mut pastes = Pastes::default();
        assert!(pastes.add(-1, "mix\\a.txt", false, at(0)));
        assert!(pastes.add(4, "other.txt", false, at(0)), "another connection has a paste of its own");
        assert!(!pastes.add(-1, "mix\\b.pst", true, at(2)));
        assert!(pastes.take(-1, at(4)).is_none(), "the paste may still go on");
        // A large file comes, and the program waits for it.
        pastes.waited.insert(-1, at(60));
        assert!(pastes.take(-1, at(62)).is_none());
        let told = pastes.take(-1, at(63)).unwrap().to_string();
        assert_eq!(told, "2 of the copied files and folders cannot be pasted: mix\\a.txt (the other computer cannot read it, so it is \
            empty here), mix\\b.pst (the other computer cannot read it to the end, so only its beginning is here)");
        assert!(pastes.take(-1, at(99)).is_none(), "told twice");
        assert!(pastes.take(4, at(99)).unwrap().to_string().contains("other.txt"));
        assert!(pastes.add(-1, "again.txt", false, at(100)), "nobody would see to the end of the next paste");
    }

    #[test]
    fn a_name_ends_with_its_zero_or_with_its_room() {
        let units: Vec<u16> = "a\u{e9}.txt\0rest".encode_utf16().collect();
        assert_eq!(name_of(&units), "a\u{e9}.txt");
        assert_eq!(name_of(&units[..3]), "a\u{e9}.");
    }
}
