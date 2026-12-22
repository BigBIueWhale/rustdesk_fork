//! Covers the screens of a controlled Windows machine while privacy mode is on.
//!
//! The process is the cover: the service-owned server starts it to blank the screens and ends it to
//! show them again, and Windows removes the windows of an ended process. It takes no arguments, reads
//! no files and accepts no requests. The server starts it on a copy of its own LocalSystem token,
//! without privileges and with the UIAccess flag, which lets its topmost windows stay above the Start
//! menu, notifications and every other system window. Started hidden, it only tries with invisible
//! windows whether all of this works on this machine.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[allow(dead_code)]
mod contract;
#[cfg(windows)]
mod cover;
#[cfg_attr(not(windows), allow(dead_code))]
mod plan;

#[cfg(windows)]
fn main() {
    cover::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The privacy cover runs only on Windows.");
    std::process::exit(1);
}
