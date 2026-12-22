//! Where the monitors are on the desktop. Only the compositor knows, and it tells every program.

use super::locked;
use std::{
    io,
    os::{fd::AsRawFd as _, unix::net::UnixStream},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use wayland_client::{
    protocol::{wl_output, wl_registry},
    Connection, Dispatch, EventQueue, Proxy as _, QueueHandle,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Default)]
struct State {
    /// The number that the compositor gave to each.
    outputs: Vec<(u32, wl_output::WlOutput, Output)>,
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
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

/// Empty, if the compositor does not say it.
pub fn known() -> Vec<Output> {
    let mut slot = locked(&SLOT);
    if matches!(&*slot, Slot::NotBefore(time) if time.map_or(true, |time| time <= Instant::now())) {
        if let Ok(link) = Link::open() {
            *slot = Slot::Open(link);
        }
    }
    let result = match &mut *slot {
        Slot::Open(link) => link.read(Duration::ZERO).map(|()| link.outputs()),
        Slot::NotBefore(_) => Err(io::ErrorKind::NotConnected.into()),
    };
    result.unwrap_or_else(|_| {
        if !matches!(&*slot, Slot::NotBefore(Some(time)) if *time > Instant::now()) {
            *slot = Slot::NotBefore(Some(Instant::now() + TRY_AGAIN));
        }
        Vec::new()
    })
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
        // It names its monitors, and then their positions. A compositor that hangs must not hang us.
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end && !link.is_complete() {
            link.read(Duration::from_millis(50))?;
        }
        Ok(link)
    }

    fn is_complete(&self) -> bool {
        !self.state.outputs.is_empty()
            && self
                .state
                .outputs
                .iter()
                .all(|(_, _, output)| output.width > 0 && !output.name.is_empty())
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
        if let (wl_output::Event::Name { name }, Some(output)) = (event, state.output(*number)) {
            output.name = name;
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
