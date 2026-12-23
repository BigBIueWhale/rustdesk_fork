use super::*;
use crate::message_proto::{ChatMessage, MouseEvent, TestDelay, VideoFrame, VideoFrameReceipt};
use sodiumoxide::base64;
use std::sync::atomic::AtomicU8;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const FILES: Kind = Kind { number: 1, keep: Duration::from_secs(300), is_live: false };
const CONTROL: Kind = Kind { number: 0, keep: Duration::from_millis(700), is_live: true };

fn set_password(password: u8) {
    let prs = base64::encode([password; 32], base64::Variant::Original);
    Config::set_permanent_password_prs_for_runtime(&prs).unwrap();
}

fn generation() -> u64 {
    Config::read_permanent_password_credential_snapshot().generation()
}

fn password() -> PermanentPasswordInForce {
    Config::permanent_password_in_force_at(generation()).unwrap()
}

async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (viewer, host) = tokio::join!(TcpStream::connect(address), listener.accept());
    (viewer.unwrap(), host.unwrap().0)
}

fn key(viewer: TcpStream, host: TcpStream) -> (FramedStream, FramedStream) {
    static NEXT: AtomicU8 = AtomicU8::new(1);
    let seed = NEXT.fetch_add(2, Ordering::Relaxed);
    let keys = |send: u8, recv: u8| DirectionalKeys { send: [send; 32], recv: [recv; 32] };
    let address = viewer.local_addr().unwrap();
    let viewer = FramedStream::keyed(viewer, address, keys(seed, seed + 1));
    (viewer, FramedStream::keyed(host, address, keys(seed + 1, seed)))
}

async fn keyed() -> (FramedStream, FramedStream) {
    let (viewer, host) = sockets().await;
    key(viewer, host)
}

fn begin(viewer: &mut FramedStream, host: &mut FramedStream, kind: Kind) {
    host.move_as_host(kind, password()).unwrap();
    viewer.move_as_viewer(kind).unwrap();
}

async fn session(kind: Kind) -> (FramedStream, FramedStream) {
    let (mut viewer, mut host) = keyed().await;
    begin(&mut viewer, &mut host, kind);
    (viewer, host)
}

fn text(text: &str) -> Msg {
    let mut message = Msg::new();
    let mut misc = crate::message_proto::Misc::new();
    misc.set_chat_message(ChatMessage { text: text.to_owned(), ..Default::default() });
    message.set_misc(misc);
    message
}

fn picture() -> Msg {
    let mut message = Msg::new();
    message.set_video_frame(VideoFrame::new());
    message
}

/// The text of the next message, or "picture". The other side goes on meanwhile, like its program.
async fn next(stream: &mut FramedStream, other: &mut FramedStream) -> String {
    let bytes = tokio::select! {
        bytes = tokio::time::timeout(Duration::from_secs(5), stream.next()) => bytes,
        error = other.keep_up() => panic!("the other side has given up: {error}"),
    };
    let message = Msg::parse_from_bytes(&bytes.unwrap().unwrap().unwrap()).unwrap();
    match message.union {
        Some(Union::VideoFrame(_)) => "picture".to_owned(),
        _ => message.misc().chat_message().text.clone(),
    }
}

/// The viewer asks on a new connection, and gets this answer. The host's program goes on reading.
async fn ask(viewer: &mut FramedStream, host: &mut FramedStream) -> Result<Answer, Broken> {
    let (mut connection, mut accepted) = keyed().await;
    let question = viewer.ask(&connection).unwrap();
    connection.send_bytes(question).await.unwrap();
    let question = accepted.next().await.unwrap().unwrap();
    assert!(is_ask(&question));
    if let Err((mut accepted, refusal)) = hand_over(accepted, &question, generation()) {
        accepted.send_bytes(refusal).await.unwrap();
        accepted.flush_writer().await.unwrap();
    }
    let answer = async {
        let answer = tokio::time::timeout(Duration::from_secs(2), connection.next()).await;
        let answer = answer.unwrap().unwrap().unwrap();
        viewer.answered(connection, &answer)
    };
    tokio::select! {
        answer = answer => answer,
        _ = host.keep_up() => unreachable!("the host has given up"),
    }
}

