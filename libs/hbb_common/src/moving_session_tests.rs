use super::*;
use std::collections::HashSet;

fn secret() -> Secret {
    Secret::of(&[1; 32], &[2; 32])
}

/// The connection with this number, whose keys are its own.
fn channel(generation: u32) -> Channel {
    Channel::of(&[generation as u8; 32], &[!generation as u8; 32])
}

/// What a viewer that knows `secret` sends on that connection.
fn ask(secret: &Secret, generation: u32, kind: u8, received: u64) -> Ask {
    let proof = secret.proof(Role::Viewer, channel(generation), generation, kind, received);
    Ask { id: secret.id(), generation, kind, received, proof }
}

fn agreed(generation: u32, received: u64) -> Frame {
    let proof = secret().proof(Role::Host, channel(generation), generation, 1, received);
    Frame::Agreed(received, proof)
}

fn half(role: Role) -> Half {
    let mut half = Half::new(role, secret());
    half.settle(1);
    half
}

/// What the two programs send, and how many connections the viewer opens for that, one beside the
/// other. Letters are kept, and digits are pictures.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Script {
    from_viewer: &'static [u8],
    from_host: &'static [u8],
    connections: usize,
}

/// A TCP connection delivers in order what was sent into it, until it is cut. What is on its way then
/// is lost, and the two sides notice that at different times or not at all.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Connection {
    to_host: VecDeque<Frame>,
    to_viewer: VecDeque<Frame>,
    is_cut: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct World {
    script: Script,
    viewer: Half,
    host: Half,
    connections: Vec<Connection>,
    /// How many messages each program has sent, and what the other one got.
    viewer_sent: usize,
    host_sent: usize,
    at_host: Vec<u8>,
    at_viewer: Vec<u8>,
    asks: Vec<Ask>,
}

impl World {
    fn new(script: Script) -> Self {
        Self {
            script,
            viewer: half(Role::Viewer),
            host: half(Role::Host),
            connections: vec![Connection::default()],
            viewer_sent: 0,
            host_sent: 0,
            at_host: Vec::new(),
            at_viewer: Vec::new(),
            asks: Vec::new(),
        }
    }

    fn half(&mut self, role: Role) -> &mut Half {
        match role {
            Role::Viewer => &mut self.viewer,
            Role::Host => &mut self.host,
        }
    }

    fn put(&mut self, role: Role, generation: u32, frame: Frame) {
        let connection = &mut self.connections[generation as usize];
        // Every frame takes the way over its bytes.
        let frame = Frame::parse(frame.to_bytes()).unwrap();
        if !connection.is_cut {
            match role {
                Role::Viewer => connection.to_host.push_back(frame),
                Role::Host => connection.to_viewer.push_back(frame),
            }
        }
    }

    /// The program sends its next message. A picture finds the connection `ready` or busy.
    fn send(&mut self, role: Role, ready: bool) -> bool {
        let (letters, sent) = match role {
            Role::Viewer => (self.script.from_viewer, &mut self.viewer_sent),
            Role::Host => (self.script.from_host, &mut self.host_sent),
        };
        let Some(letter) = letters.get(*sent).copied() else {
            return false;
        };
        *sent += 1;
        let message = Bytes::copy_from_slice(&[letter]);
        let half = self.half(role);
        if letter.is_ascii_alphabetic() {
            half.send(message);
        } else if half.send_fleeting(ready) {
            let link = half.link().unwrap();
            self.put(role, link, Frame::Message(message));
        }
        true
    }

    fn give(&mut self, role: Role) -> bool {
        let half = self.half(role);
        let (link, frame) = (half.link(), half.next_frame());
        self.put_some(role, link, frame)
    }

    fn report(&mut self, role: Role) -> bool {
        let half = self.half(role);
        let (link, frame) = (half.link(), half.report());
        self.put_some(role, link, frame)
    }

    fn put_some(&mut self, role: Role, link: Option<u32>, frame: Option<Frame>) -> bool {
        frame.map_or(false, |frame| {
            self.put(role, link.unwrap(), frame);
            true
        })
    }

