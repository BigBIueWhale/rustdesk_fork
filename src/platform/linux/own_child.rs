//! A program that this process starts for its user: the tray, the connection manager or a window.

use hbb_common::{libc, log};
use std::{
    io,
    process::{Child, ExitStatus},
    sync::{Arc, Mutex},
};

/// Is reaped as soon as it ends. Until this process has seen that, its number belongs to no other process, so a
/// signal reaches the child or nobody.
#[derive(Clone)]
pub struct OwnChild(Arc<Mutex<Child>>);

impl OwnChild {
    pub fn new(child: Child) -> Self {
        let id = child.id();
        let child = Self(Arc::new(Mutex::new(child)));
        let ended = child.clone();
        let waiter = std::thread::Builder::new()
            .name("rustdesk-child".to_owned())
            .spawn(move || {
                // Without the lock, or nobody could end the child meanwhile.
                wait_for_end(id);
                if let Err(err) = ended.try_wait() {
                    log::error!("The child {id} has ended and cannot be reaped: {err}");
                }
            });
        if let Err(err) = waiter {
            log::error!("Nobody waits for the end of the child {id}: {err}");
        }
        child
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, Child> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn id(&self) -> u32 {
        self.locked().id()
    }

    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.locked().try_wait()
    }

    pub fn kill(&self) -> io::Result<()> {
        self.locked().kill()
    }
}

/// Leaves the child for `try_wait`. An error says that it was reaped already.
fn wait_for_end(id: u32) {
    let mut end: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let mut wait = || unsafe { libc::waitid(libc::P_PID, id, &mut end, libc::WEXITED | libc::WNOWAIT) };
    while wait() != 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::Path,
        process::Command,
        time::{Duration, Instant},
    };

    fn sleep(seconds: &str) -> OwnChild {
        OwnChild::new(Command::new("sleep").arg(seconds).spawn().unwrap())
    }

    /// One that nobody has reaped stays there.
    fn vanishes(child: u32) -> bool {
        let began = Instant::now();
        while Path::new(&format!("/proc/{child}")).exists() {
            if began.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    fn a_child_that_ends_leaves_nothing_behind_although_nobody_asks() {
        let children = ["0", "0.1", "0.2"].map(|seconds| sleep(seconds).id());
        assert!(children.into_iter().all(vanishes));
    }

    #[test]
    fn a_child_can_be_ended_while_it_is_waited_for() {
        let child = sleep("600");
        std::thread::sleep(Duration::from_millis(50));
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        assert!(vanishes(child.id()));
        assert!(child.try_wait().unwrap().is_some());
        child.kill().unwrap();
    }
}