#[tokio::test]
async fn a_session_goes_on_with_another_connection() {
    set_password(1);
    let (mut viewer, mut host) = keyed().await;
    // What the viewer has sent before it knows of the login has no form yet.
    viewer.send(&text("early")).await.unwrap();
    begin(&mut viewer, &mut host, CONTROL);
    viewer.send(&text("one")).await.unwrap();
    for expected in ["early", "one"] {
        assert_eq!(next(&mut host, &mut viewer).await, expected);
    }
    host.send(&text("two")).await.unwrap();
    host.send(&picture()).await.unwrap();
    for expected in ["two", "picture"] {
        assert_eq!(next(&mut viewer, &mut host).await, expected);
    }

    for round in 0..3 {
        // Neither of them has taken what is on its way when the network goes.
        viewer.send(&text(&format!("typed {round}"))).await.unwrap();
        host.send(&text(&format!("said {round}"))).await.unwrap();
        host.send(&picture()).await.unwrap();
        host.lose();
        assert!(host.is_lost());
        host.send(&picture()).await.unwrap();
        host.send(&text("later")).await.unwrap();
        let written = host.send_with_receipt(&picture()).await.unwrap();
        assert!(written.await.unwrap().is_ok(), "nobody waits for a picture that is dropped");
        let reads = viewer.reads();
        assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
        viewer.send(&text("new")).await.unwrap();
        for expected in [&*format!("typed {round}"), "new"] {
            assert_eq!(next(&mut host, &mut viewer).await, expected);
        }
        for expected in [&*format!("said {round}"), "later"] {
            assert_eq!(next(&mut viewer, &mut host).await, expected);
        }
        assert!(!host.is_lost() && !viewer.is_lost() && viewer.reads() != reads);
        host.signals().moved().await;
        host.send(&picture()).await.unwrap();
        assert_eq!(next(&mut viewer, &mut host).await, "picture");
    }
}

#[tokio::test]
async fn nothing_goes_on_after_another_password_or_the_end_of_the_session() {
    set_password(2);
    let (mut viewer, mut host) = session(FILES).await;
    // Interrupted, and the same password again: the session may go on.
    Config::set_permanent_password_prs_for_runtime("").unwrap();
    set_password(2);
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));

    // The person knows the new password too, but this session has begun with the old one.
    set_password(3);
    viewer.send(&text("secret")).await.unwrap();
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Refused(false))));
    assert!(viewer.moving.is_none() && viewer.send(&text("more")).await.is_err());
    assert!(!host.is_lost(), "a wrong question changes nothing");

    let (mut other, _) = session(FILES).await;
    drop(host);
    for on_purpose in [false, true] {
        let (mut viewer, mut ended) = session(FILES).await;
        if on_purpose {
            ended.end_on_purpose();
        }
        drop(ended);
        let answer = ask(&mut viewer, &mut other).await;
        assert!(matches!(answer, Ok(Answer::Refused(purpose)) if purpose == on_purpose));
    }
    Config::set_permanent_password_prs_for_runtime("").unwrap();
}

#[tokio::test]
async fn a_host_waits_for_its_viewer_only_for_a_while_and_not_after_a_word() {
    set_password(4);
    let (viewer, mut host) = session(CONTROL).await;
    // Somebody has killed the viewer.
    let started = Instant::now();
    drop(viewer);
    let error = host.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(started.elapsed() >= CONTROL.keep && host.next().await.is_none());

    // The last messages arrive before the end.
    let (mut viewer, mut host) = session(CONTROL).await;
    viewer.send(&text("last")).await.unwrap();
    viewer.flush_writer().await.unwrap();
    drop(viewer);
    let bytes = host.next().await.unwrap().unwrap();
    assert_eq!(Msg::parse_from_bytes(&bytes).unwrap(), text("last"));
    assert!(host.next().await.is_none());

    // The program at the host has ended the session while the network was away.
    let (mut viewer, mut host) = session(FILES).await;
    host.lose();
    host.send(&text("last")).await.unwrap();
    host.flush_writer().await.unwrap();
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    assert_eq!(next(&mut viewer, &mut host).await, "last");
    assert!(viewer.next().await.is_none());
    // It hears that the viewer has understood, and does not wait for it.
    viewer.flush_writer().await.unwrap();
    drop(viewer);
    let started = Instant::now();
    assert!(host.next().await.is_none() && started.elapsed() < CONTROL.keep);
}

