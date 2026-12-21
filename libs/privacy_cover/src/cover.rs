use crate::contract::{cover_title, CoverExit, CAPTURE_EXCLUSION_BUILD, READY_CLASS};
use crate::plan::{
    needs_visiting_cover, reconcile, same_desktop, Patience, Rect, STANDING_DESKTOPS,
};
use std::{
    cell::Cell,
    io, mem,
    ptr::{null, null_mut},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use winapi::{
    ctypes::c_int,
    shared::{
        minwindef::{BOOL, DWORD, FALSE, HINSTANCE, LPARAM, LRESULT, TRUE, UINT, WPARAM},
        windef::{HBRUSH, HDC, HMONITOR, HWND, LPRECT, RECT},
        winerror::{ERROR_ACCESS_DENIED, S_OK},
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
            GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcessToken,
            TerminateProcess,
        },
        securitybaseapi::{GetTokenInformation, IsWellKnownSid},
        shellscalingapi::{SetProcessDpiAwareness, PROCESS_PER_MONITOR_DPI_AWARE},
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
const ESCAPE_ID: c_int = 0x5250;
const WDA_EXCLUDEFROMCAPTURE: DWORD = 0x11;

const TICK_MS: UINT = 100;
/// The cover gives up after two seconds in which it could not hold every screen.
const HOLD_ATTEMPTS: u32 = 20;
/// Shorter than the time the server waits, so that the server learns the reason.
const START_DEADLINE: Duration = Duration::from_millis(2_500);

#[link(name = "ntdll")]
extern "system" {
    // The documented version functions report what the manifest claims to support.
    fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
}

thread_local! {
    /// Whether Ctrl+P works on the desktop that this thread covers.
    static ESCAPE_WORKS_HERE: Cell<bool> = const { Cell::new(false) };
}

struct Cover {
    window: HWND,
    screen: Rect,
    /// Whether captured pictures leave the window out, as far as this version of Windows can.
    excluded: bool,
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
    if !started_by_service() {
        end(CoverExit::NotAuthorized);
    }
    // Without this, Windows would scale the coordinates of screens with different densities.
    if unsafe { SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE) } != S_OK {
        end(CoverExit::StartFailed);
    }
    // The person at the machine must have the way out before the screens go dark.
    if unsafe {
        RegisterHotKey(
            null_mut(),
            ESCAPE_ID,
            (MOD_CONTROL | MOD_NOREPEAT) as UINT,
            b'P' as UINT,
        )
    } == FALSE
    {
        end(CoverExit::EscapeUnavailable);
    }
    register_class(COVER_CLASS, cover_proc);
    register_class(READY_CLASS, DefWindowProcW);

    let (covered, all_covered) = mpsc::channel();
    for desktop in STANDING_DESKTOPS {
        spawn_cover(desktop.to_owned(), Some(covered.clone()));
    }
    let deadline = Instant::now() + START_DEADLINE;
    for _ in STANDING_DESKTOPS {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if all_covered.recv_timeout(remaining).is_err() {
            end(CoverExit::StartFailed);
        }
    }
    announce_ready();
    watch()
}

/// The first thread owns the way out and follows the desktop that is on the screens.
fn watch() -> ! {
    if unsafe { SetTimer(null_mut(), 0, TICK_MS, None) } == 0 {
        end(CoverExit::StartFailed);
    }
    let mut visits: Vec<(String, JoinHandle<()>)> = Vec::new();
    let mut refused = Patience::new(HOLD_ATTEMPTS);
    loop {
        let message = next_message();
        if message.message == WM_HOTKEY && message.wParam == ESCAPE_ID as WPARAM {
            end(CoverExit::EscapePressed);
        }
        if !is_tick(&message) {
            unsafe { DispatchMessageW(&message) };
            continue;
        }
        visits.retain(|(_, visit)| !visit.is_finished());
        let reachable = match input_desktop() {
            Ok(desktop) => {
                if needs_visiting_cover(&desktop)
                    && !visits.iter().any(|(name, _)| same_desktop(name, &desktop))
                {
                    visits.push((desktop.clone(), spawn_cover(desktop, None)));
                }
                true
            }
            // Other errors mean that no desktop is on the screens, as in a disconnected session.
            Err(error) => error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32),
        };
        if refused.exhausted_after(reachable) {
            end(CoverExit::DesktopUnavailable);
        }
    }
}

