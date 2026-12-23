//! Pastes by the shell of Windows that go on, and what they cannot bring. The shell skips a file that the other computer cannot
//! read and brings the others, but it says nothing about it. So the user hears here which ones are missing: of the first one at
//! once, before he deletes what he has copied, and of the others when the paste has ended. The C code calls most of this.

use crate::LeftOut;
use std::{collections::BTreeMap, sync::Mutex, time::Duration};

const CONNECTION_ENDED: &str = "The connection ended before all copied files were pasted. What had not arrived by then is missing.";

/// As in cliprdr.h.
fn reason(why: i32) -> &'static str {
    match why {
        0 => "the other computer cannot read it",
        1 => "the other computer cannot read it to the end, so it is missing here, and so is a file that it was to replace",
        2 => "it became shorter while it was copied",
        _ => "the other computer no longer offers it",
    }
}

/// How long the other computer may hold the shell in all, beyond what its answers bring, until it asks for a list again.
const HELD_AT_MOST: Duration = Duration::from_secs(600);

/// `total` is how long the answers have held the shell, beyond what the slowest line needs for them. Faster ones shorten it by
/// what they bring, so that short interruptions do not add up over a paste of many hours.
fn held(total: Duration, size: u32, time: Duration) -> Duration {
    let needed = Duration::from_millis(u64::from(size) * 1000 / 4096);
    (total + time.saturating_sub(needed + Duration::from_secs(2))).saturating_sub(needed.saturating_sub(time))
}

/// All pastes of one connection. They can overlap, because the window of the shell stays usable.
#[derive(Default)]
struct Paste {
    running: usize,
    is_first_told: bool,
    others: LeftOut,
    is_connection_over: bool,
}

#[derive(Default)]
struct Pastes {
    pastes: BTreeMap<i32, Paste>,
    /// A request for content names a file only by its place in the list that this connection was asked for last: the number of
    /// that question, and how long the answers since then have held the shell.
    lists: BTreeMap<i32, (u32, Duration)>,
}

impl Pastes {
    const fn new() -> Self { Self { pastes: BTreeMap::new(), lists: BTreeMap::new() } }

    /// Of a former paste, the end may never come, if the shell has crashed.
    fn begin(&mut self, conn_id: i32) {
        let paste = self.pastes.entry(conn_id).or_default();
        paste.running += 1;
        paste.is_first_told = false;
    }

    /// Returns the first one, which is told at once.
    fn add_missing(&mut self, conn_id: i32, name: &str, why: i32) -> Option<LeftOut> {
        let paste = self.pastes.get_mut(&conn_id).filter(|paste| !paste.is_connection_over)?;
        if std::mem::replace(&mut paste.is_first_told, true) {
            paste.others.add(name, reason(why));
            return None;
        }
        let mut first = LeftOut::default();
        first.add(name, reason(why));
        Some(first)
    }

    /// Returns what was missing besides the first one.
    fn end(&mut self, conn_id: i32) -> Option<LeftOut> {
        let paste = self.pastes.get_mut(&conn_id)?;
        let others = std::mem::take(&mut paste.others);
        paste.running = paste.running.saturating_sub(1);
        if paste.running == 0 { self.pastes.remove(&conn_id); }
        Some(others).filter(|others| !others.is_empty())
    }

    /// Returns what the user has to know, because nobody else tells him that the paste is not complete.
    fn end_connection(&mut self, conn_id: i32) -> Option<String> {
        self.lists.remove(&conn_id);
        let paste = self.pastes.get_mut(&conn_id).filter(|paste| !paste.is_connection_over)?;
        paste.is_connection_over = true;
        let others = std::mem::take(&mut paste.others);
        Some(if others.is_empty() { CONNECTION_ENDED.to_owned() } else { format!("{CONNECTION_ENDED}\n\n{others}") })
    }
}

static PASTES: Mutex<Pastes> = Mutex::new(Pastes::new());

pub(crate) fn connection_ends(conn_id: i32) {
    let text = PASTES.lock().unwrap().end_connection(conn_id);
    // This program may end right after it.
    if let Some(text) = text {
        hbb_common::log::warn!("{text}");
        #[cfg(windows)]
        show(&text);
    }
}

fn tell(conn_id: i32, missing: LeftOut) {
    // The shell waits for whoever calls this.
    std::thread::spawn(move || {
        hbb_common::log::warn!("#{conn_id}: {missing}");
        #[cfg(windows)]
        {
            let is_shown = show(&missing.to_string());
            // Someone at a viewer may look at another screen of this computer.
            let is_viewer_elsewhere = conn_id > 0;
            if is_shown && !is_viewer_elsewhere { return; }
            if let Err(error) = crate::send_data(conn_id, missing.notice()) {
                hbb_common::log::debug!("the viewer does not hear which files are missing: {error}");
            }
        }
    });
}

