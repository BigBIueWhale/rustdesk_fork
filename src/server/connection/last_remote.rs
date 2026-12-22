//! What is put back after the last Remote session: the cursor recorder, changed resolutions, the
//! wallpaper, and on macOS and Windows the privacy mode and the virtual displays.
//!
//! Nothing here may keep a later Remote out. A step that fails is logged. What it did not put
//! back stays recorded where it was changed, and the end of the next last session tries again.

use super::*;

/// A new Remote waits so long for a cleanup that is running, so that the two do not change the
/// displays at the same time. One that hangs must not keep the owner out for longer.
const WAIT_FOR_CLEANUP: Duration = Duration::from_secs(10);

struct State {
    closed: bool,
    sessions: usize,
    due: bool,
    running: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum Admission {
    Admitted,
    Wait,
    Closed,
}

impl State {
    const fn new() -> Self {
        Self {
            closed: false,
            sessions: 0,
            due: false,
            running: false,
        }
    }

    fn admit(&mut self, may_wait: bool) -> Admission {
        if self.closed {
            return Admission::Closed;
        }
        if self.running && may_wait {
            return Admission::Wait;
        }
        // A cleanup that has not started is due again when this session has ended.
        self.due = false;
        self.sessions += 1;
        Admission::Admitted
    }

    /// Whether this was the last session.
    fn retire(&mut self) -> bool {
        self.sessions -= 1;
        self.due = self.sessions == 0;
        self.due
    }

    fn begin_cleanup(&mut self) -> bool {
        if !self.due || self.running {
            return false;
        }
        self.due = false;
        self.running = true;
        true
    }

    fn is_drained(&self) -> bool {
        self.sessions == 0 && !self.due && !self.running
    }
}

static STATE: StdMutex<State> = StdMutex::new(State::new());
static WORKER: StdMutex<Option<std::thread::JoinHandle<()>>> = StdMutex::new(None);
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Held by a Remote session, and by its work on the displays, which may end after it.
pub(super) struct RemoteLease(());

impl RemoteLease {
    pub(super) async fn acquire() -> ResultType<Self> {
        let deadline = tokio::time::Instant::now() + WAIT_FOR_CLEANUP;
        loop {
            let changed = CHANGED.notified();
            let may_wait = tokio::time::Instant::now() < deadline;
            let admission = STATE.lock().unwrap().admit(may_wait);
            match admission {
                Admission::Admitted => break,
                Admission::Closed => bail!("The server is ending"),
                Admission::Wait => {
                    if tokio::time::timeout_at(deadline, changed).await.is_err() {
                        log::error!(
                            "The cleanup after the last Remote does not end; not waiting for it"
                        );
                    }
                }
            }
        }
        let lease = Self(());
        if let Err(error) = try_start_record_cursor_pos() {
            log::error!("The cursor position is not recorded: {error}");
        }
        Ok(lease)
    }
}

impl Drop for RemoteLease {
    fn drop(&mut self) {
        if STATE.lock().unwrap().retire() {
            start_cleanup();
        }
    }
}

fn start_cleanup() {
    let worker = std::thread::Builder::new()
        .name("rustdesk-final-remote-cleanup".to_owned())
        .spawn(|| {
            while STATE.lock().unwrap().begin_cleanup() {
                put_everything_back();
                STATE.lock().unwrap().running = false;
                CHANGED.notify_waiters();
            }
        });
    match worker {
        Ok(worker) => *WORKER.lock().unwrap() = Some(worker),
        Err(error) => {
            log::error!("The cleanup after the last Remote could not start: {error}");
            STATE.lock().unwrap().due = false;
        }
    }
}

fn put_everything_back() {
    let done = |what: &str, result: ResultType<()>| {
        if let Err(error) = result {
            log::error!("After the last Remote, {what} failed: {error}");
        }
    };
    done("stopping the cursor recorder", try_stop_record_cursor_pos());
    done(
        "waiting for a starting privacy mode",
        privacy_mode::wait_for_pending_privacy_activation(),
    );
    #[cfg(target_os = "windows")]
    {
        *WALLPAPER_REMOVER.lock().unwrap() = None;
    }
    done(
        "restoring the resolutions",
        display_service::restore_resolutions(),
    );
    #[cfg(target_os = "macos")]
    if let Some(result) = privacy_mode::force_turn_off_privacy(None) {
        done("ending the privacy mode", result);
    }
    #[cfg(target_os = "windows")]
    done(
        "removing the virtual displays",
        virtual_display_manager::reset_all(),
    );
    // Resolutions go first because they have no durable record.
    #[cfg(target_os = "linux")]
    {
        *WALLPAPER_REMOVER.lock().unwrap() = None;
    }
}

/// `None` once the server is ending. It cannot begin to end while the guard lives.
pub(super) fn not_ending() -> Option<impl Sized> {
    Some(STATE.lock().unwrap()).filter(|state| !state.closed)
}

pub(super) fn close() {
    STATE.lock().unwrap().closed = true;
    CHANGED.notify_waiters();
}

pub(super) fn is_drained() -> bool {
    STATE.lock().unwrap().is_drained()
}

pub(super) fn join_worker() -> std::thread::Result<()> {
    let worker = WORKER.lock().unwrap().take();
    worker.map_or(Ok(()), |worker| worker.join())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_remote_replaces_a_cleanup_that_has_not_started() {
        let mut state = State::new();
        assert_eq!(state.admit(true), Admission::Admitted);
        assert!(state.retire());
        assert_eq!(state.admit(true), Admission::Admitted);
        assert!(!state.begin_cleanup());
        assert!(state.retire());
        assert!(state.begin_cleanup());
    }

    #[test]
    fn a_new_remote_waits_for_a_running_cleanup_but_not_for_ever() {
        let mut state = State::new();
        assert_eq!(state.admit(true), Admission::Admitted);
        assert!(state.retire());
        assert!(state.begin_cleanup());
        assert_eq!(state.admit(true), Admission::Wait);
        assert_eq!(state.admit(false), Admission::Admitted);
        // The one that hung is over, and the next one is due only after the session.
        state.running = false;
        assert!(!state.begin_cleanup());
        assert!(state.retire());
        assert!(state.begin_cleanup());
    }

    #[test]
    fn only_the_last_session_starts_the_cleanup() {
        let mut state = State::new();
        assert_eq!(state.admit(true), Admission::Admitted);
        assert_eq!(state.admit(true), Admission::Admitted);
        assert!(!state.retire());
        assert!(!state.begin_cleanup() && !state.is_drained());
        assert!(state.retire());
        assert!(!state.is_drained());
        assert!(state.begin_cleanup());
        assert!(!state.is_drained());
        state.running = false;
        assert!(state.is_drained());
    }

    #[tokio::test]
    async fn a_resolution_that_cannot_be_restored_keeps_nobody_out() {
        display_service::remember_original_resolution("no such display", (800, 600));
        drop(RemoteLease::acquire().await.unwrap());
        while !is_drained() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(display_service::restore_resolutions().is_err());
        drop(RemoteLease::acquire().await.unwrap());
    }

    #[test]
    fn nobody_is_admitted_once_the_server_ends() {
        let mut state = State::new();
        state.closed = true;
        assert_eq!(state.admit(true), Admission::Closed);
        assert_eq!(state.admit(false), Admission::Closed);
    }
}