fn spawn_cover(desktop: String, covered: Option<mpsc::Sender<()>>) -> JoinHandle<()> {
    thread::Builder::new()
        .name(format!("cover-{desktop}"))
        .spawn(move || cover_desktop(&desktop, covered))
        .unwrap_or_else(|_| end(CoverExit::StartFailed))
}

/// Covers one desktop. With `covered`, it is a standing desktop: the first success is reported and
/// the thread never returns. Without it, the thread leaves when the desktop leaves the screens, so
/// that it does not keep another program's desktop alive.
fn cover_desktop(desktop: &str, mut covered: Option<mpsc::Sender<()>>) {
    let standing = covered.is_some();
    if !enter_desktop(desktop) {
        if !standing && !is_on_screens(desktop) {
            return;
        }
        end(CoverExit::DesktopUnavailable);
    }
    let is_user_desktop = same_desktop(desktop, STANDING_DESKTOPS[0]);
    ESCAPE_WORKS_HERE.with(|works| works.set(is_user_desktop));
    if unsafe { SetTimer(null_mut(), 0, TICK_MS, None) } == 0 {
        end(CoverExit::StartFailed);
    }

    let mut covers = Vec::new();
    let mut patience = Patience::new(HOLD_ATTEMPTS);
    loop {
        let on_screens = is_on_screens(desktop);
        let held = hold_screens(&mut covers, is_user_desktop, on_screens);
        if held.is_ok() && !covers.is_empty() {
            if let Some(covered) = covered.take() {
                if covered.send(()).is_err() {
                    end(CoverExit::StartFailed);
                }
            }
        }
        if patience.exhausted_after(held.is_ok()) {
            end(held.err().unwrap_or(CoverExit::WindowFailed));
        }
        if !standing && !on_screens {
            for cover in covers {
                unsafe { DestroyWindow(cover.window) };
            }
            return;
        }
        loop {
            let message = next_message();
            if is_tick(&message) {
                break;
            }
            unsafe { DispatchMessageW(&message) };
        }
    }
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

fn is_on_screens(desktop: &str) -> bool {
    input_desktop().map_or(false, |input| same_desktop(&input, desktop))
}

/// Brings the covers in line with the screens and puts each back on top. An error says what is
/// wrong with the present cover.
fn hold_screens(
    covers: &mut Vec<Cover>,
    is_user_desktop: bool,
    on_screens: bool,
) -> Result<(), CoverExit> {
    let screens = screens().ok_or(CoverExit::WindowFailed)?;
    let covered: Vec<Rect> = covers.iter().map(|cover| cover.screen).collect();
    let change = reconcile(&covered, &screens);
    // New covers go up before old ones come down, so a changed layout is not bare in between.
    for screen in change.missing {
        covers.push(create_cover(screen, is_user_desktop));
    }
    covers.retain(|cover| {
        let stale = change.stale.contains(&cover.screen);
        if stale {
            unsafe { DestroyWindow(cover.window) };
        }
        !stale
    });
    // Every cover gets its turn, whatever happens to the others.
    let mut result = Ok(());
    for cover in covers {
        if !hold(cover) {
            result = Err(CoverExit::Overlaid);
        }
        // Windows may refuse this for a desktop that is not on the screens. A cover that is captured
        // hides too much from the remote user, but it shows nothing at the machine.
        cover.excluded = cover.excluded || exclude_from_capture(cover.window);
        if on_screens && !cover.excluded {
            result = result.and(Err(CoverExit::CaptureExclusionFailed));
        }
    }
    result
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

fn create_cover(screen: Rect, is_user_desktop: bool) -> Cover {
    let class = wide(COVER_CLASS);
    let title = wide(&cover_title(screen.left, screen.top));
    unsafe {
        // Layered and transparent: the cover is opaque to the eye and absent for the mouse, so
        // remote input reaches the window below it.
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            screen.left,
            screen.top,
            screen.right - screen.left,
            screen.bottom - screen.top,
            null_mut(),
            null_mut(),
            instance(),
            null_mut(),
        );
        if window.is_null() || SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA) == FALSE {
            end(CoverExit::WindowFailed);
        }
        // Peeking at the desktop would otherwise turn the cover into glass.
        if is_user_desktop {
            let excluded: BOOL = TRUE;
            if DwmSetWindowAttribute(
                window,
                DWMWA_EXCLUDED_FROM_PEEK,
                &excluded as *const BOOL as _,
                mem::size_of::<BOOL>() as DWORD,
            ) < S_OK
            {
                end(CoverExit::WindowFailed);
            }
        }
        // Before it is shown, so that no captured picture contains the cover.
        let excluded = exclude_from_capture(window);
        if !raise(window, &screen) {
            end(CoverExit::WindowFailed);
        }
        if !is_in_highest_band(window) {
            end(CoverExit::BandUnavailable);
        }
        UpdateWindow(window);
        Cover {
            window,
            screen,
            excluded,
        }
    }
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

fn hold(cover: &Cover) -> bool {
    let holds = || is_in_place(cover) && !is_overlaid(cover);
    holds() || (raise(cover.window, &cover.screen) && holds())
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

/// Whether a visible window of another process lies above any part of the cover.
fn is_overlaid(cover: &Cover) -> bool {
    const MOST_WINDOWS_ABOVE: usize = 1024;
    let mut above = cover.window;
    for _ in 0..MOST_WINDOWS_ABOVE {
        above = unsafe { GetWindow(above, GW_HWNDPREV) };
        if above.is_null() {
            return false;
        }
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(above, &mut process_id) };
        if process_id != unsafe { GetCurrentProcessId() }
            && has_visible_style(above)
            && !is_cloaked(above)
            && window_rect(above).map_or(false, |rect| rect.intersects(&cover.screen))
        {
            return true;
        }
    }
    true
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

/// Windows sorts windows into bands and never mixes them. The topmost windows of a UIAccess process
/// are in the highest band; an ordinary topmost window is below the Start menu, notifications and
/// Task Manager. The function that reads the band is exported but not documented, so its absence is
/// not a failure: `is_overlaid` watches the result in any case.
fn is_in_highest_band(window: HWND) -> bool {
    const ZBID_UIACCESS: DWORD = 2;
    type GetWindowBand = unsafe extern "system" fn(HWND, *mut DWORD) -> BOOL;

    let user32 = wide("user32.dll");
    unsafe {
        let module = GetModuleHandleW(user32.as_ptr());
        if module.is_null() {
            return true;
        }
        let function = GetProcAddress(module, b"GetWindowBand\0".as_ptr() as _);
        if function.is_null() {
            return true;
        }
        let get_window_band: GetWindowBand = mem::transmute(function);
        let mut band = 0;
        get_window_band(window, &mut band) == FALSE || band == ZBID_UIACCESS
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
            PostThreadMessageW(GetCurrentThreadId(), WM_TIMER, 0, 0);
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
    let lines = [
        "Privacy mode",
        "This computer is being controlled remotely",
        way_out,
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
    let line_height = (area.bottom / 16).max(16);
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

fn next_message() -> MSG {
    let mut message: MSG = unsafe { mem::zeroed() };
    if unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } <= 0 {
        end(CoverExit::StartFailed);
    }
    message
}

fn is_tick(message: &MSG) -> bool {
    message.message == WM_TIMER && message.hwnd.is_null()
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
