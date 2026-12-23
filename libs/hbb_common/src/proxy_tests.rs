use super::*;
#[cfg(target_os = "linux")]
use crate::config::option_tests::in_private_process;
use crate::{
    config::choose_proxy,
    socket_client::{connect_as_viewer, connect_in_search},
};
use bytes::Bytes;
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::{
    io::duplex,
    net::{TcpListener, TcpStream},
};

const SOCKS5: &str = "socks5://proxy.example:1080";
const HTTP: &str = "http://proxy.example:3128";

/// Runs one question against prepared answers: after each part of what the viewer says, the proxy says the next one.
/// Returns the result, what the viewer has said, and what it can read afterwards.
async fn asked(proxy: Proxy, host: &str, answers: Vec<Vec<u8>>) -> (Result<(), Failure>, Vec<u8>, Vec<u8>) {
    let (mut viewer, mut other) = duplex(1 << 16);
    let speaker = tokio::spawn(async move {
        let mut said = Vec::new();
        for answer in answers {
            let mut part = vec![0; 1024];
            let length = other.read(&mut part).await.unwrap_or(0);
            said.extend(&part[..length]);
            other.write_all(&answer).await.ok();
        }
        said
    });
    let result = tokio::time::timeout(Duration::from_secs(5), proxy.ask(&mut viewer, host, 21118, None))
        .await
        .expect("the proxy has ended, and the viewer still waits");
    viewer.shutdown().await.unwrap();
    let said = speaker.await.unwrap();
    let mut rest = Vec::new();
    viewer.read_to_end(&mut rest).await.unwrap();
    (result, said, rest)
}

fn proxy(address: &str) -> Proxy {
    Proxy::new(address, "", "").unwrap()
}

const BOUND: [u8; 10] = [5, 0, 0, 1, 10, 0, 0, 1, 0x12, 0x34];
const HOST_SPEAKS: &[u8] = b"\r\n\r\nthe first bytes of the computer\0\x05\x00";

#[tokio::test]
async fn socks5_asks_in_the_form_of_the_address_and_takes_nothing_of_the_computer() {
    let long = "a".repeat(63) + ".example";
    for (host, address) in [
        ("192.0.2.7", vec![1, 192, 0, 2, 7]),
        ("::ffff:192.0.2.7", vec![1, 192, 0, 2, 7]),
        ("2001:db8::7", [&[4u8, 0x20, 1, 0xd, 0xb8][..], &[0; 11], &[7]].concat()),
        ("home.example", [&[3u8, 12][..], b"home.example"].concat()),
        (&long, [&[3u8, long.len() as u8][..], long.as_bytes()].concat()),
    ] {
        for bound in [
            BOUND.to_vec(),
            [&[5u8, 0, 0, 4][..], &[9; 18]].concat(),
            [&[5u8, 0, 0, 3, 255][..], &[b'x'; 257]].concat(),
            [5, 0, 0, 3, 0, 1, 2].to_vec(),
        ] {
            let last = [&bound[..], HOST_SPEAKS].concat();
            let (result, said, rest) = asked(proxy(SOCKS5), host, vec![vec![5, 0], last]).await;
            assert_eq!(result, Ok(()));
            assert_eq!(said, [&[5u8, 1, 0, 5, 1, 0][..], &address, &21118u16.to_be_bytes()].concat(), "{host}");
            assert_eq!(rest, HOST_SPEAKS);
        }
    }
}

