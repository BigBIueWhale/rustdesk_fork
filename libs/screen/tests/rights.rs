#![cfg(target_os = "linux")]
use std::{
    os::{fd::OwnedFd, unix::net::UnixDatagram},
    process::{Command, Stdio},
};

/// Whoever is not root cannot give anything up, and must not get a program that goes on without it.
#[test]
fn it_ends_when_it_cannot_reduce_its_rights() {
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustdesk-screen"))
        .args(["1", "0"])
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    drop(ours);
}