    /// One frame arrives at `role`, on a connection that is alive for it or not.
    fn arrive(&mut self, role: Role, generation: u32) -> bool {
        let connection = &mut self.connections[generation as usize];
        let frame = match role {
            Role::Host => connection.to_host.pop_front(),
            Role::Viewer => connection.to_viewer.pop_front(),
        };
        let Some(frame) = frame else {
            return false;
        };
        if let (Role::Host, Frame::Ask(ask)) = (role, &frame) {
            let answer = self.host.agree(ask, channel(generation)).unwrap_or(Frame::Refused);
            self.put(Role::Host, generation, answer);
            return true;
        }
        let before = self.half(role).clone();
        let asked = before.asked.map(|(asked, _)| asked);
        let listens = [before.link, asked].contains(&Some(generation));
        let message = self.half(role).receive(generation, frame).unwrap();
        if !listens {
            assert!(message.is_none() && *self.half(role) == before, "it is dead");
        }
        if let Some(message) = message {
            match role {
                Role::Host => self.at_host.push(message[0]),
                Role::Viewer => self.at_viewer.push(message[0]),
            }
        }
        true
    }

    fn ask(&mut self) {
        let generation = self.connections.len() as u32;
        let ask = self.viewer.ask(channel(generation)).unwrap();
        assert_eq!(ask.generation, generation);
        self.connections.push(Connection::default());
        self.put(Role::Viewer, ask.generation, Frame::Ask(ask.clone()));
        self.asks.push(ask);
    }

    fn cut(&mut self, generation: usize) {
        let connection = &mut self.connections[generation];
        connection.is_cut = true;
        connection.to_host.clear();
        connection.to_viewer.clear();
    }

    /// Everything that can happen next.
    fn next(&self) -> Vec<Self> {
        let mut next = Vec::new();
        let mut step = |act: &dyn Fn(&mut Self) -> bool| {
            let mut world = self.clone();
            if act(&mut world) {
                next.push(world);
            }
        };
        for role in [Role::Viewer, Role::Host] {
            step(&|world| world.send(role, true));
            step(&|world| world.send(role, false));
            step(&|world| world.give(role));
            step(&|world| world.report(role));
            for generation in 0..self.connections.len() as u32 {
                step(&|world| world.arrive(role, generation));
                step(&|world| {
                    let half = world.half(role);
                    let before = half.clone();
                    half.lost(generation);
                    *half != before
                });
            }
        }
        for generation in 0..self.connections.len() {
            step(&|world| {
                let was_cut = world.connections[generation].is_cut;
                world.cut(generation);
                !was_cut
            });
        }
        if self.connections.len() < self.script.connections {
            step(&|world| {
                world.ask();
                true
            });
        }
        next
    }

    fn check(&self) {
        for (sent, got) in [
            (&self.script.from_viewer[..self.viewer_sent], &self.at_host),
            (&self.script.from_host[..self.host_sent], &self.at_viewer),
        ] {
            assert!(arrived(sent, got).is_some(), "{sent:?} {got:?}");
        }
        // The two sides never listen to two different connections.
        if let (Some(viewer), Some(host)) = (self.viewer.link, self.host.link) {
            assert_eq!(viewer, host);
        }
        assert!(!self.viewer.is_over, "the host still has the session");
        // An ask that comes again, there or on another connection, changes nothing.
        for ask in &self.asks {
            for elsewhere in 0..=self.connections.len() as u32 {
                if elsewhere != ask.generation || ask.generation <= self.host.newest {
                    let mut host = self.host.clone();
                    assert_eq!(host.agree(ask, channel(elsewhere)), Err(Broken));
                    assert!(host == self.host);
                }
            }
        }
    }

    /// Whatever has happened, one connection that works brings everything to its place.
    fn heal(mut self) {
        for generation in 0..self.connections.len() {
            self.cut(generation);
        }
        self.ask();
        let newest = self.viewer.newest;
        let roles = [Role::Viewer, Role::Host];
        while roles.iter().any(|&role| {
            self.arrive(role, newest) || self.give(role) || self.report(role)
        }) {}
        self.check();
        assert_eq!((self.viewer.link, self.host.link), (Some(newest), Some(newest)));
        let missing = [
            arrived(&self.script.from_viewer[..self.viewer_sent], &self.at_host),
            arrived(&self.script.from_host[..self.host_sent], &self.at_viewer),
        ];
        assert_eq!(missing, [Some(0), Some(0)]);
        for half in [&self.viewer, &self.host] {
            assert_eq!((half.outbox.kept.len(), half.kept_bytes()), (0, 0));
        }
    }
}