#[tokio::test]
async fn http_asks_in_the_form_of_the_address_and_takes_nothing_of_the_computer() {
    for (host, target) in [
        ("192.0.2.7", "192.0.2.7:21118"), ("2001:db8::7", "[2001:db8::7]:21118"), ("home.example", "home.example:21118"),
    ] {
        for answer in [
            "HTTP/1.1 200 Connection established\r\n\r\n", "HTTP/1.0 200\r\n\r\n",
            // It has no body, whatever this says.
            "HTTP/1.1 204 X\r\nContent-Length: 9\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            let answer = [answer.as_bytes(), HOST_SPEAKS].concat();
            let (result, said, rest) = asked(proxy(HTTP), host, vec![answer]).await;
            assert_eq!(result, Ok(()));
            assert_eq!(String::from_utf8(said).unwrap(), format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"));
            assert_eq!(rest, HOST_SPEAKS);
        }
    }
}

#[tokio::test]
async fn the_login_goes_to_a_proxy_that_wants_it() {
    let login = |address| Proxy::new(address, "mé", "p:w").unwrap();
    let (result, said, _) = asked(login(SOCKS5), "192.0.2.7", vec![vec![5, 2], vec![1, 0], BOUND.to_vec()]).await;
    assert_eq!(result, Ok(()));
    assert!(said.starts_with(&[&[5u8, 2, 0, 2, 1, 3][..], "mé".as_bytes(), &[3], b"p:w", &[5, 1, 0]].concat()));
    // One that wants none does not get it.
    let (result, said, _) = asked(login(SOCKS5), "192.0.2.7", vec![vec![5, 0], BOUND.to_vec()]).await;
    assert_eq!(result, Ok(()));
    assert!(!said.windows(3).any(|part| part == b"p:w"));

    let (result, said, _) = asked(login(HTTP), "192.0.2.7", vec![b"HTTP/1.1 200 OK\r\n\r\n".to_vec()]).await;
    assert_eq!(result, Ok(()));
    let said = String::from_utf8(said).unwrap();
    assert!(said.contains("\r\nProxy-Authorization: Basic bcOpOnA6dw==\r\n"), "{said}");

    for (proxy, answers) in [
        (login(SOCKS5), vec![vec![5, 2], vec![1, 1]]),
        // It hangs up instead.
        (login(SOCKS5), vec![vec![5, 2], vec![]]),
        (proxy(SOCKS5), vec![vec![5, 0xff]]),
        (login(HTTP), vec![b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n".to_vec()]),
    ] {
        assert_eq!(asked(proxy, "192.0.2.7", answers).await.0, Err(Failure::LoginNeeded));
    }

    let http = |headers: &str| vec![format!("HTTP/1.1 407 No\r\n{headers}\r\n").into_bytes()];
    for (proxy, answers, failure) in [
        (login(SOCKS5), vec![vec![5, 0xff]], Failure::OtherLogin),
        (login(HTTP), http("Proxy-Authenticate: Negotiate\r\nProxy-Authenticate: NTLM\r\n"), Failure::OtherLogin),
        (login(HTTP), http("X: Basic\r\nproxy-authenticate: Digest realm=\"a\"\r\n"), Failure::OtherLogin),
        (login(HTTP), http("Proxy-Authenticate: NTLM\r\nPROXY-AUTHENTICATE:basic realm=\"a\"\r\n"), Failure::LoginNeeded),
        (login(HTTP), http("Proxy-Authenticate: Digest realm=\"a\", nonce=\"b\", Basic realm=\"c\"\r\n"), Failure::LoginNeeded),
    ] {
        assert_eq!(asked(proxy, "192.0.2.7", answers).await.0, Err(failure));
    }
}

/// A proxy that resets the connection at the login has refused it as well. Taken for a bad line, it would get the password
/// twice a second.
#[tokio::test]
async fn a_reset_at_the_login_is_a_refusal() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let refuse = async {
        let (mut viewer, _) = listener.accept().await.unwrap();
        let _: [u8; 4] = read(&mut viewer).await.unwrap();
        viewer.write_all(&[5, 2]).await.unwrap();
        // The rest of the login is not read, so the kernel resets the connection.
        let _: [u8; 1] = read(&mut viewer).await.unwrap();
        viewer.set_linger(Some(Duration::ZERO)).unwrap();
    };
    let proxy = Proxy::new(&format!("socks5://{address}"), "me", "reset").unwrap();
    let (result, ()) = tokio::join!(proxy.connect("home.example", 5000, true), refuse);
    assert!(result.err().unwrap().to_string().ends_with("does not accept the user name and password."));
}

#[tokio::test]
async fn a_refusal_says_whose_fault_it_is() {
    for (reply, failure) in [(1, Failure::ComputerNotReached), (2, Failure::Refused), (5, Failure::ComputerNotReached), (9, Failure::Nonsense)] {
        let answers = vec![vec![5, 0], vec![5, reply, 0, 1, 0, 0, 0, 0, 0, 0]];
        assert_eq!(asked(proxy(SOCKS5), "192.0.2.7", answers).await.0, Err(failure), "{reply}");
    }
    for (status, failure) in [
        ("403 Forbidden", Failure::Refused), ("405 x", Failure::Refused), ("302 Found", Failure::Refused),
        ("502 Bad Gateway", Failure::ComputerNotReached), ("504 x", Failure::ComputerNotReached), ("100 Continue", Failure::Nonsense),
    ] {
        let answers = vec![format!("HTTP/1.1 {status}\r\nX: y\r\n\r\n").into_bytes()];
        assert_eq!(asked(proxy(HTTP), "192.0.2.7", answers).await.0, Err(failure), "{status}");
    }
    // The zone means a network of this computer, and such a name nothing at all. No proxy learns of them.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    for host in ["fe80::1%eth0", "a b", "a\r\nX: y", "ä.example"] {
        for scheme in ["socks5", "http"] {
            assert!(proxy(&format!("{scheme}://{address}")).connect(host, 5000, true).await.is_err());
        }
    }
    assert!(tokio::time::timeout(Duration::from_millis(100), listener.accept()).await.is_err());
}

/// Cut off anywhere, changed anywhere, or without an end: it returns, and never says that all is well without reason.
#[tokio::test]
async fn a_hostile_proxy_gets_an_error_and_no_memory() {
    let socks = [&[5u8, 0][..], &BOUND].concat();
    for length in 0..socks.len() {
        // It hangs up behind the last byte.
        let (first, second) = socks[..length].split_at(length.min(2));
        let answers = if length < 2 { vec![first.to_vec()] } else { vec![first.to_vec(), second.to_vec()] };
        assert!(asked(proxy(SOCKS5), "192.0.2.7", answers).await.0.is_err(), "{length}");
    }
    for at in [0, 1, 2, 3, 5] {
        for value in 0..=255u8 {
            let mut changed = socks.clone();
            changed[at] = value;
            let is_same_meaning = changed[..4] == socks[..4] && matches!((changed[5], at), (_, 5) if value == 1);
            let answers = vec![changed[..2].to_vec(), changed[2..].to_vec()];
            let result = asked(proxy(SOCKS5), "192.0.2.7", answers).await.0;
            assert!(result.is_err() || changed == socks || is_same_meaning || at == 5 && matches!(value, 1 | 3), "{at} {value}");
        }
    }
    let http = b"HTTP/1.1 200 OK\r\nA: b\r\n\r\n";
    for length in 0..http.len() {
        assert!(asked(proxy(HTTP), "192.0.2.7", vec![http[..length].to_vec()]).await.0.is_err(), "{length}");
    }
    for nonsense in [
        &b"HTTP/2 200\r\n\r\n"[..], b"SSH-2.0-OpenSSH_9\r\n\r\n", b"\r\n\r\n", b"HTTP/1.1  200\r\n\r\n", b"HTTP/1.1 2000 OK\r\n\r\n",
        b"HTTP/1.1 +20 OK\r\n\r\n", b"HTTP/1.1\r\n\r\n", b"HTTP/1.1 20 OK\r\n\r\n", b"HTTP/1.1 200OK\r\n\r\n",
    ] {
        assert!(asked(proxy(HTTP), "192.0.2.7", vec![nonsense.to_vec()]).await.0.is_err(), "{nonsense:?}");
    }
    // An endless header ends at a fixed length, and what comes after it was not read.
    let endless = [&b"HTTP/1.1 200 OK\r\n"[..], &[b'x'; 3 * LONGEST_ANSWER]].concat();
    let length = endless.len();
    let (result, _, rest) = asked(proxy(HTTP), "192.0.2.7", vec![endless]).await;
    assert_eq!((result, length - rest.len()), (Err(Failure::Nonsense), LONGEST_ANSWER));
}

/// A proxy on this computer that speaks SOCKS5 and connects to `host`, whatever it is asked for.
async fn socks5_to(host: SocketAddr) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (address, used) = (listener.local_addr().unwrap(), Arc::new(AtomicUsize::new(0)));
    let count = used.clone();
    tokio::spawn(async move {
        while let Ok((mut viewer, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let _: [u8; 3] = read(&mut viewer).await?;
                viewer.write_all(&[5, 0]).await?;
                let mut question = [0; 512];
                viewer.read(&mut question).await?;
                let mut host = TcpStream::connect(host).await?;
                viewer.write_all(&BOUND).await?;
                tokio::io::copy_bidirectional(&mut viewer, &mut host).await
            });
        }
    });
    (address, used)
}

