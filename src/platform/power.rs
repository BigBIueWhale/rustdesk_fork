//! Keeps the computer awake during a session, and restarts it for a peer.

use hbb_common::{log, ResultType};

#[cfg(target_os = "linux")]
pub use linux::WakeLock;
#[cfg(target_os = "macos")]
pub use macos::WakeLock;

/// Restarts the computer without a question that nobody there could answer. It may wait for the system, so it runs
/// on a thread of its own.
pub fn restart_computer() {
    let restart = || match restart() {
        Ok(()) => log::info!("The computer restarts for the peer"),
        Err(error) => log::error!("The computer does not restart: {error}"),
    };
    if let Err(error) = std::thread::Builder::new()
        .name("rustdesk-restart".to_owned())
        .spawn(restart)
    {
        log::error!("The computer does not restart: {error}");
    }
}

#[cfg(target_os = "linux")]
use linux::restart;
#[cfg(target_os = "linux")]
pub(crate) use linux::session_bus;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use dbus::{
        arg::{AppendAll, OwnedFd, ReadAll},
        blocking::Connection,
        Error,
    };
    use hbb_common::{bail, libc};
    use std::{path::Path, process::Command, time::Duration};

    const PATIENCE: Duration = Duration::from_secs(3);
    /// For an answer that somebody has to give on the screen, which the peer sees.
    const PATIENCE_FOR_A_DIALOG: Duration = Duration::from_secs(120);
    const LOGIND: Service = Service(
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    );
    const SCREEN_SAVER: Service = Service(
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    );

    /// The name, the object and the interface of a D-Bus service.
    struct Service(&'static str, &'static str, &'static str);

    impl Service {
        fn call<R: ReadAll>(
            &self,
            bus: &Connection,
            patience: Duration,
            method: &str,
            arguments: impl AppendAll,
        ) -> Result<R, Error> {
            bus.with_proxy(self.0, self.1, patience)
                .method_call(self.2, method, arguments)
        }
    }

    /// The bus of the desktop, if there is one. Without this question libdbus would start a new bus.
    pub(crate) fn session_bus() -> Option<Connection> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && !Path::new(&runtime).join("bus").exists()
        {
            return None;
        }
        Connection::new_session()
            .map_err(|error| log::info!("There is no session bus: {error}"))
            .ok()
    }

    /// Each half works without the other: a login screen has no screen saver, and not every system has logind.
    pub struct WakeLock {
        /// Ends with this connection.
        screen: Option<(Connection, u32)>,
        /// Ends when this descriptor is closed.
        _system: Option<OwnedFd>,
    }

    impl WakeLock {
        pub fn new(display: bool, idle: bool, sleep: bool) -> Self {
            let (name, reason) = (crate::get_app_name(), "Remote session");
            let screen = display.then(session_bus).flatten().and_then(|bus| {
                let request = (name.as_str(), reason);
                match SCREEN_SAVER.call::<(u32,)>(&bus, PATIENCE, "Inhibit", request) {
                    Ok((cookie,)) => Some((bus, cookie)),
                    Err(error) => {
                        log::info!("The screen saver is not held off: {error}");
                        None
                    }
                }
            });
            let what: Vec<_> = [(idle, "idle"), (sleep, "sleep")]
                .into_iter()
                .filter_map(|(wanted, what)| wanted.then_some(what))
                .collect();
            let system = if what.is_empty() {
                None
            } else {
                let request = (what.join(":"), name.as_str(), reason, "block");
                Connection::new_system()
                    .and_then(|bus| LOGIND.call::<(OwnedFd,)>(&bus, PATIENCE, "Inhibit", request))
                    .map(|(descriptor,)| descriptor)
                    .map_err(|error| log::info!("logind does not keep the computer awake: {error}"))
                    .ok()
            };
            WakeLock {
                screen,
                _system: system,
            }
        }
    }

    impl Drop for WakeLock {
        fn drop(&mut self) {
            if let Some((bus, cookie)) = self.screen.take() {
                // The desktop may have ended before.
                let released = SCREEN_SAVER.call::<()>(&bus, PATIENCE, "UnInhibit", (cookie,));
                if let Err(error) = released {
                    log::info!("The screen saver was not released by its own call: {error}");
                }
            }
        }
    }

    pub(super) fn restart() -> ResultType<()> {
        // Only root can restart the computer while a program holds that up.
        if crate::platform::linux::ask_restart()? {
            return Ok(());
        }
        // logind ends the programs and unmounts the drives. `true` lets it ask for a password on the screen, which
        // the peer sees and can answer, when the rules of the system demand one.
        let logind = Connection::new_system()
            .and_then(|bus| LOGIND.call::<()>(&bus, PATIENCE_FOR_A_DIALOG, "Reboot", (true,)));
        let Err(error) = logind else {
            return Ok(());
        };
        log::warn!("logind does not restart the computer: {error}");
        if let Some(bus) = session_bus() {
            let gnome = Service(
                "org.gnome.SessionManager",
                "/org/gnome/SessionManager",
                "org.gnome.SessionManager",
            );
            let kde = Service("org.kde.ksmserver", "/KSMServer", "org.kde.KSMServerInterface");
            let xfce = Service(
                "org.xfce.SessionManager",
                "/org/xfce/SessionManager",
                "org.xfce.Session.Manager",
            );
            // GNOME answers when its question is closed.
            if gnome.call::<()>(&bus, PATIENCE_FOR_A_DIALOG, "Reboot", ()).is_ok()
                // No question, restart, now.
                || kde.call::<()>(&bus, PATIENCE, "logout", (0, 1, 2)).is_ok()
                || xfce.call::<()>(&bus, PATIENCE, "Restart", (true,)).is_ok()
            {
                return Ok(());
            }
        }
        for program in ["/sbin/shutdown", "/usr/sbin/shutdown"] {
            if let Ok(output) = Command::new(program).args(["-r", "now"]).output() {
                if output.status.success() {
                    return Ok(());
                }
            }
        }
        // Without any of them, only the kernel is left, and it obeys root alone.
        unsafe {
            libc::sync();
            libc::reboot(libc::RB_AUTOBOOT);
        }
        bail!("no way to restart it: {}", std::io::Error::last_os_error());
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_computer_without_a_bus_still_gets_its_session() {
            // The sandbox of the tests has neither bus. Elsewhere this only takes and releases the lock.
            let begin = std::time::Instant::now();
            drop(WakeLock::new(true, true, false));
            assert!(begin.elapsed() < 4 * PATIENCE);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use core_foundation::{
        base::TCFType,
        string::{CFString, CFStringRef},
    };
    use hbb_common::bail;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(
            kind: CFStringRef,
            level: u32,
            name: CFStringRef,
            id: *mut u32,
        ) -> std::os::raw::c_int;
        fn IOPMAssertionRelease(id: u32) -> std::os::raw::c_int;
    }

    /// One request to the power management. `pmset -g assertions` shows it.
    struct Assertion(u32);

    impl Assertion {
        fn new(kind: &'static str) -> ResultType<Self> {
            const LEVEL_ON: u32 = 255;
            let (kind, name) = (CFString::from_static_string(kind), CFString::new("Remote session"));
            let mut id = 0;
            let status = unsafe {
                IOPMAssertionCreateWithName(
                    kind.as_concrete_TypeRef(),
                    LEVEL_ON,
                    name.as_concrete_TypeRef(),
                    &mut id,
                )
            };
            if status != 0 {
                bail!("macOS does not keep the computer awake: {status:#x}");
            }
            Ok(Self(id))
        }
    }

    impl Drop for Assertion {
        fn drop(&mut self) {
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }

    pub struct WakeLock {
        display: Option<Assertion>,
        _system: Vec<Assertion>,
    }

    impl WakeLock {
        pub fn new(display: bool, idle: bool, sleep: bool) -> Self {
            let system = [(idle, "PreventUserIdleSystemSleep"), (sleep, "PreventSystemSleep")]
                .into_iter()
                .filter(|(wanted, _)| *wanted)
                .filter_map(|(_, kind)| {
                    Assertion::new(kind).map_err(|error| log::error!("{error}")).ok()
                })
                .collect();
            let mut lock = Self {
                display: None,
                _system: system,
            };
            if let Err(error) = lock.set_display(display) {
                log::error!("{error}");
            }
            lock
        }

        pub fn set_display(&mut self, display: bool) -> ResultType<()> {
            if !display {
                self.display = None;
            } else if self.display.is_none() {
                self.display = Some(Assertion::new("PreventUserIdleDisplaySleep")?);
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "macos")]
fn restart() -> ResultType<()> {
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "tell application \"System Events\" to restart"])
        .output()?;
    if !output.status.success() {
        hbb_common::bail!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

#[cfg(windows)]
fn restart() -> ResultType<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
            SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        },
        System::{
            Shutdown::{
                ExitWindowsEx, EWX_FORCE, EWX_FORCEIFHUNG, EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED,
                SHTDN_REASON_MAJOR_OPERATINGSYSTEM, SHTDN_REASON_MINOR_UPGRADE,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    unsafe {
        let mut privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Attributes: SE_PRIVILEGE_ENABLED,
                ..Default::default()
            }],
        };
        LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut privileges.Privileges[0].Luid)?;
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        // It also succeeds when the account lacks the privilege. Then the restart is refused below.
        let adjusted = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        CloseHandle(token).ok();
        adjusted?;
        ExitWindowsEx(
            EWX_REBOOT | EWX_FORCE | EWX_FORCEIFHUNG,
            SHTDN_REASON_MAJOR_OPERATINGSYSTEM
                | SHTDN_REASON_MINOR_UPGRADE
                | SHTDN_REASON_FLAG_PLANNED,
        )?;
    }
    Ok(())
}
