//! Requests come in and answers go out through the standard input.

use rustdesk_screen::{wire, Answer, Message as _, Request};
use std::{
    io,
    os::fd::{AsFd as _, OwnedFd},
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
    answer.set_serial(request.serial);
    let buffers: Vec<_> = buffers.iter().map(|buffer| buffer.as_fd()).collect();
    wire::send(io::stdin().as_fd(), &answer, &buffers, libc::MSG_DONTWAIT)
}