#[tokio::test]
async fn a_message_right_behind_the_answer_arrives_and_no_address_of_the_computer_is_named() {
    let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (address, used) = socks5_to(host.local_addr().unwrap()).await;
    let connect = async {
        let proxy = Proxy::new(&format!("socks5://{address}"), "", "").unwrap();
        let mut stream = proxy.connect("home.example", 5000, true).await.unwrap();
        // Nobody may look for the computer where the proxy is.
        assert_eq!(stream.remote_addr(), None);
        stream.next_timeout(5000).await.unwrap().unwrap()
    };
    let speak = async {
        let (socket, address) = host.accept().await.unwrap();
        let mut stream = FramedStream::from(socket, address);
        stream.send_bytes(Bytes::from_static(b"hello")).await.unwrap();
        stream
    };
    let (received, _stream) = tokio::join!(connect, speak);
    assert_eq!(&received[..], b"hello");
    assert_eq!(used.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_proxy_that_does_not_help_is_named_and_nothing_goes_around_it() {
    // The computer itself could be reached.
    let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let gone = listener.local_addr().unwrap();
    drop(listener);
    // It accepts, and never says a word.
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    for (scheme, address, text) in [
        ("socks5", gone, "cannot be reached"), ("http", gone, "cannot be reached"),
        ("socks5", silent.local_addr().unwrap(), "does not answer."), ("http", silent.local_addr().unwrap(), "does not answer."),
    ] {
        let started = Instant::now();
        let proxy = Proxy::new(&format!("{scheme}://{address}"), "", "").unwrap();
        let err = proxy.connect(&target, 700, true).await.err().unwrap();
        assert!(err.is::<ProxyError>());
        assert_eq!(err.to_string(), format!("The proxy {{{address}}} {text}{}", if text.ends_with('.') { "" } else { "." }));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
    assert!(tokio::time::timeout(Duration::from_millis(100), host.accept()).await.is_err());
}

/// What a proxy says about the login after a while, for each connection anew. Counts them, and the most at a time.
struct Judge {
    address: SocketAddr,
    is_right: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

impl Judge {
    async fn new(kind: Kind, pause: Duration) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let judge = Self {
            address: listener.local_addr().unwrap(),
            is_right: Default::default(),
            asked: Default::default(),
            most: Default::default(),
        };
        let (is_right, asked, most) = (judge.is_right.clone(), judge.asked.clone(), judge.most.clone());
        tokio::spawn(async move {
            let now = Arc::new(AtomicUsize::new(0));
            while let Ok((mut viewer, _)) = listener.accept().await {
                let (is_right, asked, most, now) = (is_right.clone(), asked.clone(), most.clone(), now.clone());
                tokio::spawn(async move {
                    let mut part = [0; 1024];
                    if kind == Kind::Socks5 {
                        viewer.read(&mut part).await?;
                        viewer.write_all(&[5, 2]).await?;
                    }
                    // Nobody has sent a login if the connection ends here.
                    if viewer.read(&mut part).await? == 0 {
                        return Ok(());
                    }
                    asked.fetch_add(1, Ordering::SeqCst);
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    tokio::time::sleep(pause).await;
                    let is_right = is_right.load(Ordering::SeqCst);
                    now.fetch_sub(1, Ordering::SeqCst);
                    match kind {
                        Kind::Socks5 => {
                            viewer.write_all(&[1, u8::from(!is_right)]).await?;
                            viewer.read(&mut part).await?;
                            viewer.write_all(&BOUND).await?;
                        }
                        Kind::Http if is_right => viewer.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?,
                        Kind::Http => viewer.write_all(b"HTTP/1.1 407 No\r\n\r\n").await?,
                    }
                    viewer.read(&mut part).await.map(|_| ())
                });
            }
        });
        judge
    }

    fn choose(&self, scheme: &str, password: &str) {
        choose_proxy(&format!("{scheme}://{}", self.address), "me", Some(password)).unwrap();
    }

    /// So many logins have come since the last time, and so many at once.
    fn count(&self) -> (usize, usize) {
        (self.asked.swap(0, Ordering::SeqCst), self.most.swap(0, Ordering::SeqCst))
    }
}

/// How many of so many connections at once succeed. The others all have the sentence about the login.
async fn connections(number: usize) -> usize {
    let all = (0..number).map(|_| connect_as_viewer("home.example", 10_000));
    let all = futures::future::join_all(all).await;
    for error in all.iter().filter_map(|connection| connection.as_ref().err()) {
        assert!(error.downcast_ref::<ProxyError>().unwrap().needs_user());
        assert!(error.to_string().ends_with("} does not accept the user name and password."), "{error}");
    }
    all.iter().filter(|connection| connection.is_ok()).count()
}

/// The account of the user at his company must not be locked because its password has expired.
#[cfg(target_os = "linux")]
#[test]
fn a_login_that_is_refused_is_sent_once_until_the_user_does_something() {
    in_private_process("proxy::tests::a_login_that_is_refused_is_sent_once_until_the_user_does_something", |_| {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            for (kind, scheme) in [(Kind::Socks5, "socks5"), (Kind::Http, "http")] {
                let judge = Judge::new(kind, Duration::from_millis(300)).await;
                judge.choose(scheme, "expired");
                assert_eq!((connections(20).await, judge.count()), (0, (1, 1)), "{scheme}");
                assert_eq!((connections(20).await, judge.count()), (0, (0, 0)), "{scheme}");
                // He clicks, and it is still wrong.
                may_log_in_again();
                assert_eq!((connections(20).await, judge.count()), (0, (1, 1)), "{scheme}");
                judge.choose(scheme, "wrong");
                assert_eq!((connections(20).await, judge.count()), (0, (1, 1)), "{scheme}");

                // The first one proves that it is right, and then nobody waits for another.
                judge.is_right.store(true, Ordering::SeqCst);
                judge.choose(scheme, "right");
                assert_eq!((connections(20).await, judge.count().0), (20, 20), "{scheme}");
                let started = Instant::now();
                assert_eq!((connections(20).await, judge.count().0), (20, 20), "{scheme}");
                assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());

                // Now it expires.
                judge.is_right.store(false, Ordering::SeqCst);
                assert_eq!((connections(1).await, judge.count().0), (0, 1), "{scheme}");
                assert_eq!((connections(20).await, judge.count().0), (0, 0), "{scheme}");
            }
        });
    });
}

