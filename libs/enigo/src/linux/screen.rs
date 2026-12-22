//! Input into a Wayland desktop, through `rustdesk-screen`.

use crate::{KeyboardControllable, KeyboardState, MouseButton, MouseControllable, NumLockState};
use rustdesk_screen::client::{self, Input};
use std::io;

const NOTCH: i32 = 120;
/// The codes of the kernel, in the order of `ModifierKey::ALL`.
const MODIFIERS: [u32; 8] = [42, 29, 56, 125, 54, 97, 100, 126];

/// The input devices exist as long as this does.
pub struct EnigoScreen {
    input: io::Result<Input>,
}

impl Default for EnigoScreen {
    fn default() -> Self {
        Self {
            input: Input::new(),
        }
    }
}

fn button_code(button: MouseButton) -> Option<u32> {
    Some(match button {
        MouseButton::Left => 0x110,
        MouseButton::Right => 0x111,
        MouseButton::Middle => 0x112,
        MouseButton::Back => 0x113,
        MouseButton::Forward => 0x114,
        MouseButton::ScrollUp
        | MouseButton::ScrollDown
        | MouseButton::ScrollLeft
        | MouseButton::ScrollRight => return None,
    })
}

impl EnigoScreen {
    pub(super) fn ensure_input_ready(&self) -> crate::ResultType {
        match &self.input {
            Ok(_) => Ok(()),
            Err(err) => Err(format!("no input into this Wayland desktop: {err}").into()),
        }
    }

    pub(super) fn key_sequence_result(&mut self, _sequence: &str) -> crate::ResultType {
        Err("text needs the keymap of the desktop, which only the caller knows".into())
    }
}

fn wheel(right: i32, up: i32) -> crate::ResultType {
    Ok(client::wheel(
        right.saturating_mul(NOTCH),
        up.saturating_mul(NOTCH),
    )?)
}

impl MouseControllable for EnigoScreen {
    fn mouse_move_to(&mut self, x: i32, y: i32) -> crate::ResultType {
        Ok(client::move_to(x, y)?)
    }

    fn mouse_move_relative(&mut self, x: i32, y: i32) -> crate::ResultType {
        Ok(client::move_by(x, y)?)
    }

    fn mouse_down(&mut self, button: MouseButton) -> crate::ResultType {
        match button_code(button) {
            Some(code) => Ok(client::key(code, true).map(drop)?),
            None => self.mouse_click(button),
        }
    }

    fn mouse_up(&mut self, button: MouseButton) -> crate::ResultType {
        match button_code(button) {
            Some(code) => Ok(client::key(code, false).map(drop)?),
            None => Ok(()),
        }
    }

    fn mouse_click(&mut self, button: MouseButton) -> crate::ResultType {
        match button {
            MouseButton::ScrollUp => wheel(0, 1),
            MouseButton::ScrollDown => wheel(0, -1),
            MouseButton::ScrollLeft => wheel(-1, 0),
            MouseButton::ScrollRight => wheel(1, 0),
            _ => {
                self.mouse_down(button)?;
                self.mouse_up(button)
            }
        }
    }

    // As with X11 and its buttons: positive is right and down.
    fn mouse_scroll_x(&mut self, length: i32) -> crate::ResultType {
        wheel(length, 0)
    }

    fn mouse_scroll_y(&mut self, length: i32) -> crate::ResultType {
        wheel(0, length.saturating_neg())
    }
}

impl KeyboardControllable for EnigoScreen {
    /// Only the keys that we hold down ourselves. Wayland tells nobody about the others.
    fn keyboard_state(&mut self) -> Result<KeyboardState, Box<dyn std::error::Error>> {
        self.ensure_input_ready()?;
        let lamps = client::lamps()?;
        let num_lock = if lamps & 1 != 0 {
            NumLockState::On
        } else {
            NumLockState::Off
        };
        Ok(KeyboardState::from_parts(
            MODIFIERS.map(client::is_down),
            lamps & 2 != 0,
            num_lock,
        ))
    }
}
