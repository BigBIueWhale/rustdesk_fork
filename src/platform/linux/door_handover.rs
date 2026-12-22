//! How the server child gets the public port that the service holds open.
//!
//! The service sends the socket through the link between the two, together with a state. At the
//! start it also sends one end of a pair, on which the child notes that it serves. Neither has a
//! name, and no other process of the user gets one of them.

use super::service_child::locked;
use crate::direct_service::door::{self, Door, DoorState};
use hbb_common::{anyhow::anyhow, libc, tokio, ResultType};
use std::{
    io::{self, Read as _, Write as _},
    mem::{size_of, size_of_val, zeroed},
    net::TcpListener,
    os::{
        fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// Room for the header and one descriptor, aligned like the header.
type Control = [u64; 3];
const DESCRIPTOR_BYTES: libc::c_uint = size_of::<RawFd>() as _;

fn with_message<T>(
    byte: &mut u8,
    control: &mut Control,
    use_it: impl FnOnce(&mut libc::msghdr) -> T,
) -> T {
    let mut data = libc::iovec {
        iov_base: (byte as *mut u8).cast(),
        iov_len: 1,
    };
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &mut data;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(control) as _;
    use_it(&mut message)
}

/// Sends one byte, and a descriptor with it.
fn send(link: &UnixStream, mut byte: u8, descriptor: Option<BorrowedFd>) -> io::Result<()> {
    let sent = with_message(&mut byte, &mut [0; 3], |message| unsafe {
        if let Some(descriptor) = descriptor {
            message.msg_controllen = libc::CMSG_SPACE(DESCRIPTOR_BYTES) as _;
            let header = libc::CMSG_FIRSTHDR(message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(DESCRIPTOR_BYTES) as _;
            let place = libc::CMSG_DATA(header).cast::<RawFd>();
            place.write_unaligned(descriptor.as_raw_fd());
        } else {
            message.msg_controllen = 0;
        }
        libc::sendmsg(link.as_raw_fd(), message, libc::MSG_NOSIGNAL)
    });
    match sent {
        1 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn receive(link: &UnixStream) -> io::Result<(u8, Option<OwnedFd>)> {
    let mut byte = 0;
    let descriptor = with_message(&mut byte, &mut [0; 3], |message| unsafe {
        loop {
            match libc::recvmsg(link.as_raw_fd(), message, libc::MSG_CMSG_CLOEXEC) {
                1 => break,
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                _ => {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                }
            }
        }
        let header = libc::CMSG_FIRSTHDR(message);
        let has_descriptor = !header.is_null()
            && (*header).cmsg_level == libc::SOL_SOCKET
            && (*header).cmsg_type == libc::SCM_RIGHTS
            && (*header).cmsg_len as usize >= libc::CMSG_LEN(DESCRIPTOR_BYTES) as usize;
        Ok(has_descriptor.then(|| {
            let place = libc::CMSG_DATA(header).cast::<RawFd>();
            OwnedFd::from_raw_fd(place.read_unaligned())
        }))
    })?;
    Ok((byte, descriptor))
}

/// One end of a pair, on which the child writes a byte for each turn of its network. The service
/// never waits on its own end, whatever a child does with the other one.
pub(super) struct Heartbeat(UnixStream);

impl Heartbeat {
    /// Gives the child behind `link` the other end.
    pub(super) fn with(link: &UnixStream) -> io::Result<Self> {
        let (service, child) = UnixStream::pair()?;
        service.set_nonblocking(true)?;
        child.set_nonblocking(true)?;
        send(link, 0, Some(child.as_fd()))?;
        Ok(Self(service))
    }

    fn of_service(link: &UnixStream) -> ResultType<Self> {
        let (_, descriptor) = receive(link)?;
        let descriptor = descriptor.ok_or_else(|| anyhow!("The service asks for no heartbeat"))?;
        Ok(Self(descriptor.into()))
    }

    /// Whether the child has noted anything since the last call.
    pub(super) fn has_turned(&self) -> bool {
        // The kernel keeps a few hundred of these bytes at most, so this takes all of them.
        matches!((&self.0).read(&mut [0; 4096]), Ok(1..))
    }

    fn note(&self) {
        // This fails when the service has not looked for a while, and then there are enough.
        (&self.0).write(&[1]).ok();
    }
}

const UNCHANGED: u8 = 0;

/// In the service, before every state: how it is with the public port, or that nothing changed.
pub(super) fn tell(link: &UnixStream, door: Option<&Door>) -> io::Result<()> {
    match door {
        Some(door) => {
            let listener = door.listener().map(|listener| listener.as_fd());
            send(link, door.state() as u8, listener)
        }
        None => send(link, UNCHANGED, None),
    }
}

/// What the service has told this child.
struct PublicPort {
    state: DoorState,
    listener: Option<TcpListener>,
}

/// Waits for the next word of the service, which is `None` if nothing changed.
fn receive_port(link: &UnixStream) -> ResultType<Option<PublicPort>> {
    let (state, descriptor) = receive(link)?;
    if state == UNCHANGED {
        return Ok(None);
    }
    Ok(Some(PublicPort {
        state: DoorState::from_number(state.into())
            .ok_or_else(|| anyhow!("The service told an unknown state of the public port"))?,
        listener: descriptor.map(TcpListener::from),
    }))
}

static HEARTBEAT: OnceLock<Heartbeat> = OnceLock::new();
static PUBLIC_PORT: Mutex<PublicPort> = Mutex::new(PublicPort {
    state: DoorState::NoPassword,
    listener: None,
});

/// In the child, once.
pub(super) fn take_heartbeat(link: &UnixStream) -> ResultType<()> {
    HEARTBEAT
        .set(Heartbeat::of_service(link)?)
        .map_err(|_| anyhow!("The heartbeat was passed twice"))
}

/// In the child, before every state.
pub(super) fn hear(link: &UnixStream) -> ResultType<()> {
    // The service can be silent for days, so nothing is locked while this waits.
    if let Some(port) = receive_port(link)? {
        *locked(&PUBLIC_PORT) = port;
    }
    Ok(())
}

/// Tells the service that the network runtime of its child turns, and that it `serves` the public
/// port. See `door::is_sign_of_life`.
pub(crate) fn note_network_turn(serves: bool) {
    if let Some(heartbeat) = HEARTBEAT.get() {
        if door::is_sign_of_life(serves, locked(&PUBLIC_PORT).state) {
            heartbeat.note();
        }
    }
}

/// The public port that the service holds open. This process never opens it itself.
pub(crate) async fn take_public_port() -> io::Result<tokio::net::TcpListener> {
    // The first password arrives here a moment before the port that the service opens for it.
    for _ in 0..20 {
        if locked(&PUBLIC_PORT).state != DoorState::NoPassword {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let port = locked(&PUBLIC_PORT);
    door::serve(port.state, port.listener.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };
    use std::time::Instant;

    fn open() -> io::Result<TcpListener> {
        let address = ([127, 0, 0, 1], 0).into();
        let bound = hbb_common::tcp::bind_listener(address, |_| Ok(()))?;
        door::listen(&bound)?;
        Ok(bound)
    }

    #[tokio::test]
    async fn the_next_child_serves_who_came_while_there_was_none() {
        let mut door = Door::default();
        door.follow(true, Instant::now(), open);
        let address = door.listener().unwrap().local_addr().unwrap();
        let mut owner = None;
        for child in 0..3u8 {
            let (service, link) = UnixStream::pair().unwrap();
            // What the service writes before and after stays where it is.
            (&service).write_all(b"secret").unwrap();
            tell(&service, Some(&door)).unwrap();
            (&service).write_all(b"state").unwrap();
            let mut secret = [0; 6];
            (&link).read_exact(&mut secret).unwrap();
            let port = receive_port(&link).unwrap().unwrap();
            let mut state = [0; 5];
            (&link).read_exact(&mut state).unwrap();
            assert_eq!((&secret, &state), (b"secret", b"state"));

            let listener = door::serve(port.state, port.listener.as_ref()).unwrap();
            if owner.is_some() {
                let (mut served, _) = listener.accept().await.unwrap();
                assert_eq!(served.read_u8().await.unwrap(), child);
            }
            drop((listener, port));
            let mut next = TcpStream::connect(address).await.unwrap();
            next.write_u8(child + 1).await.unwrap();
            owner = Some(next);
        }
    }

    #[test]
    fn a_child_without_the_port_knows_why() {
        let (service, link) = UnixStream::pair().unwrap();
        let mut door = Door::default();
        for (is_wanted, expected) in [
            (false, DoorState::NoPassword),
            (true, DoorState::Unavailable),
        ] {
            door.follow(is_wanted, Instant::now(), || {
                Err(io::ErrorKind::AddrInUse.into())
            });
            tell(&service, Some(&door)).unwrap();
            let port = receive_port(&link).unwrap().unwrap();
            assert_eq!(port.state, expected);
            assert!(port.listener.is_none());
        }
        tell(&service, None).unwrap();
        assert!(receive_port(&link).unwrap().is_none());
        (&service).write_all(&[77]).unwrap();
        assert!(receive_port(&link).is_err());
        drop(service);
        assert!(receive_port(&link).is_err());
    }

    #[test]
    fn a_child_that_beats_or_not_makes_nobody_wait() {
        let (service, link) = UnixStream::pair().unwrap();
        let heartbeat = Heartbeat::with(&service).unwrap();
        let of_the_child = Heartbeat::of_service(&link).unwrap();
        for _ in 0..3 {
            assert!(!heartbeat.has_turned());
            for _ in 0..10_000 {
                of_the_child.note();
            }
            assert!(heartbeat.has_turned());
        }
        // Whatever a child does with its end, the one of the service is another one.
        of_the_child.0.set_nonblocking(false).unwrap();
        assert!(!heartbeat.has_turned());
        drop(of_the_child);
        assert!(!heartbeat.has_turned());
    }
}
