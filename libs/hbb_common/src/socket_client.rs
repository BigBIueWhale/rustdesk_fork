use crate::{
    config::{chosen_proxy, DIRECT_PORT},
    direct_address::DirectAddress,
    tcp::{self, FramedStream},
    ResultType, Stream,
};
use anyhow::{anyhow, Context as _};
use futures::{stream::FuturesUnordered, StreamExt as _};
use std::{
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs as _},
    time::Duration,
};
use tokio::net::TcpStream;

/// How long an attempt has for itself before the next address is tried as well (RFC 8305).
const HEAD_START: Duration = Duration::from_millis(250);

/// Connects to an address as people write it. Looking up a name and all attempts together take
/// `ms_timeout` at most. Whoever drops this gives up at once.
pub async fn connect_tcp_local(
    target: impl std::fmt::Display,
    local: Option<SocketAddr>,
    ms_timeout: u64,
) -> ResultType<Stream> {
    connect(target.to_string(), local, ms_timeout, |host, port| {
        Ok((host, port).to_socket_addrs()?.collect())
    })
    .await
}

/// Connects to a computer as the viewer does: through the proxy that the user has chosen, or else directly. If the
/// proxy fails, this fails, with an error that names it (`ProxyError`).
pub async fn connect_as_viewer(target: &str, ms_timeout: u64) -> ResultType<Stream> {
    match chosen_proxy().await? {
        Some(proxy) => proxy.connect(target, ms_timeout, true).await,
        None => connect_tcp_local(target, None, ms_timeout).await,
    }
}

/// The same for a search that tries again soon anyway. It fails at once if another connection to this computer waits for its
/// turn at the proxy: that one brings the answer.
pub async fn connect_in_search(target: &str, ms_timeout: u64) -> ResultType<Stream> {
    match chosen_proxy().await? {
        Some(proxy) => proxy.connect(target, ms_timeout, false).await,
        None => connect_tcp_local(target, None, ms_timeout).await,
    }
}

