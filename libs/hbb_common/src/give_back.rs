//! The C library of Linux keeps much of what a program frees. This gives it back to the system.

/// From this many entries on it is worth a few milliseconds.
const MANY: usize = 10_000;
/// From 128 KiB on, a block may lie outside of the heaps.
const BLOCK: usize = 100 << 10;

/// Call this after an encoder, a decoder or something else with much memory in small blocks has ended: a VP9 encoder for a 4K display
/// leaves some 200 MB. Takes a few milliseconds. The free end of a heap stays, unless it is the main one; see `GiveBack`.
pub fn give_back_to_the_system() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The last field of a list with very many small blocks, made by the thread that made the list. Each thread may have a heap of its own. If
/// nothing lay behind the list there, it would be the end of that heap after it is freed. So this holds one block behind it until
/// its memory is given back.
#[derive(Debug, Default)]
pub struct GiveBack(Option<Vec<u8>>);

impl GiveBack {
    pub fn after(entries: usize) -> Self {
        Self((entries >= MANY).then(|| Vec::with_capacity(BLOCK)))
    }
}

impl Drop for GiveBack {
    fn drop(&mut self) {
        if self.0.is_some() {
            give_back_to_the_system();
        }
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};

    fn megabytes() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|line| line.strip_prefix("RssAnon:")).unwrap();
        line.trim().trim_end_matches(" kB").parse::<usize>().unwrap() / 1024
    }

    /// 200,000 short names, as of 60,000 files with their folders. The thread that makes them stays, and allocates nothing after them.
    fn list_of_a_thread(give_back: bool) -> (Vec<Vec<Box<str>>>, GiveBack) {
        let place = Arc::new((Mutex::new(None), Condvar::new()));
        let there = place.clone();
        std::thread::spawn(move || {
            let mut parts: Vec<Vec<Box<str>>> = Vec::with_capacity(2_000);
            for _ in 0..2_000 {
                let mut part = Vec::with_capacity(100);
                for _ in 0..100 {
                    part.push("n".repeat(100).into_boxed_str());
                }
                parts.push(part);
            }
            let last = if give_back { GiveBack::after(60_000) } else { GiveBack::default() };
            *there.0.lock().unwrap() = Some((parts, last));
            there.1.notify_one();
            loop {
                std::thread::park();
            }
        });
        let mut list = place.0.lock().unwrap();
        loop {
            if let Some(list) = list.take() {
                return list;
            }
            list = place.1.wait(list).unwrap();
        }
    }

    #[test]
    fn a_long_list_leaves_no_memory_behind() {
        let more_after = |give_back| {
            let before = megabytes();
            for _ in 0..4 {
                drop(list_of_a_thread(give_back));
                give_back_to_the_system();
            }
            megabytes().saturating_sub(before)
        };
        let (with, without) = (more_after(true), more_after(false));
        assert!(with < 10, "{} MB stay", with);
        assert!(without > 40, "only {} MB stay without it, so it is not needed any more", without);
    }

    #[test]
    fn a_short_list_does_nothing() {
        assert!(GiveBack::after(MANY - 1).0.is_none() && GiveBack::after(MANY).0.is_some());
    }
}
