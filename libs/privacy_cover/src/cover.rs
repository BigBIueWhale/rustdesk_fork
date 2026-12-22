use crate::contract::{
    cover_title, CoverExit, CAPTURE_EXCLUSION_BUILD, INPUT_OF_VIEWER, READY_CLASS,
};
use crate::plan::{
    judge_above, needs_visiting_cover, reconcile, same_desktop, Above, Key, Listener, Rect, Tally,
    WayOut, HIGHEST_BAND, STANDING_DESKTOPS,
};
use std::{
    cell::{Cell, RefCell},
    io, mem,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use winapi::{
    ctypes::c_int,
    shared::{
        minwindef::{BOOL, DWORD, FALSE, HINSTANCE, LPARAM, LRESULT, TRUE, UINT, WPARAM},
        windef::{HBRUSH, HDC, HMONITOR, HWND, LPRECT, RECT},
        winerror::S_OK,
    },
    um::{
        dwmapi::{
            DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXCLUDED_FROM_PEEK,
        },
        handleapi::CloseHandle,
        libloaderapi::{
            GetModuleHandleW, GetProcAddress, SetDefaultDllDirectories,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
        processthreadsapi::{
            GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetStartupInfoW,
            OpenProcessToken, TerminateProcess, STARTUPINFOW,
        },
        securitybaseapi::{GetTokenInformation, IsWellKnownSid},
        shellscalingapi::{SetProcessDpiAwareness, PROCESS_PER_MONITOR_DPI_AWARE},
        winbase::STARTF_USESHOWWINDOW,
        wingdi::{
            CreateFontW, DeleteObject, GetStockObject, SelectObject, SetBkMode, SetTextColor,
            BLACK_BRUSH, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
            FW_NORMAL, OUT_DEFAULT_PRECIS, RGB, TRANSPARENT,
        },
        winnt::{
            TokenUIAccess, TokenUser, WinLocalSystemSid, HANDLE, OSVERSIONINFOW, TOKEN_QUERY,
            TOKEN_USER,
        },
        winuser::*,
    },
};

const COVER_CLASS: &str = "RustDeskPrivacyCover";
const KEYS_CLASS: &str = "RustDeskPrivacyCoverKeys";
const WDA_EXCLUDEFROMCAPTURE: DWORD = 0x11;

const TICK_MS: UINT = 100;
/// The cover gives up when it lost a screen for two seconds, for more than a fifth of a longer time,
/// or ten separate times within a minute.
const FAILED_CHECKS: u32 = 20;
/// Shorter than the time the server waits, so that the server learns the reason.
const START_DEADLINE: Duration = Duration::from_millis(2_500);
/// Sent to a thread of this process when the screens have changed.
const SCREENS_CHANGED: UINT = WM_APP + 1;
const ALL_THREADS: DWORD = DWORD::MAX;

const OPAQUE: u8 = 255;
const INVISIBLE: u8 = 0;

#[link(name = "ntdll")]
extern "system" {
    // The documented version functions report what the manifest claims to support.
    fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
}

#[link(name = "imm32")]
extern "system" {
    fn ImmDisableIME(thread_id: DWORD) -> BOOL;
}

/// Counts the checks of the first thread. The covering threads end the process when it stops,
/// because then nobody would follow the desktop that is on the screens.
static FIRST_THREAD_CHECKS: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// Whether Ctrl+P works on the desktop that this thread covers.
    static ESCAPE_WORKS_HERE: Cell<bool> = const { Cell::new(false) };
    static WAY_OUT: RefCell<WayOut> = RefCell::default();
}

struct Cover {
    window: HWND,
    screen: Rect,
    /// Whether captured pictures leave the window out, as far as this version of Windows can.
    excluded: bool,
}

/// A thread that covers one desktop, as the first thread sees it.
struct CoveredDesktop {
    name: String,
    thread: JoinHandle<()>,
    checks: Arc<AtomicU32>,
    listener: Listener,
}

enum Work {
    Check,
    ScreensChanged,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DesktopKind {
    /// The logged-on user's own, the only one where Ctrl+P works.
    User,
    /// UAC prompts, the lock screen and the Ctrl+Alt+Del screen.
    Secure,
    /// Of another program, covered only while it is on the screens.
    Visited,
}

impl DesktopKind {
    /// Names a fault after the desktop where it happened, so that the server can tell a machine that
    /// does not allow the cover from a program that does not.
    fn reason(self, fault: CoverExit) -> CoverExit {
        match (self, fault) {
            (Self::Visited, _) => CoverExit::VisitedDesktopFailed,
            _ => fault,
        }
    }
}

/// Every end of this process shows the screens again, so an end is always a safe answer to a
/// failure. The server reads the reason from the exit code.
fn end(reason: CoverExit) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), reason.code());
    }
    std::process::abort()
}

