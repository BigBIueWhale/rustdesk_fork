//! The displays of a Wayland desktop. `rustdesk-screen` hands over the buffers that the kernel shows,
//! and here, with the rights of the user, they become a picture.

mod desktop;
mod text;
mod turn;

pub use text::type_text;

use self::turn::Turn;
use super::{x11::PixelBuffer, Frame, Pixfmt, TraitCapturer};
use rustdesk_screen::{
    client::{self, Area},
    connector_name, read,
    DARK, NOT_SHOWN, OK, SAME,
};
use std::{
    collections::HashMap,
    hash::{Hash as _, Hasher as _},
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
    /// Of the upright picture.
    area: Area,
    turn: Turn,
    primary: bool,
}

/// What a monitor showed last. A dark one has no mode.
static SIZES: Mutex<Option<HashMap<u32, (u32, u32)>>> = Mutex::new(None);
/// The number of a display that only stands for a picture that will come.
const NO_DISPLAY: u32 = 0;
static LAST: Mutex<Vec<Display>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Display {
    pub fn primary() -> io::Result<Display> {
        let all = Self::all()?;
        let primary = all.iter().position(|display| display.primary).unwrap_or(0);
        all.into_iter().nth(primary).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    pub fn all() -> io::Result<Vec<Display>> {
        // An error comes back when a picture is asked for, and there somebody hears of it.
        let Ok(Some(mut found)) = client::displays() else {
            return Ok(Self::without_picture());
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
        if found.is_empty() {
            return Ok(Self::without_picture());
        }
        let displays = arrange(&found, &desktop::known());
        client::set_layout(displays.iter().map(|display| display.area).collect());
        *locked(&LAST) = displays.clone();
        Ok(displays)
    }

    /// A desktop that is just starting has no card yet, one without a monitor waits for an invented one,
    /// or a text console is on the screen. Nobody is refused for that: a viewer sees black displays until
    /// there is a picture, and with a key it can bring this desktop back from a console.
    fn without_picture() -> Vec<Display> {
        let last = locked(&LAST).clone();
        if !last.is_empty() {
            return last;
        }
        let (width, height) = (1280, 720);
        let logical = [0.0, 0.0, width.into(), height.into()];
        let area = Area { id: NO_DISPLAY, origin: (0, 0), width, height, logical };
        vec![Display { name: "Console".to_owned(), driver: String::new(), area, turn: Turn::default(), primary: true }]
    }

    /// One that does not exist, for tests of what depends on the list.
    #[doc(hidden)]
    pub fn for_test(x: i32, primary: bool) -> Display {
        let (width, height) = (1280, 720);
        let logical = [x.into(), 0.0, width.into(), height.into()];
        let area = Area { id: NO_DISPLAY, origin: (x, 0), width, height, logical };
        Display { name: format!("Test {x}"), driver: String::new(), area, turn: Turn::default(), primary }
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
            let output = outputs.iter().find(|output| output.name.replacen("HDMI-A", "HDMI", 1) == name);
            let turn = output.map_or(Turn::default(), |output| output.turn);
            let (width, height) = turn.size((display.width, display.height));
            // Unknown ones are put beside the others.
            let logical = output.map_or([next, 0.0, width.into(), height.into()], |output| {
                [output.x, output.y, output.width, output.height].map(f64::from)
            });
            next = logical[0] + logical[2];
            Display {
                name,
                driver: String::from_utf8_lossy(&display.driver).trim_end_matches('\0').to_owned(),
                area: Area { id: display.id, origin: (0, 0), width, height, logical },
                turn,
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

/// Light the monitors if all are dark, as those of an unattended computer usually are, and wait for a
/// picture. A real monitor needs some time, a desktop that is just starting needs more, and without a
/// monitor the service invents one now. Whatever does not work here, the session begins afterwards.
pub fn wake() {
    const LIMIT: Duration = Duration::from_secs(5);
    const LIMIT_WITHOUT_MONITOR: Duration = Duration::from_secs(12);
    let begin = Instant::now();
    let mut input = None;
    let mut step = 1;
    loop {
        let (is_ready, limit) = match client::displays() {
            // Another session is on the screen.
            Ok(None) => return,
            Ok(Some(displays)) if displays.is_empty() => (false, LIMIT_WITHOUT_MONITOR),
            Ok(Some(displays)) => (displays.iter().any(|display| display.width != 0), LIMIT),
            Err(_) => (false, LIMIT_WITHOUT_MONITOR),
        };
        if is_ready || begin.elapsed() > limit {
            return;
        }
        // Again and again: the compositor may not have noticed the new pointer yet.
        input = input.or_else(|| client::Input::new().ok());
        if input.is_some() && client::move_by(step, 0).is_ok() {
            step = -step;
        }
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
    let last = locked(&LAST).iter().find(|display| display.area.id == picture.display).cloned();
    let (turn, area) = match &last {
        Some(display) => (display.turn, display.area),
        // The next list of displays knows it.
        None => return Ok(None),
    };
    // On a turned monitor, the pointer is turned as well.
    let size = turn.size((width, height));
    if !turn.is_upright() {
        let mut upright = vec![0; colors.len()];
        turn.picture(&colors, &mut upright, size);
        colors = upright;
    }
    let (width, height) = size;
    let size = (width as i32, height as i32);
    let corner = turn.on_monitor((0, 0), size);
    let corner = turn.upright((plane.x + corner.0, plane.y + corner.1), (area.width as i32, area.height as i32));
    let corner = (area.origin.0 + corner.0, area.origin.1 + corner.1);
    let hotspot = if plane.has_hotspot != 0 {
        turn.upright((plane.hotspot[0], plane.hotspot[1]), size)
    } else {
        // The desktop needs a moment to move it.
        let last = client::last_move().filter(|(_, time)| time.elapsed() > Duration::from_millis(100));
        found_hotspot(last.map(|(point, _)| point), &colors, corner, size)
    };
    Ok(Some(Pointer { position: (corner.0 + hotspot.0, corner.1 + hotspot.1), hotspot, width, height, colors }))
}

/// Real cards do not tell which point of the image is the one that clicks. But a viewer has said where
/// the pointer has to be, and the image lies around that point.
fn found_hotspot(last: Option<(i32, i32)>, colors: &[u8], corner: (i32, i32), size: (i32, i32)) -> (i32, i32) {
    const MAX_IMAGES: usize = 256;
    static KNOWN: Mutex<Option<HashMap<u64, (i32, i32)>>> = Mutex::new(None);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (size, colors).hash(&mut hasher);
    let image = hasher.finish();
    let mut known = locked(&KNOWN);
    let known = known.get_or_insert_with(HashMap::new);
    if let Some(point) = last {
        let found = (point.0 - corner.0, point.1 - corner.1);
        // Somebody at the desk has moved it if it is elsewhere.
        if (0..size.0).contains(&found.0) && (0..size.1).contains(&found.1) {
            if known.len() >= MAX_IMAGES {
                known.clear();
            }
            known.insert(image, found);
        }
    }
    known.get(&image).copied().unwrap_or_default()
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
    /// What a turned monitor shows.
    turned: Vec<u8>,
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
        Ok(Self { display, reader, mark: 0, compared: Instant::now(), shown: Vec::new(), next: Vec::new(), turned: Vec::new() })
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
        let (mut picture, mut buffers) = client::picture(self.display.area.id, mark).map_err(|err| {
            if self.display.area.id != NO_DISPLAY {
                return err;
            }
            let text = match client::displays() {
                Err(err) if err.kind() != io::ErrorKind::NotFound => {
                    format!("gets no picture of this desktop from the kernel: {err}")
                }
                _ => "gets no picture of this desktop from the kernel. With an NVIDIA card, nvidia_drm.modeset=1 is needed".to_owned(),
            };
            io::Error::new(io::ErrorKind::Unsupported, text)
        })?;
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
            let turn = self.display.turn;
            if (picture.width as usize, picture.height as usize) != turn.size((width, height)) {
                return Err(io::Error::new(io::ErrorKind::Other, "the size of the display has changed"));
            }
            self.turned.resize(if turn.is_upright() { 0 } else { self.next.len() }, 0);
            let target = if turn.is_upright() { &mut self.next } else { &mut self.turned };
            if let Err(err) = self.reader.picture(&picture, &buffers, target) {
                return Err(self.explain(&picture, err));
            }
            if !turn.is_upright() {
                turn.picture(&self.turned, &mut self.next, (width, height));
            }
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
        let output = |number, x| desktop::Output { name: format!("DP-{number}"), x, y: 0, width: 1920, height: 1080, turn: Turn::default() };
        let displays = arrange(&[found(1, 3840, 2160), found(2, 1920, 1080)], &[output(2, 1920), output(1, 0)]);
        assert_eq!(origins(&displays), [(0, 0), (3840, 0)]);
        assert!(displays[0].primary && !displays[1].primary);
    }

    #[test]
    fn without_an_answer_of_the_compositor_they_stand_side_by_side() {
        let displays = arrange(&[found(1, 1280, 800), found(2, 1024, 768)], &[]);
        assert_eq!(origins(&displays), [(0, 0), (1280, 0)]);
    }

    #[test]
    fn a_turned_monitor_is_as_high_as_its_picture() {
        let output = |number, x, width, height, turn| desktop::Output {
            name: format!("DP-{number}"),
            x,
            y: 0,
            width,
            height,
            turn: Turn(turn),
        };
        let outputs = [output(1, 0, 1080, 1920, 1), output(2, 1080, 1920, 1080, 0)];
        let displays = arrange(&[found(1, 1920, 1080), found(2, 1920, 1080)], &outputs);
        assert_eq!((displays[0].width(), displays[0].height()), (1080, 1920));
        assert_eq!(origins(&displays), [(0, 0), (1080, 0)]);
    }

    #[test]
    fn the_hotspot_is_found_where_the_viewer_has_put_the_pointer() {
        let (arrow, bar) = ([1; 64], [2; 64]);
        let found = |last, image: &[u8], corner| found_hotspot(last, image, corner, (4, 4));
        assert_eq!(found(None, &bar, (10, 10)), (0, 0));
        assert_eq!(found(Some((12, 13)), &bar, (10, 10)), (2, 3));
        assert_eq!(found(Some((10, 10)), &arrow, (10, 10)), (0, 0));
        // Somebody at the desk has moved it since, and it is still the same image.
        assert_eq!(found(Some((12, 13)), &bar, (500, 500)), (2, 3));
        assert_eq!(found(None, &bar, (0, 0)), (2, 3));
    }
}
