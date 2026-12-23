//! For tests: how often threads of this process wake the processor.

use hbb_common::libc;
use std::{collections::HashSet, fs, time::Duration};

pub(crate) type Threads = HashSet<String>;

pub(crate) fn this_thread() -> String {
    unsafe { libc::syscall(libc::SYS_gettid) }.to_string()
}

/// All that this process has now.
pub(crate) fn threads() -> Threads {
    let tasks = fs::read_dir("/proc/self/task").unwrap();
    tasks.map(|task| task.unwrap().file_name().into_string().unwrap()).collect()
}

/// Those with this name, of which the system keeps 15 characters.
pub(crate) fn named(name: &str) -> Threads {
    let name = &name[..name.len().min(15)];
    let has_name = |thread: &String| {
        fs::read_to_string(format!("/proc/self/task/{thread}/comm")).is_ok_and(|comm| comm.trim_end() == name)
    };
    let found: Threads = threads().into_iter().filter(has_name).collect();
    assert!(!found.is_empty(), "no thread is called {name}");
    found
}

/// Each time that a thread goes to sleep, something has woken it before.
fn sleeps(thread: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/self/task/{thread}/status")).unwrap();
    let count = status.lines().find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"));
    count.unwrap().trim().parse().unwrap()
}

/// The fewest in five seconds, because on a busy computer the threads may need the first one to come to rest.
pub(crate) fn in_a_second(threads: &Threads) -> u64 {
    let count = || threads.iter().map(|thread| sleeps(thread)).sum::<u64>();
    let mut fewest = u64::MAX;
    for _ in 0..5 {
        let before = count();
        std::thread::sleep(Duration::from_secs(1));
        fewest = fewest.min(count() - before);
        if fewest == 0 {
            break;
        }
    }
    fewest
}
