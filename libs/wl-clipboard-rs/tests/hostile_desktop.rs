//! What another program or a desktop that has stopped can do to us. A small compositor of our own speaks the protocol, as far as
//! `ext_data_control_v1` and these tests need it.

use rustix::net::{recvmsg, sendmsg, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, IoSlice, IoSliceMut, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{mpsc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use wl_clipboard_rs::{copy, paste, watch};

/// The address of the desktop is a variable of the whole process.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
const FIRST_OFFER: u32 = 0xff00_0000;

struct Desktop {
    listener: UnixListener,
    path: std::path::PathBuf,
}

impl Desktop {
    fn new(name: &str) -> (Self, MutexGuard<'static, ()>) {
        let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("wl-{}-{name}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        std::env::set_var("WAYLAND_DISPLAY", &path);
        (Self { listener, path }, turn)
    }

    fn accept(&self) -> Client {
        Client { stream: self.listener.accept().unwrap().0, bytes: Vec::new(), fds: VecDeque::new(), kinds: HashMap::from([(1, "wl_display".to_owned())]) }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).unwrap();
    }
}

#[derive(Debug)]
struct Request {
    kind: String,
    object: u32,
    code: u16,
    body: Vec<u8>,
}

impl Request {
    fn number(&self, at: usize) -> u32 {
        u32::from_ne_bytes(self.body[at..at + 4].try_into().unwrap())
    }
}

fn text(text: &str) -> Vec<u8> {
    let mut bytes = (text.len() as u32 + 1).to_ne_bytes().to_vec();
    bytes.extend(text.as_bytes());
    bytes.resize(4 + (text.len() + 4) / 4 * 4, 0);
    bytes
}

struct Client {
    stream: UnixStream,
    bytes: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    kinds: HashMap<u32, String>,
}

impl Client {
    fn event(&self, object: u32, code: u16, body: &[u8]) {
        self.event_with(object, code, body, &[]);
    }

    fn event_with(&self, object: u32, code: u16, body: &[u8], fds: &[BorrowedFd<'_>]) {
        let mut bytes = object.to_ne_bytes().to_vec();
        bytes.extend(((8 + body.len() as u32) << 16 | u32::from(code)).to_ne_bytes());
        bytes.extend(body);
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut extra = SendAncillaryBuffer::new(&mut space);
        assert!(fds.is_empty() || extra.push(SendAncillaryMessage::ScmRights(fds)));
        // The client may have left already.
        let _ = sendmsg(&self.stream, &[IoSlice::new(&bytes)], &mut extra, SendFlags::NOSIGNAL);
    }

    /// The next request, `None` when the client has gone.
    fn request(&mut self) -> Option<Request> {
        loop {
            if self.bytes.len() >= 8 {
                let head = u32::from_ne_bytes(self.bytes[4..8].try_into().unwrap());
                let length = (head >> 16) as usize;
                if self.bytes.len() >= length {
                    let message: Vec<u8> = self.bytes.drain(..length).collect();
                    let object = u32::from_ne_bytes(message[..4].try_into().unwrap());
                    let kind = self.kinds.get(&object).cloned().unwrap_or_default();
                    return Some(Request { kind, object, code: head as u16, body: message[8..].to_vec() });
                }
            }
            let mut chunk = [0; 4096];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
            let mut extra = RecvAncillaryBuffer::new(&mut space);
            let got = recvmsg(&self.stream, &mut [IoSliceMut::new(&mut chunk)], &mut extra, RecvFlags::CMSG_CLOEXEC);
            for message in extra.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = message { self.fds.extend(fds); }
            }
            match got {
                Ok(message) if message.bytes > 0 => self.bytes.extend(&chunk[..message.bytes]),
                _ => return None,
            }
        }
    }

    /// Answers what every operation begins with, and hands over the rest. A new device is given to `on_device`.
    fn next(&mut self, mut on_device: impl FnMut(&mut Self, u32)) -> Option<Request> {
        loop {
            let request = self.request()?;
            match (request.kind.as_str(), request.code) {
                ("wl_display", 0) => self.event(request.number(0), 0, &0u32.to_ne_bytes()),
                ("wl_display", 1) => {
                    let registry = request.number(0);
                    self.kinds.insert(registry, "wl_registry".to_owned());
                    for (name, interface, version) in [(1u32, "ext_data_control_manager_v1", 1u32), (2, "wl_seat", 2)] {
                        let body = [&name.to_ne_bytes()[..], &text(interface), &version.to_ne_bytes()].concat();
                        self.event(registry, 0, &body);
                    }
                }
                ("wl_registry", 0) => {
                    let length = request.number(4) as usize;
                    let kind = String::from_utf8(request.body[8..8 + length - 1].to_vec()).unwrap();
                    self.kinds.insert(request.number(request.body.len() - 4), kind);
                }
                ("ext_data_control_manager_v1", 0) => { self.kinds.insert(request.number(0), "source".to_owned()); }
                ("ext_data_control_manager_v1", 1) => {
                    let device = request.number(0);
                    self.kinds.insert(device, "device".to_owned());
                    on_device(self, device);
                }
                _ => return Some(request),
            }
        }
    }

    /// Somebody has copied something.
    fn offer(&mut self, device: u32, number: u32, types: &[&str]) {
        let offer = FIRST_OFFER + number;
        self.kinds.insert(offer, "offer".to_owned());
        self.event(device, 0, &offer.to_ne_bytes());
        for kind in types { self.event(offer, 0, &text(kind)); }
        self.event(device, 1, &offer.to_ne_bytes());
    }
}

#[test]
fn a_type_that_comes_late_ends_nothing() {
    let (desktop, _turn) = Desktop::new("late");
    let serving = thread::spawn(move || {
        let mut client = desktop.accept();
        let mut offered = false;
        while let Some(request) = client.next(|client, device| if !std::mem::replace(&mut offered, true) {
            client.offer(device, 0, &["text/plain"]);
        }) {
            if request.kind == "offer" && request.code == 0 {
                // Before the answer to the round trip that follows.
                client.event(request.object, 0, &text("text/html"));
                rustix::io::write(client.fds.pop_front().unwrap(), b"copied").unwrap();
            }
        }
        desktop
    });
    let (mut pipe, _) = paste::get_contents(paste::ClipboardType::Regular, paste::Seat::Unspecified, paste::MimeType::Text).unwrap();
    let mut read = String::new();
    pipe.read_to_string(&mut read).unwrap();
    assert_eq!(read, "copied");
    drop(serving.join().unwrap());
}

/// What a watcher finds at the beginning and what it hears afterwards, with a desktop that begins with these offers.
fn watched(name: &str, at_first: Vec<Option<&'static str>>) -> (Option<bool>, Vec<String>) {
    let (desktop, _turn) = Desktop::new(name);
    let (copy_now, copied) = mpsc::channel::<()>();
    let serving = thread::spawn(move || {
        let mut client = desktop.accept();
        let mut device = 0;
        let offers = at_first.iter().flatten().count() as u32;
        let mut at_first = Some(at_first);
        let begin = |client: &mut Client, new: u32, device: &mut u32, at_first: &mut Option<Vec<Option<&str>>>| {
            *device = new;
            for (number, kind) in at_first.take().unwrap_or_default().into_iter().enumerate() {
                match kind {
                    Some(kind) => client.offer(new, number as u32, &[kind]),
                    None => client.event(new, 1, &0u32.to_ne_bytes()),
                }
            }
        };
        client.stream.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        while client.next(|client, new| begin(client, new, &mut device, &mut at_first)).is_some() {}
        copied.recv().unwrap();
        client.offer(device, offers, &["later"]);
        client.stream.set_read_timeout(None).unwrap();
        while client.request().is_some() {}
        desktop
    });
    let mut watcher = watch::Watcher::new(watch::ClipboardType::Regular, paste::Seat::Unspecified).unwrap();
    let was_there = watcher.present().map(|event| matches!(event, watch::ClipboardEvent::Changed { .. }));
    copy_now.send(()).unwrap();
    let mut heard = Vec::new();
    while heard.last().map(String::as_str) != Some("later") {
        match watcher.next_event().unwrap().unwrap() {
            watch::ClipboardEvent::Changed { mime_types, .. } => heard.push(mime_types.concat()),
            watch::ClipboardEvent::Cleared { .. } => heard.push("cleared".to_owned()),
        }
    }
    drop(watcher);
    drop(serving.join().unwrap());
    (was_there, heard)
}

#[test]
fn a_watcher_tells_what_was_there_from_what_is_new() {
    assert_eq!(watched("full", vec![Some("before")]), (Some(true), vec!["later".to_owned()]));
    assert_eq!(watched("cleared", vec![None]), (Some(false), vec!["later".to_owned()]));
    assert_eq!(watched("silent", vec![]), (None, vec!["later".to_owned()]));
    let during = watched("during", vec![Some("before"), Some("meanwhile")]);
    assert_eq!(during, (Some(true), vec!["meanwhile".to_owned(), "later".to_owned()]));
}

#[test]
fn a_program_that_does_not_read_our_copy_holds_up_nobody() {
    let (desktop, _turn) = Desktop::new("reader");
    let picture: Vec<u8> = (0..3_000_000u32).map(|n| n as u8).collect();
    let expected = picture.clone();
    let serving = thread::spawn(move || {
        let mut client = desktop.accept();
        let mut source = 0;
        loop {
            let request = client.next(|_, _| {}).unwrap();
            if request.kind == "device" && request.code == 0 { source = request.number(0); break; }
        }
        let ask = |client: &Client| {
            let (read, write) = os_pipe::pipe().unwrap();
            client.event_with(source, 0, &text("image/png"), &[write.as_fd()]);
            read
        };
        // One does not read, and takes away again and again what keeps us from waiting for it. A file is no pipe at all, and
        // one leaves at once.
        let (mut silent, theirs) = os_pipe::pipe().unwrap();
        client.event_with(source, 0, &text("image/png"), &[theirs.as_fd()]);
        let is_over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let meddler = thread::spawn({
            let is_over = is_over.clone();
            move || while !is_over.load(std::sync::atomic::Ordering::Relaxed) {
                rustix::fs::fcntl_setfl(&theirs, rustix::fs::OFlags::empty()).unwrap();
            }
        });
        let file = std::fs::File::open("/dev/full").unwrap();
        client.event_with(source, 0, &text("image/png"), &[file.as_fd()]);
        drop(ask(&client));

        let start = Instant::now();
        let mut read = Vec::new();
        ask(&client).read_to_end(&mut read).unwrap();
        assert!(read == expected);
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());

        // This one takes its time.
        let mut slow = ask(&client);
        let (start, mut read) = (Instant::now(), Vec::<u8>::new());
        let mut chunk = vec![0; 600_000];
        loop {
            match slow.read(&mut chunk[..]) {
                Ok(0) => break,
                Ok(length) => read.extend(&chunk[..length]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => panic!("{e}"),
            }
            if read.len() % 7 == 0 || start.elapsed() < Duration::from_secs(6) { thread::sleep(Duration::from_millis(400)); }
        }
        assert!(read == expected);
        assert!(start.elapsed() > Duration::from_secs(5), "{:?}", start.elapsed());

        // More of them than have a place. The one that has paused the longest makes room, not the one that is reading.
        let mut patient = ask(&client);
        let mut first = vec![0; 1_000_000];
        patient.read_exact(&mut first).unwrap();
        let crowd: Vec<_> = (0..14).map(|_| ask(&client)).collect();
        let (start, mut read) = (Instant::now(), Vec::<u8>::new());
        ask(&client).read_to_end(&mut read).unwrap();
        assert!(read == expected);
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        patient.read_to_end(&mut first).unwrap();
        assert!(first == expected);
        is_over.store(true, std::sync::atomic::Ordering::Relaxed);
        meddler.join().unwrap();
        let mut rest = Vec::new();
        silent.read_to_end(&mut rest).unwrap();
        assert!(rest.len() < expected.len());
        drop(crowd);
        client.event(source, 1, &[]);
        while client.request().is_some() {}
        desktop
    });
    let source = copy::Source::Bytes(picture.into());
    copy::copy(copy::Options::new(), source, copy::MimeType::Specific("image/png".to_owned())).unwrap();
    drop(serving.join().unwrap());
}

#[test]
fn a_desktop_that_has_stopped_holds_nobody() {
    // It accepts nobody. So many wait in front of the last ones that there is no place left even to wait.
    let (desktop, _turn) = Desktop::new("stopped");
    let mut waiting = Vec::new();
    let begin = Instant::now();
    let stopped = paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified);
    assert!(matches!(stopped, Err(paste::Error::WaylandCommunication(_))), "{stopped:?}");
    assert!((4..8).contains(&begin.elapsed().as_secs()), "{:?}", begin.elapsed());
    thread::scope(|scope| {
        scope.spawn(|| assert!(watch::Watcher::new(watch::ClipboardType::Regular, paste::Seat::Unspecified).is_err()));
        scope.spawn(|| assert!(copy::copy(copy::Options::new(), copy::Source::Bytes(Box::new([1])), copy::MimeType::Text).is_err()));
        scope.spawn(|| assert!(wl_clipboard_rs::utils::is_primary_selection_supported().is_err()));
    });
    assert!(begin.elapsed() < Duration::from_secs(16), "{:?}", begin.elapsed());
    loop {
        let socket = rustix::net::socket(rustix::net::AddressFamily::UNIX, rustix::net::SocketType::STREAM, None).unwrap();
        rustix::io::ioctl_fionbio(&socket, true).unwrap();
        if rustix::net::connect(&socket, &rustix::net::SocketAddrUnix::new(&desktop.path).unwrap()).is_err() { break; }
        waiting.push(socket);
        assert!(waiting.len() < 100_000);
    }
    let begin = Instant::now();
    let full = paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified);
    assert!(matches!(full, Err(paste::Error::WaylandCommunication(_))), "{full:?}");
    assert!(begin.elapsed() < Duration::from_secs(8), "{:?}", begin.elapsed());

    // Another session may have left its address behind.
    std::env::set_var("WAYLAND_DISPLAY", desktop.path.with_extension("gone"));
    let gone = paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified);
    assert!(matches!(gone, Err(paste::Error::SocketOpenError(_))), "{gone:?}");
}
