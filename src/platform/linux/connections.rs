//! The connections of the public port, on their way from the root service to its child.
//!
//! Only root has the listening socket. Whoever has a copy of it can accept from the same queue, for as
//! long as he likes: after a change of the password, beside the next child and as another user. So root
//! accepts each connection, reads nothing from it, and passes it on. A child gets nothing but the
//! connections that are meant for it.

use super::descriptors::{receive, send, wait, Question};
use super::service_child::locked;
use crate::direct_service::{door::DoorState, pause_after_accept_error};
use hbb_common::{
    anyhow::anyhow,
    libc::{self, POLLIN, POLLOUT},
    log,
    tokio::{
        self,
        io::{unix::AsyncFd, Interest},
    },
    ResultType,
};
use socket2::{Domain, Socket, Type};
use std::{
    io::{self, Read as _, Write as _},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd as _, BorrowedFd},
        unix::{net::UnixStream, thread::JoinHandleExt as _},
    },
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const QUESTION: u8 = 0;
const CONNECTION: u8 = 1;
/// So many bytes hold some seventy connections that the child has not taken yet. If it is further
/// behind, the others wait in the queue of the kernel, where the next child finds them.
const ON_THE_WAY: usize = 32 * 1024;

/// Root's end of the way to one child.
pub(super) struct Channel(Socket);

impl Channel {
    /// Gives the child behind `link` the other end.
    pub(super) fn to_child(link: BorrowedFd) -> io::Result<Self> {
        let (mine, of_the_child) =
            Socket::pair(Domain::UNIX, Type::from(libc::SOCK_SEQPACKET), None)?;
        mine.shutdown(Shutdown::Read)?;
        mine.set_nonblocking(true)?;
        mine.set_send_buffer_size(ON_THE_WAY)?;
        of_the_child.set_nonblocking(true)?;
        send(link, &[0], Some(of_the_child.as_fd()))?;
        Ok(Self(mine))
    }

    fn pass(&self, connection: &TcpStream) -> io::Result<()> {
        send(self.0.as_fd(), &[CONNECTION], Some(connection.as_fd()))
    }

