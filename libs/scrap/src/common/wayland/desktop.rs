//! What only the compositor knows, and tells every program: where the monitors are on the desktop, and
//! what the keys mean. This program has no window, so it never sees a key that is pressed.

use super::{locked, turn::Turn};
use std::{
    io,
    os::{
        fd::AsRawFd as _,
        unix::{fs::FileExt as _, net::UnixStream},
    },
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use wayland_client::{
    protocol::{wl_keyboard, wl_output, wl_registry, wl_seat},
    Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, WEnum,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub turn: Turn,
}

#[derive(Default)]
struct State {
    /// The number that the compositor gave to each.
    outputs: Vec<(u32, wl_output::WlOutput, Output)>,
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    keymap: Option<String>,
}

struct Link {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

enum Slot {
    /// A compositor that is just starting may answer later.
    NotBefore(Option<Instant>),
    Open(Link),
}

static SLOT: Mutex<Slot> = Mutex::new(Slot::NotBefore(None));
const TRY_AGAIN: Duration = Duration::from_secs(2);

/// Use the connection, or make one. After a failure it is made anew, but not at once.
fn ask<T>(question: impl FnOnce(&mut Link) -> io::Result<T>) -> io::Result<T> {
    let mut slot = locked(&SLOT);
    if let Slot::NotBefore(time) = &*slot {
        if time.map_or(false, |time| time > Instant::now()) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        *slot = Slot::NotBefore(Some(Instant::now() + TRY_AGAIN));
        *slot = Slot::Open(Link::open()?);
    }
    let Slot::Open(link) = &mut *slot else {
        return Err(io::ErrorKind::NotConnected.into());
    };
    let result = link.read(Duration::ZERO).and_then(|()| question(link));
    if result.is_err() {
        *slot = Slot::NotBefore(Some(Instant::now() + TRY_AGAIN));
    }
    result
}

/// Empty, if the compositor does not say it.
pub fn known() -> Vec<Output> {
    ask(|link| Ok(link.outputs())).unwrap_or_default()
}

/// The keymap in the text format of xkb. There is none before there is a keyboard.
pub fn keymap() -> io::Result<String> {
    ask(|link| {
        link.wait_for(|state| state.keymap.is_some())?;
        Ok(link.state.keymap.clone())
    })?
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the desktop tells no keymap"))
}

fn other(err: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::Other, err)
}

impl Link {
    fn open() -> io::Result<Self> {
        let folder =
            PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?);
        let named = std::env::var_os("WAYLAND_DISPLAY").map(PathBuf::from);
        let usual = ["wayland-0", "wayland-1"].map(PathBuf::from);
        let stream = named
            .into_iter()
            .chain(usual)
            .find_map(|name| UnixStream::connect(folder.join(name)).ok())
            .ok_or(io::ErrorKind::NotFound)?;
        let connection = Connection::from_socket(stream).map_err(other)?;
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut link = Self {
            connection,
            queue,
            state: State::default(),
        };
        // It names its monitors, and then their positions.
        let is_complete = |output: &Output| output.width > 0 && !output.name.is_empty();
        link.wait_for(|state| {
            !state.outputs.is_empty() && state.outputs.iter().all(|(_, _, output)| is_complete(output))
        })?;
        Ok(link)
    }

    /// A compositor that hangs must not hang this program.
    fn wait_for(&mut self, is_there: impl Fn(&State) -> bool) -> io::Result<()> {
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end && !is_there(&self.state) {
            self.read(Duration::from_millis(50))?;
        }
        Ok(())
    }

    fn outputs(&self) -> Vec<Output> {
        let all = self.state.outputs.iter().map(|(_, _, output)| output);
        all.filter(|output| output.width > 0 && output.height > 0)
            .cloned()
            .collect()
    }

    /// Take in what has arrived, and wait at most this long for the first of it.
    fn read(&mut self, mut wait: Duration) -> io::Result<()> {
        loop {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(other)?;
            self.connection.flush().map_err(other)?;
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let mut poll = hbb_common::libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: hbb_common::libc::POLLIN,
                revents: 0,
            };
            if unsafe { hbb_common::libc::poll(&mut poll, 1, wait.as_millis() as _) } <= 0 {
                return Ok(());
            }
            guard.read().map_err(other)?;
            wait = Duration::ZERO;
        }
    }
}

impl State {
    fn ask_position(&self, output: &wl_output::WlOutput, number: u32, handle: &QueueHandle<Self>) {
        if let Some(manager) = &self.manager {
            manager.get_xdg_output(output, handle, number);
        }
    }

    fn output(&mut self, number: u32) -> Option<&mut Output> {
        self.outputs
            .iter_mut()
            .find(|(other, _, _)| *other == number)
            .map(|(_, _, output)| output)
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == wl_output::WlOutput::interface().name => {
                let output =
                    registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), handle, name);
                state.ask_position(&output, name, handle);
                state.outputs.push((name, output, Output::default()));
            }
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == zxdg_output_manager_v1::ZxdgOutputManagerV1::interface().name => {
                state.manager = Some(registry.bind(name, version.min(3), handle, ()));
                for (number, output, _) in &state.outputs {
                    state.ask_position(output, *number, handle);
                }
            }
            wl_registry::Event::Global { name, interface, version }
                if interface == wl_seat::WlSeat::interface().name =>
            {
                registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), handle, ());
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.outputs.retain(|(number, _, _)| *number != name)
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.output(*number) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = name,
            wl_output::Event::Geometry { transform: WEnum::Value(transform), .. } => {
                output.turn = Turn(transform as u32)
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.output(*number) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (output.x, output.y) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                (output.width, output.height) = (width, height)
            }
            zxdg_output_v1::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event else {
            return;
        };
        let has_keyboard = capabilities.contains(wl_seat::Capability::Keyboard);
        if has_keyboard && state.keyboard.is_none() {
            state.keyboard = Some(seat.get_keyboard(handle, ()));
        } else if !has_keyboard {
            // The next one brings its own keymap.
            (state.keyboard, state.keymap) = (None, None);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        /// Those of real systems have about 70 KB.
        const LIMIT: usize = 8 << 20;
        let wl_keyboard::Event::Keymap { fd, size, .. } = event else {
            return;
        };
        // The end of the text is a zero.
        let mut text = vec![0; (size as usize).min(LIMIT)];
        let read = std::fs::File::from(fd).read_exact_at(&mut text, 0);
        text.truncate(text.iter().position(|&byte| byte == 0).unwrap_or(text.len()));
        state.keymap = read.ok().and_then(|()| String::from_utf8(text).ok()).filter(|text| !text.is_empty());
    }
}
