//! The two processes of `rustdesk-screen` beside the server child of a Wayland desktop.
//!
//! The child gets the ways to them when it starts, and has no way to reach them again. So the
//! service keeps the other ends too: a process that has ended is started again with the same ones,
//! and the child goes on with it.

use super::wishes;
use hbb_common::{anyhow::anyhow, libc, log, ResultType};
use std::{
    io,
    os::{
        fd::{AsRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Beside the program of the service, where only root can change it.
const PROGRAM: &str = "rustdesk-screen";
/// Tells the child the numbers of its six descriptors.
const LINKS: &str = "RUSTDESK_SERVICE_SCREEN";
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A process that waits in a graphics driver cannot be killed before the driver lets it go.
const KILL_LIMIT: Duration = Duration::from_millis(500);

struct Part {
    name: &'static str,
    /// Requests to it, its bell, and its answers. Nobody can make this service wait with them: see
    /// `wire::link`.
    ends: [OwnedFd; 3],
    process: Option<Child>,
    started: Instant,
    pause: Duration,
}

struct Screen {
    session: String,
    terminal: u32,
    parts: [Part; 2],
}

static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);
/// Those that did not end in time.
static HANGING: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Part {
    fn new(name: &'static str) -> io::Result<(Self, [OwnedFd; 3])> {
        let (ends, of_the_child) = rustdesk_screen::wire::link()?;
        let part = Self { name, ends, process: None, started: Instant::now(), pause: FIRST_PAUSE };
        Ok((part, of_the_child))
    }

    fn start(&mut self, session: &str, terminal: u32) -> ResultType<()> {
        let program = super::service_child_account::program()?.with_file_name(PROGRAM);
        let program = hbb_common::platform::trusted_executable::resolve(&program)
            .ok_or_else(|| anyhow!("{program:?} is not there, or does not belong to root alone"))?;
        self.started = Instant::now();
        let [requests, bell, answers] = &self.ends;
        let number = requests.as_raw_fd();
        let mut command = Command::new(program);
        command
            .args([self.name, session, &terminal.to_string(), &std::process::id().to_string(), &number.to_string()])
            .current_dir("/")
            .env_clear()
            .stdin(Stdio::from(bell.try_clone()?))
            .stdout(Stdio::from(answers.try_clone()?));
        // Not the terminal of whoever started this service by hand.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() == -1 || libc::fcntl(number, libc::F_SETFD, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        // The kernel kills it when the thread that starts it ends. This is the main thread.
        self.process = Some(command.spawn()?);
        Ok(())
    }

    /// Start it again if it has ended, sooner after a long life than after a short one.
    fn keep(&mut self, session: &str, terminal: u32) {
        if let Some(process) = &mut self.process {
            match process.try_wait() {
                Ok(None) => return,
                Ok(Some(status)) => log::warn!("rustdesk-screen {} has ended with {status}", self.name),
                Err(err) => {
                    log::error!("The state of rustdesk-screen {} is unknown: {err}", self.name);
                    return;
                }
            }
            self.process = None;
            let was_short = self.started.elapsed() < LONGEST_PAUSE;
            self.pause = if was_short { (self.pause * 2).min(LONGEST_PAUSE) } else { FIRST_PAUSE };
        }
        if self.started.elapsed() < self.pause {
            return;
        }
        if let Err(err) = self.start(session, terminal) {
            log::error!("rustdesk-screen {} does not start: {err}", self.name);
        }
    }

    fn end(&mut self) {
        let Some(mut process) = self.process.take() else {
            return;
        };
        if let Err(err) = process.kill() {
            log::error!("rustdesk-screen {} cannot be killed: {err}", self.name);
        }
        let end = Instant::now() + KILL_LIMIT;
        while !matches!(process.try_wait(), Ok(Some(_))) {
            if Instant::now() > end {
                log::error!("rustdesk-screen {} hangs in the kernel", self.name);
                locked(&HANGING).push(process);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The ends of the server child, for the time until it has been started.
pub(super) struct Links([[OwnedFd; 3]; 2]);

/// Before the start of a server child for this session.
pub(super) fn begin(session: &str) -> ResultType<Links> {
    end();
    let terminal = hbb_common::platform::linux::terminal_of_session(session)?;
    let (picture, picture_link) = Part::new("picture")?;
    let (input, input_link) = Part::new("input")?;
    let mut screen = Screen { session: session.to_owned(), terminal, parts: [picture, input] };
    for part in &mut screen.parts {
        if let Err(err) = part.start(session, terminal) {
            // The child runs without it, so that files and the terminal can be reached. `keep` goes on.
            log::error!("rustdesk-screen {} does not start: {err}", part.name);
        }
    }
    *locked(&SCREEN) = Some(screen);
    Ok(Links([picture_link, input_link]))
}

impl Links {
    pub(super) fn pass(&self, command: &mut Command) {
        let [[a, b, c], [d, e, f]] = &self.0;
        wishes::pass(command, LINKS, [a, b, c, d, e, f]);
    }
}

/// From time to time while the server child runs.
pub(super) fn keep() {
    if let Some(screen) = locked(&SCREEN).as_mut() {
        for part in &mut screen.parts {
            part.keep(&screen.session, screen.terminal);
        }
    }
    locked(&HANGING).retain_mut(|process| !matches!(process.try_wait(), Ok(Some(_))));
}

/// As soon as the server child has ended. Whoever had taken it over could have passed its descriptors on.
pub(super) fn end() {
    if let Some(mut screen) = locked(&SCREEN).take() {
        screen.parts.iter_mut().for_each(Part::end);
    }
}

/// In the child: the numbers of what it has inherited, which stays open when all others are closed.
pub fn inherited_links() -> Vec<libc::c_int> {
    [wishes::numbers(), wishes::passed(LINKS)].concat()
}

/// In the child, before it starts anything. With the others, this process shows and controls a Wayland
/// desktop from now on.
pub fn take_links() -> ResultType<()> {
    let watched = wishes::take_own_ends()?;
    if let (Some([a, b, c, d, e, f]), Some(watched)) = (wishes::take(LINKS)?, watched) {
        rustdesk_screen::client::connect([a, b, c], [d, e, f], watched)?;
    }
    Ok(())
}
