//! How long the owner needs while strangers flood the listener over real sockets.
//!
//! The whole flood runs in this process, so it competes with the listener for the same processors.
//! On Linux the connections go through the same thread as in the root service.
//! The strangers have thousands of addresses in 127.0.0.0/8 and the owner another one at every attempt.
//! Or they all share one with him, as behind the same router. Then his viewer has a ticket.
//! Or they have seen this ticket on the line and use it, too: all of them, or a few in each second that
//! go ahead of the others with it, while the others have one place each and prove nothing.

use super::{super::guesses, *};
use hbb_common::{
    config::Config,
    cpace::{run_initiator_with_ticket, Ticket},
    libc,
    message_proto::{cpace::Union, Cpace, CpaceStep1, CpaceStep3},
    protobuf::Message as _,
    sodiumoxide::base64,
    tcp::FramedStream,
    tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpSocket, TcpStream},
    },
};
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicU64, Ordering},
};

const ADDRESSES: u32 = 5_000;
/// Longer than this nobody waits for a login.
const TOO_LONG: Duration = Duration::from_secs(40);
/// With two for each address there are more than the listener holds, so many come back all the time.
const CONNECTIONS: u32 = 2 * ADDRESSES;

#[derive(Clone, Copy)]
enum Attack {
    /// Connect and say nothing.
    Silence,
    /// Send one byte of the first message every second.
    Drip,
    /// Send a valid first message and never the proof.
    Greeting,
    /// Try a wrong password. It takes no computation, and nobody waits for the pause to end.
    Guess,
    /// Connect and leave.
    Churn,
}

/// A valid first message. Whoever sends one needs neither the password nor any computation.
fn greeting(ticket: Option<Ticket>) -> Vec<u8> {
    message(Union::Step1(CpaceStep1 {
        ticket: ticket.map_or(Vec::new(), |ticket| ticket.to_vec()).into(),
        sid_a: vec![7; 16].into(),
        ad_a: b"viewer".to_vec().into(),
        ..Default::default()
    }))
}

#[allow(dead_code)]
#[path = "../../libs/portable/src/viewer.rs"]
mod setup;

#[test]
fn setup_greets_like_a_viewer() {
    assert_eq!(greeting(None), setup::GREETING);
}

/// A proof that is well formed, because its point is the base point of ristretto255, and wrong.
fn wrong_proof() -> Vec<u8> {
    const POINT: [u8; 32] = *b"\xe2\xf2\xae\x0a\x6a\xbc\x4e\x71\xa8\x84\xa9\x61\xc5\x00\x51\x5f\
        \x58\xe3\x0b\x6a\xa5\x82\xdd\x8d\xb6\xa6\x59\x45\xe0\x8d\x2d\x76";
    message(Union::Step3(CpaceStep3 {
        ya: POINT.to_vec().into(),
        ta: vec![7; 64].into(),
        ..Default::default()
    }))
}

