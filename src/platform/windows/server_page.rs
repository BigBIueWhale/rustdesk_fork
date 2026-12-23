//! A page of memory that the service shares with its server child, and with nobody else.
//!
//! The child counts the turns of its network runtime there, and the service leaves the socket of
//! the public port for it. Both run as LocalSystem. The child inherits the handle, so there is no
//! name that another program could open or take.

use super::{set_inheritable, ServiceOwnedWindowsHandle};
use crate::direct_service::door::{Door, DoorState};
use crate::ipc;
use hbb_common::{anyhow::anyhow, config::Config, log, public_port::Family, tokio, ResultType};
use std::{
    cell::UnsafeCell,
    io,
    net::{TcpListener, TcpStream},
    os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        Networking::WinSock::{
            WSADuplicateSocketW, WSASocketW, WSAStartup, FROM_PROTOCOL_INFO, SOCKET, WSADATA,
            WSAPROTOCOL_INFOW, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED,
        },
        System::Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
            MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        },
    },
};

#[repr(C)]
struct Content {
    /// Changes with every turn of the network runtime.
    turns: AtomicU32,
    /// One of the values below.
    door: AtomicU32,
    /// How often the child has got the public ports, and how many of these it has taken.
    handed_over: AtomicU32,
    taken: AtomicU32,
    /// What it got last. It can use each socket once.
    sockets: UnsafeCell<Sockets>,
    /// The last port on which somebody from the internet has proved the password, with IPv4 and with
    /// IPv6, or 0 if the service knows it.
    logins: [AtomicU32; 2],
    /// The Windows session that a viewer has chosen, plus one, or 0 if the service knows it.
    session: AtomicU32,
    /// Changes when the service has stored a setting.
    settings: AtomicU32,
    /// Not 0 if this server only serves the trial of its version, see `trial`. Then it gets connections instead of ports,
    /// one after the other.
    is_on_trial: AtomicU32,
}

#[repr(C)]
struct Sockets {
    count: u32,
    info: [WSAPROTOCOL_INFOW; MOST_PORTS],
}

/// The chosen one and the former one.
const MOST_PORTS: usize = 2;

// `sockets` belongs to the child while it has not `taken` what was `handed_over`, and otherwise to the
// service. The rest is atomic.
unsafe impl Sync for Content {}

// The memory is new and zero.
const DOOR_UNDECIDED: u32 = 0;
const DOOR_NO_PASSWORD: u32 = 1;
const DOOR_UNAVAILABLE: u32 = 2;
const DOOR_HANDED_OVER: u32 = 3;

