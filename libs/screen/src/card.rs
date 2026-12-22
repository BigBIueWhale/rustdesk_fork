//! What a graphics card shows, read beside the compositor that controls it.

use crate::{
    kernel::{self as k, exchange},
    rights,
};
use rustdesk_screen::{Display, Picture, Plane, MAX_DISPLAYS, MAX_PARTS, MAX_PLANES};
use std::{
    ffi::CString,
    io,
    os::fd::{AsFd, BorrowedFd, FromRawFd as _, OwnedFd},
    time::{Duration, Instant},
};

const CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
const CLIENT_CAP_ATOMIC: u64 = 3;
/// Virtual cards hide their pointer from whoever does not ask for its hotspot.
const CLIENT_CAP_CURSOR_PLANE_HOTSPOT: u64 = 6;
const OBJECT_PLANE: u32 = 0xeeee_eeee;
const CURSOR: u64 = 2;
const CONNECTED: u32 = 1;
const HAS_MODIFIERS: u32 = 2;
const ROTATE_0: u32 = 1;
const OPAQUE: u32 = 0xffff;

#[derive(Clone, Copy)]
enum Known {
    Kind,
    X,
    Y,
    Width,
    Height,
    Source(usize),
    Rotation,
    Alpha,
    Order,
    HotspotX,
    HotspotY,
}

fn known(name: &[u8; 32]) -> Option<Known> {
    let name = name.split(|&byte| byte == 0).next()?;
    Some(match name {
        b"type" => Known::Kind,
        b"CRTC_X" => Known::X,
        b"CRTC_Y" => Known::Y,
        b"CRTC_W" => Known::Width,
        b"CRTC_H" => Known::Height,
        b"SRC_X" => Known::Source(0),
        b"SRC_Y" => Known::Source(1),
        b"SRC_W" => Known::Source(2),
        b"SRC_H" => Known::Source(3),
        b"rotation" => Known::Rotation,
        b"alpha" => Known::Alpha,
        b"zpos" => Known::Order,
        b"HOTSPOT_X" => Known::HotspotX,
        b"HOTSPOT_Y" => Known::HotspotY,
        _ => return None,
    })
}

/// A plane that shows something, before its buffer is asked for.
#[derive(Clone, Copy, Default, PartialEq)]
struct Layer {
    plane: u32,
    fb: u32,
    order: u64,
    shown: Plane,
}

/// A monitor for which pictures are asked.
struct Monitor {
    connector: u32,
    /// What drives it. It is looked up again when it shows nothing.
    crtc: u32,
    layers: Vec<Layer>,
    mark: u64,
    looked: Instant,
    asked: Instant,
    refresh: Duration,
}

pub struct Card {
    fd: OwnedFd,
    driver: [u8; 16],
    /// The kernel tells positions only to those who know atomic settings.
    atomic: bool,
    /// Each plane, and whether it is for the pointer.
    planes: Vec<(u32, bool)>,
    names: Vec<(u32, Option<Known>)>,
    monitors: Vec<Monitor>,
    last_mark: u64,
}

/// Ask for a list twice: how long it is, and what is in it.
fn list<T: Default>(
    fd: BorrowedFd,
    request: u32,
    mut fields: impl FnMut(&mut T) -> (&mut u64, &mut u32),
) -> io::Result<Vec<u32>> {
    let mut question = T::default();
    exchange(fd, request, &mut question)?;
    let count = *fields(&mut question).1;
    let mut values = vec![0u32; count as usize];
    let mut question = T::default();
    let (address, length) = fields(&mut question);
    (*address, *length) = (values.as_mut_ptr() as u64, count);
    exchange(fd, request, &mut question)?;
    values.truncate(*fields(&mut question).1 as usize);
    Ok(values)
}

