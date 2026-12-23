//! The accept loop of the product, as a server without a service runs it, with its real port.

use super::*;
use crate::wake_ups::{in_a_second, this_thread};
use hbb_common::{sodiumoxide::base64, tokio_util::sync::CancellationToken};
use std::{
    net::TcpStream,
    sync::mpsc::{channel, Receiver},
    time::{Duration, Instant},
};

/// The loop looks at everything again after a minute. What takes longer than this was not told to it.
const LIMIT: Duration = Duration::from_secs(10);

struct Listening {
    cancellation: CancellationToken,
    thread: String,
    ended: Receiver<()>,
}

impl Listening {
    fn begin() -> Self {
        set_password(false);
        let cancellation = CancellationToken::new();
        let (tell, thread) = channel();
        let (tell_end, ended) = channel();
        let token = cancellation.clone();
        std::thread::spawn(move || {
            tell.send(this_thread()).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(direct_server(new_server(), None, token));
            tell_end.send(()).ok();
        });
        Self { cancellation, thread: thread.recv().unwrap(), ended }
    }

    fn end(self) {
        self.cancellation.cancel();
        self.ended.recv_timeout(LIMIT).expect("the accept loop does not end");
    }
}

/// Two loops in one process, for example after a test that failed, would take the news from each other.
impl Drop for Listening {
    fn drop(&mut self) {
        self.cancellation.cancel();
        set_password(false);
    }
}

fn set_password(is_set: bool) {
    let password = if is_set { base64::encode([0x5a; 32], base64::Variant::Original) } else { String::new() };
    Config::set_permanent_password_prs_for_runtime(&password).unwrap();
}

/// How long it takes.
fn wait_until(what: &str, is_so: impl Fn() -> bool) -> Duration {
    let began = Instant::now();
    while !is_so() {
        assert!(began.elapsed() < LIMIT, "not within {LIMIT:?}: {what}");
        std::thread::yield_now();
    }
    began.elapsed()
}

fn answers(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

/// Without a connection, which would wake the loop.
fn wait_for_port(is_open: bool) -> Duration {
    let is_open_here = || door::open_here().is_some_and(|open| !open.is_empty());
    wait_until("the port follows the password", || {
        is_direct_listener_bound() == is_open && is_open_here() == is_open
    })
}

#[test]
fn a_new_password_counts_at_once_and_at_any_moment() {
    let listening = Listening::begin();
    let mut longest = Duration::ZERO;
    for round in 0..300 {
        for is_set in [true, false] {
            // Before the loop sleeps, while it goes to sleep, and after that.
            for _ in 0..round * 32 {
                std::hint::spin_loop();
            }
            set_password(is_set);
            longest = longest.max(wait_for_port(is_set));
        }
    }
    assert!(longest < Duration::from_millis(500), "{longest:?}");
    set_password(true);
    wait_for_port(true);
    assert!(answers(Config::public_ports()[0]));
    listening.end();
}

#[test]
fn another_port_opens_at_once_and_the_former_one_closes_when_it_is_not_needed() {
    let port = Config::public_ports()[0];
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let choose = |port| runtime.block_on(door::ask_for(port));
    let listening = Listening::begin();
    // Also without a password.
    assert_eq!(choose(port), crate::public_port_change::PublicPortChange::NoPassword);
    set_password(true);
    wait_for_port(true);

    let began = Instant::now();
    assert_eq!(choose(port + 1), crate::public_port_change::PublicPortChange::Open);
    assert!(began.elapsed() < Duration::from_millis(500), "{:?}", began.elapsed());
    assert!(answers(port) && answers(port + 1));
    for family in [public_port::Family::Ipv4, public_port::Family::Ipv6] {
        confirm_public_port(port + 1, family);
    }
    wait_until("the former port closes", || !answers(port));
    assert!(answers(port + 1));

    // As before, for the other tests.
    for _ in 0..2 {
        assert_eq!(choose(port), crate::public_port_change::PublicPortChange::Open);
    }
    wait_until("only the first port is left", || !answers(port + 1));
    assert_eq!(Config::public_ports(), [port]);
    listening.end();
}

#[test]
fn a_port_that_another_program_gives_up_opens_soon() {
    let other = open_public_port(Config::public_ports()[0]).unwrap();
    let listening = Listening::begin();
    set_password(true);
    wait_until("the reason is known", || desktop_listener_state() == "port-in-use");
    assert!(!is_direct_listener_bound());
    drop(other);
    wait_for_port(true);
    listening.end();
}

#[test]
fn a_listening_host_does_not_wake_the_processor() {
    let listening = Listening::begin();
    let threads = [listening.thread.clone()].into();
    wait_until("the loop has begun", || *LISTENER_CLOSED_BECAUSE.lock().unwrap() == "no-password");
    assert_eq!(in_a_second(&threads), 0, "without a password");
    set_password(true);
    wait_for_port(true);
    assert_eq!(in_a_second(&threads), 0, "with an open port");
    listening.end();
}
