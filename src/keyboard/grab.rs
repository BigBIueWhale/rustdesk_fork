//! The keyboard grab of the Linux viewer.
//!
//! While the pointer is in a remote picture and its window has the focus, all keys belong to that
//! session, also those that the window manager would take. A window only writes down where the
//! pointer is and never waits. One thread does everything else: it owns the X11 connection that
//! holds the grab, reads the keys and sends them, so none of these steps can overtake another.
//!
//! The pointer alone is not enough. An editor or a password dialog can open beside it and get the
//! focus, and what is typed then is meant for that window. The X11 server reports a change of the
//! focus before the keys that follow it. The thread ends the grab at that report and drops every
//! key that was typed until then, and it asks for the focus again before each key that it sends.
//!
//! Every change has its own generation. The thread compares it again right before it sends a
//! key, so a key that is typed after the pointer left never reaches the session that it left.
//! Whatever is still down there is released first.
//!
//! A finger enters no picture and leaves none. It touches the picture, which gives the keyboard to
//! the session, and later something else. The thread therefore also learns of every press and
//! touch on the desktop: one that the picture does not report ends the visit.

use super::{forget_modifiers, key_release_events};
use hbb_common::{anyhow::anyhow, libc, log, ResultType, SessionID};
use rdev::{Event, EventType, Key};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, RawFd},
    sync::Mutex,
    time::{Duration, Instant},
};
use x11rb_listener::{
    connection::Connection,
    protocol::{
        xinput::{self, ConnectionExt as _, XIEventMask},
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GrabMode,
            GrabStatus, InputFocus, NotifyMode, Window,
        },
        Event as X11Event,
    },
    errors::ReplyError,
    rust_connection::RustConnection,
    CURRENT_TIME, NONE,
};

#[cfg(test)]
#[path = "grab_tests.rs"]
mod tests;

/// A grab takes the focus from the focused window. If a window manager answers that with a pointer
/// leave, grab and release follow each other without an end. A second grab this soon after a release
/// therefore lasts at least as long.
const LOOP_BRAKE: Duration = Duration::from_millis(100);
/// The pauses between two attempts while another program has the keyboard. At first that is often
/// a second viewer process that has not noticed yet that the pointer has left it.
const FIRST_RETRY: Duration = Duration::from_millis(5);
const LAST_RETRY: Duration = Duration::from_millis(200);
/// How long a window may take to report a press in its picture.
const PRESS_REPORT: Duration = Duration::from_millis(200);
/// How long a press outside the pictures can still correct a window that reports an older one.
/// [`event_time`] can only be compared within half an hour.
const PRESS_MEMORY: Duration = Duration::from_secs(60);
/// How often to look whether the window under a resting pointer has got the focus. Its arrival is
/// reported at once; this is for what no report covers, such as a pointer that has moved on.
const FOCUS_RETRY: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Wanted {
    /// Whether this input source is selected.
    enabled: bool,
    session: Option<SessionID>,
    generation: u64,
    /// When the picture of this session last got a pointer event, in [`event_time`].
    pointer: Option<u32>,
}

/// The time of an X11 event in microseconds, without the upper bits. Flutter passes it on so.
fn event_time(milliseconds: u32) -> u32 {
    milliseconds.wrapping_mul(1000)
}

/// Which session should have the keyboard. Only the latest wish counts. Both sides hold the lock
/// for a few assignments, never while they wait for X11, for a peer or for another lock.
struct Route {
    wanted: Mutex<Wanted>,
    /// An eventfd. It is readable from every change until the thread is about to look at it.
    changed: File,
}

