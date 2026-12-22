//! Descriptors on their way between the root service, its child and systemd.
//!
//! Root never receives anything from the child, which runs as the user of the desktop. A message can
//! carry a connection, and whoever closes it last has to wait, for as long as the user has chosen
//! (SO_LINGER). That includes a message which nobody has read when root closes its own end. So root's
//! ends are shut for reading, and the child answers by closing a descriptor.

use hbb_common::libc;
use std::{
    io,
    mem::{size_of, size_of_val, zeroed},
    net::Shutdown,
    os::{
        fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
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
