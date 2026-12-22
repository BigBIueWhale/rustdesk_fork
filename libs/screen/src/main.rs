//! `rustdesk-screen test`: see `trial.rs`.
//! `rustdesk-screen picture|input SESSION VT SERVICE NUMBER`, `rustdesk-screen convert CARD`: these are started by RustDesk.
//!
//! The service starts it twice beside the server process of a Wayland desktop. The kernel shows
//! displayed buffers and takes typing only from root, and GNOME refuses its own interfaces to everybody
//! while the screen is locked. So one of the two reads the picture and the other one types, for one
//! session and only while that session is displayed. They are two so that a graphics driver that hangs
//! cannot hold up the release of a key. Each has its own way to the server process, and ends with it or
//! with the service.
//!
//! The third one is started by the server process itself, with its rights: see `convert.rs`.
#![cfg(target_os = "linux")]

mod card;
mod gpu;
mod input;
mod kernel;
mod rights;
mod session;
mod socket;
mod trial;

use card::Card;
use gpu::Gpu;
use input::Input;
use rustdesk_screen::{
    ask,
    wire::{self, Shared},
    Converted, Displays, Done, Picture, Request, DARK, NOT_SHOWN, OK, REFUSED, SAME,
};
use session::Session;
use socket::{send, Received, Requests};
use std::{
    fs::File,
    io,
    os::{
        fd::{AsFd as _, OwnedFd},
        unix::fs::MetadataExt as _,
    },
    time::{Duration, Instant},
};

const MAX_CARDS: usize = 16;
/// How often to try a card of which logind knows nothing.
const UNKNOWN_AGAIN: Duration = Duration::from_secs(5);

fn card_path(number: usize) -> String {
    format!("/dev/dri/card{number}")
}

fn status_of(err: io::Error) -> i32 {
    match err.kind() {
        io::ErrorKind::InvalidInput => REFUSED,
        // No card yet: it has no number of its own.
        io::ErrorKind::NotFound => libc::ENOENT,
        _ => err.raw_os_error().unwrap_or(libc::EIO),
    }
}

trait Work {
    fn answer(&mut self, request: &Request) -> io::Result<()>;
    /// What has to be done without a request. Returns when it has to be done again.
    fn look(&mut self) -> io::Result<Option<Duration>>;
}

fn serve(mut requests: Requests, mut work: impl Work) -> io::Result<()> {
    let mut look_again: Option<Instant> = None;
    loop {
        match requests.receive(look_again)? {
            Received::Request(request) => work.answer(&request)?,
            Received::TimeIsUp => {}
            Received::End => return Ok(()),
        }
        if look_again.map_or(true, |again| again <= Instant::now()) {
            look_again = work.look()?.map(|wait| Instant::now() + wait);
        }
    }
}

struct Pictures {
    session: Session,
    cards: [Option<Card>; MAX_CARDS],
    /// When a card can be tried that logind does not know about.
    try_unknown: Instant,
}

impl Pictures {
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
        answer.status = DARK;
        Ok(())
    }

    /// The check before the work keeps this process away from a card that another desktop is taking.
    /// The one after it is for the picture: while the kernel was asked, which can take long, another
    /// session may have come on display.
    fn status(&self, status: i32, result: io::Result<()>) -> i32 {
        match result {
            _ if !self.session.is_shown() => NOT_SHOWN,
            Ok(()) => status,
            Err(err) => status_of(err),
        }
    }
}

impl Work for Pictures {
    fn answer(&mut self, request: &Request) -> io::Result<()> {
        let shown = self.session.is_shown();
        if request.code == ask::DISPLAYS {
            let mut answer = Displays::default();
            let result = if shown {
                self.displays(&mut answer)
            } else {
                Ok(())
            };
            let status = if shown {
                self.status(OK, result)
            } else {
                NOT_SHOWN
            };
            if status != OK {
                answer = Displays::default();
            }
            answer.status = status;
            return send(request, answer, &[]);
        }
        let (mut answer, mut buffers) = (Picture::default(), Vec::new());
        let result = match request.code {
            _ if !shown => Ok(()),
            ask::PICTURE => self.picture(request, &mut answer, &mut buffers),
            ask::POINTER => self.pointer(&mut answer, &mut buffers),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        };
        answer.status = if shown {
            self.status(answer.status, result)
        } else {
            NOT_SHOWN
        };
        if answer.status != OK {
            buffers.clear();
            answer = Picture {
                status: answer.status,
                mark: answer.mark,
                ..Default::default()
            };
        }
        answer.descriptors = buffers.len() as u32;
        send(request, answer, &buffers)
    }

    fn look(&mut self) -> io::Result<Option<Duration>> {
        Ok(self.cards.iter_mut().flatten().filter_map(Card::look).min())
    }
}

