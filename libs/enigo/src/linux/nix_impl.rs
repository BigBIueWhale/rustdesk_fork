use super::{screen::EnigoScreen, xdo::EnigoXdo};
use crate::{KeyboardState, KeyboardControllable, MouseButton, MouseControllable};

/// Linux input: through the owned XDO backend on X11, through the kernel on Wayland.
pub enum Enigo {
    /// A desktop of X11.
    X11(EnigoXdo),
    /// A desktop of Wayland.
    Wayland(EnigoScreen),
}

macro_rules! backend {
    ($self:ident, $backend:ident => $action:expr) => {
        match $self {
            Enigo::X11($backend) => $action,
            Enigo::Wayland($backend) => $action,
        }
    };
}

impl Default for Enigo {
    fn default() -> Self {
        if rustdesk_screen::client::is_connected() {
            Self::Wayland(Default::default())
        } else {
            Self::X11(Default::default())
        }
    }
}

impl Enigo {
    /// Checks ordinary input admission without submitting native requests.
    /// Pending text cleanup refuses admission; release-only mouse cleanup remains available.
    pub fn ensure_input_ready(&self) -> crate::ResultType {
        backend!(self, backend => backend.ensure_input_ready())
    }

    /// Types text and returns the injector's synchronous submission status.
    pub fn key_sequence_result(&mut self, sequence: &str) -> crate::ResultType {
        backend!(self, backend => backend.key_sequence_result(sequence))
    }
}

impl MouseControllable for Enigo {
    fn mouse_move_to(&mut self, x: i32, y: i32) -> crate::ResultType {
        backend!(self, backend => backend.mouse_move_to(x, y))
    }
    fn mouse_move_relative(&mut self, x: i32, y: i32) -> crate::ResultType {
        backend!(self, backend => backend.mouse_move_relative(x, y))
    }
    fn mouse_down(&mut self, button: MouseButton) -> crate::ResultType {
        backend!(self, backend => backend.mouse_down(button))
    }
    fn mouse_up(&mut self, button: MouseButton) -> crate::ResultType {
        backend!(self, backend => backend.mouse_up(button))
    }
    fn mouse_click(&mut self, button: MouseButton) -> crate::ResultType {
        backend!(self, backend => backend.mouse_click(button))
    }
    fn mouse_scroll_x(&mut self, length: i32) -> crate::ResultType {
        backend!(self, backend => backend.mouse_scroll_x(length))
    }
    fn mouse_scroll_y(&mut self, length: i32) -> crate::ResultType {
        backend!(self, backend => backend.mouse_scroll_y(length))
    }
}

impl KeyboardControllable for Enigo {
    fn keyboard_state(&mut self) -> Result<KeyboardState, Box<dyn std::error::Error>> {
        backend!(self, backend => backend.keyboard_state())
    }
}