impl Route {
    fn new() -> io::Result<Self> {
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            wanted: Mutex::default(),
            changed: unsafe { File::from_raw_fd(fd) },
        })
    }

    fn update(&self, change: impl FnOnce(&mut Wanted)) {
        {
            let mut wanted = self.wanted.lock().unwrap();
            let before = wanted.session;
            change(&mut wanted);
            if wanted.session == before {
                return;
            }
            wanted.generation += 1;
        }
        if let Err(error) = (&self.changed).write_all(&1u64.to_ne_bytes()) {
            // A full counter is readable already.
            if error.kind() != io::ErrorKind::WouldBlock {
                log::error!("The keyboard grab thread could not be woken: {error}");
            }
        }
    }

    fn select(&self, enabled: bool) {
        self.update(|wanted| {
            wanted.enabled = enabled;
            if !enabled {
                wanted.session = None;
            }
        });
    }

    /// The pointer is in the picture of this session, and its window reports when it leaves.
    fn enter(&self, session: SessionID) {
        self.update(|wanted| {
            if wanted.enabled && wanted.session != Some(session) {
                wanted.session = Some(session);
                wanted.pointer = None;
            }
        });
    }

    /// The picture of this session got a pointer event, perhaps from a finger. A drag that began
    /// in the picture still reports there when it is outside, so it does not enter again.
    fn pointer(&self, session: SessionID, time: u32, is_drag: bool) {
        self.update(|wanted| {
            if wanted.enabled && (!is_drag || wanted.session == Some(session)) {
                wanted.session = Some(session);
                wanted.pointer = Some(time);
            }
        });
    }

    /// The leave of a session that has already lost the keyboard to another one changes nothing.
    fn leave(&self, session: SessionID) {
        self.update(|wanted| {
            if wanted.session == Some(session) {
                wanted.session = None;
            }
        });
    }

    /// Takes the keyboard from a session that turned out to have no use for it.
    fn revoke(&self, generation: u64) {
        self.update(|wanted| {
            if wanted.generation == generation {
                wanted.session = None;
            }
        });
    }

    fn wanted(&self) -> (Option<SessionID>, u64) {
        let wanted = self.wanted.lock().unwrap();
        (wanted.session, wanted.generation)
    }

    fn last_pointer(&self) -> Option<u32> {
        self.wanted.lock().unwrap().pointer
    }

    /// Waits until the wish has changed, X11 has something to read or the time is over.
    fn wait(&self, x11: Option<RawFd>, timeout: Option<Duration>) -> io::Result<()> {
        let watch = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // The kernel skips a negative descriptor.
        let mut fds = [watch(self.changed.as_raw_fd()), watch(x11.unwrap_or(-1))];
        let timeout = timeout.map_or(-1, |timeout| {
            // Rounded up, so that the time is over afterwards.
            let millis = (timeout.as_nanos() + 999_999) / 1_000_000;
            libc::c_int::try_from(millis).unwrap_or(libc::c_int::MAX)
        });
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        self.take_change()?;
        Ok(())
    }

    /// The caller looks at the wish afterwards, so a change that comes later wakes it again.
    fn take_change(&self) -> io::Result<bool> {
        match (&self.changed).read(&mut [0; 8]) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error),
        }
    }
}

enum Input {
    Key(Event),
    /// A button or a finger went down anywhere on the desktop, at this [`event_time`].
    Press(u32),
    /// The focus has moved.
    Focus,
}

/// The local keyboard.
trait Keyboard {
    /// Whether the keyboard is ours now. Another program can have it.
    fn grab(&mut self) -> ResultType<bool>;
    /// Gives the keyboard back and forgets the keys that were typed before that.
    fn ungrab(&mut self) -> ResultType<()>;
    /// The pointer has just come into another picture. The window there is the one that must have
    /// the focus from now on.
    fn begin_visit(&mut self);
    /// Whether the window of this visit has the focus.
    fn has_focus(&mut self) -> ResultType<bool>;
    /// What came next, if there is something.
    fn next(&mut self) -> ResultType<Option<Input>>;
    /// Waits for input, a new wish or the end of the time.
    fn wait(&mut self, timeout: Option<Duration>) -> ResultType<()>;
    fn now(&self) -> Instant;
}

/// The remote side of the open windows.
trait Sessions {
    type Session;
    type Message;
    /// The session of a window, if it still exists and takes keys.
    fn find(&self, id: SessionID) -> Option<Self::Session>;
    /// Whether the viewer itself uses this key.
    fn intercept(&self, id: SessionID, key: Key, is_press: bool) -> bool;
    /// What to send for a key. This may ask the X11 server.
    fn encode(&self, session: &Self::Session, event: &Event) -> ResultType<Vec<Self::Message>>;
    fn send(&self, session: &Self::Session, message: Self::Message);
    /// The user has gone from the window of this session to another one.
    fn lost_focus(&self, _id: SessionID) {}
}