/// How many letters are still missing, or `None` if something came twice, in another order, or after
/// a letter that is missing. Pictures may be missing.
fn arrived(sent: &[u8], got: &[u8]) -> Option<usize> {
    let mut got = got.iter().peekable();
    let mut missing = 0;
    for letter in sent {
        if got.peek() == Some(&letter) {
            if missing > 0 {
                return None;
            }
            got.next();
        } else if letter.is_ascii_alphabetic() {
            missing += 1;
        }
    }
    got.peek().is_none().then_some(missing)
}

/// Plays everything that can happen, in every order, and heals each state on the way.
fn play(from_viewer: &'static str, from_host: &'static str, connections: usize) {
    let started = std::time::Instant::now();
    let mut seen = HashSet::new();
    let mut open = vec![World::new(Script {
        from_viewer: from_viewer.as_bytes(),
        from_host: from_host.as_bytes(),
        connections,
    })];
    let mut busy_at_once = 0;
    while let Some(world) = open.pop() {
        if seen.contains(&world) {
            continue;
        }
        world.check();
        let is_busy = |connection: &&Connection| {
            !connection.to_host.is_empty() || !connection.to_viewer.is_empty()
        };
        busy_at_once = busy_at_once.max(world.connections.iter().filter(is_busy).count());
        world.clone().heal();
        open.extend(world.next());
        seen.insert(world);
    }
    println!(
        "MOVING_SESSION viewer={from_viewer} host={from_host} states={} busy_at_once={busy_at_once} seconds={:.1}",
        seen.len(),
        started.elapsed().as_secs_f32()
    );
    assert_eq!(busy_at_once, connections);
}

#[test]
fn every_order_of_loss_delay_repetition_and_takeover_delivers_everything_once() {
    play("a", "1b", 2);
    play("1a2", "", 2);
    play("", "a1b", 2);
    play("", "12a", 2);
    play("a", "", 3);
    play("", "1", 3);
}

#[test]
#[ignore = "takes minutes"]
fn more_messages_over_more_connections() {
    play("a", "1b", 3);
    play("a1b", "c2", 2);
}

/// CVE-2016-0777: there the peer named an offset, and got memory that it was never meant to have.
#[test]
fn a_peer_gets_whole_messages_that_it_was_given_or_nothing() {
    let mut host = half(Role::Host);
    for letter in b'a'..=b'g' {
        host.send(Bytes::copy_from_slice(&[letter; 9]));
    }
    // Seven are kept, five were given, and two of them are confirmed.
    for _ in 0..5 {
        host.next_frame().unwrap();
    }
    assert_eq!(host.receive(0, Frame::Received(2)), Ok(None));

    for received in (0..10).chain([u64::MAX - 1, u64::MAX]) {
        let mut asked = host.clone();
        let mut confirmed = host.clone();
        let answers = (
            asked.agree(&ask(&secret(), 1, 1, received), channel(1)),
            confirmed.receive(0, Frame::Received(received)),
        );
        if !(2..=5).contains(&received) {
            assert_eq!(answers, (Err(Broken), Err(Broken)), "{received}");
            assert!(asked == host && confirmed == host, "nothing has changed");
            continue;
        }
        assert_eq!(answers, (Ok(agreed(1, 0)), Ok(None)), "{received}");
        let rest: Vec<_> = std::iter::from_fn(|| asked.next_frame()).collect();
        let expected = (b'a'..=b'g').skip(received as usize);
        let expected: Vec<_> = expected
            .map(|letter| Frame::Message(Bytes::copy_from_slice(&[letter; 9])))
            .collect();
        assert_eq!(rest, expected, "{received}");
    }
}

