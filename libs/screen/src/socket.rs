//! Requests come in through the standard input, and answers go out through the standard output: see
//! `link` in `wire.rs`.

use rustdesk_screen::{wire, Answer, Message as _, Request};
use std::{
    io,
    os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, OwnedFd},
    time::Instant,
};

fn wrong_start() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "RustDesk starts this program. To test a computer: rustdesk-screen test")
}

/// Only this kind keeps the borders of messages and also tells when the partner has gone.
pub fn is_message_socket(socket: BorrowedFd) -> bool {
    let mut kind: libc::c_int = 0;
    let mut size = std::mem::size_of_val(&kind) as libc::socklen_t;
    let address = (&mut kind as *mut libc::c_int).cast();
    let known = unsafe { libc::getsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_TYPE, address, &mut size) };
    known == 0 && kind == libc::SOCK_SEQPACKET
}

pub fn check() -> io::Result<()> {
    let mut requests: libc::stat = unsafe { std::mem::zeroed() };
    let is_pipe = unsafe { libc::fstat(libc::STDIN_FILENO, &mut requests) } == 0
        && requests.st_mode & libc::S_IFMT == libc::S_IFIFO;
    if is_pipe && is_message_socket(io::stdout().as_fd()) { Ok(()) } else { Err(wrong_start()) }
}

/// For the converter, which gets buffers from its partner and has the same rights.
pub fn check_converter() -> io::Result<()> {
    if is_message_socket(io::stdin().as_fd()) { Ok(()) } else { Err(wrong_start()) }
}

pub enum Received {
    Request(Request),
    TimeIsUp,
    /// The server process has ended.
    End,
}

pub fn receive(until: Option<Instant>) -> io::Result<Received> {
    let mut poll = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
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
    // The kernel keeps so few bytes together, so a part of a request is none.
    let length = unsafe { libc::read(libc::STDIN_FILENO, bytes.as_mut_ptr().cast(), bytes.len()) };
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
    wire::send(io::stdout().as_fd(), &answer, &buffers, libc::MSG_DONTWAIT)
}