pub fn run() -> ! {
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == FALSE {
        end(CoverExit::StartFailed);
    }
    // The covers take no text, so no input method has a reason to run in this process. A refusal is
    // harmless: the server has already turned off extension points, which include input methods.
    unsafe { ImmDisableIME(ALL_THREADS) };
    if !started_by_service() {
        end(CoverExit::NotAuthorized);
    }
    // Without this, Windows would scale the coordinates of screens with different densities.
    if unsafe { SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE) } != S_OK {
        end(CoverExit::StartFailed);
    }
    // A hidden start is a trial: everything happens as for a real cover, but nobody can see it.
    let is_trial = started_hidden();
    let opacity = if is_trial { INVISIBLE } else { OPAQUE };
    register_class(COVER_CLASS, cover_proc);
    register_class(READY_CLASS, DefWindowProcW);
    register_class(KEYS_CLASS, DefWindowProcW);

    let (covered, all_covered) = mpsc::channel();
    let desktops: Vec<CoveredDesktop> = STANDING_DESKTOPS
        .iter()
        .map(|desktop| start_covering((*desktop).to_owned(), opacity, Some(covered.clone())))
        .collect();
    let deadline = Instant::now() + START_DEADLINE;
    for _ in &desktops {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if all_covered.recv_timeout(remaining).is_err() {
            end(CoverExit::StartFailed);
        }
    }
    if is_trial {
        end(CoverExit::Probed);
    }
    announce_ready();
    watch(desktops, opacity)
}

/// The first thread follows the desktop that is on the screens, and ends the
/// process when a covering thread hangs, because that thread no longer defends its screens.
fn watch(mut desktops: Vec<CoveredDesktop>, opacity: u8) -> ! {
    if unsafe { SetTimer(null_mut(), 0, TICK_MS, None) } == 0 {
        end(CoverExit::StartFailed);
    }
    let mut unknown_desktop = Tally::new(FAILED_CHECKS);
    loop {
        if let Work::ScreensChanged = next_work() {
            continue;
        }
        FIRST_THREAD_CHECKS.fetch_add(1, Ordering::Relaxed);
        desktops.retain(|desktop| !desktop.thread.is_finished());
        for desktop in &mut desktops {
            let checks = desktop.checks.load(Ordering::Relaxed);
            if desktop.listener.is_silent_after(checks) {
                end(CoverExit::Unresponsive);
            }
        }
        // An unknown desktop may be an uncovered one, whatever the reason for the error is.
        let input = input_desktop();
        if unknown_desktop.exhausted_after(input.is_ok()) {
            end(CoverExit::DesktopUnknown);
        }
        if let Ok(input) = input {
            let is_covered = desktops
                .iter()
                .any(|desktop| same_desktop(&desktop.name, &input));
            if needs_visiting_cover(&input) && !is_covered {
                desktops.push(start_covering(input, opacity, None));
            }
        }
    }
}

fn start_covering(name: String, opacity: u8, covered: Option<mpsc::Sender<()>>) -> CoveredDesktop {
    // Not zero, so that a thread which hangs before its first check is noticed as well.
    let checks = Arc::new(AtomicU32::new(1));
    let thread = {
        let (name, checks) = (name.clone(), Arc::clone(&checks));
        thread::Builder::new()
            .name(format!("cover-{name}"))
            .spawn(move || cover_desktop(&name, opacity, covered, &checks))
            .unwrap_or_else(|_| end(CoverExit::StartFailed))
    };
    CoveredDesktop {
        name,
        thread,
        checks,
        listener: Listener::new(),
    }
}

