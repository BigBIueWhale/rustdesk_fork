//! How long the viewer needs after an outage until the first picture from after it, and until the
//! first key is answered.
//!
//! Both sides are the real ones up to the messages of the session: the search, the handshake with its
//! limits, and the session that moves. Between them is a network that loses everything for a while. It
//! delays what it forwards, and it lets an old connection speak again only when the kernel's TCP would
//! have tried again.

use super::*;
use crate::{
    client::{Client, Data, Interface, LoginConfigHandler},
    direct_service::{Room, Strangers},
    server::authenticate_tcp_stream,
};
use async_trait::async_trait;
use hbb_common::{
    config::{choose_proxy, Config},
    message_proto::*,
    protobuf::Message as _,
    sodiumoxide::base64,
    tcp::moving::hand_over,
    tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpSocket, TcpStream},
        sync::{mpsc, watch},
        time::sleep_until,
    },
};
use std::sync::RwLock;

fn password() -> String {
    base64::encode([0x5b; 32], base64::Variant::Original)
}

/// Whether the network is there, and until when it was away the last time.
#[derive(Clone, Copy)]
struct Weather {
    is_away: bool,
    since: Instant,
    back: Instant,
}

/// When TCP tries again after an outage of this length: 0.2 seconds after the last answer, and then after
/// twice as long each time, up to two minutes.
fn tcp_tries_again(outage: Duration) -> Duration {
    let (mut at, mut pause) = (Duration::ZERO, Duration::from_millis(200));
    while at < outage {
        at += pause;
        pause = (pause * 2).min(Duration::from_secs(120));
    }
    at
}

/// After an outage TCP sends again what was lost, and begins with a single packet in each round trip.
const REVIVED_BYTES_PER_SECOND: f64 = 100_000.0;

/// Forwards in one direction, each piece after `delay`.
async fn forward(
    mut from: hbb_common::tokio::net::tcp::OwnedReadHalf,
    mut to: hbb_common::tokio::net::tcp::OwnedWriteHalf,
    delay: Duration,
    mut weather: watch::Receiver<Weather>,
) {
    let mut end = weather.clone();
    let (send, mut pieces) = mpsc::channel::<(Instant, Vec<u8>)>(1024);
    let read = async move {
        let mut buffer = vec![0; 65536];
        loop {
            match from.read(&mut buffer).await {
                Ok(0) => return false,
                Ok(length) => {
                    let piece = (Instant::now() + delay, buffer[..length].to_vec());
                    if send.send(piece).await.is_err() {
                        return false;
                    }
                }
                Err(_) => return true,
            }
        }
    };
    let write = async {
        let begun = Instant::now();
        let mut is_revived = false;
        while let Some((at, piece)) = pieces.recv().await {
            sleep_until(at).await;
            loop {
                let now = *weather.borrow_and_update();
                if now.is_away {
                    if weather.changed().await.is_err() {
                        return;
                    }
                } else if now.since > begun {
                    sleep_until(now.since + tcp_tries_again(now.back - now.since)).await;
                    is_revived = true;
                    break;
                } else {
                    break;
                }
            }
            if is_revived {
                sleep(Duration::from_secs_f64(piece.len() as f64 / REVIVED_BYTES_PER_SECOND)).await;
            }
            if to.write_all(&piece).await.is_err() {
                return;
            }
        }
    };
    // A reset arrives as one, and an end as an end behind all that was sent before it, but only over a network.
    let was_reset = {
        tokio::pin!(write);
        let end = tokio::select! { was_reset = read => Some(was_reset), () = &mut write => None };
        if end == Some(false) {
            write.await;
        }
        end == Some(true)
    };
    while end.borrow_and_update().is_away {
        if end.changed().await.is_err() {
            return;
        }
    }
    if was_reset {
        to.as_ref().set_linger(Some(Duration::ZERO)).unwrap();
        to.forget();
    }
}

/// Connects viewers with the host at `host`. While the network is away nobody can connect. A host that lets only one in accepts
/// the others and says nothing.
async fn network(address: SocketAddr, host: SocketAddr, delay: Duration, weather: watch::Receiver<Weather>, only_one: bool) {
    let mut change = weather.clone();
    let mut is_one_in = false;
    loop {
        while change.borrow_and_update().is_away {
            change.changed().await.unwrap();
        }
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_reuseaddr(true).unwrap();
        socket.bind(address).unwrap();
        let listener = socket.listen(64).unwrap();
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = change.changed() => break,
            };
            let Ok((viewer, _)) = accepted else { break };
            let weather = weather.clone();
            let is_ignored = only_one && std::mem::replace(&mut is_one_in, true);
            tokio::spawn(async move {
                if is_ignored {
                    sleep(Duration::from_secs(30)).await;
                    return drop(viewer);
                }
                // The first round trip of a connection.
                sleep(delay * 2).await;
                // The scene may be over.
                let Ok(host) = TcpStream::connect(host).await else { return };
                viewer.set_nodelay(true).unwrap();
                host.set_nodelay(true).unwrap();
                let ((from_viewer, to_viewer), (from_host, to_host)) =
                    (viewer.into_split(), host.into_split());
                tokio::select! {
                    _ = forward(from_viewer, to_host, delay, weather.clone()) => {}
                    _ = forward(from_host, to_viewer, delay, weather) => {}
                }
            });
        }
    }
}

fn chat(text: String) -> Message {
    let mut misc = Misc::new();
    misc.set_chat_message(ChatMessage { text, ..Default::default() });
    let mut message = Message::new();
    message.set_misc(misc);
    message
}

fn text_of(message: &Message) -> &str {
    &message.misc().chat_message().text
}

