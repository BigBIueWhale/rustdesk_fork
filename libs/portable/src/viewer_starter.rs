//! `rustdesk-viewer.exe`: the viewer in a single file, for a computer that belongs to somebody else. Whoever opens it
//! needs no rights there, and nothing is installed.
//!
//! It puts the program into a folder of its own, runs it, and removes the folder. The program is not the installed one: it
//! can only control others, and keeps its settings in its memory (`rustdesk_viewer_main_args` in src/flutter.rs).

#![windows_subsystem = "windows"]

#[cfg(windows)]
mod decompress;
#[cfg(windows)]
mod own_folder;
#[cfg(windows)]
#[allow(dead_code)] // setup needs more of it
mod protection;
#[cfg(windows)]
#[allow(dead_code)] // the build uses the other half
mod viewer_package;
#[cfg(windows)]
use protection::has_reparse_point;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MESSAGEBOX_STYLE};

#[cfg(windows)]
static PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/viewer.bin"));

#[cfg(windows)]
fn main() {
    let code = run().unwrap_or_else(|err| {
        tell(&err, MB_ICONERROR);
        1
    });
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This program requires Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn run() -> Result<i32, String> {
    // First, because build.rs delay-loads the DLLs that Windows would otherwise look for beside this file.
    protection::search_system32_only()?;
    protection::refuse_dll_redirection()?;
    let files = viewer_package::read(PACKAGE)?;
    end_after_the_program();
    own_folder::remove_abandoned();
    let mut folder = own_folder::OwnFolder::create()?;
    for file in files {
        folder.add(file.path, &file.content()?)?;
    }
    // The program can keep its settings beside this file, if the user wants that (src/viewer_file.rs).
    if let Ok(file) = std::env::current_exe() {
        std::env::set_var("RUSTDESK_VIEWER_FILE", file);
    }
    let result = folder.run(viewer_package::PROGRAM, std::env::args_os().skip(1)).map_err(|err| explain(&err));
    let had_something = empty_clipboard();
    // Before the message, for which nobody may be there.
    drop(folder);
    if had_something && !windows_is_ending() {
        // He may just have copied it to take it along.
        tell("What was copied on the other computer has been removed from the clipboard.", MB_ICONINFORMATION);
    }
    result
}

/// At a log-off, a message would only be in the way.
#[cfg(windows)]
fn windows_is_ending() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// If the user logs off or Windows shuts down, the program ends first, and there is time to remove its folder. If the
/// program crashes, Windows makes no report of it, which could contain what was on the screen of the other computer. The
/// program inherits that.
#[cfg(windows)]
fn end_after_the_program() {
    use windows::Win32::System::{
        Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX},
        Threading::SetProcessShutdownParameters,
    };

    /// Other programs have 0x280, and the higher number goes first.
    const LATER: u32 = 0x180;
    const SHUTDOWN_NORETRY: u32 = 1;
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        SetProcessShutdownParameters(LATER, SHUTDOWN_NORETRY).ok();
    }
}

/// Removes what has come from the other computer. What the user has copied here stays. Returns whether there was something.
#[cfg(windows)]
fn empty_clipboard() -> bool {
    use windows::{
        core::w,
        Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
        },
    };

    // VIEWER_FILE_MARK in src/clipboard.rs
    let mark = unsafe { RegisterClipboardFormatW(w!("RustDesk Viewer")) };
    // Another program may have it open for a moment.
    for _ in 0..20 {
        unsafe {
            if mark == 0 || IsClipboardFormatAvailable(mark).is_err() {
                return false;
            }
            if OpenClipboard(None).is_ok() {
                let is_removed = IsClipboardFormatAvailable(mark).is_ok() && EmptyClipboard().is_ok();
                CloseClipboard().ok();
                return is_removed;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// On the computer of a company, rules often allow only programs from certain folders.
#[cfg(windows)]
fn explain(err: &std::io::Error) -> String {
    use windows::Win32::Foundation::{ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_ACCESS_DENIED, ERROR_VIRUS_INFECTED};

    /// ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION and its neighbours.
    const INTEGRITY: std::ops::RangeInclusive<u32> = 4550..=4556;
    let code = err.raw_os_error().map_or(0, |code| code as u32);
    let is_rule = [ERROR_ACCESS_DISABLED_BY_POLICY.0, ERROR_ACCESS_DENIED.0, ERROR_VIRUS_INFECTED.0].contains(&code);
    if is_rule || INTEGRITY.contains(&code) {
        return format!("This computer does not allow programs that are not installed. Nothing was left on it.\n\n{err}");
    }
    format!("The viewer cannot be started: {err}")
}

#[cfg(windows)]
fn tell(text: &str, icon: MESSAGEBOX_STYLE) {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK},
    };
    let text = text.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("RustDesk Viewer"), MB_OK | icon) };
}
