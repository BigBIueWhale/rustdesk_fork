//! Holds a paste back until what the viewer has copied is on the clipboard of this computer.
//!
//! A large picture is sent in parts, so that the input does not wait for it. Only the paste has to: it
//! would bring the previous clip. Everything that follows it waits too, because it was meant for what the
//! paste leaves behind. The pointer still moves until a click has to wait.

use super::{InputMouse, MessageInput};
use crate::{
    clipboard::gate::{Gate, Waits},
    input::{MOUSE_TYPE_DOWN, MOUSE_TYPE_MASK, MOUSE_TYPE_MOVE, MOUSE_TYPE_MOVE_RELATIVE, MOUSE_TYPE_UP},
};
use hbb_common::message_proto::{clipboard_news::Kind, key_event, ControlKey, KeyEvent, KeyboardMode};
use rdev::Key;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// No one types this much without looking.
const MAX_HELD: usize = 4096;

/// The viewer is told after the first of these times, and then again and again.
const TELL_AFTER: Duration = Duration::from_millis(500);
const TELL_AGAIN: Duration = Duration::from_millis(1500);

pub(super) struct PasteHold {
    gate: Gate,
    /// What waits, or what is left of it when the wait is over.
    held: VecDeque<MessageInput>,
    waiting: bool,
    tell_at: Option<Instant>,
    dropped: bool,
}

impl PasteHold {
    pub(super) fn new(gate: Gate) -> Self {
        Self { gate, held: VecDeque::new(), waiting: false, tell_at: None, dropped: false }
    }

    pub(super) fn is_waiting(&self) -> bool {
        self.waiting
    }

    pub(super) fn clear(&mut self) {
        self.held.clear();
        self.end();
    }

    fn end(&mut self) {
        self.waiting = false;
        self.tell_at = None;
    }

    /// What the viewer has to know now.
    pub(super) fn news(&mut self, now: Instant) -> Option<Kind> {
        if std::mem::take(&mut self.dropped) {
            return Some(Kind::PasteDropped);
        }
        if self.tell_at.is_some_and(|at| now >= at) {
            self.tell_at = Some(now + TELL_AGAIN);
            return Some(Kind::PasteWaits);
        }
        None
    }

    /// The next input that has waited long enough.
    pub(super) fn next(&mut self, now: Instant) -> Option<MessageInput> {
        if self.waiting {
            match self.gate.waits(now) {
                Waits::Yes => return None,
                Waits::No => self.end(),
                Waits::TooLong => self.give_up_paste(),
            }
        }
        self.held.pop_front()
    }

    /// Takes new input, and returns it if it need not wait. `modifiers` are the keys that the viewer holds
    /// down.
    pub(super) fn admit(
        &mut self,
        input: MessageInput,
        modifiers: &[ControlKey],
        now: Instant,
    ) -> Option<MessageInput> {
        let is_paste = matches!(&input, MessageInput::Key((event, press))
            if (event.down || *press) && pastes(event, modifiers));
        if !self.waiting {
            if !is_paste || self.gate.waits(now) != Waits::Yes {
                return Some(input);
            }
            self.waiting = true;
            self.tell_at = Some(now + TELL_AFTER);
            self.held.push_back(input);
            return None;
        }
        match &input {
            MessageInput::Key((event, _)) if event.down && is_key(event, Key::Escape) => {
                self.cancel();
                return None;
            }
            // Whoever is impatient does not want it twice.
            MessageInput::Key(_) if is_paste && self.only_paste_waits(modifiers) => return None,
            MessageInput::Key(_) | MessageInput::SpecialKey(_) | MessageInput::Pointer(_) => {}
            MessageInput::Mouse(mouse) if is_move(mouse) => {
                if !self.held.iter().any(is_pointer) {
                    return Some(input);
                }
                // Between two clicks only the last position counts.
                if let Some(MessageInput::Mouse(last)) = self.held.back_mut() {
                    if is_absolute_move(last) && is_absolute_move(mouse) {
                        *last = match input {
                            MessageInput::Mouse(mouse) => mouse,
                            _ => return None,
                        };
                        return None;
                    }
                }
            }
            MessageInput::Mouse(_) => {}
            _ => return Some(input),
        }
        self.held.push_back(input);
        if self.held.len() >= MAX_HELD {
            self.give_up_paste();
        }
        None
    }

