use super::*;
use hbb_common::bail;
use std::{
    cell::RefCell,
    collections::VecDeque,
    os::unix::net::UnixStream,
    sync::{mpsc, Arc},
    time::SystemTime,
};
use x11rb_listener::{
    protocol::xproto::{Screen, Setup},
    rust_connection::DefaultStream,
    x11_utils::Serialize,
};

const A: u8 = 0;
const B: u8 = 1;

fn id(session: u8) -> SessionID {
    SessionID::from_u128(session as u128 + 1)
}

fn key_event(key: Key, is_press: bool) -> Event {
    Event {
        time: SystemTime::UNIX_EPOCH,
        unicode: None,
        event_type: if is_press {
            EventType::KeyPress(key)
        } else {
            EventType::KeyRelease(key)
        },
        platform_code: 0,
        position_code: 0,
        usb_hid: 0,
    }
}

fn parts(event: &Event) -> (Key, bool) {
    match event.event_type {
        EventType::KeyPress(key) => (key, true),
        EventType::KeyRelease(key) => (key, false),
        _ => unreachable!(),
    }
}

/// What people and windows do, in the order in which it happens.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Enter(u8),
    Leave(u8),
    /// The session ends, and its window says that it left.
    Close(u8),
    /// The session ends without another word.
    Vanish(u8),
    Down(Key),
    Up(Key),
    /// A button or finger goes down somewhere, at this time.
    Press(u32),
    /// The picture reports a pointer event of this time.
    Pointer(u8, u32),
    /// The same for a movement with a button or finger down, which may be outside.
    Drag(u8, u32),
    /// The focus goes to the window of a session or to another program.
    Focus(Option<u8>),
}
use Step::*;

/// One run of a script. `choices` says at each point where another thread could act whether the
/// next step of the script happens there.
struct World<'a> {
    route: &'a Route,
    script: Vec<Step>,
    next: usize,
    choices: Vec<bool>,
    depth: usize,
    now: Instant,
    refusals: usize,
    grabbed: bool,
    /// `None` as long as the focus follows the pointer.
    focus: Option<Option<u8>>,
    /// The number of steps before the thread last asked for the focus.
    asked: usize,
    alive: [bool; 2],
    /// Typed while grabbed and not read yet, with the step that typed it.
    typed: VecDeque<(Input, usize)>,
    /// The step that typed the key that the thread read last.
    read: usize,
    /// Session, key, press, and for a press the step that typed the key.
    sent: Vec<(u8, Key, bool, usize)>,
}

impl World<'_> {
    fn act(&mut self) {
        let step = self.script[self.next];
        match step {
            Enter(session) => self.route.enter(id(session)),
            Leave(session) => self.route.leave(id(session)),
            Close(session) => {
                self.alive[session as usize] = false;
                self.route.leave(id(session));
            }
            Vanish(session) => self.alive[session as usize] = false,
            Down(key) | Up(key) => {
                // Otherwise the local desktop gets the key.
                if self.grabbed {
                    let event = key_event(key, matches!(step, Down(_)));
                    self.typed.push_back((Input::Key(event), self.next));
                }
            }
            Press(time) => self.typed.push_back((Input::Press(time), self.next)),
            Pointer(session, time) => self.route.pointer(id(session), time, false),
            Drag(session, time) => self.route.pointer(id(session), time, true),
            Focus(window) => {
                self.focus = Some(window);
                self.typed.push_back((Input::Focus, self.next));
            }
        }
        self.next += 1;
    }

    /// Whether the session with the pointer has the focus as well.
    fn is_focused(&self) -> bool {
        let owner = self.route.wanted().0;
        self.focus
            .map_or(true, |window| window.map(id) == owner && owner.is_some())
    }

    /// A point where the thread can be overtaken.
    fn race(&mut self) {
        while self.next < self.script.len() {
            if self.depth == self.choices.len() {
                self.choices.push(false);
            }
            let act = self.choices[self.depth];
            self.depth += 1;
            if !act {
                return;
            }
            self.act();
        }
    }
}

type Shared<'a> = RefCell<World<'a>>;