/// The host, without a screen: it answers keys, and shows how old its pictures are.
/// `on_the_line` is how much of a paste is on the line all the time.
async fn serve(listener: TcpListener, strangers: Arc<Strangers>, kind: Kind, begun: Instant, on_the_line: usize) {
    loop {
        let (stream, from) = listener.accept().await.unwrap();
        let stranger = strangers.admit(from.ip());
        tokio::spawn(async move {
            let Ok((mut stream, generation)) = authenticate_tcp_stream(stream, from, stranger).await else {
                return;
            };
            // What every new connection gets, whatever it is for.
            let mut probe = Message::new();
            probe.set_test_delay(TestDelay::new());
            stream.send(&probe).await.unwrap();
            let Some(Ok(first)) = stream.next().await else {
                return;
            };
            if hbb_common::tcp::moving::is_ask(&first) {
                let given = hand_over(stream.tcp().take(), &first, generation);
                let Err((back, refusal)) = given else { return };
                *stream.tcp() = back;
                stream.send_bytes(refusal).await.unwrap();
                if stream.next().await.is_none() {
                    return;
                }
            }
            let password = Config::permanent_password_in_force_at(generation).unwrap();
            stream.send(&chat("welcome".to_owned())).await.unwrap();
            stream.tcp().move_as_host(kind, password).unwrap();
            let signals = stream.signals();
            // Behind a tunnel is a program that returns every byte.
            while kind.number == moving_kind::TUNNEL.number {
                let Some(Ok(bytes)) = stream.next().await else {
                    // Like the real host: it answers the end with its own, or the viewer would look for it.
                    let _ = stream.flush_writer().await;
                    return;
                };
                stream.send_bytes(bytes.freeze()).await.unwrap();
            }
            let mut heard = Instant::now();
            let mut pictures = interval(Duration::from_millis(50));
            let mut waits_for_receipt = false;
            let mut pieces = interval(Duration::from_millis(5));
            loop {
                tokio::select! {
                    message = stream.next() => {
                        let Some(Ok(message)) = message else { return };
                        heard = Instant::now();
                        let message = Message::parse_from_bytes(&message).unwrap();
                        match message.union {
                            Some(message::Union::VideoFrameReceipt(_)) => waits_for_receipt = false,
                            _ => stream.send(&message).await.unwrap(),
                        }
                    }
                    _ = signals.moved() => {
                        heard = Instant::now();
                        waits_for_receipt = false;
                    }
                    _ = pieces.tick(), if signals.unconfirmed() < on_the_line => {
                        stream.send(&chat(PIECE.repeat(1_000))).await.unwrap();
                    }
                    _ = pictures.tick(), if !waits_for_receipt => {
                        let mut picture = VideoFrame::new();
                        picture.generation = begun.elapsed().as_millis() as u64;
                        let mut message = Message::new();
                        message.set_video_frame(picture);
                        stream.send(&message).await.unwrap();
                        waits_for_receipt = true;
                    }
                    _ = sleep_until(heard + kind.keep) => return,
                }
            }
        });
    }
}

#[derive(Clone)]
struct Viewer(Arc<RwLock<LoginConfigHandler>>);

impl Viewer {
    fn of(address: SocketAddr) -> Self {
        let mut login = LoginConfigHandler::default();
        login.id = address.to_string();
        login.password_prs = password().into_bytes();
        Self(Arc::new(RwLock::new(login)))
    }

    fn address(&self) -> SocketAddr {
        self.0.read().unwrap().id.parse().unwrap()
    }
}

#[async_trait]
impl Interface for Viewer {
    fn send(&self, _data: Data) {}
    fn try_send(&self, _data: Data) -> ResultType<()> {
        Ok(())
    }
    fn require_credential_replacement(&self) -> Option<u64> {
        None
    }
    fn msgbox(&self, _msgtype: &str, _title: &str, _text: &str, _link: &str) {}
    fn handle_login_error(&self, _err: &str) -> bool {
        false
    }
    fn handle_peer_info(&self, _pi: PeerInfo) {}
    fn set_multiple_windows_session(&self, _sessions: Vec<WindowsSession>) {}
    async fn handle_login_from_ui(&self, _password: String, _remember: bool, _peer: &mut Stream) {}
    async fn handle_test_delay(&self, _delay: TestDelay, _peer: &mut Stream) {}
    fn get_lch(&self) -> Arc<RwLock<LoginConfigHandler>> {
        self.0.clone()
    }
}

struct Outcome {
    picture: Duration,
    key: Duration,
    moved: bool,
    /// Those from before the outage that were shown after it as if they were new, and whether there were marked ones.
    old_pictures: usize,
    waited: bool,
    moves: usize,
    searches: bool,
}

/// A host, a network and a viewer.
struct Scene {
    tasks: Vec<tokio::task::JoinHandle<()>>,
    weather: watch::Sender<Weather>,
    viewer: Viewer,
    kind: Kind,
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|task| task.abort());
    }
}

impl Scene {
    async fn new(kind: Kind, delay: Duration, begun: Instant) -> Self {
        Self::with(kind, delay, begun, 0, false).await
    }

    async fn with(kind: Kind, delay: Duration, begun: Instant, on_the_line: usize, only_one: bool) -> Self {
        let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host_address = host.local_addr().unwrap();
        let strangers = Strangers::new(Room::within(1024));
        let turns = {
            let strangers = strangers.clone();
            async move { strangers.grant_turns().await }
        };
        let address = {
            let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
            socket.local_addr().unwrap()
        };
        let fine = Weather { is_away: false, since: begun, back: begun };
        let (weather, forecast) = watch::channel(fine);
        let tasks = vec![
            tokio::spawn(turns),
            tokio::spawn(serve(host, strangers, kind, begun, on_the_line)),
            tokio::spawn(network(address, host_address, delay, forecast, only_one)),
        ];
        let viewer = Viewer::of(address);
        Self { tasks, weather, viewer, kind }
    }

    async fn log_in(&self, last: Option<SocketAddr>) -> Stream {
        let mut stream = Client::find_again(self.viewer.clone(), last).await.unwrap();
        stream.send(&chat("login".to_owned())).await.unwrap();
        loop {
            let message = stream.next().await.unwrap().unwrap();
            if text_of(&Message::parse_from_bytes(&message).unwrap()) == "welcome" {
                break;
            }
        }
        stream.tcp().move_as_viewer(self.kind).unwrap();
        stream
    }

    async fn away(&self, since: Instant, back: Instant) {
        sleep_until(since).await;
        self.weather.send_replace(Weather { is_away: true, since, back });
        sleep_until(back).await;
        self.weather.send_replace(Weather { is_away: false, since, back });
    }
}

/// One session, one outage, and the times after it.
async fn outage(conn_type: ConnType, outage: Duration, delay: Duration) -> Outcome {
    let begun = Instant::now();
    outage_in(Scene::new(kind_of(conn_type), delay, begun).await, conn_type, &[(Duration::from_secs(2), outage)], begun).await
}

