//! The clipboard listener with a real X server. `scripts/native-tests.py` starts the server, and each test alone:
//! they count what the whole process has open.

use super::*;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;
use hbb_common::libc;
use x11rb_listener as x11rb;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, CreateWindowAux, WindowClass};
use x11rb::protocol::xfixes;

fn wait_finished(thread: &JoinHandle<()>, deadline: Instant) -> bool {
    while !thread.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    thread.is_finished()
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn a_listener_starts_when_nobody_waits_for_it() {
    struct ObserverLog(AtomicUsize);
    impl log::Log for ObserverLog {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool { true }
        fn log(&self, record: &log::Record<'_>) {
            if record.args().to_string() == "Clipboard listener startup observer retired" {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        fn flush(&self) {}
    }
    static OBSERVER_LOG: ObserverLog = ObserverLog(AtomicUsize::new(0));
    log::set_logger(&OBSERVER_LOG).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
    let subscribers = Subscribers::default();
    let (sender, receiver) = channel();
    drop(receiver);
    let thread = start_clipboard_master_thread(
        Handler { subscribers: Arc::clone(&subscribers) },
        Arc::clone(&subscribers),
        sender,
    ).unwrap();
    assert!(wait_finished(&thread, Instant::now() + Duration::from_secs(2)));
    thread.join().unwrap();
    assert_eq!(OBSERVER_LOG.0.load(Ordering::Relaxed), 1,
               "retired observer did not reach the successfully constructed master");
    assert!(subscribers.lock().unwrap().terminal.is_some());
}

fn resources() -> (usize, usize) {
    (
        std::fs::read_dir("/proc/self/task").unwrap().count(),
        std::fs::read_dir("/proc/self/fd").unwrap().count(),
    )
}

fn assert_resources_retired(baseline: (usize, usize)) {
    // pthread_join observes clear_child_tid before Linux unlinks the task from
    // /proc. Keep join and kernel task absence as separate required observations.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let actual = resources();
        assert_eq!(actual.1, baseline.1, "joined retirement retained descriptors");
        if actual.0 == baseline.0 {
            return;
        }
        assert!(Instant::now() < deadline, "joined retirement retained tasks: {baseline:?} -> {actual:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn change_and_observe(
    connection: &x11rb::rust_connection::RustConnection,
    selection: u32,
    windows: [u32; 2],
    receivers: &[&CallbackReceiver],
) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut observed = vec![false; receivers.len()];
    let mut sequence = 0;
    while observed.iter().any(|received| !received) {
        assert!(Instant::now() < deadline, "actual XFixes callback did not arrive");
        connection.set_selection_owner(windows[sequence % 2], selection, x11rb::CURRENT_TIME)
            .unwrap().check().unwrap();
        assert_eq!(connection.get_selection_owner(selection).unwrap().reply().unwrap().owner,
                   windows[sequence % 2]);
        connection.flush().unwrap();
        sequence += 1;
        for (receiver, received) in receivers.iter().zip(&mut observed) {
            if !*received {
                match receiver.recv_timeout(Duration::from_millis(30)) {
                    Some(CallbackResult::Next) => *received = true,
                    None => {},
                    _ => panic!("healthy native listener returned a terminal result"),
                }
            }
        }
        while connection.poll_for_event().unwrap().is_some() {}
    }
}

fn native_selection_driver() -> (x11rb::rust_connection::RustConnection, u32, [u32; 2]) {
    let (connection, screen) = x11rb::connect(None).unwrap();
    let root = connection.setup().roots[screen].root;
    let windows = [connection.generate_id().unwrap(), connection.generate_id().unwrap()];
    for window in windows {
        connection.create_window(x11rb::COPY_DEPTH_FROM_PARENT, window, root,
                                 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0,
                                 &CreateWindowAux::new()).unwrap().check().unwrap();
    }
    let selection = connection.intern_atom(false, b"CLIPBOARD").unwrap().reply().unwrap().atom;
    xfixes::query_version(&connection, 5, 0).unwrap().reply().unwrap();
    xfixes::select_selection_input(&connection, root, selection,
                                  xfixes::SelectionEventMask::SET_SELECTION_OWNER).unwrap().check().unwrap();
    (connection, selection, windows)
}

fn root_children(connection: &x11rb::rust_connection::RustConnection) -> Vec<u32> {
    let root = connection.setup().roots[0].root;
    let mut children = connection.query_tree(root).unwrap().reply().unwrap().children;
    children.sort_unstable();
    children
}

fn assert_native_window_retired(connection: &x11rb::rust_connection::RustConnection, baseline: &[u32]) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while root_children(connection) != baseline {
        assert!(Instant::now() < deadline, "owned native clipboard window survived joined retirement");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn a_display_that_is_refused_leaves_nothing_behind() {
    let display = std::env::var("DISPLAY").unwrap();
    let baseline = resources();
    std::env::set_var("DISPLAY", "127.0.0.1:94.0");
    assert!(subscribe("invalid-native-display".to_owned()).is_err());
    std::env::set_var("DISPLAY", display);
    {
        let listener = CLIPBOARD_LISTENER.lock().unwrap();
        assert!(listener.handle.is_none());
        let registry = listener.subscribers.lock().unwrap();
        assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
    }
    assert_resources_retired(baseline);
    let (connection, selection, windows) = native_selection_driver();
    let native_baseline = resources();
    let children = root_children(&connection);
    let (owner, receiver) = subscribe("after-native-startup-failure".to_owned()).unwrap();
    change_and_observe(&connection, selection, windows, &[&receiver]);
    drop(receiver);
    drop(owner);
    assert_native_window_retired(&connection, &children);
    assert_resources_retired(native_baseline);
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn a_thread_that_is_refused_leaves_nothing_behind() {
    struct ThreadLimit(libc::rlimit);
    impl Drop for ThreadLimit {
        fn drop(&mut self) {
            // Only this isolated process's soft limit was changed; the hard limit is retained.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &self.0) }, 0);
        }
    }
    let mut original = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut original) }, 0);
    let limited = libc::rlimit { rlim_cur: 0, rlim_max: original.rlim_max };
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &limited) }, 0);
    let limit = ThreadLimit(original);
    match std::thread::Builder::new().spawn(|| {}) {
        Err(error) => assert_eq!(error.raw_os_error(), Some(libc::EAGAIN)),
        Ok(thread) => {
            thread.join().unwrap();
            panic!("isolated thread limit did not cause a real kernel denial");
        }
    }
    let baseline = resources();
    for _ in 0..4 {
        let error = match subscribe("thread-budget".to_owned()) {
            Err(error) => error,
            Ok(_) => panic!("native clipboard worker ignored the thread limit"),
        };
        assert_eq!(error.downcast_ref::<io::Error>().unwrap().raw_os_error(), Some(libc::EAGAIN));
        {
            let listener = CLIPBOARD_LISTENER.lock().unwrap();
            assert!(listener.handle.is_none());
            let registry = listener.subscribers.lock().unwrap();
            assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
        }
        assert_resources_retired(baseline);
    }
    drop(limit);
    let (connection, selection, windows) = native_selection_driver();
    let native_baseline = resources();
    let children = root_children(&connection);
    let (owner, receiver) = subscribe("thread-budget".to_owned()).unwrap();
    change_and_observe(&connection, selection, windows, &[&receiver]);
    drop(receiver);
    drop(owner);
    assert_native_window_retired(&connection, &children);
    assert_resources_retired(native_baseline);
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn the_last_subscriber_ends_the_listener_in_busy_traffic() {
    let (connection, selection, windows) = native_selection_driver();
    let root = connection.setup().roots[0].root;
    // Remove only the fixture's redundant observer, not the production subscription.
    xfixes::select_selection_input(&connection, root, selection,
                                  xfixes::SelectionEventMask::default()).unwrap().check().unwrap();
    let baseline = resources();
    let children = root_children(&connection);
    struct StopTraffic(Arc<AtomicBool>);
    impl Drop for StopTraffic {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    for cycle in 0..4 {
        let stop = Arc::new(AtomicBool::new(false));
        let acknowledged = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|scope| {
            let stop_on_exit = StopTraffic(Arc::clone(&stop));
            let writer_stop = Arc::clone(&stop);
            let writer_acknowledged = Arc::clone(&acknowledged);
            let (ready, started) = channel();
            let producer = scope.spawn(move || {
                let (writer, _) = x11rb::connect(None).unwrap();
                ready.send(()).unwrap();
                let mut changes = 0;
                let mut writes = Vec::with_capacity(64);
                while !writer_stop.load(Ordering::Acquire) {
                    assert!(changes < 1_048_576, "busy fixture exceeded its request budget");
                    for change in 0..64 {
                        writes.push(writer.set_selection_owner(windows[change % 2], selection, x11rb::CURRENT_TIME)
                            .unwrap());
                    }
                    writer.flush().unwrap();
                    assert_eq!(writer.get_selection_owner(selection).unwrap().reply().unwrap().owner, windows[1]);
                    for write in writes.drain(..) {
                        write.check().unwrap();
                    }
                    changes += 64;
                    writer_acknowledged.store(changes, Ordering::Release);
                }
                changes
            });
            started.recv_timeout(Duration::from_secs(1)).unwrap();
            let live_producer_baseline = resources();
            let (first, first_receiver) = subscribe(format!("busy-first-{cycle}")).unwrap();
            let (last, last_receiver) = subscribe(format!("busy-last-{cycle}")).unwrap();
            assert!(matches!(first_receiver.recv_timeout(Duration::from_secs(3)), Some(CallbackResult::Next)));
            assert!(matches!(last_receiver.recv_timeout(Duration::from_secs(3)), Some(CallbackResult::Next)));
            assert_eq!(root_children(&connection).len(), children.len() + 1);
            drop(first_receiver);
            drop(first);
            assert!(CLIPBOARD_LISTENER.lock().unwrap().handle.is_some());
            assert!(matches!(last_receiver.recv_timeout(Duration::from_secs(3)), Some(CallbackResult::Next)));
            let before_retirement = acknowledged.load(Ordering::Acquire);
            assert!(before_retirement >= 64 && !producer.is_finished());
            let retiring = Instant::now();
            drop(last_receiver);
            drop(last);
            let retirement = retiring.elapsed();
            assert!(retirement < Duration::from_secs(1), "busy listener retirement exceeded one second");
            {
                let listener = CLIPBOARD_LISTENER.lock().unwrap();
                assert!(listener.handle.is_none());
                let registry = listener.subscribers.lock().unwrap();
                assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
            }
            let after_join = acknowledged.load(Ordering::Acquire);
            let deadline = Instant::now() + Duration::from_secs(1);
            while acknowledged.load(Ordering::Acquire) == after_join {
                assert!(Instant::now() < deadline && !producer.is_finished(), "producer did not continue after listener join");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_native_window_retired(&connection, &children);
            assert_resources_retired(live_producer_baseline);
            assert!(!producer.is_finished());
            drop(stop_on_exit);
            let changes = producer.join().unwrap();
            assert_resources_retired(baseline);
        });
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn a_silent_server_is_given_up() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use x11rb::x11_utils::Serialize;

    let display = std::env::var("DISPLAY").unwrap();
    let (connection, selection, windows) = native_selection_driver();
    let setup = connection.setup().serialize();
    let baseline = resources();
    let children = root_children(&connection);
    for case in ["silent", "fragmented", "first-reply"] {
        let path = "/tmp/.X11-unix/X95";
        assert!(!std::path::Path::new(path).exists());
        let listener = UnixListener::bind(path).unwrap();
        let setup = setup.clone();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            socket.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut header = [0u8; 12];
            socket.read_exact(&mut header).unwrap();
            assert_eq!(header[0], b'l');
            assert_eq!(u16::from_le_bytes([header[2], header[3]]), 11);
            let auth_name = u16::from_le_bytes([header[6], header[7]]) as usize;
            let auth_data = u16::from_le_bytes([header[8], header[9]]) as usize;
            let auth_size = ((auth_name + 3) & !3) + ((auth_data + 3) & !3);
            assert!(auth_size <= 512);
            socket.read_exact(&mut vec![0u8; auth_size]).unwrap();
            if case == "fragmented" {
                // Never complete the eight-byte setup header. Drip progress must not
                // restart the production connection's one startup budget.
                for byte in &setup[..7] {
                    socket.write_all(&[*byte]).unwrap();
                    std::thread::sleep(Duration::from_millis(400));
                }
            } else if case == "first-reply" {
                socket.write_all(&setup).unwrap();
                let mut request = [0u8; 4];
                socket.read_exact(&mut request).unwrap();
                assert_eq!(request[0], 98, "production did not request native extension metadata");
                let length = u16::from_le_bytes([request[2], request[3]]) as usize * 4;
                assert!((4..=512).contains(&length));
                socket.read_exact(&mut vec![0u8; length - 4]).unwrap();
            }
            let mut byte = [0u8; 1];
            match socket.read(&mut byte) {
                Ok(0) => true,
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => false,
                result => panic!("unexpected stalled peer outcome: {result:?}"),
            }
        });
        std::env::set_var("DISPLAY", ":95.0");
        let started = Instant::now();
        let result = subscribe("startup-budget".to_owned());
        let elapsed = started.elapsed();
        std::env::set_var("DISPLAY", &display);
        let closed = peer.join().unwrap();
        std::fs::remove_file(path).unwrap();
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("stalled native startup was admitted"),
        };
        assert!(error.to_string().contains("X11 clipboard startup deadline expired"),
                "stalled startup was not classified by its own deadline: {error}");
        assert!(closed && elapsed < Duration::from_secs(4), "native startup did not cancel its exact socket in time");
        {
            let listener = CLIPBOARD_LISTENER.lock().unwrap();
            assert!(listener.handle.is_none());
            let registry = listener.subscribers.lock().unwrap();
            assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
        }
        assert_resources_retired(baseline);
        let (owner, receiver) = subscribe("startup-budget".to_owned()).unwrap();
        change_and_observe(&connection, selection, windows, &[&receiver]);
        drop(receiver);
        drop(owner);
        assert_native_window_retired(&connection, &children);
        assert_resources_retired(baseline);
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn an_old_subscription_does_not_end_the_new_one_of_the_same_name() {
    let (connection, selection, windows) = native_selection_driver();
    let baseline = resources();
    let children = root_children(&connection);
    for keep_other in [false, true] {
        for retire_receiver in [false, true] {
            let other = keep_other.then(|| subscribe("replacement-survivor".to_owned()).unwrap());
            let (old_owner, old_receiver) = subscribe("replacement".to_owned()).unwrap();
            let mut old_receiver = Some(old_receiver);
            let before = root_children(&connection);
            assert_eq!(before.len(), children.len() + 1);
            assert!(subscribe("replacement".to_owned()).is_err());
            assert_eq!(root_children(&connection), before,
                       "duplicate admission changed the native listener");
            let mut receivers = vec![old_receiver.as_ref().unwrap()];
            if let Some((_, receiver)) = &other { receivers.push(receiver); }
            change_and_observe(&connection, selection, windows, &receivers);
            drop(receivers);

            if retire_receiver {
                drop(old_receiver.take());
            } else {
                old_owner.close();
                assert!(matches!(old_receiver.as_ref().unwrap().recv_timeout(Duration::from_secs(1)),
                                 Some(CallbackResult::Stop)));
            }
            if keep_other {
                assert_eq!(root_children(&connection), before);
            } else {
                assert_native_window_retired(&connection, &children);
                assert_resources_retired(baseline);
            }

            let (current, receiver) = subscribe("replacement".to_owned()).unwrap();
            let replacement_children = root_children(&connection);
            assert_eq!(replacement_children.len(), children.len() + 1);
            old_owner.close();
            std::thread::scope(|scope| {
                let owner = scope.spawn(move || drop(old_owner));
                let receiver = scope.spawn(move || drop(old_receiver));
                owner.join().unwrap();
                receiver.join().unwrap();
            });
            assert_eq!(root_children(&connection), replacement_children,
                       "stale retirement removed the replacement's native window");
            let mut receivers = vec![&receiver];
            if let Some((_, receiver)) = &other { receivers.push(receiver); }
            change_and_observe(&connection, selection, windows, &receivers);
            drop(receivers);
            drop(receiver);
            drop(current);
            if let Some((owner, receiver)) = other {
                change_and_observe(&connection, selection, windows, &[&receiver]);
                drop(receiver);
                drop(owner);
            }
            assert_native_window_retired(&connection, &children);
            assert_resources_retired(baseline);
        }
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn only_the_right_cookie_opens_the_server() {
    let correct = std::env::var("XAUTHORITY").unwrap();
    // Keep one FIFO writer live; another FIFO has no writer at all. The
    // production loader must refuse both without waiting for stream input.
    let _writer = std::fs::OpenOptions::new().read(true).write(true)
        .open(std::env::var("CLIPBOARD_TEST_WRITER_AUTHORITY").unwrap()).unwrap();
    let (connection, selection, windows) = native_selection_driver();
    let baseline = resources();
    let children = root_children(&connection);
    let (owner, receiver) = subscribe("cookie-authority".to_owned()).unwrap();
    // The startup budget must be disarmed once registration commits; it is not
    // a lifetime limit on a healthy native clipboard connection.
    std::thread::sleep(Duration::from_millis(3200));
    change_and_observe(&connection, selection, windows, &[&receiver]);
    drop(receiver);
    drop(owner);
    assert_native_window_retired(&connection, &children);
    assert_resources_retired(baseline);
    for (variable, expected) in [
        ("CLIPBOARD_TEST_BAD_AUTHORITY", "X11 setup failed"),
        ("CLIPBOARD_TEST_EMPTY_AUTHORITY", "X11 setup failed"),
        ("CLIPBOARD_TEST_ABSENT_AUTHORITY", "X11 setup failed"),
        ("CLIPBOARD_TEST_FIFO_AUTHORITY", "X11 clipboard authority is not a regular file"),
        ("CLIPBOARD_TEST_WRITER_AUTHORITY", "X11 clipboard authority is not a regular file"),
        ("CLIPBOARD_TEST_FIFO_LINK_AUTHORITY", "X11 clipboard authority is not a regular file"),
        ("CLIPBOARD_TEST_DIRECTORY_AUTHORITY", "X11 clipboard authority is not a regular file"),
        ("CLIPBOARD_TEST_LARGE_AUTHORITY", "X11 clipboard authority exceeds 1 MiB"),
        ("CLIPBOARD_TEST_TRUNCATED_AUTHORITY", "Malformed X11 clipboard authority"),
        ("CLIPBOARD_TEST_TRAILING_AUTHORITY", "Malformed X11 clipboard authority"),
        ("CLIPBOARD_TEST_UNREADABLE_AUTHORITY", "Permission denied"),
        ("CLIPBOARD_TEST_FIRST_AUTHORITY", "X11 setup failed"),
    ] {
        std::env::set_var("XAUTHORITY", std::env::var(variable).unwrap());
        let started = Instant::now();
        let result = subscribe("cookie-authority".to_owned());
        let elapsed = started.elapsed();
        std::env::set_var("XAUTHORITY", &correct);
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("native cookie-authenticated server admitted {variable}"),
        };
        assert!(error.to_string().contains(expected), "wrong refusal for {variable}: {error}");
        assert!(elapsed < Duration::from_secs(1), "authority-file refusal was not prompt: {variable}");
        {
            let listener = CLIPBOARD_LISTENER.lock().unwrap();
            assert!(listener.handle.is_none());
            let registry = listener.subscribers.lock().unwrap();
            assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
        }
        assert_resources_retired(baseline);
        let (owner, receiver) = subscribe("cookie-authority".to_owned()).unwrap();
        change_and_observe(&connection, selection, windows, &[&receiver]);
        drop(receiver);
        drop(owner);
        assert_native_window_retired(&connection, &children);
        assert_resources_retired(baseline);
    }
    for variable in ["CLIPBOARD_TEST_LINK_AUTHORITY", "CLIPBOARD_TEST_BOUNDARY_AUTHORITY",
                     "CLIPBOARD_TEST_LOCAL_AUTHORITY", "CLIPBOARD_TEST_WILDCARD_AUTHORITY"] {
        std::env::set_var("XAUTHORITY", std::env::var(variable).unwrap());
        let result = subscribe("cookie-authority".to_owned());
        std::env::set_var("XAUTHORITY", &correct);
        let (owner, receiver) = result.unwrap();
        change_and_observe(&connection, selection, windows, &[&receiver]);
        drop(receiver);
        drop(owner);
        assert_native_window_retired(&connection, &children);
        assert_resources_retired(baseline);
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn the_listener_can_start_again() {
    let (connection, selection, windows) = native_selection_driver();
    let baseline = resources();
    let children = root_children(&connection);
    for cycle in 0..4 {
        let (owner, receiver) = subscribe(format!("native-cycle-{cycle}")).unwrap();
        assert_eq!(root_children(&connection).len(), children.len() + 1,
                   "a native subscription did not own exactly one window");
        change_and_observe(&connection, selection, windows, &[&receiver]);
        drop(receiver);
        drop(owner);
        let listener = CLIPBOARD_LISTENER.lock().unwrap();
        assert!(listener.handle.is_none());
        let registry = listener.subscribers.lock().unwrap();
        assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
        drop(registry);
        drop(listener);
        assert_native_window_retired(&connection, &children);
        assert_resources_retired(baseline);
        for change in 0..1000 {
            connection.set_selection_owner(windows[change % 2], selection, x11rb::CURRENT_TIME)
                .unwrap();
        }
        connection.flush().unwrap();
        assert_eq!(connection.get_selection_owner(selection).unwrap().reply().unwrap().owner, windows[1]);
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn the_end_of_the_server_ends_the_listener() {
    let (connection, selection, windows) = native_selection_driver();
    let baseline = resources();
    let (first, first_receiver) = subscribe("native-first".to_owned()).unwrap();
    let (second, second_receiver) = subscribe("native-second".to_owned()).unwrap();
    change_and_observe(&connection, selection, windows, &[&first_receiver, &second_receiver]);
    let server = std::env::var("RUSTDESK_NATIVE_X_SERVER").unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(server, libc::SIGTERM) }, 0);
    // A change from before may still be waiting.
    let ended = |receiver: &CallbackReceiver| loop {
        match receiver.recv_timeout(Duration::from_secs(3)) {
            Some(CallbackResult::Next) => {}
            result => break matches!(result, Some(CallbackResult::StopWithError(_))),
        }
    };
    assert!(ended(&first_receiver));
    assert!(ended(&second_receiver));
    let finished = {
        let listener = CLIPBOARD_LISTENER.lock().unwrap();
        wait_finished(&listener.handle.as_ref().unwrap().1, Instant::now() + Duration::from_secs(2))
    };
    assert!(finished, "terminal native worker did not finish");
    for attempt in 0..64 {
        assert!(subscribe(format!("native-late-{attempt}")).is_err());
    }
    drop(first_receiver);
    drop(first);
    assert!(CLIPBOARD_LISTENER.lock().unwrap().handle.is_some());
    drop(second_receiver);
    drop(second);
    let listener = CLIPBOARD_LISTENER.lock().unwrap();
    assert!(listener.handle.is_none());
    let registry = listener.subscribers.lock().unwrap();
    assert!(registry.subscribers.is_empty() && registry.terminal.is_none());
    drop(registry);
    drop(listener);
    let final_resources = resources();
    assert_eq!(final_resources, baseline,
            "listener retirement retained resources: {baseline:?} -> {final_resources:?}");
}

/// A program that has the clipboard, and says since when if it knows how. Dropping it ends it.
struct Owner {
    connection: Arc<x11rb::rust_connection::RustConnection>,
    window: u32,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Says {
    Since,
    No,
    Nothing,
    /// It keeps a clip of ours, with its mark.
    Kept,
}

impl Owner {
    fn copies(says: Says, is_manager: bool) -> Self { Self::marks(says, is_manager, None) }

    /// With what a program of ours has on its window, or in its clip.
    fn marks(says: Says, is_manager: bool, mark: Option<Vec<u8>>) -> Self {
        use x11rb::{
            protocol::{xproto::{AtomEnum, EventMask, PropMode, SelectionNotifyEvent, SELECTION_NOTIFY_EVENT}, Event},
            wrapper::ConnectionExt as _,
        };
        let (connection, screen) = x11rb::connect(None).unwrap();
        let connection = Arc::new(connection);
        let window = connection.generate_id().unwrap();
        connection.create_window(x11rb::COPY_DEPTH_FROM_PARENT, window, connection.setup().roots[screen].root, 0, 0, 1, 1,
            0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE))
            .unwrap().check().unwrap();
        let atom = |name: &str| connection.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let (clipboard, manager) = (atom("CLIPBOARD"), atom("CLIPBOARD_MANAGER"));
        let (targets, timestamp) = (atom("TARGETS"), atom("TIMESTAMP"));
        let name = atom(crate::clipboard::COPIED_FORMAT);
        let mark = mark.unwrap_or_default();
        if !mark.is_empty() && says != Says::Kept {
            connection.change_property8(PropMode::REPLACE, window, name, AtomEnum::STRING, &mark).unwrap().check().unwrap();
        }
        // Like every program with manners, it takes the clipboard at the time of an event.
        connection.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, b"owner").unwrap();
        connection.flush().unwrap();
        let now = loop {
            if let Event::PropertyNotify(event) = connection.wait_for_event().unwrap() { break event.time; }
        };
        if is_manager { connection.set_selection_owner(window, manager, now).unwrap().check().unwrap(); }
        connection.set_selection_owner(window, clipboard, now).unwrap().check().unwrap();
        assert_eq!(connection.get_selection_owner(clipboard).unwrap().reply().unwrap().owner, window);
        let served = Arc::clone(&connection);
        let thread = std::thread::spawn(move || {
            while let Ok(event) = served.wait_for_event() {
                let request = match event {
                    Event::SelectionRequest(request) if says != Says::Nothing => request,
                    Event::ClientMessage(_) => return,
                    _ => continue,
                };
                let formats = match says {
                    Says::Since => vec![targets, timestamp],
                    Says::Kept => vec![targets, timestamp, name],
                    Says::No | Says::Nothing => vec![targets],
                };
                let is_known = formats.contains(&request.target);
                if is_known && request.target == name {
                    served.change_property8(PropMode::REPLACE, request.requestor, request.property, name, &mark).unwrap();
                } else if is_known {
                    let (kind, value) = if request.target == targets { (AtomEnum::ATOM, formats) } else { (AtomEnum::INTEGER, vec![now]) };
                    served.change_property32(PropMode::REPLACE, request.requestor, request.property, kind, &value).unwrap();
                } else {
                    // xclip would wait for ever if it was asked for what it does not offer.
                    assert_ne!(request.target, timestamp, "asked for what is not offered");
                }
                let answer = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: request.time, requestor: request.requestor,
                    selection: request.selection, target: request.target, property: if is_known { request.property } else { 0 },
                };
                served.send_event(false, request.requestor, EventMask::NO_EVENT, answer).unwrap();
                served.flush().unwrap();
            }
        });
        Self { connection, window, thread: Some(thread) }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};
        let end = ClientMessageEvent::new(32, self.window, 1u32, [0u32; 5]);
        self.connection.send_event(false, self.window, EventMask::NO_EVENT, end).unwrap();
        self.connection.flush().unwrap();
        self.thread.take().unwrap().join().unwrap();
    }
}

/// Waits until the age of the clip is as expected.
fn age_becomes(what: &str, is_expected: impl Fn(Option<hbb_common::message_proto::ClipAge>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !is_expected(age::of_clip()) {
        assert!(Instant::now() < deadline, "{what}: {:?}", age::of_clip());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs an X server: runs in the VM with --native-tests x11"]
fn the_age_of_a_clip_is_known_whoever_has_it() {
    let pause = |millis| std::thread::sleep(Duration::from_millis(millis));
    // Copied before this program has begun, by a program that says when.
    let first = Owner::copies(Says::Since, false);
    pause(1500);
    let (owner, receiver) = subscribe("ages".to_owned()).unwrap();
    age_becomes("before the start", |age| age.map_or(false, |age| {
        (1400..4500).contains(&age.at_least) && age.at_most.map_or(false, |most| most >= age.at_least)
    }));
    // Somebody copies something.
    let second = Owner::copies(Says::No, false);
    age_becomes("a new copy", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most < 1000)));
    drop(first);
    pause(1000);
    // Its program ends, and something puts the clip back.
    drop(second);
    age_becomes("nothing", |age| age.is_none());
    assert_eq!(age::of_own_clip().at_least, u64::MAX);
    let keeper = Owner::copies(Says::Since, false);
    age_becomes("put back", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most >= 1000) && age.at_least < 1000));
    drop(keeper);
    pause(2200);
    let third = Owner::copies(Says::Since, false);
    age_becomes("much later", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most < 1000)));
    pause(1000);
    // A clipboard manager takes it while its program still runs.
    let manager = Owner::copies(Says::Since, true);
    age_becomes("taken over", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most >= 1000) && age.at_least < 1000));
    drop((owner, receiver));
    age_becomes("nobody listens", |age| age.is_none());
    // This program begins again. When the manager has taken it says nothing about the copy.
    pause(500);
    let again = subscribe("ages".to_owned()).unwrap();
    age_becomes("from a manager", |age| age.map_or(false, |age| age.at_least >= 500 && age.at_most.is_none()));
    drop((again, manager, third));

    // Programs that do not know when, or do not answer at all, cost nothing but the knowledge.
    for says in [Says::No, Says::Nothing] {
        let silent = Owner::copies(says, false);
        let started = Instant::now();
        let listener = subscribe("ages".to_owned()).unwrap();
        assert!(started.elapsed() < Duration::from_millis(400));
        age_becomes("unknown", |age| age.map_or(false, |age| age.at_most.is_none()));
        let newer = Owner::copies(Says::Since, false);
        assert!(matches!(listener.1.recv_timeout(Duration::from_secs(2)), Some(CallbackResult::Next)));
        age_becomes("a copy after that", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most < 2500)));
        drop((listener, newer, silent));
    }

    // Another program of ours has brought what was copied elsewhere an hour ago. It says that with its clip.
    const HOUR: u64 = 3_600_000;
    let hour_ago = hbb_common::message_proto::ClipAge { at_least: HOUR, at_most: Some(HOUR), ..Default::default() };
    let is_marked = |age: Option<hbb_common::message_proto::ClipAge>| age.map_or(false, |age| {
        (HOUR..HOUR + 5_000).contains(&age.at_least) && age.at_most == Some(age.at_least)
    });
    age::brings(age::announced(Some(&hour_ago)));
    let listener = subscribe("ages".to_owned()).unwrap();
    let other = Owner::marks(Says::Nothing, false, Some(age::mark()));
    age_becomes("marked while we listen", is_marked);
    drop(listener);
    let listener = subscribe("ages".to_owned()).unwrap();
    age_becomes("marked before we listen, by a program that hangs", is_marked);
    drop((listener, other));
    age::brings(age::announced(Some(&hour_ago)));
    let keeper = Owner::marks(Says::Kept, true, Some(age::mark()));
    let listener = subscribe("ages".to_owned()).unwrap();
    age_becomes("kept after its program has ended", is_marked);
    drop((listener, keeper));
    age::brings(age::announced(Some(&hour_ago)));
    let clip = vec![arboard::ClipboardData::Text("office".to_owned())];
    crate::clipboard::set_native_clipboard_data(clip, crate::clipboard::ClipboardSide::Client).unwrap();
    let listener = subscribe("ages".to_owned()).unwrap();
    age_becomes("marked", is_marked);
    drop(listener);
    // A password that is copied here after that is new, also for another program of ours.
    age::brings(age::announced(Some(&hour_ago)));
    crate::clipboard::copy_secret("a password".to_owned()).unwrap();
    assert!(age::of_clip().unwrap().at_most.unwrap() < 5_000, "before the listener has seen it");
    let listener = subscribe("ages".to_owned()).unwrap();
    age_becomes("a secret of ours", |age| age.map_or(false, |age| age.at_most.map_or(false, |most| most < 5_000)));
    drop(listener);
}