/// Covers one desktop. With `covered`, it is a standing desktop: the first success is reported and
/// the thread never returns. Without it, the thread leaves when the desktop leaves the screens, so
/// that it does not keep another program's desktop alive.
fn cover_desktop(
    desktop: &str,
    opacity: u8,
    mut covered: Option<mpsc::Sender<()>>,
    checks: &AtomicU32,
) {
    let kind = if covered.is_none() {
        DesktopKind::Visited
    } else if same_desktop(desktop, STANDING_DESKTOPS[0]) {
        DesktopKind::User
    } else {
        DesktopKind::Secure
    };
    if !enter_desktop(desktop) {
        if kind == DesktopKind::Visited && !may_be_on_screens(desktop) {
            return;
        }
        end(kind.reason(CoverExit::DesktopUnavailable));
    }
    ESCAPE_WORKS_HERE.with(|works| works.set(kind == DesktopKind::User));
    if unsafe { SetTimer(null_mut(), 0, TICK_MS, None) } == 0 {
        end(CoverExit::StartFailed);
    }

    // The person at the machine must have the way out before the screens go dark. A trial leaves them visible.
    let mut keys = (opacity == OPAQUE).then(|| Keys::of_this_desktop(kind));
    let mut covers = Vec::new();
    let mut tally = Tally::new(FAILED_CHECKS);
    let mut first_thread = Listener::new();
    let mut fault_since_last_check = None;
    loop {
        let is_visible = may_be_on_screens(desktop);
        if let Some(keys) = &mut keys {
            keys.follow(is_visible);
        }
        // Until the first success everything counts, because it must be proved before it is needed.
        // Later, what happens on a desktop that is not on the screens cannot be seen.
        let counts = is_visible || covered.is_some();
        let mut hold = || hold_screens(&mut covers, kind, is_visible, counts, opacity);
        let now = hold();
        let held = fault_since_last_check.take().map_or(now, Err);
        if tally.exhausted_after(held.is_ok() || !counts) {
            end(kind.reason(held.err().unwrap_or(CoverExit::Overlaid)));
        }
        checks.fetch_add(1, Ordering::Relaxed);
        if first_thread.is_silent_after(FIRST_THREAD_CHECKS.load(Ordering::Relaxed)) {
            end(CoverExit::Unresponsive);
        }
        if held == Ok(true) {
            if let Some(covered) = covered.take() {
                if covered.send(()).is_err() {
                    end(CoverExit::StartFailed);
                }
            }
        }
        if kind == DesktopKind::Visited && !is_visible {
            for cover in covers {
                unsafe { DestroyWindow(cover.window) };
            }
            return;
        }
        while let Work::ScreensChanged = next_work() {
            // This repairs at once, and the next check counts what it found.
            fault_since_last_check = hold().err().or(fault_since_last_check);
        }
    }
}

/// Reports the keys that are pressed on one desktop to its thread, and leaves them to the programs. A process
/// gets them at one window only, so the desktop that is on the screens takes them over.
struct Keys {
    window: HWND,
    kind: DesktopKind,
    listens: bool,
}

impl Keys {
    fn of_this_desktop(kind: DesktopKind) -> Self {
        let class = wide(KEYS_CLASS);
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                instance(),
                null_mut(),
            )
        };
        let mut keys = Self {
            window,
            kind,
            listens: false,
        };
        keys.follow(kind == DesktopKind::User);
        keys
    }

    fn follow(&mut self, is_visible: bool) {
        if is_visible && !self.listens {
            WAY_OUT.with(|way_out| way_out.take());
            let keyboards = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 6,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: self.window,
            };
            let size = mem::size_of::<RAWINPUTDEVICE>() as UINT;
            let works = !self.window.is_null()
                && unsafe { RegisterRawInputDevices(&keyboards, 1, size) } != FALSE;
            if !works && self.kind == DesktopKind::User {
                end(CoverExit::EscapeUnavailable);
            }
        }
        self.listens = is_visible;
    }
}