/// A router, a proxy or a killed program ends a connection too, regularly or with a reset. And after a reset
/// the reader sees a regular end if the writer was the first to learn of it.
#[tokio::test]
async fn the_end_of_a_connection_is_not_the_end_of_the_session() {
    set_password(15);
    for is_reset in [false, true] {
        let (mut viewer, mut host) = session(FILES).await;
        viewer.send(&text("typed")).await.unwrap();
        host.send(&text("said")).await.unwrap();
        let StreamState::Keyed(former) = std::mem::replace(&mut viewer.state, StreamState::Gone) else {
            panic!("there is a connection");
        };
        if is_reset {
            former.retire();
        } else {
            drop(former);
        }
        let a_while = Duration::from_millis(100);
        assert!(tokio::time::timeout(a_while, host.keep_up()).await.is_err());
        assert!(host.is_lost(), "the host waits for another one");
        assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
        assert_eq!(next(&mut host, &mut viewer).await, "typed");
        assert_eq!(next(&mut viewer, &mut host).await, "said");
    }
}

#[tokio::test]
async fn the_former_connection_is_reset_and_forgets_what_it_has_not_sent() {
    set_password(5);
    let (viewer, host) = sockets().await;
    let (mut viewer, mut host) = key(viewer, host);
    begin(&mut viewer, &mut host, FILES);
    // As much as a file may have on its way.
    while host.moving.as_ref().unwrap().share.has_room() {
        host.send_bytes(vec![7; 256 * 1024].into()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    host.lose();
    let host = tokio::spawn(async move { host.next().await.map(|_| ()) });
    let StreamState::Keyed(former) = &mut viewer.state else {
        panic!("the viewer has not noticed anything yet");
    };
    let error = loop {
        match former.read.next().await {
            Some(Ok(_)) => {}
            end => break end.map(|end| end.unwrap_err().kind()),
        }
    };
    assert_eq!(error, Some(ErrorKind::ConnectionReset));
    host.abort();
}

#[tokio::test]
async fn a_peer_that_names_a_wrong_count_loses_its_connection_and_not_the_session() {
    set_password(6);
    let (mut viewer, mut host) = session(FILES).await;
    host.send(&text("one")).await.unwrap();
    viewer.transmit(Frame::Received(2), None);
    assert!(tokio::time::timeout(Duration::from_millis(100), host.next()).await.is_err());
    assert!(host.is_lost());
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    assert_eq!(next(&mut viewer, &mut host).await, "one");
}

/// On a very slow network the answer comes when the viewer has stopped waiting for it.
#[tokio::test]
async fn an_abandoned_question_does_not_end_the_session() {
    set_password(10);
    let (mut viewer, mut host) = session(CONTROL).await;
    host.send(&text("one")).await.unwrap();
    let (mut connection, mut accepted) = keyed().await;
    let question = viewer.ask(&connection).unwrap();
    connection.send_bytes(question).await.unwrap();
    let question = accepted.next().await.unwrap().unwrap();
    assert!(hand_over(accepted, &question, generation()).is_ok());
    let a_while = Duration::from_millis(50);
    assert!(tokio::time::timeout(a_while, host.keep_up()).await.is_err());
    assert!(!host.is_lost(), "the host has agreed");
    connection.abandon();
    assert!(tokio::time::timeout(a_while, host.keep_up()).await.is_err());
    assert!(host.is_lost(), "and it goes on waiting");
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    assert_eq!(next(&mut viewer, &mut host).await, "one");
}

#[tokio::test]
async fn a_small_message_can_follow_the_longest_one() {
    set_password(11);
    let (mut viewer, mut host) = session(FILES).await;
    host.lose();
    let longest = crate::cpace::MAX_SESSION_PACKET - 64;
    host.send_bytes(vec![1; longest].into()).await.unwrap();
    host.send(&text("small")).await.unwrap();
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    let long = tokio::select! {
        long = viewer.next() => long.unwrap().unwrap(),
        _ = host.keep_up() => unreachable!("the host has given up"),
    };
    assert_eq!(long.len(), longest);
    assert_eq!(next(&mut viewer, &mut host).await, "small");
}

/// The program of the host has files enough and still takes everything. The viewer keeps its next files, and can cancel.
#[tokio::test]
async fn a_peer_that_hears_of_no_arrival_sends_only_what_cannot_wait() {
    set_password(7);
    let (mut viewer, mut host) = session(FILES).await;
    let has_room = |viewer: &FramedStream| viewer.signals().0.has_room.load(Ordering::Acquire);
    host.withhold_reports(true);
    let block = "x".repeat(64 * 1024);
    for wait in [REPORT_DELAY * 3, Duration::ZERO] {
        let mut sent = 0;
        while has_room(&viewer) {
            viewer.send(&text(&block)).await.unwrap();
            sent += 1;
        }
        // An outage tells the viewer what has arrived, and then there is room once more.
        assert!(sent * block.len() <= MOST_UNCONFIRMED + block.len(), "{sent}");
        for _ in 0..sent {
            assert_eq!(next(&mut host, &mut viewer).await.len(), block.len());
        }
        // Neither the time nor the sign of life says it.
        host.report();
        let both = async { tokio::join!(viewer.keep_up(), host.keep_up()) };
        assert!(tokio::time::timeout(wait, both).await.is_err());
        assert!(!has_room(&viewer));
        viewer.send(&text("cancel")).await.unwrap();
        assert_eq!(next(&mut host, &mut viewer).await, "cancel");
        if !wait.is_zero() {
            viewer.lose();
            assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
        } else {
            host.withhold_reports(false);
        }
        let signals = viewer.signals();
        tokio::select! {
            room = tokio::time::timeout(Duration::from_secs(3), signals.room()) => room.expect("no room"),
            _ = async { tokio::join!(viewer.keep_up(), host.keep_up()) } => unreachable!("the session has ended"),
        }
    }
}

#[tokio::test]
async fn a_source_waits_for_room_and_goes_on_when_the_peer_has_taken_enough() {
    set_password(7);
    let (mut viewer, mut host) = session(FILES).await;
    let signals = host.signals();
    let block = Bytes::from(vec![1; 64 * 1024]);
    let has_room = |signals: &Signals| signals.0.has_room.load(Ordering::Acquire);
    host.lose();
    let mut blocks = 0;
    while has_room(&signals) {
        host.send_bytes(block.clone()).await.unwrap();
        blocks += 1;
    }
    assert_eq!(blocks, LARGE / block.len());
    assert!(tokio::time::timeout(Duration::from_millis(20), signals.room()).await.is_err());

    // Others can go on, each with a little, when all of them together have too much.
    let mut greedy = Share::default();
    greedy.set(SHARED + SMALL);
    let mut other = Share::default();
    other.set(SMALL - 1);
    assert!(other.has_room());
    other.set(SMALL);
    assert!(!other.has_room());
    drop((greedy, other));

    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    let reader = tokio::spawn(async move {
        for _ in 0..blocks {
            assert_eq!(viewer.next().await.unwrap().unwrap().len(), 64 * 1024);
        }
        // The last report is on its way within this time.
        let _ = tokio::time::timeout(REPORT_DELAY * 3, viewer.next()).await;
        viewer
    });
    tokio::select! {
        room = tokio::time::timeout(Duration::from_secs(5), signals.room()) => room.unwrap(),
        _ = host.next() => unreachable!("the viewer sends nothing"),
    }
    let end = tokio::select! {
        end = reader => end,
        _ = host.next() => unreachable!("the viewer sends nothing"),
    };
    drop((end.unwrap(), host));
    assert_eq!(KEPT.load(Ordering::Relaxed), 0);
}

/// Two programs that first write a lot and only then read. Between them each side has to read on,
/// because it finds what is confirmed only behind the messages that nobody takes yet.
#[tokio::test]
async fn both_directions_full_at_once_do_not_block_each_other() {
    set_password(8);
    let (mut viewer, mut host) = session(FILES).await;
    async fn write_then_read(stream: &mut FramedStream) {
        let signals = stream.signals();
        for _ in 0..60 {
            tokio::select! {
                _ = signals.room() => {}
                _ = stream.keep_up() => panic!("the session has broken"),
            }
            stream.send_bytes(vec![1; 64 * 1024].into()).await.unwrap();
        }
        for _ in 0..60 {
            assert_eq!(stream.next().await.unwrap().unwrap().len(), 64 * 1024);
        }
        // The other one may still need this side.
        let _ = tokio::time::timeout(Duration::from_millis(500), stream.keep_up()).await;
    }
    let both = async { tokio::join!(write_then_read(&mut viewer), write_then_read(&mut host)) };
    tokio::time::timeout(Duration::from_secs(20), both).await.unwrap();
}

/// The other program has sent as much as it may, and this one uploads much more before it reads any of it.
/// What the other one confirms is behind all of that.
#[tokio::test]
async fn an_upload_goes_on_while_its_program_reads_nothing() {
    set_password(12);
    let (mut viewer, mut host) = session(FILES).await;
    let has_room = |stream: &FramedStream| stream.signals().0.has_room.load(Ordering::Acquire);
    let upload = async {
        let signals = viewer.signals();
        for _ in 0..3 * LARGE / TUNNEL_MESSAGE {
            tokio::select! {
                _ = signals.room() => {}
                _ = viewer.keep_up() => panic!("the session has broken"),
            }
            viewer.send_bytes(vec![1; TUNNEL_MESSAGE].into()).await.unwrap();
        }
        viewer.flush_writer().await.unwrap();
    };
    let answer = async {
        let mut taken = 0;
        while taken < 3 * LARGE {
            while has_room(&host) {
                host.send_bytes(vec![2; TUNNEL_MESSAGE - 1].into()).await.unwrap();
            }
            taken += host.next().await.unwrap().unwrap().len();
        }
    };
    let both = async { tokio::join!(upload, answer) };
    tokio::time::timeout(Duration::from_secs(20), both).await.unwrap();
}

/// A long message is on its way. Sound may be dropped meanwhile, but what is sent only once arrives.
#[tokio::test]
async fn only_sound_is_dropped_while_the_writer_is_busy() {
    set_password(13);
    let (mut viewer, mut host) = session(CONTROL).await;
    host.send_bytes(vec![0; 24 << 20].into()).await.unwrap();
    let mut sound = Msg::new();
    sound.set_audio_frame(Default::default());
    for _ in 0..2 * SOUND_FRAMES_WAITING {
        host.send(&sound).await.unwrap();
    }
    let [mut probe, mut receipt, mut release] = [Msg::new(), Msg::new(), Msg::new()];
    probe.set_test_delay(TestDelay::new());
    receipt.set_video_frame_receipt(VideoFrameReceipt::new());
    release.set_mouse_event(MouseEvent::new());
    let wanted = [probe, receipt, release];
    for message in &wanted {
        host.send(message).await.unwrap();
    }
    host.send(&text("end")).await.unwrap();
    let (mut heard, mut arrived) = (0, vec![]);
    loop {
        let bytes = tokio::select! {
            bytes = viewer.next() => bytes.unwrap().unwrap(),
            _ = host.keep_up() => unreachable!("the host has given up"),
        };
        if bytes.len() == 24 << 20 {
            continue;
        }
        let message = Msg::parse_from_bytes(&bytes).unwrap();
        match message.union {
            Some(Union::AudioFrame(_)) => heard += 1,
            Some(Union::Misc(_)) => break,
            _ => arrived.push(message),
        }
    }
    assert_eq!(arrived, wanted);
    assert!(heard < 2 * SOUND_FRAMES_WAITING, "the writer was not busy");
}

/// The program at the host is busy, so nobody looks at the questions of the viewer.
#[tokio::test]
async fn a_busy_session_is_not_taken_for_one_that_is_over() {
    set_password(14);
    let (mut viewer, mut host) = session(CONTROL).await;
    host.send(&text("one")).await.unwrap();
    for number in 0..4 {
        let (mut connection, mut accepted) = keyed().await;
        let question = viewer.ask(&connection).unwrap();
        connection.send_bytes(question).await.unwrap();
        let question = accepted.next().await.unwrap().unwrap();
        assert!(hand_over(accepted, &question, generation()).is_ok());
        let answer = tokio::time::timeout(Duration::from_millis(50), connection.next()).await;
        match answer {
            Err(_) => assert!(number < 2, "this one does not wait for an answer in vain"),
            Ok(end) => assert!(number >= 2 && !matches!(end, Some(Ok(_)))),
        }
        connection.abandon();
    }
    let a_while = Duration::from_millis(50);
    assert!(tokio::time::timeout(a_while, host.keep_up()).await.is_err());
    assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    assert_eq!(next(&mut viewer, &mut host).await, "one");
}

#[tokio::test]
async fn a_message_that_is_too_long_for_a_tunnel_is_not_read() {
    set_password(15);
    let (mut viewer, mut host) = session(FILES).await;
    host.expect_at_most(TUNNEL_MESSAGE);
    for _ in 0..2 {
        viewer.send_bytes(vec![1; TUNNEL_MESSAGE].into()).await.unwrap();
        let bytes = tokio::select! {
            bytes = host.next() => bytes.unwrap().unwrap(),
            _ = viewer.keep_up() => unreachable!("the viewer has given up"),
        };
        assert_eq!(bytes.len(), TUNNEL_MESSAGE);
        // The limit goes with the session.
        assert!(matches!(ask(&mut viewer, &mut host).await, Ok(Answer::Moved)));
    }
    viewer.send_bytes(vec![1; TUNNEL_MESSAGE + 1].into()).await.unwrap();
    let both = async { tokio::join!(host.next(), viewer.next()) };
    assert!(tokio::time::timeout(Duration::from_millis(500), both).await.is_err());
    assert!(host.is_lost());
}

#[test]
fn only_what_nobody_needs_later_is_not_kept() {
    let mut probe = Msg::new();
    probe.set_test_delay(TestDelay::new());
    let mut refresh = Msg::new();
    let mut misc = crate::message_proto::Misc::new();
    misc.set_refresh_video(true);
    refresh.set_misc(misc);
    let mut key_frame = Msg::new();
    let mut misc = crate::message_proto::Misc::new();
    misc.set_needs_key_frame(1);
    key_frame.set_misc(misc);
    for message in [&picture(), &probe, &refresh, &key_frame] {
        assert_eq!(worth_of(message), Worth::Fleeting);
    }
    for message in [&text("typed"), &Msg::new()] {
        assert_eq!(worth_of(message), Worth::Kept);
    }
    assert_eq!(worth_of(&ChatMessage::new()), Worth::Kept);
}

/// What a tunnel pays for being able to move.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn cost_of_a_healthy_tunnel() {
    set_password(9);
    for (moves, length) in [(false, 65536), (true, 65536), (false, 8192), (true, 8192), (false, 65536), (true, 65536)] {
        let (viewer, host) = sockets().await;
        let (mut viewer, mut host) = key(viewer, host);
        if moves {
            begin(&mut viewer, &mut host, FILES);
        }
        let total = 4usize << 30;
        let count = total / length;
        let started = std::time::Instant::now();
        let before = processor_time();
        let sender = tokio::spawn(async move {
            let block = Bytes::from(vec![1; length]);
            let signals = host.signals();
            for sent in 0..count {
                if moves {
                    tokio::select! {
                        _ = signals.room() => {}
                        _ = host.keep_up() => panic!("the session has broken"),
                    }
                }
                let receipt = host.send_with_receipt_for_test(block.clone()).await;
                if sent % 8 == 0 {
                    receipt.await.unwrap().unwrap();
                }
            }
            host.next().await;
        });
        for _ in 0..count {
            assert_eq!(viewer.next().await.unwrap().unwrap().len(), length);
        }
        let seconds = started.elapsed().as_secs_f64();
        let megabytes = total as f64 / 1e6;
        println!(
            "MOVING_COST moves={moves} block={length} MB_per_s={:.0} processor_ms_per_100MB={:.1}",
            megabytes / seconds,
            (processor_time() - before).as_secs_f64() * 1e5 / megabytes
        );
        drop(viewer);
        sender.await.unwrap();
    }
}

#[cfg(unix)]
fn processor_time() -> Duration {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    let time = |time: libc::timeval| {
        Duration::new(time.tv_sec as u64, 0) + Duration::from_micros(time.tv_usec as u64)
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}

/// A clip goes on when the peer has confirmed what went before, and pictures do not count.
#[tokio::test]
async fn what_the_peer_has_not_confirmed_is_known_and_becomes_less() {
    set_password(7);
    let (mut viewer, mut host) = session(FILES).await;
    let signals = host.signals();
    assert_eq!(signals.unconfirmed(), 0);
    let block = Bytes::from(vec![1; 64 * 1024]);
    for blocks in 1..=4 {
        host.send_bytes(block.clone()).await.unwrap();
        assert!((blocks * block.len()..blocks * (block.len() + 100)).contains(&signals.unconfirmed()));
    }
    let picture = Msg { union: Some(Union::VideoFrame(Default::default())), ..Default::default() };
    let before = signals.unconfirmed();
    host.send(&picture).await.unwrap();
    assert_eq!(signals.unconfirmed(), before);
    assert!(tokio::time::timeout(Duration::from_millis(20), signals.confirmed_up_to(before - 1)).await.is_err());

    // It confirms so much at once.
    let reads = async { viewer.next().await.unwrap().unwrap() };
    tokio::select! {
        waited = async {
            let (_, waited) = tokio::join!(reads, tokio::time::timeout(REPORT_DELAY / 2, signals.confirmed_up_to(before - 1)));
            waited
        } => waited.unwrap(),
        _ = host.next() => unreachable!("the viewer sends nothing"),
    }
    assert!(signals.unconfirmed() < 3 * (block.len() + 100));
}
