//! The displays of a Wayland desktop. `rustdesk-screen` hands over the buffers that the kernel shows,
//! and here, with the rights of the user, they become a picture.

mod desktop;
mod read;
mod text;

pub use text::type_text;

use super::{x11::PixelBuffer, Frame, Pixfmt, TraitCapturer};
use rustdesk_screen::{
    client::{self, Area},
    DARK, NOT_SHOWN, OK, SAME,
};
use std::{
    collections::HashMap,
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

/// A picture of 16384 x 16384 is refused before memory is reserved for it.
const MAX_PIXELS: u64 = 1 << 28;

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    name: String,
    driver: String,
    area: Area,
    primary: bool,
}

/// What a monitor showed last. A dark one has no mode.
static SIZES: Mutex<Option<HashMap<u32, (u32, u32)>>> = Mutex::new(None);
static LAST: Mutex<Vec<Display>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The names of the kernel, without the letter that some compositors leave out: HDMI-A-1, HDMI-1.
fn connector_name(kind: u32, number: u32) -> String {
    const NAMES: [&str; 21] = [
        "Unknown", "VGA", "DVI-I", "DVI-D", "DVI-A", "Composite", "SVIDEO", "LVDS", "Component", "DIN", "DP",
        "HDMI", "HDMI-B", "TV", "eDP", "Virtual", "DSI", "DPI", "Writeback", "SPI", "USB",
    ];
    format!("{}-{number}", NAMES.get(kind as usize).unwrap_or(&"Unknown"))
}

impl Display {
    pub fn primary() -> io::Result<Display> {
        let all = Self::all()?;
        let primary = all.iter().position(|display| display.primary).unwrap_or(0);
        all.into_iter().nth(primary).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    pub fn all() -> io::Result<Vec<Display>> {
        let found = client::displays().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => io::Error::new(
                err.kind(),
                "the kernel shows no picture of this desktop. With an NVIDIA card, nvidia_drm.modeset=1 is needed",
            ),
            _ => err,
        })?;
        let Some(mut found) = found else {
            return Ok(Self::while_not_shown());
        };
        found.sort_by_key(|display| display.id);
        let mut sizes = locked(&SIZES);
        let sizes = sizes.get_or_insert_with(HashMap::new);
        for display in &mut found {
            if display.width != 0 {
                sizes.insert(display.id, (display.width, display.height));
            } else if let Some(&(width, height)) = sizes.get(&display.id) {
                (display.width, display.height) = (width, height);
            }
        }
        // One that has been dark since the start. The first movement lights it.
        found.retain(|display| display.width != 0);
        let displays = arrange(&found, &desktop::known());
        client::set_layout(displays.iter().map(|display| display.area).collect());
        *locked(&LAST) = displays.clone();
        Ok(displays)
    }

    /// A text console or another session is on the screen. A viewer sees black displays, and with a
    /// key it can bring this desktop back from a console.
    fn while_not_shown() -> Vec<Display> {
        let last = locked(&LAST).clone();
        if !last.is_empty() {
            return last;
        }
        let (width, height) = (1280, 720);
        let logical = [0.0, 0.0, width.into(), height.into()];
        let area = Area { id: 0, origin: (0, 0), width, height, logical };
        vec![Display { name: "Console".to_owned(), driver: String::new(), area, primary: true }]
    }

    pub fn width(&self) -> usize {
        self.area.width as usize
    }

    pub fn height(&self) -> usize {
        self.area.height as usize
    }

    pub fn origin(&self) -> (i32, i32) {
        self.area.origin
    }

    pub fn is_online(&self) -> bool {
        true
    }

    pub fn is_primary(&self) -> bool {
        self.primary
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }
}

