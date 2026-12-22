//! What the server process of a Wayland desktop asks of `rustdesk-screen`, and what it gets.
//!
//! The two share an unnamed socket that keeps the borders of messages. Each request has the same
//! size and gets one answer at once, in the same order. Buffers come along as descriptors.

#[cfg(target_os = "linux")]
pub mod client;
#[cfg(target_os = "linux")]
pub mod convert;
pub mod layout;
#[cfg(target_os = "linux")]
pub mod read;
#[cfg(target_os = "linux")]
pub mod wire;

pub const MAX_DISPLAYS: usize = 16;
pub const MAX_PLANES: usize = 8;
/// Of one buffer: colour, or colour and compression data.
pub const MAX_PARTS: usize = 4;
pub const MAX_DESCRIPTORS: usize = MAX_PLANES * MAX_PARTS;

/// `code` of a request.
pub mod ask {
    /// Answer: `Displays`.
    pub const DISPLAYS: u32 = 1;
    /// `a`: the display, `mark`: of the last picture, or 0. Answer: `Picture`.
    pub const PICTURE: u32 = 2;
    /// Answer: `Picture` with the pointer, on whichever display it is.
    pub const POINTER: u32 = 3;
    /// `a`: 1 creates the keyboard and the pointer device, 0 removes them. Answer to this and to
    /// all that follow: `Done`.
    pub const INPUT: u32 = 4;
    /// `a`: evdev code, `b`: 1 down, 0 up.
    pub const KEY: u32 = 5;
    /// `a`, `b`: 0 to 65535 over the whole desktop.
    pub const MOVE_TO: u32 = 6;
    /// `a`, `b`: signed.
    pub const MOVE_BY: u32 = 7;
    /// `a`, `b`: signed, right and up, 120 is one notch.
    pub const WHEEL: u32 = 8;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    pub code: u32,
    pub a: u32,
    pub b: u32,
    /// Comes back with the answer.
    pub serial: u32,
    pub mark: u64,
}

/// `status` of an answer. Everything above `REFUSED` is an error number of the kernel.
pub const OK: i32 = 0;
/// The picture has the mark of the request.
pub const SAME: i32 = -1;
/// Another session is displayed. The input devices are gone.
pub const NOT_SHOWN: i32 = -2;
/// The monitor is dark, or there is no pointer.
pub const DARK: i32 = -3;
/// The request makes no sense.
pub const REFUSED: i32 = -4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Done {
    pub status: i32,
    pub serial: u32,
    /// Lit lamps of the keyboard: 1 Num Lock, 2 Caps Lock, 4 Scroll Lock.
    pub lamps: u32,
    pub zero: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Display {
    /// The number of the card in the upper byte, the connector below.
    pub id: u32,
    /// `DRM_MODE_CONNECTOR_*` and the number behind it: together the name, such as DP-1.
    pub connector: u32,
    pub connector_number: u32,
    /// All zero while the monitor is dark.
    pub width: u32,
    pub height: u32,
    /// In thousandths of a hertz.
    pub refresh: u32,
    pub driver: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Displays {
    pub status: i32,
    pub serial: u32,
    pub count: u32,
    pub zero: u32,
    pub list: [Display; MAX_DISPLAYS],
}

/// One layer of a picture.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plane {
    /// The part of the monitor that it covers.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The part of the buffer that is shown: x, y, width, height, in 1/65536 pixels.
    pub source: [u32; 4],
    /// `DRM_MODE_ROTATE_*` and `DRM_MODE_REFLECT_*`.
    pub rotation: u32,
    /// 65535 is opaque.
    pub alpha: u32,
    /// `hotspot` is known. It is on virtual machines only.
    pub has_hotspot: u32,
    pub hotspot: [i32; 2],
    pub buffer_width: u32,
    pub buffer_height: u32,
    /// `DRM_FORMAT_*`.
    pub format: u32,
    /// `modifier` is known. If not, the driver finds the layout of the buffer by itself.
    pub has_modifier: u32,
    pub parts: u32,
    pub modifier: u64,
    pub pitch: [u32; MAX_PARTS],
    pub offset: [u32; MAX_PARTS],
    /// Which of the descriptors that came along.
    pub descriptor: [u32; MAX_PARTS],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Picture {
    pub status: i32,
    pub serial: u32,
    pub display: u32,
    pub width: u32,
    pub height: u32,
    pub descriptors: u32,
    /// Changes with the picture, never 0.
    pub mark: u64,
    /// To the converter: the last descriptor is the memory for this picture and those that follow.
    pub new_memory: u32,
    /// From the lowest layer to the highest.
    pub count: u32,
    pub planes: [Plane; MAX_PLANES],
}

/// The answer of the converter to a `Picture`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Converted {
    pub status: i32,
    pub serial: u32,
    /// Why it failed.
    pub length: u32,
    pub zero: u32,
    pub text: [u8; 224],
}

impl Default for Converted {
    fn default() -> Self {
        Self {
            status: OK,
            serial: 0,
            length: 0,
            zero: 0,
            text: [0; 224],
        }
    }
}

/// # Safety
/// Only structures of plain numbers without gaps between them, so every pattern of bits is valid.
pub unsafe trait Message: Copy + Default {
    fn bytes(&self) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts((self as *const Self).cast(), std::mem::size_of::<Self>())
        }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut((self as *mut Self).cast(), std::mem::size_of::<Self>())
        }
    }
}

