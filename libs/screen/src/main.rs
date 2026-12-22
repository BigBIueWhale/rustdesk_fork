//! `rustdesk-screen SESSION VT`
//!
//! The service starts it beside the server process of a Wayland desktop, with their common socket as
//! standard input. The kernel shows displayed buffers and takes typing only from root, and GNOME
//! refuses its own interfaces to everybody while the screen is locked. So this small program does both,
//! for one session and only while that session is displayed. It ends with the server process.
#![cfg(target_os = "linux")]

mod card;
mod input;
mod kernel;
mod rights;

use card::Card;
use input::Input;
use rustdesk_screen::{
    ask, Answer, Displays, Done, Message, Picture, Request, MAX_DESCRIPTORS, NOT_SHOWN, OK,
    REFUSED, SAME,
};
use std::{
    ffi::CString,
    fs::File,
    io::{self, Read as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::fs::{FileExt as _, MetadataExt as _},
    },
    time::{Duration, Instant},
};

const SOCKET: libc::c_int = libc::STDIN_FILENO;
const MAX_CARDS: usize = 16;
/// Compositors that get their devices from `seatd` leave no trace at logind. They have begun after
/// this time, or else it does not matter for long.
const UNKNOWN_FIRST: Duration = Duration::from_secs(20);
const UNKNOWN_AGAIN: Duration = Duration::from_secs(5);

/// Whether the session of our server process is the one on display.
struct Session {
    id: String,
    /// `tty2` for example, and where the kernel tells which one is displayed. The kernel knows it at
    /// once, and logind knows whose session that is.
    terminal: Option<(String, File)>,
}

impl Session {
    fn new(id: &str, vt: &str) -> io::Result<Self> {
        let vt: u32 = vt.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
        // A seat without virtual terminals has the number 0.
        let terminal = match vt {
            0 => None,
            vt => Some((
                format!("tty{vt}"),
                File::open("/sys/class/tty/tty0/active")?,
            )),
        };
        Ok(Self {
            id: id.to_owned(),
            terminal,
        })
    }

    fn is_shown(&self) -> bool {
        if let Some((name, active)) = &self.terminal {
            let mut text = [0u8; 16];
            match active.read_at(&mut text, 0) {
                Ok(length) if text[..length].strip_suffix(b"\n") == Some(name.as_bytes()) => {}
                _ => return false,
            }
        }
        // `sd_seat_get_active` reads the same file.
        value("/run/systemd/seats/seat0", "ACTIVE=").as_ref() == Some(&self.id)
    }

    /// Whether the compositor controls this card. `None`: it does not get its devices from logind,
    /// or has not begun yet.
    fn controls(&self, card: usize) -> Option<bool> {
        let file = format!("/run/systemd/sessions/{}", self.id);
        value(&file, "CONTROLLER=")?;
        let devices = value(&file, "DEVICES=").unwrap_or_default();
        let card = format!("226:{card}");
        Some(devices.split_whitespace().any(|device| device == card))
    }
}

/// logind replaces its files as a whole, so none is read half written.
fn value(path: &str, name: &str) -> Option<String> {
    let mut text = String::new();
    open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    Some(line.to_owned())
}

