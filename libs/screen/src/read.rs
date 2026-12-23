//! From the buffers on display to one picture.

use crate::{convert::Converter, Picture, Plane};
use std::{
    io,
    os::fd::{AsRawFd as _, OwnedFd},
};

const fn format(name: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*name)
}
const XRGB: u32 = format(b"XR24");
const ARGB: u32 = format(b"AR24");
const XBGR: u32 = format(b"XB24");
const ABGR: u32 = format(b"AB24");
const LINEAR: u64 = 0;
const ROTATE_0: u32 = 1;
const OPAQUE: u32 = 0xffff;

/// A buffer in the memory of this process, while it is read.
struct Mapped<'a> {
    buffer: &'a OwnedFd,
    address: *mut libc::c_void,
    length: usize,
}

/// `struct dma_buf_sync` and its call: the kernel waits for the graphics card and brings its writes
/// into view.
const DMA_BUF_SYNC: libc::c_ulong = 0x4008_6200;
const SYNC_READ: u64 = 1;
const SYNC_END: u64 = 4;

impl<'a> Mapped<'a> {
    fn new(buffer: &'a OwnedFd, length: usize) -> io::Result<Self> {
        // The size comes from the kernel, and is compared with the real one: memory behind the end
        // of a buffer ends the process when it is touched.
        let size = unsafe { libc::lseek(buffer.as_raw_fd(), 0, libc::SEEK_END) };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        if length == 0 || length as u64 > size as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the buffer is too small",
            ));
        }
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ,
                libc::MAP_SHARED,
                buffer.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let mapped = Self {
            buffer,
            address,
            length,
        };
        mapped.sync(SYNC_READ)?;
        Ok(mapped)
    }

    fn sync(&self, flags: u64) -> io::Result<()> {
        loop {
            if unsafe { libc::ioctl(self.buffer.as_raw_fd(), DMA_BUF_SYNC as _, &flags) } == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if !matches!(err.raw_os_error(), Some(libc::EINTR | libc::EAGAIN)) {
                return Err(err);
            }
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: mapped with this length. The compositor can write at the same time, which gives a
        // torn picture, and `Capturer::read` notices that.
        unsafe { std::slice::from_raw_parts(self.address.cast(), self.length) }
    }
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        // The end of a read has nothing to write back.
        let _ = self.sync(SYNC_READ | SYNC_END);
        unsafe { libc::munmap(self.address, self.length) };
    }
}

fn unsupported(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, what)
}

/// The rows of a plane that is shown as it is, one pixel for one pixel.
struct Rows<'a> {
    mapped: Mapped<'a>,
    start: usize,
    pitch: usize,
    width: usize,
    height: usize,
    /// Red and blue have changed places.
    red_first: bool,
}

impl<'a> Rows<'a> {
    fn new(plane: &Plane, buffers: &'a [OwnedFd]) -> io::Result<Self> {
        if plane.has_modifier != 0 && plane.modifier != LINEAR {
            return Err(unsupported("this layout needs the graphics card"));
        }
        let red_first = match plane.format {
            XRGB | ARGB => false,
            XBGR | ABGR => true,
            _ => return Err(unsupported("this format needs the graphics card")),
        };
        let [x, y, width, height] = plane.source.map(|value| (value >> 16) as usize);
        if (width, height) != (plane.width as usize, plane.height as usize)
            || plane.rotation != ROTATE_0
        {
            return Err(unsupported(
                "a turned or scaled picture needs the graphics card",
            ));
        }
        let (pitch, offset) = (plane.pitch[0] as usize, plane.offset[0] as usize);
        let fits = x + width <= plane.buffer_width as usize
            && y + height <= plane.buffer_height as usize
            && (x + width) * 4 <= pitch
            && height > 0;
        if !fits {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let start = offset + y * pitch + x * 4;
        let buffer = &buffers[plane.descriptor[0] as usize];
        let mapped = Mapped::new(buffer, start + (height - 1) * pitch + width * 4)?;
        Ok(Self {
            mapped,
            start,
            pitch,
            width,
            height,
            red_first,
        })
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.mapped.bytes()[self.start + y * self.pitch..][..self.width * 4]
    }
}

fn swap_red_and_blue(row: &mut [u8]) {
    row.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
}

/// Whether the buffers of this card lie in ordinary memory, row by row, although nobody says so.
/// These are the cards of virtual machines, and simple ones that only show pictures.
fn has_plain_buffers(card: u32, driver: &str) -> bool {
    const PLAIN: [&str; 16] = [
        "ast",
        "bochs-drm",
        "cirrus",
        "efidrm",
        "evdi",
        "gud",
        "hyperv_drm",
        "mgag200",
        "ofdrm",
        "qxl",
        "simpledrm",
        "udl",
        "vboxvideo",
        "vesadrm",
        "virtio_gpu",
        "vkms",
    ];
    PLAIN.contains(&driver) && !(driver == "virtio_gpu" && virtio_uses_host_card(card))
}

/// Then the pictures lie in the memory of the host.
fn virtio_uses_host_card(card: u32) -> bool {
    /// `DRM_IOCTL_VIRTGPU_GETPARAM` and `VIRTGPU_PARAM_3D_FEATURES`.
    const GET_PARAMETER: libc::c_ulong = 0xc010_6443;
    const HAS_3D: u64 = 1;
    let folder = format!("/sys/class/drm/card{card}/device/drm");
    let nodes = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names = nodes.filter_map(|node| node.file_name().into_string().ok());
    let Some(render) = names.find(|name| name.starts_with("renderD")) else {
        return false;
    };
    let Ok(file) = std::fs::File::open(format!("/dev/dri/{render}")) else {
        return false;
    };
    let mut value: libc::c_int = 0;
    let mut question = [HAS_3D, &mut value as *mut _ as u64];
    // SAFETY: the kernel writes one number to the address in `question`.
    unsafe {
        libc::ioctl(file.as_raw_fd(), GET_PARAMETER as _, question.as_mut_ptr()) == 0 && value != 0
    }
}

pub struct Reader {
    plain: bool,
    converter: Converter,
}

/// The program lies beside this one.
fn converter_program() -> std::path::PathBuf {
    let own = std::env::current_exe().unwrap_or_default();
    own.with_file_name("rustdesk-screen")
}

impl Reader {
    /// `display` is a number of `rustdesk-screen`.
    pub fn new(display: u32, driver: &str) -> Self {
        let card = display >> 24;
        Self { plain: has_plain_buffers(card, driver), converter: Converter::new(converter_program(), card) }
    }

