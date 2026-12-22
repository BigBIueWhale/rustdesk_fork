//! The few structures and calls of the kernel (`drm_mode.h`, `drm.h`, `uinput.h`) that are used.

use std::{
    io,
    mem::size_of,
    os::fd::{AsRawFd as _, BorrowedFd},
};

const fn number(direction: u32, group: u8, nr: u32, size: usize) -> u32 {
    direction << 30 | (size as u32) << 16 | (group as u32) << 8 | nr
}

macro_rules! structure {
    ($name:ident { $($field:ident: $kind:ty),* $(,)? }) => {
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct $name { $(pub $field: $kind),* }
        impl Default for $name {
            fn default() -> Self {
                // SAFETY: plain numbers.
                unsafe { std::mem::zeroed() }
            }
        }
    };
}

structure!(Version {
    major: i32,
    minor: i32,
    patch: i32,
    name_len: u64,
    name: u64,
    date_len: u64,
    date: u64,
    text_len: u64,
    text: u64
});
structure!(Capability {
    capability: u64,
    value: u64
});
structure!(GemClose {
    handle: u32,
    zero: u32
});
structure!(Prime {
    handle: u32,
    flags: u32,
    fd: i32
});
structure!(Resources {
    fbs: u64,
    crtcs: u64,
    connectors: u64,
    encoders: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
});
structure!(Mode {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
});
structure!(Crtc {
    connectors: u64,
    count_connectors: u32,
    id: u32,
    fb: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: Mode,
});
structure!(Encoder {
    id: u32,
    kind: u32,
    crtc: u32,
    possible_crtcs: u32,
    possible_clones: u32
});
structure!(Connector {
    encoders: u64,
    modes: u64,
    props: u64,
    values: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder: u32,
    id: u32,
    kind: u32,
    number: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    zero: u32,
});
structure!(PlaneResources {
    planes: u64,
    count: u32
});
structure!(PlaneState {
    id: u32,
    crtc: u32,
    fb: u32,
    possible_crtcs: u32,
    gamma_size: u32,
    count_formats: u32,
    formats: u64,
});
structure!(Buffer {
    id: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifiers: [u64; 4],
});
structure!(Properties {
    ids: u64,
    values: u64,
    count: u32,
    object: u32,
    kind: u32
});
structure!(Property {
    values: u64,
    enums: u64,
    id: u32,
    flags: u32,
    name: [u8; 32],
    count_values: u32,
    count_enums: u32
});
structure!(Setup {
    bus: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    effects: u32
});
structure!(Axis {
    code: u16,
    zero: u16,
    value: i32,
    min: i32,
    max: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32
});
structure!(Event {
    seconds: u64,
    micros: u64,
    kind: u16,
    code: u16,
    value: i32
});

const W: u32 = 1;
const WR: u32 = 3;
pub const VERSION: u32 = number(WR, b'd', 0x00, size_of::<Version>());
pub const GEM_CLOSE: u32 = number(W, b'd', 0x09, size_of::<GemClose>());
pub const SET_CLIENT_CAP: u32 = number(W, b'd', 0x0d, size_of::<Capability>());
pub const DROP_MASTER: u32 = number(0, b'd', 0x1f, 0);
pub const PRIME_HANDLE_TO_FD: u32 = number(WR, b'd', 0x2d, size_of::<Prime>());
pub const GET_RESOURCES: u32 = number(WR, b'd', 0xa0, size_of::<Resources>());
pub const GET_CRTC: u32 = number(WR, b'd', 0xa1, size_of::<Crtc>());
pub const GET_ENCODER: u32 = number(WR, b'd', 0xa6, size_of::<Encoder>());
pub const GET_CONNECTOR: u32 = number(WR, b'd', 0xa7, size_of::<Connector>());
pub const GET_PROPERTY: u32 = number(WR, b'd', 0xaa, size_of::<Property>());
pub const GET_PLANE_RESOURCES: u32 = number(WR, b'd', 0xb5, size_of::<PlaneResources>());
pub const GET_PLANE: u32 = number(WR, b'd', 0xb6, size_of::<PlaneState>());
pub const GET_PROPERTIES: u32 = number(WR, b'd', 0xb9, size_of::<Properties>());
pub const GET_BUFFER: u32 = number(WR, b'd', 0xce, size_of::<Buffer>());
pub const UI_CREATE: u32 = number(0, b'U', 1, 0);
pub const UI_DESTROY: u32 = number(0, b'U', 2, 0);
pub const UI_SETUP: u32 = number(W, b'U', 3, size_of::<Setup>());
pub const UI_AXIS: u32 = number(W, b'U', 4, size_of::<Axis>());
pub const UI_SET_EVENT: u32 = number(W, b'U', 100, 4);
pub const UI_SET_KEY: u32 = number(W, b'U', 101, 4);
pub const UI_SET_REL: u32 = number(W, b'U', 102, 4);
pub const UI_SET_ABS: u32 = number(W, b'U', 103, 4);
pub const UI_SET_LED: u32 = number(W, b'U', 105, 4);

/// From `vt.h`.
pub const VT_ACTIVATE: u32 = 0x5606;

/// What each of the two processes may ask of the kernel's devices.
pub const OF_CARDS: [u32; 14] = [
    VERSION,
    GEM_CLOSE,
    SET_CLIENT_CAP,
    DROP_MASTER,
    PRIME_HANDLE_TO_FD,
    GET_RESOURCES,
    GET_CRTC,
    GET_ENCODER,
    GET_CONNECTOR,
    GET_PROPERTY,
    GET_PLANE_RESOURCES,
    GET_PLANE,
    GET_PROPERTIES,
    GET_BUFFER,
];
pub const OF_INPUT: [u32; 10] = [
    VT_ACTIVATE,
    UI_CREATE,
    UI_DESTROY,
    UI_SETUP,
    UI_AXIS,
    UI_SET_EVENT,
    UI_SET_KEY,
    UI_SET_REL,
    UI_SET_ABS,
    UI_SET_LED,
];

fn done(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The kernel fills in `argument`. A call that a signal has interrupted is made again.
pub fn exchange<T>(fd: BorrowedFd, request: u32, argument: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: `request` contains the size of `T`, except in the calls without an argument.
        // The addresses inside of `T` belong to vectors of the caller.
        let result = done(unsafe { libc::ioctl(fd.as_raw_fd(), request as _, argument as *mut T) });
        match result {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

pub fn set(fd: BorrowedFd, request: u32, value: u32) -> io::Result<()> {
    // SAFETY: these calls take a number and no address.
    done(unsafe { libc::ioctl(fd.as_raw_fd(), request as _, value as libc::c_ulong) })
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_are_those_of_the_kernel_headers() {
        use super::*;
        // From <drm/drm.h> and <linux/uinput.h> on x86-64.
        assert_eq!(
            [&OF_CARDS[..], &OF_INPUT[..]].concat(),
            [
                0xc0406400, 0x40086409, 0x4010640d, 0x641f, 0xc00c642d, 0xc04064a0, 0xc06864a1,
                0xc01464a6, 0xc05064a7, 0xc04064aa, 0xc01064b5, 0xc02064b6, 0xc02064b9, 0xc06864ce,
                0x5606, 0x5501, 0x5502, 0x405c5503, 0x401c5504, 0x40045564, 0x40045565, 0x40045566,
                0x40045567, 0x40045569,
            ]
        );
    }
}