fn read_key(input: LPARAM) -> Option<Key> {
    let mut read: RAWINPUT = unsafe { mem::zeroed() };
    let mut size = mem::size_of::<RAWINPUT>() as UINT;
    let copied = unsafe {
        GetRawInputData(
            input as HRAWINPUT,
            RID_INPUT,
            &mut read as *mut RAWINPUT as _,
            &mut size,
            mem::size_of::<RAWINPUTHEADER>() as UINT,
        )
    };
    if copied == 0 || copied == UINT::MAX || read.header.dwType != RIM_TYPEKEYBOARD {
        return None;
    }
    let key = unsafe { read.data.keyboard() };
    Some(Key {
        code: key.VKey,
        is_down: UINT::from(key.Flags) & RI_KEY_BREAK == 0,
        // What a program has typed comes from no device.
        is_of_viewer: read.header.hDevice.is_null() && key.ExtraInformation == INPUT_OF_VIEWER,
    })
}

fn enter_desktop(desktop: &str) -> bool {
    let name = wide(desktop);
    unsafe {
        // The handle stays open: this thread uses the desktop until it ends.
        let handle = OpenDesktopW(
            name.as_ptr(),
            0,
            FALSE,
            DESKTOP_CREATEWINDOW | DESKTOP_ENUMERATE | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS,
        );
        !handle.is_null() && SetThreadDesktop(handle) != FALSE
    }
}

/// Name of the desktop that is on the screens now.
fn input_desktop() -> io::Result<String> {
    let mut name = [0u16; 256];
    let mut needed = 0;
    unsafe {
        let desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return Err(io::Error::last_os_error());
        }
        let read = GetUserObjectInformationW(
            desktop as HANDLE,
            UOI_NAME as c_int,
            name.as_mut_ptr() as _,
            mem::size_of_val(&name) as DWORD,
            &mut needed,
        );
        let error = io::Error::last_os_error();
        CloseDesktop(desktop);
        if read == FALSE {
            return Err(error);
        }
    }
    let length = name
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..length]))
}

/// False only if another desktop is known to be on the screens.
fn may_be_on_screens(desktop: &str) -> bool {
    input_desktop().map_or(true, |input| same_desktop(&input, desktop))
}

/// Brings the covers in line with the screens and puts each back on top. Returns whether there is a
/// screen at all, or what was wrong before that.
fn hold_screens(
    covers: &mut Vec<Cover>,
    kind: DesktopKind,
    is_visible: bool,
    must_be_excluded: bool,
    opacity: u8,
) -> Result<bool, CoverExit> {
    let screens = screens().ok_or(CoverExit::WindowFailed)?;
    let covered: Vec<Rect> = covers.iter().map(|cover| cover.screen).collect();
    let change = reconcile(&covered, &screens);
    // Every screen gets its turn, whatever happens to the others. Of several faults, one of the
    // machine is the one to report.
    let mut fault: Option<CoverExit> = None;
    let mut note = |reason: CoverExit| {
        if !fault.map_or(false, CoverExit::withdraws_offer) {
            fault = Some(reason);
        }
    };
    let mut all_created = true;
    for screen in change.missing {
        match create_cover(screen, kind, opacity) {
            Ok(cover) => covers.push(cover),
            Err(reason) => {
                all_created = false;
                note(reason);
            }
        }
    }
    // Old covers come down only after all new ones are up, so a changed layout is not bare.
    if all_created {
        covers.retain(|cover| {
            let stale = change.stale.contains(&cover.screen);
            if stale {
                unsafe { DestroyWindow(cover.window) };
            }
            !stale
        });
    }
    for cover in covers.iter_mut() {
        if let Err(reason) = hold(cover, is_visible) {
            note(reason);
        }
        cover.excluded = cover.excluded || exclude_from_capture(cover.window);
        if must_be_excluded && !cover.excluded {
            note(CoverExit::CaptureExclusionFailed);
        }
    }
    fault.map_or(Ok(!covers.is_empty()), Err)
}