impl Keyboard for &Shared<'_> {
    fn grab(&mut self) -> ResultType<bool> {
        let mut world = self.borrow_mut();
        world.race();
        assert!(!world.grabbed);
        if world.refusals > 0 {
            world.refusals -= 1;
            return Ok(false);
        }
        world.grabbed = true;
        // Reports from before the last look at the focus are no news.
        let asked = world.asked;
        world
            .typed
            .retain(|(input, step)| !matches!(input, Input::Focus) || *step >= asked);
        Ok(true)
    }

    fn ungrab(&mut self) -> ResultType<()> {
        let mut world = self.borrow_mut();
        world.race();
        assert!(world.grabbed);
        world.grabbed = false;
        world
            .typed
            .retain(|(input, _)| matches!(input, Input::Press(_)));
        Ok(())
    }

    fn begin_visit(&mut self) {}

    fn has_focus(&mut self) -> ResultType<bool> {
        let mut world = self.borrow_mut();
        world.race();
        world.asked = world.next;
        Ok(world.is_focused())
    }

    fn next(&mut self) -> ResultType<Option<Input>> {
        let mut world = self.borrow_mut();
        world.race();
        let Some((input, step)) = world.typed.pop_front() else {
            return Ok(None);
        };
        world.read = step;
        Ok(Some(input))
    }

    fn wait(&mut self, timeout: Option<Duration>) -> ResultType<()> {
        let mut world = self.borrow_mut();
        world.race();
        loop {
            if world.route.take_change()? || !world.typed.is_empty() {
                return Ok(());
            }
            if let Some(timeout) = timeout {
                world.now += timeout;
                // Without the focus the thread looks again and again, but does nothing else.
                if timeout != FOCUS_RETRY {
                    return Ok(());
                }
            }
            // The thread sleeps. It must have done everything that was asked of it.
            let wants = world.route.wanted().0.is_some() && world.is_focused();
            assert_eq!(world.grabbed, wants, "{:?}", world.script);
            if world.next == world.script.len() {
                bail!("nothing is left to do");
            }
            world.act();
        }
    }

    fn now(&self) -> Instant {
        self.borrow().now
    }
}

impl Sessions for &Shared<'_> {
    type Session = u8;
    type Message = (Key, bool, usize);

    fn find(&self, session: SessionID) -> Option<u8> {
        [A, B]
            .into_iter()
            .find(|other| id(*other) == session)
            .filter(|other| self.borrow().alive[*other as usize])
    }

    fn intercept(&self, _: SessionID, _: Key, _: bool) -> bool {
        false
    }

    fn encode(&self, _: &u8, event: &Event) -> ResultType<Vec<Self::Message>> {
        let mut world = self.borrow_mut();
        world.race();
        let (key, is_press) = parts(event);
        Ok(vec![(key, is_press, world.read)])
    }

    fn send(&self, session: &u8, (key, is_press, step): Self::Message) {
        let mut world = self.borrow_mut();
        // The window can have left while the key was encoded. Only releases may follow it.
        if is_press {
            let owner = world.route.wanted().0;
            assert_eq!(owner, Some(id(*session)), "{key:?} in {:?}", world.script);
        }
        world.sent.push((*session, key, is_press, step));
    }
}

/// The owner after each step, as the user sees it. The first entry is the start.
fn owners(script: &[Step]) -> Vec<Option<u8>> {
    let mut alive = [true; 2];
    let mut owner = None;
    let mut owners = vec![owner];
    for step in script {
        match *step {
            Enter(session) | Pointer(session, _) if alive[session as usize] => {
                owner = Some(session)
            }
            Leave(session) if owner == Some(session) => owner = None,
            Close(session) => {
                alive[session as usize] = false;
                if owner == Some(session) {
                    owner = None;
                }
            }
            Vanish(session) => alive[session as usize] = false,
            _ => {}
        }
        owners.push(owner);
    }
    owners
}