/// A message on the screen of this session, where the files are. Windows itself shows it, so it stays when this program ends,
/// and the program that somebody types into keeps the keyboard.
#[cfg(windows)]
fn show(text: &str) -> bool {
    use std::ffi::c_void;
    #[link(name = "wtsapi32")]
    extern "system" {
        fn WTSSendMessageW(
            server: *mut c_void, session: u32, title: *const u16, title_bytes: u32, message: *const u16, message_bytes: u32,
            style: u32, timeout: u32, response: *mut u32, wait: i32,
        ) -> i32;
    }
    const THIS_SESSION: u32 = u32::MAX;
    const WARNING: u32 = 0x30;
    let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let (title, text) = (wide("RustDesk"), wide(text));
    let mut response = 0;
    let shown = unsafe {
        WTSSendMessageW(std::ptr::null_mut(), THIS_SESSION, title.as_ptr(), 2 * title.len() as u32, text.as_ptr(),
            2 * text.len() as u32, WARNING, 0, &mut response, 0)
    };
    if shown == 0 { hbb_common::log::warn!("Windows does not show a message: {}", std::io::Error::last_os_error()); }
    shown != 0
}

fn name_of(units: &[u16]) -> String {
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[no_mangle]
pub(crate) extern "C" fn cliprdr_paste_begins(conn_id: u32) { PASTES.lock().unwrap().begin(conn_id as i32); }

#[no_mangle]
pub(crate) extern "C" fn cliprdr_paste_ends(conn_id: u32) {
    let others = PASTES.lock().unwrap().end(conn_id as i32);
    if let Some(others) = others { tell(conn_id as i32, others); }
}

/// # Safety
/// `name` has `units` units.
#[no_mangle]
pub(crate) unsafe extern "C" fn cliprdr_file_is_missing(conn_id: u32, name: *const u16, units: u32, why: i32) {
    let name = name_of(std::slice::from_raw_parts(name, units as usize));
    let first = PASTES.lock().unwrap().add_missing(conn_id as i32, &name, why);
    if let Some(first) = first { tell(conn_id as i32, first); }
}

#[no_mangle]
pub(crate) extern "C" fn cliprdr_list_is_asked(conn_id: u32, list: u32) {
    PASTES.lock().unwrap().lists.insert(conn_id as i32, (list, Duration::ZERO));
}

#[no_mangle]
pub(crate) extern "C" fn cliprdr_list_is_in_force(conn_id: u32, list: u32) -> i32 {
    PASTES.lock().unwrap().lists.get(&(conn_id as i32)).map_or(false, |(asked, _)| *asked == list).into()
}

#[no_mangle]
pub(crate) extern "C" fn cliprdr_list_is_gone(conn_id: u32, list: u32) {
    PASTES.lock().unwrap().lists.retain(|of, (asked, _)| *of != conn_id as i32 || *asked != list);
}

#[no_mangle]
pub(crate) extern "C" fn cliprdr_piece_came_in_time(conn_id: u32, size: u32, millis: u64) -> i32 {
    let mut pastes = PASTES.lock().unwrap();
    let Some((_, total)) = pastes.lists.get_mut(&(conn_id as i32)) else { return 0 };
    *total = held(*total, size, Duration::from_millis(millis));
    (*total < HELD_AT_MOST).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(missing: Option<LeftOut>) -> String { missing.map(|missing| missing.to_string()).unwrap_or_default() }

    #[test]
    fn the_first_missing_file_is_named_at_once_and_the_others_when_the_paste_has_ended() {
        let mut pastes = Pastes::new();
        assert!(pastes.add_missing(-1, "a.txt", 0).is_none(), "another program pastes, and it has the error itself");
        pastes.begin(-1);
        pastes.begin(4);
        let one = "1 of the copied files and folders cannot be pasted: ";
        assert_eq!(text(pastes.add_missing(-1, "mix\\a.txt", 0)), format!("{one}mix\\a.txt (the other computer cannot read it)"));
        assert!(text(pastes.add_missing(4, "b.txt", 0)).contains("b.txt"), "another connection has a paste of its own");
        for (name, why) in [("c.pst", 1), ("d.log", 2), ("e", 3), ("f", 3)] { assert!(pastes.add_missing(-1, name, why).is_none()); }
        let others = text(pastes.end(-1));
        assert!(others.starts_with("4 of the copied") && others.contains("c.pst (the other computer cannot read it to the end")
            && others.contains("d.log (it became shorter") && others.contains("e (the other computer no longer offers it) and 1 more"),
            "{others}");
        assert!(pastes.end(4).is_none(), "its only one was told");
        pastes.begin(-1);
        assert!(pastes.end(-1).is_none(), "the next paste begins anew");
        assert!(pastes.end(-1).is_none() && pastes.pastes.is_empty());
    }

    #[test]
    fn a_paste_whose_end_never_comes_does_not_silence_the_next_one() {
        let mut pastes = Pastes::new();
        pastes.begin(1);
        assert!(pastes.add_missing(1, "a", 0).is_some() && pastes.add_missing(1, "b", 0).is_none());
        // The Explorer has crashed, and somebody pastes once more.
        pastes.begin(1);
        assert!(text(pastes.add_missing(1, "c", 0)).contains("c (the other"));
        assert!(pastes.add_missing(1, "d", 0).is_none());
        assert!(text(pastes.end(1)).starts_with("2 of the copied files and folders cannot be pasted: b (the other"));
        pastes.begin(1);
        assert!(pastes.add_missing(1, "e", 0).is_some() && pastes.end(1).is_none());
    }

    #[test]
    fn a_computer_cannot_hold_the_shell_with_small_answers() {
        let (conn_id, other) = (-7_101i32 as u32, 7_102);
        cliprdr_list_is_asked(conn_id, 1);
        cliprdr_list_is_asked(other, 2);
        // Many small files over a satellite, and large pieces over the slowest line.
        for _ in 0..100_000 { assert_eq!(cliprdr_piece_came_in_time(conn_id, 10, 1_900), 1); }
        for _ in 0..1_000 { assert_eq!(cliprdr_piece_came_in_time(conn_id, 1 << 20, 256_000), 1); }
        // Now and then the line is gone for a while, and in between something comes.
        for _ in 0..1_000 {
            assert_eq!(cliprdr_piece_came_in_time(conn_id, 100_000, 25_000), 1);
            for _ in 0..10 { assert_eq!(cliprdr_piece_came_in_time(conn_id, 10_000, 40), 1); }
        }
        // Each first piece takes some minutes.
        assert_eq!([(); 3].map(|_| cliprdr_piece_came_in_time(conn_id, 10, 299_000)), [1, 1, 0]);
        assert_eq!(cliprdr_piece_came_in_time(other, 10, 299_000), 1, "another computer");
        cliprdr_list_is_asked(conn_id, 3);
        assert_eq!(cliprdr_piece_came_in_time(conn_id, 10, 299_000), 1);
        for conn_id in [conn_id, other] { connection_ends(conn_id as i32); }
        assert_eq!(cliprdr_piece_came_in_time(conn_id, 10, 1), 0, "the connection has ended");
    }

    #[test]
    fn who_loses_the_connection_in_a_paste_hears_that_files_are_missing() {
        let mut pastes = Pastes::new();
        assert!(pastes.end_connection(-1).is_none(), "nothing was pasted");
        pastes.begin(-1);
        assert_eq!(pastes.end_connection(-1).unwrap(), CONNECTION_ENDED);
        assert!(pastes.end_connection(-1).is_none(), "told twice");
        // The shell still asks for all others.
        assert!(pastes.add_missing(-1, "later.txt", 3).is_none() && pastes.end(-1).is_none());

        pastes.begin(-2);
        assert!(pastes.add_missing(-2, "a", 0).is_some() && pastes.add_missing(-2, "b", 0).is_none());
        let told = pastes.end_connection(-2).unwrap();
        assert!(told.starts_with(CONNECTION_ENDED) && told.ends_with("b (the other computer cannot read it)"), "{told}");
    }

    #[test]
    fn a_place_counts_only_in_the_list_that_was_asked_for_last() {
        let in_force = |conn_id: i32, list| cliprdr_list_is_in_force(conn_id as u32, list) != 0;
        let (conn_id, other) = (-7_001, 7_002);
        assert!(!in_force(conn_id, 1));
        cliprdr_list_is_asked(conn_id as u32, 1);
        cliprdr_list_is_asked(other as u32, 2);
        assert!(in_force(conn_id, 1) && in_force(other, 2) && !in_force(conn_id, 2));
        // Something else was copied there and is pasted here, while the first paste still goes on.
        cliprdr_list_is_asked(conn_id as u32, 3);
        assert!(!in_force(conn_id, 1) && in_force(conn_id, 3));
        cliprdr_list_is_gone(conn_id as u32, 1);
        assert!(in_force(conn_id, 3), "the end of a former list is not the end of this one");
        cliprdr_list_is_gone(conn_id as u32, 3);
        connection_ends(other);
        assert!(!in_force(conn_id, 3) && !in_force(other, 2));
    }

    #[test]
    fn a_name_ends_with_its_zero_or_with_its_room() {
        let units: Vec<u16> = "a\u{e9}.txt\0rest".encode_utf16().collect();
        assert_eq!(name_of(&units), "a\u{e9}.txt");
        assert_eq!(name_of(&units[..3]), "a\u{e9}.");
    }
}
