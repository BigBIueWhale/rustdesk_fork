use std::collections::HashMap;
use std::ffi::OsString;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;
use std::{env, io, thread};

use rustix::net::{self, sockopt, AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use wayland_backend::client::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalError, GlobalListContents};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{ConnectError, Connection, Dispatch, EventQueue, Proxy};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1;

use crate::data_control::Manager;
use crate::seat_data::SeatData;

/// How long the desktop may take to answer all that is asked at the beginning of an operation.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

pub struct State {
    pub seats: HashMap<WlSeat, SeatData>,
    pub clipboard_manager: Manager,
    /// Until the operation may wait for something else than answers.
    pub limit: Option<Limit>,
}

/// A desktop that has stopped would hold its callers for ever, because `EventQueue::roundtrip` knows no limit. This cuts the
/// connection then, and whatever waits for it ends with an error.
pub struct Limit(#[allow(dead_code)] Sender<()>);

impl Limit {
    fn new(stream: &UnixStream) -> io::Result<Self> {
        let stream = stream.try_clone()?;
        let (sender, ended) = channel();
        thread::Builder::new()
            .name("clipboard-limit".to_owned())
            .spawn(move || {
                if ended.recv_timeout(ANSWER_TIMEOUT) == Err(RecvTimeoutError::Timeout) {
                    log::warn!("The desktop does not answer, so the clipboard gives up");
                    let _ = stream.shutdown(Shutdown::Both);
                }
            })?;
        Ok(Self(sender))
    }
}

/// Connects to the desktop as `Connection::connect_to_env` does, but not without a limit: a desktop that has stopped accepts
/// nobody, and after some more than a hundred the next one waits.
pub fn connect(socket_name: Option<OsString>) -> Result<(Connection, Limit), Error> {
    let no_compositor = || Error::WaylandConnection(ConnectError::NoCompositor);
    let mut path: PathBuf = socket_name
        .or_else(|| env::var_os("WAYLAND_DISPLAY"))
        .ok_or_else(no_compositor)?
        .into();
    if !path.is_absolute() {
        let directory: PathBuf = env::var_os("XDG_RUNTIME_DIR").ok_or_else(no_compositor)?.into();
        if !directory.is_absolute() {
            return Err(no_compositor());
        }
        path = directory.join(path);
    }
    let open = || -> io::Result<(UnixStream, Limit)> {
        let socket = net::socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None)?;
        sockopt::set_socket_timeout(&socket, sockopt::Timeout::Send, Some(ANSWER_TIMEOUT))?;
        net::connect(&socket, &SocketAddrUnix::new(path)?)?;
        let stream = UnixStream::from(socket);
        let limit = Limit::new(&stream)?;
        Ok((stream, limit))
    };
    let (stream, limit) = open().map_err(|err| match err.kind() {
        // The time is over, but the desktop is there.
        io::ErrorKind::WouldBlock => Error::WaylandCommunication(WaylandError::Io(err)),
        _ => Error::SocketOpenError(err),
    })?;
    let connection = Connection::from_socket(stream).map_err(Error::WaylandConnection)?;
    Ok((connection, limit))
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[allow(clippy::enum_variant_names)]
    #[error("Couldn't open the provided Wayland socket")]
    SocketOpenError(#[source] io::Error),

    #[error("Couldn't connect to the Wayland compositor")]
    WaylandConnection(#[source] ConnectError),

    #[error("Wayland compositor communication error")]
    WaylandCommunication(#[source] WaylandError),

    #[error(
        "A required Wayland protocol ({name} version {version}) is not supported by the compositor"
    )]
    MissingProtocol { name: &'static str, version: u32 },
}

impl<S> Dispatch<WlSeat, (), S> for State
where
    S: Dispatch<WlSeat, ()> + AsMut<State>,
{
    fn event(
        parent: &mut S,
        seat: &WlSeat,
        event: <WlSeat as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &wayland_client::Connection,
        _qh: &wayland_client::QueueHandle<S>,
    ) {
        let state = parent.as_mut();

        if let wl_seat::Event::Name { name } = event {
            state.seats.get_mut(seat).unwrap().set_name(name);
        }
    }
}

pub fn initialize<S>(
    primary: bool,
    socket_name: Option<OsString>,
) -> Result<(EventQueue<S>, State), Error>
where
    S: Dispatch<WlRegistry, GlobalListContents> + 'static,
    S: Dispatch<ZwlrDataControlManagerV1, ()>,
    S: Dispatch<ExtDataControlManagerV1, ()>,
    S: Dispatch<WlSeat, ()>,
    S: AsMut<State>,
{
    // Connect to the Wayland compositor.
    let (conn, limit) = connect(socket_name)?;

    // Retrieve the global interfaces.
    let (globals, queue) =
        registry_queue_init::<S>(&conn).map_err(|err| match err {
                                           GlobalError::Backend(err) => Error::WaylandCommunication(err),
                                           GlobalError::InvalidId(err) => panic!("How's this possible? \
                                                                                  Is there no wl_registry? \
                                                                                  {:?}",
                                                                                 err),
                                       })?;
    let qh = &queue.handle();

    // Verify that we got the clipboard manager.
    let ext_manager = globals.bind(qh, 1..=1, ()).ok().map(Manager::Ext);

    let wlr_v = if primary { 2 } else { 1 };
    let wlr_manager = || globals.bind(qh, wlr_v..=wlr_v, ()).ok().map(Manager::Zwlr);

    let clipboard_manager = match ext_manager.or_else(wlr_manager) {
        Some(manager) => manager,
        None => {
            return Err(Error::MissingProtocol {
                name: "ext-data-control, or wlr-data-control",
                version: wlr_v,
            })
        }
    };

    let registry = globals.registry();
    let seats = globals.contents().with_list(|globals| {
        globals
            .iter()
            .filter(|global| global.interface == WlSeat::interface().name && global.version >= 2)
            .map(|global| {
                let seat = registry.bind(global.name, 2, qh, ());
                (seat, SeatData::default())
            })
            .collect()
    });

    let state = State {
        seats,
        clipboard_manager,
        limit: Some(limit),
    };

    Ok((queue, state))
}