#[test]
fn only_the_same_session_of_the_same_kind_goes_on_and_only_forward() {
    let mut host = half(Role::Host);
    let right = ask(&secret(), 3, 1, 0);
    // The two directions belong to the secret, so the roles cannot be exchanged.
    let other = Secret::of(&[2; 32], &[1; 32]);
    assert_ne!(other.id(), secret().id());
    let of_the_host = secret().proof(Role::Host, channel(3), 3, 1, 0);
    for wrong in [
        ask(&other, 3, 1, 0),
        Ask { kind: 2, ..right.clone() },
        Ask { generation: 4, ..right.clone() },
        Ask { received: 1, ..right.clone() },
        Ask { proof: of_the_host, ..right.clone() },
        ask(&secret(), 3, 2, 0),
        ask(&secret(), 0, 1, 0),
    ] {
        assert_eq!(host.agree(&wrong, channel(3)), Err(Broken), "{wrong:?}");
    }
    assert_eq!(host.agree(&right, channel(4)), Err(Broken), "another connection");
    assert_eq!(half(Role::Viewer).agree(&right, channel(3)), Err(Broken));
    let mut before_login = Half::new(Role::Host, secret());
    assert_eq!(before_login.agree(&right, channel(3)), Err(Broken));
    assert_eq!(host.link(), Some(0));

    assert_eq!(host.agree(&right, channel(3)), Ok(agreed(3, 0)));
    for generation in 0..=3 {
        let old = ask(&secret(), generation, 1, 0);
        assert_eq!(host.agree(&old, channel(generation)), Err(Broken));
    }
    assert_eq!(host.link(), Some(3));

    assert_eq!(half(Role::Host).ask(channel(1)), None);
    assert_eq!(Half::new(Role::Viewer, secret()).ask(channel(1)), None, "no login yet");
}

#[test]
fn the_viewer_believes_only_the_host_of_the_session_and_only_its_newest_question() {
    let mut viewer = half(Role::Viewer);
    viewer.send(Bytes::from_static(b"typed"));
    for generation in 1..=2 {
        let expected = ask(&secret(), generation, 1, 0);
        assert_eq!(viewer.ask(channel(generation)), Some(expected));
        assert_eq!(viewer.next_frame(), None, "nothing leaves before the answer");
    }
    for late in [agreed(1, 0), Frame::Refused] {
        assert_eq!(viewer.receive(1, late), Ok(None));
    }
    assert_eq!((viewer.link(), viewer.is_over()), (None, false));

    // Another computer with the same password, and the host itself with a wrong count.
    let Frame::Agreed(_, of_another_connection) = agreed(1, 0) else {
        unreachable!();
    };
    for wrong in [Frame::Agreed(0, [0; 32]), Frame::Agreed(0, of_another_connection), agreed(2, 1)] {
        let mut asked = viewer.clone();
        assert_eq!(asked.receive(2, wrong), Err(Broken));
        assert!(asked == viewer && asked.next_frame().is_none());
    }
    let mut refused = viewer.clone();
    assert_eq!(refused.receive(2, Frame::Refused), Ok(None));
    assert!(refused.is_over() && refused.ask(channel(3)).is_none());

    assert_eq!(viewer.receive(2, agreed(2, 0)), Ok(None));
    assert_eq!(viewer.next_frame(), Some(Frame::Message(Bytes::from_static(b"typed"))));
}

/// Those belong to the beginning of a connection.
#[test]
fn a_running_connection_takes_no_answer_and_no_question() {
    for role in [Role::Viewer, Role::Host] {
        let ask = Frame::Ask(ask(&secret(), 1, 1, 0));
        for frame in [ask, agreed(0, 0), Frame::Refused, Frame::Skip(0)] {
            assert_eq!(half(role).receive(0, frame.clone()), Err(Broken), "{frame:?}");
        }
        let mut full = half(role);
        assert_eq!(full.receive(0, Frame::Skip(u64::MAX)), Ok(None));
        assert_eq!(full.receive(0, Frame::Skip(1)), Err(Broken));
        assert_eq!(full.receive(0, Frame::Message(Bytes::new())), Err(Broken));
    }
}

#[test]
fn every_form_of_a_frame_has_one_length() {
    let frames = [
        Frame::Message(Bytes::new()),
        Frame::Message(Bytes::from_static(b"\x03text")),
        Frame::Skip(u64::MAX),
        Frame::Received(5),
        agreed(6, 7),
        Frame::Ask(ask(&secret(), 7, 3, 1 << 40)),
        Frame::Refused,
    ];
    for frame in &frames {
        assert_eq!(Frame::parse(frame.to_bytes()).as_ref(), Ok(frame));
    }
    for form in SKIP..=u8::MAX {
        for length in 0..80 {
            let mut bytes = vec![form];
            bytes.resize(1 + length, 0);
            let right = match form {
                SKIP | RECEIVED => Some(8),
                AGREED => Some(40),
                ASK => Some(61),
                REFUSED => Some(0),
                _ => None,
            };
            let frame = Frame::parse(bytes.into());
            assert_eq!(frame.is_ok(), right == Some(length), "{form} {length}");
        }
    }
    assert_eq!(Frame::parse(Bytes::new()), Err(Broken));
}