fn map(mapping: HANDLE) -> ResultType<*const Content> {
    let size = std::mem::size_of::<Content>();
    let view = unsafe { MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, size) };
    if view.Value.is_null() {
        return Err(anyhow!(
            "could not map the page of the server child: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(view.Value as *const Content)
}

/// The side of the service.
pub(super) struct ServerPage {
    mapping: ServiceOwnedWindowsHandle,
    content: *const Content,
    last_turns: u32,
}

impl ServerPage {
    pub(super) fn new() -> ResultType<Self> {
        let size = std::mem::size_of::<Content>() as u32;
        let mapping = unsafe {
            CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size, PCWSTR::null())
        }
        .map_err(|err| anyhow!("could not create the page of the server child: {err}"))?;
        let mapping = ServiceOwnedWindowsHandle::new(mapping.0 as _, "page of the server child")?;
        let content = map(HANDLE(mapping.raw() as _))?;
        Ok(Self {
            mapping,
            content,
            last_turns: 0,
        })
    }

    fn content(&self) -> &Content {
        unsafe { &*self.content }
    }

    /// The handle for the child, and its value for `WINDOWS_SERVICE_PAGE_ENV`. Only the launch of
    /// the child may happen until `keep` is called.
    pub(super) fn lend(&self) -> ResultType<(super::HANDLE, String)> {
        set_inheritable(&self.mapping, true)?;
        let handle = self.mapping.raw();
        Ok((handle, (handle as usize).to_string()))
    }

    pub(super) fn keep(&self) -> ResultType<()> {
        set_inheritable(&self.mapping, false)
    }

    /// Whether the network runtime of the child has turned since the last call.
    pub(super) fn network_has_turned(&mut self) -> bool {
        let turns = self.content().turns.load(Ordering::Relaxed);
        std::mem::replace(&mut self.last_turns, turns) != turns
    }

    /// Gives the child the public ports, or tells it why there are none.
    ///
    /// Windows puts each socket into the child right here. If the child does not take it, nobody can
    /// close it any more: it would listen for ever and answer nobody. So this fails then, and the child
    /// has to go.
    pub(super) fn hand_over(&self, door: &Door, child: u32) -> ResultType<()> {
        if door.state() != DoorState::Open {
            self.require_everything_taken()?;
            self.tell(door);
            return Ok(());
        }
        self.hand_over_sockets(door.listeners().map(|listener| listener.as_raw_socket()), child)
    }

    /// Only a server on trial gets this.
    pub(super) fn hand_over_connection(&self, connection: &TcpStream, child: u32) -> ResultType<()> {
        self.hand_over_sockets(std::iter::once(connection.as_raw_socket()), child)
    }

    /// Before the child starts.
    pub(super) fn begin_trial(&self) {
        self.content().is_on_trial.store(1, Ordering::Release);
        // So it counts its turns without a password, too.
        self.content().door.store(DOOR_NO_PASSWORD, Ordering::Release);
    }

    pub(super) fn network_has_ever_turned(&self) -> bool {
        self.content().turns.load(Ordering::Relaxed) != 0
    }

    fn require_everything_taken(&self) -> ResultType<u32> {
        let content = self.content();
        let count = content.handed_over.load(Ordering::Relaxed);
        if content.taken.load(Ordering::Acquire) != count {
            return Err(anyhow!("the server child has not taken the former sockets"));
        }
        Ok(count)
    }

    fn hand_over_sockets(&self, given: impl Iterator<Item = u64>, child: u32) -> ResultType<()> {
        let count = self.require_everything_taken()?;
        let content = self.content();
        let sockets = unsafe { &mut *content.sockets.get() };
        sockets.count = 0;
        for (socket, info) in given.zip(&mut sockets.info) {
            if unsafe { WSADuplicateSocketW(SOCKET(socket as usize), child, info) } != 0 {
                return Err(anyhow!(
                    "could not give the server child a socket: {}",
                    io::Error::last_os_error()
                ));
            }
            sockets.count += 1;
        }
        content.handed_over.store(count.wrapping_add(1), Ordering::Release);
        content.door.store(DOOR_HANDED_OVER, Ordering::Release);
        Ok(())
    }

    /// The ports on which somebody has proved the password since the last call, and with what he came.
    pub(super) fn take_logins(&self) -> impl Iterator<Item = (u16, Family)> + '_ {
        let logins = self.content().logins.iter().zip(Family::BOTH);
        logins.filter_map(|(login, family)| {
            let port = u16::try_from(login.swap(0, Ordering::Relaxed)).ok()?;
            (port != 0).then_some((port, family))
        })
    }

    /// The Windows session that a viewer has chosen since the last call.
    pub(super) fn take_session(&self) -> Option<u32> {
        self.content().session.swap(0, Ordering::Relaxed).checked_sub(1)
    }

    pub(super) fn tell_settings(&self, stored: u32) {
        self.content().settings.store(stored, Ordering::Release);
    }

    /// Tells a child without the port why it has none.
    pub(super) fn tell(&self, door: &Door) {
        let state = match door.state() {
            // The child will be replaced by one that gets the port.
            DoorState::Open => return,
            DoorState::NoPassword => DOOR_NO_PASSWORD,
            DoorState::Unavailable => DOOR_UNAVAILABLE,
        };
        self.content().door.store(state, Ordering::Release);
    }
}

impl Drop for ServerPage {
    fn drop(&mut self) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.content as _,
        };
        if let Err(err) = unsafe { UnmapViewOfFile(view) } {
            log::error!("Could not unmap the page of a server child: {err}");
        }
    }
}

/// Takes the page over at the very start of the child, before it starts any other process that could
/// inherit the handle.
pub(super) fn adopt_page() {
    page_from_service();
}

/// The side of the child. There is no log file yet at the first call.
fn page_from_service() -> Option<&'static Content> {
    static PAGE: OnceLock<Option<&'static Content>> = OnceLock::new();
    *PAGE.get_or_init(|| {
        if !crate::common::is_service_owned_server_process() {
            return None;
        }
        let handle = std::env::var(ipc::WINDOWS_SERVICE_PAGE_ENV)
            .ok()
            .and_then(|handle| handle.parse::<usize>().ok());
        let Some(handle) = handle else {
            Config::report_windows_event("The service shares no page with its server process");
            return None;
        };
        let handle = HANDLE(handle as _);
        let content = map(handle);
        unsafe { CloseHandle(handle) }.ok();
        // The view stays until this process ends.
        content
            .map(|content| unsafe { &*content })
            .map_err(|err| Config::report_windows_event(&err.to_string()))
            .ok()
    })
}

