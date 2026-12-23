//! The program inside `rustdesk-viewer.exe`, the viewer in a single file for a computer that belongs to somebody else.
//! It can only control others. Everything that it knows lies in its memory (`keep_nothing` in `hbb_common`), and it has
//! nothing to do with a RustDesk that is installed there.
//!
//! The user can ask it to keep the addresses and settings in a folder beside the file, on his own stick.
//!
//! Only its own small starter, `rustdesk-viewer.exe` in flutter/windows/runner, begins here. No argument of the installed
//! program leads to this place.

use hbb_common::{bail, config, ResultType};

const NAME: &str = "RustDesk Viewer";

/// Comes before anything else in the process. Without arguments the main window opens, or else a window for one
/// computer, for example with `--connect 192.0.2.10`. Returns the arguments for the interface.
pub(crate) fn begin(arguments: Vec<String>) -> ResultType<Vec<String>> {
    let link = crate::core_main::connection_link(arguments.iter().cloned());
    if !arguments.is_empty() && (arguments.len() != 2 || link.is_none()) {
        bail!("RustDesk Viewer knows no such command. Open it without one, or for example with: --connect 192.0.2.10");
    }
    config::keep_nothing()?;
    #[cfg(windows)]
    end_quietly_after_a_panic();
    // For the windows, and for everything that has a name in this computer, so that nothing meets the installed program.
    *config::APP_NAME.write().unwrap() = NAME.to_owned();
    config::HARD_SETTINGS.write().unwrap().insert("conn-type".to_owned(), "outgoing".to_owned());
    if let Some(file) = std::env::var_os("RUSTDESK_VIEWER_FILE") {
        // With a computer in the arguments, the start page stays hidden, which would say that settings are kept.
        config::look_beside(std::path::Path::new(&file), arguments.is_empty());
    }
    Ok(arguments)
}

/// Rust would end the process in a way of which Windows makes a report, with what is in the memory.
#[cfg(windows)]
fn end_quietly_after_a_panic() {
    use winapi::um::processthreadsapi::{GetCurrentProcess, TerminateProcess};

    std::panic::set_hook(Box::new(|_| unsafe {
        TerminateProcess(GetCurrentProcess(), 101);
    }));
}

#[cfg(windows)]
pub(crate) fn tell(text: &str) {
    use crate::platform::wide_string;
    use winapi::um::winuser::{MessageBoxW, MB_ICONERROR, MB_OK};

    unsafe { MessageBoxW(std::ptr::null_mut(), wide_string(text).as_ptr(), wide_string(NAME).as_ptr(), MB_OK | MB_ICONERROR) };
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_only_controls_others() {
        const NAME_OF_TEST: &str = "viewer_file::tests::the_viewer_only_controls_others";
        const INSIDE: &str = "RUSTDESK_VIEWER_FILE_TEST";
        if std::env::var_os(INSIDE).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([NAME_OF_TEST, "--exact", "--color", "never", "--test-threads=1", "--nocapture"])
                .env(INSIDE, "")
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }
        let begin = |arguments: &[&str]| super::begin(arguments.iter().map(|&argument| argument.to_owned()).collect());
        for refused in [
            &["--server"][..], &["--service"], &["--install-service"], &["--password", "a password"], &["--cm"], &["--connect"],
            &["--connect", "192.0.2.10", "--server"], &["--administrator-window"], &["multi_window", "1", "{}"], &["192.0.2.10"],
        ] {
            assert!(begin(refused).is_err(), "{refused:?}");
        }
        assert!(!config::keeps_nothing());

        assert_eq!(begin(&["--connect", "192.0.2.10"]).unwrap(), ["--connect", "192.0.2.10"]);
        assert!(begin(&[]).unwrap().is_empty());
        assert!(config::keeps_nothing() && config::is_outgoing_only());
        assert_eq!(crate::get_app_name(), "RustDesk Viewer");
        // It has the defaults and the texts of the ordinary program. A link must not contain a space.
        assert!(!crate::common::is_custom_client() && crate::is_rustdesk());
        assert_eq!(crate::get_uri_prefix(), "rustdesk-viewer://");
    }
}