struct Grabber<'a, K, S: Sessions> {
    route: &'a Route,
    keyboard: K,
    sessions: S,
    /// The wish that this thread follows at the moment.
    owner: Option<SessionID>,
    generation: u64,
    /// The keys that are down on the peer of `held_by`.
    held: HashMap<Key, Event>,
    held_by: Option<S::Session>,
    /// Whether the window of the owner has the focus. `None` if that is not known any more.
    focus: Option<bool>,
    grabbed_at: Option<Instant>,
    released_at: Option<Instant>,
    /// The pause before the next attempt, if the last one was refused.
    retry: Option<Duration>,
    press: Option<Press>,
}

/// The last press that no picture has reported.
struct Press {
    time: u32,
    read_at: Instant,
    /// The owner has had time to report it since then.
    awaited_since: Instant,
}

impl<'a, K: Keyboard, S: Sessions> Grabber<'a, K, S> {
    fn new(route: &'a Route, keyboard: K, sessions: S) -> Self {
        Self {
            route,
            keyboard,
            sessions,
            owner: None,
            generation: 0,
            held: HashMap::new(),
            held_by: None,
            focus: None,
            grabbed_at: None,
            released_at: None,
            retry: None,
            press: None,
        }
    }

    /// Follows the wish, then takes one input or waits.
    fn turn(&mut self) -> ResultType<()> {
        self.follow_route();
        let press_timeout = self.follow_press();
        let focus_timeout = self.follow_focus()?;
        let grab_timeout = self.follow_grab()?;
        match self.keyboard.next()? {
            Some(Input::Key(event)) => self.deliver(event)?,
            Some(Input::Focus) => self.focus_moved()?,
            Some(Input::Press(time)) => {
                let now = self.keyboard.now();
                self.press = Some(Press {
                    time,
                    read_at: now,
                    awaited_since: now,
                });
            }
            None => {
                let timeouts = [press_timeout, focus_timeout, grab_timeout];
                self.keyboard.wait(timeouts.into_iter().flatten().min())?;
            }
        }
        Ok(())
    }

    fn follow_route(&mut self) {
        loop {
            let (session, generation) = self.route.wanted();
            if generation == self.generation {
                return;
            }
            self.release_held();
            self.owner = session;
            self.generation = generation;
            self.focus = None;
            self.keyboard.begin_visit();
            let now = self.keyboard.now();
            let is_recent = |press: &Press| now.duration_since(press.read_at) < PRESS_MEMORY;
            // Without a pointer event the window itself says that the pointer is in its picture.
            let has_pointer = session.is_none() || self.route.last_pointer().is_some();
            self.press = self.press.take().filter(is_recent).filter(|_| has_pointer);
            if let Some(press) = &mut self.press {
                press.awaited_since = now;
            }
            if session.is_some_and(|id| self.sessions.find(id).is_none()) {
                self.route.revoke(generation);
            }
        }
    }

    /// Ends the visit after a press that the picture does not report. Returns when to look again.
    fn follow_press(&mut self) -> Option<Duration> {
        self.owner?;
        let press = self.press.as_ref()?;
        let pointer = self.route.last_pointer();
        if pointer.is_some_and(|pointer| pointer.wrapping_sub(press.time) as i32 >= 0) {
            self.press = None;
            return None;
        }
        let waited = self.keyboard.now().duration_since(press.awaited_since);
        if waited < PRESS_REPORT {
            return Some(PRESS_REPORT - waited);
        }
        log::debug!("[grab] the user pressed something else");
        self.route.revoke(self.generation);
        self.follow_route();
        None
    }

    /// Learns whether the owner has the focus. Returns when to look again without a report.
    fn follow_focus(&mut self) -> ResultType<Option<Duration>> {
        if self.owner.is_none() || self.focus == Some(true) {
            return Ok(None);
        }
        self.focus = Some(self.keyboard.has_focus()?);
        Ok((self.focus == Some(false)).then_some(FOCUS_RETRY))
    }

    /// Whatever is typed from now on may be meant for another window, so this does not wait for
    /// anything. A window that still has the focus gets the keyboard again in the next turn.
    fn focus_moved(&mut self) -> ResultType<()> {
        self.focus = None;
        if let (Some(owner), Some(_)) = (self.owner, self.grabbed_at) {
            self.sessions.lost_focus(owner);
        }
        self.release_held();
        self.release_grab()
    }

    fn release_grab(&mut self) -> ResultType<()> {
        if self.grabbed_at.take().is_some() {
            self.keyboard.ungrab()?;
            self.released_at = Some(self.keyboard.now());
            log::debug!("[grab] released");
        }
        Ok(())
    }

