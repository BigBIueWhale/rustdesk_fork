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
use windows::{
    core::PCWSTR,
    Win32::{
        System::ErrorReporting::{WerAddExcludedApplication, WerRemoveExcludedApplication},
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MESSAGEBOX_STYLE},
    },
};

#[cfg(windows)]
static PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/viewer.bin"));

#[cfg(windows)]
fn main() {
    // Nothing may come before these two. build.rs delay-loads the DLLs that Windows would otherwise look for beside this
    // file, and each window makes Windows load more of them.
    let Ok(dlls) = system_dlls::Only::from_here_on() else {
        std::process::exit(1);
    };
    if let Err(err) = protection::refuse_dll_redirection() {
        tell(dlls, &err, MB_ICONERROR);
        std::process::exit(1);
    }
    let code = beside_a_window(dlls, move || {
        run(dlls).unwrap_or_else(|err| {
            if !windows_is_ending() {
                tell(dlls, &err, MB_ICONERROR);
            }
            1
        })
    });
    std::process::exit(code);
}

#[cfg(windows)]
mod system_dlls {
    /// The proof that Windows takes DLLs only from its own folder. Whoever opens a window asks for it, and there is no
    /// other way to get one. So the compiler refuses a window that comes too early.
    #[derive(Clone, Copy)]
    pub(crate) struct Only(());

    impl Only {
        pub(crate) fn from_here_on() -> Result<Self, String> {
            crate::protection::search_system32_only().map(Self)
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This program requires Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn run(dlls: system_dlls::Only) -> Result<i32, String> {
    let files = viewer_package::read(PACKAGE)?;
    end_after_the_program();
    let account = own_folder::Account::of_this_process()?;
    own_folder::remove_abandoned(&account);
    let mut folder = own_folder::OwnFolder::create(&account)?;
    for file in files {
        folder.add(file.path, &file.content()?)?;
    }
    // The program can keep its settings beside this file, if the user wants that (src/viewer_file.rs).
    if let Ok(file) = std::env::current_exe() {
        std::env::set_var("RUSTDESK_VIEWER_FILE", file);
    }
    // In spite of the error mode, Windows makes a report if a program ends itself because it has noticed damage. This leaves
    // the name of the program in the settings of the account until the end.
    let name = viewer_package::PROGRAM.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let name = PCWSTR(name.as_ptr());
    unsafe { WerAddExcludedApplication(name, false) }.ok();
    let result = folder.run(viewer_package::PROGRAM, std::env::args_os().skip(1)).map_err(|err| explain(&err));
    unsafe { WerRemoveExcludedApplication(name, false) }.ok();
    let was_just_copied = empty_clipboard();
    // Before the message, for which nobody may be there.
    drop(folder);
    if was_just_copied && !windows_is_ending() {
        // He may have copied it to take it along. What is older was mostly there when he connected, and he does not miss it.
        tell(dlls, "What you copied in the viewer or on the other computer has been removed from the clipboard.", MB_ICONINFORMATION);
    }
    result
}

/// At a log-off, a message would only be in the way.
#[cfg(windows)]
fn windows_is_ending() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Does the work in another thread. Windows ends a program without a window at once when the user logs off, but lets one with
/// a window finish.
#[cfg(windows)]
fn beside_a_window(_: system_dlls::Only, work: impl FnOnce() -> i32 + Send + 'static) -> i32 {
    use std::{
        sync::{Condvar, Mutex},
        time::Duration,
    };
    use windows::{
        core::w,
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostThreadMessageW, RegisterClassW, MSG,
                WM_ENDSESSION, WM_QUIT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    };

    static CODE: Mutex<Option<i32>> = Mutex::new(None);
    static IS_DONE: Condvar = Condvar::new();

    extern "system" fn hear(window: HWND, message: u32, first: WPARAM, second: LPARAM) -> LRESULT {
        if message == WM_ENDSESSION && first.0 != 0 {
            // The program has ended before, see `end_after_the_program`. After this returns, Windows ends this one.
            if let Ok(code) = CODE.lock() {
                let _ = IS_DONE.wait_timeout_while(code, Duration::from_secs(4), |code| code.is_none());
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(window, message, first, second) }
    }

    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(hear), lpszClassName: w!("RustDeskViewerStarter"), ..Default::default() };
        let instance = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        RegisterClassW(&WNDCLASSW { hInstance: instance, ..class });
        // It is never shown. One that is only for messages would not hear of a log-off. Without it, all else works.
        let (style, title) = (WS_POPUP, w!("RustDesk Viewer"));
        let _window = CreateWindowExW(
            WS_EX_TOOLWINDOW, class.lpszClassName, title, style, 0, 0, 0, 0, None, None, Some(instance), None,
        );
        let this = GetCurrentThreadId();
        let worker = std::thread::spawn(move || {
            let code = work();
            if let Ok(mut done) = CODE.lock() {
                *done = Some(code);
            }
            IS_DONE.notify_all();
            PostThreadMessageW(this, WM_QUIT, WPARAM(0), LPARAM(0)).ok();
            code
        });
        let mut message = MSG::default();
        while !worker.is_finished() && GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        worker.join().unwrap_or(1)
    }
}

/// If the user logs off or Windows shuts down, the program ends first, and there is time to remove its folder. If the
/// program crashes, Windows makes no report of it, which could contain what was on the screen of the other computer. The
/// program inherits that. See `run` for what this does not cover.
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

/// Removes what has come from the other computer. What the user has copied here stays. Returns whether something is gone that was
/// copied in the last minute, or nobody knows when.
#[cfg(windows)]
fn empty_clipboard() -> bool {
    use windows::{
        core::w,
        Win32::System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
            },
            SystemInformation::GetTickCount64,
        },
    };

