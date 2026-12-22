//! Descriptors on their way between the root service, its child and systemd.
//!
//! Root never receives anything from the child, which runs as the user of the desktop. A message can
//! carry a connection, and whoever closes it last has to wait, for as long as the user has chosen
//! (SO_LINGER). That includes a message which nobody has read when root closes its own end. So root's
//! ends are shut for reading, and the child answers by closing a descriptor.

use hbb_common::{libc, log, tokio};
use std::{
    io,
    mem::{size_of, size_of_val, zeroed},
    net::Shutdown,
    os::{
        fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    ptr,
    time::{Duration, Instant},
};

/// Room for the header and one descriptor, aligned like the header.
type Control = [u64; 3];
const DESCRIPTOR_BYTES: libc::c_uint = size_of::<RawFd>() as _;

fn with_message<T>(
    bytes: *const u8,
    length: usize,
    control: &mut Control,
    use_it: impl FnOnce(&mut libc::msghdr) -> T,
) -> T {
    let mut data = libc::iovec {
        iov_base: bytes.cast_mut().cast(),
        iov_len: length,
    };
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &mut data;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(control) as _;
    use_it(&mut message)
}

/// Sends a few bytes, and a descriptor with them.
pub(super) fn send(
    socket: BorrowedFd,
    bytes: &[u8],
    descriptor: Option<BorrowedFd>,
) -> io::Result<()> {
    let sent = with_message(bytes.as_ptr(), bytes.len(), &mut [0; 3], |message| unsafe {
        if let Some(descriptor) = descriptor {
            message.msg_controllen = libc::CMSG_SPACE(DESCRIPTOR_BYTES) as _;
            let header = libc::CMSG_FIRSTHDR(message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(DESCRIPTOR_BYTES) as _;
            let place = libc::CMSG_DATA(header).cast::<RawFd>();
            place.write_unaligned(descriptor.as_raw_fd());
        } else {
            message.msg_controllen = 0;
        }
        libc::sendmsg(socket.as_raw_fd(), message, libc::MSG_NOSIGNAL)
    });
    match usize::try_from(sent) {
        Ok(sent) if sent == bytes.len() => Ok(()),
        Ok(_) => Err(io::ErrorKind::WriteZero.into()),
        Err(_) => Err(io::Error::last_os_error()),
    }
}

/// Only for the child: one byte, and what came with it. `None` if nothing will come any more.
pub(super) fn receive(socket: BorrowedFd) -> io::Result<Option<(u8, Option<OwnedFd>)>> {
    let mut byte = 0u8;
    let place = &mut byte as *mut u8;
    let received = with_message(place, 1, &mut [0; 3], |message| unsafe {
        loop {
            match libc::recvmsg(socket.as_raw_fd(), message, libc::MSG_CMSG_CLOEXEC) {
                1 => break,
                0 => return Ok(None),
                _ => {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                }
            }
        }
        let header = libc::CMSG_FIRSTHDR(message);
        let has_descriptor = !header.is_null()
            && (*header).cmsg_level == libc::SOL_SOCKET
            && (*header).cmsg_type == libc::SCM_RIGHTS
            && (*header).cmsg_len as usize >= libc::CMSG_LEN(DESCRIPTOR_BYTES) as usize;
        if has_descriptor {
            let place = libc::CMSG_DATA(header).cast::<RawFd>();
            return Ok(Some(Some(OwnedFd::from_raw_fd(place.read_unaligned()))));
        }
        // The kernel has thrown away what this process has no room for.
        if message.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        }
        Ok(Some(None))
    })?;
    Ok(received.map(|descriptor| (byte, descriptor)))
}

/// Waits until one of the sockets is ready for what is asked of it or has lost its other end, or
/// until the time is over. Returns what each of them is ready for. A signal can end it early.
pub(super) fn wait<const N: usize>(
    sockets: [(BorrowedFd, libc::c_short); N],
    limit: Option<Duration>,
) -> [libc::c_short; N] {
    let mut asked = sockets.map(|(socket, events)| libc::pollfd {
        fd: socket.as_raw_fd(),
        events,
        revents: 0,
    });
    let limit = limit.map_or(-1, |limit| {
        let millis = limit.as_micros().div_ceil(1000);
        libc::c_int::try_from(millis).unwrap_or(libc::c_int::MAX)
    });
    if unsafe { libc::poll(asked.as_mut_ptr(), N as _, limit) } < 0 {
        // Without memory for a moment, nobody may run in circles.
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            std::thread::sleep(Duration::from_millis(50));
        }
        return [0; N];
    }
    asked.map(|asked| asked.revents)
}

/// From Linux 6.16 on, nobody can send a descriptor to this socket or to a connection that it accepts.
/// An older kernel does not know the option. See `interrupt_waits`.
pub(crate) fn refuse_descriptors(socket: BorrowedFd) {
    const SO_PASSRIGHTS: libc::c_int = 83;
    let no: libc::c_int = 0;
    let size = size_of_val(&no) as libc::socklen_t;
    let no = (&no as *const libc::c_int).cast();
    unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, SO_PASSRIGHTS, no, size) };
}