struct Typing {
    session: Session,
    input: Input,
    /// Not every computer has virtual terminals.
    consoles: Option<File>,
}

impl Typing {
    fn type_(&mut self, request: &Request) -> io::Result<()> {
        let (a, b) = (request.a, request.b);
        match request.code {
            ask::INPUT if a == 1 => self.input.create(),
            ask::INPUT if a == 0 => self.input.remove(),
            ask::KEY if b < 2 => self.input.key(a, b == 1),
            ask::MOVE_TO => self.input.move_to(a, b),
            ask::MOVE_BY => self.input.move_by(a as i32, b as i32),
            ask::WHEEL => self.input.wheel(a as i32, b as i32),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    /// Another session is displayed: no key may go there or stay down there. If the devices cannot be
    /// removed, they end with this process.
    fn is_shown(&mut self) -> io::Result<bool> {
        let shown = self.session.is_shown();
        if !shown {
            self.input.remove()?;
        }
        Ok(shown)
    }
}

impl Work for Typing {
    fn answer(&mut self, request: &Request) -> io::Result<()> {
        let mut answer = Done::default();
        // Not for a movement of the pointer or the end of a session: somebody may be typing there.
        let is_pressed = request.code == ask::KEY && request.b == 1;
        if !self.is_shown()? && is_pressed {
            if let Some(consoles) = &self.consoles {
                self.session.bring_back(consoles)?;
            }
        }
        answer.status = match self.is_shown()? {
            false => NOT_SHOWN,
            true => self.type_(request).map_or_else(status_of, |()| OK),
        };
        answer.lamps = self.input.lamps();
        send(request, answer, &[])
    }

    fn look(&mut self) -> io::Result<Option<Duration>> {
        if !self.input.exists() {
            return Ok(None);
        }
        self.is_shown()?;
        Ok(Some(Duration::from_millis(250)))
    }
}

/// Pictures come in, and go out through the memory that the partner has sent.
fn convert(card: u32, any: bool) -> io::Result<()> {
    socket::check_converter()?;
    // Other programs of the user must not look into this one.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = io::stdin();
    let (mut gpu, mut memory) = (None, None);
    loop {
        let (picture, mut buffers) = match wire::receive::<Picture>(socket.as_fd()) {
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            received => received?,
        };
        let picture = picture.ok_or(io::ErrorKind::InvalidData)?;
        if picture.new_memory != 0 {
            memory = Some(Shared::open(
                buffers.pop().ok_or(io::ErrorKind::InvalidData)?,
            )?);
        }
        let memory = memory.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        if !picture.is_complete(buffers.len()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = match gpu.get_or_insert_with(|| Gpu::open(card, any)) {
            Ok(gpu) => gpu.picture(&picture, &buffers, memory),
            Err(err) => Err(io::Error::new(err.kind(), err.to_string())),
        };
        wire::send(
            socket.as_fd(),
            &Converted::new(picture.serial, &result),
            &[],
            0,
        )?;
    }
}

fn run() -> io::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    if let ["convert", card, rest @ ..] = &arguments[..] {
        return convert(
            card.parse().map_err(|_| io::ErrorKind::InvalidInput)?,
            *rest == ["any"],
        );
    }
    match &arguments[..] {
        ["test"] => return trial::run(),
        ["look", numbers @ ..] => return trial::look(numbers),
        _ => {}
    }
    let [part, id, vt, service, requests] = arguments[..] else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "to test this computer, start it as: sudo rustdesk-screen test",
        ));
    };
    let requests = Requests::new(requests)?;
    let session = Session::new(id, vt)?;
    let service: libc::pid_t = service.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
    match part {
        "picture" => {
            let cards = (0..MAX_CARDS).map(card_path);
            let mut groups: Vec<_> = cards
                .filter_map(|path| Some(std::fs::metadata(path).ok()?.gid()))
                .collect();
            groups.sort_unstable();
            groups.dedup();
            rights::give_up(service, &groups, rights::CAP_SYS_ADMIN, &kernel::OF_CARDS)?;
            serve(requests, Pictures {
                session,
                cards: Default::default(),
                try_unknown: Instant::now(),
            })
        }
        "input" => {
            let input = Input::open().map_err(|err| {
                io::Error::new(err.kind(), format!("no typing, /dev/uinput: {err}"))
            })?;
            let consoles = File::options().write(true).open("/dev/tty0").ok();
            rights::give_up(service, &[], rights::CAP_SYS_TTY_CONFIG, &kernel::OF_INPUT)?;
            serve(requests, Typing {
                session,
                input,
                consoles,
            })
        }
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("rustdesk-screen: {err}");
        std::process::exit(1);
    }
}
