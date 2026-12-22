//! The side of the server process.

pub use crate::layout::Area;
use crate::{
    ask,
    layout::pointer_position,
    wire::{self, Slot},
    Answer, Displays, Done, Picture, Request, MAX_DISPLAYS,
    NOT_SHOWN, OK, REFUSED,
};
use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    os::fd::{AsFd as _, OwnedFd},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// The kernel answers in microseconds. A driver that hangs must not hang the sessions.
const LIMIT: Duration = Duration::from_secs(2);

struct Link {
    requests: Slot,
    bell: File,
    answers: OwnedFd,
    serial: u32,
}

struct Typing {
    link: Link,
    /// How many hold an `Input`.
    controls: usize,
    /// The keys that are down, by their code.
    down: [u64; 4],
    /// The service sees here whether somebody controls this desktop: a number that is raised meanwhile.
    watched: File,
}

impl Typing {
    fn tell(&mut self, watched: bool) -> io::Result<()> {
        match watched {
            true => self.watched.write_all(&1u64.to_ne_bytes()),
            // Reading sets it back.
            false => self.watched.read(&mut [0; 8]).map(drop),
        }
    }
}

static PICTURES: Mutex<Option<Link>> = Mutex::new(None);
static TYPING: Mutex<Option<Typing>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The service has handed these over: the ways to the two processes of `rustdesk-screen`, and one to
/// itself.
pub fn connect(picture: [OwnedFd; 3], input: [OwnedFd; 3], watched: OwnedFd) -> io::Result<()> {
    let typing = Typing { link: Link::new(input)?, controls: 0, down: [0; 4], watched: watched.into() };
    *locked(&TYPING) = Some(typing);
    *locked(&PICTURES) = Some(Link::new(picture)?);
    Ok(())
}

/// The desktop is one of Wayland, and is shown and controlled through the kernel.
pub fn is_connected() -> bool {
    locked(&PICTURES).is_some()
}

impl Link {
    fn new([requests, bell, answers]: [OwnedFd; 3]) -> io::Result<Self> {
        wire::limit(answers.as_fd(), LIMIT)?;
        Ok(Self { requests: Slot::of_the_partner(requests)?, bell: bell.into(), answers, serial: 0 })
    }

    fn exchange<T: Answer>(&mut self, mut request: Request) -> io::Result<(T, Vec<OwnedFd>)> {
        // 0 is no serial.
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        request.serial = self.serial;
        self.requests.put(&request);
        self.bell.write_all(&1u64.to_ne_bytes())?;
        loop {
            // Another size or serial: an answer that came too late for an earlier request.
            if let (Some(answer), descriptors) = wire::receive::<T>(self.answers.as_fd())? {
                if answer.serial() == request.serial {
                    return Ok((answer, descriptors));
                }
            }
        }
    }
}

impl Typing {
    fn input(&mut self, code: u32, a: u32, b: u32) -> io::Result<u32> {
        let request = Request {
            code,
            a,
            b,
            ..Default::default()
        };
        let mut answer: Done = self.link.exchange(request)?.0;
        // The process was started again, or another session was displayed in between.
        if answer.status == libc::ENODEV && self.controls > 0 {
            let create = Request {
                code: ask::INPUT,
                a: 1,
                ..Default::default()
            };
            check(self.link.exchange::<Done>(create)?.0.status)?;
            self.down = [0; 4];
            answer = self.link.exchange(request)?.0;
        }
        if answer.status == NOT_SHOWN {
            // A text console or another session is on the screen. Nothing of ours is down there, and
            // the session goes on: the desktop comes back.
            self.down = [0; 4];
            return Ok(0);
        }
        check(answer.status)?;
        Ok(answer.lamps)
    }
}

fn check(status: i32) -> io::Result<()> {
    match status {
        REFUSED => Err(io::ErrorKind::InvalidInput.into()),
        status if status > 0 => Err(io::Error::from_raw_os_error(status)),
        _ => Ok(()),
    }
}

fn read<T: Answer>(request: Request) -> io::Result<(T, Vec<OwnedFd>)> {
    locked(&PICTURES)
        .as_mut()
        .ok_or(io::ErrorKind::NotConnected)?
        .exchange(request)
}

fn typing<T>(action: impl FnOnce(&mut Typing) -> io::Result<T>) -> io::Result<T> {
    action(
        locked(&TYPING)
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?,
    )
}