fn arrange(found: &[rustdesk_screen::Display], outputs: &[desktop::Output]) -> Vec<Display> {
    let mut next = 0.0;
    let mut displays: Vec<Display> = found
        .iter()
        .map(|display| {
            let name = connector_name(display.connector, display.connector_number);
            let (width, height) = (f64::from(display.width), f64::from(display.height));
            let output = outputs.iter().find(|output| output.name.replacen("HDMI-A", "HDMI", 1) == name);
            // Unknown ones are put beside the others.
            let logical = output.map_or([next, 0.0, width, height], |output| {
                [output.x, output.y, output.width, output.height].map(f64::from)
            });
            next = logical[0] + logical[2];
            Display {
                name,
                driver: String::from_utf8_lossy(&display.driver).trim_end_matches('\0').to_owned(),
                area: Area { id: display.id, origin: (0, 0), width: display.width, height: display.height, logical },
                primary: false,
            }
        })
        .collect();
    // Our desktop consists of pixels. All monitors get the room that they had if they were as fine as
    // the finest one, so that those with different scales do not overlap.
    let finest = displays.iter().map(|display| f64::from(display.area.width) / display.area.logical[2]).fold(1.0, f64::max);
    for display in &mut displays {
        let place = |value: f64| (value * finest).round() as i32;
        display.area.origin = (place(display.area.logical[0]), place(display.area.logical[1]));
    }
    // Wayland does not tell which one is the main monitor. It is nearly always the one at the corner.
    let from_corner = |area: &Area| (i64::from(area.origin.0).abs() + i64::from(area.origin.1).abs(), area.id);
    if let Some(first) = displays.iter_mut().min_by_key(|display| from_corner(&display.area)) {
        first.primary = true;
    }
    displays
}