/// Tells the service that the network runtime of its child turns, and that it `serves` the public
/// port. The service replaces a child that does not say so for a minute, because nobody can connect
/// to it. That includes one that has the port and does not take it, for example because it could
/// not read the password. Where there is no port to serve, turning is enough.
pub(crate) fn note_network_turn(serves: bool) {
    if let Some(page) = page_from_service() {
        let door = page.door.load(Ordering::Relaxed);
        if serves || matches!(door, DOOR_NO_PASSWORD | DOOR_UNAVAILABLE) {
            page.turns.fetch_add(1, Ordering::Relaxed);
        }
        follow_settings(page);
    }
}

/// An administrator tells the service what he changes, so the service says when to read it again.
fn follow_settings(page: &Content) {
    static READ: AtomicU32 = AtomicU32::new(0);
    let stored = page.settings.load(Ordering::Acquire);
    if READ.swap(stored, Ordering::AcqRel) != stored {
        // Reading a file can take its time, and the network must not wait for it.
        std::thread::spawn(ipc::windows_settings::read_again);
    }
}

/// Tells the service that somebody has proved the password on `port`.
pub(crate) fn note_login(port: u16, family: Family) {
    if let Some(page) = page_from_service() {
        page.logins[family as usize].store(port.into(), Ordering::Relaxed);
    }
}

/// Asks the service to serve another Windows session. It ends this process for that.
pub(crate) fn ask_for_session(session_id: u32) {
    if let Some(page) = page_from_service() {
        page.session.store(session_id.wrapping_add(1), Ordering::Relaxed);
    }
}

/// The public ports that the service holds open. This process never opens them itself.
///
/// The sockets stay here when the caller drops what it got, because they are given only once. While a
/// new password is on its way, the caller has none and takes no connections, but they can wait.
pub(crate) async fn take_public_ports() -> io::Result<Vec<tokio::net::TcpListener>> {
    let error = |kind, text: &str| Err(io::Error::new(kind, text));
    let Some(page) = page_from_service() else {
        return error(io::ErrorKind::NotFound, "the service shares no page with this server");
    };
    // The service decides right after it has started this process.
    for _ in 0..50 {
        if page.door.load(Ordering::Acquire) != DOOR_UNDECIDED {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(sockets) = take_sockets(page)? {
        *held = sockets.into_iter().map(TcpListener::from).collect();
    }
    if held.is_empty() {
        return match page.door.load(Ordering::Acquire) {
            DOOR_UNAVAILABLE => {
                error(io::ErrorKind::AddrInUse, "the service cannot open the port")
            }
            _ => error(io::ErrorKind::NotFound, "the service has not opened the port"),
        };
    }
    held.iter()
        .map(|socket| {
            let listener = socket.try_clone()?;
            listener.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(listener)
        })
        .collect()
}

/// The sockets that this child has taken last.
static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());

/// Whether the service has given this child other ports since.
pub(crate) fn has_other_public_ports() -> bool {
    page_from_service().is_some_and(|page| {
        page.handed_over.load(Ordering::Acquire) != page.taken.load(Ordering::Relaxed)
    })
}

/// Whether this server only serves the trial of its version. Nobody else reaches it then, so it opens nothing.
pub(crate) fn is_on_trial() -> bool {
    page_from_service().is_some_and(|page| page.is_on_trial.load(Ordering::Acquire) != 0)
}

/// The next connection of the trial.
pub(crate) async fn take_connection() -> io::Result<TcpStream> {
    let Some(page) = page_from_service() else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the trial shares no page with this server"));
    };
    loop {
        if let Some(socket) = take_sockets(page)?.and_then(|sockets| sockets.into_iter().next()) {
            return Ok(TcpStream::from(socket));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What this process has been given since the last call.
fn take_sockets(page: &Content) -> io::Result<Option<Vec<OwnedSocket>>> {
    let count = page.handed_over.load(Ordering::Acquire);
    if page.taken.load(Ordering::Relaxed) == count {
        return Ok(None);
    }
    let sockets = unsafe { &*page.sockets.get() };
    let given = sockets.info.iter().take(sockets.count as usize);
    let taken = given.map(open_handed_over).collect::<io::Result<_>>()?;
    page.taken.store(count, Ordering::Release);
    Ok(Some(taken))
}

fn open_handed_over(info: &WSAPROTOCOL_INFOW) -> io::Result<OwnedSocket> {
    let started = unsafe { WSAStartup(0x0202, &mut WSADATA::default()) };
    if started != 0 {
        return Err(io::Error::from_raw_os_error(started));
    }
    let socket = unsafe {
        WSASocketW(
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            Some(info),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    }
    .map_err(|_| io::Error::last_os_error())?;
    Ok(unsafe { OwnedSocket::from_raw_socket(socket.0 as _) })
}
