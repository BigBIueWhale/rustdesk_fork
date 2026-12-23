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
static PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/viewer.bin"));

#[cfg(windows)]
fn main() {
    let code = run().unwrap_or_else(|err| {
        tell(&err);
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
    own_folder::remove_abandoned();
    let mut folder = own_folder::OwnFolder::create()?;
    for file in files {
        folder.add(file.path, &file.content()?)?;
    }
    folder.run(viewer_package::PROGRAM, std::env::args_os().skip(1)).map_err(|err| explain(&err))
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
fn tell(text: &str) {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    };
    let text = text.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("RustDesk Viewer"), MB_OK | MB_ICONERROR) };
}