/// Each outage begins so long after the scene, and lasts so long. The last one is measured.
async fn outage_in(scene: Scene, conn_type: ConnType, outages: &[(Duration, Duration)], begun: Instant) -> Outcome {
    let viewer = scene.viewer.clone();
    let mut stream = scene.log_in(None).await;
    let mut keeper = Keeper::new(conn_type);
    let (mut old_pictures, mut waited) = (0, false);
    let signals = stream.signals();
    let mut moves = 0;
    let last = outages[outages.len() - 1];
    let back = begun + last.0 + last.1;
    let change = async {
        for (since, length) in outages {
            scene.away(begun + *since, begun + *since + *length).await;
        }
        std::future::pending::<()>().await
    };
    tokio::pin!(change);
    let mut keys = interval(Duration::from_millis(50));
    let mut moved = true;
    let (mut picture, mut key) = (None, None);
    // Every key has a number, and is answered once and in its order, as long as the session lives.
    let (mut typed, mut expected) = (0u64, 0u64);
    while picture.is_none() || key.is_none() {
        let last = stream.remote_addr();
        let find = || -> Search { Box::pin(Client::find_again(viewer.clone(), last)) };
        let next = tokio::select! {
            next = keeper.next(&mut stream, true, find) => next,
            _ = keys.tick() => {
                let text = format!("{} {typed}", begun.elapsed().as_millis());
                typed += 1;
                stream.send(&chat(text)).await.unwrap();
                continue;
            }
            () = signals.moved() => {
                moves += 1;
                continue;
            }
            _ = &mut change => unreachable!(),
        };
        let message = match next {
            Next::Read(Some(Ok(message))) => Message::parse_from_bytes(&message).unwrap(),
            // The viewer's program does the same after the end of a connection without a reason.
            Next::LogIn | Next::Read(None) => {
                moved = false;
                let again = scene.log_in(last);
                stream = tokio::select! {
                    stream = again => stream,
                    _ = &mut change => unreachable!(),
                };
                keeper = Keeper::new(conn_type);
                expected = typed;
                continue;
            }
            Next::Read(end) => panic!("the session has ended: {end:?}"),
            Next::Ended => panic!("somebody has ended the session"),
            Next::Failed(error) => panic!("the session has failed: {error}"),
        };
        let after = |millis: u128| begun + Duration::from_millis(millis as u64) >= back;
        if let Some(message::Union::VideoFrame(frame)) = &message.union {
            // Until then the window says that the computer does not answer.
            let is_current = !keeper.catches_up();
            waited |= !is_current && Instant::now() > back;
            if is_current && after(frame.generation.into()) {
                picture.get_or_insert_with(|| back.elapsed());
            } else if is_current && Instant::now() > back {
                old_pictures += 1;
            }
            let mut receipt = Message::new();
            receipt.set_video_frame_receipt(VideoFrameReceipt::new());
            stream.send(&receipt).await.unwrap();
        } else if matches!(&message.union, Some(message::Union::Misc(_))) && !text_of(&message).starts_with(PIECE) {
            let (millis, number) = text_of(&message).split_once(' ').unwrap();
            if after(millis.parse().unwrap()) {
                key.get_or_insert_with(|| back.elapsed());
            }
            assert_eq!(number.parse(), Ok(expected), "missing, twice or in another order");
            expected += 1;
        }
    }
    Outcome {
        picture: picture.unwrap(),
        key: key.unwrap(),
        moved,
        old_pictures,
        waited,
        moves,
        searches: keeper.search.is_some() || keeper.question.is_some(),
    }
}

/// Runs so many of them at once, and returns the longest times until a picture and a key.
fn measure(conn_type: ConnType, seconds: u64, delay: u64, times: usize) -> (Duration, Duration, bool) {
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let runs = async {
        let runs = (0..times).map(|index| async move {
            // Not all at the same moment of their clocks.
            sleep(Duration::from_millis(37 * index as u64)).await;
            let length = Duration::from_millis(seconds * 1000 + 53 * index as u64);
            outage(conn_type, length, Duration::from_millis(delay)).await
        });
        hbb_common::futures::future::join_all(runs).await
    };
    let outcomes = runtime.block_on(runs);
    let sorted = |time: fn(&Outcome) -> Duration| {
        let mut times: Vec<_> = outcomes.iter().map(time).collect();
        times.sort();
        times
    };
    let (pictures, keys) = (sorted(|outcome| outcome.picture), sorted(|outcome| outcome.key));
    let moved = outcomes.iter().filter(|outcome| outcome.moved).count();
    println!(
        "NETWORK_RETURN outage={seconds}s round_trip={}ms runs={times} moved={moved} picture_median={:.2}s picture_most={:.2}s key_median={:.2}s key_most={:.2}s",
        delay * 2,
        pictures[times / 2].as_secs_f32(),
        pictures[times - 1].as_secs_f32(),
        keys[times / 2].as_secs_f32(),
        keys[times - 1].as_secs_f32(),
    );
    (pictures[times - 1], keys[times - 1], moved == times)
}

const LIMIT: Duration = Duration::from_millis(2_500);
const PIECE: &str = "of a paste";