/// Where the focus is before each step.
fn focuses(script: &[Step]) -> Vec<Option<Option<u8>>> {
    let mut focus = None;
    let mut focuses = Vec::new();
    for step in script {
        focuses.push(focus);
        if let Focus(window) = step {
            focus = Some(*window);
        }
    }
    focuses
}

fn check(world: &World) {
    let owners = owners(&world.script);
    let focuses = focuses(&world.script);
    let mut down: Vec<(u8, Key)> = Vec::new();
    for (session, key, is_press, step) in &world.sent {
        let entry = (*session, *key);
        let position = down.iter().position(|other| *other == entry);
        if *is_press {
            down.push(entry);
            // Whoever gets the key has the keyboard when it is typed or later, so nobody gets
            // one that was typed after the pointer left for good.
            assert!(
                owners[*step..].contains(&Some(*session)),
                "{session} got {key:?} of step {step} in {:?}: {:?}",
                world.script,
                world.sent
            );
            // What was typed into another window stays there, even if the focus comes back.
            assert!(
                focuses[*step].map_or(true, |window| window == Some(*session)),
                "{session} got {key:?} of another window in {:?}: {:?}",
                world.script,
                world.sent
            );
        } else {
            down.remove(position.unwrap_or_else(|| {
                panic!("stray release in {:?}: {:?}", world.script, world.sent)
            }));
        }
    }
    // Only the session that still has the keyboard may have a key down.
    let owner = world.route.wanted().0;
    for (session, key) in &down {
        assert_eq!(
            Some(id(*session)),
            owner,
            "{key:?} stays down in {:?}: {:?}",
            world.script,
            world.sent
        );
    }
}

/// Runs a script with every order of its steps and the steps of the thread. `end` is who must have
/// the keyboard afterwards, if that is certain.
fn explore(script: &[Step], refusals: usize, end: Option<Option<u8>>) -> usize {
    let mut choices = Vec::new();
    let mut runs = 0;
    loop {
        let route = Route::new().unwrap();
        route.select(true);
        let world = RefCell::new(World {
            route: &route,
            script: script.to_vec(),
            next: 0,
            choices,
            depth: 0,
            now: Instant::now(),
            refusals,
            grabbed: false,
            focus: None,
            asked: 0,
            alive: [true; 2],
            typed: VecDeque::new(),
            read: 0,
            sent: Vec::new(),
        });
        let mut grabber = Grabber::new(&route, &world, &world);
        while grabber.turn().is_ok() {}
        check(&world.borrow());

        // The keyboard still works for whoever has it now.
        let owner = route.wanted().0;
        if let Some(end) = end {
            assert_eq!(owner, end.map(id), "{script:?}: {:?}", world.borrow().sent);
        }
        let is_focused = world.borrow().is_focused();
        let expected = match owner
            .filter(|id| is_focused && Sessions::find(&&world, *id).is_some())
        {
            Some(owner) => vec![(owner, true), (owner, false)],
            None => Vec::new(),
        };
        choices = world.borrow().choices.clone();
        world
            .borrow_mut()
            .script
            .extend([Down(Key::F9), Up(Key::F9)]);
        while grabber.turn().is_ok() {}
        let world = world.borrow();
        check(&world);
        let got: Vec<_> = world
            .sent
            .iter()
            .filter(|(_, key, _, _)| *key == Key::F9)
            .map(|(session, _, is_press, _)| (id(*session), *is_press))
            .collect();
        assert_eq!(got, expected, "{:?}: {:?}", world.script, world.sent);
        // A session that vanished loses the keyboard with the next key.
        assert_eq!(world.grabbed, !expected.is_empty(), "{:?}", world.script);

        runs += 1;
        // The next path: the last step that did not happen at its point happens there.
        loop {
            match choices.pop() {
                Some(true) => {}
                Some(false) => {
                    choices.push(true);
                    break;
                }
                None => {
                    println!("{script:?}: {runs} orders");
                    return runs;
                }
            }
        }
    }
}

