//! What the server child may ask of the service: a few single bytes, in this direction only.
//!
//! They go through a pipe that the child gets at its start. No other process can write into it.

use hbb_common::{bail, libc, log, ResultType};
use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::Command,
    sync::{Mutex, MutexGuard},
};

/// Tells the child the number of its end.
const LINK: &str = "RUSTDESK_SERVICE_WISHES";
/// The first viewer begins to control the desktop, or the last one has left: see `client.rs` of
/// `rustdesk-screen`.
const NOT_WATCHED: u8 = 0;
const WATCHED: u8 = 1;
const RESTART: u8 = 2;

struct Pipe {
    file: File,
    is_watched: bool,
    restart: bool,
}

static PIPE: Mutex<Option<Pipe>> = Mutex::new(None);
/// In the child.
static OWN_END: Mutex<Option<File>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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

/// Before the start of a server child. The result is its end.
pub(super) fn begin() -> io::Result<OwnedFd> {
    let mut pair = [0; 2];
    if unsafe { libc::pipe2(pair.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new, and nobody else knows their numbers.
    let [read, write] = pair.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    *locked(&PIPE) = Some(Pipe { file: read.into(), is_watched: false, restart: false });
    Ok(write)
}

pub(super) fn pass_own_end(command: &mut Command, own: &OwnedFd) {
    pass(command, LINK, [own]);
}

/// From time to time in the service. Once, and without waiting: a child that writes without an end must
/// not keep the service here.
pub(super) fn read() {
    if let Some(pipe) = locked(&PIPE).as_mut() {
        let mut news = [0u8; 4096];
        let length = match pipe.file.read(&mut news) {
            // The child has ended.
            Ok(0) => {
                pipe.is_watched = false;
                0
            }
            Ok(length) => length,
            // There is no news.
            Err(_) => 0,
        };
        for wish in &news[..length] {
            match *wish {
                NOT_WATCHED => pipe.is_watched = false,
                WATCHED => pipe.is_watched = true,
                RESTART => pipe.restart = true,
                _ => {}
            }
        }
    }
}

/// Whether a viewer controls the Wayland desktop.
pub(super) fn is_watched() -> bool {
    locked(&PIPE).as_ref().map_or(false, |pipe| pipe.is_watched)
}

pub(super) fn takes_restart() -> bool {
    locked(&PIPE).as_mut().map_or(false, |pipe| std::mem::take(&mut pipe.restart))
}

/// In the child, before it starts anything.
pub(super) fn take_own_end() -> io::Result<()> {
    if let Some([own]) = take(LINK)? {
        *locked(&OWN_END) = Some(own.into());
    }
    Ok(())
}

pub(super) fn link_number() -> Vec<libc::c_int> {
    passed(LINK)
}

/// In the child: for `rustdesk-screen`, which tells when somebody watches.
pub(super) fn another_end() -> io::Result<OwnedFd> {
    match &*locked(&OWN_END) {
        Some(own) => Ok(own.try_clone()?.into()),
        None => Err(io::ErrorKind::NotConnected.into()),
    }
}

/// In the server process: the owner has pressed "Restart". Programs with unsaved documents do not stop
/// that: nobody sits there to answer their questions.
pub fn ask_restart() -> ResultType<()> {
    match locked(&OWN_END).as_mut() {
        Some(own) => own.write_all(&[RESTART])?,
        // Without the service, this process has only the rights of its user.
        None => match system_shutdown::reboot() {
            Ok(()) => {}
            Err(err) => bail!("{err}"),
        },
    }
    Ok(())
}

/// In the service. The first way that works.
pub(super) fn restart() {
    log::info!("Restart by the peer");
    // The first one gives programs a moment to save, but asks none for permission. The second one does
    // the same without logind. The last one is for computers without systemd.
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
    fn a_child_is_heard_once_and_cannot_hold_the_service_up() {
        let mut child = File::from(begin().unwrap());
        read();
        assert!(!is_watched() && !takes_restart());
        child.write_all(&[WATCHED, RESTART, 77]).unwrap();
        read();
        assert!(is_watched());
        assert!(takes_restart() && !takes_restart());
        // More than one turn takes in.
        while child.write(&[WATCHED; 4096]).is_ok() {}
        read();
        assert!(is_watched());
        drop(child);
        // Without a child, nobody watches.
        (0..100).for_each(|_| read());
        assert!(!is_watched());
    }
}
