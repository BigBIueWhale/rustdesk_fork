//! Android's keyboard events need to know which modifier keys are held. A viewer that sends the position of a key does
//! not say it, so the phone remembers it for each session.
use hbb_common::{
    message_proto::{key_event, ControlKey, KeyEvent, KeyboardMode},
    protobuf::{Enum, EnumOrUnknown},
};
use std::collections::HashSet;

/// Takes note of a modifier key that goes down or up, and adds all that are held to the event.
pub(super) fn hold_modifiers(held: &mut HashSet<ControlKey>, event: &mut KeyEvent) {
    let key = match (&event.union, event.mode.enum_value()) {
        (Some(key_event::Union::ControlKey(key)), _) if crate::is_modifier(event) => {
            key.enum_value().ok()
        }
        (
            Some(key_event::Union::Chr(code)),
            Ok(KeyboardMode::Map | KeyboardMode::Translate),
        ) => {
            // Android KeyEvent keycodes, independent of the viewer platform.
            match *code {
                57 => Some(ControlKey::Alt),
                58 => Some(ControlKey::RAlt),
                59 => Some(ControlKey::Shift),
                60 => Some(ControlKey::RShift),
                113 => Some(ControlKey::Control),
                114 => Some(ControlKey::RControl),
                117 => Some(ControlKey::Meta),
                118 => Some(ControlKey::RWin),
                _ => None,
            }
        }
        _ => None,
    };

    // A press is a complete tap; it cannot change an existing hold.
    if !event.press {
        if let Some(key) = key {
            if event.down {
                held.insert(key);
            } else {
                held.remove(&key);
            }
        }
    }

    for key in held.iter().copied().chain(key.filter(|_| event.press)) {
        let modifier = EnumOrUnknown::new(key);
        if !event.modifiers.contains(&modifier) {
            event.modifiers.push(modifier);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ControlKey::{Alt, CapsLock, Control, Meta, RAlt, RControl, RShift, RWin, Shift};

    const A: u32 = 29;
    const LEFT_SHIFT: u32 = 59;
    const RIGHT_SHIFT: u32 = 60;
    const LEFT_CONTROL: u32 = 113;
    const RIGHT_CONTROL: u32 = 114;

    #[derive(Default)]
    struct Phone(HashSet<ControlKey>);

    impl Phone {
        fn take(&mut self, mut event: KeyEvent) -> HashSet<ControlKey> {
            hold_modifiers(&mut self.0, &mut event);
            let modifiers: HashSet<_> = event.modifiers.iter().map(|key| key.enum_value().unwrap()).collect();
            assert_eq!(modifiers.len(), event.modifiers.len(), "one was added twice");
            modifiers
        }

        /// The modifiers of the event that the phone makes of this key.
        fn key(&mut self, code: u32, down: bool) -> HashSet<ControlKey> {
            self.take(position(code, down))
        }

        fn tap(&mut self, code: u32) -> HashSet<ControlKey> {
            self.take(KeyEvent { press: true, ..position(code, true) })
        }

        fn named(&mut self, key: ControlKey, down: bool) -> HashSet<ControlKey> {
            let mut event = KeyEvent { mode: KeyboardMode::Legacy.into(), down, ..Default::default() };
            event.set_control_key(key);
            self.take(event)
        }
    }

    fn position(code: u32, down: bool) -> KeyEvent {
        let mut event = KeyEvent { mode: KeyboardMode::Map.into(), down, ..Default::default() };
        event.set_chr(code);
        event
    }

    #[test]
    fn a_held_modifier_goes_with_every_key_until_it_is_released() {
        for (code, modifier) in [
            (57, Alt), (58, RAlt), (LEFT_SHIFT, Shift), (RIGHT_SHIFT, RShift),
            (LEFT_CONTROL, Control), (RIGHT_CONTROL, RControl), (117, Meta), (118, RWin),
        ] {
            let mut phone = Phone::default();
            for (code, down) in [(code, true), (code, true), (A, true), (A, false)] {
                assert_eq!(phone.key(code, down), HashSet::from([modifier]));
            }
            assert!(phone.key(code, false).is_empty());
            assert!(phone.key(A, true).is_empty());
        }
    }

    #[test]
    fn each_side_is_released_by_itself() {
        let mut phone = Phone::default();
        phone.key(LEFT_SHIFT, true);
        assert_eq!(phone.key(RIGHT_SHIFT, true), HashSet::from([Shift, RShift]));
        assert_eq!(phone.key(LEFT_SHIFT, false), HashSet::from([RShift]));
        assert!(phone.key(RIGHT_SHIFT, false).is_empty());
    }

    #[test]
    fn a_tap_holds_nothing_and_releases_nothing() {
        let mut phone = Phone::default();
        assert_eq!(phone.tap(LEFT_SHIFT), HashSet::from([Shift]));
        assert!(phone.key(A, true).is_empty());
        phone.key(LEFT_CONTROL, true);
        assert_eq!(phone.tap(LEFT_CONTROL), HashSet::from([Control]));
        assert_eq!(phone.key(A, true), HashSet::from([Control]));
    }

    #[test]
    fn a_key_that_was_pressed_in_one_mode_can_be_released_in_another() {
        let mut phone = Phone::default();
        phone.key(LEFT_CONTROL, true);
        assert!(phone.named(Control, false).is_empty());
        phone.named(RControl, true);
        assert_eq!(phone.key(A, true), HashSet::from([RControl]));
        let up = KeyEvent { mode: KeyboardMode::Translate.into(), ..position(RIGHT_CONTROL, false) };
        assert!(phone.take(up).is_empty());
    }

    #[test]
    fn what_the_viewer_names_itself_stays() {
        let mut phone = Phone::default();
        phone.key(LEFT_CONTROL, true);
        let named = [Control, Shift, CapsLock];
        let mut event = KeyEvent { mode: KeyboardMode::Legacy.into(), press: true, ..Default::default() };
        event.set_chr('A' as u32);
        event.modifiers = named.map(EnumOrUnknown::new).to_vec();
        assert_eq!(phone.take(event), HashSet::from(named));
        // Letters are no modifiers, whatever number they have.
        for code in [0, 115, 143, u32::MAX] {
            assert_eq!(phone.key(code, true), HashSet::from([Control]));
        }
        assert_eq!(phone.0, HashSet::from([Control]));
    }
}