const SCRIPTS: &[&[Step]] = &[
    // The windows hand the pointer over in order, while a key is down.
    &[Enter(A), Down(Key::KeyX), Leave(A), Enter(B), Up(Key::KeyX), Leave(B)],
    // The new window is faster than the old one.
    &[Enter(A), Down(Key::ControlLeft), Enter(B), Leave(A), Down(Key::KeyY), Leave(B)],
    // The pointer crosses an edge back and forth.
    &[Enter(A), Leave(A), Enter(A), Down(Key::KeyX), Leave(A), Down(Key::KeyY)],
    &[Enter(A), Enter(B), Enter(A), Leave(B), Down(Key::KeyX), Up(Key::KeyX)],
    // A session ends while it has the keyboard.
    &[Enter(A), Down(Key::KeyX), Close(A), Up(Key::KeyX), Enter(B), Down(Key::KeyY)],
    &[Enter(A), Down(Key::KeyX), Vanish(A), Down(Key::KeyY), Leave(A)],
    &[Enter(A), Down(Key::KeyX), Vanish(A)],
    &[Vanish(A), Enter(A), Down(Key::KeyX), Leave(A)],
];

#[test]
fn a_key_never_reaches_a_session_that_was_left() {
    for script in SCRIPTS {
        assert!(explore(script, 0, None) > 1);
    }
}

#[test]
fn a_refused_grab_is_tried_again() {
    explore(&[Enter(A), Down(Key::KeyX), Up(Key::KeyX)], 3, Some(Some(A)));
    explore(&[Enter(A), Leave(A), Enter(B), Down(Key::KeyX)], 1, Some(Some(B)));
}

#[test]
fn a_short_visit_ends_at_once_but_a_loop_is_slowed_down() {
    let route = Route::new().unwrap();
    route.select(true);
    let world = RefCell::new(World {
        route: &route,
        script: [Enter(A), Leave(A)].repeat(20),
        next: 0,
        choices: Vec::new(),
        depth: 0,
        now: Instant::now(),
        refusals: 0,
        grabbed: false,
        focus: None,
        asked: 0,
        alive: [true; 2],
        typed: VecDeque::new(),
        read: 0,
        sent: Vec::new(),
    });
    let start = world.borrow().now;
    let mut grabber = Grabber::new(&route, &world, &world);
    let mut released = Vec::new();
    loop {
        // The last release happens in the turn that finds nothing left to do.
        let is_over = grabber.turn().is_err();
        if let Some(at) = grabber.released_at.filter(|at| released.last() != Some(at)) {
            released.push(at);
        }
        if is_over {
            break;
        }
    }
    assert_eq!(released[0], start);
    assert_eq!(released.len(), 20);
    assert!(released[19] >= start + LOOP_BRAKE * 9);
}

#[test]
fn a_press_outside_the_picture_ends_the_visit() {
    let x = Key::KeyX;
    let end = u32::MAX;
    let cases: [(&[Step], Option<u8>); 11] = [
        // A finger touches the picture and types.
        (&[Press(10), Pointer(A, 10), Down(x), Up(x)], Some(A)),
        // Then it touches something else, or the other picture.
        (&[Press(10), Pointer(A, 10), Press(20), Down(x)], None),
        (&[Press(10), Pointer(A, 10), Press(20), Pointer(B, 20), Down(x)], Some(B)),
        // It touches the picture again.
        (&[Press(10), Pointer(A, 10), Down(x), Press(20), Pointer(A, 20)], Some(A)),
        // The window is slow: it reports a touch when the finger is somewhere else already.
        (&[Press(10), Press(20), Pointer(A, 10), Down(x)], None),
        // A mouse clicks elsewhere, enters the picture and clicks there.
        (&[Press(10), Pointer(A, 12), Enter(A), Press(20), Pointer(A, 20)], Some(A)),
        // It leaves without a report, as after a grab of the window manager, and clicks elsewhere.
        (&[Pointer(A, 5), Enter(A), Down(x), Press(20)], None),
        // A drag ends outside the picture.
        (&[Press(10), Pointer(A, 10), Drag(A, 12), Leave(A), Drag(A, 14), Down(x)], None),
        // The right button goes down while the left one is held: Flutter calls that a movement. If
        // even that comes too late, the next movement without a button enters again.
        (&[Press(10), Pointer(A, 10), Press(20), Drag(A, 20), Pointer(A, 22), Down(x)], Some(A)),
        // The clock of the X11 server starts again at zero.
        (&[Press(end), Pointer(A, end), Press(5), Pointer(A, 5)], Some(A)),
        (&[Press(end), Pointer(A, end), Press(5), Pointer(A, 3)], None),
    ];
    for (script, end) in cases {
        assert!(explore(script, 0, Some(end)) > 1);
    }
}

