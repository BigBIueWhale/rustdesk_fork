#![cfg(target_os = "linux")]
use std::{
    os::fd::{FromRawFd as _, OwnedFd},
    process::{Command, Output, Stdio},
};

fn start(part: &str, kind: libc::c_int) -> Output {
    let mut pair = [0; 2];
    assert_eq!(
        unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                kind | libc::SOCK_CLOEXEC,
                0,
                pair.as_mut_ptr(),
            )
        },
        0
    );
    let [_ours, theirs] = pair.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    Command::new(env!("CARGO_BIN_EXE_rustdesk-screen"))
        .args([part, "1", "0", &std::process::id().to_string()])
        .stdin(Stdio::from(theirs))
        .output()
        .unwrap()
}

/// Whoever is not root cannot give anything up, and must not get a program that goes on without it.
#[test]
fn it_ends_when_it_cannot_reduce_its_rights() {
    for part in ["picture", "input"] {
        let output = start(part, libc::SOCK_SEQPACKET);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
    }
}

/// With datagrams, it would not notice that its partner has gone.
#[test]
fn it_takes_only_the_right_kind_of_socket() {
    let output = start("picture", libc::SOCK_DGRAM);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("the service starts"),
        "{output:?}"
    );
}