/// TCP tries again 6.2 seconds after the beginning of the outage, a moment after its end. The old connection speaks first, and
/// has a paste to deliver. Before, that ended the search, and for seconds the picture was one from before the outage.
///
/// What is tested is who wins, and not how fast: a new connection needs time to log in, and on a busy computer much more. So the paste
/// takes the old connection ten seconds, and the picture has to come long before that. On an idle computer it comes within one.
#[test]
fn an_old_connection_that_speaks_first_does_not_make_the_picture_old() {
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let ms = Duration::from_millis;
    let mut lines = Vec::new();
    let control = ConnType::DEFAULT_CONN;
    let once = |length: u64| vec![(ms(2_000), ms(length))];
    for (what, conn_type, on_the_line, only_one, outages, moves, most) in [
        ("a paste", control, 1_000_000, false, once(6_100), Some(true), 7_000),
        ("a paste, a little earlier", control, 1_000_000, false, once(6_000), Some(true), 7_000),
        // Either may win.
        ("nothing waits", control, 0, false, once(6_100), None, 7_000),
        // The old one has to deliver everything first.
        ("no other connection gets in", control, 200_000, true, once(6_100), Some(false), 20_000),
        // All of it is kept until it has arrived, so another connection would carry it twice.
        ("files", ConnType::FILE_TRANSFER, 200_000, false, once(6_100), Some(false), 20_000),
    ] {
        let outcome = runtime.block_on(async {
            let begun = Instant::now();
            let scene = Scene::with(kind_of(conn_type), ms(40), begun, on_the_line, only_one).await;
            outage_in(scene, conn_type, &outages, begun).await
        });
        let is_live = conn_type == control;
        // With another connection there may be none of the old ones at all.
        let is_honest = outcome.old_pictures == 0 && (outcome.waited || outcome.moves > 0) || !is_live;
        let good = outcome.moved && is_honest && !outcome.searches
            && moves.map_or(true, |moves| (outcome.moves > 0) == moves) && outcome.picture <= ms(most) && outcome.key <= ms(most);
        lines.push((good, format!("{what}: picture {:?}, key {:?}, old ones shown as new: {}, old ones marked: {}, moves: {}, still searching: {}",
            outcome.picture, outcome.key, outcome.old_pictures, outcome.waited, outcome.moves, outcome.searches)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{text}");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
}

/// The old connection is asked when it speaks again. If it falls silent once more before the answer, that comes before everything that
/// has waited since then.
#[tokio::test]
async fn an_answer_from_before_a_second_silence_says_nothing() {
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    let scene = Scene::new(moving_kind::CONTROL, Duration::from_millis(5), Instant::now()).await;
    let mut stream = scene.log_in(None).await;
    let mut keeper = Keeper::new(ConnType::DEFAULT_CONN);
    let find = || -> Search { Box::pin(std::future::pending()) };
    let answer = |time| {
        let mut message = Message::new();
        message.set_test_delay(TestDelay { time, from_client: true, ..Default::default() });
        message.write_to_bytes().unwrap()
    };
    for number in 1..=3 {
        // Nobody reads from the stream here, so nothing arrives.
        for _ in 0..20 {
            assert!(keeper.look(&mut stream, &find).is_none());
        }
        assert!(keeper.catches_up() && keeper.search.is_some());
        assert!((1..number).all(|number| !keeper.is_answered_by(&answer(number))), "it is silent");
        // Something arrives.
        keeper.silence.is_back();
        assert!(keeper.look(&mut stream, &find).is_none());
        keeper.ask(&mut stream).await;
        assert!((1..number).all(|number| !keeper.is_answered_by(&answer(number))), "from before the silence number {number}");
        assert!(keeper.is_answered_by(&answer(number)) && keeper.catches_up());
    }
    // A question of the host is no answer.
    let mut question = Message::new();
    question.set_test_delay(TestDelay { time: 3, ..Default::default() });
    assert!(!keeper.is_answered_by(&question.write_to_bytes().unwrap()));
}

/// A line that falls silent again and again. The session may move each time, but not when the line is good.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_stutters_does_not_move_the_session_without_end() {
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    const STUTTERS: u32 = 5;
    let (ms, begun) = (Duration::from_millis, Instant::now());
    let scene = Scene::with(moving_kind::CONTROL, ms(40), begun, 100_000, false).await;
    let viewer = scene.viewer.clone();
    let mut stream = scene.log_in(None).await;
    let mut keeper = Keeper::new(ConnType::DEFAULT_CONN);
    let signals = stream.signals();
    let weather = async {
        for stutter in 0..STUTTERS {
            let since = begun + ms(2_000) + ms(6_500) * stutter;
            scene.away(since, since + ms(3_200 + 150 * u64::from(stutter))).await;
        }
        sleep(ms(13_000)).await;
    };
    tokio::pin!(weather);
    let (mut moves, mut worst, mut last_move) = (0, Duration::ZERO, begun);
    loop {
        let last = stream.remote_addr();
        let find = || -> Search { Box::pin(Client::find_again(viewer.clone(), last)) };
        let next = tokio::select! {
            next = keeper.next(&mut stream, true, find) => next,
            () = signals.moved() => {
                moves += 1;
                last_move = Instant::now();
                continue;
            }
            () = &mut weather => break,
        };
        let Next::Read(Some(Ok(message))) = next else { panic!("the session has ended") };
        if let Some(message::Union::VideoFrame(frame)) = Message::parse_from_bytes(&message).unwrap().union {
            if !keeper.catches_up() {
                worst = worst.max(begun.elapsed().saturating_sub(ms(frame.generation)));
            }
            let mut receipt = Message::new();
            receipt.set_video_frame_receipt(VideoFrameReceipt::new());
            stream.send(&receipt).await.unwrap();
        }
    }
    println!("{STUTTERS} stutters: {moves} moves, the last one {:?} ago, the oldest picture that was not marked: {worst:?}", last_move.elapsed());
    assert!((1..=STUTTERS).contains(&moves) && last_move.elapsed() > ms(8_000), "{moves} moves, the last one {:?} ago", last_move.elapsed());
    assert!(worst < ms(3_600), "{worst:?}");
    assert!(!keeper.catches_up() && keeper.search.is_none());
}

#[test]
fn after_an_outage_the_picture_and_the_keys_are_fresh_within_the_limit() {
    let runs = [5, 18].map(|seconds| {
        std::thread::spawn(move || measure(ConnType::DEFAULT_CONN, seconds, 25, 4))
    });
    for run in runs {
        let (picture, key, moved) = run.join().unwrap();
        assert!(moved && picture <= LIMIT && key <= LIMIT, "{picture:?} {key:?}");
    }
}

/// A program sends numbers through a tunnel and gets them back, while the network goes away twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_delivers_every_byte_over_two_outages() {
    Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
    let begun = Instant::now();
    let scene = Scene::new(moving_kind::TUNNEL, Duration::from_millis(10), begun).await;
    send_through_a_tunnel(scene, begun).await;
}

/// The choice of a proxy counts for the whole process, so such a test has one of its own. `name` is its own name.
fn with_own_settings(name: &str, test: impl std::future::Future<Output = ()>) {
    const ROOT: &str = "RUSTDESK_PROXY_TEST_ROOT";
    if std::env::var_os(ROOT).is_some() {
        return tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(test);
    }
    let root = std::env::temp_dir().join(format!("proxy-{}", hbb_common::uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--color", "never", "--test-threads=1", "--nocapture"])
        .env(ROOT, &root)
        .env("XDG_CONFIG_HOME", &root)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "no test has the name {name}");
}

/// The same through a proxy. Nobody reaches the address of the computer without it.
#[test]
fn a_tunnel_through_a_proxy_delivers_every_byte_over_two_outages() {
    with_own_settings("client::network_return::tests::a_tunnel_through_a_proxy_delivers_every_byte_over_two_outages", async {
        Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
        let begun = Instant::now();
        let mut scene = Scene::new(moving_kind::TUNNEL, Duration::from_millis(10), begun).await;
        let computer: SocketAddr = "192.0.2.7:21118".parse().unwrap();
        let used = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        choose_proxy(&format!("socks5://{}", listener.local_addr().unwrap()), "", None).unwrap();
        scene.tasks.push(tokio::spawn(socks5(listener, scene.viewer.address(), computer, used.clone())));
        scene.viewer = Viewer::of(computer);
        send_through_a_tunnel(scene, begun).await;
        // The first one, and at least one after each outage.
        assert!(used.load(Ordering::Relaxed) >= 3);
    });
}

/// The password of a proxy is often the one for everything at a company, and it expires. A search that goes on would lock it.
#[test]
fn all_searches_end_after_one_login_that_the_proxy_refuses() {
    with_own_settings("client::network_return::tests::all_searches_end_after_one_login_that_the_proxy_refuses", async {
        for (scheme, answers) in [
            ("http", vec![&b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"[..]]),
            ("socks5", vec![&[5, 2][..], &[1, 1]]),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let logins = Arc::new(AtomicUsize::new(0));
            let count = logins.clone();
            let proxy = tokio::spawn(async move {
                loop {
                    let (mut viewer, _) = listener.accept().await.unwrap();
                    let (answers, count) = (answers.clone(), count.clone());
                    tokio::spawn(async move {
                        let (mut part, last) = ([0; 1024], answers.len() - 1);
                        for (index, answer) in answers.into_iter().enumerate() {
                            if viewer.read(&mut part).await? == 0 {
                                break;
                            }
                            if index == last {
                                count.fetch_add(1, Ordering::Relaxed);
                                sleep(Duration::from_millis(1200)).await;
                            }
                            viewer.write_all(answer).await?;
                        }
                        std::io::Result::Ok(())
                    });
                }
            });
            choose_proxy(&format!("{scheme}://{address}"), "me", Some("expired")).unwrap();
            let sentence = format!("The proxy {{{address}}} does not accept the user name and password.");
            let key = |stream| async move { (stream, Ok(None)) };
            // The sessions of several windows. They would try it twice a second.
            let searches = (0..5).map(|_| super::find("192.0.2.7:21118", "a", None, key));
            let searches = hbb_common::futures::future::join_all(searches);
            for found in timeout(Duration::from_secs(5), searches).await.unwrap() {
                let error = found.err().unwrap();
                assert_eq!(error.to_string(), sentence);
                assert!(!crate::client::connection_error_passes(&error), "the window would try again by itself");
            }
            let answers = || tokio::task::spawn_blocking(|| crate::client::wake::answers("192.0.2.7".to_owned()));
            assert_eq!(answers().await.unwrap().err().unwrap().to_string(), sentence);
            assert_eq!(logins.load(Ordering::Relaxed), 1, "{scheme}");
            // Only the user himself tries it once more.
            hbb_common::proxy::may_log_in_again();
            assert!(answers().await.unwrap().is_err());
            assert_eq!(logins.load(Ordering::Relaxed), 2, "{scheme}");
            proxy.abort();
        }
    });
}

/// Four sessions look for a computer that is away for long, through an HTTP proxy with a login that says nothing about it until
/// it is back. No login has been accepted for a while, so they try it one after the other.
#[test]
fn searches_through_a_silent_proxy_find_the_computer_when_it_is_back() {
    with_own_settings("client::network_return::tests::searches_through_a_silent_proxy_find_the_computer_when_it_is_back", async {
        const ROUND_TRIP: Duration = Duration::from_millis(300);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        choose_proxy(&format!("http://{}", listener.local_addr().unwrap()), "me", Some("right")).unwrap();
        let back = Instant::now() + Duration::from_secs(10);
        let logins = Arc::new(AtomicUsize::new(0));
        let count = logins.clone();
        tokio::spawn(async move {
            loop {
                let (mut viewer, _) = listener.accept().await.unwrap();
                let count = count.clone();
                tokio::spawn(async move {
                    let mut part = [0; 1024];
                    if viewer.read(&mut part).await? == 0 {
                        return Ok(());
                    }
                    count.fetch_add(1, Ordering::Relaxed);
                    sleep(ROUND_TRIP).await;
                    if Instant::now() >= back {
                        viewer.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                    }
                    // One that was asked before stays silent, as if the packets to the computer were lost.
                    viewer.read(&mut part).await.map(|_| ())
                });
            }
        });
        let key = |stream| async move { (stream, Ok(None)) };
        let searches = (0..4).map(|_| async {
            let found = super::find("192.0.2.7:21118", "a", None, key).await.unwrap();
            assert!(found.is_ok());
            Instant::now().duration_since(back)
        });
        let searches = hbb_common::futures::future::join_all(searches);
        let late = timeout(Duration::from_secs(30), searches).await.expect("a search has not found the computer");
        let before = logins.load(Ordering::Relaxed);
        println!("SILENT_PROXY found_after={late:?} logins={before}");
        assert!(late.iter().all(|late| *late < Duration::from_secs(5)), "{late:?}");
    });
}

/// `ssh -D` says that it is connected before it tries. So a computer that sleeps would count as awake.
#[test]
fn a_computer_is_awake_when_rustdesk_answers_there() {
    with_own_settings("client::network_return::tests::a_computer_is_awake_when_rustdesk_answers_there", async {
        let is_awake = || tokio::task::spawn_blocking(|| crate::client::wake::answers("192.0.2.7:21118".to_owned()));
        for hangs_up in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            choose_proxy(&format!("socks5://{}", listener.local_addr().unwrap()), "", None).unwrap();
            let ssh = tokio::spawn(async move {
                let (mut viewer, _) = listener.accept().await.unwrap();
                viewer.read_exact(&mut [0; 3]).await.unwrap();
                viewer.write_all(&[5, 0]).await.unwrap();
                viewer.read_exact(&mut [0; 10]).await.unwrap();
                viewer.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                sleep(Duration::from_secs(if hangs_up { 1 } else { 20 })).await;
            });
            let begun = Instant::now();
            assert!(!is_awake().await.unwrap().unwrap(), "hangs up: {hangs_up}");
            assert!(begun.elapsed() < Duration::from_secs(9), "the packet waits for this answer");
            ssh.abort();
        }

        // The same way to one that is there. It does not know the password that the question names.
        Config::set_permanent_password_prs_for_runtime(&password()).unwrap();
        let mut scene = Scene::new(moving_kind::TUNNEL, Duration::from_millis(10), Instant::now()).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        choose_proxy(&format!("socks5://{}", listener.local_addr().unwrap()), "", None).unwrap();
        let (computer, used) = ("192.0.2.7:21118".parse().unwrap(), Arc::new(AtomicUsize::new(0)));
        scene.tasks.push(tokio::spawn(socks5(listener, scene.viewer.address(), computer, used)));
        for _ in 0..10 {
            assert!(is_awake().await.unwrap().unwrap());
        }
        // None of these questions was a wrong attempt, which would make the host wait.
        choose_proxy("", "", None).unwrap();
        let _stream = scene.log_in(None).await;
    });
}

/// Connects everybody who asks for `computer` with `address`.
async fn socks5(listener: TcpListener, address: SocketAddr, computer: SocketAddr, used: Arc<AtomicUsize>) {
    let SocketAddr::V4(computer) = computer else { panic!("not in this test") };
    let expected = [&[5, 1, 0, 1][..], &computer.ip().octets(), &computer.port().to_be_bytes()].concat();
    loop {
        let (mut viewer, _) = listener.accept().await.unwrap();
        let (expected, used) = (expected.clone(), used.clone());
        tokio::spawn(async move {
            let mut greeting = [0; 3];
            viewer.read_exact(&mut greeting).await?;
            viewer.write_all(&[5, 0]).await?;
            let mut question = [0; 10];
            viewer.read_exact(&mut question).await?;
            assert_eq!(question[..], expected);
            let mut network = TcpStream::connect(address).await?;
            viewer.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            used.fetch_add(1, Ordering::Relaxed);
            tokio::io::copy_bidirectional(&mut viewer, &mut network).await
        });
    }
}

async fn send_through_a_tunnel(scene: Scene, begun: Instant) {
    use hbb_common::tokio_util::{codec::{BytesCodec, Framed}, sync::CancellationToken};
    let stream = scene.log_in(None).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (program, near) =
        tokio::join!(TcpStream::connect(listener.local_addr().unwrap()), listener.accept());
    let (mut from_tunnel, mut to_tunnel) = program.unwrap().into_split();
    let near = Framed::new(near.unwrap().0, BytesCodec::new());
    let cancellation = CancellationToken::new();
    let relay = {
        let (viewer, cancellation) = (scene.viewer.clone(), cancellation.clone());
        tokio::spawn(async move {
            crate::port_forward::run_forward(near, stream, viewer, &cancellation).await
        })
    };
    let last = begun + Duration::from_secs(26);
    let send = async {
        let mut number = 0u32;
        while Instant::now() < last {
            let block: Vec<u8> = (number..number + 4096).flat_map(u32::to_be_bytes).collect();
            to_tunnel.write_all(&block).await.unwrap();
            number += 4096;
            sleep(Duration::from_millis(1)).await;
        }
        to_tunnel.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        number
    };
    let receive = async {
        let mut expected = 0u32;
        loop {
            let number = from_tunnel.read_u32().await.unwrap();
            if number == u32::MAX {
                return expected;
            }
            assert_eq!(number, expected, "a byte is missing or came twice");
            expected += 1;
        }
    };
    let weather = async {
        for second in [1, 14] {
            let since = begun + Duration::from_secs(second);
            scene.away(since, since + Duration::from_secs(10)).await;
        }
    };
    let ((sent, received), ()) = tokio::join!(
        async { tokio::join!(send, receive) },
        weather
    );
    assert_eq!(sent, received);
    println!("TUNNEL_OUTAGES numbers={sent} megabytes={} outages=2", sent / 250_000);
    drop((from_tunnel, to_tunnel));
    relay.await.unwrap().unwrap();
}

/// Without a proxy, a search always ends with an answer.
async fn find<K, F>(target: &str, password: &str, last: Option<SocketAddr>, key: K) -> Found
where
    K: Fn(Stream) -> F,
    F: std::future::Future<Output = (Stream, Keyed)>,
{
    super::find(target, password, last, key).await.unwrap()
}

fn wrong() -> Keyed {
    Err(WRONG)
}

/// Many connections of a tunnel look for the same computer. How often they prove `password`, and how
/// many of them end with a connection.
async fn search_together(password: &str, answer: fn() -> Keyed) -> (usize, usize) {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    let proofs = AtomicUsize::new(0);
    let key = |stream| {
        let proofs = &proofs;
        async move {
            proofs.fetch_add(1, Ordering::Relaxed);
            sleep(Duration::from_millis(300)).await;
            (stream, answer())
        }
    };
    let searches = (0..30).map(|_| find(&target, password, None, &key));
    let searches = hbb_common::futures::future::join_all(searches);
    let found = timeout(Duration::from_secs(8), searches).await.unwrap();
    (proofs.load(Ordering::Relaxed), found.iter().filter(|found| found.is_ok()).count())
}

#[tokio::test]
async fn many_connections_make_three_mistakes_and_wait_only_for_the_first_proof() {
    // Another window knows the new password.
    let (former, new) = tokio::join!(search_together("a", wrong), search_together("b", || Ok(None)));
    assert_eq!(former, (REFUSALS, 0));
    assert_eq!(new.1, 30);
}

/// How many connections so many searches open in two seconds, if each proof gets this answer at once.
async fn connections(searches: usize, answer: ViewerKeyingError) -> usize {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = host.local_addr().unwrap();
    let (target, opened) = (address.to_string(), AtomicUsize::new(0));
    let accept = async {
        loop {
            drop(host.accept().await.unwrap());
            opened.fetch_add(1, Ordering::Relaxed);
        }
    };
    let key = |stream| async move { (stream, Err(answer)) };
    let all = (0..searches).map(|_| find(&target, "a", Some(address), key));
    let all = hbb_common::futures::future::join_all(all);
    let _ = timeout(Duration::from_secs(2), async { tokio::join!(accept, all) }).await;
    opened.into_inner()
}

/// Each connection tells the others that the computer is there. If it ends at once, they must not wake each other
/// again and again.
#[tokio::test]
async fn searches_do_not_flood_a_host_that_takes_no_proof() {
    use HandshakeError::{Confirmation, Io, Paused};
    // After a refusal and during a pause nobody proves the password. A router can accept for a computer that is away.
    for answer in [Confirmation, Paused(3600), Io].map(ViewerKeyingError::Handshake) {
        let opened = tokio::join!(connections(1, answer), connections(3, answer), connections(30, answer));
        println!("CONNECTIONS_IN_TWO_SECONDS {answer:?} {opened:?}");
        // By its own timer each of three makes two attempts in a second.
        assert!(opened.0 <= 5 && opened.1 <= 30 && opened.2 <= 120, "{answer:?} {opened:?}");
    }
}

/// How a search ends if the first `times` proofs are answered with `error`, after how many of them, and after how
/// long. `None` if it goes on.
async fn refused(error: HandshakeError, times: usize) -> (Option<Result<(), ViewerKeyingError>>, usize, Duration) {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    let proofs = AtomicUsize::new(0);
    let key = |stream| {
        let proofs = &proofs;
        // An attempt that is given up before its proof does not come here.
        async move {
            let is_refused = proofs.fetch_add(1, Ordering::Relaxed) < times;
            (stream, if is_refused { Err(ViewerKeyingError::Handshake(error)) } else { Ok(None) })
        }
    };
    let begun = Instant::now();
    let found = timeout(Duration::from_secs(9), find(&target, "a", None, key)).await;
    (found.ok().map(|found| found.map(|_| ())), proofs.load(Ordering::Relaxed), begun.elapsed())
}

/// Somebody stands at the address for a moment. Nobody can tell his refusals from right ones, but the computer
/// itself refuses again. After five mistakes it would let this address wait.
#[tokio::test]
async fn a_session_believes_only_the_third_refusal_and_its_owner_learns_it_within_seconds() {
    use HandshakeError::{Confirmation, Pake, Paused, PeerConfirmationUnavailable, Protocol};
    let believed = REFUSALS;
    let refusals = [Confirmation, PeerConfirmationUnavailable, Protocol, Pake].map(|error| async move {
        let (once, twice, always) = tokio::join!(
            refused(error, 1),
            refused(error, believed - 1),
            refused(error, usize::MAX)
        );
        assert_eq!((once.0, once.1), (Some(Ok(())), 2), "{error:?}");
        assert_eq!((twice.0, twice.1), (Some(Ok(())), believed), "{error:?}");
        let refusal = ViewerKeyingError::Handshake(error);
        assert_eq!((always.0, always.1), (Some(Err(refusal)), believed), "{error:?}");
        assert!(always.2 >= BETWEEN_REFUSALS * 2 && always.2 < Duration::from_secs(7), "{:?}", always.2);
    });
    let pauses = async {
        let (once, always) = tokio::join!(refused(Paused(3600), 1), refused(Paused(3600), usize::MAX));
        assert_eq!((once.0, once.1), (Some(Ok(())), 2));
        assert_eq!(always.0, None, "it tries again later");
        assert!(always.1 <= 2, "{} times in 9 seconds", always.1);
    };
    tokio::join!(hbb_common::futures::future::join_all(refusals), pauses);
}

/// A host with this password, which says so if it was another.
async fn answer(host: &TcpListener, password: &str) -> bool {
    use hbb_common::cpace::{run_responder, send_refusal};
    let mut stream = host.accept().await.unwrap().0;
    let is_right = run_responder(&mut stream, password).await.is_ok();
    if !is_right {
        send_refusal(&mut stream, None).await.unwrap();
    }
    is_right
}

/// Every program that uses a tunnel makes a new connection. One forged refusal would close the tunnel until
/// somebody types the password again.
#[tokio::test]
async fn a_new_connection_with_a_password_that_was_right_believes_only_the_third_refusal() {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = host.local_addr().unwrap();
    let viewer = Viewer::of(address);
    let other = base64::encode([0x5c; 32], base64::Variant::Original);
    let answers = [true, false, false, true, false, false, false];
    let answers = async {
        for is_right in answers {
            let expected = if is_right { password() } else { other.clone() };
            assert_eq!(answer(&host, &expected).await, is_right);
        }
    };
    let connect = async {
        let id = address.to_string();
        let connect = || Client::_start(&id, viewer.clone(), None);
        connect().await.unwrap();
        let begun = Instant::now();
        connect().await.unwrap();
        assert!(begun.elapsed() >= BETWEEN_REFUSALS * 2);
        assert!(viewer.0.read().unwrap().refused_prs.is_empty());
        let error = connect().await.err().unwrap();
        assert_eq!(error.downcast_ref::<ViewerKeyingError>(), Some(&WRONG));
        // Now it is known, and no program causes another mistake.
        let begun = Instant::now();
        assert!(connect().await.is_err() && begun.elapsed() < Duration::from_millis(500));
    };
    timeout(Duration::from_secs(20), async { tokio::join!(answers, connect) }).await.unwrap();

    // A password that has not been right yet is wrong at once.
    let (viewer, id) = (Viewer::of(address), address.to_string());
    let begun = Instant::now();
    let (is_right, error) = tokio::join!(answer(&host, &other), Client::_start(&id, viewer.clone(), None));
    assert!(!is_right && error.is_err() && begun.elapsed() < BETWEEN_REFUSALS);
}

/// The password was changed, and then so many programs use a tunnel at once, in `windows` windows. How many mistakes that
/// makes at the host, which lets their address wait after five, and with it everybody behind the same router.
async fn mistakes_after_a_change(programs: usize, windows: usize, was_right_a_moment_ago: bool) -> usize {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = host.local_addr().unwrap();
    let id = address.to_string();
    let viewers: Vec<_> = (0..windows).map(|_| Viewer::of(address)).collect();
    let former = password();
    for viewer in &viewers {
        let (is_right, begun) = tokio::join!(answer(&host, &former), Client::_start(&id, viewer.clone(), None));
        assert!(is_right && begun.is_ok());
    }
    if !was_right_a_moment_ago {
        let lch = viewers[0].0.read().unwrap();
        lch.provers.as_ref().unwrap().answers.lock().unwrap().right = None;
    }
    let new = base64::encode([0x5c; 32], base64::Variant::Original);
    let mistakes = Arc::new(AtomicUsize::new(0));
    let changed = tokio::spawn({
        let (mistakes, new) = (mistakes.clone(), new.clone());
        async move {
            use hbb_common::cpace::{run_responder, send_refusal, HandshakeError};
            loop {
                let mut stream = host.accept().await.unwrap().0;
                let (mistakes, new) = (mistakes.clone(), new.clone());
                tokio::spawn(async move {
                    match run_responder(&mut stream, &new).await {
                        Err(HandshakeError::Confirmation) => {
                            mistakes.fetch_add(1, Ordering::Relaxed);
                            let _ = send_refusal(&mut stream, None).await;
                        }
                        Err(_) => {}
                        Ok(_) => sleep(Duration::from_secs(5)).await,
                    }
                });
            }
        }
    });
    let attempts = (0..programs).map(|program| Client::_start(&id, viewers[program % windows].clone(), None));
    let begun = Instant::now();
    for attempt in timeout(Duration::from_secs(9), hbb_common::futures::future::join_all(attempts)).await.unwrap() {
        assert_eq!(attempt.err().unwrap().downcast_ref::<ViewerKeyingError>(), Some(&WRONG));
    }
    assert!(begun.elapsed() >= BETWEEN_REFUSALS * 2);
    for viewer in &viewers {
        // Nobody proves it again.
        assert_eq!(viewer.0.read().unwrap().refused_prs, former);
        assert!(Client::_start(&id, viewer.clone(), None).await.is_err());
    }
    let made = mistakes.load(Ordering::Relaxed);
    let owner = &viewers[0];
    owner.0.write().unwrap().password_prs = new.into_bytes();
    assert!(Client::_start(&id, owner.clone(), None).await.is_ok());
    assert_eq!(mistakes.load(Ordering::Relaxed), made);
    changed.abort();
    made
}

#[tokio::test]
async fn programs_that_use_a_tunnel_at_once_do_not_lock_their_address_out_after_a_change() {
    let (tunnel, busy, windows, many) = tokio::join!(
        mistakes_after_a_change(2, 1, false),
        mistakes_after_a_change(2, 1, true),
        mistakes_after_a_change(2, 2, false),
        mistakes_after_a_change(12, 3, false),
    );
    println!("MISTAKES_AFTER_A_CHANGE tunnel={tunnel} busy={busy} windows={windows} many={many}");
    assert_eq!((tunnel, windows, many), (REFUSALS, REFUSALS, REFUSALS));
    assert!(busy <= REFUSALS + 1);
}

/// Two forged refusals, the right computer, and one more forged: that is not the third.
#[tokio::test]
async fn a_right_proof_clears_the_refusals_before_it() {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    // The session keeps it.
    let _provers = Provers::of(&target, "a");
    let proofs = AtomicUsize::new(0);
    let key = |stream| {
        let proofs = &proofs;
        // An attempt that is given up before its proof does not come here.
        async move {
            let is_right = [false, false, true, false, true][proofs.fetch_add(1, Ordering::Relaxed)];
            (stream, if is_right { Ok(None) } else { wrong() })
        }
    };
    for outage in 0..2 {
        let found = timeout(Duration::from_secs(8), find(&target, "a", None, &key)).await.unwrap();
        assert!(found.is_ok(), "outage {outage}");
    }
    assert_eq!(proofs.load(Ordering::Relaxed), 5);
}

#[test]
fn connections_that_end_without_a_word_now_and_then_are_no_refusal() {
    let silent = ViewerKeyingError::Handshake(HandshakeError::PeerConfirmationUnavailable);
    let start = Instant::now();
    let minute = Duration::from_secs(60);
    let believes = |minutes: &[u32], error| {
        let mut answers = Answers::default();
        minutes.iter().any(|at| answers.was_refused(error, start + minute * *at))
    };
    for bad_line in [&[0, 25, 50][..], &[0, 19, 38], &[0, 1, 21, 41], &[0, 10, 30, 40, 55]] {
        assert!(!believes(bad_line, silent) && !believes(bad_line, WRONG), "{bad_line:?}");
    }
    assert!(believes(&[0, 1, 2], silent) && believes(&[0, 25, 26, 27], WRONG));

    // Whoever comes after it was believed may try once more.
    let mut answers = Answers::default();
    let moments: Vec<_> = (0..4).map(|refusal| start + BETWEEN_REFUSALS * refusal).collect();
    let believed: Vec<_> = moments.iter().map(|at| answers.was_refused(WRONG, *at)).collect();
    assert_eq!(believed, [false, false, true, true]);
    assert_eq!(answers.believed_since(start), Some(WRONG));
    assert_eq!(answers.believed_since(moments[3] + BETWEEN_REFUSALS), None);
    answers.was_right(moments[3] + BETWEEN_REFUSALS);
    assert!(!answers.is_doubtful(moments[3] + BETWEEN_REFUSALS));
}

/// After one refusal only one proof is under way. If the network goes away again in the middle of it, the others do not
/// wait until it is given up.
#[tokio::test]
async fn a_proof_that_hangs_after_a_refusal_gives_its_turn_back() {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    let proofs = AtomicUsize::new(0);
    let key = |stream| {
        let proofs = &proofs;
        async move {
            let number = proofs.fetch_add(1, Ordering::Relaxed);
            if number == 1 {
                std::future::pending::<()>().await;
            }
            (stream, if number == 0 { wrong() } else { Ok(None) })
        }
    };
    let limit = BETWEEN_REFUSALS + KEY_LIMIT + Duration::from_millis(1500);
    let found = timeout(limit, find(&target, "a", None, key)).await;
    assert!(found.unwrap().is_ok());
}

/// On a train a connection succeeds, and then nothing more arrives on it. The handshake alone would wait for
/// 18 seconds.
#[tokio::test]
async fn a_computer_that_accepts_and_says_nothing_is_soon_left() {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = host.local_addr().unwrap();
    let search = tokio::spawn(Client::find_again(Viewer::of(address), Some(address)));
    let (mut patient, _) = host.accept().await.unwrap();
    let (mut other, _) = host.accept().await.unwrap();
    let accepted = Instant::now();
    let mut heard = Vec::new();
    timeout(KEY_LIMIT * 2, other.read_to_end(&mut heard)).await.unwrap().unwrap();
    assert!(!heard.is_empty() && accepted.elapsed() >= KEY_LIMIT, "it had its time");
    // One waits on. The host may be there and flooded by strangers.
    heard.clear();
    let rest = timeout(Duration::from_millis(100), patient.read_to_end(&mut heard)).await;
    assert!(rest.is_err() && !heard.is_empty() && !search.is_finished());
    search.abort();
}

/// The network comes back for a moment and goes again, so nobody answers those that have connected. Two of
/// them begin in each second. If they took the places of new ones, the last would begin after 13 seconds.
#[tokio::test]
async fn attempts_that_hang_do_not_keep_others_back() {
    let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = host.local_addr().unwrap().to_string();
    let proofs = AtomicUsize::new(0);
    let key = |stream| {
        let number = proofs.fetch_add(1, Ordering::Relaxed);
        async move {
            if number < 14 {
                std::future::pending::<()>().await;
            }
            (stream, Ok(None))
        }
    };
    let found = timeout(Duration::from_secs(11), find(&target, "a", None, key)).await;
    assert!(found.unwrap().is_ok());
}

#[test]
#[ignore = "a measurement of a quarter of an hour"]
fn how_long_it_takes() {
    for delay in [10, 50, 150, 300] {
        for seconds in [5, 18, 36, 60] {
            measure(ConnType::DEFAULT_CONN, seconds, delay, 20);
        }
    }
    measure(ConnType::DEFAULT_CONN, 300, 50, 20);
    measure(ConnType::TERMINAL, 60, 50, 20);
}

/// The host waits almost five minutes, and gets everything that was typed meanwhile.
#[test]
#[ignore = "takes five minutes"]
fn a_terminal_goes_on_after_a_very_long_outage() {
    measure(ConnType::TERMINAL, 280, 50, 20);
}