#[test]
fn an_unselected_input_source_takes_nothing() {
    let route = Route::new().unwrap();
    route.enter(id(A));
    assert_eq!(route.wanted(), (None, 0));
    route.select(true);
    route.enter(id(A));
    route.select(false);
    assert_eq!(route.wanted(), (None, 2));
    route.enter(id(A));
    assert_eq!(route.wanted(), (None, 2));
}

#[test]
fn a_left_alt_key_is_pressed_once_more_and_released() {
    let events: Vec<_> = key_release_events(Key::Alt, key_event(Key::Alt, true))
        .iter()
        .map(parts)
        .collect();
    assert_eq!(events, [(Key::Alt, false), (Key::Alt, true), (Key::Alt, false)]);
    assert_eq!(key_release_events(Key::KeyX, key_event(Key::KeyX, true)).len(), 1);
}

const QUERY_EXTENSION: u8 = 98;
const XINPUT: u8 = 131;
/// The pointer rests in the picture of A while other windows get the focus.
#[test]
fn a_key_for_another_window_never_reaches_the_session() {
    use Key::{ControlLeft, KeyX, KeyY};
    let scripts: [&[Step]; 6] = [
        // An editor opens beside the pointer.
        &[Enter(A), Down(KeyX), Focus(None), Down(KeyY), Up(KeyX)],
        // It closes again.
        &[Enter(A), Focus(None), Down(KeyY), Focus(Some(A)), Down(KeyX), Up(KeyX)],
        // The pointer crosses a window that is not in use, and the user clicks into it later.
        &[Focus(None), Enter(A), Down(KeyY), Focus(Some(A)), Down(KeyX)],
        // The other session has the focus, and the pointer is only passing here.
        &[Focus(Some(B)), Enter(A), Down(KeyX), Leave(A), Enter(B), Down(KeyY)],
        // A modifier is down when the focus goes.
        &[Enter(A), Down(ControlLeft), Focus(Some(B)), Down(KeyX), Focus(Some(A)), Down(KeyY)],
        // A finger touches the picture, then a dialog opens.
        &[Press(10), Pointer(A, 10), Down(KeyX), Focus(None), Down(KeyY)],
    ];
    for script in scripts {
        assert!(explore(script, 0, None) > 1);
    }
}

const CHANGE_WINDOW_ATTRIBUTES: u8 = 2;
const QUERY_TREE: u8 = 15;
const INTERN_ATOM: u8 = 16;
const GET_PROPERTY: u8 = 20;
const QUERY_POINTER: u8 = 38;
const GRAB: u8 = 31;
const UNGRAB: u8 = 32;
const GET_INPUT_FOCUS: u8 = 43;
const ROOT: u32 = 0x123;

/// The window of the session inside its frame, an editor and the desktop with its icons.
const FRAME: u32 = 0x500;
const WINDOW: u32 = 0x501;
const EDITOR: u32 = 0x600;
const DESKTOP: u32 = 0x700;

struct Wire {
    stream: UnixStream,
    sequence: u16,
    focus: u32,
    /// The child of the root window that contains the pointer.
    under_pointer: u32,
}

impl Wire {
    fn packet(&mut self, kind: u8, detail: u8, body: &[u8]) {
        let mut packet = vec![0; (8 + body.len()).max(32)];
        let extra = (packet.len() as u32 - 32) / 4;
        packet[4..8].copy_from_slice(&extra.to_ne_bytes());
        packet[0] = kind;
        packet[1] = detail;
        packet[2..4].copy_from_slice(&self.sequence.to_ne_bytes());
        packet[8..8 + body.len()].copy_from_slice(body);
        self.stream.write_all(&packet).unwrap();
    }
}