fn message(union: Union) -> Vec<u8> {
    let message = Cpace {
        union: Some(union),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap();
    let length = message.len() << 2;
    // A header of one byte holds lengths up to 63, one of two bytes says so in its lowest bits.
    match u8::try_from(length) {
        Ok(header) => [vec![header], message].concat(),
        Err(_) => [(length as u16 | 1).to_le_bytes().to_vec(), message].concat(),
    }
}

async fn connect_from(address: Ipv4Addr, listener: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind((address, 0).into())?;
    let stream = socket.connect(listener).await?;
    // Leaves no closed connections behind, whose ports could run out.
    stream.set_linger(Some(Duration::ZERO))?;
    Ok(stream)
}

/// One stranger who comes back as soon as the listener has ended the connection.
async fn attack(attack: Attack, address: Ipv4Addr, listener: SocketAddr, greeting: Arc<Vec<u8>>) {
    loop {
        let Ok(mut stream) = connect_from(address, listener).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let mut sink = [0u8; 256];
        match attack {
            Attack::Churn => continue,
            Attack::Silence => {}
            Attack::Greeting => {
                stream.write_all(&greeting).await.ok();
            }
            Attack::Guess => {
                stream.write_all(&greeting).await.ok();
                if matches!(stream.read(&mut sink).await, Ok(1..)) {
                    stream.write_all(&wrong_proof()).await.ok();
                }
            }
            Attack::Drip => {
                for byte in &greeting[..greeting.len() - 1] {
                    if stream.write_all(&[*byte]).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        while matches!(stream.read(&mut sink).await, Ok(received) if received > 0) {}
    }
}

/// So many come with the ticket in each second. More would lose its precedence.
const SLOWLY: u64 = 15;

async fn come_slowly(listener: SocketAddr, greeting: Vec<u8>) {
    let mut ticks = tokio::time::interval(Duration::from_millis(1000 / SLOWLY));
    for index in 0.. {
        ticks.tick().await;
        let address = Ipv4Addr::from(0x7f30_0000 + index % ADDRESSES);
        let greeting = greeting.clone();
        tokio::spawn(async move {
            if let Ok(mut stream) = connect_from(address, listener).await {
                stream.write_all(&greeting).await.ok();
                let mut sink = [0u8; 256];
                while matches!(stream.read(&mut sink).await, Ok(received) if received > 0) {}
            }
        });
    }
}

/// The owner's viewer tries until it gets in, after 1, 2, 4 ... 30 seconds like `model.dart`.
/// `delay` is the round trip of its link.
async fn time_to_get_in(
    address: Ipv4Addr,
    listener: SocketAddr,
    delay: Duration,
    ticket: Option<Ticket>,
) -> (Duration, u32) {
    let started = Instant::now();
    let mut pause = 1;
    for attempt in 1.. {
        let connected =
            tokio::time::timeout(Duration::from_secs(5), connect_from(address, listener));
        if let Ok(Ok(mut stream)) = connected.await {
            // Everything that the listener says arrives a round trip later.
            let (near, mut far) = tokio::io::duplex(4096);
            let link = tokio::spawn(async move {
                let (mut from_listener, mut to_listener) = stream.split();
                let (mut from_viewer, mut to_viewer) = tokio::io::split(&mut far);
                let outward = tokio::io::copy(&mut from_viewer, &mut to_listener);
                let inward = async {
                    let mut buffer = [0u8; 256];
                    while let Ok(received @ 1..) = from_listener.read(&mut buffer).await {
                        tokio::time::sleep(delay).await;
                        to_viewer.write_all(&buffer[..received]).await?;
                    }
                    to_viewer.shutdown().await
                };
                tokio::select! { _ = outward => {}, _ = inward => {} }
            });
            let mut viewer = FramedStream::from(near, listener);
            let keyed = run_initiator_with_ticket(&mut viewer, &password(), ticket).await;
            drop(viewer);
            link.abort();
            if keyed.is_ok() {
                return (started.elapsed(), attempt);
            }
        }
        if started.elapsed() > TOO_LONG {
            return (started.elapsed(), attempt);
        }
        tokio::time::sleep(Duration::from_secs(pause)).await;
        pause = (pause * 2).min(30);
    }
    unreachable!()
}

fn password() -> String {
    base64::encode([0x5a; 32], base64::Variant::Original)
}

fn allow_many_descriptors() -> u64 {
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a fixed resource and a valid rlimit. The hard limit stays as it is.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits), 0);
        limits.rlim_cur = limits.rlim_max;
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limits), 0);
    }
    limits.rlim_cur
}

fn runtime(threads: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()
        .unwrap()
}

fn processor_seconds() -> f64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a valid rusage of this process.
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