/// The answers begin in the same way.
pub trait Answer: Message {
    fn status(&self) -> i32;
    fn serial(&self) -> u32;
    fn set_serial(&mut self, serial: u32);
}

macro_rules! answers {
    ($($name:ident),*) => {$(
        unsafe impl Message for $name {}
        impl Answer for $name {
            fn status(&self) -> i32 {
                self.status
            }
            fn serial(&self) -> u32 {
                self.serial
            }
            fn set_serial(&mut self, serial: u32) {
                self.serial = serial;
            }
        }
    )*};
}

unsafe impl Message for Request {}
unsafe impl Message for Converted {}
answers!(Done, Displays, Picture);

// A gap between fields would send bytes of the program's memory along.
const _: () = {
    assert!(std::mem::size_of::<Request>() == 24);
    assert!(std::mem::size_of::<Converted>() == 240);
    assert!(std::mem::size_of::<Done>() == 16);
    assert!(std::mem::size_of::<Display>() == 40);
    assert!(std::mem::size_of::<Displays>() == 16 + 40 * MAX_DISPLAYS);
    assert!(std::mem::size_of::<Plane>() == 18 * 4 + 8 + 12 * 4);
    assert!(std::mem::size_of::<Picture>() == 40 + 128 * MAX_PLANES);
};

impl Picture {
    /// Every descriptor that a plane names is there.
    pub fn is_complete(&self, descriptors: usize) -> bool {
        let known = |plane: &Plane| {
            let parts = plane.parts as usize;
            (1..=MAX_PARTS).contains(&parts)
                && plane.descriptor[..parts]
                    .iter()
                    .all(|&index| (index as usize) < descriptors)
        };
        self.planes
            .get(..self.count as usize)
            .map_or(false, |planes| planes.iter().all(known))
    }
}

/// The names of the kernel, without the letter that some compositors leave out: HDMI-A-1, HDMI-1.
pub fn connector_name(kind: u32, number: u32) -> String {
    const NAMES: [&str; 21] = [
        "Unknown", "VGA", "DVI-I", "DVI-D", "DVI-A", "Composite", "SVIDEO", "LVDS", "Component", "DIN", "DP",
        "HDMI", "HDMI-B", "TV", "eDP", "Virtual", "DSI", "DPI", "Writeback", "SPI", "USB",
    ];
    format!("{}-{number}", NAMES.get(kind as usize).unwrap_or(&"Unknown"))
}