/// An X11 server that knows only what the grab asks for. Its own thread answers.
struct Server {
    wire: Arc<Mutex<Wire>>,
    /// The grab requests and releases.
    seen: mpsc::Receiver<u8>,
    /// The answers to the grab requests. The server hangs until there is one.
    answers: mpsc::Sender<u8>,
}

impl Server {
    fn start(mut stream: UnixStream) -> Self {
        let mut head = [0; 12];
        stream.read_exact(&mut head).unwrap();
        let length = |at: usize| (u16::from_ne_bytes([head[at], head[at + 1]]) as usize + 3) / 4 * 4;
        stream.read_exact(&mut vec![0; length(6) + length(8)]).unwrap();
        let mut setup = Setup {
            status: 1,
            protocol_major_version: 11,
            resource_id_base: 0x0040_0000,
            resource_id_mask: 0x001f_ffff,
            maximum_request_length: u16::MAX,
            roots: vec![Screen {
                root: ROOT,
                ..Default::default()
            }],
            ..Default::default()
        }
        .serialize();
        let words = ((setup.len() - 8) / 4) as u16;
        setup[6..8].copy_from_slice(&words.to_ne_bytes());
        stream.write_all(&setup).unwrap();
        let wire = Arc::new(Mutex::new(Wire {
            stream: stream.try_clone().unwrap(),
            sequence: 0,
            focus: InputFocus::POINTER_ROOT.into(),
            under_pointer: FRAME,
        }));
        let (sees, seen) = mpsc::channel();
        let (answers, answer) = mpsc::channel();
        std::thread::spawn({
            let wire = wire.clone();
            move || Self::serve(stream, &wire, &sees, &answer)
        });
        Self {
            wire,
            seen,
            answers,
        }
    }

    fn serve(
        mut stream: UnixStream,
        wire: &Mutex<Wire>,
        sees: &mpsc::Sender<u8>,
        answer: &mpsc::Receiver<u8>,
    ) {
        let pair = |first: u32, second: u32| [first.to_ne_bytes(), second.to_ne_bytes()].concat();
        let mut head = [0; 4];
        while stream.read_exact(&mut head).is_ok() {
            let words = u16::from_ne_bytes([head[2], head[3]]) as usize;
            let mut body = vec![0; words * 4 - 4];
            stream.read_exact(&mut body).unwrap();
            let mut detail = 0;
            wire.lock().unwrap().sequence += 1;
            if head[0] == GRAB || head[0] == UNGRAB {
                sees.send(head[0]).unwrap();
            }
            if head[0] == GRAB {
                // The test has ended when nobody can answer any more.
                let Ok(status) = answer.recv() else { return };
                detail = status;
            }
            let mut wire = wire.lock().unwrap();
            let window = body
                .get(..4)
                .map_or(0, |id| u32::from_ne_bytes(id.try_into().unwrap()));
            let reply = match (head[0], head[1]) {
                (QUERY_EXTENSION, _) => vec![1, XINPUT, 80, 160],
                (XINPUT, 47) => vec![2, 0, 2, 0],
                (GRAB, _) => vec![],
                (GET_INPUT_FOCUS, _) => wire.focus.to_ne_bytes().to_vec(),
                (INTERN_ATOM, _) => pair(300, 0),
                (GET_PROPERTY, _) if window == WINDOW => {
                    detail = 32;
                    // The type, no more bytes, one item, padding and the item itself.
                    let mut property = pair(AtomEnum::CARDINAL.into(), 0);
                    property.extend(pair(1, 0));
                    property.extend([0; 8]);
                    property.extend(std::process::id().to_ne_bytes());
                    property
                }
                (GET_PROPERTY, _) => vec![],
                (QUERY_POINTER, _) if window == ROOT => pair(ROOT, wire.under_pointer),
                (QUERY_POINTER, _) if window == FRAME => pair(ROOT, WINDOW),
                (QUERY_POINTER, _) => pair(ROOT, NONE),
                (QUERY_TREE, _) if window == WINDOW => pair(ROOT, FRAME),
                (QUERY_TREE, _) => pair(ROOT, ROOT),
                (UNGRAB | CHANGE_WINDOW_ATTRIBUTES | XINPUT, _) => continue,
                other => panic!("unexpected request {other:?}"),
            };
            wire.packet(1, detail, &reply);
        }
    }

