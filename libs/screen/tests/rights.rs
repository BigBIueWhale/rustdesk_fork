#![cfg(target_os = "linux")]
use rustdesk_screen::wire;
use std::{
    os::fd::OwnedFd,
    process::{Command, Output, Stdio},
};

fn start(part: &str, [requests, answers]: [OwnedFd; 2]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustdesk-screen"))
        .args([part, "1", "0", &std::process::id().to_string()])
        .stdin(Stdio::from(requests))
        .stdout(Stdio::from(answers))
        .output()
        .unwrap()
}

fn is_started_wrongly(output: &Output) -> bool {
    String::from_utf8_lossy(&output.stderr).contains("RustDesk starts this program")
}

/// Whoever is not root cannot give anything up, and must not get a program that goes on without it.
#[test]
fn it_ends_when_it_cannot_reduce_its_rights() {
    for part in ["picture", "input"] {
        let (ends, _ours) = wire::link().unwrap();
        let output = start(part, ends);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!is_started_wrongly(&output), "{output:?}");
    }
}

/// Requests through a socket could carry descriptors.
#[test]
fn it_takes_requests_only_through_a_pipe() {
    let [socket, _partner] = wire::socket_pair().unwrap();
    let ([_, answers], _ours) = wire::link().unwrap();
    let output = start("picture", [socket, answers]);
    assert!(is_started_wrongly(&output), "{output:?}");
}
