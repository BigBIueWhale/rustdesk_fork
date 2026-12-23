//! What the server child tells the service: that somebody watches a Wayland desktop, and that the
//! owner wants to restart the computer.
//!
//! The child has the rights of the user of the desktop, and nothing of it may make root wait. A message
//! can carry a connection that is slow to close, and whoever writes into a pipe can hold its lock for as
//! long as he likes. So each of the two is an eventfd: a number that the child raises, and later sets
//! back. Root never reads it, but only looks whether it is there (`poll`), for which the kernel takes
//! no lock.

use hbb_common::{libc, log};
use std::{
    fs::{self, File},
    io::{self, Read as _, Write as _},
    os::{
        fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd},
        unix::{fs::MetadataExt as _, process::CommandExt as _},
    },
    process::Command,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Tells the child the numbers of its two descriptors.
const LINKS: &str = "RUSTDESK_SERVICE_WISHES";

struct Wishes {
    watched: OwnedFd,
    restart: OwnedFd,
    /// The restart that is asked for has been tried.
    is_restart_done: bool,
}

static WISHES: Mutex<Option<Wishes>> = Mutex::new(None);
/// In the child.
static RESTART: Mutex<Option<File>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn eventfd() -> io::Result<OwnedFd> {
    let number = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if number < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: it is new, and nobody else knows its number.
    Ok(unsafe { OwnedFd::from_raw_fd(number) })
}

fn is_raised(wish: BorrowedFd) -> bool {
    let mut poll = libc::pollfd { fd: wish.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut poll, 1, 0) == 1 && poll.revents & libc::POLLIN != 0 }
}

/// In the child.
fn set(wish: &mut File, raised: bool) -> io::Result<()> {
    match raised {
        true => wish.write_all(&1u64.to_ne_bytes()),
        // Reading sets it back. If it was not raised, there is nothing to do.
        false => match wish.read(&mut [0; 8]) {
            Err(err) if err.kind() != io::ErrorKind::WouldBlock => Err(err),
            _ => Ok(()),
        },
    }
}