    /// Makes the grab match the owner. Returns when to look again without a new wish.
    fn follow_grab(&mut self) -> ResultType<Option<Duration>> {
        if self.owner.is_some() && self.focus == Some(false) {
            if self.grabbed_at.is_none() {
                return Ok(None);
            }
            // This also forgets what was reported until now, perhaps that the focus is back.
            self.focus_moved()?;
            return Ok(Some(Duration::ZERO));
        }
        match (self.owner, self.grabbed_at) {
            (Some(owner), None) => {
                if self.keyboard.grab()? {
                    log::debug!("[grab] taken for {owner}");
                    self.grabbed_at = Some(self.keyboard.now());
                    self.retry = None;
                    return Ok(None);
                }
                let pause = self.retry.map_or(FIRST_RETRY, |last| (last * 2).min(LAST_RETRY));
                if pause == LAST_RETRY && self.retry != Some(LAST_RETRY) {
                    log::warn!("Another program has the keyboard. The session gets it afterwards.");
                }
                self.retry = Some(pause);
                Ok(Some(pause))
            }
            (None, Some(grabbed_at)) => {
                let now = self.keyboard.now();
                let grabbed_for = now.duration_since(grabbed_at);
                let is_loop = self
                    .released_at
                    .is_some_and(|released_at| grabbed_at.duration_since(released_at) < LOOP_BRAKE);
                if is_loop && grabbed_for < LOOP_BRAKE {
                    return Ok(Some(LOOP_BRAKE - grabbed_for));
                }
                self.release_grab()?;
                Ok(None)
            }
            (Some(_), Some(_)) => Ok(None),
            (None, None) => {
                self.retry = None;
                Ok(None)
            }
        }
    }

    /// Sends a key to the session that has the keyboard at this moment, or to nobody.
    fn deliver(&mut self, event: Event) -> ResultType<()> {
        let (key, is_press) = match event.event_type {
            EventType::KeyPress(key) => (key, true),
            EventType::KeyRelease(key) => (key, false),
            _ => return Ok(()),
        };
        if let Key::Unknown(_) = key {
            log::error!("Unsupported key from keyboard capture");
            return Ok(());
        }
        loop {
            self.follow_route();
            let Some(owner) = self.owner else {
                return Ok(());
            };
            if is_press && !self.keyboard.has_focus()? {
                return self.focus_moved();
            }
            let Some(session) = self.sessions.find(owner) else {
                self.route.revoke(self.generation);
                continue;
            };
            if self.sessions.intercept(owner, key, is_press) {
                return Ok(());
            }
            // The key went down somewhere else.
            if !is_press && !self.held.contains_key(&key) {
                return Ok(());
            }
            let messages = match self.sessions.encode(&session, &event) {
                Ok(messages) => messages,
                Err(error) => {
                    log::error!("Could not construct keyboard event: {error}");
                    return Ok(());
                }
            };
            if self.route.wanted().1 != self.generation {
                continue;
            }
            for message in messages {
                self.sessions.send(&session, message);
            }
            if is_press {
                self.held.insert(key, event);
                self.held_by = Some(session);
            } else {
                self.held.remove(&key);
            }
            return Ok(());
        }
    }

    /// Releases what is down on the peer that is being left.
    fn release_held(&mut self) {
        let held = std::mem::take(&mut self.held);
        if let Some(session) = self.held_by.take() {
            for (key, event) in held {
                for event in key_release_events(key, event) {
                    match self.sessions.encode(&session, &event) {
                        Ok(messages) => {
                            for message in messages {
                                self.sessions.send(&session, message);
                            }
                        }
                        Err(error) => log::error!("Could not release a remote key: {error}"),
                    }
                }
            }
        }
        forget_modifiers();
    }
}

/// The keyboard of an X11 display.
struct X11Keyboard<'a, T> {
    route: &'a Route,
    connection: RustConnection,
    root: Window,
    /// Turns a key code into a key and its text.
    translate: T,
    /// A press that was read while the keyboard was given back.
    press: Option<u32>,
    /// The focused window that reports when it loses the focus.
    focus: Window,
    /// The child of the root window that this visit is about: the window or its frame.
    visited: Option<Window>,
    /// The focused window, if it is known to be in there.
    confirmed: Option<Window>,
    /// The number of the last request that asked for the focus.
    asked: u16,
    /// The same for the last one before the grab. What was reported earlier is no news.
    asked_before_grab: Option<u16>,
    pid_atom: Atom,
}

