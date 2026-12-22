//! A keyboard and a pointer that the kernel gives to the desktop on display, like those on the desk.

use crate::kernel as k;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read as _, Write as _},
    os::{
        fd::{AsFd as _, BorrowedFd},
        unix::fs::OpenOptionsExt as _,
    },
};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const EV_LED: u16 = 17;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const REL_HWHEEL_HI_RES: u16 = 12;
const NOTCH: i32 = 120;
const LAST_KEY: u32 = 248;
/// With Alt on the same keyboard, this key gives orders to the kernel itself. On the wheel it is only
/// the Print Screen key.
const KEY_SYSRQ: u32 = 99;
/// The kernel and logind act on these by themselves, also at the login screen: power, sleep, and the
/// switches for Bluetooth, Wi-Fi and mobile networks. Nobody would be there to switch the computer or
/// its network on again.
const CUTS_OFF: [u32; 8] = [116, 142, 205, 237, 238, 239, 246, 247];
const MAIN_BUTTONS: std::ops::RangeInclusive<u32> = 0x110..=0x112;
const SIDE_BUTTONS: std::ops::RangeInclusive<u32> = 0x113..=0x117;
pub const POSITIONS: u32 = 65536;

/// One open file is one device. It can be made and removed again and again.
struct Device {
    file: File,
    exists: bool,
}

impl Device {
    fn open() -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")?;
        Ok(Self {
            file,
            exists: false,
        })
    }

    fn create(
        &mut self,
        name: &str,
        abilities: &[(u32, Vec<u32>)],
        axes: &[u16],
    ) -> io::Result<()> {
        if self.exists {
            return Ok(());
        }
        let fd: BorrowedFd = self.file.as_fd();
        for (request, values) in abilities {
            for &value in values {
                k::set(fd, *request, value)?;
            }
        }
        for &code in axes {
            k::exchange(
                fd,
                k::UI_AXIS,
                &mut k::Axis {
                    code,
                    max: POSITIONS as i32 - 1,
                    ..Default::default()
                },
            )?;
        }
        // 6 is BUS_VIRTUAL.
        let mut setup = k::Setup {
            bus: 6,
            version: 1,
            ..Default::default()
        };
        setup.name[..name.len()].copy_from_slice(name.as_bytes());
        k::exchange(fd, k::UI_SETUP, &mut setup)?;
        k::set(fd, k::UI_CREATE, 0)?;
        self.exists = true;
        Ok(())
    }

    fn remove(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.exists) {
            k::set(self.file.as_fd(), k::UI_DESTROY, 0)?;
        }
        Ok(())
    }

    fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
        if !self.exists {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        let end = [(EV_SYN, 0, 0)];
        for &(kind, code, value) in events.iter().chain(&end) {
            let event = k::Event {
                kind,
                code,
                value,
                ..Default::default()
            };
            let bytes: [u8; std::mem::size_of::<k::Event>()] =
                unsafe { std::mem::transmute(event) };
            self.file.write_all(&bytes)?;
        }
        Ok(())
    }
}

pub struct Input {
    keyboard: Device,
    /// A device with these two axes is a joystick, which every account may read, unless it has exactly
    /// the three main buttons and nothing else.
    pointer: Device,
    /// Everything that a mouse has besides.
    wheel: Device,
    lamps: u32,
    /// Parts of a notch that programs without fine scrolling have not seen yet.
    rest: [i32; 2],
}

impl Input {
    pub fn open() -> io::Result<Self> {
        Ok(Self {
            keyboard: Device::open()?,
            pointer: Device::open()?,
            wheel: Device::open()?,
            lamps: 0,
            rest: [0; 2],
        })
    }