    /// Whether nothing but the paste itself waits.
    fn only_paste_waits(&self, modifiers: &[ControlKey]) -> bool {
        self.held.iter().all(|input| {
            matches!(input, MessageInput::Key((event, _))
                if pastes(event, modifiers) || modifier(event).is_some())
        })
    }

    /// The copy does not come. What follows the paste is still wanted, but the previous clip is not.
    fn give_up_paste(&mut self) {
        if let Some(MessageInput::Key((paste, _))) = self.held.pop_front() {
            let release = self.held.iter().position(|input| {
                matches!(input, MessageInput::Key((event, _))
                    if !event.down && event.union == paste.union)
            });
            if let Some(release) = release {
                self.held.remove(release);
            }
        }
        self.end();
        self.dropped = true;
    }

    /// The user does not want to wait. Nothing of it is carried out, but whatever was pressed before is
    /// released, and the pointer is where the user has it.
    fn cancel(&mut self) {
        let held = std::mem::take(&mut self.held);
        self.end();
        let mut keys = Vec::new();
        let mut buttons = 0;
        let mut position = None;
        for input in held {
            match &input {
                MessageInput::Key((event, _)) if event.down => keys.push(event.union.clone()),
                MessageInput::Key((event, _)) if !keys.contains(&event.union) => {
                    self.held.push_back(input);
                }
                MessageInput::Mouse(mouse) if is_absolute_move(mouse) => position = Some(input),
                MessageInput::Mouse(mouse) => {
                    let button = mouse.msg.mask >> 3;
                    match mouse.msg.mask & MOUSE_TYPE_MASK {
                        MOUSE_TYPE_DOWN => buttons |= button,
                        MOUSE_TYPE_UP if buttons & button == 0 => self.held.push_back(input),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.held.extend(position);
    }
}

fn is_pointer(input: &MessageInput) -> bool {
    matches!(input, MessageInput::Mouse(_) | MessageInput::Pointer(_))
}

fn is_absolute_move(mouse: &InputMouse) -> bool {
    mouse.msg.mask & MOUSE_TYPE_MASK == MOUSE_TYPE_MOVE
}

fn is_move(mouse: &InputMouse) -> bool {
    is_absolute_move(mouse) || mouse.msg.mask & MOUSE_TYPE_MASK == MOUSE_TYPE_MOVE_RELATIVE
}

/// The physical key, in the modes that send its code.
fn physical_key(event: &KeyEvent) -> Option<Key> {
    let mode = event.mode.enum_value_or(KeyboardMode::Legacy);
    match event.union {
        Some(key_event::Union::Chr(code)) if mode != KeyboardMode::Legacy => {
            Some(crate::keyboard::keycode_to_rdev_key(code & 0xffff))
        }
        _ => None,
    }
}

fn is_key(event: &KeyEvent, key: Key) -> bool {
    let control_key = match key {
        Key::Escape => ControlKey::Escape,
        Key::Insert => ControlKey::Insert,
        _ => return physical_key(event) == Some(key),
    };
    physical_key(event) == Some(key)
        || matches!(event.union, Some(key_event::Union::ControlKey(found))
            if found.enum_value() == Ok(control_key))
}

/// The modifier that this key is.
fn modifier(event: &KeyEvent) -> Option<ControlKey> {
    crate::server::input_service::owned_physical_key(event)
        .and_then(|key| crate::server::input_service::owned_physical_modifier(&key))
}

/// Whether a key pastes together with `modifiers`: V with Control or Command, Insert with Shift. V is at the
/// same place on almost every keyboard, whatever its alphabet.
fn pastes(event: &KeyEvent, modifiers: &[ControlKey]) -> bool {
    const V: u32 = b'V' as u32;
    const INSERT: u32 = 0x2d;
    let mode = event.mode.enum_value_or(KeyboardMode::Legacy);
    let is_v = is_key(event, Key::KeyV)
        || match event.union {
            Some(key_event::Union::Chr(char) | key_event::Union::Unicode(char)) => {
                mode == KeyboardMode::Legacy && (char == V || char == V + 32)
            }
            // The high word is the virtual key code.
            Some(key_event::Union::Win2winHotkey(code)) => code >> 16 == V,
            _ => false,
        };
    let is_insert = is_key(event, Key::Insert)
        || matches!(event.union, Some(key_event::Union::Win2winHotkey(code)) if code >> 16 == INSERT);
    let holds = |wanted: &[ControlKey]| {
        let in_event = event.modifiers.iter().filter_map(|key| key.enum_value().ok());
        modifiers.iter().copied().chain(in_event).any(|key| wanted.contains(&key))
    };
    use ControlKey::*;
    is_v && holds(&[Control, RControl, Meta, RWin]) || is_insert && holds(&[Shift, RShift])
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::message_proto::MouseEvent;

    fn key(union: key_event::Union, down: bool) -> MessageInput {
        let event = KeyEvent { union: Some(union), down, ..Default::default() };
        MessageInput::Key((event, false))
    }

    fn letter(letter: char, down: bool) -> MessageInput {
        key(key_event::Union::Chr(letter as u32), down)
    }

    fn control(key_: ControlKey, down: bool) -> MessageInput {
        key(key_event::Union::ControlKey(key_.into()), down)
    }

    fn mouse(kind: i32, button: i32, x: i32) -> MessageInput {
        let msg = MouseEvent { mask: button << 3 | kind, x, ..Default::default() };
        MessageInput::Mouse(InputMouse {
            msg,
            conn_id: 1,
            username: String::new(),
            argb: 0,
            simulate: true,
            show_cursor: false,
        })
    }

    /// Short names of what is carried out, for comparing.
    fn name(input: &MessageInput) -> String {
        match input {
            MessageInput::Key((event, _)) => {
                let key = match &event.union {
                    Some(key_event::Union::Chr(char)) => char::from_u32(*char).unwrap().to_string(),
                    Some(key_event::Union::ControlKey(key)) => format!("{:?}", key.unwrap()),
                    _ => unreachable!(),
                };
                format!("{}{key}", if event.down { "+" } else { "-" })
            }
            MessageInput::Mouse(mouse) => match mouse.msg.mask & MOUSE_TYPE_MASK {
                MOUSE_TYPE_MOVE => format!("move {}", mouse.msg.x),
                MOUSE_TYPE_DOWN => "click".to_owned(),
                _ => "release".to_owned(),
            },
            _ => unreachable!(),
        }
    }

    const CTRL: &[ControlKey] = &[ControlKey::Control];

    fn admit(hold: &mut PasteHold, inputs: Vec<MessageInput>) -> Vec<String> {
        let now = Instant::now();
        inputs.into_iter().filter_map(|it| hold.admit(it, CTRL, now)).map(|it| name(&it)).collect()
    }

    fn rest(hold: &mut PasteHold, now: Instant) -> Vec<String> {
        std::iter::from_fn(|| hold.next(now)).map(|input| name(&input)).collect()
    }

    fn waiting() -> (PasteHold, Gate) {
        let gate = Gate::default();
        gate.announced();
        (PasteHold::new(gate.clone()), gate)
    }

    #[test]
    fn only_a_paste_and_what_follows_it_wait_for_the_copy() {
        let (mut hold, gate) = waiting();
        let before = vec![letter('c', true), letter('c', false), mouse(MOUSE_TYPE_DOWN, 1, 0)];
        assert_eq!(admit(&mut hold, before), ["+c", "-c", "click"]);
        let paste = vec![
            letter('v', true),
            mouse(MOUSE_TYPE_MOVE, 0, 5),
            letter('v', false),
            // Pressed again, because nothing seems to happen.
            letter('v', true),
            letter('v', false),
            control(ControlKey::Control, false),
            control(ControlKey::Return, true),
            mouse(MOUSE_TYPE_MOVE, 0, 6),
            mouse(MOUSE_TYPE_DOWN, 1, 0),
            mouse(MOUSE_TYPE_MOVE, 0, 7),
            mouse(MOUSE_TYPE_MOVE, 0, 8),
            mouse(MOUSE_TYPE_UP, 1, 0),
        ];
        assert_eq!(admit(&mut hold, paste), ["move 5", "move 6"]);
        assert!(hold.is_waiting() && hold.next(Instant::now()).is_none());
        gate.on_its_way();
        assert!(hold.next(Instant::now()).is_none());
        gate.given_up();
        let expected = ["+v", "-v", "-v", "-Control", "+Return", "click", "move 8", "release"];
        assert_eq!(rest(&mut hold, Instant::now()), expected);
        // Nothing waits any more.
        assert_eq!(admit(&mut hold, vec![letter('v', true)]), ["+v"]);
        assert!(hold.news(Instant::now() + TELL_AFTER).is_none());
    }

    #[test]
    fn a_copy_that_does_not_come_is_not_replaced_by_the_previous_one() {
        let (mut hold, _gate) = waiting();
        let typed = vec![
            letter('v', true),
            letter('v', false),
            control(ControlKey::Control, false),
            letter('a', true),
        ];
        assert!(admit(&mut hold, typed).is_empty());
        let now = Instant::now();
        assert_eq!(hold.news(now), None);
        assert_eq!(hold.news(now + TELL_AFTER), Some(Kind::PasteWaits));
        assert_eq!(hold.news(now + TELL_AFTER), None);
        assert_eq!(hold.news(now + TELL_AFTER + TELL_AGAIN), Some(Kind::PasteWaits));
        let much_later = now + Duration::from_secs(60);
        assert_eq!(rest(&mut hold, much_later), ["-Control", "+a"]);
        assert_eq!(hold.news(much_later), Some(Kind::PasteDropped));
        assert_eq!(hold.news(much_later), None);
    }

    #[test]
    fn escape_gives_up_waiting_and_leaves_nothing_pressed() {
        let (mut hold, _gate) = waiting();
        let inputs = vec![
            letter('v', true),
            letter('v', false),
            letter('x', true),
            // This one was pressed before the paste.
            letter('q', false),
            control(ControlKey::Control, false),
            mouse(MOUSE_TYPE_UP, 2, 0),
            mouse(MOUSE_TYPE_DOWN, 1, 0),
            mouse(MOUSE_TYPE_UP, 1, 0),
            mouse(MOUSE_TYPE_MOVE, 0, 9),
            control(ControlKey::Escape, true),
        ];
        assert!(admit(&mut hold, inputs).is_empty());
        assert!(!hold.is_waiting());
        assert_eq!(rest(&mut hold, Instant::now()), ["-q", "-Control", "release", "move 9"]);
    }

    #[test]
    fn a_paste_is_recognised_in_every_keyboard_mode() {
        use ControlKey::*;
        let event = |union, mode: KeyboardMode, modifiers: &[ControlKey]| KeyEvent {
            union: Some(union),
            mode: mode.into(),
            modifiers: modifiers.iter().map(|key| (*key).into()).collect(),
            ..Default::default()
        };
        let char = |char: char| key_event::Union::Chr(char as u32);
        for (event, held, expected) in [
            (event(char('v'), KeyboardMode::Legacy, &[Control]), &[][..], true),
            (event(char('V'), KeyboardMode::Legacy, &[Meta]), &[], true),
            (event(char('v'), KeyboardMode::Legacy, &[Shift]), &[], false),
            (event(char('v'), KeyboardMode::Legacy, &[]), &[], false),
            (event(char('c'), KeyboardMode::Legacy, &[Control]), &[], false),
            (event(key_event::Union::ControlKey(Insert.into()), KeyboardMode::Legacy, &[Shift]), &[], true),
            (event(key_event::Union::ControlKey(Insert.into()), KeyboardMode::Legacy, &[]), &[], false),
            (event(key_event::Union::Win2winHotkey(0x56 << 16 | 0x16), KeyboardMode::Translate, &[]), &[RControl], true),
        ] {
            assert_eq!(pastes(&event, held), expected, "{event:?}");
        }
        #[cfg(target_os = "linux")]
        for (code, held, expected) in [
            (55, &[Control][..], true),
            (55, &[RWin], true),
            (55, &[], false),
            (54, &[Control], false),
            (118, &[RShift], true),
            // The code of the letter V is another key here.
            ('v' as u32, &[Control], false),
        ] {
            for mode in [KeyboardMode::Map, KeyboardMode::Translate] {
                let event = event(key_event::Union::Chr(code), mode, &[]);
                assert_eq!(pastes(&event, held), expected, "{code}");
            }
        }
    }
}
