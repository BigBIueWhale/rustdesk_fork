//! What the service-owned server and the privacy cover process agree on.
//!
//! The server includes this file by path, so both sides always come from the same source revision.

/// The cover executable, installed beside the service executable.
pub const COVER_EXE: &str = "rustdesk-privacy-cover.exe";

/// Class of the hidden window that the cover's first thread creates once every screen is covered.
pub const READY_CLASS: &str = "RustDeskPrivacyCoverReady";

/// The server marks with it whatever it types and clicks for the viewer.
pub const INPUT_OF_VIEWER: u32 = 100;

/// First Windows build that can leave a window out of screen captures (version 2004).
pub const CAPTURE_EXCLUSION_BUILD: u32 = 19_041;

/// Title of the window that covers one screen. It names the whole rectangle, so that a cover of an
/// earlier resolution is never taken for the present one.
pub fn cover_title(left: i32, top: i32, width: i32, height: i32) -> String {
    format!("RustDeskPrivacyCover {left},{top} {width}x{height}")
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
    /// The user's own or the secure desktop could not be entered.
    DesktopUnavailable = 0x5250_0006,
    WindowFailed = 0x5250_0007,
    CaptureExclusionFailed = 0x5250_0008,
    BandUnavailable = 0x5250_0009,
    /// Windows of the cover's own band displaced it. Any program that may use that band can do so.
    Overlaid = 0x5250_000A,
    Unresponsive = 0x5250_000B,
    /// A trial with invisible covers succeeded.
    Probed = 0x5250_000C,
    /// Windows placed a window of another band above the cover.
    Outranked = 0x5250_000D,
    /// The desktop of another program, such as a password manager.
    VisitedDesktopFailed = 0x5250_000E,
    DesktopUnknown = 0x5250_000F,
}

impl CoverExit {
    const ALL: [Self; 15] = [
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
        Self::Unresponsive,
        Self::Probed,
        Self::Outranked,
        Self::VisitedDesktopFailed,
        Self::DesktopUnknown,
    ];

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|exit| exit.code() == code)
    }

    /// Whether a real cover that ends for this reason shows that this machine does not allow what a
    /// trial seemed to prove. What another program does says nothing about the machine: otherwise a
    /// person could withdraw the offer by opening and closing the On-Screen Keyboard.
    pub fn withdraws_offer(self) -> bool {
        matches!(
            self,
            Self::NotAuthorized
                | Self::DesktopUnavailable
                | Self::CaptureExclusionFailed
                | Self::BandUnavailable
                | Self::Outranked
        )
    }

    /// Text for the log and for the person who asked for privacy mode.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Stopped => "it was turned off",
            Self::EscapePressed => "Ctrl+P was pressed on the controlled computer",
            Self::EscapeUnavailable => "Windows does not report the keyboard of the controlled computer",
            Self::NotAuthorized => "it was not started by the installed service",
            Self::StartFailed => "the screens could not be covered in time",
            Self::DesktopUnavailable => "a Windows desktop could not be covered",
            Self::WindowFailed => "a cover window could not be created",
            Self::CaptureExclusionFailed => {
                "Windows did not leave the cover out of the captured picture"
            }
            Self::BandUnavailable => "Windows did not place the cover above system windows",
            Self::Overlaid => "other windows kept displacing the cover",
            Self::Unresponsive => "a part of the cover stopped responding",
            Self::Probed => "it was only a trial",
            Self::Outranked => "Windows kept another window above the cover",
            Self::VisitedDesktopFailed => "the desktop of another program could not be covered",
            Self::DesktopUnknown => "Windows did not say which desktop is on the screens",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cover_title, CoverExit};

    #[test]
    fn a_title_changes_with_the_position_and_with_the_resolution() {
        let title = cover_title(-1280, 0, 1280, 1024);
        assert_eq!(title, "RustDeskPrivacyCover -1280,0 1280x1024");
        assert_ne!(title, cover_title(-1280, 0, 1280, 800));
        assert_ne!(title, cover_title(0, 0, 1280, 1024));
    }

    #[test]
    fn only_a_failure_of_the_machine_withdraws_the_offer() {
        for exit in [
            CoverExit::CaptureExclusionFailed,
            CoverExit::BandUnavailable,
            CoverExit::DesktopUnavailable,
            CoverExit::Outranked,
        ] {
            assert!(exit.withdraws_offer(), "{exit:?}");
        }
        for exit in [
            CoverExit::Stopped,
            CoverExit::EscapePressed,
            CoverExit::EscapeUnavailable,
            CoverExit::Overlaid,
            CoverExit::VisitedDesktopFailed,
        ] {
            assert!(!exit.withdraws_offer(), "{exit:?}");
        }
    }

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