fn screens() -> Option<Vec<Rect>> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: LPRECT,
        screens: LPARAM,
    ) -> BOOL {
        let screens = &mut *(screens as *mut Vec<Rect>);
        let mut info: MONITORINFO = mem::zeroed();
        info.cbSize = mem::size_of::<MONITORINFO>() as DWORD;
        if GetMonitorInfoW(monitor, &mut info) == FALSE {
            return FALSE;
        }
        screens.push(from_native(&info.rcMonitor));
        TRUE
    }

    let mut screens: Vec<Rect> = Vec::new();
    let complete = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &mut screens as *mut Vec<Rect> as LPARAM,
        )
    };
    (complete != FALSE).then_some(screens)
}

fn create_cover(screen: Rect, kind: DesktopKind, opacity: u8) -> Result<Cover, CoverExit> {
    let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
    let class = wide(COVER_CLASS);
    let title = wide(&cover_title(screen.left, screen.top, width, height));
    // Layered and transparent: whatever its opacity, the cover is absent for the mouse, so remote
    // input reaches the window below it.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            screen.left,
            screen.top,
            width,
            height,
            null_mut(),
            null_mut(),
            instance(),
            null_mut(),
        )
    };
    if window.is_null() {
        return Err(CoverExit::WindowFailed);
    }
    match show_cover(window, &screen, kind, opacity) {
        Ok(excluded) => Ok(Cover {
            window,
            screen,
            excluded,
        }),
        Err(fault) => {
            unsafe { DestroyWindow(window) };
            Err(fault)
        }
    }
}

/// Returns whether captured pictures leave the window out.
fn show_cover(
    window: HWND,
    screen: &Rect,
    kind: DesktopKind,
    opacity: u8,
) -> Result<bool, CoverExit> {
    if unsafe { SetLayeredWindowAttributes(window, 0, opacity, LWA_ALPHA) } == FALSE {
        return Err(CoverExit::WindowFailed);
    }
    // Peeking at the desktop would otherwise turn the cover into glass.
    if kind == DesktopKind::User {
        let excluded: BOOL = TRUE;
        let result = unsafe {
            DwmSetWindowAttribute(
                window,
                DWMWA_EXCLUDED_FROM_PEEK,
                &excluded as *const BOOL as _,
                mem::size_of::<BOOL>() as DWORD,
            )
        };
        if result < S_OK {
            return Err(CoverExit::WindowFailed);
        }
    }
    // Before it is shown, so that no captured picture contains the cover.
    let excluded = exclude_from_capture(window);
    if !raise(window, screen) {
        return Err(CoverExit::WindowFailed);
    }
    // An unreadable band is not accepted either: later the cover could not tell what is above it.
    if window_band(window) != Some(HIGHEST_BAND) {
        return Err(CoverExit::BandUnavailable);
    }
    unsafe { UpdateWindow(window) };
    Ok(excluded)
}

/// Older versions of Windows have no such setting. There, the server leaves the window out when it
/// captures.
fn exclude_from_capture(window: HWND) -> bool {
    if windows_build() < CAPTURE_EXCLUSION_BUILD {
        return true;
    }
    let mut affinity = 0;
    unsafe {
        SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) != FALSE
            && GetWindowDisplayAffinity(window, &mut affinity) != FALSE
            && affinity == WDA_EXCLUDEFROMCAPTURE
    }
}

/// Puts the cover back if necessary. An error says what had displaced it until now. The success of
/// the repair does not count: a window that always comes back would otherwise never be noticed.
fn hold(cover: &Cover, is_visible: bool) -> Result<(), CoverExit> {
    let result = match window_above(cover) {
        Some(Above::HigherBand) => Err(CoverExit::Outranked),
        Some(Above::Competitor) => Err(CoverExit::Overlaid),
        None if !is_in_place(cover) => Err(CoverExit::Overlaid),
        // Windows may cloak every window of a desktop that is not on the screens.
        None if is_visible && is_cloaked(cover.window) => Err(CoverExit::Overlaid),
        None => Ok(()),
    };
    if result.is_err() {
        raise(cover.window, &cover.screen);
    }
    result
}

/// Shows the window over its screen, in front of every window of its band.
fn raise(window: HWND, screen: &Rect) -> bool {
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            screen.left,
            screen.top,
            screen.right - screen.left,
            screen.bottom - screen.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) != FALSE
    }
}