async fn connect(
    target: String,
    local: Option<SocketAddr>,
    ms_timeout: u64,
    ask_system: impl FnOnce(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> ResultType<Stream> {
    let (socket, remote) = connect_socket(target, local, ms_timeout, ask_system).await?;
    Ok(Stream::Tcp(FramedStream::connected(socket, remote)?))
}

/// The bare connection to an address as people write it.
pub(crate) async fn connect_socket_to(target: &str, ms_timeout: u64) -> ResultType<TcpStream> {
    let ask_system = |host: &str, port| Ok((host, port).to_socket_addrs()?.collect());
    Ok(connect_socket(target.to_owned(), None, ms_timeout, ask_system).await?.0)
}

async fn connect_socket(
    target: String,
    local: Option<SocketAddr>,
    ms_timeout: u64,
    ask_system: impl FnOnce(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> ResultType<(TcpStream, SocketAddr)> {
    crate::timeout(ms_timeout, async {
        let found = addresses(&target, ask_system).await?;
        connect_to_any(found, local, ms_timeout).await
    })
    .await
    .unwrap_or_else(|elapsed| Err(elapsed.into()))
    .with_context(|| format!("Failed to connect to {target}"))
}

/// Where to try the computer with an address as people write it, in this order.
pub async fn addresses_of(target: &str) -> ResultType<Vec<SocketAddr>> {
    addresses(target, |host, port| Ok((host, port).to_socket_addrs()?.collect())).await
}

async fn addresses(
    target: &str,
    ask_system: impl FnOnce(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> ResultType<Vec<SocketAddr>> {
    let address = DirectAddress::parse(target).ok_or_else(|| anyhow!("{target} is no address"))?;
    let port = address.port.unwrap_or(DIRECT_PORT as u16);
    let found = look_up(address.host, port, ask_system)
        .await
        .with_context(|| format!("{target} was not found"))?;
    Ok(taking_turns(found))
}

/// All addresses of `host`, the best one first.
async fn look_up(
    host: String,
    port: u16,
    ask_system: impl FnOnce(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> io::Result<Vec<SocketAddr>> {
    if let Ok(address) = host.parse() {
        return Ok(vec![reachable_form(address, port)]);
    }
    // Nothing can interrupt the system while it looks up a name, and that can take minutes. So it
    // gets a thread that nobody waits for, unlike the threads of the runtime.
    let (found, answer) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("look-up".to_owned())
        .spawn(move || found.send(ask_system(&host, port)).ok())?;
    answer
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::Other, "The look-up ended without an answer"))?
}

/// An IPv4 address that is written as an IPv6 one is reached over IPv4.
fn reachable_form(address: IpAddr, port: u16) -> SocketAddr {
    (address.to_canonical(), port).into()
}

/// Whoever answers for a name must not make this computer connect to hundreds of others.
const MOST_ADDRESSES: usize = 10;

/// IPv4 and IPv6 in turns, so that a network with only one of them is found out early.
fn taking_turns(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let starts_with_ipv4 = addresses.first().is_some_and(SocketAddr::is_ipv4);
    let (first, second): (Vec<_>, Vec<_>) = addresses
        .into_iter()
        .partition(|address| address.is_ipv4() == starts_with_ipv4);
    let mut second = second.into_iter();
    let mut in_turns = Vec::new();
    for address in first {
        in_turns.push(address);
        in_turns.extend(second.next());
    }
    in_turns.extend(second);
    in_turns.truncate(MOST_ADDRESSES);
    in_turns
}

/// The first address that answers wins. The next one is tried after a moment, or at once when an
/// attempt has failed.
async fn connect_to_any(
    addresses: Vec<SocketAddr>,
    local: Option<SocketAddr>,
    ms_timeout: u64,
) -> ResultType<(TcpStream, SocketAddr)> {
    let mut waiting = addresses.into_iter();
    let mut attempts = FuturesUnordered::new();
    let mut error = anyhow!("The name has no address");
    loop {
        if let Some(address) = waiting.next() {
            attempts.push(async move { Ok((tcp::connect_socket(address, local, ms_timeout).await?, address)) });
        }
        tokio::select! {
            result = attempts.next() => match result {
                Some(Ok(stream)) => return Ok(stream),
                Some(Err(failed)) => error = failed,
                None => return Err(error),
            },
            _ = tokio::time::sleep(HEAD_START), if waiting.len() > 0 => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::Ipv4Addr, time::Instant};
    use tokio::net::{TcpListener, TcpSocket};

    fn native_error(error: &anyhow::Error) -> Option<i32> {
        let native = error.chain().find_map(|cause| cause.downcast_ref::<io::Error>());
        native.and_then(io::Error::raw_os_error)
    }

    #[tokio::test]
    async fn single_address_connect_owns_the_literal_socket() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let remote = listener.local_addr().unwrap();
        let stream = FramedStream::new(remote, None, 1000).await.unwrap();
        let (accepted, peer) = tokio::time::timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(accepted.local_addr().unwrap(), remote);
        assert_eq!(peer, stream.local_addr());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn bind_collision_preserves_the_native_error() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let error = connect_tcp_local(address, Some(address), 1000).await.err().unwrap();
        assert_eq!(native_error(&error), Some(libc::EADDRINUSE));
    }

    #[test]
    fn both_families_take_turns_and_the_best_one_begins() {
        let written = |addresses: &[&str]| -> Vec<SocketAddr> {
            let parsed = addresses.iter().map(|address| address.parse().unwrap());
            parsed.collect()
        };
        for (found, tried) in [
            (vec!["[::1]:1", "[::2]:1", "[::3]:1", "1.1.1.1:1"], vec!["[::1]:1", "1.1.1.1:1", "[::2]:1", "[::3]:1"]),
            (vec!["1.1.1.1:1", "[::1]:1", "[::2]:1"], vec!["1.1.1.1:1", "[::1]:1", "[::2]:1"]),
            (vec![], vec![]),
        ] {
            assert_eq!(taking_turns(written(&found)), written(&tried));
        }
    }

    #[test]
    fn a_name_with_many_addresses_leads_to_a_few_of_both_families() {
        let many = |address: IpAddr| (1..100).map(move |port| SocketAddr::from((address, port)));
        let found = many(std::net::Ipv6Addr::LOCALHOST.into()).chain(many(Ipv4Addr::LOCALHOST.into()));
        let tried = taking_turns(found.collect());
        assert_eq!(tried.len(), MOST_ADDRESSES);
        assert_eq!(tried.iter().filter(|address| address.is_ipv4()).count(), MOST_ADDRESSES / 2);
    }

    // The queue of a listener does not fill up like this on Windows.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn an_address_that_does_not_answer_costs_a_moment() {
        let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let alive = host.local_addr().unwrap();
        // Its queue is full, so the kernel leaves whoever comes without an answer.
        let silent = TcpSocket::new_v4().unwrap();
        silent.bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        let silent = silent.listen(1).unwrap();
        let dead = silent.local_addr().unwrap();
        let mut queue = Vec::new();
        while let Ok(stream) = FramedStream::new(dead, None, 200).await {
            queue.push(stream);
            assert!(queue.len() < 16);
        }
        let started = Instant::now();
        let (_, reached) = connect_to_any(vec![dead, alive], None, 5000).await.unwrap();
        assert_eq!(reached, alive);
        assert!(started.elapsed() < HEAD_START * 3);
        // One that refuses costs nothing.
        let refusing = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let refused = refusing.local_addr().unwrap();
        drop(refusing);
        let started = Instant::now();
        connect_to_any(vec![refused, refused, alive], None, 5000).await.unwrap();
        assert!(started.elapsed() < HEAD_START);
        assert!(connect_to_any(vec![refused], None, 5000).await.is_err());
        assert!(connect_to_any(vec![], None, 5000).await.is_err());
    }

    #[tokio::test]
    async fn every_form_reaches_the_host() {
        let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = host.local_addr().unwrap().port();
        for name in ["127.0.0.1", "[::ffff:127.0.0.1]"] {
            connect_tcp_local(format!("{name}:{port}"), None, 5000).await.unwrap();
        }
        // Not every computer that runs this has IPv6.
        if let Ok(host) = TcpListener::bind("[::1]:0").await {
            let port = host.local_addr().unwrap().port();
            connect_tcp_local(format!("[::1]:{port}"), None, 5000).await.unwrap();
        }
        assert!(connect_tcp_local("127.1:1", None, 5000).await.is_err());
    }

    #[tokio::test]
    async fn a_name_leads_to_the_address_that_answers() {
        let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let alive = host.local_addr().unwrap();
        let ask = move |host: &str, port| {
            assert_eq!((host, port), ("office", 5));
            Ok(vec![([127, 0, 0, 1], 1).into(), alive])
        };
        connect("office:5".to_owned(), None, 5000, ask).await.unwrap();
        let error = connect("office".to_owned(), None, 5000, |_, port| {
            assert_eq!(i32::from(port), DIRECT_PORT);
            Err(io::Error::from_raw_os_error(5))
        });
        assert_eq!(native_error(&error.await.err().unwrap()), Some(5));
    }

    #[test]
    fn nothing_waits_for_a_look_up_that_hangs() {
        let (_never, hanging) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(connect("office".to_owned(), None, 50, move |_, _| {
            hanging.recv().ok();
            Ok(vec![])
        }));
        assert!(result.is_err());
        drop(runtime);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