    // viewer_file_mark and COPIED_FORMAT in src/clipboard.rs
    let (mark, copied) =
        unsafe { (RegisterClipboardFormatW(w!("RustDesk Viewer")), RegisterClipboardFormatW(w!("dyn.com.rustdesk.copied"))) };
    // Another program may have it open for a moment.
    for _ in 0..20 {
        unsafe {
            if mark == 0 || IsClipboardFormatAvailable(mark).is_err() {
                return false;
            }
            if OpenClipboard(None).is_ok() {
                let is_new = was_just_copied(&content_of_open_clipboard(copied), GetTickCount64());
                let is_removed = IsClipboardFormatAvailable(mark).is_ok() && EmptyClipboard().is_ok();
                CloseClipboard().ok();
                return is_removed && is_new;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// At most the first bytes, or nothing.
#[cfg(windows)]
unsafe fn content_of_open_clipboard(format: u32) -> Vec<u8> {
    use windows::Win32::{
        Foundation::HGLOBAL,
        System::{
            DataExchange::GetClipboardData,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        },
    };

    let Ok(data) = GetClipboardData(format) else { return Vec::new() };
    let data = HGLOBAL(data.0);
    let start = GlobalLock(data).cast::<u8>();
    if start.is_null() {
        return Vec::new();
    }
    let content = std::slice::from_raw_parts(start, GlobalSize(data).min(64)).to_vec();
    GlobalUnlock(data).ok();
    content
}

/// `mark` begins with the time of the copy, in milliseconds since this computer was started, like `now`.
#[cfg(windows)]
fn was_just_copied(mark: &[u8], now: u64) -> bool {
    let Some(time) = mark.get(..8).and_then(|time| time.try_into().ok()).map(i64::from_le_bytes) else { return true };
    i64::try_from(now).map_or(true, |now| now.saturating_sub(time) < 60_000)
}

#[cfg(all(test, windows))]
mod tests {
    use super::was_just_copied;

    #[test]
    fn only_what_was_just_copied_is_worth_a_note() {
        let mark = |time: i64| [time.to_le_bytes(), i64::MAX.to_le_bytes()].concat();
        assert!(was_just_copied(&mark(1_000_000), 1_059_999));
        assert!(!was_just_copied(&mark(1_000_000), 1_060_000));
        // It was copied before this computer was started, or its clocks differ by some milliseconds.
        assert!(!was_just_copied(&mark(-5_000_000), 1_000));
        assert!(was_just_copied(&mark(1_010), 1_000));
        assert!(was_just_copied(&[], 1_000_000));
    }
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
fn tell(_: system_dlls::Only, text: &str, icon: MESSAGEBOX_STYLE) {
    use windows::{
        core::w,
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, MessageBoxW, MB_OK, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        },
    };
    let text = text.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let title = w!("RustDesk Viewer");
    unsafe {
        // When the viewer has closed its last window, Windows brings that of another program forward, and the message would open
        // behind it. Windows ignores MB_TOPMOST and MB_SETFOREGROUND from a program in the background. But a message is above
        // everything if its owner is, and this one is never shown. The other program keeps the keyboard.
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let owner = CreateWindowExW(style, w!("STATIC"), title, WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok();
        MessageBoxW(owner, PCWSTR(text.as_ptr()), title, MB_OK | icon);
        if let Some(owner) = owner {
            DestroyWindow(owner).ok();
        }
    }
}
