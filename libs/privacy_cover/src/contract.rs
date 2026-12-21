//! What the service-owned server and the privacy cover process agree on.
//!
//! The server includes this file by path, so both sides always come from the same source revision.

/// The cover executable, installed beside the service executable.
pub const COVER_EXE: &str = "rustdesk-privacy-cover.exe";

/// Class of the hidden window that the cover's first thread creates once every screen is covered.
pub const READY_CLASS: &str = "RustDeskPrivacyCoverReady";

/// First Windows build that can leave a window out of screen captures (version 2004).
pub const CAPTURE_EXCLUSION_BUILD: u32 = 19_041;

/// Title of the window that covers the screen whose top left corner is at `left`, `top`.
pub fn cover_title(left: i32, top: i32) -> String {
    format!("RustDeskPrivacyCover {left},{top}")
}

/// Why the cover process ended. The screens are visible again after every one of these.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum CoverExit {
    /// The server ended it.
    Stopped = 0x5250_0001,
    EscapePressed = 0x5250_0002,
    EscapeUnavailable = 0x5250_0003,
    NotAuthorized = 0x5250_0004,
    StartFailed = 0x5250_0005,
    DesktopUnavailable = 0x5250_0006,
    WindowFailed = 0x5250_0007,
    CaptureExclusionFailed = 0x5250_0008,
    BandUnavailable = 0x5250_0009,
    Overlaid = 0x5250_000A,
}

impl CoverExit {
    const ALL: [Self; 10] = [
        Self::Stopped,
        Self::EscapePressed,
        Self::EscapeUnavailable,
        Self::NotAuthorized,
        Self::StartFailed,
        Self::DesktopUnavailable,
        Self::WindowFailed,
        Self::CaptureExclusionFailed,
        Self::BandUnavailable,
        Self::Overlaid,
    ];

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|exit| exit.code() == code)
    }

    /// Text for the log and for the person who asked for privacy mode.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Stopped => "it was turned off",
            Self::EscapePressed => "Ctrl+P was pressed on the controlled computer",
            Self::EscapeUnavailable => "another program has reserved Ctrl+P",
            Self::NotAuthorized => "it was not started by the installed service",
            Self::StartFailed => "the screens could not be covered in time",
            Self::DesktopUnavailable => "a Windows desktop could not be covered",
            Self::WindowFailed => "a cover window could not be created",
            Self::CaptureExclusionFailed => {
                "Windows did not leave the cover out of the captured picture"
            }
            Self::BandUnavailable => "Windows did not place the cover above system windows",
            Self::Overlaid => "another window stayed above the cover",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CoverExit;

    #[test]
    fn every_reason_survives_the_exit_code_and_nothing_else_does() {
        for exit in CoverExit::ALL {
            assert_eq!(CoverExit::from_code(exit.code()), Some(exit));
        }
        // Success, Task Manager's "End task", STILL_ACTIVE and an abort are not reasons.
        for code in [0, 1, 259, 0xC000_0409] {
            assert_eq!(CoverExit::from_code(code), None);
        }
    }
}
