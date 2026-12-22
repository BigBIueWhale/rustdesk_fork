//! Real focus setup and established I/O: paused server, retirement, same-owner retry.
extern crate self as hbb_common;
pub extern crate libc;
mod platform {
    #[path = "/source/libs/hbb_common/src/platform/x11_display.rs"]
    pub mod x11_display;
}
#[path = "/source/src/platform/linux/native_context.rs"]
mod native_context;
#[path = "/source/src/platform/linux/window_focus.rs"]
mod window_focus;
use std::{io::{Read, Write}, time::{Duration, Instant}};
use window_focus::{FocusError, WindowFocus};

extern "C" {
    fn focus_fixture_init();
    fn focus_fixture_case(mode: u32);
    fn focus_fixture_balanced();
    fn focus_fixture_close();
    fn focus_fixture_backpressure();
}
fn descriptors() -> usize { std::fs::read_dir("/proc/self/fd").unwrap().count() }
fn threads() -> usize { std::fs::read_dir("/proc/self/task").unwrap().count() }
/// A thread that has been joined leaves /proc a moment later.
fn assert_threads(expected: usize) {
    let until = Instant::now() + Duration::from_secs(1);
    while threads() != expected && Instant::now() < until { std::thread::sleep(Duration::from_millis(1)); }
    assert_eq!(threads(), expected);
}
fn token(expected: u8) {
    let mut token = [0];
    std::io::stdin().read_exact(&mut token).unwrap();
    assert_eq!(token[0], expected);
}
fn marker(line: &str) {
    println!("{line}");
    std::io::stdout().flush().unwrap();
}
fn main() {
    let scenario = std::env::args().nth(1).unwrap();
    if scenario == "auth-file-refuse" {
        let baseline = descriptors();
        let baseline_threads = threads();
        let mut focus = WindowFocus::default();
        let began = Instant::now();
        let result = focus.center();
        let elapsed = began.elapsed();
        assert!(matches!(result, Err(FocusError::InvalidAuthentication | FocusError::Transport(_))), "{result:?}");
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        std::env::set_var("XAUTHORITY", std::env::args_os().nth(2).unwrap());
        unsafe { focus_fixture_init(); focus_fixture_case(1); }
        assert_eq!(focus.center().unwrap(), Some((164, 92)));
        assert_eq!(descriptors(), baseline + 3);
        assert_threads(baseline_threads + 1);
        drop(focus);
        unsafe { focus_fixture_close(); focus_fixture_balanced(); }
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        return;
    }
    if scenario.starts_with("auth-") {
        let admitted = scenario == "auth-valid";
        let baseline = descriptors();
        let baseline_threads = threads();
        if admitted { unsafe { focus_fixture_init(); focus_fixture_case(1); } }
        let mut focus = WindowFocus::default();
        let result = focus.center();
        if admitted {
            assert_eq!(result.unwrap(), Some((164, 92)));
            assert_eq!(descriptors(), baseline + 3);
            assert_threads(baseline_threads + 1);
        } else {
            assert!(matches!(result, Err(FocusError::Connection(error)) if error != 0), "{result:?}");
            assert_eq!(descriptors(), baseline);
            assert_threads(baseline_threads);
        }
        drop(focus);
        if admitted { unsafe { focus_fixture_close(); focus_fixture_balanced(); } }
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        return;
    }
    if scenario == "route" {
        let baseline = descriptors();
        let baseline_threads = threads();
        std::env::set_var("DISPLAY", ":97");
        let mut focus = WindowFocus::default();
        let result = focus.center();
        assert!(matches!(result, Err(FocusError::Connection(error)) if error != 0), "{result:?}");
        drop(focus);
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        return;
    }
    if scenario == "constructor" {
        let baseline = descriptors();
        let baseline_threads = threads();
        std::env::set_var("DISPLAY", ":98");
        unsafe { focus_fixture_init(); focus_fixture_case(1); }
        let mut focus = WindowFocus::default();
        assert_eq!(descriptors(), baseline + 1);
        assert_threads(baseline_threads);
        marker("ready");
        token(b'C');
        marker("waiting");
        let began = Instant::now();
        let result = focus.center();
        let elapsed = began.elapsed();
        assert!(matches!(result, Err(FocusError::Deadline)), "{result:?}");
        assert!(elapsed >= Duration::from_millis(90) && elapsed < Duration::from_secs(1), "{elapsed:?}");
        assert_eq!(descriptors(), baseline + 1);
        assert_threads(baseline_threads);
        unsafe { focus_fixture_balanced(); }
        marker("given up");
        token(b'R');
        assert_eq!(focus.center().unwrap(), Some((164, 92)));
        assert_eq!(descriptors(), baseline + 3);
        assert_threads(baseline_threads + 1);
        drop(focus);
        unsafe { focus_fixture_close(); focus_fixture_balanced(); }
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        return;
    }
    assert!(matches!(scenario.as_str(), "stalled" | "dead" | "fragmented" | "backpressure"));
    let baseline = descriptors();
    let baseline_threads = threads();
    std::env::set_var("DISPLAY", ":98");
    unsafe { focus_fixture_init(); focus_fixture_case(1); }
    if scenario == "fragmented" { std::env::set_var("DISPLAY", ":99"); }
    let mut focus = WindowFocus::default();
    assert_eq!(focus.center().unwrap(), Some((164, 92)));
    unsafe { focus_fixture_close(); }
    assert_eq!(descriptors(), baseline + 2);
    assert_threads(baseline_threads + 1);
    marker("ready");
    token(match scenario.as_str() { "stalled" => b'T', "dead" => b'D', "backpressure" => b'B', _ => b'F' });
    if scenario == "backpressure" { unsafe { focus_fixture_backpressure(); } }
    marker("waiting");
    let began = Instant::now();
    let result = focus.center();
    let elapsed = began.elapsed();
    {
        if scenario != "dead" {
            assert!(matches!(result, Err(FocusError::Deadline)), "{result:?}");
            assert!(elapsed >= Duration::from_millis(90) && elapsed < Duration::from_secs(1), "{elapsed:?}");
        } else {
            assert!(matches!(result, Err(FocusError::Connection(error)) if error != 0), "{result:?}");
            assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        }
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
        unsafe { focus_fixture_balanced(); }
        marker("given up");
        token(b'R');
        std::env::set_var("DISPLAY", ":98");
        unsafe { focus_fixture_init(); focus_fixture_case(1); }
        if scenario == "fragmented" { std::env::set_var("DISPLAY", ":99"); }
        assert_eq!(focus.center().unwrap(), Some((164, 92)));
        assert_eq!(descriptors(), baseline + 3);
        assert_threads(baseline_threads + 1);
        drop(focus);
        unsafe { focus_fixture_close(); focus_fixture_balanced(); }
        assert_eq!(descriptors(), baseline);
        assert_threads(baseline_threads);
    }
}