/// Some proxies wait before they refuse a login. The attempts of a search have been given up by then, but somebody still listens.
#[cfg(target_os = "linux")]
#[test]
fn a_refusal_that_comes_late_still_counts() {
    in_private_process("proxy::tests::a_refusal_that_comes_late_still_counts", |_| {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            for (kind, scheme, most) in [(Kind::Socks5, "socks5", 1), (Kind::Http, "http", 4)] {
                let judge = Judge::new(kind, Duration::from_secs(9)).await;
                let proxy = Proxy::new(&format!("{scheme}://{}", judge.address), "me", "expired").unwrap();
                let begun = Instant::now();
                // Two searches, each with an attempt every half second that is given up after three.
                let search = |computer: &'static str| {
                    let proxy = proxy.clone();
                    async move {
                        while begun.elapsed() < Duration::from_secs(15) {
                            let attempt = proxy.connect(computer, 3_000, false);
                            tokio::spawn({ let proxy = proxy.clone(); async move { proxy.connect(computer, 3_000, false).await.is_ok() } });
                            if attempt.await.err().map_or(false, |error| error.downcast_ref::<ProxyError>().unwrap().needs_user()) {
                                return begun.elapsed();
                            }
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                        panic!("the search goes on");
                    }
                };
                let (first, second) = tokio::join!(search("away.example"), search("home.example"));
                let logins = judge.count().0;
                println!("LATE_REFUSAL {scheme} logins={logins} ended_after={first:?},{second:?}");
                assert!((1..=most).contains(&logins), "{scheme}: {logins} logins");
            }
        });
    });
}