    /// Blue, green, red, and an unused byte for each pixel. The graphics card does it best: for the
    /// processor, its memory is slow or in another order.
    pub fn picture(&mut self, picture: &Picture, buffers: &[OwnedFd], target: &mut [u8]) -> io::Result<()> {
        if self.plain && plain_picture(picture, buffers, target).is_ok() {
            return Ok(());
        }
        let Err(err) = self.converter.convert(picture, buffers, target) else {
            return Ok(());
        };
        let planes = &picture.planes[..picture.count as usize];
        if planes.iter().all(|plane| plane.has_modifier != 0 && plane.modifier == LINEAR)
            && plain_picture(picture, buffers, target).is_ok()
        {
            return Ok(());
        }
        Err(err)
    }
}

fn plain_picture(picture: &Picture, buffers: &[OwnedFd], target: &mut [u8]) -> io::Result<()> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let planes = &picture.planes[..picture.count as usize];
    let covers = |plane: &Plane| {
        (plane.x, plane.y, plane.width, plane.height) == (0, 0, picture.width, picture.height)
    };
    if !planes.first().map_or(false, covers) {
        target.fill(0);
    }
    for (index, plane) in planes.iter().enumerate() {
        if plane.alpha != OPAQUE || index > 0 && plane.format != XRGB && plane.format != XBGR {
            return Err(unsupported("a transparent layer needs the graphics card"));
        }
        let rows = Rows::new(plane, buffers)?;
        for y in 0..rows.height {
            let (left, top) = (i64::from(plane.x), i64::from(plane.y) + y as i64);
            // The part that is on the monitor.
            let skip = (-left).clamp(0, rows.width as i64) as usize;
            let at = left.clamp(0, width as i64) as usize;
            let length = (rows.width - skip).min(width - at);
            if !(0..height as i64).contains(&top) || length == 0 {
                continue;
            }
            let row = &mut target[(top as usize * width + at) * 4..][..length * 4];
            row.copy_from_slice(&rows.row(y)[skip * 4..][..length * 4]);
            if rows.red_first {
                swap_red_and_blue(row);
            }
        }
    }
    Ok(())
}

/// Red, green, blue and alpha for each pixel.
pub fn pointer(plane: &Plane, buffers: &[OwnedFd], target: &mut Vec<u8>) -> io::Result<()> {
    let rows = Rows::new(plane, buffers)?;
    target.clear();
    for y in 0..rows.height {
        target.extend_from_slice(rows.row(y));
    }
    if !rows.red_first {
        swap_red_and_blue(target);
    }
    plain_colors(target);
    Ok(())
}

/// Compositors and X servers keep the colours of a pointer multiplied with its alpha. The viewer expects that they are not.
pub fn plain_colors(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for color in &mut pixel[..3] {
                *color = ((u32::from(*color) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_colors_give_the_former_ones_when_multiplied_again() {
        for alpha in 0..=255 {
            for color in 0..=alpha {
                let mut pixel = [color, 0, alpha, alpha];
                super::plain_colors(&mut pixel);
                let again = |plain: u8| ((u32::from(plain) * u32::from(alpha) + 127) / 255) as u8;
                assert_eq!([again(pixel[0]), again(pixel[1]), again(pixel[2])], [color, 0, alpha]);
                assert_eq!(pixel[3], alpha);
            }
        }
    }
}