impl<'a, T: FnMut(u8, bool) -> Event> X11Keyboard<'a, T> {
    fn new(
        route: &'a Route,
        connection: RustConnection,
        screen: usize,
        translate: T,
    ) -> ResultType<Self> {
        let root = connection
            .setup()
            .roots
            .get(screen)
            .ok_or_else(|| anyhow!("X11 screen {screen} does not exist"))?
            .root;
        if let Err(error) = watch_presses(&connection, root) {
            log::warn!("A touch outside a picture will not give the keyboard back: {error}");
        }
        // The root window reports when the focus goes to no window at all, or comes from there.
        watch_focus(&connection, root)?;
        let pid_atom = connection
            .intern_atom(false, b"_NET_WM_PID")?
            .reply()?
            .atom;
        Ok(Self {
            route,
            connection,
            root,
            translate,
            press: None,
            focus: root,
            visited: None,
            confirmed: None,
            asked: 0,
            asked_before_grab: None,
            pid_atom,
        })
    }

    /// The focused window. From now on it reports when it loses the focus.
    fn focused_window(&mut self) -> ResultType<Window> {
        loop {
            let reply = self.connection.get_input_focus()?.reply()?;
            self.asked = reply.sequence;
            let focus = reply.focus;
            // The focus can move before the window is watched, so ask again afterwards.
            if focus == self.focus {
                return Ok(focus);
            }
            if focus > u32::from(InputFocus::POINTER_ROOT) && focus != self.root {
                watch_focus(&self.connection, focus)?;
            }
            self.focus = focus;
        }
    }

    fn is_own(&self, window: Window) -> ResultType<bool> {
        let property =
            self.connection
                .get_property(false, window, self.pid_atom, AtomEnum::CARDINAL, 0, 1)?;
        let property = unless_gone(property.reply())?;
        let pid = property.and_then(|property| property.value32()?.next());
        Ok(pid == Some(std::process::id()))
    }

    /// The child of the root window at the pointer, if a window of this process is there.
    fn own_window_at_pointer(&self) -> ResultType<Option<Window>> {
        let mut top_level = None;
        let mut window = self.root;
        loop {
            let pointer = self.connection.query_pointer(window)?.reply();
            window = match unless_gone(pointer)? {
                Some(pointer) if pointer.child != NONE => pointer.child,
                _ => return Ok(None),
            };
            let top_level = *top_level.get_or_insert(window);
            if self.is_own(window)? {
                return Ok(Some(top_level));
            }
        }
    }

    /// Whether a child of the root window contains a window, or is it.
    fn contains(&self, top_level: Window, mut window: Window) -> ResultType<bool> {
        while window != top_level {
            let tree = self.connection.query_tree(window)?.reply();
            window = match unless_gone(tree)? {
                Some(tree) if tree.parent != NONE && tree.parent != self.root => tree.parent,
                _ => return Ok(false),
            };
        }
        Ok(true)
    }

    fn read(&mut self) -> ResultType<Option<Input>> {
        while let Some(event) = self.connection.poll_for_event()? {
            match event {
                X11Event::KeyPress(key) => {
                    return Ok(Some(Input::Key((self.translate)(key.detail, true))))
                }
                X11Event::KeyRelease(key) => {
                    return Ok(Some(Input::Key((self.translate)(key.detail, false))))
                }
                // The wheel and the side buttons take nobody anywhere else.
                X11Event::XinputRawButtonPress(press) if (1..=3).contains(&press.detail) => {
                    return Ok(Some(Input::Press(event_time(press.time))))
                }
                X11Event::XinputRawTouchBegin(touch) => {
                    return Ok(Some(Input::Press(event_time(touch.time))))
                }
                // A grab moves the focus as well, but nothing else gets it then.
                X11Event::FocusIn(event) | X11Event::FocusOut(event)
                    if ![NotifyMode::GRAB, NotifyMode::UNGRAB].contains(&event.mode) =>
                {
                    // An event carries the number of the last request before it.
                    let is_old = self
                        .asked_before_grab
                        .is_some_and(|asked| (event.sequence.wrapping_sub(asked) as i16) < 0);
                    if !is_old {
                        return Ok(Some(Input::Focus));
                    }
                }
                X11Event::Error(error) => log::error!("X11 refused a keyboard request: {error:?}"),
                _ => {}
            }
        }
        Ok(None)
    }
}