impl Card {
    pub fn open(path: &str) -> io::Result<Self> {
        let path = CString::new(path)?;
        let fd = unsafe { libc::open(path.as_ptr(), rights::OPEN) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // This succeeds only for the one who controls the card. Then no compositor does, there is
        // nothing to see, and the card has to be free for the one that comes.
        let was_master = unsafe { libc::ioctl(fd, k::DROP_MASTER as _, 0) } == 0;
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        if was_master {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut driver = [0u8; 16];
        let mut version = k::Version {
            name_len: driver.len() as u64 - 1,
            name: driver.as_mut_ptr() as u64,
            ..Default::default()
        };
        exchange(fd.as_fd(), k::VERSION, &mut version)?;
        let can = |capability| {
            exchange(
                fd.as_fd(),
                k::SET_CLIENT_CAP,
                &mut k::Capability {
                    capability,
                    value: 1,
                },
            )
        };
        can(CLIENT_CAP_UNIVERSAL_PLANES)?;
        let atomic = can(CLIENT_CAP_ATOMIC).is_ok();
        // Unknown to other cards and to older kernels, which do not hide anything.
        let _ = can(CLIENT_CAP_CURSOR_PLANE_HOTSPOT);
        let planes = list(
            fd.as_fd(),
            k::GET_PLANE_RESOURCES,
            |r: &mut k::PlaneResources| (&mut r.planes, &mut r.count),
        )?;
        let mut card = Self {
            fd,
            driver,
            atomic,
            planes: Vec::new(),
            names: Vec::new(),
            monitors: Vec::new(),
            last_mark: 0,
        };
        for plane in planes {
            let mut cursor = false;
            for (property, value) in card.properties(plane)? {
                cursor |= matches!(card.name(property)?, Some(Known::Kind)) && value == CURSOR;
            }
            card.planes.push((plane, cursor));
        }
        Ok(card)
    }

    fn crtc(&self, id: u32) -> io::Result<k::Crtc> {
        let mut crtc = k::Crtc {
            id,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_CRTC, &mut crtc)?;
        Ok(crtc)
    }

    /// The connector, and what drives it.
    fn connector(&self, id: u32) -> io::Result<(k::Connector, Option<k::Crtc>)> {
        let mut mode = k::Mode::default();
        // Room for one mode: with none, old kernels talk to the monitor, which takes long.
        let mut connector = k::Connector {
            id,
            count_modes: 1,
            modes: &mut mode as *mut _ as u64,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_CONNECTOR, &mut connector)?;
        if connector.encoder == 0 {
            return Ok((connector, None));
        }
        let mut encoder = k::Encoder {
            id: connector.encoder,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_ENCODER, &mut encoder)?;
        if encoder.crtc == 0 {
            return Ok((connector, None));
        }
        let crtc = self.crtc(encoder.crtc)?;
        Ok((connector, (crtc.mode_valid != 0).then_some(crtc)))
    }

    fn connectors(&self) -> io::Result<Vec<u32>> {
        list(self.fd.as_fd(), k::GET_RESOURCES, |r: &mut k::Resources| {
            (&mut r.connectors, &mut r.count_connectors)
        })
    }

    pub fn displays(
        &mut self,
        number: u32,
        found: &mut [Display; MAX_DISPLAYS],
        count: &mut u32,
    ) -> io::Result<()> {
        let mut used = Vec::new();
        for id in self.connectors()? {
            // One that was pulled out since then is no error.
            let Ok((connector, crtc)) = self.connector(id) else {
                continue;
            };
            // Two monitors with the same picture are one display.
            let again = crtc.map_or(false, |crtc| used.contains(&crtc.id));
            if connector.connection != CONNECTED && crtc.is_none() || again {
                continue;
            }
            let Some(entry) = found.get_mut(*count as usize) else {
                break;
            };
            *entry = Display {
                id: number << 24 | id,
                connector: connector.kind,
                connector_number: connector.number,
                driver: self.driver,
                ..Default::default()
            };
            if let Some(crtc) = crtc {
                used.push(crtc.id);
                if let Some(monitor) = self
                    .monitors
                    .iter_mut()
                    .find(|monitor| monitor.connector == id)
                {
                    monitor.crtc = crtc.id;
                }
                (entry.width, entry.height) =
                    (crtc.mode.hdisplay.into(), crtc.mode.vdisplay.into());
                entry.refresh = refresh(&crtc.mode);
            }
            *count += 1;
        }
        Ok(())
    }

    fn name(&mut self, property: u32) -> io::Result<Option<Known>> {
        if let Some((_, known)) = self.names.iter().find(|(id, _)| *id == property) {
            return Ok(*known);
        }
        let mut question = k::Property {
            id: property,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_PROPERTY, &mut question)?;
        let known = known(&question.name);
        self.names.push((property, known));
        Ok(known)
    }

    /// The buffer that a plane shows on this CRTC, or 0.
    fn buffer(&self, plane: u32, crtc: u32) -> io::Result<u32> {
        let mut state = k::PlaneState {
            id: plane,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_PLANE, &mut state)?;
        Ok(if state.crtc == crtc { state.fb } else { 0 })
    }

    fn layer(&mut self, plane: u32, crtc: &k::Crtc) -> io::Result<Option<Layer>> {
        let fb = self.buffer(plane, crtc.id)?;
        if fb == 0 {
            return Ok(None);
        }
        let mut layer = Layer {
            plane,
            fb,
            ..Default::default()
        };
        layer.shown = Plane {
            width: crtc.mode.hdisplay.into(),
            height: crtc.mode.vdisplay.into(),
            source: [
                crtc.x << 16,
                crtc.y << 16,
                u32::from(crtc.mode.hdisplay) << 16,
                u32::from(crtc.mode.vdisplay) << 16,
            ],
            rotation: ROTATE_0,
            alpha: OPAQUE,
            ..Default::default()
        };
        for (property, value) in self.properties(plane)? {
            let shown = &mut layer.shown;
            // Signed numbers fill all 64 bits.
            match self.name(property)? {
                Some(Known::X) => shown.x = value as i32,
                Some(Known::Y) => shown.y = value as i32,
                Some(Known::Width) => shown.width = value as u32,
                Some(Known::Height) => shown.height = value as u32,
                Some(Known::Source(index)) => shown.source[index] = value as u32,
                Some(Known::Rotation) => shown.rotation = value as u32,
                Some(Known::Alpha) => shown.alpha = value as u32,
                Some(Known::Order) => layer.order = value,
                Some(Known::HotspotX) => (shown.has_hotspot, shown.hotspot[0]) = (1, value as i32),
                Some(Known::HotspotY) => shown.hotspot[1] = value as i32,
                Some(Known::Kind) | None => {}
            }
        }
        Ok(Some(layer))
    }

    fn properties(&self, object: u32) -> io::Result<Vec<(u32, u64)>> {
        let mut question = k::Properties {
            object,
            kind: OBJECT_PLANE,
            ..Default::default()
        };
        exchange(self.fd.as_fd(), k::GET_PROPERTIES, &mut question)?;
        let count = question.count as usize;
        let (mut ids, mut values) = (vec![0u32; count], vec![0u64; count]);
        (question.ids, question.values) = (ids.as_mut_ptr() as u64, values.as_mut_ptr() as u64);
        exchange(self.fd.as_fd(), k::GET_PROPERTIES, &mut question)?;
        ids.truncate(question.count as usize);
        Ok(ids.into_iter().zip(values).collect())
    }

    /// From the lowest to the highest: the pointer, or everything else.
    fn layers(&mut self, crtc: &k::Crtc, cursor: bool) -> io::Result<Vec<Layer>> {
        let mut layers = Vec::new();
        for index in 0..self.planes.len() {
            let (plane, is_cursor) = self.planes[index];
            if is_cursor == cursor {
                layers.extend(self.layer(plane, crtc)?);
            }
        }
        layers.sort_by_key(|layer| (layer.order, layer.plane));
        Ok(layers)
    }

    /// Compositors take turns with a few buffers. So the same buffer can have another content when
    /// more than one turn has passed since the last look, and `changed` is only one of two reasons.
    fn note(&mut self, index: usize, changed: bool) {
        let monitor = &mut self.monitors[index];
        let now = Instant::now();
        if changed || now - monitor.looked > monitor.refresh {
            self.last_mark += 1;
            monitor.mark = self.last_mark;
        }
        monitor.looked = now;
    }

    /// Look at the monitors for which a picture was asked in the last second. Returns when that has
    /// to be done again. This happens often, so it does not ask for positions: that would lock the
    /// whole card each time.
    pub fn look(&mut self) -> Option<Duration> {
        self.monitors
            .retain(|monitor| monitor.asked.elapsed() < Duration::from_secs(1));
        for index in 0..self.monitors.len() {
            let monitor = &self.monitors[index];
            let same = self
                .planes
                .iter()
                .filter(|(_, cursor)| !cursor)
                .all(|&(plane, _)| {
                    let before = monitor
                        .layers
                        .iter()
                        .find(|layer| layer.plane == plane)
                        .map_or(0, |layer| layer.fb);
                    self.buffer(plane, monitor.crtc)
                        .map_or(false, |now| now == before)
                });
            self.note(index, !same);
        }
        self.monitors
            .iter()
            .map(|monitor| monitor.refresh / 2)
            .min()
    }

    /// The monitor's present mode, or `None` while it is dark.
    fn mode(&mut self, index: usize) -> io::Result<Option<k::Crtc>> {
        let monitor = &self.monitors[index];
        if monitor.crtc != 0 && !monitor.layers.is_empty() {
            let crtc = self.crtc(monitor.crtc)?;
            if crtc.mode_valid != 0 {
                return Ok(Some(crtc));
            }
        }
        let (_, crtc) = self.connector(monitor.connector)?;
        self.monitors[index].crtc = crtc.map_or(0, |crtc| crtc.id);
        Ok(crtc)
    }

    /// `false`: the picture still has this mark.
    pub fn picture(
        &mut self,
        display: u32,
        mark: u64,
        answer: &mut Picture,
        buffers: &mut Vec<OwnedFd>,
    ) -> io::Result<bool> {
        let connector = display & 0xff_ffff;
        let now = Instant::now();
        let index = self
            .monitors
            .iter()
            .position(|monitor| monitor.connector == connector);
        let index = match index {
            Some(index) => index,
            None => {
                // An invented one ends here.
                self.connector(connector)?;
                self.monitors.push(Monitor {
                    connector,
                    crtc: 0,
                    layers: Vec::new(),
                    mark: 0,
                    looked: now,
                    asked: now,
                    refresh: Duration::from_millis(16),
                });
                self.monitors.len() - 1
            }
        };
        self.monitors[index].asked = now;
        let crtc = self.mode(index)?;
        let layers = match &crtc {
            Some(crtc) => self.layers(crtc, false)?,
            None => Vec::new(),
        };
        self.note(index, layers != self.monitors[index].layers);
        let monitor = &mut self.monitors[index];
        monitor.layers = layers;
        answer.mark = monitor.mark;
        let crtc = match crtc {
            Some(crtc) if !monitor.layers.is_empty() => crtc,
            _ => {
                answer.status = rustdesk_screen::DARK;
                return Ok(true);
            }
        };
        monitor.refresh = Duration::from_micros(
            1_000_000_000 / u64::from(refresh(&crtc.mode).clamp(1_000, 500_000)),
        );
        if monitor.mark == mark {
            return Ok(false);
        }
        (answer.width, answer.height) = (crtc.mode.hdisplay.into(), crtc.mode.vdisplay.into());
        for layer in self.monitors[index].layers.iter().take(MAX_PLANES) {
            self.add(layer, answer, buffers)?;
        }
        Ok(true)
    }

    /// The pointer, if it is on a monitor of this card.
    pub fn pointer(
        &mut self,
        number: u32,
        answer: &mut Picture,
        buffers: &mut Vec<OwnedFd>,
    ) -> io::Result<bool> {
        // Without positions, it cannot be used.
        if !self.atomic {
            return Ok(false);
        }
        for id in self.connectors()? {
            let Ok((_, Some(crtc))) = self.connector(id) else {
                continue;
            };
            let Some(layer) = self.layers(&crtc, true)?.pop() else {
                continue;
            };
            answer.display = number << 24 | id;
            (answer.width, answer.height) = (crtc.mode.hdisplay.into(), crtc.mode.vdisplay.into());
            self.add(&layer, answer, buffers)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn add(
        &self,
        layer: &Layer,
        answer: &mut Picture,
        buffers: &mut Vec<OwnedFd>,
    ) -> io::Result<()> {
        let mut buffer = k::Buffer {
            id: layer.fb,
            ..Default::default()
        };
        match exchange(self.fd.as_fd(), k::GET_BUFFER, &mut buffer) {
            // The compositor has removed it since, and shows another one.
            Err(err) if err.raw_os_error() == Some(libc::ENOENT) => {
                return Err(io::Error::from_raw_os_error(libc::EAGAIN))
            }
            result => result?,
        }
        let mut plane = Plane {
            buffer_width: buffer.width,
            buffer_height: buffer.height,
            format: buffer.format,
            has_modifier: u32::from(buffer.flags & HAS_MODIFIERS != 0),
            modifier: buffer.modifiers[0],
            pitch: buffer.pitches,
            offset: buffer.offsets,
            ..layer.shown
        };
        let mut result = Ok(());
        for part in 0..MAX_PARTS {
            let handle = buffer.handles[part];
            if handle == 0 {
                break;
            }
            plane.parts += 1;
            if let Some(same) = buffer.handles[..part]
                .iter()
                .position(|&other| other == handle)
            {
                plane.descriptor[part] = plane.descriptor[same];
                continue;
            }
            let mut export = k::Prime {
                handle,
                flags: libc::O_CLOEXEC as u32,
                fd: -1,
            };
            if result.is_ok() {
                result = exchange(self.fd.as_fd(), k::PRIME_HANDLE_TO_FD, &mut export);
            }
            if result.is_ok() {
                plane.descriptor[part] = buffers.len() as u32;
                buffers.push(unsafe { OwnedFd::from_raw_fd(export.fd) });
            }
            exchange(
                self.fd.as_fd(),
                k::GEM_CLOSE,
                &mut k::GemClose { handle, zero: 0 },
            )?;
        }
        result?;
        if plane.parts == 0 {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        answer.planes[answer.count as usize] = plane;
        answer.count += 1;
        Ok(())
    }
}

/// In thousandths of a hertz.
fn refresh(mode: &k::Mode) -> u32 {
    let pixels = u64::from(mode.htotal) * u64::from(mode.vtotal);
    if mode.clock == 0 || pixels == 0 {
        return 60_000;
    }
    (u64::from(mode.clock) * 1_000_000 / pixels) as u32
}
