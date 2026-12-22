//! The side of the server process.

pub use crate::layout::Area;
use crate::{
    ask, layout::pointer_position, Answer, Displays, Done, Message, Picture, Request,
    MAX_DESCRIPTORS, MAX_DISPLAYS, MAX_PARTS, MAX_PLANES, NOT_SHOWN, OK, REFUSED,
};
use std::{
    io,
    os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
    sync::{Mutex, MutexGuard},
    time::Duration,
};

/// The kernel answers in microseconds. A driver that hangs must not hang the sessions.
const LIMIT: Duration = Duration::from_secs(2);

struct Link {
    socket: OwnedFd,
    serial: u32,
}

struct Typing {
    link: Link,
    /// How many hold an `Input`.
    controls: usize,
    /// The keys that are down, by their code.
    down: [u64; 4],
}

static PICTURES: Mutex<Option<Link>> = Mutex::new(None);
static TYPING: Mutex<Option<Typing>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The service has handed these sockets over. At their other ends are the two processes of
/// `rustdesk-screen`.
pub fn connect(picture: OwnedFd, input: OwnedFd) -> io::Result<()> {
    let typing = Typing {
        link: Link::new(input)?,
        controls: 0,
        down: [0; 4],
    };
    *locked(&TYPING) = Some(typing);
    *locked(&PICTURES) = Some(Link::new(picture)?);
    Ok(())
}

/// The desktop is one of Wayland, and is shown and controlled through the kernel.
pub fn is_connected() -> bool {
    locked(&PICTURES).is_some()
}

impl Link {
    fn new(socket: OwnedFd) -> io::Result<Self> {
        let limit = libc::timeval {
            tv_sec: LIMIT.as_secs() as _,
            tv_usec: 0,
        };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            let size = std::mem::size_of_val(&limit) as libc::socklen_t;
            let address = (&limit as *const libc::timeval).cast();
            if unsafe {
                libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, option, address, size)
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self { socket, serial: 0 })
    }

    fn exchange<T: Answer>(&mut self, mut request: Request) -> io::Result<(T, Vec<OwnedFd>)> {
        self.serial = self.serial.wrapping_add(1);
        request.serial = self.serial;
        let bytes = request.bytes();
        let sent = unsafe {
            libc::send(
                self.socket.as_raw_fd(),
                bytes.as_ptr().cast(),
                bytes.len(),
                libc::MSG_NOSIGNAL,
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        loop {
            let (answer, descriptors) = self.receive::<T>()?;
            // One that came too late for an earlier request.
            if answer.serial() == request.serial {
                return Ok((answer, descriptors));
            }
        }
    }

    fn receive<T: Answer>(&mut self) -> io::Result<(T, Vec<OwnedFd>)> {
        let mut answer = T::default();
        let bytes = answer.bytes_mut();
        let mut part = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        // Aligned for `cmsghdr`, with room for its head.
        let mut control = [0u64; (MAX_DESCRIPTORS * 4 + 32) / 8];
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        (message.msg_iov, message.msg_iovlen) = (&mut part, 1);
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = std::mem::size_of_val(&control) as _;
        let length = unsafe {
            libc::recvmsg(
                self.socket.as_raw_fd(),
                &mut message,
                libc::MSG_CMSG_CLOEXEC,
            )
        };
        let result = if length < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(length as usize)
        };
        let mut descriptors = Vec::new();
        // SAFETY: the kernel has written the heads, and the macros stay inside of `control`.
        unsafe {
            let mut head = if result.is_ok() {
                libc::CMSG_FIRSTHDR(&message)
            } else {
                std::ptr::null_mut()
            };
            while let Some(cmsg) = head.as_ref() {
                if (cmsg.cmsg_level, cmsg.cmsg_type) == (libc::SOL_SOCKET, libc::SCM_RIGHTS) {
                    let data = libc::CMSG_DATA(cmsg).cast::<libc::c_int>();
                    let bytes = cmsg.cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    for index in 0..bytes / std::mem::size_of::<libc::c_int>() {
                        descriptors.push(OwnedFd::from_raw_fd(data.add(index).read_unaligned()));
                    }
                }
                head = libc::CMSG_NXTHDR(&message, head);
            }
        }
        match result? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            length if length == std::mem::size_of::<T>() => Ok((answer, descriptors)),
            // The rest of a longer answer to an earlier request is gone with this call.
            _ => Ok((T::default(), Vec::new())),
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
        check(answer.status)?;
        Ok(answer.lamps)
    }
}

fn check(status: i32) -> io::Result<()> {
    Err(match status {
        NOT_SHOWN => io::Error::new(io::ErrorKind::Other, "another session is on the screen"),
        REFUSED => io::ErrorKind::InvalidInput.into(),
        status if status > 0 => io::Error::from_raw_os_error(status),
        _ => return Ok(()),
    })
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

pub fn displays() -> io::Result<Vec<crate::Display>> {
    let answer: Displays = read(Request {
        code: ask::DISPLAYS,
        ..Default::default()
    })?
    .0;
    check(answer.status)?;
    Ok(answer.list[..(answer.count as usize).min(MAX_DISPLAYS)].to_vec())
}

/// Its status can be `SAME` or `DARK`. Every descriptor that a plane names is there.
pub fn picture(display: u32, mark: u64) -> io::Result<(Picture, Vec<OwnedFd>)> {
    planes(Request {
        code: ask::PICTURE,
        a: display,
        mark,
        ..Default::default()
    })
}

/// The pointer as the only plane. The status is `DARK` if there is none.
pub fn pointer() -> io::Result<(Picture, Vec<OwnedFd>)> {
    planes(Request {
        code: ask::POINTER,
        ..Default::default()
    })
}

fn planes(request: Request) -> io::Result<(Picture, Vec<OwnedFd>)> {
    let (picture, descriptors) = read::<Picture>(request)?;
    check(picture.status)?;
    let complete = picture.count as usize <= MAX_PLANES
        && picture.planes[..picture.count as usize]
            .iter()
            .all(|plane| {
                (1..=MAX_PARTS).contains(&(plane.parts as usize))
                    && plane.descriptor[..plane.parts as usize]
                        .iter()
                        .all(|&index| (index as usize) < descriptors.len())
            });
    if picture.status == OK && !complete {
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
                link.input(ask::INPUT, 1, 0)?;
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

pub fn origin(display: u32) -> Option<(i32, i32)> {
    locked(&LAYOUT)
        .iter()
        .find(|area| area.id == display)
        .map(|area| area.origin)
}

/// In pixels of our desktop.
pub fn move_to(x: i32, y: i32) -> io::Result<()> {
    let (x, y) = pointer_position(&locked(&LAYOUT), x, y).ok_or(io::ErrorKind::NotFound)?;
    typing(|link| link.input(ask::MOVE_TO, x, y)).map(drop)
}

pub fn move_by(x: i32, y: i32) -> io::Result<()> {
    typing(|link| link.input(ask::MOVE_BY, x as u32, y as u32)).map(drop)
}

/// 120 is one notch.
pub fn wheel(right: i32, up: i32) -> io::Result<()> {
    typing(|link| link.input(ask::WHEEL, right as u32, up as u32)).map(drop)
}