    pub fn create(&mut self) -> io::Result<()> {
        let codes = |codes: &[u16]| codes.iter().map(|&code| code.into()).collect::<Vec<u32>>();
        let is_ours = |code: &u32| *code != KEY_SYSRQ && !CUTS_OFF.contains(code);
        self.keyboard.create(
            "RustDesk keyboard",
            &[
                (k::UI_SET_EVENT, codes(&[EV_KEY, EV_LED])),
                (k::UI_SET_KEY, (1..=LAST_KEY).filter(is_ours).collect()),
                (k::UI_SET_LED, vec![0, 1, 2]),
            ],
            &[],
        )?;
        self.pointer.create(
            "RustDesk pointer",
            &[
                (k::UI_SET_EVENT, codes(&[EV_KEY, EV_ABS])),
                (k::UI_SET_KEY, MAIN_BUTTONS.collect()),
                (k::UI_SET_ABS, vec![0, 1]),
            ],
            &[0, 1],
        )?;
        // One without a left button is no mouse for the desktop.
        let buttons = MAIN_BUTTONS
            .chain(SIDE_BUTTONS)
            .chain([KEY_SYSRQ])
            .collect();
        let axes = [
            REL_X,
            REL_Y,
            REL_HWHEEL,
            REL_WHEEL,
            REL_WHEEL_HI_RES,
            REL_HWHEEL_HI_RES,
        ];
        self.wheel.create(
            "RustDesk wheel",
            &[
                (k::UI_SET_EVENT, codes(&[EV_KEY, EV_REL])),
                (k::UI_SET_KEY, buttons),
                (k::UI_SET_REL, codes(&axes)),
            ],
            &[],
        )
    }

    pub fn exists(&self) -> bool {
        self.keyboard.exists || self.pointer.exists || self.wheel.exists
    }

    /// The kernel releases all keys that are down.
    pub fn remove(&mut self) -> io::Result<()> {
        (self.lamps, self.rest) = (0, [0; 2]);
        let removed = [
            self.keyboard.remove(),
            self.pointer.remove(),
            self.wheel.remove(),
        ];
        removed.into_iter().collect()
    }

    pub fn key(&mut self, code: u32, down: bool) -> io::Result<()> {
        let device = match code {
            // The viewer has its own command to restart the computer.
            code if CUTS_OFF.contains(&code) => return Ok(()),
            KEY_SYSRQ => &mut self.wheel,
            1..=LAST_KEY => &mut self.keyboard,
            code if MAIN_BUTTONS.contains(&code) => &mut self.pointer,
            code if SIDE_BUTTONS.contains(&code) => &mut self.wheel,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        device.send(&[(EV_KEY, code as u16, down.into())])
    }

    pub fn move_to(&mut self, x: u32, y: u32) -> io::Result<()> {
        if x.max(y) >= POSITIONS {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.pointer
            .send(&[(EV_ABS, 0, x as i32), (EV_ABS, 1, y as i32)])
    }

    pub fn move_by(&mut self, x: i32, y: i32) -> io::Result<()> {
        const FAR: i32 = 32767;
        self.wheel.send(&[
            (EV_REL, REL_X, x.clamp(-FAR, FAR)),
            (EV_REL, REL_Y, y.clamp(-FAR, FAR)),
        ])
    }

    pub fn wheel(&mut self, right: i32, up: i32) -> io::Result<()> {
        const LIMIT: i32 = 1000 * NOTCH;
        let mut events = Vec::with_capacity(4);
        for (index, turned, fine, whole) in [
            (0, right, REL_HWHEEL_HI_RES, REL_HWHEEL),
            (1, up, REL_WHEEL_HI_RES, REL_WHEEL),
        ] {
            if turned == 0 {
                continue;
            }
            let turned = turned.clamp(-LIMIT, LIMIT);
            let sum = self.rest[index] + turned;
            self.rest[index] = sum % NOTCH;
            events.push((EV_REL, fine, turned));
            if sum / NOTCH != 0 {
                events.push((EV_REL, whole, sum / NOTCH));
            }
        }
        self.wheel.send(&events)
    }

    /// The desktop switches the lamps of every keyboard, and so tells the state of the lock keys.
    pub fn lamps(&mut self) -> u32 {
        let mut bytes = [0u8; std::mem::size_of::<k::Event>()];
        while self.keyboard.exists
            && matches!(self.keyboard.file.read(&mut bytes), Ok(n) if n == bytes.len())
        {
            let event: k::Event = unsafe { std::mem::transmute(bytes) };
            if event.kind == EV_LED && event.code < 3 {
                let bit = 1 << event.code;
                self.lamps = if event.value != 0 {
                    self.lamps | bit
                } else {
                    self.lamps & !bit
                };
            }
        }
        self.lamps
    }
}