/// The password was changed at the company a moment ago, and the next page opens six connections through a tunnel.
#[cfg(target_os = "linux")]
#[test]
fn a_login_that_was_right_before_does_not_go_out_many_times_at_once() {
    in_private_process("proxy::tests::a_login_that_was_right_before_does_not_go_out_many_times_at_once", |_| {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            for (kind, scheme, most) in [(Kind::Socks5, "socks5", 1), (Kind::Http, "http", 2)] {
                let judge = Judge::new(kind, Duration::from_millis(300)).await;
                judge.is_right.store(true, Ordering::SeqCst);
                judge.choose(scheme, "former");
                assert_eq!((connections(6).await, judge.count().0), (6, 6), "{scheme}");
                tokio::time::sleep(FRESH).await;
                judge.is_right.store(false, Ordering::SeqCst);
                assert_eq!(connections(6).await, 0);
                let logins = judge.count().0;
                assert!((1..=most).contains(&logins), "{scheme}: {logins} logins");
            }
        });
    });
}

/// Answers the connections of a viewer in turn: after each pause with that text. Counts the logins, and the connections that are
/// still open.
async fn http_in_turn(answers: Vec<(Duration, &'static str)>) -> (Proxy, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let proxy = Proxy::new(&format!("http://{}", listener.local_addr().unwrap()), "me", "secret").unwrap();
    let (logins, open): (Arc<AtomicUsize>, Arc<AtomicUsize>) = Default::default();
    let (count, now_open) = (logins.clone(), open.clone());
    tokio::spawn(async move {
        for (pause, answer) in answers {
            let (mut viewer, _) = listener.accept().await.unwrap();
            let (count, now_open) = (count.clone(), now_open.clone());
            tokio::spawn(async move {
                let mut part = [0; 1024];
                if viewer.read(&mut part).await.unwrap_or(0) == 0 {
                    return;
                }
                count.fetch_add(1, Ordering::SeqCst);
                now_open.fetch_add(1, Ordering::SeqCst);
                if tokio::time::timeout(pause, viewer.read(&mut part)).await.is_err() {
                    viewer.write_all(answer.as_bytes()).await.ok();
                    viewer.read(&mut part).await.ok();
                }
                now_open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (proxy, logins, open)
}

/// The proxy has looked for a computer that is away, and says so when the password has been changed long ago.
#[tokio::test]
async fn a_late_answer_to_an_old_login_does_not_hide_a_refusal() {
    let seconds = Duration::from_secs;
    let (proxy, logins, _) = http_in_turn(vec![(seconds(4), "HTTP/1.1 503 No\r\n\r\n"), (seconds(2), "HTTP/1.1 407 No\r\n\r\n")]).await;
    let first = proxy.connect("away.example", 6_000, true);
    let second = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Sent after three seconds, refused after five, and the first one is answered in between.
        proxy.connect("home.example", 6_000, true).await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(first.err().unwrap().to_string().ends_with("cannot reach the remote computer."));
    assert!(second.err().unwrap().downcast_ref::<ProxyError>().unwrap().needs_user());
    for _ in 0..5 {
        assert!(proxy.connect("home.example", 1_000, false).await.err().unwrap().downcast_ref::<ProxyError>().unwrap().needs_user());
    }
    assert_eq!(logins.load(Ordering::SeqCst), 2);
}

/// A search gives up two connections a second. Nobody needs those whose login is settled.
#[tokio::test]
async fn a_connection_that_was_given_up_is_closed_when_its_login_is_settled() {
    let minute = Duration::from_secs(60);
    let answers = vec![(minute, ""), (minute, ""), (Duration::ZERO, "HTTP/1.1 200 OK\r\n\r\n")];
    let (proxy, logins, open) = http_in_turn(answers).await;
    let is_open = |expected| {
        let open = open.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(open.load(Ordering::SeqCst), expected);
        }
    };
    for given_up in [1, 2] {
        assert!(proxy.connect("away.example", 3_200, false).await.is_err());
        is_open(given_up).await;
    }
    // This one is right, so those before were as well, or do not matter any more.
    let connection = proxy.connect("home.example", 5_000, true).await.unwrap();
    is_open(1).await;
    drop(connection);
    is_open(0).await;
    assert_eq!(logins.load(Ordering::SeqCst), 3);

    // SOCKS5 has answered the login, and says nothing about the computer.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let proxy = Proxy::new(&format!("socks5://{}", listener.local_addr().unwrap()), "me", "secret").unwrap();
    let silent = async {
        let (mut viewer, _) = listener.accept().await.unwrap();
        let _: [u8; 4] = read(&mut viewer).await.unwrap();
        viewer.write_all(&[5, 2]).await.unwrap();
        viewer.read(&mut [0; 64]).await.unwrap();
        viewer.write_all(&[1, 0]).await.unwrap();
        let begun = Instant::now();
        viewer.read_to_end(&mut Vec::new()).await.ok();
        begun.elapsed()
    };
    let (connection, closed_after) = tokio::join!(proxy.connect("away.example", 500, false), silent);
    assert!(connection.is_err() && closed_after < Duration::from_secs(2), "{closed_after:?}");
}

/// The user has changed the settings while the former ones wait for their refusal.
#[tokio::test]
async fn what_comes_late_for_the_former_settings_says_nothing_about_the_new_ones() {
    let (former, _, _) = http_in_turn(vec![(Duration::from_secs(1), "HTTP/1.1 407 No\r\n\r\n")]).await;
    let (new, _, _) = http_in_turn(vec![(Duration::ZERO, "HTTP/1.1 200 OK\r\n\r\n"); 2]).await;
    let late = tokio::spawn({ let former = former.clone(); async move { former.connect("home.example", 5_000, true).await.is_err() } });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let begun = Instant::now();
    let first = new.connect("home.example", 5_000, true).await.unwrap();
    assert!(begun.elapsed() < Duration::from_secs(1), "it waited for the former one");
    let accepted = with_login(&new, |login| login.accepted);
    assert!(late.await.unwrap() && former.unless_refused().is_err());
    assert!(accepted.is_some() && with_login(&new, |login| login.accepted) == accepted);
    let second = new.connect("home.example", 5_000, true).await.unwrap();
    drop((first, second));
}

/// A search for a computer that is away tries it twice a second, and each time the proxy accepts the login. When the password
/// changes, only one wrong login may be on its way. Seen with Dante, which got three.
#[tokio::test]
async fn a_search_does_not_take_its_own_success_for_a_reason_to_hurry() {
    let judge = Judge::new(Kind::Socks5, Duration::from_millis(700)).await;
    judge.is_right.store(true, Ordering::SeqCst);
    let proxy = Proxy::new(&format!("socks5://{}", judge.address), "me", "right").unwrap();
    let mut attempts = Vec::new();
    for _ in 0..15 {
        let proxy = proxy.clone();
        attempts.push(tokio::spawn(async move { proxy.connect("away.example", 3_000, false).await.is_ok() }));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let found = futures::future::join_all(attempts).await.into_iter().filter(|found| *found.as_ref().unwrap()).count();
    let (logins, at_once) = judge.count();
    assert!(found >= 3 && logins >= 3 && at_once == 1, "{found} {logins} {at_once}");
}

/// The session of a window that is behind others can stop to ask for its connection without giving it up.
#[cfg(target_os = "linux")]
#[test]
fn a_connection_that_nobody_drives_holds_up_nobody() {
    in_private_process("proxy::tests::a_connection_that_nobody_drives_holds_up_nobody", |_| {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let judge = Judge::new(Kind::Http, Duration::from_millis(100)).await;
            judge.is_right.store(true, Ordering::SeqCst);
            let proxy = Proxy::new(&format!("http://{}", judge.address), "me", "right").unwrap();
            let mut left = Vec::new();
            for wait in [0, 1, 20, 120] {
                let mut connection = Box::pin(proxy.connect("away.example", 5_000, true));
                assert!(futures::poll!(&mut connection).is_pending());
                tokio::time::sleep(Duration::from_millis(wait)).await;
                left.push(connection);
            }
            let begun = Instant::now();
            assert!(proxy.connect("home.example", 5_000, true).await.is_ok());
            assert!(begun.elapsed() < Duration::from_secs(1), "{:?}", begun.elapsed());
            // Those that were left get their connection when somebody asks again.
            for connection in left {
                assert!(connection.await.is_ok());
            }
        });
    });
}

/// An HTTP proxy at the end of a long line. It says nothing about a computer that is away, for as long as it is.
async fn silent_proxy(round_trip: Duration, is_away: Arc<AtomicBool>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut viewer, _)) = listener.accept().await {
            let is_away = is_away.clone();
            tokio::spawn(async move {
                let mut part = [0; 1024];
                let length = viewer.read(&mut part).await?;
                tokio::time::sleep(round_trip).await;
                // It has tried to connect, and nothing comes back.
                if part[..length].starts_with(b"CONNECT away.example") && is_away.load(Ordering::SeqCst) {
                    return viewer.read(&mut part).await.map(|_| ());
                }
                viewer.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                viewer.read(&mut part).await.map(|_| ())
            });
        }
    });
    address
}

/// Six connections of a browser through a tunnel to a computer that sleeps, and a window to another one.
#[cfg(target_os = "linux")]
#[test]
fn many_connections_to_a_computer_that_is_away_do_not_keep_another_waiting() {
    in_private_process("proxy::tests::many_connections_to_a_computer_that_is_away_do_not_keep_another_waiting", |_| {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let address = silent_proxy(Duration::from_millis(300), Arc::new(AtomicBool::new(true))).await;
            choose_proxy(&format!("http://{address}"), "me", Some("right")).unwrap();
            for _ in 0..6 {
                tokio::spawn(connect_as_viewer("away.example", 18_000));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            // A search tries again soon and does not stand in line.
            let begun = Instant::now();
            assert!(connect_in_search("away.example", 6_000).await.is_err());
            assert!(begun.elapsed() < Duration::from_secs(1));
            assert!(connect_as_viewer("home.example", 18_000).await.is_ok());
            let waited = begun.elapsed();
            println!("ANOTHER_COMPUTER_WAITED {waited:?}");
            assert!(waited < HTTP_SILENCE + Duration::from_secs(1), "{waited:?}");
        });
    });
}
