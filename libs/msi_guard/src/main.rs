//! Windows Installer runs a step of the package through this one (res/msi/Package/Package.wxs). The installer waits for a
//! program without an end, and meanwhile the service is stopped, so nobody reaches the computer. This one ends the program
//! and everything that it has started after a limit, whatever the installed version is and does. It comes with the package
//! that is being installed, so it rests on no program that is there already.
//!
//!     rustdesk-msi-guard PROGRAM [ARGUMENT...]
//!
//! Returns the exit code of the program, or 1460 (ERROR_TIMEOUT) if it had to be ended.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod guard;

#[cfg(windows)]
fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let code = arguments.next().map_or(1, |program| guard::run(program.as_ref(), arguments.collect(), guard::LIMIT));
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The guard of the package runs only on Windows.");
    std::process::exit(1);
}