/// While this is on, a signal interrupts whatever this thread waits for, ten times in a millisecond.
/// Programs of the user can fill the queue of a socket, and root has to get through it in a second.
///
/// Whoever closes a connection last has to wait for as long as the one who had it before has chosen
/// (SO_LINGER), whatever O_NONBLOCK says. Only a signal ends that. On older kernels, each message that
/// root reads and each socket that it closes can bring such a connection along.
pub(super) fn interrupt_waits(on: bool) {
    thread_local!(static TIMER: Option<libc::timer_t> = timer_of_this_thread()
        .map_err(|err| log::error!("Others can let this thread wait: {err}"))
        .ok());
    let pause = libc::timespec {
        tv_sec: 0,
        tv_nsec: if on { 100_000 } else { 0 },
    };
    let times = libc::itimerspec {
        it_interval: pause,
        it_value: pause,
    };
    TIMER.with(|timer| {
        if let Some(timer) = timer {
            unsafe { libc::timer_settime(*timer, 0, &times, ptr::null_mut()) };
        }
    });
}

fn timer_of_this_thread() -> io::Result<libc::timer_t> {
    // Nobody else uses this signal here, and where nothing handles it, it does nothing.
    const SIGNAL: libc::c_int = libc::SIGURG;
    extern "C" fn only_interrupt(_: libc::c_int) {}
    let handler: extern "C" fn(libc::c_int) = only_interrupt;
    unsafe {
        let mut action: libc::sigaction = zeroed();
        action.sa_sigaction = handler as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        let mut event: libc::sigevent = zeroed();
        event.sigev_notify = libc::SIGEV_THREAD_ID;
        event.sigev_signo = SIGNAL;
        event.sigev_notify_thread_id = libc::gettid();
        let mut timer: libc::timer_t = zeroed();
        if libc::sigaction(SIGNAL, &action, ptr::null_mut()) != 0
            || libc::timer_create(libc::CLOCK_MONOTONIC, &mut event, &mut timer) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(timer)
    }
}

/// Runs the one thread that serves many strangers. Nobody can let it wait, and it sleeps when there is
/// nothing to do.
pub(crate) fn block_on_without_waits<T>(future: impl std::future::Future<Output = T>) -> io::Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .on_thread_park(|| interrupt_waits(false))
        .on_thread_unpark(|| interrupt_waits(true))
        .build()?;
    interrupt_waits(true);
    let result = runtime.block_on(future);
    // This closes what is left.
    drop(runtime);
    interrupt_waits(false);
    Ok(result)
}

/// Something that the child answers by closing the descriptor that it gets.
pub(super) struct Question(UnixStream);

impl Question {
    pub(super) fn new() -> io::Result<(Self, OwnedFd)> {
        let (mine, of_the_child) = UnixStream::pair()?;
        mine.shutdown(Shutdown::Read)?;
        Ok((Self(mine), of_the_child.into()))
    }

    /// A child that has ended has answered everything.
    pub(super) fn is_answered_within(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if wait([(self.0.as_fd(), 0)], Some(left)) != [0] {
                return true;
            }
            if left.is_zero() {
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::connections::tests::lingering, *};
    use hbb_common::tokio::{io::AsyncReadExt as _, net::UnixStream};
    use std::os::unix::net::{UnixListener, UnixStream as Socket};

    #[test]
    fn a_message_cannot_hold_up_a_thread_that_serves_many() {
        let (service, stranger) = Socket::pair().unwrap();
        service.set_nonblocking(true).unwrap();
        let mut visitors = Vec::new();
        for _ in 0..3 {
            let (visitor, connection) = lingering();
            send(stranger.as_fd(), &[7], Some(connection.as_fd())).unwrap();
            visitors.push(visitor);
        }
        let began = Instant::now();
        // It reads one message, waits for a while, and closes the socket with the others in it.
        block_on_without_waits(async {
            let mut service = UnixStream::from_std(service).unwrap();
            assert_eq!(service.read_u8().await.unwrap(), 7);
            tokio::time::sleep(Duration::from_millis(50)).await;
        })
        .unwrap();
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_socket_refuses_descriptors_where_the_kernel_can() {
        let path = std::env::temp_dir().join(format!("rustdesk-refuse-{}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        refuse_descriptors(listener.as_fd());
        let stranger = Socket::connect(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let sent = send(stranger.as_fd(), &[0], Some(listener.as_fd()));
        let mut release: libc::utsname = unsafe { zeroed() };
        unsafe { libc::uname(&mut release) };
        let release = unsafe { std::ffi::CStr::from_ptr(release.release.as_ptr()) };
        let mut numbers = release.to_str().unwrap().split('.').map(|n| n.parse().unwrap_or(0));
        let version: (u32, u32) = (numbers.next().unwrap(), numbers.next().unwrap());
        assert_eq!(sent.is_err(), version >= (6, 16));
        send(stranger.as_fd(), &[0], None).unwrap();
    }
}