    fn expect(&self, request: u8) {
        let seen = self.seen.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(seen, request);
    }

    fn key(&self, code: u8, is_press: bool) {
        let kind = if is_press { 2 } else { 3 };
        self.wire.lock().unwrap().packet(kind, code, &[]);
    }

    fn press(&self, button: u8, time: u32) {
        let mut body = [0; 12];
        body[..2].copy_from_slice(&15u16.to_ne_bytes());
        body[4..8].copy_from_slice(&time.to_ne_bytes());
        body[8] = button;
        self.wire.lock().unwrap().packet(35, XINPUT, &body);
    }

    /// The focus goes from one window to another, and a key follows at once.
    fn focus(&self, from: u32, to: u32, next_key: u8) {
        const WHILE_GRABBED: u8 = 3;
        let mut wire = self.wire.lock().unwrap();
        wire.focus = to;
        // The window is in the bytes 4 to 7 and the mode in byte 8.
        let mut packet = [0; 32];
        packet[0] = 10;
        packet[2..4].copy_from_slice(&wire.sequence.to_ne_bytes());
        packet[4..8].copy_from_slice(&from.to_ne_bytes());
        packet[8] = WHILE_GRABBED;
        wire.stream.write_all(&packet).unwrap();
        if next_key != 0 {
            wire.packet(2, next_key, &[]);
        }
    }

    fn stop(self) {
        let wire = self.wire.lock().unwrap();
        wire.stream.shutdown(std::net::Shutdown::Both).unwrap();
    }
}

struct Peers(mpsc::Sender<(SessionID, Key, bool)>);

impl Sessions for Peers {
    type Session = SessionID;
    type Message = (Key, bool);

    fn find(&self, id: SessionID) -> Option<SessionID> {
        Some(id)
    }

    fn intercept(&self, _: SessionID, _: Key, _: bool) -> bool {
        false
    }

    fn encode(&self, _: &SessionID, event: &Event) -> ResultType<Vec<(Key, bool)>> {
        Ok(vec![parts(event)])
    }

    fn send(&self, id: &SessionID, (key, is_press): (Key, bool)) {
        self.0.send((*id, key, is_press)).unwrap();
    }
}

struct Running {
    route: Arc<Route>,
    server: Server,
    peers: mpsc::Receiver<(SessionID, Key, bool)>,
    thread: std::thread::JoinHandle<()>,
}

impl Running {
    /// The real thread with the real X11 client, on a socket instead of a display.
    fn start() -> Self {
        let route = Arc::new(Route::new().unwrap());
        route.select(true);
        let (client, server) = UnixStream::pair().unwrap();
        let (sender, peers) = mpsc::channel();
        let thread = std::thread::spawn({
            let route = route.clone();
            move || {
                let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
                let connection = RustConnection::connect_to_stream(stream, 0).unwrap();
                let keyboard = X11Keyboard::new(&route, connection, 0, |code, is_press| {
                    key_event(rdev::linux_key_from_code(code.into()), is_press)
                })
                .unwrap();
                let mut grabber = Grabber::new(&route, keyboard, Peers(sender));
                while grabber.turn().is_ok() {}
            }
        });
        Self {
            route,
            server: Server::start(server),
            peers,
            thread,
        }
    }

    fn expect(&self, session: u8, key: Key, is_press: bool) {
        let got = self.peers.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(got, (id(session), key, is_press));
    }

    /// The connection ends, and the thread notices it.
    fn stop(self) {
        self.server.stop();
        self.thread.join().unwrap();
        assert!(self.peers.recv().is_err());
    }
}

