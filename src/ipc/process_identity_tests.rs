//! What the service takes from /proc about a process that talks to it. The process is process_peer.c.

use super::*;
use std::{
    ffi::OsString,
    io::{Read, Write},
    os::unix::ffi::OsStringExt,
    os::unix::{fs::DirBuilderExt, io::AsRawFd, net::{UnixListener, UnixStream}},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

extern "C" {
    fn geteuid() -> u32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn getsockopt(fd: i32, level: i32, option: i32, value: *mut u8, len: *mut u32) -> i32;
}

#[repr(C)]
struct PeerCred { pid: i32, uid: u32, gid: u32 }

/// Compiled once for all tests of this process.
fn peer_program() -> &'static PathBuf {
    static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
        let program = std::env::temp_dir().join(format!("process-peer-{}", std::process::id()));
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ipc/process_peer.c");
        let status = Command::new("cc")
            .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-pthread", "-o"])
            .args([&program, &source])
            .status()
            .unwrap();
        assert!(status.success());
        program
    })
}

struct Owner { child: Option<Child>, root: PathBuf, peer: Option<UnixStream> }

impl Owner {
    fn spawn(dumpable: u32, leader_exit: bool) -> Self {
        Self::spawn_with_argv(dumpable, leader_exit, None)
    }

    fn spawn_with_argv(dumpable: u32, leader_exit: bool, argv: Option<&[OsString]>) -> Self {
        Self::spawn_with_environment(dumpable, leader_exit, argv, &[])
    }