fn open(path: &str) -> io::Result<File> {
    let path = CString::new(path)?;
    let fd = unsafe { libc::open(path.as_ptr(), rights::OPEN) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn card_path(number: usize) -> String {
    format!("/dev/dri/card{number}")
}

struct Screen {
    session: Session,
    cards: [Option<Card>; MAX_CARDS],
    /// When a card can be tried that logind does not know about.
    try_unknown: Instant,
    input: io::Result<Input>,
}

impl Screen {
    /// Whoever opens a card that nobody controls gets the control, and for that moment a desktop that
    /// is just starting cannot have it and may give up. So a card is opened when the compositor has it.
    fn open_cards(&mut self) -> io::Result<()> {
        let try_unknown = self.try_unknown <= Instant::now();
        let mut result = Err(io::ErrorKind::NotFound.into());
        for (number, card) in self.cards.iter_mut().enumerate() {
            if card.is_none() && self.session.controls(number).unwrap_or(try_unknown) {
                match Card::open(&card_path(number)) {
                    Ok(opened) => *card = Some(opened),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    // A card that only computes has no monitors.
                    Err(err) if err.raw_os_error() == Some(libc::EOPNOTSUPP) => {}
                    Err(err) => result = result.or(Err(err)),
                }
            }
            if card.is_some() {
                result = Ok(());
            }
        }
        if try_unknown {
            self.try_unknown = Instant::now() + UNKNOWN_AGAIN;
        }
        result
    }

    fn displays(&mut self, answer: &mut Displays) -> io::Result<()> {
        self.open_cards()?;
        for (number, slot) in self.cards.iter_mut().enumerate() {
            let Some(card) = slot else { continue };
            match card.displays(number as u32, &mut answer.list, &mut answer.count) {
                // It was unplugged.
                Err(err) if err.raw_os_error() == Some(libc::ENODEV) => *slot = None,
                result => result?,
            }
        }
        Ok(())
    }

    fn picture(
        &mut self,
        request: &Request,
        answer: &mut Picture,
        buffers: &mut Vec<OwnedFd>,
    ) -> io::Result<()> {
        let card = self
            .cards
            .get_mut((request.a >> 24) as usize)
            .and_then(Option::as_mut);
        let card = card.ok_or(io::ErrorKind::InvalidInput)?;
        answer.display = request.a;
        if !card.picture(request.a, request.mark, answer, buffers)? {
            answer.status = SAME;
        }
        Ok(())
    }

    fn pointer(&mut self, answer: &mut Picture, buffers: &mut Vec<OwnedFd>) -> io::Result<()> {
        for (number, card) in self.cards.iter_mut().enumerate() {
            if let Some(card) = card {
                if card.pointer(number as u32, answer, buffers)? {
                    return Ok(());
                }
            }
        }
        answer.status = rustdesk_screen::DARK;
        Ok(())
    }

    fn input(&mut self, request: &Request, answer: &mut Done) -> io::Result<()> {
        let input = match &mut self.input {
            Ok(input) => input,
            Err(err) => {
                return Err(io::Error::from_raw_os_error(
                    err.raw_os_error().unwrap_or(libc::ENODEV),
                ))
            }
        };
        let (a, b) = (request.a, request.b);
        match request.code {
            ask::INPUT if a == 1 => input.create()?,
            ask::INPUT if a == 0 => input.remove()?,
            ask::KEY if b < 2 => input.key(a, b == 1)?,
            ask::MOVE_TO => input.move_to(a, b)?,
            ask::MOVE_BY => input.move_by(a as i32, b as i32)?,
            ask::WHEEL => input.wheel(a as i32, b as i32)?,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
        answer.lamps = input.lamps();
        Ok(())
    }

    fn answer(&mut self, request: &Request) -> io::Result<()> {
        let shown = self.session.is_shown();
        if !shown {
            self.leave();
        }
        let status = |result: io::Result<()>, status: i32| match result {
            _ if !shown => NOT_SHOWN,
            Ok(()) => status,
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => REFUSED,
            Err(err) => err.raw_os_error().unwrap_or(libc::EIO),
        };
        match request.code {
            ask::DISPLAYS => {
                let mut answer = Displays::default();
                let result = if shown {
                    self.displays(&mut answer)
                } else {
                    Ok(())
                };
                answer.status = status(result, OK);
                send(request, answer, &[])
            }
            ask::PICTURE | ask::POINTER => {
                let (mut answer, mut buffers) = (Picture::default(), Vec::new());
                let result = match request.code {
                    _ if !shown => Ok(()),
                    ask::PICTURE => self.picture(request, &mut answer, &mut buffers),
                    _ => self.pointer(&mut answer, &mut buffers),
                };
                answer.status = status(result, answer.status);
                if answer.status != OK {
                    buffers.clear();
                }
                answer.descriptors = buffers.len() as u32;
                send(request, answer, &buffers)
            }
            _ => {
                let mut answer = Done::default();
                let result = if shown {
                    self.input(request, &mut answer)
                } else {
                    Ok(())
                };
                answer.status = status(result, OK);
                send(request, answer, &[])
            }
        }
    }

    /// Another session is displayed: what is typed must not go there.
    fn leave(&mut self) {
        if let Ok(input) = &mut self.input {
            if let Err(err) = input.remove() {
                // The devices end with this program at the latest.
                eprintln!("rustdesk-screen: the input devices were not removed: {err}");
                std::process::exit(1);
            }
        }
    }

    /// What has to be done without a request. Returns when it has to be done again.
    fn look(&mut self) -> Option<Duration> {
        let again = self.cards.iter_mut().flatten().filter_map(Card::look).min();
        if !matches!(&self.input, Ok(input) if input.exists()) {
            return again;
        }
        // No key may stay down on the desktop of somebody else.
        if !self.session.is_shown() {
            self.leave();
        }
        let soon = Duration::from_millis(250);
        Some(again.map_or(soon, |again| again.min(soon)))
    }
}

fn send(request: &Request, mut answer: impl Answer, buffers: &[OwnedFd]) -> io::Result<()> {
    answer.set_serial(request.serial);
    const SPACE: usize = MAX_DESCRIPTORS * std::mem::size_of::<libc::c_int>();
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
    if unsafe { libc::sendmsg(SOCKET, &message, libc::MSG_NOSIGNAL) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

enum Received {
    Request(Request),
    TimeIsUp,
    /// The server process has ended.
    End,
}

fn receive(until: Option<Instant>) -> io::Result<Received> {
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
            return if err.kind() == io::ErrorKind::Interrupted {
                Ok(Received::TimeIsUp)
            } else {
                Err(err)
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

fn run() -> io::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [id, vt] = arguments.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the service starts this program",
        ));
    };
    let session = Session::new(id, vt)?;
    let input = Input::open();
    if let Err(err) = &input {
        eprintln!("rustdesk-screen: no typing, /dev/uinput: {err}");
    }
    let mut groups: Vec<_> = (0..MAX_CARDS)
        .filter_map(|number| Some(std::fs::metadata(card_path(number)).ok()?.gid()))
        .collect();
    groups.sort_unstable();
    groups.dedup();
    rights::give_up(&groups)?;

    let mut screen = Screen {
        session,
        cards: Default::default(),
        try_unknown: Instant::now() + UNKNOWN_FIRST,
        input,
    };
    let mut look_again: Option<Instant> = None;
    loop {
        match receive(look_again)? {
            Received::Request(request) => screen.answer(&request)?,
            Received::TimeIsUp => {}
            Received::End => return Ok(()),
        }
        if look_again.map_or(true, |again| again <= Instant::now()) {
            look_again = screen.look().map(|wait| Instant::now() + wait);
        }
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("rustdesk-screen: {err}");
        std::process::exit(1);
    }
}