/// Asks for each button and finger that goes down anywhere, whichever window gets it. The server
/// sends them also during a grab.
fn watch_presses(connection: &RustConnection, root: Window) -> ResultType<()> {
    let version = connection.xinput_xi_query_version(2, 2)?.reply()?;
    if (version.major_version, version.minor_version) < (2, 2) {
        hbb_common::bail!("the X11 server is too old");
    }
    connection
        .xinput_xi_select_events(
            root,
            &[xinput::EventMask {
                deviceid: xinput::Device::ALL_MASTER.into(),
                mask: vec![XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_TOUCH_BEGIN],
            }],
        )?
        .check()?;
    Ok(())
}

/// The answer about a window, or `None` if the window has gone in the meantime.
fn unless_gone<T>(answer: Result<T, ReplyError>) -> ResultType<Option<T>> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(ReplyError::X11Error(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Asks for each change of the focus of a window. It may be gone already.
fn watch_focus(connection: &RustConnection, window: Window) -> ResultType<()> {
    let events = ChangeWindowAttributesAux::new().event_mask(EventMask::FOCUS_CHANGE);
    unless_gone(connection.change_window_attributes(window, &events)?.check())?;
    Ok(())
}

impl<T: FnMut(u8, bool) -> Event> Keyboard for X11Keyboard<'_, T> {
    fn grab(&mut self) -> ResultType<bool> {
        // The connection selects no keys, so it gets them only while it has the grab.
        let reply = self
            .connection
            .grab_keyboard(
                false,
                self.root,
                CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .reply()?;
        let is_taken = reply.status == GrabStatus::SUCCESS;
        self.asked_before_grab = is_taken.then_some(self.asked);
        Ok(is_taken)
    }

    fn ungrab(&mut self) -> ResultType<()> {
        self.asked_before_grab = None;
        self.connection.ungrab_keyboard(CURRENT_TIME)?;
        // Everything from before the release has arrived when the answer to a later request has.
        self.connection.get_input_focus()?.reply()?;
        while let Some(input) = self.read()? {
            if let Input::Press(time) = input {
                self.press = Some(time);
            }
        }
        Ok(())
    }

    fn begin_visit(&mut self) {
        self.visited = None;
        self.confirmed = None;
    }

    fn has_focus(&mut self) -> ResultType<bool> {
        let focus = self.focused_window()?;
        if self.confirmed == Some(focus) {
            return Ok(true);
        }
        self.confirmed = None;
        // The window stays the same during the visit. The one under the pointer can become another
        // one without a leave, for example when the user goes to another desktop.
        if self.visited.is_none() {
            self.visited = self.own_window_at_pointer()?;
        }
        let Some(visited) = self.visited else {
            return Ok(false);
        };
        // Without a window manager the focus can simply follow the pointer.
        if focus == u32::from(InputFocus::POINTER_ROOT) {
            return Ok(self.own_window_at_pointer()? == Some(visited));
        }
        if focus == NONE || focus == self.root || !self.contains(visited, focus)? {
            return Ok(false);
        }
        self.confirmed = Some(focus);
        Ok(true)
    }

    fn next(&mut self) -> ResultType<Option<Input>> {
        match self.press.take() {
            Some(time) => Ok(Some(Input::Press(time))),
            None => self.read(),
        }
    }

    fn wait(&mut self, timeout: Option<Duration>) -> ResultType<()> {
        let x11 = self.connection.stream().as_raw_fd();
        Ok(self.route.wait(Some(x11), timeout)?)
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[cfg(feature = "flutter")]
pub(crate) use viewer::{enter_or_leave, pointer_in_picture, select};

#[cfg(feature = "flutter")]
mod viewer {
    use super::super::*;
    use super::*;
    use crate::client::{Data, Interface};
    use crate::flutter::{sessions, FlutterSession};
    use hbb_common::platform::x11_display::unix_display_name;
    use rdev::KeyboardState as _;
    use std::{sync::OnceLock, time::SystemTime};

    static ROUTE: OnceLock<Route> = OnceLock::new();

    /// The pointer entered or left the picture of this window. Returns at once.
    pub(crate) fn enter_or_leave(session: SessionID, enter: bool) {
        let Some(route) = ROUTE.get() else {
            return;
        };
        if enter {
            route.enter(session);
        } else {
            route.leave(session);
        }
    }

    /// The picture of this window got a pointer event of any kind. `time` is its time in
    /// microseconds, as Flutter reports it. Returns at once.
    pub(crate) fn pointer_in_picture(session: SessionID, time: i64, is_drag: bool) {
        if let Some(route) = ROUTE.get() {
            route.pointer(session, time as u32, is_drag);
        }
    }

    /// Turns this input source on or off. The first time, it opens the X11 connection that
    /// translates keys. That also sets the locale of the process, so it is done here, when the
    /// first window opens, and not at some later moment of the new thread.
    pub(crate) fn select(enabled: bool) {
        if enabled {
            if let Err(error) = start() {
                log::error!("The keyboard cannot be grabbed: {error}");
            }
        }
        if let Some(route) = ROUTE.get() {
            route.select(enabled);
        }
    }

    fn start() -> ResultType<()> {
        static STARTED: Mutex<bool> = Mutex::new(false);
        let mut started = STARTED.lock().unwrap();
        if *started {
            return Ok(());
        }
        let translator = rdev::Keyboard::new()
            .ok_or_else(|| anyhow!("the X11 keyboard layout is unavailable"))?;
        let route = Route::new()?;
        let route = ROUTE.get_or_init(|| route);
        std::thread::Builder::new()
            .name("keyboard-grab".to_owned())
            .spawn(move || run(route, translator))?;
        *started = true;
        Ok(())
    }

    fn run(route: &'static Route, mut translator: rdev::Keyboard) {
        loop {
            if let Err(error) = serve(route, &mut translator) {
                log::error!("The keyboard grab ended: {error}");
            }
            // X11 ends a grab together with its connection. Try again with the next wish.
            if let Err(error) = route.wait(None, None) {
                log::error!("The keyboard grab cannot start again: {error}");
                return;
            }
        }
    }

    fn serve(route: &Route, translator: &mut rdev::Keyboard) -> ResultType<()> {
        let display = unix_display_name()?;
        let (connection, screen) = x11rb_listener::connect(Some(display.to_str()?))?;
        let keyboard = X11Keyboard::new(route, connection, screen, |code, is_press| {
            translate(translator, code, is_press)
        })?;
        let mut grabber = Grabber::new(route, keyboard, Viewer);
        loop {
            if let Err(error) = grabber.turn() {
                grabber.release_held();
                return Err(error);
            }
        }
    }

    fn translate(translator: &mut rdev::Keyboard, code: u8, is_press: bool) -> Event {
        let key = rdev::linux_key_from_code(code.into());
        let event_type = if is_press {
            EventType::KeyPress(key)
        } else {
            EventType::KeyRelease(key)
        };
        // A control character is no text. Delete, for example, would be "\u{7f}".
        let unicode = translator.add(&event_type).filter(|unicode| {
            !unicode
                .name
                .as_ref()
                .is_some_and(|name| name.chars().any(char::is_control))
        });
        Event {
            event_type,
            time: SystemTime::now(),
            unicode,
            platform_code: translator.keysym(),
            position_code: code.into(),
            usb_hid: 0,
        }
    }

    struct Viewer;

    impl Sessions for Viewer {
        type Session = FlutterSession;
        type Message = Message;

        fn find(&self, id: SessionID) -> Option<FlutterSession> {
            sessions::get_session_by_session_id(&id).filter(takes_keys)
        }

        fn intercept(&self, id: SessionID, key: Key, is_press: bool) -> bool {
            should_block_relative_mouse_shortcut(&id, key, is_press)
        }

        fn encode(&self, session: &FlutterSession, event: &Event) -> ResultType<Vec<Message>> {
            if is_long_press(event) {
                return Ok(Vec::new());
            }
            let mode = get_keyboard_mode_enum(&session.get_keyboard_mode());
            let peer = session.peer_platform().to_lowercase();
            let events = event_to_key_events_result(peer, event, mode, None, true)?;
            Ok(events
                .into_iter()
                .map(|mut event| {
                    session.swap_modifier_key(&mut event);
                    let mut message = Message::new();
                    message.set_key_event(event);
                    message
                })
                .collect())
        }

        fn send(&self, session: &FlutterSession, message: Message) {
            session.send(Data::Message(message));
        }

        fn lost_focus(&self, id: SessionID) {
            if let Some(session) = self.find(id) {
                session.ask_for_phone_clip();
            }
        }
    }
}