fn is_in_place(cover: &Cover) -> bool {
    has_visible_style(cover.window) && window_rect(cover.window) == Some(cover.screen)
}

/// Looks for visible windows of other processes above any part of the cover.
fn window_above(cover: &Cover) -> Option<Above> {
    const MOST_WINDOWS_ABOVE: usize = 1024;
    let cover_band = window_band(cover.window);
    let mut found = None;
    let mut above = cover.window;
    for _ in 0..MOST_WINDOWS_ABOVE {
        above = unsafe { GetWindow(above, GW_HWNDPREV) };
        if above.is_null() {
            return found;
        }
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(above, &mut process_id) };
        if process_id != unsafe { GetCurrentProcessId() }
            && has_visible_style(above)
            && !is_cloaked(above)
            && window_rect(above).map_or(false, |rect| rect.intersects(&cover.screen))
        {
            found = Some(judge_above(cover_band, window_band(above)));
            if found == Some(Above::HigherBand) {
                return found;
            }
        }
    }
    Some(Above::Competitor)
}

/// Reads the window's own style. `IsWindowVisible` also asks about its parents, and the answer for
/// a desktop that is not on the screens is not documented.
fn has_visible_style(window: HWND) -> bool {
    unsafe { GetWindowLongPtrW(window, GWL_STYLE) as DWORD & WS_VISIBLE != 0 }
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked: DWORD = 0;
    let read = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            &mut cloaked as *mut DWORD as _,
            mem::size_of::<DWORD>() as DWORD,
        )
    };
    read >= S_OK && cloaked != 0
}

fn window_rect(window: HWND) -> Option<Rect> {
    let mut rect: RECT = unsafe { mem::zeroed() };
    (unsafe { GetWindowRect(window, &mut rect) } != FALSE).then(|| from_native(&rect))
}

fn from_native(rect: &RECT) -> Rect {
    Rect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

/// The band of a window, or `None` if Windows does not say. The function is exported but not
/// documented.
fn window_band(window: HWND) -> Option<DWORD> {
    type GetWindowBand = unsafe extern "system" fn(HWND, *mut DWORD) -> BOOL;

    let user32 = wide("user32.dll");
    unsafe {
        let module = GetModuleHandleW(user32.as_ptr());
        if module.is_null() {
            return None;
        }
        let function = GetProcAddress(module, b"GetWindowBand\0".as_ptr() as _);
        if function.is_null() {
            return None;
        }
        let get_window_band: GetWindowBand = mem::transmute(function);
        let mut band = 0;
        (get_window_band(window, &mut band) != FALSE).then_some(band)
    }
}

unsafe extern "system" fn cover_proc(
    window: HWND,
    message: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            paint(window);
            0
        }
        // Only the end of the process takes a cover down.
        WM_CLOSE => 0,
        WM_DISPLAYCHANGE => {
            // Do not wait for the timer to cover a new screen.
            PostThreadMessageW(GetCurrentThreadId(), SCREENS_CHANGED, 0, 0);
            DefWindowProcW(window, message, wparam, lparam)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

unsafe fn paint(window: HWND) {
    let way_out = if ESCAPE_WORKS_HERE.with(Cell::get) {
        "Press Ctrl+P to show this screen"
    } else {
        "Press Esc or sign in, then press Ctrl+P to show this screen"
    };
    // The remote user can block the keyboard. Windows lifts that block only for Ctrl+Alt+Del, so the
    // cover always names the keys that work then.
    let lines = [
        "Privacy mode",
        "This computer is being controlled remotely",
        way_out,
        "No response? Press Ctrl+Alt+Del, then Esc, then Ctrl+P",
    ];

    let mut paint: PAINTSTRUCT = mem::zeroed();
    let context = BeginPaint(window, &mut paint);
    if context.is_null() {
        return;
    }
    let mut area: RECT = mem::zeroed();
    GetClientRect(window, &mut area);
    FillRect(context, &area, black_brush());
    SetTextColor(context, RGB(160, 160, 160));
    SetBkMode(context, TRANSPARENT as c_int);
    let line_height = (area.bottom.min(area.right) / 16).max(16);
    let face = wide("Segoe UI");
    let font = CreateFontW(
        -(line_height / 2),
        0,
        0,
        0,
        FW_NORMAL,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        DEFAULT_PITCH,
        face.as_ptr(),
    );
    let previous = SelectObject(context, font as _);
    let mut top = (area.bottom - line_height * lines.len() as i32) / 2;
    for line in lines {
        let text = wide(line);
        let mut row = RECT {
            left: area.left,
            top,
            right: area.right,
            bottom: top + line_height,
        };
        DrawTextW(
            context,
            text.as_ptr(),
            -1,
            &mut row,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        top += line_height;
    }
    SelectObject(context, previous);
    DeleteObject(font as _);
    EndPaint(window, &paint);
}

fn register_class(
    name: &str,
    procedure: unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
) {
    let name = wide(name);
    let class = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as UINT,
        style: 0,
        lpfnWndProc: Some(procedure),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance(),
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: black_brush(),
        lpszMenuName: null(),
        lpszClassName: name.as_ptr(),
        hIconSm: null_mut(),
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        end(CoverExit::StartFailed);
    }
}

/// The server looks for this window on the first thread of the process it started.
fn announce_ready() {
    let class = wide(READY_CLASS);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance(),
            null_mut(),
        )
    };
    if window.is_null() {
        end(CoverExit::StartFailed);
    }
}