    /// The child answers this when it has taken all connections that came before. In a flood the way
    /// is full most of the time, so this waits a moment for its turn.
    pub(super) fn ask(&self) -> io::Result<Question> {
        const LIMIT: Duration = Duration::from_millis(200);
        let (question, of_the_child) = Question::new()?;
        let began = Instant::now();
        loop {
            match send(self.0.as_fd(), &[QUESTION], Some(of_the_child.as_fd())) {
                Ok(()) => return Ok(question),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock && began.elapsed() < LIMIT => {
                    wait([(self.0.as_fd(), POLLOUT)], Some(LIMIT / 10));
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// The child takes what is on its way and gets nothing else. The others wait for the next one.
    pub(super) fn close(&self) {
        self.0.shutdown(Shutdown::Write).ok();
    }
}

#[derive(Clone, Default)]
struct Desk {
    /// One for each public port.
    listeners: Vec<Arc<TcpListener>>,
    child: Option<Arc<Channel>>,
}

/// The thread of the root service that accepts the connections.
pub(super) struct Reception {
    desk: Arc<Mutex<Desk>>,
    wake: UnixStream,
    thread: JoinHandle<()>,
}

/// Nobody else uses this signal here, and where nothing handles it, it does nothing.
const INTERRUPTION: libc::c_int = libc::SIGURG;

extern "C" fn only_interrupt(_: libc::c_int) {}

fn allow_interruptions() -> io::Result<()> {
    let handler: extern "C" fn(libc::c_int) = only_interrupt;
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as libc::sighandler_t;
    match unsafe { libc::sigaction(INTERRUPTION, &action, std::ptr::null_mut()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn interrupt(thread: &JoinHandle<()>) {
    // As long as nobody has joined the thread, its number belongs to it.
    unsafe { libc::pthread_kill(thread.as_pthread_t(), INTERRUPTION) };
}

impl Reception {
    pub(super) fn new() -> io::Result<Self> {
        let desk = Arc::new(Mutex::new(Desk::default()));
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        allow_interruptions()?;
        let thread = std::thread::Builder::new()
            .name("rustdesk-reception".to_owned())
            .spawn({
                let desk = Arc::clone(&desk);
                move || receive_visitors(&desk, &woken)
            })?;
        Ok(Self { desk, wake, thread })
    }

    /// In every round of the service. When root closes its copy of a connection, the one of the child
    /// may be closed already. Then the kernel lets root wait for as long as the child has chosen
    /// (SO_LINGER), also when the next child is there. Only a signal ends that.
    pub(super) fn go_on(&self) {
        interrupt(&self.thread);
    }

    /// Accept from these ports from now on. There are two at most.
    pub(super) fn open(&self, listeners: Vec<Arc<TcpListener>>) -> io::Result<()> {
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        self.change(|desk| desk.listeners = listeners);
        Ok(())
    }

    pub(super) fn serve_with(&self, child: &Arc<Channel>) {
        self.change(|desk| desk.child = Some(Arc::clone(child)));
    }

    fn change(&self, change: impl FnOnce(&mut Desk)) {
        change(&mut locked(&self.desk));
        // If this fails, there is enough to wake the thread already.
        (&self.wake).write(&[1]).ok();
    }
}

/// Holds one connection at most. Without a child, or with one that is behind, it accepts none.
fn receive_visitors(desk: &Mutex<Desk>, woken: &UnixStream) {
    let mut held = None;
    let mut failures = 0;
    let mut turn = 0;
    loop {
        let Desk { listeners, child } = locked(desk).clone();
        let (Some(first), Some(child)) = (listeners.first(), child) else {
            if listeners.is_empty() {
                held = None;
            }
            drop(listeners);
            wait([(woken.as_fd(), POLLIN)], None);
            if !goes_on(woken) {
                return;
            }
            continue;
        };
        let second = listeners.last().unwrap_or(first);
        let sockets = match &held {
            None => match accept_in_turn([first, second], &mut turn) {
                Ok(connection) => {
                    failures = 0;
                    held = Some(connection);
                    continue;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    [first, second].map(|listener| (listener.as_fd(), POLLIN))
                }
                Err(err) => {
                    crate::server::note_accept_error(&err);
                    if let Some(pause) = pause_after_accept_error(&err, &mut failures) {
                        std::thread::sleep(pause);
                    }
                    continue;
                }
            },
            Some(connection) => match child.pass(connection) {
                Ok(()) => {
                    held = None;
                    continue;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    [(child.0.as_fd(), POLLOUT); 2]
                }
                Err(err) if has_ended(&err) => {
                    forget(desk, &child);
                    continue;
                }
                Err(err) => {
                    log::debug!("A connection cannot be passed on yet: {err}");
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            },
        };
        let [one, other] = sockets;
        let of_the_child = (child.0.as_fd(), 0);
        let [_, _, _, of_the_child] =
            wait([(woken.as_fd(), POLLIN), one, other, of_the_child], None);
        if of_the_child != 0 {
            forget(desk, &child);
        }
        if !goes_on(woken) {
            return;
        }
    }
}

/// Whoever floods one port does not keep the others waiting at the other one.
fn accept_in_turn(listeners: [&Arc<TcpListener>; 2], turn: &mut usize) -> io::Result<TcpStream> {
    *turn ^= 1;
    match listeners[*turn].accept() {
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => listeners[*turn ^ 1].accept(),
        accepted => accepted,
    }
    .map(|(connection, _)| connection)
}

fn goes_on(woken: &UnixStream) -> bool {
    let mut woken = woken;
    !matches!(woken.read(&mut [0; 64]), Ok(0))
}

fn has_ended(err: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionRefused, ConnectionReset, NotConnected};
    matches!(
        err.kind(),
        BrokenPipe | ConnectionRefused | ConnectionReset | NotConnected
    )
}

fn forget(desk: &Mutex<Desk>, child: &Arc<Channel>) {
    let mut desk = locked(desk);
    if desk.child.as_ref().is_some_and(|now| Arc::ptr_eq(now, child)) {
        desk.child = None;
    }
}

static CHANNEL: OnceLock<Arc<Socket>> = OnceLock::new();
static PORT_STATE: AtomicU8 = AtomicU8::new(DoorState::NoPassword as u8);

/// In the child, once.
pub(super) fn take_channel(link: BorrowedFd) -> ResultType<()> {
    let channel = receive(link)?
        .and_then(|(_, descriptor)| descriptor)
        .ok_or_else(|| anyhow!("The service passed no way for the connections"))?;
    CHANNEL
        .set(Arc::new(channel.into()))
        .map_err(|_| anyhow!("The way for the connections was passed twice"))
}

/// In the child: how it is with the public port.
pub(super) fn note_port_state(state: DoorState) {
    PORT_STATE.store(state as u8, Ordering::Relaxed);
}

/// In the child: the connections that the service has accepted for it.
pub(crate) struct Passed(AsyncFd<Arc<Socket>>);

impl Passed {
    /// Says why there are none, if the service could not open the port.
    pub(crate) async fn open() -> io::Result<Self> {
        let is = |state| PORT_STATE.load(Ordering::Relaxed) == state as u8;
        // The first password arrives here a moment before the port that the service opens for it.
        for _ in 0..20 {
            if !is(DoorState::NoPassword) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if is(DoorState::Unavailable) {
            let text = "the service cannot open the port";
            return Err(io::Error::new(io::ErrorKind::AddrInUse, text));
        }
        match CHANNEL.get() {
            Some(channel) if is(DoorState::Open) => {
                let channel = Arc::clone(channel);
                Ok(Self(AsyncFd::with_interest(channel, Interest::READABLE)?))
            }
            _ => {
                let text = "the service has not opened the port";
                Err(io::Error::new(io::ErrorKind::NotFound, text))
            }
        }
    }

    pub(crate) async fn accept(&self) -> io::Result<(tokio::net::TcpStream, SocketAddr)> {
        loop {
            let mut ready = self.0.readable().await?;
            let Ok(received) = ready.try_io(|channel| receive(channel.get_ref().as_fd())) else {
                continue;
            };
            match received? {
                Some((CONNECTION, Some(connection))) => {
                    let connection = TcpStream::from(connection);
                    // Who has left already has no address any more.
                    let Ok(address) = connection.peer_addr() else {
                        continue;
                    };
                    connection.set_nonblocking(true)?;
                    return Ok((tokio::net::TcpStream::from_std(connection)?, address));
                }
                // The answer to a question is that it is closed here.
                Some(_) => {}
                // This process has to end, and the next one gets the others.
                None => std::future::pending().await,
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hbb_common::tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };

    const MOMENT: Duration = Duration::from_millis(300);

    fn child() -> (Arc<Channel>, Passed) {
        let (service, link) = UnixStream::pair().unwrap();
        let channel = Arc::new(Channel::to_child(service.as_fd()).unwrap());
        let (_, end) = receive(link.as_fd()).unwrap().unwrap();
        let end = Arc::new(Socket::from(end.unwrap()));
        let passed = Passed(AsyncFd::with_interest(end, Interest::READABLE).unwrap());
        (channel, passed)
    }

    fn open_port() -> (Arc<TcpListener>, SocketAddr) {
        let any = ([127, 0, 0, 1], 0).into();
        let bound = hbb_common::tcp::bind_listener(any, |_| Ok(())).unwrap();
        let listener = crate::direct_service::door::listen(bound).unwrap();
        let address = listener.local_addr().unwrap();
        (Arc::new(listener), address)
    }

    /// The way that every connection takes in an installed service.
    pub(crate) struct Service {
        _reception: Reception,
        _channel: Arc<Channel>,
    }

    pub(crate) fn serve(listener: TcpListener) -> (Service, Passed) {
        let reception = Reception::new().unwrap();
        let (channel, passed) = child();
        reception.open(vec![Arc::new(listener)]).unwrap();
        reception.serve_with(&channel);
        let service = Service {
            _reception: reception,
            _channel: channel,
        };
        (service, passed)
    }

    async fn visitor(address: SocketAddr, name: u32) -> TcpStream {
        let mut visitor = TcpStream::connect(address).await.unwrap();
        visitor.write_u32(name).await.unwrap();
        visitor
    }

    async fn next_name(passed: &Passed) -> Option<u32> {
        let (mut connection, from) = timeout(MOMENT, passed.accept()).await.ok()?.unwrap();
        assert!(from.ip().is_loopback());
        Some(connection.read_u32().await.unwrap())
    }

    #[tokio::test]
    async fn whoever_comes_between_two_children_is_served_by_the_next() {
        let reception = Reception::new().unwrap();
        let (listener, address) = open_port();
        reception.open(vec![Arc::clone(&listener)]).unwrap();
        let mut visitors = vec![visitor(address, 1).await];

        let (channel, first) = child();
        reception.serve_with(&channel);
        assert_eq!(next_name(&first).await, Some(1));

        // It is told to end and still runs. What comes now is not for it.
        channel.close();
        visitors.push(visitor(address, 2).await);
        assert_eq!(next_name(&first).await, None);
        drop(first);
        visitors.push(visitor(address, 3).await);

        let (channel, second) = child();
        reception.serve_with(&channel);
        assert_eq!(next_name(&second).await, Some(2));
        assert_eq!(next_name(&second).await, Some(3));

        // One that dies without a word.
        drop(second);
        visitors.push(visitor(address, 4).await);
        let (channel, third) = child();
        reception.serve_with(&channel);
        assert_eq!(next_name(&third).await, Some(4));

        // One that leaves at once is no error, and nobody has to wait for it.
        let gone = TcpStream::connect(address).await.unwrap();
        gone.set_linger(Some(Duration::ZERO)).unwrap();
        drop(gone);
        visitors.push(visitor(address, 6).await);
        assert_eq!(next_name(&third).await, Some(6));

        // Without a password the port is closed, and then open again.
        reception.open(vec![]).unwrap();
        drop(listener);
        tokio::time::sleep(MOMENT).await;
        assert!(TcpStream::connect(address).await.is_err());
        let (listener, address) = open_port();
        reception.open(vec![Arc::clone(&listener)]).unwrap();
        visitors.push(visitor(address, 5).await);
        assert_eq!(next_name(&third).await, Some(5));
    }

    #[tokio::test]
    async fn two_ports_are_served_in_turn() {
        let reception = Reception::new().unwrap();
        let (new, new_address) = open_port();
        let (former, former_address) = open_port();
        // They wait before anybody accepts them, most of them at one port.
        let mut visitors = Vec::new();
        for name in 0..20 {
            visitors.push(visitor(former_address, name).await);
        }
        visitors.push(visitor(new_address, 100).await);
        visitors.push(visitor(new_address, 101).await);
        reception.open(vec![new, former]).unwrap();
        let (channel, passed) = child();
        reception.serve_with(&channel);
        let mut names = Vec::new();
        while let Some(name) = next_name(&passed).await {
            names.push(name);
        }
        assert_eq!(names.len(), 22);
        assert!(names[..4].contains(&100) && names[..4].contains(&101), "{names:?}");
        // It sleeps now, and both ports wake it.
        for (address, name) in [(new_address, 200), (former_address, 201)] {
            visitors.push(visitor(address, name).await);
            assert_eq!(next_name(&passed).await, Some(name));
        }
    }

    #[test]
    fn a_child_cannot_let_root_wait_for_a_connection() {
        allow_interruptions().unwrap();
        let (listener, address) = open_port();
        let _visitor = std::net::TcpStream::connect(address).unwrap();
        let (mut connection, _) = listener.accept().unwrap();
        // What the child can do before root closes its copy. The visitor reads nothing.
        connection.set_nonblocking(true).unwrap();
        while connection.write(&[0; 65536]).is_ok() {}
        let an_hour = Some(Duration::from_secs(3600));
        socket2::SockRef::from(&connection).set_linger(an_hour).unwrap();
        let root = std::thread::spawn(move || drop(connection));
        std::thread::sleep(MOMENT);
        assert!(!root.is_finished(), "this kernel lets nobody wait");
        interrupt(&root);
        std::thread::sleep(MOMENT);
        assert!(root.is_finished());
    }

    #[tokio::test]
    async fn a_child_cannot_leave_anything_with_root() {
        let (_channel, passed) = child();
        assert!(send(passed.0.get_ref().as_fd(), &[0], None).is_err());
        let (_question, of_the_child) = Question::new().unwrap();
        assert!(send(of_the_child.as_fd(), &[0], None).is_err());
    }

    #[tokio::test]
    async fn a_child_that_is_behind_leaves_the_others_in_the_queue() {
        const VISITORS: u32 = 1000;
        let (listener, address) = open_port();
        let (service, slow) = serve(listener.try_clone().unwrap());
        let mut visitors = Vec::new();
        for name in 0..VISITORS {
            visitors.push(visitor(address, name).await);
        }
        tokio::time::sleep(MOMENT).await;
        // Some are on the way, root holds one, and the rest has not been accepted by anybody.
        let mut left = Vec::new();
        while let Ok((connection, _)) = listener.accept() {
            left.push(connection);
        }
        assert!((800..999).contains(&left.len()), "{} are left", left.len());

        let question = service._channel.ask();
        assert_eq!(question.err().unwrap().kind(), io::ErrorKind::WouldBlock);
        for name in 0..VISITORS - left.len() as u32 {
            assert_eq!(next_name(&slow).await, Some(name));
        }
        let question = service._channel.ask().unwrap();
        assert!(!question.is_answered_within(MOMENT));
        assert_eq!(next_name(&slow).await, None);
        assert!(question.is_answered_within(Duration::ZERO));
    }
}
