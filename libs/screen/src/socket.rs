//! Requests come in and answers go out through the standard input.

use rustdesk_screen::{Answer, Message as _, Request, MAX_DESCRIPTORS};
use std::{
    io,
    os::fd::{AsRawFd as _, OwnedFd},
    time::Instant,
};

const SOCKET: libc::c_int = libc::STDIN_FILENO;

/// Only a socket of this kind keeps the borders of messages and also tells when the partner has gone.
pub fn check() -> io::Result<()> {
    let mut kind: libc::c_int = 0;
    let mut size = std::mem::size_of_val(&kind) as libc::socklen_t;
    let address = (&mut kind as *mut libc::c_int).cast();
    if unsafe { libc::getsockopt(SOCKET, libc::SOL_SOCKET, libc::SO_TYPE, address, &mut size) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if kind != libc::SOCK_SEQPACKET {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the service starts this program",
        ));
    }
    Ok(())
}

pub enum Received {
    Request(Request),
    TimeIsUp,
    /// The server process has ended.
    End,
}

pub fn receive(until: Option<Instant>) -> io::Result<Received> {
    let mut poll = libc::pollfd {
        fd: SOCKET,
        events: libc::POLLIN,
        revents: 0,
    };
    // Rounded up, so that it is never too early.
    let limit = until.map_or(-1, |until| {
        until.saturating_duration_since(Instant::now()).as_millis() as libc::c_int + 1
    });
    match unsafe { libc::poll(&mut poll, 1, limit) } {
        0 => return Ok(Received::TimeIsUp),
        1 => {}
        _ => {
            let err = io::Error::last_os_error();
            return match err.kind() {
                io::ErrorKind::Interrupted => Ok(Received::TimeIsUp),
                _ => Err(err),
            };
        }
    }
    let mut request = Request::default();
    let bytes = request.bytes_mut();
    // With `MSG_TRUNC`, the result is the real length of a message that is too long.
    let length = unsafe {
        libc::recv(
            SOCKET,
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_TRUNC,
        )
    };
    match length {
        0 => Ok(Received::End),
        length if length == bytes.len() as isize => Ok(Received::Request(request)),
        length if length < 0 => Err(io::Error::last_os_error()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// A partner that does not read its answers must not hold this program up: then it is an error.
pub fn send(request: &Request, mut answer: impl Answer, buffers: &[OwnedFd]) -> io::Result<()> {
    const SPACE: usize = MAX_DESCRIPTORS * std::mem::size_of::<libc::c_int>();
    answer.set_serial(request.serial);
    let bytes = answer.bytes();
    let mut part = libc::iovec {
        iov_base: bytes.as_ptr() as *mut _,
        iov_len: bytes.len(),
    };
    // Aligned for `cmsghdr`.
    let mut control = [0u64; (SPACE + 32) / 8];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    (message.msg_iov, message.msg_iovlen) = (&mut part, 1);
    if !buffers.is_empty() {
        let size = std::mem::size_of_val(buffers);
        if size > SPACE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = unsafe { libc::CMSG_SPACE(size as u32) } as _;
        // SAFETY: `control` has room for the head and `size` bytes, and the length above says so.
        unsafe {
            let head = &mut *libc::CMSG_FIRSTHDR(&message);
            (head.cmsg_level, head.cmsg_type) = (libc::SOL_SOCKET, libc::SCM_RIGHTS);
            head.cmsg_len = libc::CMSG_LEN(size as u32) as _;
            let target = libc::CMSG_DATA(head).cast::<libc::c_int>();
            for (index, buffer) in buffers.iter().enumerate() {
                target.add(index).write_unaligned(buffer.as_raw_fd());
            }
        }
    }
    if unsafe { libc::sendmsg(SOCKET, &message, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
