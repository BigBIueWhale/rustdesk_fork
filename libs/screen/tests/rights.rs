#![cfg(target_os = "linux")]
use rustdesk_screen::wire;
use std::{
    os::{
        fd::{AsRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::{Command, Output, Stdio},
};

fn start(part: &str, [requests, bell, answers]: [OwnedFd; 3]) -> Output {
    let number = requests.as_raw_fd();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustdesk-screen"));
    command
        .args([part, "1", "0", &std::process::id().to_string(), &number.to_string()])
        .stdin(Stdio::from(bell))
        .stdout(Stdio::from(answers));
    unsafe {
        command.pre_exec(move || {
            assert_eq!(libc::fcntl(number, libc::F_SETFD, 0), 0);
            Ok(())
        });
    }
    command.output().unwrap()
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

/// Memory that could shrink, or a pipe in the place of the socket, is not from the service.
#[test]
fn it_takes_only_what_the_service_has_made() {
    let ([_, bell, answers], _ours) = wire::link().unwrap();
    let zero = std::fs::File::open("/dev/zero").unwrap().into();
    let output = start("picture", [zero, bell, answers]);
    assert!(is_started_wrongly(&output), "{output:?}");
}