/// The child gets these descriptors, and in its environment their numbers. Call it after everything
/// else that is done before the start of the program: it takes them out of what is closed there.
pub(super) fn pass<const N: usize>(command: &mut Command, name: &str, descriptors: [&OwnedFd; N]) {
    let numbers = descriptors.map(|descriptor| descriptor.as_raw_fd());
    command.env(name, numbers.map(|number| number.to_string()).join(" "));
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

/// In the child: the numbers that `pass` has given to it under this name.
pub(super) fn passed(name: &str) -> Vec<libc::c_int> {
    let numbers = std::env::var(name).unwrap_or_default();
    numbers.split(' ').filter_map(|number| number.parse().ok()).filter(|number| *number > libc::STDERR_FILENO).collect()
}

/// In the child, once: take over what was passed, and keep it away from every program that it starts.
pub(super) fn take<const N: usize>(name: &str) -> io::Result<Option<[OwnedFd; N]>> {
    let numbers = passed(name);
    std::env::remove_var(name);
    let Ok(numbers) = <[libc::c_int; N]>::try_from(numbers) else {
        return Ok(None);
    };
    for number in numbers {
        if unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: they are open, and their numbers are known only here.
    Ok(Some(numbers.map(|number| unsafe { OwnedFd::from_raw_fd(number) })))
}

/// The ends of the child, for the time until it has been started.
pub(super) struct OwnEnds([OwnedFd; 2]);

impl OwnEnds {
    pub(super) fn pass(&self, command: &mut Command) {
        let [watched, restart] = &self.0;
        pass(command, LINKS, [watched, restart]);
    }
}

/// Before the start of a server child.
pub(super) fn begin() -> io::Result<OwnEnds> {
    let (watched, restart) = (eventfd()?, eventfd()?);
    let own_ends = OwnEnds([watched.try_clone()?, restart.try_clone()?]);
    *locked(&WISHES) = Some(Wishes { watched, restart, is_restart_done: false });
    Ok(own_ends)
}

/// When the child has ended: it has no wishes any more.
pub(super) fn end() {
    *locked(&WISHES) = None;
}

/// Whether a viewer controls the Wayland desktop.
pub(super) fn is_watched() -> bool {
    locked(&WISHES).as_ref().map_or(false, |wishes| is_raised(wishes.watched.as_fd()))
}

/// True once each time that the child has raised its wish.
pub(super) fn takes_restart() -> bool {
    let mut wishes = locked(&WISHES);
    let Some(wishes) = wishes.as_mut() else { return false };
    let is_asked = is_raised(wishes.restart.as_fd());
    let is_new = is_asked && !wishes.is_restart_done;
    wishes.is_restart_done = is_asked;
    is_new
}

pub(super) fn numbers() -> Vec<libc::c_int> {
    passed(LINKS)
}

/// In the child, before it starts anything. The result is what tells whether somebody watches.
pub(super) fn take_own_ends() -> io::Result<Option<OwnedFd>> {
    let Some([watched, restart]) = take(LINKS)? else { return Ok(None) };
    *locked(&RESTART) = Some(restart.into());
    Ok(Some(watched))
}

/// In the server process: the owner has pressed "Restart". `false`: there is no service, and this
/// process has to do it with the rights of its user.
pub fn ask_restart() -> io::Result<bool> {
    match locked(&RESTART).as_mut() {
        Some(restart) => set(restart, true).map(|()| true),
        None => Ok(false),
    }
}

/// In the server process, when the computer is still there: it can be asked again.
pub fn forget_restart() {
    if let Some(restart) = locked(&RESTART).as_mut() {
        if let Err(err) = set(restart, false) {
            log::error!("The wish for a restart cannot be taken back: {err}");
        }
    }
}

/// How long a restart waits for an update of the system.
pub const LIMIT_OF_UPDATE: Duration = Duration::from_secs(600);

/// Whether apt or dpkg is changing the programs of this computer. Everybody may look.
pub fn is_updating() -> bool {
    ["/var/lib/dpkg/lock-frontend", "/var/lib/dpkg/lock"].iter().any(|path| is_locked_by(0, path))
}

fn is_locked_by(account: u32, path: &str) -> bool {
    let (Ok(file), Ok(locks)) = (fs::metadata(path), fs::read_to_string("/proc/locks")) else { return false };
    let place = format!(":{} 0 EOF", file.ino());
    // Another account can lock a file with the same number on a disk of its own.
    let is_by_account = |lock: &str| {
        let holder = lock.split_whitespace().rev().nth(3);
        holder.and_then(|pid| fs::metadata(format!("/proc/{pid}")).ok()).map_or(false, |process| process.uid() == account)
    };
    locks.lines().any(|lock| lock.ends_with(&place) && is_by_account(lock))
}

/// In the service, in a thread of its own. The first way that works. Programs with unsaved documents do
/// not stop it: nobody sits there to answer their questions. An update that is cut off can leave a
/// computer that does not start, so that one gets some time.
pub(super) fn restart() {
    log::info!("Restart by the peer");
    let begin = Instant::now();
    while is_updating() && begin.elapsed() < LIMIT_OF_UPDATE {
        std::thread::sleep(Duration::from_secs(1));
    }
    log::info!("The restart has waited {} s for an update", begin.elapsed().as_secs());
    // The first one gives programs a moment to save. From systemd 257 on, logind refuses it even to root
    // while a program holds the shutdown up. The second one does not ask logind. The last one is for
    // computers without systemd.
    const WAYS: [(&[&str], &[&str]); 3] = [
        (&super::SYSTEMCTL_PATHS, &["reboot", "--ignore-inhibitors", "--no-wall"]),
        (&super::SYSTEMCTL_PATHS, &["start", "reboot.target", "--job-mode=replace-irreversibly", "--no-block"]),
        (&["/usr/sbin/shutdown", "/sbin/shutdown"], &["-r", "now"]),
    ];
    for (programs, arguments) in WAYS {
        let Some(program) = super::trusted_command_path(programs) else { continue };
        let mut command = Command::new(program);
        command.args(arguments).env_clear().stdin(std::process::Stdio::null());
        match command.status() {
            Ok(status) if status.success() => return,
            Ok(status) => log::error!("The restart with {arguments:?} was refused: {status}"),
            Err(err) => log::error!("The restart with {arguments:?} failed: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_of_dpkg_is_seen_while_it_is_held() {
        let path = std::env::temp_dir().join(format!("rustdesk-lock-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let own = unsafe { libc::geteuid() };
        let is_seen = || is_locked_by(own, path.to_str().unwrap());
        assert!(!is_seen());
        // As dpkg does it.
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_WRLCK as _;
        assert_eq!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) }, 0);
        assert!(is_seen());
        assert!(!is_locked_by(own + 1, path.to_str().unwrap()), "somebody else has locked it");
        drop(file);
        assert!(!is_seen());
        fs::remove_file(&path).unwrap();
        assert!(!is_seen());
    }

    #[test]
    fn a_wish_counts_while_it_is_raised_and_a_restart_once() {
        let OwnEnds([watched, restart]) = begin().unwrap();
        let (mut watched, mut restart) = (File::from(watched), File::from(restart));
        assert!(!is_watched() && !takes_restart());
        set(&mut watched, true).unwrap();
        set(&mut restart, true).unwrap();
        assert!(is_watched() && is_watched());
        assert!(takes_restart() && !takes_restart());
        // Again only after the child has taken it back.
        set(&mut restart, true).unwrap();
        assert!(!takes_restart());
        set(&mut restart, false).unwrap();
        assert!(!takes_restart());
        set(&mut restart, true).unwrap();
        assert!(takes_restart());
        for _ in 0..2 {
            set(&mut watched, false).unwrap();
            assert!(!is_watched());
        }
        set(&mut watched, true).unwrap();
        end();
        assert!(!is_watched() && !takes_restart());
    }
}
