//! The two processes of `rustdesk-screen` beside the server child of a Wayland desktop.
//!
//! The child gets the sockets to them when it starts, and has no way to reach them again. So the
//! service keeps the other ends too: a process that has ended is started again with the same socket,
//! and the child goes on with it.

use hbb_common::{anyhow::anyhow, libc, log, ResultType};
use std::{
    fs::File,
    io::{self, Read as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Beside the program of the service, where only root can change it.
const PROGRAM: &str = "rustdesk-screen";
/// Tells the child the numbers of its three descriptors.
const LINKS: &str = "RUSTDESK_SERVICE_SCREEN";
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A process that waits in a graphics driver cannot be killed before the driver lets it go.
const KILL_LIMIT: Duration = Duration::from_millis(500);

struct Part {
    name: &'static str,
    socket: OwnedFd,
    process: Option<Child>,
    started: Instant,
    pause: Duration,
}

struct Screen {
    session: String,
    terminal: u32,
    parts: [Part; 2],
    /// The child writes 1 when the first viewer begins to control the desktop, and 0 when none does.
    watched: File,
    is_watched: bool,
}

static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);
/// Those that did not end in time.
static HANGING: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// To read without waiting, and to write.
fn pipe() -> io::Result<(File, OwnedFd)> {
    let mut pair = [0; 2];
    if unsafe { libc::pipe2(pair.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new, and nobody else knows their numbers.
    let [read, write] = pair.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    Ok((read.into(), write))
}

impl Part {
    fn new(name: &'static str) -> io::Result<(Self, OwnedFd)> {
        let [socket, of_the_child] = rustdesk_screen::wire::socket_pair()?;
        let part = Self { name, socket, process: None, started: Instant::now(), pause: FIRST_PAUSE };
        Ok((part, of_the_child))
    }

    fn start(&mut self, session: &str, terminal: u32) -> ResultType<()> {
        let program = super::service_child_account::program()?.with_file_name(PROGRAM);
        let program = hbb_common::platform::trusted_executable::resolve(&program)
            .ok_or_else(|| anyhow!("{program:?} is not there, or does not belong to root alone"))?;
        self.started = Instant::now();
        let mut command = Command::new(program);
        command
            .args([self.name, session, &terminal.to_string(), &std::process::id().to_string()])
            .current_dir("/")
            .env_clear()
            .stdin(Stdio::from(self.socket.try_clone()?))
            .stdout(Stdio::null());
        // Not the terminal of whoever started this service by hand.
        unsafe {
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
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
pub(super) struct Links([OwnedFd; 3]);

/// Before the start of a server child for this session.
pub(super) fn begin(session: &str) -> ResultType<Links> {
    end();
    let terminal = hbb_common::platform::linux::terminal_of_session(session)?;
    let (picture, picture_link) = Part::new("picture")?;
    let (input, input_link) = Part::new("input")?;
    let (watched, watched_link) = pipe()?;
    let mut screen =
        Screen { session: session.to_owned(), terminal, parts: [picture, input], watched, is_watched: false };
    for part in &mut screen.parts {
        if let Err(err) = part.start(session, terminal) {
            // The child runs without it, so that files and the terminal can be reached. `keep` goes on.
            log::error!("rustdesk-screen {} does not start: {err}", part.name);
        }
    }
    *locked(&SCREEN) = Some(screen);
    Ok(Links([picture_link, input_link, watched_link]))
}

impl Links {
    /// Call this after everything else that is done before the start of the program: it takes these
    /// out of what is closed there.
    pub(super) fn pass(&self, command: &mut Command) {
        let numbers = [0, 1, 2].map(|index| self.0[index].as_raw_fd());
        command.env(LINKS, numbers.map(|number| number.to_string()).join(" "));
        // SAFETY: a few system calls, and no memory of this process.
        unsafe {
            command.pre_exec(move || {
                for number in numbers {
                    if libc::fcntl(number, libc::F_SETFD, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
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

/// Whether a viewer controls the Wayland desktop.
pub(super) fn is_watched() -> bool {
    let mut screen = locked(&SCREEN);
    let Some(screen) = screen.as_mut() else { return false };
    let mut news = [0u8; 64];
    // It does not wait. The last word counts.
    while let Ok(length @ 1..) = screen.watched.read(&mut news) {
        screen.is_watched = news[length - 1] == 1;
    }
    screen.is_watched
}

/// As soon as the server child has ended. Whoever had taken it over could have passed its sockets on.
pub(super) fn end() {
    if let Some(mut screen) = locked(&SCREEN).take() {
        screen.parts.iter_mut().for_each(Part::end);
    }
}

/// In the child: the numbers of the sockets, which stay open when all others are closed.
pub fn inherited_screen_links() -> Vec<libc::c_int> {
    let numbers = std::env::var(LINKS).unwrap_or_default();
    numbers.split(' ').filter_map(|number| number.parse().ok()).filter(|number| *number > libc::STDERR_FILENO).collect()
}

/// In the child, before it starts anything: from now on this process shows and controls the Wayland
/// desktop, and no program that it starts gets the sockets.
pub fn take_screen_links() -> ResultType<()> {
    let numbers = inherited_screen_links();
    std::env::remove_var(LINKS);
    let Ok(numbers) = <[libc::c_int; 3]>::try_from(numbers) else {
        return Ok(());
    };
    for number in numbers {
        if unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    // SAFETY: they are open, and their numbers are known only here.
    rustdesk_screen::client::connect(numbers.map(|number| unsafe { OwnedFd::from_raw_fd(number) }))?;
    Ok(())
}