/// Handles messages until there is something to do for this thread.
fn next_work() -> Work {
    let mut message: MSG = unsafe { mem::zeroed() };
    loop {
        if unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } <= 0 {
            end(CoverExit::StartFailed);
        }
        match message.message {
            WM_TIMER if message.hwnd.is_null() => return Work::Check,
            SCREENS_CHANGED if message.hwnd.is_null() => return Work::ScreensChanged,
            WM_INPUT => {
                let is_taken = read_key(message.lParam)
                    .map_or(false, |key| WAY_OUT.with(|way_out| way_out.borrow_mut().is_taken(key)));
                if is_taken {
                    end(CoverExit::EscapePressed);
                }
                // Windows frees it there.
                unsafe { DispatchMessageW(&message) };
            }
            _ => {
                unsafe { DispatchMessageW(&message) };
            }
        }
    }
}

fn started_hidden() -> bool {
    let mut startup: STARTUPINFOW = unsafe { mem::zeroed() };
    unsafe { GetStartupInfoW(&mut startup) };
    startup.dwFlags & STARTF_USESHOWWINDOW != 0 && i32::from(startup.wShowWindow) == SW_HIDE
}

/// Only the service can start a LocalSystem process with the UIAccess flag. Without both, the cover
/// could neither reach the secure desktop nor stay above system windows.
fn started_by_service() -> bool {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == FALSE {
            return false;
        }
        let mut returned = 0;
        let mut ui_access: DWORD = 0;
        let has_ui_access = GetTokenInformation(
            token,
            TokenUIAccess,
            &mut ui_access as *mut DWORD as _,
            mem::size_of::<DWORD>() as DWORD,
            &mut returned,
        ) != FALSE
            && ui_access != 0;
        // Room for TOKEN_USER and the largest SID, aligned for the pointer inside.
        let mut user = [0u64; 16];
        let is_local_system = GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr() as _,
            mem::size_of_val(&user) as DWORD,
            &mut returned,
        ) != FALSE
            && IsWellKnownSid(
                (*(user.as_ptr() as *const TOKEN_USER)).User.Sid,
                WinLocalSystemSid,
            ) != FALSE;
        CloseHandle(token);
        has_ui_access && is_local_system
    }
}

fn windows_build() -> DWORD {
    let mut version: OSVERSIONINFOW = unsafe { mem::zeroed() };
    version.dwOSVersionInfoSize = mem::size_of::<OSVERSIONINFOW>() as DWORD;
    if unsafe { RtlGetVersion(&mut version) } < 0 {
        end(CoverExit::StartFailed);
    }
    version.dwBuildNumber
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) }
}

fn black_brush() -> HBRUSH {
    unsafe { GetStockObject(BLACK_BRUSH as c_int) as HBRUSH }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