    fn spawn_with_environment(dumpable: u32, leader_exit: bool, argv: Option<&[OsString]>,
                              environment: &[(&str, OsString)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("linux-identity-{}-{}",
            std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let listener = UnixListener::bind(root.join("peer")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut command = Command::new(peer_program());
        command.env_remove(crate::common::CM_LAUNCH_TOKEN_ENV)
            .env_remove(crate::common::CM_LAUNCH_PARENT_ENV)
            .envs(environment.iter().map(|(key, value)| (*key, value)))
            .env("LINUX_IDENTITY_ARGV_SOCKET", root.join("peer"))
            .env("LINUX_IDENTITY_DUMPABLE", dumpable.to_string())
            .env("LINUX_IDENTITY_LEADER_EXIT", if leader_exit { "1" } else { "0" });
        if let Some(argv) = argv {
            command.arg0(&argv[0]).args(&argv[1..]);
        } else {
            command.arg("--server");
        }
        let child = command
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::inherit())
            .spawn().unwrap();
        let mut owner = Self { child: Some(child), root, peer: None };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match listener.accept() {
                Ok((peer, _)) => { owner.peer = Some(peer); break; }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("native child accept failed: {error}"),
            }
            assert!(Instant::now() < deadline, "native child did not connect");
            std::thread::sleep(Duration::from_millis(1));
        }
        owner
    }

    fn pid(&self) -> u32 { self.child.as_ref().unwrap().id() }

    fn credentials(&self) -> PeerCred {
        let mut value = PeerCred { pid: 0, uid: 0, gid: 0 };
        let mut length = std::mem::size_of::<PeerCred>() as u32;
        assert_eq!(unsafe { getsockopt(self.peer.as_ref().unwrap().as_raw_fd(), 1, 17,
            &mut value as *mut _ as *mut u8, &mut length) }, 0);
        assert_eq!(length as usize, std::mem::size_of::<PeerCred>());
        assert_eq!(value.pid as u32, self.pid());
        value
    }

    fn signal(&self, signal: i32) { assert_eq!(unsafe { kill(self.pid() as i32, signal) }, 0); }

    fn state(&self) -> char {
        let status = fs::read_to_string(format!("/proc/{}/status", self.pid())).unwrap();
        status.lines().find_map(|line| line.strip_prefix("State:"))
            .unwrap().trim_start().chars().next().unwrap()
    }

    fn await_state(&self, expected: char) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.state() != expected {
            assert!(Instant::now() < deadline, "child did not reach {expected}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn request_exit(&mut self) {
        self.child.as_mut().unwrap().stdin.take().unwrap().write_all(b"x").unwrap();
    }

    fn mutate_argument(&mut self) {
        self.mutate(b'm');
    }

    fn mutate(&mut self, command: u8) {
        self.child.as_mut().unwrap().stdin.as_mut().unwrap().write_all(&[command]).unwrap();
        let peer = self.peer.as_mut().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut acknowledgement = [0];
        peer.read_exact(&mut acknowledgement).unwrap();
        assert_eq!(acknowledgement, [command]);
    }

    fn join(&mut self) {
        assert!(self.child.take().unwrap().wait().unwrap().success());
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if child.try_wait().unwrap().is_none() {
                child.kill().unwrap();
                child.wait().unwrap();
            }
        }
        drop(self.peer.take());
        fs::remove_file(self.root.join("peer")).unwrap();
        fs::remove_dir(&self.root).unwrap();
    }
}

#[test]
fn kernel_task_name_bytes_do_not_change_process_identity() {
    let names: &[(&str, &[u8])] = &[
        ("ascii", b"renamed-peer"),
        ("parentheses", b"space ) ) name"),
        ("newline", b"line\nname"),
        ("unicode", "name-\u{e9}".as_bytes()),
        ("invalid-ff", b"name-\xff"),
        ("invalid-80", b"name-\x80"),
        ("incomplete", b"name-\xc3"),
        ("unicode-truncated", "abcdefghijklmn\u{e9}".as_bytes()),
    ];
    for &(kind, name) in names {
        let mut owner = Owner::spawn_with_environment(1, false, None, &[
            ("LINUX_IDENTITY_NEXT_COMM", OsString::from_vec(name.to_vec())),
        ]);
        let principal = linux_kernel_process_identity_by_pid(owner.pid()).unwrap();
        assert_eq!(principal.uid, owner.credentials().uid);
        let snapshot = linux_process_identity_fields_by_pid(owner.pid()).unwrap();
        let parent = linux_proc_parent_pid(owner.pid()).unwrap();
        assert_eq!(parent, std::process::id());
        owner.mutate(b'n');
        let kernel_name = &name[..name.len().min(15)];
        let invalid = std::str::from_utf8(kernel_name).is_err();
        let raw = fs::read(format!("/proc/{}/stat", owner.pid())).unwrap();
        let mut prefix = format!("{} (", owner.pid()).into_bytes();
        prefix.extend_from_slice(kernel_name);
        prefix.extend_from_slice(b") ");
        assert!(raw.starts_with(&prefix), "actual kernel task name differs: {kind}");
        let identity_preserved = matches!(linux_kernel_process_identity_by_pid(owner.pid()),
            Ok(actual) if actual == principal);
        let snapshot_preserved = matches!(linux_process_identity_fields_by_pid(owner.pid()),
            Ok(actual) if actual == snapshot);
        let parent_preserved = matches!(linux_proc_parent_pid(owner.pid()), Ok(actual) if actual == parent);
        let live = linux_process_identity_is_live(&principal);
        assert_eq!(owner.credentials().uid, principal.uid);
        let correct = identity_preserved && snapshot_preserved && parent_preserved && live;
        owner.request_exit();
        owner.join();
        assert!(correct, "{kind}");
    }
}

#[test]
fn kernel_cmdline_preserves_empty_argument_positions() {
    fn roles(args: &[String]) -> [bool; 5] {
        [
            user_owned_main_server_argv_is_expected(args),
            linux_service_owned_password_client_argv_is_expected(args),
            cm_process_argv_is_expected(args, "--cm"),
            cm_process_argv_is_expected(args, "--cm-no-ui"),
            helper_server_argv_is_expected(args),
        ]
    }
    let layouts: &[&[&str]] = &[
        &[], &["--password"], &["--password-stdin"], &["--server"],
        &["--server", crate::common::SERVICE_OWNED_SERVER_ARG],
        &["--cm"], &["--cm-no-ui"],
    ];
    for (layout, tail) in layouts.iter().enumerate() {
        let base: Vec<String> = std::iter::once("/kernel/argv-probe")
            .chain(tail.iter().copied()).map(str::to_owned).collect();
        let expected_roles = roles(&base);
        // Only its own helpers know the service child as a server. The supervisor reaches it
        // by descriptor.
        if tail.contains(&crate::common::SERVICE_OWNED_SERVER_ARG) {
            assert_eq!(expected_roles, [false, false, false, false, true]);
        }
        assert!(expected_roles.iter().any(|&allowed| allowed));
        let mut variants = vec![("ordinary", None, base.clone())];
        let mut empty_name = base.clone();
        empty_name[0].clear();
        variants.push(("empty-name", None, empty_name));
        for position in 0..=base.len() {
            let mut extra = base.clone();
            extra.insert(position, String::new());
            variants.push(("extra-empty", Some(position), extra));
        }
        for (kind, position, expected) in variants {
            let argv: Vec<_> = expected.iter().map(OsString::from).collect();
            let mut owner = Owner::spawn_with_argv(1, false, Some(&argv));
            assert_eq!(owner.credentials().uid, unsafe { geteuid() });
            let kernel = fs::read(format!("/proc/{}/cmdline", owner.pid())).unwrap();
            let mut expected_bytes = Vec::new();
            for argument in &expected {
                expected_bytes.extend_from_slice(argument.as_bytes());
                expected_bytes.push(0);
            }
            assert_eq!(kernel, expected_bytes, "exec argv and actual kernel data differ");
            let expected_admission = if kind == "extra-empty" { [false; 5] } else { expected_roles };
            let actual = linux_proc_cmdline_args(owner.pid());
            let correct = match &actual {
                Ok(args) => args.iter().map(Vec::as_slice).eq(expected.iter().map(String::as_bytes))
                    && roles(&args.iter().cloned().map(String::from_utf8)
                        .collect::<Result<Vec<_>, _>>().unwrap()) == expected_admission,
                Err(_) => expected.len() > 3 && expected_admission == [false; 5],
            };
            owner.request_exit();
            owner.join();
            assert!(correct, "{layout} {kind} {position:?}");
        }
    }
}

#[test]
fn kernel_role_argv_bounds_refuse_before_argument_allocation() {
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap();
    assert_eq!(page, 4096, "native fixture requires the admitted x86_64 page size");
    let string_limit = page * 32;
    let layouts: &[&[&str]] = &[
        &[], &["--password"], &["--password-stdin"], &["--server"],
        &["--server", crate::common::SERVICE_OWNED_SERVER_ARG],
        &["--cm"], &["--cm-no-ui"],
    ];
    for (layout, tail) in layouts.iter().enumerate() {
        let mut argv = vec![OsString::from_vec(vec![b'A'; string_limit - 1])];
        argv.extend(tail.iter().map(|arg| OsString::from(*arg)));
        let mut owner = Owner::spawn_with_argv(1, false, Some(&argv));
        assert_eq!(owner.credentials().uid, unsafe { geteuid() });
        let actual = linux_proc_cmdline_args(owner.pid()).unwrap();
        assert_eq!(actual[0], vec![b'A'; string_limit - 1]);
        assert!(actual[1..].iter().map(Vec::as_slice).eq(tail.iter().map(|arg| arg.as_bytes())));
        let raw = fs::read(format!("/proc/{}/cmdline", owner.pid())).unwrap();
        assert_eq!(actual.iter().flat_map(|arg| arg.iter().copied().chain(std::iter::once(0)))
            .collect::<Vec<_>>(), raw);
        owner.request_exit();
        owner.join();
    }
    for kind in ["count", "rewritten-nuls", "bytes"] {
        let argv = match kind {
            "count" => vec![OsString::from("probe"), OsString::from("--server"),
                OsString::from(crate::common::SERVICE_OWNED_SERVER_ARG), OsString::new()],
            "rewritten-nuls" => vec![OsString::from_vec(vec![b'A'; 65535])],
            "bytes" => vec![OsString::from_vec(vec![b'A'; string_limit - 1]); 4],
            _ => unreachable!(),
        };
        let mut owner = Owner::spawn_with_argv(1, false, Some(&argv));
        if kind == "rewritten-nuls" { owner.mutate(b'z'); }
        let raw = fs::read(format!("/proc/{}/cmdline", owner.pid())).unwrap();
        match kind {
            "count" => assert_eq!(raw.split(|&byte| byte == 0).count() - 1, 4),
            "rewritten-nuls" => { assert_eq!(raw.len(), 65536); assert!(raw.iter().all(|&byte| byte == 0)); }
            "bytes" => assert_eq!(raw.len(), string_limit * 4),
            _ => unreachable!(),
        }
        let actual = linux_proc_cmdline_args(owner.pid());
        let refused = actual.is_err();
        owner.request_exit();
        owner.join();
        assert!(refused, "{kind}");
    }
}

#[test]
fn kernel_process_identity_preserves_non_utf8_argv_bytes() {
    let layouts: &[&[&str]] = &[
        &[], &["--password"], &["--password-stdin"], &["--server"],
        &["--server", crate::common::SERVICE_OWNED_SERVER_ARG],
        &["--cm"], &["--cm-no-ui"],
    ];
    for (layout, tail) in layouts.iter().enumerate() {
        let mut initial = vec![b"/kernel/argv-\x80".to_vec()];
        initial.extend(tail.iter().map(|argument| argument.as_bytes().to_vec()));
        let argv: Vec<_> = initial.iter().cloned().map(OsString::from_vec).collect();
        let mut owner = Owner::spawn_with_argv(1, false, Some(&argv));
        assert_eq!(owner.credentials().uid, unsafe { geteuid() });
        let before = linux_process_identity_fields_by_pid(owner.pid()).unwrap();
        owner.mutate_argument();
        let after = linux_process_identity_fields_by_pid(owner.pid()).unwrap();
        let mut changed = initial.clone();
        changed[0] = b"/kernel/argv-\x81".to_vec();
        let kernel = fs::read(format!("/proc/{}/cmdline", owner.pid())).unwrap();
        let expected_kernel: Vec<_> = changed.iter().flat_map(|argument|
            argument.iter().copied().chain(std::iter::once(0))).collect();
        assert_eq!(kernel, expected_kernel);
        assert_eq!((before.pid, before.uid, &before.start_time, &before.cm_launch_token, before.cm_launch_parent),
            (after.pid, after.uid, &after.start_time, &after.cm_launch_token, after.cm_launch_parent));
        let correct = before.argv == initial && after.argv == changed && before != after;
        owner.request_exit();
        owner.join();
        assert!(correct, "{layout} changed");

        let mut unicode = initial;
        unicode[0] = "/kernel/argv-\u{fffd}".as_bytes().to_vec();
        let argv: Vec<_> = unicode.iter().cloned().map(OsString::from_vec).collect();
        let mut control = Owner::spawn_with_argv(1, false, Some(&argv));
        let identity = linux_process_identity_fields_by_pid(control.pid()).unwrap();
        let correct = identity.argv == unicode && before.argv != identity.argv && after.argv != identity.argv;
        control.request_exit();
        control.join();
        assert!(correct, "{layout} unicode");
    }
}

#[test]
fn kernel_role_environment_rejects_duplicate_keys() {
    for (label, key, first, second) in [
        ("cm", crate::common::CM_LAUNCH_TOKEN_ENV,
            format!("{}=", "A".repeat(43)), format!("{}A=", "B".repeat(42))),
    ] {
        let prefix = format!("{key}=");
        let mut healthy = Owner::spawn_with_environment(1, false, None, &[(key, OsString::from(&first))]);
        assert_eq!(healthy.credentials().uid, unsafe { geteuid() });
        let raw = fs::read(format!("/proc/{}/environ", healthy.pid())).unwrap();
        let values: Vec<_> = raw.split(|byte| *byte == 0)
            .filter_map(|entry| entry.strip_prefix(prefix.as_bytes())).collect();
        assert_eq!(values, [first.as_bytes()]);
        assert_eq!(linux_proc_environ_value(healthy.pid(), key).unwrap(), first);
        assert!(linux_process_identity_fields_by_pid(healthy.pid()).is_ok());
        healthy.request_exit();
        healthy.join();
        for (kind, left, right) in [
            ("same", first.as_str(), first.as_str()),
            ("conflict", first.as_str(), second.as_str()),
            ("reversed", second.as_str(), first.as_str()),
            ("empty", "", ""), ("empty-first", "", first.as_str()),
        ] {
            let mut owner = Owner::spawn_with_environment(1, false, None, &[
                (key, OsString::from(left)),
                ("LINUX_IDENTITY_DUP_ENV_KEY", OsString::from(key)),
                ("LINUX_IDENTITY_DUP_ENV_VALUE", OsString::from(right)),
            ]);
            assert_eq!(owner.credentials().uid, unsafe { geteuid() });
            let raw = fs::read(format!("/proc/{}/environ", owner.pid())).unwrap();
            let values: Vec<_> = raw.split(|byte| *byte == 0)
                .filter_map(|entry| entry.strip_prefix(prefix.as_bytes())).collect();
            assert_eq!(values, [left.as_bytes(), right.as_bytes()]);
            let refused = linux_proc_environ_value(owner.pid(), key).is_err();
            let snapshot = linux_process_identity_fields_by_pid(owner.pid());
            let snapshot_expected = snapshot.is_err();
            let correct = refused && snapshot_expected;
            owner.request_exit();
            owner.join();
            assert!(correct, "{kind}");
        }
    }
}

#[test]
fn kernel_role_environment_rejects_invalid_utf8_without_rewriting_values() {
    let key = crate::common::CM_LAUNCH_TOKEN_ENV;
    let raw_value = |pid| {
        let raw = fs::read(format!("/proc/{pid}/environ")).unwrap();
        let prefix = format!("{key}=");
        let values: Vec<_> = raw.split(|byte| *byte == 0)
            .filter_map(|entry| entry.strip_prefix(prefix.as_bytes())).collect();
        assert!(values.len() <= 1);
        values.first().map(|value| value.to_vec())
    };
    let mut invalid = Owner::spawn_with_environment(1, false, None, &[
        (key, OsString::from_vec(b"role-\x80".to_vec())),
        ("LINUX_IDENTITY_ENV_KEY", OsString::from(key)),
    ]);
    let principal = linux_kernel_process_identity_by_pid(invalid.pid()).unwrap();
    assert_eq!(principal.uid, invalid.credentials().uid);
    let argv = linux_proc_cmdline_args(invalid.pid()).unwrap();
    assert_eq!(raw_value(invalid.pid()), Some(b"role-\x80".to_vec()));
    let first = linux_proc_environ_value(invalid.pid(), key);
    let first_snapshot = linux_process_identity_fields_by_pid(invalid.pid());
    invalid.mutate(b'e');
    assert_eq!(raw_value(invalid.pid()), Some(b"role-\x81".to_vec()));
    let second = linux_proc_environ_value(invalid.pid(), key);
    let second_snapshot = linux_process_identity_fields_by_pid(invalid.pid());
    assert_eq!(linux_kernel_process_identity_by_pid(invalid.pid()).unwrap(), principal);
    assert_eq!(linux_proc_cmdline_args(invalid.pid()).unwrap(), argv);
    let correct = first.is_err() && second.is_err()
        && first_snapshot.is_err() && second_snapshot.is_err();
    let aliases = matches!((&first, &second), (Ok(a), Ok(b)) if a == b);
    invalid.request_exit();
    invalid.join();
    assert!(correct);
    let ascii = format!("{}=", "A".repeat(43));
    let unicode = "role-\u{fffd}".to_owned();
    for (kind, value) in [
        ("ascii", Some(ascii.as_str())), ("unicode", Some(unicode.as_str())),
        ("empty", Some("")), ("missing", None), ("unrelated-invalid", Some(ascii.as_str())),
    ] {
        let mut environment = Vec::new();
        if let Some(value) = value { environment.push((key, OsString::from(value))); }
        if kind == "unrelated-invalid" {
            environment.push(("LINUX_IDENTITY_OTHER_RAW", OsString::from_vec(vec![0xff])));
        }
        let mut control = Owner::spawn_with_environment(1, false, None, &environment);
        assert_eq!(control.credentials().uid, principal.uid);
        assert_eq!(raw_value(control.pid()), value.map(|value| value.as_bytes().to_vec()));
        if kind == "unrelated-invalid" {
            let raw = fs::read(format!("/proc/{}/environ", control.pid())).unwrap();
            assert!(raw.split(|byte| *byte == 0).any(|entry| entry == b"LINUX_IDENTITY_OTHER_RAW=\xff"));
        }
        let actual = linux_proc_environ_value(control.pid(), key).unwrap();
        let snapshot = linux_process_identity_fields_by_pid(control.pid()).unwrap();
        let correct = actual == value.unwrap_or_default() && snapshot.cm_launch_token == actual;
        if kind == "unicode" {
            assert_ne!(actual.as_bytes(), b"role-\x80");
            assert_ne!(actual.as_bytes(), b"role-\x81");
        }
        control.request_exit();
        control.join();
        assert!(correct, "{kind}");
    }
}

#[test]
fn nondumpable_peer_keeps_its_effective_uid() {
    let mut all_correct = true;
    for dumpable in [1, 0] {
        let mut owner = Owner::spawn(dumpable, false);
        let peer = owner.credentials();
        assert_eq!(peer.uid, unsafe { geteuid() });
        let inode_uid = fs::metadata(format!("/proc/{}", owner.pid())).unwrap().uid();
        assert_eq!(inode_uid, peer.uid);
        let file_uid = fs::metadata(format!("/proc/{}/status", owner.pid())).unwrap().uid();
        assert_eq!(file_uid == peer.uid, dumpable == 1);
        let identity = linux_kernel_process_identity_by_pid(owner.pid()).unwrap();
        let correct = identity.uid == peer.uid;
        all_correct &= correct;
        owner.request_exit();
        owner.join();
    }
    assert!(all_correct, "procfs inode ownership is not the process principal");
}

#[test]
fn exited_unreaped_peer_is_not_live() {
    let mut owner = Owner::spawn(1, false);
    let identity = linux_kernel_process_identity_by_pid(owner.pid()).unwrap();
    assert_eq!(identity.uid, owner.credentials().uid);
    assert!(linux_process_identity_is_live(&identity));
    let mut wrong_uid = identity.clone(); wrong_uid.uid ^= 1;
    let mut wrong_start = identity.clone(); wrong_start.start_time.push('0');
    assert!(!linux_process_identity_is_live(&wrong_uid));
    assert!(!linux_process_identity_is_live(&wrong_start));
    owner.signal(19);
    owner.await_state('T');
    assert!(linux_process_identity_is_live(&identity));
    owner.signal(18);
    owner.await_state('S');
    assert!(linux_process_identity_is_live(&identity));
    owner.request_exit();
    owner.await_state('Z');
    assert_eq!(linux_proc_start_time(owner.pid()).unwrap(), identity.start_time);
    let socket_uid = owner.credentials().uid;
    let admitted = linux_kernel_process_identity_by_pid(owner.pid()).is_ok();
    let live = linux_process_identity_is_live(&identity);
    owner.join();
    assert!(!linux_process_identity_is_live(&identity));
    assert!(!admitted && !live, "an unreaped exited peer cannot supply live identity");
}

#[test]
fn exited_leader_with_live_worker_keeps_process_identity() {
    fn descriptors() -> usize {
        fs::read_dir("/proc/thread-self/fd").unwrap().map(Result::unwrap).count()
    }
    let mut owner = Owner::spawn(1, true);
    owner.await_state('Z');
    let identity = linux_kernel_process_identity_by_pid(owner.pid()).unwrap();
    assert_eq!(identity.uid, owner.credentials().uid);
    let before = descriptors();
    for _ in 0..128 { assert!(linux_process_identity_is_live(&identity)); }
    let after_live = descriptors();
    assert_eq!(before, after_live);
    owner.request_exit();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let status = fs::read_to_string(format!("/proc/{}/status", owner.pid())).unwrap();
        if status.lines().find_map(|line| line.strip_prefix("Threads:")).unwrap().trim() == "1" { break; }
        assert!(Instant::now() < deadline, "worker did not retire");
        std::thread::sleep(Duration::from_millis(1));
    }
    let retired = linux_process_identity_is_live(&identity);
    let terminal_before = descriptors();
    for _ in 0..128 { assert_eq!(linux_process_identity_is_live(&identity), retired); }
    let terminal_after = descriptors();
    assert_eq!(terminal_before, terminal_after);
    owner.join();
    assert!(!retired, "an exited thread group is not live");
}