/// `None`: another session is on the screen.
pub fn displays() -> io::Result<Option<Vec<crate::Display>>> {
    let answer: Displays = read(Request {
        code: ask::DISPLAYS,
        ..Default::default()
    })?
    .0;
    check(answer.status)?;
    let count = (answer.count as usize).min(MAX_DISPLAYS);
    Ok((answer.status == OK).then(|| answer.list[..count].to_vec()))
}

/// Its status can be `SAME`, `DARK` or `NOT_SHOWN`. Every descriptor that a plane names is there.
pub fn picture(display: u32, mark: u64) -> io::Result<(Picture, Vec<OwnedFd>)> {
    planes(Request {
        code: ask::PICTURE,
        a: display,
        mark,
        ..Default::default()
    })
}

/// The pointer as the only plane, if the status is `OK`.
pub fn pointer() -> io::Result<(Picture, Vec<OwnedFd>)> {
    planes(Request {
        code: ask::POINTER,
        ..Default::default()
    })
}

fn planes(request: Request) -> io::Result<(Picture, Vec<OwnedFd>)> {
    let (picture, descriptors) = read::<Picture>(request)?;
    check(picture.status)?;
    if picture.status == OK && !picture.is_complete(descriptors.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((picture, descriptors))
}

/// The keyboard and the pointer device exist as long as somebody holds one of these. Without one, the
/// functions below fail.
#[derive(Debug)]
pub struct Input(());

impl Input {
    pub fn new() -> io::Result<Self> {
        typing(|link| {
            if link.controls == 0 {
                link.down = [0; 4];
                link.tell(true)?;
                if let Err(err) = link.input(ask::INPUT, 1, 0) {
                    link.tell(false)?;
                    return Err(err);
                }
            }
            link.controls += 1;
            Ok(Self(()))
        })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        // If this fails, the devices still end when another session is displayed, and with this process.
        let _ = typing(|link| {
            link.controls -= 1;
            if link.controls == 0 {
                link.tell(false)?;
                link.input(ask::INPUT, 0, 0)?;
            }
            Ok(())
        });
    }
}

/// An evdev code, of the keyboard or of a button. Returns the lit lamps: 1 Num Lock, 2 Caps Lock,
/// 4 Scroll Lock.
pub fn key(code: u32, down: bool) -> io::Result<u32> {
    typing(|link| {
        let lamps = link.input(ask::KEY, code, down.into())?;
        if let Some(part) = link.down.get_mut(code as usize / 64) {
            let bit = 1 << (code % 64);
            *part = if down { *part | bit } else { *part & !bit };
        }
        Ok(lamps)
    })
}

/// Whether we hold this key down.
pub fn is_down(code: u32) -> bool {
    let down = typing(|link| {
        Ok(link
            .down
            .get(code as usize / 64)
            .map_or(false, |part| part & 1 << (code % 64) != 0))
    });
    down.unwrap_or(false)
}

pub fn lamps() -> io::Result<u32> {
    // Creating what is there already changes nothing.
    typing(|link| {
        if link.controls > 0 {
            link.input(ask::INPUT, 1, 0)
        } else {
            Ok(0)
        }
    })
}

static LAYOUT: Mutex<Vec<Area>> = Mutex::new(Vec::new());

/// Where the monitors are, for `move_to`.
pub fn set_layout(areas: Vec<Area>) {
    *locked(&LAYOUT) = areas;
}

static LAST_MOVE: Mutex<Option<((i32, i32), Instant)>> = Mutex::new(None);

/// Where `move_to` has put the pointer last, and when, if nothing of ours has moved it since.
pub fn last_move() -> Option<((i32, i32), Instant)> {
    *locked(&LAST_MOVE)
}

/// In pixels of our desktop.
pub fn move_to(x: i32, y: i32) -> io::Result<()> {
    let (across, down) = pointer_position(&locked(&LAYOUT), x, y).ok_or(io::ErrorKind::NotFound)?;
    typing(|link| link.input(ask::MOVE_TO, across, down))?;
    *locked(&LAST_MOVE) = Some(((x, y), Instant::now()));
    Ok(())
}

pub fn move_by(x: i32, y: i32) -> io::Result<()> {
    *locked(&LAST_MOVE) = None;
    typing(|link| link.input(ask::MOVE_BY, x as u32, y as u32)).map(drop)
}

/// 120 is one notch.
pub fn wheel(right: i32, up: i32) -> io::Result<()> {
    typing(|link| link.input(ask::WHEEL, right as u32, up as u32)).map(drop)
}
