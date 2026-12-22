//! How requests come in and answers go out: see `link` in `wire.rs`.

use rustdesk_screen::{
    wire::{self, Slot},
    Answer, Request,
};
use std::{
    io,
    os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd},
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

pub struct Requests {
    slot: Slot,
    /// It waits for the bell, which it never reads: the partner shares its settings and could make that
    /// wait. For the kernel, each ring is news.
    news: OwnedFd,
    last: u32,
}

const BELL: u64 = 0;
const PARTNER: u64 = 1;

impl Requests {
    /// The bell is the standard input, the socket for the answers is the standard output, and the third
    /// descriptor has this number.
    pub fn new(requests: &str) -> io::Result<Self> {
        let number: libc::c_int = requests.parse().map_err(|_| wrong_start())?;
        let is_open = number > libc::STDERR_FILENO && unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) } == 0;
        if !is_open || !is_message_socket(io::stdout().as_fd()) {
            return Err(wrong_start());
        }
        // SAFETY: it is open, and only this function knows its number.
        let slot = Slot::new(unsafe { OwnedFd::from_raw_fd(number) }).map_err(|_| wrong_start())?;
        let news = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if news < 0 {
            return Err(io::Error::last_os_error());
        }
        let news = unsafe { OwnedFd::from_raw_fd(news) };
        let bell = (libc::EPOLLIN | libc::EPOLLET) as u32;
        for (number, events, name) in [(libc::STDIN_FILENO, bell, BELL), (libc::STDOUT_FILENO, 0, PARTNER)] {
            let mut event = libc::epoll_event { events, u64: name };
            if unsafe { libc::epoll_ctl(news.as_raw_fd(), libc::EPOLL_CTL_ADD, number, &mut event) } != 0 {
                return Err(wrong_start());
            }
        }
        Ok(Self { slot, news, last: 0 })
    }

    pub fn receive(&mut self, until: Option<Instant>) -> io::Result<Received> {
        // Rounded up, so that it is never too early.
        let limit = until.map_or(-1, |until| {
            until.saturating_duration_since(Instant::now()).as_millis() as libc::c_int + 1
        });
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 2];
        let count = unsafe { libc::epoll_wait(self.news.as_raw_fd(), events.as_mut_ptr(), 2, limit) };
        if count < 0 {
            let err = io::Error::last_os_error();
            return match err.kind() {
                io::ErrorKind::Interrupted => Ok(Received::TimeIsUp),
                _ => Err(err),
            };
        }
        // Without having asked for it, one hears of the socket only when the partner has gone.
        if events[..count as usize].iter().any(|event| event.u64 == PARTNER) {
            return Ok(Received::End);
        }
        match self.slot.get() {
            Some(request) if request.serial != self.last => {
                self.last = request.serial;
                Ok(Received::Request(request))
            }
            _ => Ok(Received::TimeIsUp),
        }
    }
}

/// A partner that does not read its answers must not hold this program up: then it is an error.
pub fn send(request: &Request, mut answer: impl Answer, buffers: &[OwnedFd]) -> io::Result<()> {
    answer.set_serial(request.serial);
    let buffers: Vec<_> = buffers.iter().map(|buffer| buffer.as_fd()).collect();
    wire::send(io::stdout().as_fd(), &answer, &buffers, libc::MSG_DONTWAIT)
}