#[test]
fn keys_follow_the_pointer_over_an_x11_connection() {
    const KEY_A: u8 = 38;
    const KEY_S: u8 = 39;
    let running = Running::start();
    running.route.enter(id(A));
    // Another program has the keyboard at first.
    running.server.answers.send(1).unwrap();
    running.server.expect(GRAB);
    running.server.answers.send(0).unwrap();
    running.server.expect(GRAB);
    running.server.key(KEY_A, true);
    running.expect(A, Key::KeyA, true);

    // The key is still down when the pointer moves to the other session.
    running.route.enter(id(B));
    running.route.leave(id(A));
    running.expect(A, Key::KeyA, false);
    running.server.key(KEY_A, false);
    running.server.key(KEY_S, true);
    running.expect(B, Key::KeyS, true);
    running.server.key(KEY_S, false);
    running.expect(B, Key::KeyS, false);

    running.route.leave(id(B));
    // This key arrives after the leave and before the end of the grab.
    running.server.key(KEY_A, true);
    running.server.expect(UNGRAB);
    running.stop();
}

#[test]
fn a_finger_that_goes_elsewhere_gives_the_keyboard_back() {
    let running = Running::start();
    running.server.press(1, 50);
    running.route.pointer(id(A), event_time(50), false);
    running.server.answers.send(0).unwrap();
    running.server.expect(GRAB);
    // The picture has reported this press, so nothing happens when the time for that is over. It
    // need not report the wheel or a side button.
    running.server.press(5, 60);
    running.server.press(8, 70);
    std::thread::sleep(PRESS_REPORT * 2);
    running.server.key(38, true);
    running.expect(A, Key::KeyA, true);
    running.server.press(1, 5_000_000);
    running.expect(A, Key::KeyA, false);
    running.server.expect(UNGRAB);
    running.stop();
}

#[test]
fn an_editor_that_gets_the_focus_gets_the_keys() {
    let running = Running::start();
    running.server.wire.lock().unwrap().focus = WINDOW;
    running.route.enter(id(A));
    running.server.answers.send(0).unwrap();
    running.server.expect(GRAB);
    running.server.key(38, true);
    running.expect(A, Key::KeyA, true);
    // The pointer does not move. The second key is typed before the grab can end.
    running.server.focus(WINDOW, EDITOR, 39);
    running.expect(A, Key::KeyA, false);
    running.server.expect(UNGRAB);
    // The editor closes. Its report can still wait in the queue when the grab begins, and must not
    // end that grab: the server would hang now, because it has only one answer.
    running.server.answers.send(0).unwrap();
    running.server.focus(EDITOR, WINDOW, 0);
    running.server.expect(GRAB);
    running.server.key(40, true);
    running.expect(A, Key::KeyD, true);
    running.server.key(40, false);
    running.expect(A, Key::KeyD, false);
    // The user goes to another desktop. The pointer is over its icons then, and the hidden picture
    // does not report that it has left.
    running.server.wire.lock().unwrap().under_pointer = DESKTOP;
    running.server.focus(WINDOW, DESKTOP, 41);
    running.server.expect(UNGRAB);
    std::thread::sleep(FOCUS_RETRY * 2);
    assert!(running.server.seen.try_recv().is_err());
    running.stop();
}

#[test]
fn an_x11_server_that_hangs_delays_no_window() {
    let running = Running::start();
    running.route.enter(id(A));
    // From here on the thread waits for an answer.
    running.server.expect(GRAB);
    let mut longest = Duration::ZERO;
    let started = Instant::now();
    for round in 0..10_000u32 {
        let session = id((round % 2) as u8);
        let call = Instant::now();
        if round % 3 == 0 {
            running.route.leave(session);
        } else {
            running.route.enter(session);
        }
        longest = longest.max(call.elapsed());
    }
    let all = started.elapsed();
    println!("10000 calls took {all:?}, the longest {longest:?}");
    // One call used to take 50 ms.
    assert!(all < Duration::from_secs(2), "{all:?}");
    running.route.enter(id(B));
    running.route.leave(id(B));
    running.server.answers.send(0).unwrap();
    running.server.key(38, true);
    running.server.expect(UNGRAB);
    running.stop();
}