/// Light the monitors if all are dark, as those of an unattended computer usually are, and wait for
/// a picture. A real monitor needs some time. Without one, the service invents one now.
pub fn wake() -> io::Result<()> {
    const LIMIT: Duration = Duration::from_secs(5);
    const LIMIT_WITHOUT_MONITOR: Duration = Duration::from_secs(12);
    let begin = Instant::now();
    let mut input = None;
    let mut step = 1;
    loop {
        let Some(displays) = client::displays()? else { return Ok(()) };
        let limit = if displays.is_empty() { LIMIT_WITHOUT_MONITOR } else { LIMIT };
        if displays.iter().any(|display| display.width != 0) || begin.elapsed() > limit {
            return Ok(());
        }
        if input.is_none() {
            input = Some(client::Input::new()?);
        }
        // Again and again: the compositor may not have noticed the new pointer yet.
        client::move_by(step, 0)?;
        step = -step;
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub struct Pointer {
    /// On our desktop.
    pub position: (i32, i32),
    pub hotspot: (i32, i32),
    pub width: usize,
    pub height: usize,
    /// Red, green, blue, alpha.
    pub colors: Vec<u8>,
}

/// `None`: the desktop shows no pointer, or draws it into the picture itself. Either way, the viewer
/// must not draw one.
pub fn pointer() -> io::Result<Option<Pointer>> {
    let (picture, buffers) = client::pointer()?;
    let plane = &picture.planes[0];
    if picture.status != OK || picture.count == 0 {
        return Ok(None);
    }
    let (width, height) = (plane.width as usize, plane.height as usize);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut colors = Vec::new();
    read::pointer(plane, &buffers, &mut colors)?;
    // Real cards do not tell the hotspot.
    let hotspot = if plane.has_hotspot != 0 { (plane.hotspot[0], plane.hotspot[1]) } else { (0, 0) };
    let origin = client::origin(picture.display).unwrap_or_default();
    Ok(Some(Pointer {
        position: (origin.0 + plane.x + hotspot.0, origin.1 + plane.y + hotspot.1),
        hotspot,
        width,
        height,
        colors,
    }))
}

pub struct Capturer {
    display: Display,
    reader: read::Reader,
    mark: u64,
    /// When the picture was last compared although its mark had not changed.
    compared: Instant,
    /// The last picture, and room for the next one.
    shown: Vec<u8>,
    next: Vec<u8>,
}

/// A mark can miss a change of the content, when a game changes buffers faster than the monitor.
const COMPARE_AGAIN: Duration = Duration::from_millis(500);
const TRIES: usize = 3;

impl Capturer {
    pub fn new(display: Display) -> io::Result<Self> {
        if u64::from(display.area.width) * u64::from(display.area.height) > MAX_PIXELS {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let reader = read::Reader::new(display.area.id, &display.driver);
        Ok(Self { display, reader, mark: 0, compared: Instant::now(), shown: Vec::new(), next: Vec::new() })
    }

    pub fn width(&self) -> usize {
        self.display.width()
    }

    pub fn height(&self) -> usize {
        self.display.height()
    }

    /// Fill `next` with what is displayed. `false`: it is what was read last.
    fn read(&mut self) -> io::Result<bool> {
        let (width, height) = (self.width(), self.height());
        self.next.resize(width * height * 4, 0);
        let mark = if self.compared.elapsed() < COMPARE_AGAIN { self.mark } else { 0 };
        let (mut picture, mut buffers) = client::picture(self.display.area.id, mark)?;
        for attempt in 1.. {
            if picture.status == SAME {
                return Ok(attempt > 1);
            }
            self.mark = picture.mark;
            if matches!(picture.status, DARK | NOT_SHOWN) {
                // Not the last picture: the desktop has gone dark, or something else is on the screen.
                self.next.fill(0);
                self.compared = Instant::now();
                return Ok(true);
            }
            if (picture.width as usize, picture.height as usize) != (width, height) {
                return Err(io::Error::new(io::ErrorKind::Other, "the size of the display has changed"));
            }
            self.reader
                .picture(&picture, &buffers, &mut self.next)
                .map_err(|err| self.explain(&picture, err))?;
            self.compared = Instant::now();
            if attempt == TRIES {
                break;
            }
            // A buffer that is no longer displayed can have been painted over while it was read.
            (picture, buffers) = client::picture(self.display.area.id, self.mark)?;
        }
        Ok(true)
    }

    /// What the owner needs to report a card that cannot be read.
    fn explain(&self, picture: &rustdesk_screen::Picture, err: io::Error) -> io::Error {
        let planes: Vec<String> = picture.planes[..picture.count as usize]
            .iter()
            .map(|plane| {
                let format = plane.format.to_le_bytes().map(|byte| if byte.is_ascii_graphic() { byte as char } else { '?' });
                let layout = if plane.has_modifier != 0 { format!("{:#x}", plane.modifier) } else { "unknown".to_owned() };
                format!("{} layout {layout}", format.iter().collect::<String>())
            })
            .collect();
        let message = format!("cannot read the picture of {} ({}, {}): {err}", self.display.name, self.display.driver, planes.join(", "));
        io::Error::new(err.kind(), message)
    }
}

impl TraitCapturer for Capturer {
    fn frame<'a>(&'a mut self, _timeout: Duration) -> io::Result<Frame<'a>> {
        if !self.read()? || self.next == self.shown {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        std::mem::swap(&mut self.shown, &mut self.next);
        let (width, height) = (self.width(), self.height());
        Ok(Frame::PixelBuffer(PixelBuffer::new(&self.shown, Pixfmt::BGRA, width, height, width * 4)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(id: u32, width: u32, height: u32) -> rustdesk_screen::Display {
        rustdesk_screen::Display { id, connector: 10, connector_number: id, width, height, ..Default::default() }
    }

    fn origins(displays: &[Display]) -> Vec<(i32, i32)> {
        displays.iter().map(Display::origin).collect()
    }

    #[test]
    fn monitors_with_different_scales_do_not_overlap() {
        // A fine one at 200 %, and an ordinary one to its right.
        let output = |number, x| desktop::Output { name: format!("DP-{number}"), x, y: 0, width: 1920, height: 1080 };
        let displays = arrange(&[found(1, 3840, 2160), found(2, 1920, 1080)], &[output(2, 1920), output(1, 0)]);
        assert_eq!(origins(&displays), [(0, 0), (3840, 0)]);
        assert!(displays[0].primary && !displays[1].primary);
    }

    #[test]
    fn without_an_answer_of_the_compositor_they_stand_side_by_side() {
        let displays = arrange(&[found(1, 1280, 800), found(2, 1024, 768)], &[]);
        assert_eq!(origins(&displays), [(0, 0), (1280, 0)]);
    }
}