#[test]
fn the_owner_gets_in_within_seconds_during_a_flood() {
    let descriptors = allow_many_descriptors();
    // The strangers are in this process too, and need as many again.
    assert!(descriptors >= 32_768, "only {descriptors} file descriptors");
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    let known = guesses::new_ticket().unwrap();
    let processors = std::thread::available_parallelism().unwrap().get();
    let mixture = [
        Attack::Silence,
        Attack::Drip,
        Attack::Greeting,
        Attack::Churn,
    ];
    for (name, attacks, addresses, seen, is_slow) in [
        ("silence", &[Attack::Silence][..], ADDRESSES, None, false),
        ("greetings", &[Attack::Greeting], ADDRESSES, None, false),
        ("ticket", &[Attack::Greeting], ADDRESSES, Some(known), false),
        ("ticket_slowly", &[Attack::Greeting], ADDRESSES, Some(known), true),
        ("guesses", &[Attack::Guess], ADDRESSES, None, false),
        ("mixture", &mixture, ADDRESSES, None, false),
        ("neighbour", &[Attack::Greeting], 1, None, false),
    ] {
        let with_ticket = greeting(seen);
        let greeting = Arc::new(greeting(seen.filter(|_| !is_slow)));
        let shared = addresses == 1;
        let served = runtime(processors);
        let accepted = Arc::new(AtomicU64::new(0));
        let mut strangers = Strangers::new(Room::within(16_384));
        Arc::get_mut(&mut strangers)
            .unwrap()
            .loopback_addresses_differ = true;
        let listener = served.block_on(async {
            let socket = TcpSocket::new_v4().unwrap();
            socket.set_reuseaddr(true).unwrap();
            socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
            socket.listen(4096).unwrap()
        });
        let address = listener.local_addr().unwrap();
        served.spawn({
            let strangers = Arc::clone(&strangers);
            async move { strangers.grant_turns().await }
        });
        #[cfg(target_os = "linux")]
        let (_service, listener) = {
            let _runtime = served.enter();
            let listener = listener.into_std().unwrap();
            let (service, passed) = crate::platform::linux::connections::tests::serve(listener);
            (service, super::super::PublicPort::Service(passed))
        };
        #[cfg(not(target_os = "linux"))]
        let listener = super::super::PublicPort::Listener(listener);
        served.spawn(serve(
            listener,
            Arc::clone(&strangers),
            Arc::clone(&accepted),
        ));

        let flood = runtime(2);
        for index in 0..CONNECTIONS {
            let attack_of = attacks[index as usize % attacks.len()];
            let from = Ipv4Addr::from(0x7f10_0000 + index % addresses);
            flood.spawn(attack(attack_of, from, address, Arc::clone(&greeting)));
        }
        if is_slow {
            flood.spawn(come_slowly(address, with_ticket));
        }
        std::thread::sleep(Duration::from_secs(4));
        let (before, used) = (accepted.load(Ordering::Relaxed), processor_seconds());
        let started = Instant::now();
        let mut times = Vec::new();
        for attempt in 0..12 {
            let from = Ipv4Addr::from(if shared {
                0x7f10_0000
            } else {
                0x7f20_0000 + attempt
            });
            let ticket = seen.or_else(|| shared.then(|| guesses::new_ticket().unwrap()));
            let delay = Duration::from_millis(if attempt % 2 == 0 { 0 } else { 600 });
            times.push(served.block_on(time_to_get_in(from, address, delay, ticket)));
        }
        let seconds = started.elapsed().as_secs_f64();
        let per_second = (accepted.load(Ordering::Relaxed) - before) as f64 / seconds;
        println!(
            "FLOOD={name} addresses={addresses} connections={CONNECTIONS} connections_per_second={per_second:.0} \
             waiting={} processors_used={:.1}/{processors} seconds_and_attempts_of_owner={:.1?}",
            strangers.count(),
            (processor_seconds() - used) / seconds,
            times
                .iter()
                .map(|(time, attempts)| (time.as_secs_f32(), *attempts))
                .collect::<Vec<_>>(),
        );
        flood.shutdown_background();
        served.shutdown_background();
        assert!(times.iter().all(|(time, _)| *time < Duration::from_secs(6)));
    }
    Config::set_permanent_password_prs_for_runtime("").unwrap();
}

/// Does what the accept loop of the product does, up to the session.
async fn serve(
    listener: super::super::PublicPort,
    strangers: Arc<Strangers>,
    accepted: Arc<AtomicU64>,
) {
    while let Ok(connection) = listener.accept().await {
        super::super::take_connections(
            &listener,
            connection,
            &strangers,
            |stream, from, stranger| {
                accepted.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(crate::server::authenticate_tcp_stream(
                    stream, from, stranger,
                ));
            },
        );
    }
}
