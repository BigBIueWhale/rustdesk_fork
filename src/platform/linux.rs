use super::{CursorData, ResultType};
pub(crate) mod connections;
pub(crate) mod crashes;
mod descriptors;
mod native_context;
pub(crate) mod own_child;
mod public_port;
mod service_child;
mod gnome_displays;
mod monitor;
mod plasma;
mod service_child_account;
mod screen;
mod systemd;
mod trial;
mod wallpaper;
mod xrandr_query;
#[cfg(test)]
mod resolution_tests;
mod xrandr_command;
mod window_focus;
mod x11_context;
mod x11_cursor;
pub(crate) mod wayland;
mod wishes;
use desktop::Desktop;
use public_port::PublicPort;
use service_child::ServiceChild;
pub(crate) use connections::Passed;
pub(crate) use descriptors::{block_on_without_waits, refuse_descriptors};
pub use screen::{inherited_links, take_links};
pub use systemd::stored_ports;
pub use trial::failed_update;
pub use wishes::{ask_restart, forget_restart, is_updating, LIMIT_OF_UPDATE};
pub use service_child::take_supervisor_link;
pub(crate) use service_child::{follow_supervisor, is_current_child, update_service_child, ServiceChildState};
pub use wallpaper::WallPaperRemover;
pub use hbb_common::platform::linux::*;
use crate::{direct_service::door::DoorState, ipc::SensitivePassword};
use hbb_common::{
    anyhow::anyhow,
    bail,
    config::{keys::OPTION_ALLOW_LINUX_HEADLESS, Config},
    libc::{c_char, c_int, c_long, c_uint, c_void},
    log,
    message_proto::{DisplayInfo, Resolution},
    regex::{Captures, Regex},
    users::{get_user_by_name, os::unix::UserExt},
};
use libxdo_sys;
use std::{
    cell::RefCell,
    ffi::{CStr, OsStr},
    fs::{self, File},
    io::{Read as _, Write as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::Command,
    string::String,
    sync::atomic::{AtomicBool, Ordering},
    sync::{mpsc, Arc, OnceLock},
    time::{Duration, Instant},
};
#[cfg(test)]
use std::process::Child;
#[cfg(test)]
#[path = "linux_launcher_tests.rs"]
mod launcher_tests;

pub const PA_SAMPLE_RATE: u32 = 48000;
static mut UNMODIFIED: bool = true;

#[derive(Clone, Debug)]
struct ActiveUserLookupCache {
    sid: String,
    uid: String,
    username: String,
}

/// Far shorter than `WatchdogSec` in the unit.
const SERVICE_SIGN_OF_LIFE_INTERVAL: Duration = Duration::from_secs(30);
/// So long there may be no desktop and no login screen before root serves without one.
const WITHOUT_DESKTOP_LIMIT: Duration = Duration::from_secs(30);
const SERVICE_CHILD_GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(8);
const SERVICE_CHILD_FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(8);
const SERVICE_IPC_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const SERVICE_RUNTIME_DIR: &[u8] = b"/run/rustdesk\0";
const SERVICE_RUNTIME_LOCK: &[u8] = b"service-supervisor.lock\0";
const XRANDR_PATHS: [&str; 2] = ["/usr/bin/xrandr", "/bin/xrandr"];
const LINUX_INSTALLED_EXECUTABLE_PATHS: [&str; 2] =
    ["/usr/share/rustdesk/rustdesk", "/usr/bin/rustdesk"];
pub const REOPEN_AFTER_SERVICE_STOP_ARG: &str = "--reopen-after-service-stop";

const CMDLINE: &CStr = proc_file(b"cmdline\0");
const ENVIRON: &CStr = proc_file(b"environ\0");
const CGROUP: &CStr = proc_file(b"cgroup\0");
const PROC_CMDLINE_MAX_BYTES: usize = 16 * 1024;
const PROC_CMDLINE_MAX_ARGS: usize = 256;
const PROC_CGROUP_MAX_BYTES: usize = 16 * 1024;
const PROC_ENVIRON_MAX_BYTES: usize = 64 * 1024;
const PROC_ENV_VALUE_MAX_BYTES: usize = 4 * 1024;
const X11_SOCKET_DIRECTORY: &str = "/tmp/.X11-unix";
/// The names that are looked for without asking what lies there.
const X11_USUAL_DISPLAYS: u32 = 1000;
const X11_SOCKET_CONNECT_TIMEOUT_MS: c_int = 25;
const X11_SOCKET_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(500);
// Linux UAPI asm-generic/socket.h, since Linux 6.5.
const LINUX_SO_PEERPIDFD: c_int = 77;

// Terminal type constants
const DEFAULT_SYSTEM_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const TERM_XTERM_256COLOR: &str = "xterm-256color";
const TERM_XTERM: &str = "xterm";
const SERVICE_XTERM_256COLOR_PATHS: [&str; 6] = [
    "/etc/terminfo/x/xterm-256color",
    "/etc/terminfo/78/xterm-256color",
    "/lib/terminfo/x/xterm-256color",
    "/lib/terminfo/78/xterm-256color",
    "/usr/share/terminfo/x/xterm-256color",
    "/usr/share/terminfo/78/xterm-256color",
];

lazy_static::lazy_static! {
    static ref ACTIVE_USER_LOOKUP_CACHE: std::sync::Mutex<Option<ActiveUserLookupCache>> =
        std::sync::Mutex::new(None);
}

#[inline]
fn update_active_user_lookup_cache(desktop: &Desktop) {
    if let Ok(mut cache) = ACTIVE_USER_LOOKUP_CACHE.lock() {
        if desktop.uid.is_empty() || desktop.username.is_empty() {
            *cache = None;
        } else {
            *cache = Some(ActiveUserLookupCache {
                sid: desktop.sid.clone(),
                uid: desktop.uid.clone(),
                username: desktop.username.clone(),
            });
        }
    }
}

#[inline]
fn get_active_user_id_name_from_cache() -> Option<(String, String)> {
    let cache = ACTIVE_USER_LOOKUP_CACHE.lock().ok()?;
    let entry = cache.as_ref()?;
    Some((entry.uid.clone(), entry.username.clone()))
}

thread_local! {
    static WINDOW_FOCUS: RefCell<window_focus::WindowFocus> = RefCell::new(Default::default());
}

#[inline]
pub fn is_headless_allowed() -> bool {
    Config::get_option(OPTION_ALLOW_LINUX_HEADLESS) == "Y"
}

#[inline]
fn sleep_millis(millis: u64) {
    std::thread::sleep(Duration::from_millis(millis));
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    if !is_x11() {
        return wayland::cursor_position();
    }
    match x11_context::with_xdo(|xdo| {
        let mut x: c_int = 0;
        let mut y: c_int = 0;
        let status = unsafe {
            libxdo_sys::xdo_get_mouse_location(
                xdo.as_ptr() as *const _,
                &mut x as _,
                &mut y as _,
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            log::debug!("Failed to query local cursor position: xdo status {status}");
            return None;
        }
        Some((x, y))
    }) {
        Ok(position) => position.flatten(),
        Err(error) => {
            log::debug!("Failed to query local cursor position: {error}");
            None
        }
    }
}

pub fn set_cursor_pos(x: i32, y: i32) -> bool {
    if !is_x11() {
        return false;
    }
    match x11_context::with_xdo(|xdo| unsafe {
        let ret = libxdo_sys::xdo_move_mouse(xdo.as_ptr() as *const _, x, y);
        if ret != 0 {
            log::debug!(
                "set_cursor_pos: xdo_move_mouse failed with code {} for coordinates ({}, {})",
                ret, x, y
            );
        }
        ret == 0
    }) {
        Ok(moved) => moved.unwrap_or(false),
        Err(error) => {
            log::debug!("Failed to move local cursor: {error}");
            false
        }
    }
}

/// Clip cursor - Linux implementation is a no-op.
///
/// On X11, there's no direct equivalent to Windows ClipCursor. XGrabPointer
/// can confine the pointer but requires a window handle and has side effects.
///
/// On Wayland, pointer constraints require the zwp_pointer_constraints_v1
/// protocol which is compositor-dependent.
///
/// For relative mouse mode on Linux, the Flutter side uses pointer warping
/// (set_cursor_pos) to re-center the cursor after each movement, which achieves
/// a similar effect without requiring cursor clipping.
///
/// Returns true (always succeeds as no-op).
pub fn clip_cursor(_rect: Option<(i32, i32, i32, i32)>) -> bool {
    // Log only once per process to avoid flooding logs when called frequently.
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log::debug!("clip_cursor called (no-op on Linux, this message is logged only once)");
    }
    true
}

pub fn reset_input_cache() {
    if let Err(error) = x11_cursor::discard() {
        log::debug!("Failed to retire local cursor snapshot: {error}");
    }
}

pub fn get_focused_display(displays: Vec<DisplayInfo>) -> Option<usize> {
    WINDOW_FOCUS.with(|focus| {
        let mut focus = match focus.try_borrow_mut() {
            Ok(focus) => focus,
            Err(error) => {
                log::debug!("failed to borrow X11 focus context: {error}");
                return None;
            }
        };
        let center = match focus.center() {
            Ok(center) => center?,
            Err(error) => {
                log::debug!("failed to query focused X11 window: {error:?}");
                return None;
            }
        };
        let (x, y) = (i64::from(center.0), i64::from(center.1));
        displays.iter().position(|display| {
            let (left, top) = (i64::from(display.x), i64::from(display.y));
            x >= left && x < left + i64::from(display.width)
                && y >= top && y < top + i64::from(display.height)
        })
    })
}

pub fn get_cursor() -> ResultType<Option<u64>> {
    if !is_x11() {
        return wayland::cursor_serial();
    }
    Ok(x11_cursor::capture_serial()?)
}

pub fn get_cursor_data(hcursor: u64) -> ResultType<CursorData> {
    if !is_x11() {
        return wayland::take_cursor(hcursor);
    }
    let image = x11_cursor::take_data(hcursor)?;
    Ok(CursorData {
        id: image.id,
        hotx: image.hotx,
        hoty: image.hoty,
        width: image.width,
        height: image.height,
        colors: image.colors.into(),
        ..Default::default()
    })
}

fn select_service_child_terminal_type(has_xterm_256color: bool) -> &'static str {
    if has_xterm_256color {
        TERM_XTERM_256COLOR
    } else {
        TERM_XTERM
    }
}

/// Select one service-owned terminal type without reading a desktop user's
/// process environment or parsing an environment-selected terminfo database.
fn service_child_terminal_type() -> &'static str {
    let has_xterm_256color = SERVICE_XTERM_256COLOR_PATHS
        .iter()
        .any(|path| match fs::metadata(Path::new(path)) {
            Ok(metadata) => metadata.is_file(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => {
                log::warn!(
                    "Unable to inspect fixed system terminal capability {}: {}",
                    path,
                    err
                );
                false
            }
        });
    select_service_child_terminal_type(has_xterm_256color)
}

struct ServiceChildCredentials {
    uid: hbb_common::libc::uid_t,
    gid: hbb_common::libc::gid_t,
    supplementary_groups: Vec<hbb_common::libc::gid_t>,
    username: String,
    home: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ServiceChildPrincipal {
    RootService,
    ActiveDesktopUser,
}

fn selected_service_child_principal(
    desktop: &Desktop,
) -> ResultType<Option<ServiceChildPrincipal>> {
    if desktop.uid.is_empty() && desktop.username.is_empty() {
        return Ok(None);
    }
    if desktop.uid.is_empty() || desktop.username.is_empty() {
        bail!("Selected desktop has an incomplete user identity");
    }
    let uid = desktop
        .uid
        .parse::<hbb_common::libc::uid_t>()
        .map_err(|err| anyhow!("Invalid selected desktop uid {}: {err}", desktop.uid))?;
    if uid.to_string() != desktop.uid {
        bail!("Selected desktop uid is not canonical decimal");
    }
    if uid == 0 {
        Ok(Some(ServiceChildPrincipal::RootService))
    } else {
        Ok(Some(ServiceChildPrincipal::ActiveDesktopUser))
    }
}

impl ServiceChildCredentials {
    fn resolve(uid: &str, username: &str) -> ResultType<Self> {
        let expected_uid = uid
            .parse::<hbb_common::libc::uid_t>()
            .map_err(|err| anyhow!("Invalid service child uid {uid}: {err}"))?;
        if expected_uid == 0 || username.is_empty() {
            bail!("Refusing a root or unnamed active-user service child");
        }
        let user = get_user_by_name(username)
            .ok_or_else(|| anyhow!("Service child user '{username}' is unavailable"))?;
        if user.uid() != expected_uid || user.name() != OsStr::new(username) {
            bail!(
                "Service child user identity mismatch: requested uid={expected_uid}, username={username}"
            );
        }
        let gid = user.primary_group_id();
        let groups = hbb_common::users::get_user_groups(username, gid)
            .ok_or_else(|| anyhow!("Failed to resolve supplementary groups for '{username}'"))?;
        let supplementary_groups = groups.into_iter().map(|group| group.gid()).collect();
        Ok(Self {
            uid: expected_uid,
            gid,
            supplementary_groups,
            username: username.to_owned(),
            home: user.home_dir().to_path_buf(),
        })
    }
}

/// Only one supervisor runs at a time. The package scripts look at this lock as well.
fn acquire_service_lease() -> ResultType<File> {
    let owner_uid = unsafe { hbb_common::libc::geteuid() as u32 };
    if owner_uid != 0 {
        bail!("Linux --service requires root for its lifecycle authority directory");
    }

    let mkdir_rc = unsafe {
        hbb_common::libc::mkdir(
            SERVICE_RUNTIME_DIR.as_ptr() as *const c_char,
            0o700 as hbb_common::libc::mode_t,
        )
    };
    let created_directory = mkdir_rc == 0;
    if mkdir_rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(hbb_common::libc::EEXIST) {
            return Err(anyhow!("Failed to create /run/rustdesk: {err}"));
        }
    }

    let directory_fd = unsafe {
        hbb_common::libc::open(
            SERVICE_RUNTIME_DIR.as_ptr() as *const c_char,
            hbb_common::libc::O_RDONLY
                | hbb_common::libc::O_DIRECTORY
                | hbb_common::libc::O_NOFOLLOW
                | hbb_common::libc::O_CLOEXEC,
        )
    };
    if directory_fd < 0 {
        return Err(anyhow!(
            "Failed to open /run/rustdesk without following links: {}",
            std::io::Error::last_os_error()
        ));
    }
    let directory = unsafe { File::from_raw_fd(directory_fd) };
    if created_directory {
        set_service_runtime_mode(&directory, 0o700, "new service runtime directory")?;
    }
    validate_service_runtime_directory(&directory, owner_uid)?;
    lock_service_lease(&directory, owner_uid)
}

fn lock_service_lease(directory: &File, owner_uid: u32) -> ResultType<File> {
    let lease = open_service_runtime_file(
        directory,
        SERVICE_RUNTIME_LOCK,
        hbb_common::libc::O_RDWR
            | hbb_common::libc::O_CREAT
            | hbb_common::libc::O_NOFOLLOW
            | hbb_common::libc::O_CLOEXEC
            | hbb_common::libc::O_NONBLOCK,
        0o600,
        "service supervisor lease",
    )?;
    set_service_runtime_mode(&lease, 0o600, "service supervisor lease")?;
    validate_service_runtime_regular_file(&lease, owner_uid, "service supervisor lease")?;
    acquire_service_runtime_lease(&lease, "service supervisor lease")?;
    Ok(lease)
}

fn open_service_runtime_file(
    directory: &File,
    name: &[u8],
    flags: c_int,
    mode: hbb_common::libc::mode_t,
    label: &str,
) -> ResultType<File> {
    let fd = unsafe {
        hbb_common::libc::openat(
            directory.as_raw_fd(),
            name.as_ptr() as *const c_char,
            flags,
            mode,
        )
    };
    if fd < 0 {
        return Err(anyhow!(
            "Failed to open {label}: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn acquire_service_runtime_lease(lease: &File, label: &str) -> ResultType<()> {
    if unsafe {
        hbb_common::libc::flock(
            lease.as_raw_fd(),
            hbb_common::libc::LOCK_EX | hbb_common::libc::LOCK_NB,
        )
    } != 0
    {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(hbb_common::libc::EWOULDBLOCK) {
            bail!("Another Linux service supervisor owns the lifecycle lease");
        }
        return Err(anyhow!("Failed to acquire {label}: {err}"));
    }
    Ok(())
}

fn validate_service_runtime_directory(directory: &File, owner_uid: u32) -> ResultType<()> {
    let metadata = directory
        .metadata()
        .map_err(|err| anyhow!("Failed to inspect /run/rustdesk: {err}"))?;
    if !metadata.file_type().is_dir()
        || metadata.uid() != owner_uid
        || metadata.mode() & 0o7777 != 0o700
    {
        bail!("Refusing untrusted /run/rustdesk ownership, type, or mode");
    }
    Ok(())
}

fn set_service_runtime_mode(
    file: &File,
    mode: hbb_common::libc::mode_t,
    label: &str,
) -> ResultType<()> {
    if unsafe { hbb_common::libc::fchmod(file.as_raw_fd(), mode) } != 0 {
        return Err(anyhow!(
            "Failed to set owner-only mode on {label}: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn validate_service_runtime_regular_file(
    file: &File,
    owner_uid: u32,
    label: &str,
) -> ResultType<()> {
    let metadata = file
        .metadata()
        .map_err(|err| anyhow!("Failed to inspect {label}: {err}"))?;
    if !metadata.file_type().is_file()
        || metadata.uid() != owner_uid
        || metadata.mode() & 0o7777 != 0o600
        || metadata.nlink() != 1
    {
        bail!("Refusing untrusted {label} ownership, type, mode, or link count");
    }
    Ok(())
}

fn syscall_succeeded(result: hbb_common::libc::c_long) -> std::io::Result<()> {
    if result == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn service_owned_process_dumpability() -> hbb_common::libc::c_long {
    unsafe {
        hbb_common::libc::syscall(
            hbb_common::libc::SYS_prctl,
            hbb_common::libc::PR_GET_DUMPABLE,
            0,
            0,
            0,
            0,
        )
    }
}

/// Whether a value of `fs.suid_dumpable` keeps the desktop user out of the service child.
///
/// The kernel gives a process this value when it changes its UID. Only 1 lets another process of
/// that user trace it or read its memory, environment and descriptors. With 2, which Ubuntu's crash
/// handler sets, a crash also hands a core to root's crash handler. So the child must hold no
/// secret until it is nondumpable.
fn suid_dumpable_is_private(value: hbb_common::libc::c_long) -> bool {
    matches!(value, 0 | 2)
}

/// Read the setting of the machine. The service never changes it.
fn require_private_suid_dumpable() -> ResultType<()> {
    let value = fs::read_to_string("/proc/sys/fs/suid_dumpable")
        .map_err(|err| anyhow!("Failed to read fs.suid_dumpable: {err}"))?;
    let value = value.trim();
    if !value.parse().is_ok_and(suid_dumpable_is_private) {
        bail!("fs.suid_dumpable={value} lets the desktop user read the service child. Only 0 and 2 are safe");
    }
    Ok(())
}

/// Allow neither a core of this process nor an access by another process of its user.
fn disable_process_dumps() -> std::io::Result<()> {
    syscall_succeeded(unsafe {
        hbb_common::libc::syscall(
            hbb_common::libc::SYS_prctl,
            hbb_common::libc::PR_SET_DUMPABLE,
            0,
            0,
            0,
            0,
        )
    })
}

fn make_service_owned_process_nondumpable() -> ResultType<()> {
    let started_dumpable = service_owned_process_dumpability();
    if hbb_common::users::get_current_uid() != 0
        && !suid_dumpable_is_private(started_dumpable)
    {
        bail!("The server child was open to its user when it changed to him");
    }
    disable_process_dumps()
        .map_err(|err| anyhow!("Failed to disable Linux service-child dumpability: {err}"))?;
    let dumpable = service_owned_process_dumpability();
    if dumpable != 0 {
        bail!("Linux service child remained dumpable after hardening");
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ServiceDescriptorDisposition {
    Close,
    CloseOnExec,
}

fn linux_service_descriptor_upper_bound() -> ResultType<c_int> {
    let raw = fs::read_to_string("/proc/sys/fs/nr_open")
        .map_err(|err| anyhow!("Failed to read the Linux descriptor-table bound: {err}"))?;
    let value = raw.trim_end_matches('\n');
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        bail!("Linux descriptor-table bound is not canonical decimal");
    }
    let last_fd = value
        .parse::<c_int>()
        .map_err(|err| anyhow!("Linux descriptor-table bound is invalid: {err}"))?;
    if last_fd <= hbb_common::libc::STDERR_FILENO {
        bail!("Linux descriptor-table bound does not cover non-stdio descriptors");
    }
    Ok(last_fd)
}

fn constrain_service_owned_descriptors(
    first_fd: c_int,
    end_fd: c_int,
    last_fd: c_int,
    disposition: ServiceDescriptorDisposition,
) -> std::io::Result<()> {
    let close_range_flags = match disposition {
        ServiceDescriptorDisposition::Close => 0,
        ServiceDescriptorDisposition::CloseOnExec => hbb_common::libc::CLOSE_RANGE_CLOEXEC,
    };
    unsafe {
        if hbb_common::libc::syscall(
            hbb_common::libc::SYS_close_range,
            first_fd as c_uint,
            end_fd as c_uint,
            close_range_flags,
        ) == 0
        {
            return Ok(());
        }

        for fd in first_fd..=end_fd.min(last_fd) {
            match disposition {
                ServiceDescriptorDisposition::Close => {
                    if hbb_common::libc::syscall(hbb_common::libc::SYS_close, fd) == -1 {
                        let close_err = std::io::Error::last_os_error();
                        if hbb_common::libc::syscall(
                            hbb_common::libc::SYS_fcntl,
                            fd,
                            hbb_common::libc::F_GETFD,
                        ) != -1
                            || std::io::Error::last_os_error().raw_os_error()
                                != Some(hbb_common::libc::EBADF)
                        {
                            return Err(close_err);
                        }
                    }
                }
                ServiceDescriptorDisposition::CloseOnExec => {
                    let descriptor_flags = hbb_common::libc::syscall(
                        hbb_common::libc::SYS_fcntl,
                        fd,
                        hbb_common::libc::F_GETFD,
                    );
                    if descriptor_flags == -1 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() == Some(hbb_common::libc::EBADF) {
                            continue;
                        }
                        return Err(err);
                    }
                    if descriptor_flags & c_long::from(hbb_common::libc::FD_CLOEXEC) == 0
                        && hbb_common::libc::syscall(
                            hbb_common::libc::SYS_fcntl,
                            fd,
                            hbb_common::libc::F_SETFD,
                            descriptor_flags | c_long::from(hbb_common::libc::FD_CLOEXEC),
                        ) == -1
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn close_service_owned_nonstdio_descriptors(kept: &[c_int]) -> ResultType<()> {
    let last_fd = linux_service_descriptor_upper_bound()?;
    for (first, last) in descriptors_between(kept) {
        constrain_service_owned_descriptors(first, last, last_fd, ServiceDescriptorDisposition::Close)
            .map_err(|err| anyhow!("Failed to close inherited non-stdio descriptors: {err}"))?;
    }
    Ok(())
}

/// All descriptors but the standard streams and those that are `kept`: the first and the last of each row.
fn descriptors_between(kept: &[c_int]) -> Vec<(c_int, c_int)> {
    let mut kept = kept.to_vec();
    kept.sort_unstable();
    let mut rows = Vec::new();
    let mut first = hbb_common::libc::STDERR_FILENO + 1;
    for kept in kept {
        if kept > first {
            rows.push((first, kept - 1));
        }
        // It never goes back, for a standard stream or for one that is named twice.
        first = first.max(kept.saturating_add(1));
    }
    rows.push((first, c_int::MAX));
    rows
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;
    use hbb_common::libc;

    #[test]
    fn the_rows_leave_out_what_is_kept() {
        const MAX: c_int = c_int::MAX;
        for (kept, expected) in [
            (&[][..], &[(3, MAX)][..]),
            (&[3], &[(4, MAX)]),
            (&[3, 4], &[(5, MAX)]),
            (&[9, 5], &[(3, 4), (6, 8), (10, MAX)]),
            (&[5, 5], &[(3, 4), (6, MAX)]),
            (&[0, 2, 7], &[(3, 6), (8, MAX)]),
            (&[MAX - 1], &[(3, MAX - 2), (MAX, MAX)]),
        ] {
            assert_eq!(descriptors_between(kept), expected, "{kept:?}");
        }
    }

    /// In a process of its own, because it closes what the other tests have open.
    #[test]
    fn only_the_standard_streams_and_what_is_kept_stay_open() {
        const TEST: &str =
            "platform::linux::descriptor_tests::only_the_standard_streams_and_what_is_kept_stay_open";
        const KEPT: &str = "RUSTDESK_TEST_KEPT_DESCRIPTORS";
        let Ok(count) = std::env::var(KEPT) else {
            for count in ["0", "1", "2"] {
                let status = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture"])
                    .env(KEPT, count)
                    .status()
                    .unwrap();
                assert!(status.success(), "{count} kept: {status}");
            }
            return;
        };
        let opened: Vec<c_int> = (0..5)
            .map(|_| unsafe { libc::open(b"/dev/null\0".as_ptr().cast(), libc::O_RDONLY) })
            .collect();
        // Neither the first nor neighbours, so there are rows before, between and behind them.
        let kept: Vec<c_int> = opened.iter().skip(1).step_by(2).take(count.parse().unwrap()).copied().collect();
        close_service_owned_nonstdio_descriptors(&kept).unwrap();
        let is_open = |fd: c_int| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1;
        for fd in opened {
            assert_eq!(is_open(fd), kept.contains(&fd), "{fd} of {kept:?}");
        }
        assert!((0..3).all(is_open));
    }
}

fn arm_linux_child_parent_death(expected_parent: hbb_common::libc::pid_t) -> std::io::Result<()> {
    // `PR_SET_PDEATHSIG` is cleared by a credential change and can also be cleared by
    // executing a privileged file. The server child calls this before its exec and again after
    // it has changed to its user; other children arm it directly before exec. Setting it before checking getppid closes the parent-exit
    // race: an earlier exit changes the observed parent, while a later exit delivers
    // SIGKILL to this exact child.
    syscall_succeeded(unsafe {
        hbb_common::libc::syscall(
            hbb_common::libc::SYS_prctl,
            hbb_common::libc::PR_SET_PDEATHSIG,
            hbb_common::libc::SIGKILL,
            0,
            0,
            0,
        )
    })?;
    let actual_parent = unsafe { hbb_common::libc::syscall(hbb_common::libc::SYS_getppid) };
    if actual_parent != hbb_common::libc::c_long::from(expected_parent) {
        // Keep the pre-exec error path allocation-free as well as the success path.
        return Err(std::io::Error::from_raw_os_error(hbb_common::libc::ESRCH));
    }
    Ok(())
}

pub(crate) fn configure_command_kill_on_parent_death(command: &mut Command) -> std::io::Result<()> {
    let expected_parent = hbb_common::libc::pid_t::try_from(std::process::id()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "RustDesk parent pid does not fit pid_t",
        )
    })?;
    // This hook runs before the ordinary descriptor-policy hook registered by
    // `run_me_with_env_inner`. Both callbacks use only raw syscalls and captured data.
    unsafe {
        command.pre_exec(move || arm_linux_child_parent_death(expected_parent));
    }
    Ok(())
}

/// Whoever has started this program of root in a terminal must not share it with the programs of
/// another account: they could type into it. The command gets a session of its own, and nothing that is
/// open here except its standard streams.
pub(crate) fn separate_from_terminal(command: &mut Command) -> ResultType<()> {
    let descriptor_upper_bound = linux_service_descriptor_upper_bound()?;
    // The closure performs only raw Linux syscalls and reads already-owned memory.
    unsafe {
        command.pre_exec(move || {
            syscall_succeeded(hbb_common::libc::syscall(hbb_common::libc::SYS_setsid))?;
            constrain_service_owned_descriptors(
                hbb_common::libc::STDERR_FILENO + 1,
                c_int::MAX,
                descriptor_upper_bound,
                ServiceDescriptorDisposition::CloseOnExec,
            )
        });
    }
    Ok(())
}

fn configure_service_child_pre_exec(
    command: &mut Command,
    expected_parent: hbb_common::libc::pid_t,
) -> ResultType<()> {
    separate_from_terminal(command)?;
    // No PR_SET_NO_NEW_PRIVS (R-D3a): the owner's terminal and the file clipboard are children of this
    // process, and it would break `sudo` and `fusermount3` for good.
    unsafe {
        command.pre_exec(move || arm_linux_child_parent_death(expected_parent));
    }
    Ok(())
}

/// What the owner's terminal and the connection window need from the system: where programs are,
/// and the language. The init system gives both to this root service; nothing else is passed on.
fn is_system_environment(key: &OsStr) -> bool {
    key.to_str().map_or(false, |key| {
        key == "PATH" || key == "LANG" || key == "LANGUAGE" || key.starts_with("LC_")
    })
}

/// Whom a new server child serves.
#[derive(Clone, Copy)]
enum Visitors<'a> {
    /// Whoever comes to the public port.
    Of(&'a PublicPort),
    /// Only the service itself, with this password. See `trial`.
    Trial(&'a SensitivePassword),
}

fn try_start_server_(
    desktop: &Desktop,
    principal: ServiceChildPrincipal,
    visitors: Visitors,
    pause_without_desktop: Option<Duration>,
) -> ResultType<Arc<ServiceChild>> {
    let parent_pid = hbb_common::libc::pid_t::try_from(std::process::id())
        .map_err(|_| anyhow!("Service supervisor pid does not fit pid_t"))?;
    let credentials = match principal {
        ServiceChildPrincipal::RootService => None,
        ServiceChildPrincipal::ActiveDesktopUser => Some(ServiceChildCredentials::resolve(
            &desktop.uid,
            &desktop.username,
        )?),
    };
    if credentials.is_some() {
        require_private_suid_dumpable()?;
    }
    let (uid, gid) = credentials
        .as_ref()
        .map_or((0, 0), |credentials| (credentials.uid, credentials.gid));
    crate::ipc::make_folder_for_server(uid, gid)
        .map_err(|err| anyhow!("The server child gets no folder for its sockets: {err}"))?;
    let mut of_the_user = vec![
        ("DISPLAY", desktop.display.clone().into()),
        ("XAUTHORITY", desktop.xauth.clone().into()),
        ("WAYLAND_DISPLAY", desktop.wl_display.clone().into()),
        ("DBUS_SESSION_BUS_ADDRESS", desktop.dbus.clone().into()),
    ];
    match &credentials {
        Some(credentials) => of_the_user.extend([
            ("HOME", credentials.home.clone().into()),
            ("USER", credentials.username.clone().into()),
            ("LOGNAME", credentials.username.clone().into()),
            ("XDG_RUNTIME_DIR", format!("/run/user/{}", credentials.uid).into()),
        ]),
        None => {
            let home = hbb_common::platform::linux::get_effective_home_dir_trusted()
                .ok_or_else(|| anyhow!("Root has no home folder"))?;
            of_the_user.push(("HOME", home.into()));
        }
    }
    let mut command = Command::new(service_child_account::program()?);
    command
        .arg("--server")
        .arg(crate::common::SERVICE_OWNED_SERVER_ARG)
        .current_dir("/")
        .env_clear()
        .env("PATH", DEFAULT_SYSTEM_PATH)
        .envs(
            std::env::vars_os()
                .filter(|(key, value)| is_system_environment(key) && !value.is_empty()),
        )
        .env("TERM", service_child_terminal_type());
    service_child_account::pass(&mut command, parent_pid, credentials.as_ref(), &of_the_user);
    configure_service_child_pre_exec(&mut command, parent_pid)?;
    if let Some(pause) = pause_without_desktop {
        crashes::tell_child(&mut command, pause);
    }
    let own_ends = wishes::begin()?;
    own_ends.pass(&mut command);
    let screen = if desktop.is_wayland() {
        let links = screen::begin(&desktop.sid)?;
        links.pass(&mut command);
        Some(links)
    } else {
        None
    };
    // The kernel kills the child when the thread that starts it ends. This is the main thread.
    let child = ServiceChild::launch(
        &mut command,
        uid,
        desktop.was_of_root(),
        crate::direct_service::guesses::server_secret(),
        match visitors {
            Visitors::Of(port) => port.door.state(),
            Visitors::Trial(_) => DoorState::Open,
        },
        |was_of_root| match visitors {
            Visitors::Of(_) => crate::ipc::read_linux_service_child_state(was_of_root),
            Visitors::Trial(password) => Ok(ServiceChildState::with(password)),
        },
    );
    drop((own_ends, screen));
    match &child {
        Ok(child) => {
            if let Visitors::Of(public_port) = visitors {
                public_port.serve_with(child);
            }
        }
        Err(_) => {
            wishes::end();
            screen::end();
        }
    }
    child
}

/// Whether this is the child that the service starts when there is no desktop.
pub fn serves_without_desktop() -> bool {
    let is_empty = |name| std::env::var_os(name).map_or(true, |value| value.is_empty());
    crate::common::is_service_owned_server_process()
        && is_empty("DISPLAY")
        && is_empty("WAYLAND_DISPLAY")
}

/// The first step of a server child, while it is still root: give root up, close itself to the other
/// programs of its user, and end with the service from now on.
pub fn become_server_child() -> ResultType<()> {
    let service = service_child_account::enter()?;
    make_service_owned_process_nondumpable()?;
    arm_linux_child_parent_death(service)?;
    service_child_account::take_over_environment();
    Ok(())
}

fn start_server(
    desktop: &Desktop,
    principal: ServiceChildPrincipal,
    server: &mut Option<Arc<ServiceChild>>,
    public_port: &PublicPort,
    pause_without_desktop: Option<Duration>,
) {
    let account = match principal {
        ServiceChildPrincipal::RootService => 0,
        ServiceChildPrincipal::ActiveDesktopUser => desktop.uid.parse().unwrap_or(0),
    };
    if !service_child::may_start(account) {
        return;
    }
    match try_start_server_(desktop, principal, Visitors::Of(public_port), pause_without_desktop) {
        Ok(child) => *server = Some(child),
        Err(err) => {
            log::error!("Failed to start server: {}", err);
        }
    }
}

fn wait_child_exit(child: &ServiceChild, timeout: Duration) -> ResultType<bool> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            log::info!("--server child {} exited with {status}", child.id());
            return Ok(true);
        }
        if started.elapsed() >= timeout {
            return Ok(false);
        }
        sleep_millis(50);
    }
}

fn stop_server(server: &mut Option<Arc<ServiceChild>>) -> ResultType<()> {
    stop_server_within(server, SERVICE_CHILD_GRACEFUL_STOP_TIMEOUT)
}

/// End the child and wait for its exit. While it ends, connections wait for the next one.
///
/// Not even SIGKILL ends a child that waits inside of the kernel, for example for a network folder
/// or a graphics driver. It never runs again, so the next one starts beside it.
fn stop_server_within(
    server: &mut Option<Arc<ServiceChild>>,
    graceful: Duration,
) -> ResultType<()> {
    let Some(child) = server.as_ref() else {
        return Ok(());
    };
    child.connections.close();
    child.signal(hbb_common::libc::SIGTERM)?;
    if !wait_child_exit(child, graceful)? {
        log::warn!("--server child {} did not exit after SIGTERM", child.id());
        child.signal(hbb_common::libc::SIGKILL)?;
        if !wait_child_exit(child, SERVICE_CHILD_FORCED_STOP_TIMEOUT)? {
            service_child::leave_stuck(child);
        }
    }
    *server = None;
    wishes::end();
    screen::end();
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ServiceChildDesktopIdentity {
    sid: String,
    username: String,
    uid: String,
    protocol: String,
    environment: DesktopSessionEnvironment,
}

impl ServiceChildDesktopIdentity {
    fn from_desktop(desktop: &Desktop) -> Self {
        Self {
            sid: desktop.sid.clone(),
            username: desktop.username.clone(),
            uid: desktop.uid.clone(),
            protocol: desktop.protocol.clone(),
            environment: DesktopSessionEnvironment {
                display: desktop.display.clone(),
                xauth: desktop.xauth.clone(),
                wl_display: desktop.wl_display.clone(),
                dbus: desktop.dbus.clone(),
            },
        }
    }
}

fn update_service_child_desktop_identity(
    previous: &mut ServiceChildDesktopIdentity,
    desktop: &Desktop,
) -> bool {
    let selected = ServiceChildDesktopIdentity::from_desktop(desktop);
    if *previous == selected {
        false
    } else {
        *previous = selected;
        true
    }
}

fn service_child_needs_replacement(
    desktop_identity_changed: bool,
    uid: &mut String,
    desktop: &Desktop,
) -> bool {
    if desktop.is_headless() {
        if !uid.is_empty() {
            // From having a monitor to not having a monitor.
            uid.clear();
            return true;
        }
    } else if !desktop.uid.is_empty() && (desktop_identity_changed || desktop.uid != *uid) {
        *uid = desktop.uid.clone();
        return true;
    }
    false
}

fn should_start_server(
    desktop_identity_changed: bool,
    uid: &mut String,
    desktop: &Desktop,
    server: &mut Option<Arc<ServiceChild>>,
) -> ResultType<bool> {
    if service_child_needs_replacement(desktop_identity_changed, uid, desktop) {
        stop_server(server)?;
    }
    if let Some(child) = server.as_ref() {
        let Some(status) = child.try_wait()? else {
            if let Err(err) = child.continue_if_stopped(service_child::STOPPED_LIMIT) {
                log::debug!("The state of the server child is unknown: {err}");
            }
            return Ok(false);
        };
        log::info!("--server child {} exited with {status}", child.id());
        *server = None;
        wishes::end();
        screen::end();
    }
    Ok(true)
}

type LinuxServiceIpcThread = std::thread::JoinHandle<ResultType<()>>;

fn wait_for_linux_service_ipc_startup(
    startup: &mpsc::Receiver<Result<(), String>>,
    timeout: Duration,
) -> ResultType<()> {
    match startup.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => bail!("Protected service IPC failed before readiness: {err}"),
        Err(mpsc::RecvTimeoutError::Timeout) => bail!(
            "Protected service IPC did not become ready within {} ms",
            timeout.as_millis()
        ),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            bail!("Protected service IPC thread ended before reporting readiness")
        }
    }
}

fn classify_linux_service_ipc_thread_outcome(
    outcome: std::thread::Result<ResultType<()>>,
    expected_shutdown: bool,
) -> ResultType<()> {
    match outcome {
        Ok(Ok(())) if expected_shutdown => Ok(()),
        Ok(Ok(())) => bail!("Protected service IPC thread stopped unexpectedly"),
        Ok(Err(err)) => Err(anyhow!("Protected service IPC thread failed: {err}")),
        Err(_) => bail!("Protected service IPC thread panicked"),
    }
}

fn observe_linux_service_ipc_thread(
    ipc_thread: &mut Option<LinuxServiceIpcThread>,
    running: &AtomicBool,
) -> ResultType<()> {
    let Some(handle) = ipc_thread.as_ref() else {
        bail!("Protected service IPC thread ownership disappeared");
    };
    if !handle.is_finished() {
        return Ok(());
    }
    let expected_shutdown = !running.load(Ordering::SeqCst);
    let handle = ipc_thread
        .take()
        .ok_or_else(|| anyhow!("Protected service IPC thread ownership disappeared"))?;
    classify_linux_service_ipc_thread_outcome(handle.join(), expected_shutdown)
}

fn merge_linux_service_result(
    result: &mut ResultType<()>,
    next: ResultType<()>,
    phase: &str,
) {
    if let Err(err) = next {
        if result.is_ok() {
            *result = Err(anyhow!("{phase}: {err}"));
        } else {
            log::error!("Linux service {phase} also failed: {err}");
        }
    }
}

fn drain_linux_service_ipc_thread(
    handle: LinuxServiceIpcThread,
    notification: &mut systemd::ServiceNotification,
) -> ResultType<()> {
    let mut result = Ok(());
    while !handle.is_finished() {
        merge_linux_service_result(
            &mut result,
            notification.extend_stop().map_err(Into::into),
            "systemd stop extension",
        );
        sleep_millis(500);
    }
    merge_linux_service_result(
        &mut result,
        classify_linux_service_ipc_thread_outcome(handle.join(), true),
        "protected IPC drain",
    );
    result
}

pub fn start_os_service() -> ResultType<()> {
    let mut notification = systemd::ServiceNotification::from_environment()
        .map_err(|err| anyhow!("Failed to open systemd notification endpoint: {err}"))?;
    let running = Arc::new(AtomicBool::new(true));
    let signal_running = running.clone();
    ctrlc::set_handler(move || {
        signal_running.store(false, Ordering::SeqCst);
        crate::server::request_graceful_shutdown();
    })
    .map_err(|err| anyhow!("Failed to install Linux service shutdown handlers: {err}"))?;

    let _lease = acquire_service_lease()?;
    if Config::has_former_passwords() {
        log::warn!(
            "The passwords of the older version go on, each only for the desktop of its account. \
             Nobody can connect where there was none. Set a different one: sudo rustdesk --password"
        );
    }
    // Before any program is started, which would inherit it.
    let stored_ports = systemd::take_stored_ports();

    let mut public_port = PublicPort::new(stored_ports)
        .map_err(|err| anyhow!("Failed to start the reception: {err}"))?;
    let nobody = Desktop::default();
    let is_on_trial = trial::is_due();
    if is_on_trial && running.load(Ordering::SeqCst) {
        // It is new after each start of the computer.
        crate::ipc::make_folder_of_service()
            .map_err(|err| anyhow!("The service gets no folder for its sockets: {err}"))?;
        public_port.open_first(&mut notification);
        // When the computer starts, the logins wait for this service.
        notification.ready()
            .map_err(|err| anyhow!("Failed to notify systemd of service readiness: {err}"))?;
        let is_ready = || {
            if let Err(err) = notification.alive() {
                log::debug!("systemd took no sign of life: {err}");
            }
            public_port.look_after(None, &mut notification);
            if trial::has_lost_password() {
                bail!("it does not find the password that the former version had");
            }
            if let Some(err) = public_port.door.failure() {
                bail!("it cannot open its port: {err}");
            }
            Ok(())
        };
        let start = |password: &SensitivePassword| {
            try_start_server_(&nobody, ServiceChildPrincipal::RootService, Visitors::Trial(password), None)
        };
        if let Err(err) = trial::serves(trial::LIMIT, &running, is_ready, start, trial::lets_owner_in) {
            trial::go_back(&err);
            bail!("Nobody can log in to this version: {err}");
        }
        if !running.load(Ordering::SeqCst) {
            return Ok(notification.stopping()?);
        }
    }

    // Until here nobody has reached this service, not even root. So no other account could make the trial
    // fail, and no setting has changed that the former version would not know.
    let (ipc_startup_tx, ipc_startup_rx) = mpsc::sync_channel(1);
    let mut ipc_thread = Some(
        std::thread::Builder::new()
            .name("rustdesk-service-ipc".to_owned())
            .spawn(move || {
                crate::ipc::start_linux_service_ipc_with_readiness(ipc_startup_tx)
            })
            .map_err(|err| anyhow!("Failed to start protected service IPC thread: {err}"))?,
    );
    if let Err(startup_err) =
        wait_for_linux_service_ipc_startup(&ipc_startup_rx, SERVICE_IPC_STARTUP_TIMEOUT)
    {
        crate::server::request_graceful_shutdown();
        let mut result = Err(startup_err);
        merge_linux_service_result(
            &mut result,
            notification.stopping().map_err(Into::into),
            "systemd startup-failure notification",
        );
        if let Some(handle) = ipc_thread.take() {
            merge_linux_service_result(
                &mut result,
                drain_linux_service_ipc_thread(handle, &mut notification),
                "protected IPC startup cleanup",
            );
        }
        return result;
    }
    if is_on_trial {
        trial::passed();
    }

    let mut desktop = Desktop::default();
    let mut sid = "".to_owned();
    let mut uid = "".to_owned();
    let mut server: Option<Arc<ServiceChild>> = None;
    let mut user_server: Option<Arc<ServiceChild>> = None;
    let mut root_server_desktop = ServiceChildDesktopIdentity::default();
    let mut user_server_desktop = ServiceChildDesktopIdentity::default();
    let mut monitor = monitor::Monitor::new();
    let mut without_desktop = None;
    let mut service_user = None;
    let mut crashes = crashes::Crashes::default();
    let mut crashes_of = String::new();
    let mut service_crashes = crashes::ServiceCrashes::begin();
    let mut next_sign_of_life = Instant::now();
    let mut result = (|| -> ResultType<()> {
        if running.load(Ordering::SeqCst) {
            public_port.open_first(&mut notification);
            notification.ready()
                .map_err(|err| anyhow!("Failed to notify systemd of service readiness: {err}"))?;
        }
        while running.load(Ordering::SeqCst) {
            observe_linux_service_ipc_thread(&mut ipc_thread, &running)?;
            if !running.load(Ordering::SeqCst) {
                break;
            }
            if Instant::now() >= next_sign_of_life {
                next_sign_of_life = Instant::now() + SERVICE_SIGN_OF_LIFE_INTERVAL;
                if let Err(err) = notification.alive() {
                    log::debug!("systemd took no sign of life: {err}");
                }
                service_child::stuck_children(0);
            }
            service_crashes.look_after(Instant::now());
            let child = user_server.as_deref().or(server.as_deref());
            if service_crashes.pause().is_some() && child.is_some_and(|child| !matches!(child.try_wait(), Ok(None))) {
                service_crashes.try_desktop_again(Instant::now());
            }
            if service_crashes.pause().is_some() {
                desktop.refresh_account();
            } else {
                desktop.refresh();
            }
            update_active_user_lookup_cache(&desktop);
            let user = desktop.uid.parse().unwrap_or(0);
            if service_user != Some(user) {
                service_user = Some(user);
                if let Err(err) = crate::ipc::let_user_connect_to_service(user) {
                    log::error!("The desktop cannot reach the service: {err}");
                }
            }
            let child = user_server.as_deref().or(server.as_deref());
            if public_port.look_after(child, &mut notification) {
                crashes.ended(Instant::now(), crashes::End::Hung { has_answered: public_port.has_answered() });
                stop_server(&mut user_server)?;
                stop_server(&mut server)?;
            }

            // A login screen that fails after an update of a driver leaves only a text prompt. Then
            // the owner needs the terminal and his files, and these work without a desktop.
            // Somebody who logs in there does not end the owner's session.
            // The passwords of an older version open neither, but the session of their own account.
            let is_former = Config::has_former_passwords();
            let served = if desktop.is_only_text() && !is_former { &nobody } else { &desktop };
            let principal = match selected_service_child_principal(served)? {
                None if !is_former
                    && without_desktop.get_or_insert_with(Instant::now).elapsed()
                        >= WITHOUT_DESKTOP_LIMIT =>
                {
                    Some(ServiceChildPrincipal::RootService)
                }
                None => None,
                principal => {
                    without_desktop = None;
                    principal
                }
            };
            match principal {
                Some(principal @ ServiceChildPrincipal::RootService) => {
                    // try kill subprocess "--server"
                    stop_server(&mut user_server)?;
                    // try start subprocess "--server"
                    let desktop_identity_changed =
                        update_service_child_desktop_identity(&mut root_server_desktop, served);
                    if should_start_server(
                        desktop_identity_changed,
                        &mut uid,
                        served,
                        &mut server,
                    )? {
                        start_server(served, principal, &mut server, &public_port, service_crashes.pause());
                    }
                }
                Some(principal @ ServiceChildPrincipal::ActiveDesktopUser) => {
                    // try kill subprocess "--server"
                    stop_server(&mut server)?;

                    if crashes_of != served.sid {
                        // After a crash of the service, this is the first one that it sees.
                        if !crashes_of.is_empty() {
                            service_crashes.session_changed();
                        }
                        crashes_of = served.sid.clone();
                        crashes = Default::default();
                    }
                    if let Some(Ok(Some(_))) = user_server.as_ref().map(|child| child.try_wait()) {
                        crashes.ended(Instant::now(), crashes::End::ByItself);
                    }
                    let without_screen = served.without_screen();
                    let served = if crashes.pause().is_some() { &without_screen } else { served };
                    let desktop_identity_changed =
                        update_service_child_desktop_identity(&mut user_server_desktop, served);

                    // try start subprocess "--server"
                    if should_start_server(
                        desktop_identity_changed,
                        &mut uid,
                        served,
                        &mut user_server,
                    )? {
                        let pause = service_crashes.pause().or(crashes.pause());
                        start_server(served, principal, &mut user_server, &public_port, pause);
                        crashes.started(Instant::now());
                    }
                }
                None => {
                    stop_server(&mut user_server)?;
                    stop_server(&mut server)?;
                }
            }

            screen::keep();
            monitor.keep_one(desktop.is_wayland() && wishes::is_watched());
            if wishes::takes_restart() {
                std::thread::spawn(wishes::restart);
            }

            let keeps_headless = sid.is_empty() && desktop.is_headless();
            let keeps_session = sid == desktop.sid;
            if keeps_headless || keeps_session {
                // for fixing https://github.com/rustdesk/rustdesk/issues/3129 to avoid too much dbus calling,
                sleep_millis(500);
            } else {
                sleep_millis(super::SERVICE_INTERVAL);
            }
            if !desktop.is_headless() {
                sid = desktop.sid.clone();
            }
        }
        service_crashes.end();
        Ok(())
    })();

    monitor.end();
    crate::server::request_graceful_shutdown();
    merge_linux_service_result(
        &mut result,
        notification.stopping().map_err(Into::into),
        "systemd stopping notification",
    );
    if let Some(handle) = ipc_thread.take() {
        merge_linux_service_result(
            &mut result,
            drain_linux_service_ipc_thread(handle, &mut notification),
            "protected IPC drain",
        );
    }
    merge_linux_service_result(
        &mut result,
        notification.extend_stop().map_err(Into::into),
        "systemd active-user child retirement extension",
    );
    merge_linux_service_result(
        &mut result,
        stop_server(&mut user_server),
        "active-user service-child termination",
    );
    merge_linux_service_result(
        &mut result,
        notification.extend_stop().map_err(Into::into),
        "systemd root child retirement extension",
    );
    merge_linux_service_result(
        &mut result,
        stop_server(&mut server),
        "root service-child termination",
    );
    log::info!("Exit");
    result
}

#[inline]
/// Returns the cached active `(uid, username)` snapshot when available.
/// Callers that require a fresh seat0 lookup should call `get_values_of_seat0` directly.
pub fn get_active_user_id_name() -> (String, String) {
    if let Some(id_name) = get_active_user_id_name_from_cache() {
        return id_name;
    }
    let vec_id_name = get_values_of_seat0(&[1, 2]);
    (vec_id_name[0].clone(), vec_id_name[1].clone())
}

#[inline]
/// Returns the cached active uid when available.
/// Callers that require a fresh seat0 lookup should call `get_values_of_seat0` directly.
pub fn get_active_userid() -> String {
    if let Some((uid, _)) = get_active_user_id_name_from_cache() {
        return uid;
    }
    get_values_of_seat0(&[1])[0].clone()
}

#[inline]
/// Returns only the service loop's cached active uid, without performing a seat0 lookup.
pub fn get_active_userid_cached() -> Option<String> {
    get_active_user_id_name_from_cache().map(|(uid, _)| uid)
}

#[inline]
/// Asks logind again whose desktop is controlled. Of several desktops, that is the one that the
/// service controls, and not the first one that logind lists.
pub fn get_active_userid_fresh(
    lookup: &mut hbb_common::platform::linux::LoginctlLookup<'_>,
) -> std::io::Result<String> {
    let controlled = match ACTIVE_USER_LOOKUP_CACHE.lock() {
        Ok(cache) => cache.as_ref().map(|user| user.sid.clone()),
        Err(_) => None,
    };
    lookup
        .active_session_values_after(&[1], &controlled.unwrap_or_default())?
        .into_iter()
        .next()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "active session UID is missing",
            )
        })
}

#[inline]
pub fn current_is_wayland() -> bool {
    return is_desktop_wayland() && unsafe { UNMODIFIED };
}

// to-do: test the other display manager
fn _get_display_manager() -> String {
    if let Ok(x) = std::fs::read_to_string("/etc/X11/default-display-manager") {
        if let Some(x) = x.split("/").last() {
            return x.to_owned();
        }
    }
    "gdm3".to_owned()
}

#[inline]
/// Returns the cached active username when available.
/// Callers that require a fresh seat0 lookup should call `get_values_of_seat0` directly.
pub fn get_active_username() -> String {
    // Whoever is logged in at a text console meanwhile has nothing to do with it.
    if serves_without_desktop() {
        return String::new();
    }
    if let Some((_, username)) = get_active_user_id_name_from_cache() {
        return username;
    }
    get_values_of_seat0(&[2])[0].clone()
}

pub fn get_user_home_by_name(username: &str) -> Option<PathBuf> {
    get_user_by_name(username).and_then(|user| {
        let home = user.home_dir();
        if Path::is_dir(home) {
            Some(PathBuf::from(home))
        } else {
            None
        }
    })
}

pub fn get_active_user_home() -> Option<PathBuf> {
    let username = get_active_username();
    if !username.is_empty() {
        match get_user_home_by_name(&username) {
            None => {
                // fallback to most common default pattern
                let home = PathBuf::from(format!("/home/{}", username));
                if home.exists() {
                    return Some(home);
                }
            }
            Some(home) => {
                return Some(home);
            }
        }
    }
    None
}

pub fn get_env_var(k: &str) -> String {
    match std::env::var(k) {
        Ok(v) => v,
        Err(_e) => "".to_owned(),
    }
}

fn is_flatpak() -> bool {
    std::path::PathBuf::from("/.flatpak-info").exists()
}

// True when seat0's active user is a non-login system account (shell /bin/false or nologin) — i.e.
// only the display-manager greeter is running and no real user has logged in yet. (Flatpak has no
// host seat visibility, so it is treated as not-prelogin.)
pub fn is_prelogin() -> bool {
    if is_flatpak() {
        return false;
    }
    let name = get_active_username();
    get_user_by_name(&name)
        .map(|user| is_non_login_shell(user.shell()))
        .unwrap_or(false)
}

pub(super) fn is_login_screen() -> bool {
    hbb_common::users::get_user_by_uid(hbb_common::users::get_effective_uid()).map_or(false, |user| {
        is_account_of_login_screen(crate::common::is_service_owned_server_process(), user.shell())
    })
}

/// Nobody can log in with the account of a login screen. That also holds for the user of many containers, whose
/// desktop starts this program itself. At a login screen only the service does that.
fn is_account_of_login_screen(is_started_by_service: bool, shell: &Path) -> bool {
    is_started_by_service && is_non_login_shell(shell)
}

fn is_non_login_shell(shell: &Path) -> bool {
    shell == Path::new("/bin/false")
        || shell
            .file_name()
            .map(|name| name == OsStr::new("nologin"))
            .unwrap_or(false)
}

fn effective_uid_is_root(effective_uid: hbb_common::libc::uid_t) -> bool {
    effective_uid == 0
}

pub fn is_root() -> bool {
    effective_uid_is_root(hbb_common::users::get_effective_uid())
}

pub fn get_pa_sources() -> Vec<(String, String)> {
    use pulsectl::controllers::*;
    let mut out = Vec::new();
    match SourceController::create() {
        Ok(mut handler) => {
            if let Ok(devices) = handler.list_devices() {
                for dev in devices {
                    if let Some(name) = dev.name.filter(|name| !name.is_empty() && name.len() <= 1024) {
                        out.push((name, dev.description.unwrap_or_default()));
                    }
                }
            }
        }
        Err(err) => {
            log::error!("Failed to get_pa_sources: {:?}", err);
        }
    }
    out
}

pub fn get_default_pa_source() -> Option<String> {
    use pulsectl::controllers::*;
    match SourceController::create() {
        Ok(mut handler) => match handler.get_server_info() {
            Ok(info) => {
                return info
                    .default_source_name
                    .filter(|name| !name.is_empty() && name.len() <= 1024);
            }
            Err(err) => log::error!("Failed to get default PulseAudio source: {err:?}"),
        },
        Err(err) => {
            log::error!("Failed to get_pa_source: {:?}", err);
        }
    }
    None
}

pub fn toggle_blank_screen(_v: bool) {
    // https://unix.stackexchange.com/questions/17170/disable-keyboard-mouse-input-on-unix-under-x
}

pub fn block_input(_v: bool) -> (bool, String) {
    (true, "".to_owned())
}

fn linux_path_is_supported_installed_executable(path: &Path) -> bool {
    LINUX_INSTALLED_EXECUTABLE_PATHS
        .iter()
        .any(|expected| path == Path::new(expected))
}

pub fn is_installed() -> bool {
    match std::env::current_exe() {
        Ok(path) => linux_path_is_supported_installed_executable(&path),
        Err(err) => {
            log::warn!("Failed to identify the current Linux executable: {err}");
            false
        }
    }
}

#[cfg(test)]
mod installed_executable_path_tests {
    use super::linux_path_is_supported_installed_executable;
    use std::path::Path;

    #[test]
    fn r_s11e80_linux_installed_classifier_requires_an_exact_supported_executable() {
        assert!(linux_path_is_supported_installed_executable(Path::new(
            "/usr/share/rustdesk/rustdesk"
        )));
        assert!(linux_path_is_supported_installed_executable(Path::new(
            "/usr/bin/rustdesk"
        )));
        for path in [
            "/usr/share/rustdesk",
            "/usr/share/rustdesk/rustdesk-helper",
            "/usr-malicious/rustdesk",
            "/nix/store/attacker-selected/bin/rustdesk",
        ] {
            assert!(
                !linux_path_is_supported_installed_executable(Path::new(path)),
                "unexpected installed executable classification: {path}"
            );
        }
    }
}

#[derive(Debug)]
struct ProcCommand {
    pid: u32,
    args: Vec<String>,
}

const fn proc_file(name: &[u8]) -> &CStr {
    match CStr::from_bytes_with_nul(name) {
        Ok(name) => name,
        Err(_) => panic!("the name has to end with its only NUL"),
    }
}

/// The processes that exist now. An open folder in /proc never leads to a later process that got
/// the same PID.
fn processes() -> std::io::Result<impl Iterator<Item = (u32, File)>> {
    Ok(fs::read_dir("/proc")?.flatten().filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let folder = fs::OpenOptions::new()
            .read(true)
            .custom_flags(
                hbb_common::libc::O_CLOEXEC
                    | hbb_common::libc::O_DIRECTORY
                    | hbb_common::libc::O_NOFOLLOW,
            )
            .open(entry.path())
            .ok()?;
        Some((pid, folder))
    }))
}

/// A file of a process. One that cannot be read or is longer than `limit` is skipped, so that no
/// process can keep the others from being seen.
fn read_proc_file(process: &File, name: &CStr, limit: usize) -> Option<Vec<u8>> {
    let fd = unsafe {
        hbb_common::libc::openat(
            process.as_raw_fd(),
            name.as_ptr(),
            hbb_common::libc::O_RDONLY
                | hbb_common::libc::O_CLOEXEC
                | hbb_common::libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return None;
    }
    let mut bytes = Vec::new();
    let file = unsafe { File::from_raw_fd(fd) };
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

fn proc_cmdline_args(process: &File) -> Option<Vec<String>> {
    parse_proc_cmdline_args(&read_proc_file(process, CMDLINE, PROC_CMDLINE_MAX_BYTES)?)
}

fn parse_proc_cmdline_args(cmdline: &[u8]) -> Option<Vec<String>> {
    if cmdline.last() != Some(&0) {
        return None;
    }
    let mut args = Vec::new();
    for part in cmdline.split(|&byte| byte == 0).filter(|part| !part.is_empty()) {
        if args.len() == PROC_CMDLINE_MAX_ARGS {
            return None;
        }
        let Ok(part) = std::str::from_utf8(part) else {
            return None;
        };
        args.push(part.to_owned());
    }
    if args.is_empty() {
        None
    } else {
        Some(args)
    }
}

fn all_process_cmdlines() -> std::io::Result<Vec<ProcCommand>> {
    let mut commands: Vec<_> = processes()?
        .filter_map(|(pid, process)| {
            let args = proc_cmdline_args(&process)?;
            Some(ProcCommand { pid, args })
        })
        .collect();
    commands.sort_by_key(|process| process.pid);
    Ok(commands)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopProcessKind {
    Portal,
    Xwayland,
    Ibus,
    Goa,
    Kded,
    Tray,
    XfcePanel,
    SddmGreeter,
}

#[derive(Debug)]
struct DesktopProcessEnvironment {
    pid: u32,
    kind: DesktopProcessKind,
    environ: Vec<u8>,
}

#[derive(Debug, Default)]
struct DesktopProcessSnapshot {
    environments: Vec<DesktopProcessEnvironment>,
}

fn process_is_kded(args: &[String]) -> bool {
    let Some(suffix) = process_basename(args).and_then(|name| name.strip_prefix("kded")) else {
        return false;
    };
    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
}

fn process_is_rustdesk_tray(args: &[String], app_name: &str) -> bool {
    process_basename(args)
        .map(|basename| basename.eq_ignore_ascii_case(app_name))
        .unwrap_or(false)
        && args.iter().skip(1).any(|arg| arg == "--tray")
}

fn classify_desktop_process(args: &[String], app_name: &str) -> Option<DesktopProcessKind> {
    if process_basename_eq(args, "xdg-desktop-portal") {
        Some(DesktopProcessKind::Portal)
    } else if process_is_xwayland(args) {
        Some(DesktopProcessKind::Xwayland)
    } else if process_basename_eq(args, "ibus-daemon") {
        Some(DesktopProcessKind::Ibus)
    } else if process_basename_eq(args, "goa-daemon") {
        Some(DesktopProcessKind::Goa)
    } else if process_is_kded(args) {
        Some(DesktopProcessKind::Kded)
    } else if process_is_rustdesk_tray(args, app_name) {
        Some(DesktopProcessKind::Tray)
    } else if process_basename_eq(args, "xfce4-panel") {
        Some(DesktopProcessKind::XfcePanel)
    } else if process_basename_eq(args, "sddm-greeter") || process_basename_eq(args, "sddm-greeter-qt6") {
        Some(DesktopProcessKind::SddmGreeter)
    } else {
        None
    }
}

fn observe_desktop_processes(uid: &str) -> ResultType<DesktopProcessSnapshot> {
    let uid = uid
        .parse::<u32>()
        .map_err(|err| anyhow!("The UID of the desktop is not a number: {err}"))?;
    let app_name = crate::get_app_name();
    let mut snapshot = DesktopProcessSnapshot::default();
    for (pid, process) in processes()? {
        if !process.metadata().is_ok_and(|metadata| metadata.uid() == uid) {
            continue;
        }
        let Some(kind) = proc_cmdline_args(&process)
            .and_then(|args| classify_desktop_process(&args, &app_name))
        else {
            continue;
        };
        let Some(environ) = read_proc_file(&process, ENVIRON, PROC_ENVIRON_MAX_BYTES)
        else {
            continue;
        };
        snapshot
            .environments
            .push(DesktopProcessEnvironment { pid, kind, environ });
    }
    snapshot.environments.sort_by_key(|process| process.pid);
    Ok(snapshot)
}

fn process_basename(args: &[String]) -> Option<&str> {
    args.first()
        .and_then(|arg0| Path::new(arg0).file_name())
        .and_then(|name| name.to_str())
}

fn process_basename_eq(args: &[String], expected: &str) -> bool {
    process_basename(args)
        .map(|name| name == expected)
        .unwrap_or(false)
}

fn process_is_xwayland(args: &[String]) -> bool {
    process_basename_eq(args, "Xwayland")
}

fn is_local_x_display_arg(arg: &str) -> bool {
    normalize_local_x_display_name(arg).is_some()
}

fn xwayland_display_arg(args: &[String]) -> Option<&str> {
    if !process_is_xwayland(args) {
        return None;
    }
    args.iter()
        .skip(1)
        .find(|arg| is_local_x_display_arg(arg))
        .map(String::as_str)
}

pub(crate) fn xwayland_display_from_proc() -> Option<String> {
    let processes = match all_process_cmdlines() {
        Ok(processes) => processes,
        Err(err) => {
            log::warn!("The processes cannot be read to find Xwayland: {err}");
            return None;
        }
    };
    for process in processes {
        if let Some(display) = xwayland_display_arg(&process.args) {
            return Some(display.to_owned());
        }
    }
    None
}

fn proc_env_name_is_valid(name: &str) -> bool {
    !name.is_empty() && !name.as_bytes().contains(&b'=') && !name.as_bytes().contains(&0)
}

fn proc_environ_value(environ: &[u8], name: &str) -> Option<String> {
    if !proc_env_name_is_valid(name) {
        return None;
    }
    let name = name.as_bytes();
    let mut found = None;
    for part in environ.split(|&b| b == 0) {
        if part.len() <= name.len() || !part.starts_with(name) || part[name.len()] != b'=' {
            continue;
        }
        let value = &part[name.len() + 1..];
        if value.len() > PROC_ENV_VALUE_MAX_BYTES {
            return None;
        }
        let value = std::str::from_utf8(value).ok()?;
        if found.replace(value).is_some() {
            return None;
        }
    }
    found.map(str::to_owned)
}

fn proc_session_selector_value(environ: &[u8], name: &str) -> Option<String> {
    let value = proc_environ_value(environ, name)?;
    if value.is_empty() || value.bytes().any(|byte| byte.is_ascii_control()) {
        return None;
    }
    Some(value)
}

fn xauthority_from_environ_for_display(environ: &[u8], display: &str) -> Option<String> {
    let observed_display = proc_environ_value(environ, "DISPLAY")?;
    if !local_x_display_names_share_server(&observed_display, display) {
        return None;
    }
    let xauthority = proc_environ_value(environ, "XAUTHORITY")?;
    if xauthority.is_empty()
        || xauthority.bytes().any(|byte| byte.is_ascii_control())
        || !Path::new(&xauthority).is_absolute()
    {
        return None;
    }
    Some(xauthority)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DesktopSessionEnvironment {
    display: String,
    xauth: String,
    wl_display: String,
    dbus: String,
}

#[derive(Debug, Clone, Copy)]
enum DesktopEnvironmentKey {
    Display,
    Xauthority,
    WaylandDisplay,
    Dbus,
}

impl DesktopSessionEnvironment {
    fn from_environ(environ: &[u8]) -> Option<Self> {
        if !environ.is_empty() && environ.last() != Some(&0) {
            return None;
        }
        let display = proc_environ_value(environ, "DISPLAY")
            .and_then(|display| normalize_local_x_display_name(&display))
            .unwrap_or_default();
        let xauth = if display.is_empty() {
            String::new()
        } else {
            xauthority_from_environ_for_display(environ, &display).unwrap_or_default()
        };
        Some(Self {
            display,
            xauth,
            wl_display: proc_session_selector_value(environ, "WAYLAND_DISPLAY")
                .unwrap_or_default(),
            dbus: proc_session_selector_value(environ, "DBUS_SESSION_BUS_ADDRESS")
                .unwrap_or_default(),
        })
    }

    /// The values come from other programs of the desktop. These start again now and then, and for a
    /// moment none of them names a value. Within a session it stays then, because a server that is
    /// replaced ends every connection. Another display can belong to another desktop of the same user, so
    /// nothing of the former one fits it.
    fn or_former(self, former: Self) -> Self {
        if !self.display.is_empty() && !former.display.is_empty() && self.display != former.display {
            return self;
        }
        let either = |found: String, former| if found.is_empty() { former } else { found };
        Self {
            display: either(self.display, former.display),
            xauth: either(self.xauth, former.xauth),
            wl_display: either(self.wl_display, former.wl_display),
            dbus: either(self.dbus, former.dbus),
        }
    }

    fn value(&self, key: DesktopEnvironmentKey) -> &str {
        match key {
            DesktopEnvironmentKey::Display => &self.display,
            DesktopEnvironmentKey::Xauthority => &self.xauth,
            DesktopEnvironmentKey::WaylandDisplay => &self.wl_display,
            DesktopEnvironmentKey::Dbus => &self.dbus,
        }
    }

    fn priority_mask(&self, keys: &[DesktopEnvironmentKey; 4]) -> u8 {
        keys.iter().fold(0u8, |mask, key| {
            (mask << 1) | u8::from(!self.value(*key).is_empty())
        })
    }

    fn populated_count(&self) -> u8 {
        [
            &self.display,
            &self.xauth,
            &self.wl_display,
            &self.dbus,
        ]
        .iter()
        .filter(|value| !value.is_empty())
        .count() as u8
    }

    fn has_x11_pair(&self) -> bool {
        !self.display.is_empty() && !self.xauth.is_empty()
    }
}

impl DesktopProcessSnapshot {
    fn best_environment(
        &self,
        kind: DesktopProcessKind,
        priorities: &[DesktopEnvironmentKey; 4],
    ) -> DesktopSessionEnvironment {
        let mut best = DesktopSessionEnvironment::default();
        let mut best_count = 0u8;
        let mut best_mask = 0u8;
        let mut best_pid = 0u32;
        for process in self
            .environments
            .iter()
            .filter(|process| process.kind == kind)
        {
            let Some(environment) = DesktopSessionEnvironment::from_environ(&process.environ)
            else {
                continue;
            };
            let count = environment.populated_count();
            let mask = environment.priority_mask(priorities);
            if count > best_count
                || (count == best_count && mask > best_mask)
                || (count == best_count && mask == best_mask && process.pid > best_pid)
            {
                best = environment;
                best_count = count;
                best_mask = mask;
                best_pid = process.pid;
            }
        }
        best
    }

    /// The cookie files that processes of this kind name for the display, the newest process first.
    fn xauthorities_for_display<'a>(
        &'a self,
        kind: DesktopProcessKind,
        display: &'a str,
    ) -> impl Iterator<Item = String> + 'a {
        self.environments
            .iter()
            .rev()
            .filter(move |process| process.kind == kind)
            .filter_map(|process| DesktopSessionEnvironment::from_environ(&process.environ))
            .filter(move |environment| {
                local_x_display_names_share_server(&environment.display, display)
                    && !environment.xauth.is_empty()
            })
            .map(|environment| environment.xauth)
    }
}

#[link(name = "gtk-3")]
extern "C" {
    fn gtk_main_quit();
}

#[cfg(test)]
mod process_cleanup_tests {
    use super::*;

    #[test]
    fn an_x_server_cannot_leave_anything_with_root() {
        let path = std::env::temp_dir().join(format!("rustdesk-x-{}", std::process::id()));
        let server = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let soon = Instant::now() + Duration::from_secs(5);
        let _root = connect_x11_socket(&path, soon).unwrap();
        fs::remove_file(&path).unwrap();
        let (mut of_the_server, _) = server.accept().unwrap();
        let err = of_the_server.write(&[0]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn r_s11cb_service_child_accepts_only_private_dump_settings() {
        for (value, private) in [(-1, false), (0, true), (1, false), (2, true), (3, false)] {
            assert_eq!(suid_dumpable_is_private(value), private, "{value}");
        }
    }

    #[test]
    fn r_s11e54_linux_service_requires_protected_ipc_readiness() {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        ready_tx.send(Ok(())).unwrap();
        assert!(wait_for_linux_service_ipc_startup(&ready_rx, Duration::ZERO).is_ok());

        let (failed_tx, failed_rx) = mpsc::sync_channel(1);
        failed_tx
            .send(Err("listener bind failed".to_owned()))
            .unwrap();
        assert!(wait_for_linux_service_ipc_startup(&failed_rx, Duration::ZERO).is_err());

        let (pending_tx, pending_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        assert!(wait_for_linux_service_ipc_startup(&pending_rx, Duration::ZERO).is_err());
        drop(pending_tx);

        let (disconnected_tx, disconnected_rx) = mpsc::sync_channel(1);
        drop(disconnected_tx);
        assert!(
            wait_for_linux_service_ipc_startup(&disconnected_rx, Duration::ZERO).is_err()
        );
    }

    #[test]
    fn r_s11e54_linux_service_owns_protected_ipc_thread_outcome() {
        assert!(classify_linux_service_ipc_thread_outcome(Ok(Ok(())), true).is_ok());
        assert!(classify_linux_service_ipc_thread_outcome(Ok(Ok(())), false).is_err());
        assert!(classify_linux_service_ipc_thread_outcome(
            Ok(Err(anyhow!("listener failed"))),
            true,
        )
        .is_err());
        let panic: std::thread::Result<ResultType<()>> = Err(Box::new("listener panicked"));
        assert!(classify_linux_service_ipc_thread_outcome(panic, true).is_err());
    }

    struct ServiceChildTestSupervisor(Child);

    impl Drop for ServiceChildTestSupervisor {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct ServiceChildTestSocketDir(PathBuf);

    impl Drop for ServiceChildTestSocketDir {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("ready.sock"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    struct ServiceRuntimeTestDir(PathBuf);

    impl Drop for ServiceRuntimeTestDir {
        fn drop(&mut self) {
            if let Ok(entries) = fs::read_dir(&self.0) {
                for entry in entries.flatten() {
                    let _ = fs::remove_file(entry.path());
                }
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn only_one_supervisor_holds_the_lease() {
        use std::os::unix::fs::DirBuilderExt as _;

        let path = std::env::temp_dir().join(format!("rustdesk-lease-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let _cleanup = ServiceRuntimeTestDir(path.clone());
        let directory = File::open(&path).unwrap();
        let uid = unsafe { hbb_common::libc::geteuid() };
        let lease = lock_service_lease(&directory, uid).unwrap();
        assert!(lock_service_lease(&directory, uid).is_err());
        drop(lease);
        assert!(lock_service_lease(&directory, uid).is_ok());
    }

    #[test]
    fn r_s11c27a_linux_service_child_parent_death_kills_owned_child() {
        use std::{
            io::{ErrorKind, Read as _, Write as _},
            os::{
                fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
                unix::{
                    fs::DirBuilderExt as _,
                    net::{UnixListener, UnixStream},
                },
            },
        };

        const TEST_NAME: &str = "platform::linux::process_cleanup_tests::r_s11c27a_linux_service_child_parent_death_kills_owned_child";
        const ROLE_ENV: &str = "RUSTDESK_TEST_SERVICE_CHILD_ROLE";
        const SOCKET_ENV: &str = "RUSTDESK_TEST_SERVICE_CHILD_SOCKET";
        const PARENT_ENV: &str = "RUSTDESK_TEST_SERVICE_CHILD_PARENT";

        match std::env::var(ROLE_ENV).as_deref() {
            Ok("supervisor") => {
                let expected_parent = std::process::id().to_string();
                let _worker = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(ROLE_ENV, "worker")
                    .env(SOCKET_ENV, std::env::var_os(SOCKET_ENV).unwrap())
                    .env(PARENT_ENV, expected_parent)
                    .spawn()
                    .unwrap();
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            Ok("worker") => {
                let expected_parent = std::env::var(PARENT_ENV)
                    .unwrap()
                    .parse::<hbb_common::libc::pid_t>()
                    .unwrap();
                arm_linux_child_parent_death(expected_parent).unwrap();
                let mut stream =
                    UnixStream::connect(std::env::var_os(SOCKET_ENV).unwrap()).unwrap();
                stream.write_all(&std::process::id().to_ne_bytes()).unwrap();
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            Ok(role) => panic!("unexpected service-child test role: {role}"),
            Err(_) => {}
        }

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let socket_root = std::env::temp_dir().join(format!(
            "rustdesk-service-child-{}-{nonce}",
            std::process::id()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&socket_root)
            .unwrap();
        let _socket_guard = ServiceChildTestSocketDir(socket_root.clone());
        let socket_path = socket_root.join("ready.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut supervisor = ServiceChildTestSupervisor(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(ROLE_ENV, "supervisor")
                .env(SOCKET_ENV, &socket_path)
                .spawn()
                .unwrap(),
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut worker_stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                    if let Some(status) = supervisor.0.try_wait().unwrap() {
                        panic!("service-child test supervisor exited early: {status}");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    panic!("service-child test worker did not connect: {err}");
                }
            }
        };
        let mut worker_pid = [0u8; std::mem::size_of::<u32>()];
        worker_stream.read_exact(&mut worker_pid).unwrap();
        let worker_pid = hbb_common::libc::pid_t::try_from(u32::from_ne_bytes(worker_pid)).unwrap();

        let pidfd =
            unsafe { hbb_common::libc::syscall(hbb_common::libc::SYS_pidfd_open, worker_pid, 0) };
        if pidfd < 0 {
            panic!("pidfd_open is required for the service-child lifecycle test");
        }
        let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd as c_int) };

        supervisor.0.kill().unwrap();
        supervisor.0.wait().unwrap();
        let mut pollfd = hbb_common::libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: hbb_common::libc::POLLIN,
            revents: 0,
        };
        let observed = unsafe { hbb_common::libc::poll(&mut pollfd, 1, 5_000) };
        if observed != 1 || pollfd.revents & hbb_common::libc::POLLIN == 0 {
            unsafe {
                hbb_common::libc::syscall(
                    hbb_common::libc::SYS_pidfd_send_signal,
                    pidfd.as_raw_fd(),
                    hbb_common::libc::SIGKILL,
                    std::ptr::null::<hbb_common::libc::siginfo_t>(),
                    0,
                );
            }
        }
        assert_eq!(observed, 1, "owned worker survived supervisor death");
        assert_ne!(pollfd.revents & hbb_common::libc::POLLIN, 0);
    }

    #[test]
    fn r_s11e45_linux_service_child_replacement_uses_owned_state_only() {
        let mut uid = "1000".to_owned();
        let stable = Desktop {
            sid: "session-1".to_owned(),
            uid: uid.clone(),
            ..Default::default()
        };
        assert!(!service_child_needs_replacement(false, &mut uid, &stable));

        assert!(service_child_needs_replacement(true, &mut uid, &stable));
        assert_eq!(uid, "1000");

        let changed_user = Desktop {
            sid: "session-2".to_owned(),
            uid: "1001".to_owned(),
            ..Default::default()
        };
        assert!(service_child_needs_replacement(
            false,
            &mut uid,
            &changed_user
        ));
        assert_eq!(uid, "1001");

        let headless = Desktop::default();
        assert!(service_child_needs_replacement(false, &mut uid, &headless));
        assert!(uid.is_empty());
        assert!(!service_child_needs_replacement(false, &mut uid, &headless));
    }

    #[test]
    fn r_s11e46_linux_root_principal_is_numeric_effective_uid() {
        assert!(effective_uid_is_root(0));
        assert!(!effective_uid_is_root(1));
        assert!(!effective_uid_is_root(1_000));
    }

    #[test]
    fn r_s11e48_linux_service_child_principal_uses_selected_numeric_uid() {
        let renamed_root = Desktop {
            uid: "0".to_owned(),
            username: "renamed-admin".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            selected_service_child_principal(&renamed_root).unwrap(),
            Some(ServiceChildPrincipal::RootService)
        );

        let misleading_name = Desktop {
            uid: "1000".to_owned(),
            username: "root".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            selected_service_child_principal(&misleading_name).unwrap(),
            Some(ServiceChildPrincipal::ActiveDesktopUser)
        );

        let login_wayland = Desktop {
            uid: "120".to_owned(),
            username: "gdm".to_owned(),
            protocol: DISPLAY_SERVER_WAYLAND.to_owned(),
            ..Default::default()
        };
        assert_eq!(
            selected_service_child_principal(&login_wayland).unwrap(),
            Some(ServiceChildPrincipal::ActiveDesktopUser)
        );

        assert_eq!(
            selected_service_child_principal(&Desktop::default()).unwrap(),
            None
        );
        let noncanonical_uid = Desktop {
            uid: "01000".to_owned(),
            username: "owner".to_owned(),
            ..Default::default()
        };
        let malformed_uid = Desktop {
            uid: "not-a-uid".to_owned(),
            username: "owner".to_owned(),
            ..Default::default()
        };
        let missing_username = Desktop {
            uid: "1000".to_owned(),
            ..Default::default()
        };
        let missing_uid = Desktop {
            username: "owner".to_owned(),
            ..Default::default()
        };
        for invalid in [
            noncanonical_uid,
            malformed_uid,
            missing_username,
            missing_uid,
        ] {
            assert!(selected_service_child_principal(&invalid).is_err());
        }
    }

    #[test]
    fn r_s11e204_linux_service_term_is_service_owned_and_fixed() {
        assert_eq!(
            select_service_child_terminal_type(true),
            TERM_XTERM_256COLOR
        );
        assert_eq!(select_service_child_terminal_type(false), TERM_XTERM);

        let permitted_roots = [
            Path::new("/etc/terminfo"),
            Path::new("/lib/terminfo"),
            Path::new("/usr/share/terminfo"),
        ];
        assert_eq!(SERVICE_XTERM_256COLOR_PATHS.len(), 6);
        for path in SERVICE_XTERM_256COLOR_PATHS.map(Path::new) {
            assert!(path.is_absolute());
            assert_eq!(path.file_name(), Some(OsStr::new(TERM_XTERM_256COLOR)));
            assert!(permitted_roots.iter().any(|root| path.starts_with(root)));
        }
    }

    #[test]
    fn r_s11c10_process_discovery_matches_xwayland_by_argv() {
        let xwayland = vec![
            "/usr/bin/Xwayland".to_owned(),
            ":1".to_owned(),
            "-auth".to_owned(),
            "/run/user/1000/xauth_RoDZey".to_owned(),
        ];
        assert!(process_is_xwayland(&xwayland));
        assert_eq!(xwayland_display_arg(&xwayland), Some(":1"));

        let no_display = vec![
            "/usr/bin/Xwayland".to_owned(),
            "-displayfd".to_owned(),
            "76".to_owned(),
        ];
        assert!(process_is_xwayland(&no_display));
        assert_eq!(xwayland_display_arg(&no_display), None);

        let grep = vec![
            "/usr/bin/grep".to_owned(),
            "Xwayland".to_owned(),
            ":2".to_owned(),
        ];
        assert!(!process_is_xwayland(&grep));
        assert_eq!(xwayland_display_arg(&grep), None);

        let lower_case = vec!["/usr/bin/xwayland".to_owned(), ":3".to_owned()];
        assert!(!process_is_xwayland(&lower_case));

        assert!(is_local_x_display_arg(":0"));
        assert!(is_local_x_display_arg(":1.0"));
        assert!(!is_local_x_display_arg(":"));
        assert!(!is_local_x_display_arg(":1."));
        assert!(!is_local_x_display_arg(":1.0.2"));
        assert!(!is_local_x_display_arg(":abc"));
        assert!(!is_local_x_display_arg("localhost:0"));
    }

    #[test]
    fn r_s11e207_desktop_process_classification_is_exact() {
        let cases = [
            (
                vec!["/usr/libexec/xdg-desktop-portal".to_owned()],
                Some(DesktopProcessKind::Portal),
            ),
            (
                vec!["/usr/bin/Xwayland".to_owned(), ":7".to_owned()],
                Some(DesktopProcessKind::Xwayland),
            ),
            (
                vec!["/usr/bin/sddm-greeter-qt6".to_owned(), "--socket".to_owned()],
                Some(DesktopProcessKind::SddmGreeter),
            ),
            (
                vec!["/usr/bin/kded6".to_owned()],
                Some(DesktopProcessKind::Kded),
            ),
            (
                vec!["/usr/bin/rustdesk".to_owned(), "--tray".to_owned()],
                Some(DesktopProcessKind::Tray),
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(classify_desktop_process(&args, "RustDesk"), expected);
        }
        for args in [
            vec!["/tmp/not-Xwayland".to_owned(), "Xwayland".to_owned()],
            vec!["/tmp/kded6-suffix".to_owned()],
            vec!["/tmp/rustdesk-helper".to_owned(), "--tray".to_owned()],
            vec!["/usr/bin/rustdesk".to_owned(), "+--tray".to_owned()],
            vec!["/usr/bin/rustdesk".to_owned(), "--server".to_owned()],
        ] {
            assert_eq!(classify_desktop_process(&args, "RustDesk"), None);
        }
    }

    #[test]
    fn r_s11e207_proc_observation_rejects_oversized_or_partial_values() {
        assert_eq!(parse_proc_cmdline_args(b"/usr/bin/Xwayland"), None);
        assert_eq!(parse_proc_cmdline_args(b"/usr/bin/Xwayland\0:\xff\0"), None);

        let oversized_value = format!(
            "WAYLAND_DISPLAY={}",
            "w".repeat(PROC_ENV_VALUE_MAX_BYTES + 1)
        );
        assert_eq!(
            proc_environ_value(oversized_value.as_bytes(), "WAYLAND_DISPLAY"),
            None
        );
        assert_eq!(proc_environ_value(b"DISPLAY=:\xff\0", "DISPLAY"), None);
        assert_eq!(
            proc_environ_value(b"DISPLAY=:7\0DISPLAY=:8\0", "DISPLAY"),
            None
        );
        assert_eq!(
            DesktopSessionEnvironment::from_environ(b"WAYLAND_DISPLAY=wayland-0"),
            None
        );
    }

    #[test]
    fn r_s11e207_service_child_replacement_tracks_complete_selected_desktop() {
        let mut selected = Desktop {
            sid: "session-1".to_owned(),
            username: "owner".to_owned(),
            uid: "1000".to_owned(),
            protocol: DISPLAY_SERVER_WAYLAND.to_owned(),
            display: ":7".to_owned(),
            xauth: "/run/user/1000/xauth".to_owned(),
            wl_display: "wayland-0".to_owned(),
            dbus: "unix:path=/run/user/1000/bus".to_owned(),
            ..Default::default()
        };
        let mut previous = ServiceChildDesktopIdentity::default();
        assert!(update_service_child_desktop_identity(
            &mut previous,
            &selected
        ));
        assert!(!update_service_child_desktop_identity(
            &mut previous,
            &selected
        ));

        selected.wl_display = "wayland-1".to_owned();
        assert!(update_service_child_desktop_identity(
            &mut previous,
            &selected
        ));
        selected.dbus = "unix:path=/run/user/1000/other-bus".to_owned();
        assert!(update_service_child_desktop_identity(
            &mut previous,
            &selected
        ));
        selected.sid = "session-2".to_owned();
        assert!(update_service_child_desktop_identity(
            &mut previous,
            &selected
        ));
    }

    #[test]
    fn r_s11e207_desktop_snapshot_keeps_one_validated_process_environment() {
        let snapshot = DesktopProcessSnapshot {
            environments: vec![
                DesktopProcessEnvironment {
                    pid: 10,
                    kind: DesktopProcessKind::Portal,
                    environ: b"DISPLAY=:7\0WAYLAND_DISPLAY=wayland-0\0".to_vec(),
                },
                DesktopProcessEnvironment {
                    pid: 11,
                    kind: DesktopProcessKind::Portal,
                    environ: b"DISPLAY=:8\0XAUTHORITY=/run/user/1000/xauth\0WAYLAND_DISPLAY=wayland-1\0DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\0".to_vec(),
                },
                DesktopProcessEnvironment {
                    pid: 12,
                    kind: DesktopProcessKind::Portal,
                    environ: b"DISPLAY=remote:9\0XAUTHORITY=relative\0WAYLAND_DISPLAY=bad\nname\0DBUS_SESSION_BUS_ADDRESS=tcp:host=127.0.0.1\n\0".to_vec(),
                },
            ],
        };
        let environment = snapshot.best_environment(
            DesktopProcessKind::Portal,
            &[
                DesktopEnvironmentKey::WaylandDisplay,
                DesktopEnvironmentKey::Dbus,
                DesktopEnvironmentKey::Display,
                DesktopEnvironmentKey::Xauthority,
            ],
        );
        assert_eq!(environment.display, ":8");
        assert_eq!(environment.xauth, "/run/user/1000/xauth");
        assert_eq!(environment.wl_display, "wayland-1");
        assert_eq!(environment.dbus, "unix:path=/run/user/1000/bus");
        let named = |display| {
            snapshot
                .xauthorities_for_display(DesktopProcessKind::Portal, display)
                .next()
        };
        assert_eq!(named(":8").as_deref(), Some("/run/user/1000/xauth"));
        assert_eq!(named(":7"), None);
    }

    #[test]
    fn a_process_that_cannot_be_read_does_not_hide_the_others() {
        let own = std::process::id();
        let (_, process) = processes().unwrap().find(|(pid, _)| *pid == own).unwrap();
        let whole = read_proc_file(&process, CMDLINE, PROC_CMDLINE_MAX_BYTES).unwrap();
        assert_eq!(whole, fs::read("/proc/self/cmdline").unwrap());
        assert!(read_proc_file(&process, CMDLINE, whole.len()).is_some());
        assert!(read_proc_file(&process, CMDLINE, whole.len() - 1).is_none());
        assert!(all_process_cmdlines().unwrap().iter().any(|command| command.pid == own));

        // An open folder does not lead to a later process with the same number.
        let mut ended = Command::new("/bin/true").spawn().unwrap();
        let folder = File::open(format!("/proc/{}", ended.id())).unwrap();
        ended.wait().unwrap();
        assert!(read_proc_file(&folder, CMDLINE, PROC_CMDLINE_MAX_BYTES).is_none());
    }

    #[test]
    fn r_s11e42_xauthority_is_bound_to_the_selected_display() {
        let selected = b"DISPLAY=:7.0\0XAUTHORITY=/run/user/1000/selected.auth\0";
        assert_eq!(
            xauthority_from_environ_for_display(selected, ":7").as_deref(),
            Some("/run/user/1000/selected.auth")
        );
        assert_eq!(xauthority_from_environ_for_display(selected, ":8"), None);
        assert_eq!(
            xauthority_from_environ_for_display(b"DISPLAY=:7\0XAUTHORITY=relative.auth\0", ":7"),
            None
        );
        assert_eq!(
            xauthority_from_environ_for_display(
                b"DISPLAY=host:7\0XAUTHORITY=/tmp/remote.auth\0",
                ":7"
            ),
            None
        );
    }
}

pub fn quit_gui() {
    unsafe { gtk_main_quit() };
}

type GtkSettingsPtr = *mut c_void;
type GObjectPtr = *mut c_void;
#[link(name = "gtk-3")]
extern "C" {
    // fn gtk_init(argc: *mut c_int, argv: *mut *mut c_char);
    fn gtk_settings_get_default() -> GtkSettingsPtr;
}

#[link(name = "gobject-2.0")]
extern "C" {
    fn g_object_get(object: GObjectPtr, first_property_name: *const c_char, ...);
}

pub fn get_double_click_time() -> u32 {
    // GtkSettings *settings = gtk_settings_get_default ();
    // g_object_get (settings, "gtk-double-click-time", &double_click_time, NULL);
    unsafe {
        let mut double_click_time = 0u32;
        let Ok(property) = std::ffi::CString::new("gtk-double-click-time") else {
            return 0;
        };
        let settings = gtk_settings_get_default();
        g_object_get(
            settings,
            property.as_ptr(),
            &mut double_click_time as *mut u32,
            0 as *const c_void,
        );
        double_click_time
    }
}

#[inline]
fn get_width_height_from_captures<'t>(caps: &Captures<'t>) -> Option<(i32, i32)> {
    match (caps.name("width"), caps.name("height")) {
        (Some(width), Some(height)) => {
            match (
                width.as_str().parse::<i32>(),
                height.as_str().parse::<i32>(),
            ) {
                (Ok(width), Ok(height)) => {
                    return Some((width, height));
                }
                _ => {}
            }
        }
        _ => {}
    }
    None
}

fn xrandr_query() -> ResultType<String> {
    let Some(xrandr) = xrandr_path() else {
        bail!("xrandr was not found at a trusted fixed path");
    };
    let mut command = Command::new(xrandr);
    command.arg("--query");
    configure_command_close_nonstdio_on_exec(&mut command)?;
    let output = xrandr_command::run(command)?;
    Ok(xrandr_query::admit_output(output)?)
}

pub fn resolutions(name: &str) -> Vec<Resolution> {
    if !is_x11() {
        let resolutions = if plasma::is_plasma() { plasma::resolutions(name) } else { gnome_displays::resolutions(name) };
        return resolutions.unwrap_or_else(|err| {
            log::warn!("The resolutions of {name} are unknown: {err}");
            Vec::new()
        });
    }
    let resolutions_pat = r"(?P<resolutions>(\s*\d+x\d+\s+\d+.*\n)+)";
    let connected_pat = xrandr_query::connected_output_pattern(name);
    let mut v = vec![];
    if let Ok(re) = Regex::new(&format!("{}{}", connected_pat, resolutions_pat)) {
        match xrandr_query() {
            Ok(xrandr_output) => {
                // There'are different kinds of xrandr output.
                /*
                1.
                Screen 0: minimum 320 x 175, current 1920 x 1080, maximum 1920 x 1080
                default connected 1920x1080+0+0 0mm x 0mm
                 1920x1080 10.00*
                 1280x720 25.00
                 1680x1050 60.00
                Virtual2 disconnected (normal left inverted right x axis y axis)
                Virtual3 disconnected (normal left inverted right x axis y axis)

                Screen 0: minimum 320 x 200, current 1920 x 1080, maximum 16384 x 16384
                eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 193mm
                1920x1080     60.01*+  60.01    59.97    59.96    59.93
                1680x1050     59.95    59.88
                1600x1024     60.17

                XWAYLAND0 connected primary 1920x984+0+0 (normal left inverted right x axis y axis) 0mm x 0mm
                Virtual1 connected primary 1920x984+0+0 (normal left inverted right x axis y axis) 0mm x 0mm
                HDMI-0 connected (normal left inverted right x axis y axis)

                rdp0 connected primary 1920x1080+0+0 0mm x 0mm
                    */
                if let Some(caps) = re.captures(&xrandr_output) {
                    let swaps_axes = xrandr_query::rotation_swaps_axes(&caps);
                    if let Some(resolutions) = caps.name("resolutions") {
                        let resolution_pat =
                            r"\s*(?P<width>\d+)x(?P<height>\d+)\s+(?P<rates>(\d+\.\d+\D*)+)\s*\n";
                        let Ok(resolution_re) = Regex::new(&format!(r"{}", resolution_pat)) else {
                            log::error!("Regex new failed");
                            return vec![];
                        };
                        for resolution_caps in resolution_re.captures_iter(resolutions.as_str()) {
                            if let Some((width, height)) =
                                get_width_height_from_captures(&resolution_caps)
                            {
                                let (width, height) = if swaps_axes {
                                    (height, width)
                                } else {
                                    (width, height)
                                };
                                let resolution = Resolution {
                                    width,
                                    height,
                                    ..Default::default()
                                };
                                if !v.contains(&resolution) {
                                    v.push(resolution);
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => log::error!("Failed to run xrandr query, {}", e),
        }
    }

    v
}

pub fn current_resolution(name: &str) -> ResultType<Resolution> {
    if !is_x11() {
        return if plasma::is_plasma() { plasma::current_resolution(name) } else { gnome_displays::current_resolution(name) };
    }
    let xrandr_output = xrandr_query()?;
    let re = Regex::new(&xrandr_query::connected_output_pattern(name))?;
    if let Some(caps) = re.captures(&xrandr_output) {
        if let Some((width, height)) = get_width_height_from_captures(&caps) {
            return Ok(Resolution {
                width,
                height,
                ..Default::default()
            });
        }
    }
    bail!("Failed to find current resolution for {}", name);
}

pub fn change_resolution_directly(name: &str, width: usize, height: usize) -> ResultType<()> {
    if !is_x11() {
        return if plasma::is_plasma() {
            plasma::change_resolution(name, width, height)
        } else {
            gnome_displays::change_resolution(name, width, height)
        };
    }
    let xrandr_output = xrandr_query()?;
    let re = Regex::new(&xrandr_query::connected_output_pattern(name))?;
    let Some(output) = re.captures(&xrandr_output) else {
        bail!("Failed to find current resolution for {}", name);
    };
    // Requests and restoration use visible dimensions; xrandr mode names do not rotate.
    let (width, height) = if xrandr_query::rotation_swaps_axes(&output) {
        (height, width)
    } else {
        (width, height)
    };
    let Some(xrandr) = xrandr_path() else {
        bail!("xrandr was not found at a trusted fixed path");
    };
    let mode = format!("{}x{}", width, height);
    let mut command = Command::new(xrandr);
    command.args(["--output", name, "--mode", &mode]);
    configure_command_close_nonstdio_on_exec(&mut command)?;
    let output = xrandr_command::run(command)?;
    if !output.status.success() {
        bail!("xrandr resolution change failed: {}", output.status);
    }
    Ok(())
}

fn canonical_x11_socket_display_number(name: &OsStr) -> Option<u32> {
    let bytes = name.as_bytes();
    let digits = bytes.strip_prefix(b"X")?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let digits = std::str::from_utf8(digits).ok()?;
    let display = digits.parse::<u32>().ok()?;
    (display.to_string() == digits).then_some(display)
}

fn cgroup_v2_path_has_exact_session_scope(bytes: &[u8], scope: &str) -> bool {
    if bytes.is_empty() || bytes.last() != Some(&b'\n') {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut unified_path = None;
    for line in text.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(hierarchy), Some(controllers), Some(path), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return false;
        };
        if path.is_empty()
            || !path.starts_with('/')
            || path.bytes().any(|byte| byte.is_ascii_control())
        {
            return false;
        }
        if hierarchy == "0" {
            if !controllers.is_empty() || unified_path.replace(path).is_some() {
                return false;
            }
        }
    }
    let Some(path) = unified_path else {
        return false;
    };
    !path.ends_with(" (deleted)") && path.rsplit('/').next() == Some(scope)
}

fn poll_descriptor_is_live(fd: c_int) -> bool {
    let mut pollfd = hbb_common::libc::pollfd {
        fd,
        events: hbb_common::libc::POLLIN,
        revents: 0,
    };
    (unsafe { hbb_common::libc::poll(&mut pollfd, 1, 0) }) == 0
}

fn x11_server_uid_is_admissible(server_uid: u32, selected_uid: u32) -> bool {
    server_uid == selected_uid || server_uid == 0
}

fn x11_socket_peer_pidfd(socket: &File) -> Option<File> {
    let mut pidfd = -1;
    let mut len = std::mem::size_of::<c_int>() as hbb_common::libc::socklen_t;
    let rc = unsafe {
        hbb_common::libc::getsockopt(
            socket.as_raw_fd(),
            hbb_common::libc::SOL_SOCKET,
            LINUX_SO_PEERPIDFD,
            (&mut pidfd as *mut c_int).cast::<c_void>(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<c_int>() || pidfd < 0 {
        return None;
    }
    Some(unsafe { File::from_raw_fd(pidfd) })
}

fn x11_socket_peer_cred(socket: &File) -> Option<hbb_common::libc::ucred> {
    let mut cred: hbb_common::libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<hbb_common::libc::ucred>() as hbb_common::libc::socklen_t;
    let rc = unsafe {
        hbb_common::libc::getsockopt(
            socket.as_raw_fd(),
            hbb_common::libc::SOL_SOCKET,
            hbb_common::libc::SO_PEERCRED,
            (&mut cred as *mut hbb_common::libc::ucred).cast::<c_void>(),
            &mut len,
        )
    };
    if rc == 0 && len as usize == std::mem::size_of::<hbb_common::libc::ucred>() {
        Some(cred)
    } else {
        None
    }
}

fn connect_x11_socket(path: &Path, deadline: Instant) -> Option<File> {
    if Instant::now() >= deadline {
        return None;
    }
    let path = path.as_os_str().as_bytes();
    let mut address: hbb_common::libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path.is_empty() || path.contains(&0) || path.len() >= address.sun_path.len() {
        return None;
    }
    let fd = unsafe {
        hbb_common::libc::socket(
            hbb_common::libc::AF_UNIX,
            hbb_common::libc::SOCK_STREAM
                | hbb_common::libc::SOCK_CLOEXEC
                | hbb_common::libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return None;
    }
    let socket = unsafe { File::from_raw_fd(fd) };
    // Whoever is behind this path could send something that lets root wait when it closes the socket,
    // see `interrupt_waits`. Root wants to know who it is, and nothing else.
    unsafe { hbb_common::libc::shutdown(fd, hbb_common::libc::SHUT_RD) };
    address.sun_family = hbb_common::libc::AF_UNIX as hbb_common::libc::sa_family_t;
    unsafe {
        std::ptr::copy_nonoverlapping(
            path.as_ptr(),
            address.sun_path.as_mut_ptr().cast::<u8>(),
            path.len(),
        );
    }
    let address_len = std::mem::size_of::<hbb_common::libc::sa_family_t>()
        .checked_add(path.len())?
        .checked_add(1)?;
    let address_len = hbb_common::libc::socklen_t::try_from(address_len).ok()?;
    let rc = unsafe {
        hbb_common::libc::connect(
            socket.as_raw_fd(),
            (&address as *const hbb_common::libc::sockaddr_un).cast::<hbb_common::libc::sockaddr>(),
            address_len,
        )
    };
    if rc == 0 {
        return (Instant::now() < deadline).then_some(socket);
    }
    let err = std::io::Error::last_os_error().raw_os_error();
    if !matches!(
        err,
        Some(hbb_common::libc::EINPROGRESS) | Some(hbb_common::libc::EAGAIN)
    ) {
        return None;
    }
    let remaining = deadline.checked_duration_since(Instant::now())?;
    let timeout_ms = remaining
        .as_millis()
        .min(X11_SOCKET_CONNECT_TIMEOUT_MS as u128)
        .max(1) as c_int;
    let mut pollfd = hbb_common::libc::pollfd {
        fd: socket.as_raw_fd(),
        events: hbb_common::libc::POLLOUT,
        revents: 0,
    };
    if unsafe { hbb_common::libc::poll(&mut pollfd, 1, timeout_ms) } != 1
        || pollfd.revents & hbb_common::libc::POLLOUT == 0
        || pollfd.revents
            & (hbb_common::libc::POLLERR | hbb_common::libc::POLLHUP | hbb_common::libc::POLLNVAL)
            != 0
    {
        return None;
    }
    let mut socket_error = 0;
    let mut socket_error_len = std::mem::size_of::<c_int>() as hbb_common::libc::socklen_t;
    let rc = unsafe {
        hbb_common::libc::getsockopt(
            socket.as_raw_fd(),
            hbb_common::libc::SOL_SOCKET,
            hbb_common::libc::SO_ERROR,
            (&mut socket_error as *mut c_int).cast::<c_void>(),
            &mut socket_error_len,
        )
    };
    (rc == 0
        && socket_error_len as usize == std::mem::size_of::<c_int>()
        && socket_error == 0
        && Instant::now() < deadline)
        .then_some(socket)
}

fn x11_socket_peer_is_in_session(
    socket: &File,
    selected_uid: u32,
    server_uid: u32,
    scope: &str,
) -> bool {
    let Some(cred) = x11_socket_peer_cred(socket) else {
        return false;
    };
    if cred.pid <= 0
        || cred.uid != server_uid
        || !x11_server_uid_is_admissible(cred.uid, selected_uid)
    {
        return false;
    }
    // Kernels before 6.5 have no such descriptor. Without it a new process could take the PID of a
    // dead server here, which decides only between displays of the same account.
    let pidfd = x11_socket_peer_pidfd(socket);
    let is_live = || {
        pidfd
            .as_ref()
            .map_or(true, |pidfd| poll_descriptor_is_live(pidfd.as_raw_fd()))
    };
    if !is_live() {
        return false;
    }
    let process_dir = PathBuf::from("/proc").join(cred.pid.to_string());
    let Ok(process_dir) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            hbb_common::libc::O_CLOEXEC
                | hbb_common::libc::O_DIRECTORY
                | hbb_common::libc::O_NOFOLLOW,
        )
        .open(process_dir)
    else {
        return false;
    };
    let Ok(metadata) = process_dir.metadata() else {
        return false;
    };
    if !metadata.is_dir() || metadata.uid() != cred.uid {
        return false;
    }
    let read = || read_proc_file(&process_dir, CGROUP, PROC_CGROUP_MAX_BYTES);
    let Some(first) = read() else {
        return false;
    };
    cgroup_v2_path_has_exact_session_scope(&first, scope)
        && read().is_some_and(|second| first == second)
        && is_live()
}

/// Which account and session an X server belongs to.
#[derive(Clone, Copy, Eq, PartialEq)]
enum X11Server {
    InSession,
    /// It may have been started outside of the session, for example by a service.
    OfUser,
}

fn x11_server_behind(
    file: &fs::Metadata,
    path: &Path,
    uid: u32,
    scope: &str,
    deadline: Instant,
) -> Option<X11Server> {
    let socket = connect_x11_socket(path, deadline)?;
    let now = fs::symlink_metadata(path).ok()?;
    if !now.file_type().is_socket()
        || now.uid() != file.uid()
        || now.dev() != file.dev()
        || now.ino() != file.ino()
    {
        return None;
    }
    if x11_socket_peer_is_in_session(&socket, uid, file.uid(), scope) {
        Some(X11Server::InSession)
    } else {
        (x11_socket_peer_cred(&socket)?.uid == uid).then_some(X11Server::OfUser)
    }
}

/// The display of a session for which logind names none, as with GDM or `startx`. `former` is the one
/// that was right last time. An error means that the search for the first one did not come to its end.
fn selected_session_x11_socket_display(
    uid: &str,
    scope: &str,
    former: &str,
) -> ResultType<Option<String>> {
    let uid = uid
        .parse::<u32>()
        .ok()
        .filter(|parsed| parsed.to_string() == uid)
        .ok_or_else(|| anyhow!("the UID of the session is not canonical"))?;
    let is_of_root_and_sticky = |path: &str| {
        fs::symlink_metadata(path).is_ok_and(|folder| {
            folder.is_dir() && folder.uid() == 0 && folder.mode() & 0o1000 != 0
        })
    };
    if !is_of_root_and_sticky("/tmp") || !is_of_root_and_sticky(X11_SOCKET_DIRECTORY) {
        return Ok(None);
    }
    let deadline = Instant::now() + X11_SOCKET_DISCOVERY_TIMEOUT;
    let former = former.strip_prefix(':').and_then(|display| display.parse().ok());
    let search = X11DisplaySearch {
        directory: Path::new(X11_SOCKET_DIRECTORY),
        uid,
        deadline,
        server_behind: |file: &fs::Metadata, path: &Path| {
            x11_server_behind(file, path, uid, scope, deadline)
        },
    };
    Ok(search.find(former)?.map(|display| format!(":{display}")))
}

struct X11DisplaySearch<'a, F> {
    directory: &'a Path,
    uid: u32,
    deadline: Instant,
    server_behind: F,
}

impl<F: Fn(&fs::Metadata, &Path) -> Option<X11Server>> X11DisplaySearch<'_, F> {
    /// Any account can put files into this folder, as many as it likes, and take them away while this
    /// looks at them. So what was right last time comes first, then the names that displays usually have,
    /// and only then whatever else lies there.
    fn find(&self, former: Option<u32>) -> ResultType<Option<u32>> {
        if former.and_then(|display| self.look_at(display)) == Some(X11Server::InSession) {
            return Ok(former);
        }
        let mut found = Vec::new();
        for display in 0..X11_USUAL_DISPLAYS {
            found.extend(self.look_at(display).map(|server| (server, display)));
        }
        if let Some(display) = chosen_x11_display(&found, X11Server::InSession, former) {
            return Ok(Some(display));
        }
        let is_complete = self.look_at_unusual(&mut found)?;
        let display = chosen_x11_display(&found, X11Server::InSession, former)
            .or_else(|| chosen_x11_display(&found, X11Server::OfUser, former));
        // One that was right and does not answer any more is gone, even if others lie in the way of the next.
        if display.is_none() && !is_complete && former.is_none() {
            bail!("there is too much in {} to find the display", self.directory.display());
        }
        Ok(display)
    }

    /// Returns whether the time was enough.
    fn look_at_unusual(&self, found: &mut Vec<(X11Server, u32)>) -> ResultType<bool> {
        for entry in fs::read_dir(self.directory)? {
            if Instant::now() >= self.deadline {
                return Ok(false);
            }
            let number = canonical_x11_socket_display_number(&entry?.file_name());
            if let Some(display) = number.filter(|display| *display >= X11_USUAL_DISPLAYS) {
                found.extend(self.look_at(display).map(|server| (server, display)));
            }
        }
        Ok(Instant::now() < self.deadline)
    }

    fn look_at(&self, display: u32) -> Option<X11Server> {
        let path = self.directory.join(format!("X{display}"));
        // It may have vanished. That says nothing about the others.
        let file = fs::symlink_metadata(&path).ok()?;
        if !file.file_type().is_socket() || !x11_server_uid_is_admissible(file.uid(), self.uid) {
            return None;
        }
        (self.server_behind)(&file, &path)
    }
}

/// Several X servers can run in one session: Xephyr or Xvfb beside the one with the screen. The one that
/// was right last time stays, and after a start of the service the first one is it, which the others found
/// there. Outside of the session nothing tells them apart.
fn chosen_x11_display(
    found: &[(X11Server, u32)],
    kind: X11Server,
    former: Option<u32>,
) -> Option<u32> {
    let mut displays = found.iter().filter(|(server, _)| *server == kind).map(|(_, display)| *display);
    if former.is_some_and(|former| displays.clone().any(|display| display == former)) {
        return former;
    }
    match kind {
        X11Server::InSession => displays.min(),
        X11Server::OfUser => displays.next().filter(|_| displays.next().is_none()),
    }
}

mod desktop {
    use super::*;

    const WAYLAND_ENVIRONMENT_PRIORITY: [DesktopEnvironmentKey; 4] = [
        DesktopEnvironmentKey::WaylandDisplay,
        DesktopEnvironmentKey::Dbus,
        DesktopEnvironmentKey::Display,
        DesktopEnvironmentKey::Xauthority,
    ];
    const XWAYLAND_ENVIRONMENT_PRIORITY: [DesktopEnvironmentKey; 4] = [
        DesktopEnvironmentKey::Display,
        DesktopEnvironmentKey::Xauthority,
        DesktopEnvironmentKey::WaylandDisplay,
        DesktopEnvironmentKey::Dbus,
    ];
    const XWAYLAND_ENVIRONMENT_KINDS: [DesktopProcessKind; 6] = [
        DesktopProcessKind::Portal,
        DesktopProcessKind::Xwayland,
        DesktopProcessKind::Ibus,
        DesktopProcessKind::Goa,
        DesktopProcessKind::Kded,
        DesktopProcessKind::Tray,
    ];
    const X11_XAUTHORITY_KINDS: [DesktopProcessKind; 7] = [
        DesktopProcessKind::Xwayland,
        DesktopProcessKind::Ibus,
        DesktopProcessKind::Goa,
        DesktopProcessKind::Kded,
        DesktopProcessKind::XfcePanel,
        DesktopProcessKind::SddmGreeter,
        DesktopProcessKind::Tray,
    ];

    #[derive(Debug, Clone, Default)]
    pub struct Desktop {
        pub sid: String,
        pub username: String,
        pub uid: String,
        pub protocol: String,
        pub is_text_login: bool,
        pub display: String,
        pub xauth: String,
        pub home: String,
        pub dbus: String,
        pub wl_display: String,
        /// See `was_of_root()`. What it depends on is unknown without the desktop.
        pub was_of_root: bool,
        /// The server child does without it, see `crashes`.
        pub is_left_alone: bool,
        /// The last reason why no desktop was found, so that the log names each one once.
        pub unknown_because: String,
    }

    impl Desktop {
        #[inline]
        pub fn is_wayland(&self) -> bool {
            self.protocol == DISPLAY_SERVER_WAYLAND
        }

        /// Up to hardened.6, root itself served it, with the password in the settings of root.
        pub fn was_of_root(&self) -> bool {
            self.was_of_root || self.is_wayland() && matches!(self.username.as_str(), "gdm" | "sddm")
        }

        /// The same session for a server child that uses nothing of its desktop.
        pub fn without_screen(&self) -> Self {
            Self {
                sid: self.sid.clone(),
                uid: self.uid.clone(),
                username: self.username.clone(),
                home: self.home.clone(),
                was_of_root: self.was_of_root(),
                is_left_alone: true,
                ..Self::default()
            }
        }

        /// Somebody has logged in on a text console, and has started no desktop from there.
        pub fn is_only_text(&self) -> bool {
            self.is_text_login && self.display.is_empty()
        }

        #[inline]
        pub fn is_headless(&self) -> bool {
            self.sid.is_empty()
        }

        fn apply_environment(&mut self, environment: DesktopSessionEnvironment) {
            let environment = environment.or_former(DesktopSessionEnvironment {
                display: std::mem::take(&mut self.display),
                xauth: std::mem::take(&mut self.xauth),
                wl_display: std::mem::take(&mut self.wl_display),
                dbus: std::mem::take(&mut self.dbus),
            });
            self.display = environment.display;
            self.xauth = environment.xauth;
            self.wl_display = environment.wl_display;
            self.dbus = environment.dbus;
        }

        /// `Xwayland` may start only when the first program needs it. The desktop names its display before.
        fn get_environment_wayland(&mut self, snapshot: &DesktopProcessSnapshot) {
            let mut fallback = DesktopSessionEnvironment::default();
            let mut fallback_count = 0u8;
            let mut fallback_mask = 0u8;
            for kind in XWAYLAND_ENVIRONMENT_KINDS {
                let environment =
                    snapshot.best_environment(kind, &XWAYLAND_ENVIRONMENT_PRIORITY);
                if environment.has_x11_pair() {
                    self.apply_environment(environment);
                    return;
                }
                let count = environment.populated_count();
                let mask = environment.priority_mask(&WAYLAND_ENVIRONMENT_PRIORITY);
                if count > fallback_count || (count == fallback_count && mask > fallback_mask) {
                    fallback = environment;
                    fallback_count = count;
                    fallback_mask = mask;
                }
            }
            self.apply_environment(fallback);
        }

        fn get_display_x11(&mut self, on_screen: Option<SessionOnScreen>) -> ResultType<()> {
            let authority = match on_screen {
                Some(session) => session.x11_authority,
                None => get_x11_session_authority(&self.sid)?,
            };
            let display = match authority {
                None => String::new(),
                Some(X11SessionAuthority { display: Some(display), .. }) => display,
                Some(X11SessionAuthority { scope, .. }) => {
                    selected_session_x11_socket_display(&self.uid, &scope, &self.display)?
                        .unwrap_or_default()
                }
            };
            if display != self.display {
                self.xauth.clear();
            }
            self.display = display;
            self.wl_display.clear();
            self.dbus.clear();
            Ok(())
        }

        fn get_home(&mut self) {
            self.home = get_user_home_by_name(&self.username)
                .map(|home| home.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("/home/{}", &self.username));
        }

        /// `self.xauth` is the former one of this display. It stays when no program names one that exists.
        fn get_xauth_x11(&mut self, snapshot: &DesktopProcessSnapshot) {
            // A process in a container of the user can name a file that exists only there.
            let exists = |path: &String| Path::new(path).is_file();
            let named: Vec<String> = X11_XAUTHORITY_KINDS
                .iter()
                .flat_map(|kind| snapshot.xauthorities_for_display(*kind, &self.display))
                .collect();
            let gdm = format!("/run/user/{}/gdm/Xauthority", self.uid);
            self.xauth = named
                .iter()
                .chain([&gdm])
                .find(|path| exists(path))
                .or(Some(&self.xauth).filter(|former| !former.is_empty()))
                .or(named.first())
                .cloned()
                .unwrap_or_default();
        }

        /// `on_screen` is what is known already about the session of `self`.
        fn refresh_selected_environment(&mut self, on_screen: Option<SessionOnScreen>) -> ResultType<()> {
            let is_wayland = self.is_wayland();
            if !is_wayland {
                self.get_display_x11(on_screen)?;
                if self.display.is_empty() {
                    self.xauth.clear();
                    return Ok(());
                }
            }
            let snapshot = observe_desktop_processes(&self.uid)?;
            if is_wayland {
                self.get_environment_wayland(&snapshot);
            } else {
                self.get_xauth_x11(&snapshot);
            }
            Ok(())
        }

        /// Look at the desktop again. An observation that fails proves nothing, for example on a
        /// computer that is too busy to answer in time, so the owner stays connected.
        pub fn refresh(&mut self) {
            match self.observe() {
                Ok(desktop) => *self = desktop,
                Err(err) if self.is_headless() => {
                    // Nobody can connect as long as this goes on, for example without logind.
                    let err = err.to_string();
                    if self.unknown_because != err {
                        log::warn!("No desktop can be found, so no server is started: {err}");
                        self.unknown_because = err;
                    }
                }
                Err(err) if session_has_ended(&self.sid) => {
                    log::warn!("The desktop is gone, and no other can be found yet: {err}");
                    *self = Self::default();
                }
                Err(err) => log::warn!("The desktop stays as it was, it cannot be observed: {err}"),
            }
        }

        /// Only whose session is on the screen, for a server child that does without its desktop.
        pub fn refresh_account(&mut self) {
            if !self.sid.is_empty() && session_on_screen(&self.sid).is_some() {
                return;
            }
            match controlled_session(&self.sid) {
                Ok([sid, uid, username, protocol, _]) => {
                    *self = Self { sid, uid, username, protocol, ..Self::default() }.without_screen();
                }
                Err(err) if !self.is_headless() && session_has_ended(&self.sid) => {
                    log::warn!("The session is gone, and no other can be found yet: {err}");
                    *self = Self::default().without_screen();
                }
                Err(err) => log::debug!("The account at the screen stays as it was: {err}"),
            }
        }

        fn observe(&self) -> ResultType<Self> {
            let mut desktop = self.clone();
            let on_screen = match self.sid.as_str() {
                "" => None,
                // Nothing but its account is known, so everything has to be found anew.
                _ if self.is_left_alone => None,
                sid => session_on_screen(sid),
            };
            if on_screen.is_none() {
                let [sid, uid, username, protocol, kind] = controlled_session(&self.sid)?;
                if sid.is_empty() {
                    return Ok(Self::default());
                }
                if desktop.sid != sid || desktop.is_left_alone {
                    desktop = Self::default();
                }
                desktop.sid = sid;
                desktop.uid = uid;
                desktop.username = username;
                desktop.protocol = protocol;
                desktop.is_text_login = matches!(kind.as_str(), "tty" | "unspecified");
                desktop.get_home();
            }
            match desktop.refresh_selected_environment(on_screen) {
                Ok(()) => Ok(desktop),
                Err(err) if desktop.sid == self.sid => Err(err),
                Err(err) => {
                    // The former desktop is gone, and the new one is not known yet.
                    log::warn!("Session {} cannot be observed yet: {err}", desktop.sid);
                    Ok(Self::default())
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Else nobody gets in at such a login screen with the password of hardened.1.
        #[test]
        fn without_its_screen_a_login_screen_keeps_the_password_that_opens_it() {
            for (username, protocol, is_of_root) in
                [("gdm", "wayland", true), ("sddm", "wayland", true), ("gdm", "x11", false), ("owner", "wayland", false)]
            {
                let desktop = Desktop { username: username.into(), protocol: protocol.into(), ..Default::default() };
                let without = desktop.without_screen();
                assert_eq!((desktop.was_of_root(), without.was_of_root()), (is_of_root, is_of_root), "{username}");
                assert!(!without.is_wayland() && without.is_left_alone && !desktop.is_left_alone);
                assert_eq!(without.without_screen().was_of_root(), is_of_root);
            }
        }

        #[test]
        fn r_s11hs_x11_socket_names_and_ambiguity_fail_closed() {
            assert_eq!(
                canonical_x11_socket_display_number(OsStr::new("X0")),
                Some(0)
            );
            assert_eq!(
                canonical_x11_socket_display_number(OsStr::new("X17")),
                Some(17)
            );
            for invalid in ["", "X", "X00", "X+1", "X-1", "X1.0", "x1", "Xone"] {
                assert_eq!(
                    canonical_x11_socket_display_number(OsStr::new(invalid)),
                    None,
                    "accepted {invalid:?}"
                );
            }
        }

        /// A folder like /tmp/.X11-unix, with an X server behind each of these displays.
        fn with_displays(displays: &[u32], test: impl FnOnce(&Path)) {
            let folder = std::env::temp_dir().join(format!("displays-{}", hbb_common::uuid::Uuid::new_v4()));
            fs::create_dir(&folder).unwrap();
            let servers: Vec<_> = displays
                .iter()
                .map(|display| {
                    std::os::unix::net::UnixListener::bind(folder.join(format!("X{display}"))).unwrap()
                })
                .collect();
            test(&folder);
            drop(servers);
            fs::remove_dir_all(&folder).unwrap();
        }

        fn find(
            directory: &Path,
            limit: Duration,
            former: Option<u32>,
            server_behind: impl Fn(&fs::Metadata, &Path) -> Option<X11Server>,
        ) -> ResultType<Option<u32>> {
            let deadline = Instant::now() + limit;
            let uid = hbb_common::users::get_effective_uid();
            X11DisplaySearch { directory, uid, deadline, server_behind }.find(former)
        }

        const LONG: Duration = Duration::from_secs(60);

        #[test]
        fn a_file_that_vanishes_does_not_hide_the_display() {
            with_displays(&[1500, 1501, 1502, 1503], |folder| {
                let found = find(folder, LONG, None, |_, path| {
                    // The others go while the first one is looked at. Those of another account can do that.
                    for display in 1500..1504 {
                        let other = folder.join(format!("X{display}"));
                        if other != path {
                            fs::remove_file(other).unwrap();
                        }
                    }
                    Some(X11Server::InSession)
                });
                let display = found.unwrap().unwrap();
                assert!(folder.join(format!("X{display}")).exists());
            });
        }

        #[test]
        fn more_files_than_the_time_is_enough_for_do_not_hide_the_display() {
            with_displays(&[2, 1500], |folder| {
                let no_time = Duration::ZERO;
                let in_session = |_: &fs::Metadata, _: &Path| Some(X11Server::InSession);
                assert_eq!(find(folder, no_time, None, in_session).unwrap(), Some(2));
                assert_eq!(find(folder, no_time, Some(1500), in_session).unwrap(), Some(1500));
                // Without an answer, "nothing" would end the server of this desktop.
                assert!(find(folder, no_time, None, |_, _| None).is_err());
                // The former one is gone. Holding it would show a dead desktop for as long as they like.
                assert_eq!(find(folder, no_time, Some(2), |_, _| None).unwrap(), None);
                assert_eq!(find(folder, LONG, None, |_, _| None).unwrap(), None);
            });
        }

        #[test]
        fn a_second_x_server_in_the_session_does_not_hide_the_first() {
            with_displays(&[0, 1, 5], |folder| {
                let in_session = |_: &fs::Metadata, _: &Path| Some(X11Server::InSession);
                assert_eq!(find(folder, LONG, Some(1), in_session).unwrap(), Some(1));
                assert_eq!(find(folder, LONG, None, in_session).unwrap(), Some(0));
                assert_eq!(find(folder, LONG, Some(7), in_session).unwrap(), Some(0));
                let of_user = |_: &fs::Metadata, _: &Path| Some(X11Server::OfUser);
                assert_eq!(find(folder, LONG, Some(5), of_user).unwrap(), Some(5));
                assert_eq!(find(folder, LONG, None, of_user).unwrap(), None);
                // The one of the session comes before one that a service of the user has started.
                let mixed = |_: &fs::Metadata, path: &Path| {
                    Some(if path.ends_with("X5") { X11Server::InSession } else { X11Server::OfUser })
                };
                assert_eq!(find(folder, LONG, Some(0), mixed).unwrap(), Some(5));
            });
        }

        #[test]
        fn r_s11hs_x11_server_principal_is_selected_user_or_root() {
            assert!(x11_server_uid_is_admissible(1000, 1000));
            assert!(x11_server_uid_is_admissible(0, 1000));
            assert!(!x11_server_uid_is_admissible(999, 1000));
        }

        #[test]
        fn r_s11hs_x11_socket_peer_cgroup_is_the_exact_session_scope() {
            assert!(cgroup_v2_path_has_exact_session_scope(
                b"0::/user.slice/user-1000.slice/session-2.scope\n",
                "session-2.scope"
            ));
            assert!(cgroup_v2_path_has_exact_session_scope(
                b"7:cpu:/legacy\n0::/user.slice/user-1000.slice/session-c7.scope\n",
                "session-c7.scope"
            ));
            for invalid in [
                b"0::/system.slice/docker.scope\n".as_slice(),
                b"0::/user.slice/user-1000.slice/session-3.scope\n".as_slice(),
                b"0::/user.slice/user-1000.slice/session-2.scope/child\n".as_slice(),
                b"0::/user.slice/user-1000.slice/session-2.scope (deleted)\n".as_slice(),
                b"0::/user.slice/user-1000.slice/session-2.scope".as_slice(),
                b"0:cpu:/user.slice/user-1000.slice/session-2.scope\n".as_slice(),
                b"0::/user.slice/user-1000.slice/session-2.scope\n0::/other\n".as_slice(),
            ] {
                assert!(
                    !cgroup_v2_path_has_exact_session_scope(invalid, "session-2.scope"),
                    "accepted {invalid:?}"
                );
            }
        }

        fn program(kind: DesktopProcessKind, environ: &str) -> DesktopProcessEnvironment {
            DesktopProcessEnvironment { pid: 10, kind, environ: environ.as_bytes().to_vec() }
        }

        #[test]
        fn a_helper_of_the_desktop_that_starts_again_does_not_replace_the_server() {
            const BUS: &str = "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\0";
            let portal = format!("WAYLAND_DISPLAY=wayland-0\0{BUS}");
            let mut desktop = Desktop {
                sid: "2".to_owned(),
                uid: "1000".to_owned(),
                protocol: DISPLAY_SERVER_WAYLAND.to_owned(),
                ..Default::default()
            };
            let mut served = ServiceChildDesktopIdentity::default();
            let mut look = |environs: &[(DesktopProcessKind, &str)]| {
                let environments = environs.iter().map(|(kind, environ)| program(*kind, environ)).collect();
                desktop.get_environment_wayland(&DesktopProcessSnapshot { environments });
                let is_replaced = update_service_child_desktop_identity(&mut served, &desktop);
                (is_replaced, desktop.display.clone(), desktop.wl_display.clone(), desktop.dbus.clone())
            };
            let bus = "unix:path=/run/user/1000/bus".to_owned();
            let without_x = |is_replaced| (is_replaced, String::new(), "wayland-0".to_owned(), bus.clone());
            assert_eq!(look(&[(DesktopProcessKind::Portal, &portal)]), without_x(true));
            assert_eq!(look(&[]), without_x(false), "the portal is gone");
            assert_eq!(look(&[(DesktopProcessKind::Portal, "LANG=C\0")]), without_x(false));
            assert_eq!(look(&[(DesktopProcessKind::Portal, &portal)]), without_x(false));

            // Plasma names the display of Xwayland before that runs, but not to every program.
            let with_x = |is_replaced| (is_replaced, ":0".to_owned(), "wayland-0".to_owned(), bus.clone());
            let kded = "DISPLAY=:0\0XAUTHORITY=/run/user/1000/xauth\0";
            let both = [(DesktopProcessKind::Portal, portal.as_str()), (DesktopProcessKind::Kded, kded)];
            assert_eq!(look(&both), with_x(true));
            assert_eq!(look(&[(DesktopProcessKind::Portal, &portal)]), with_x(false));
            assert_eq!(look(&[]), with_x(false));

            // Another value is a change, and nothing of the former display is taken over to the next.
            let portal = "WAYLAND_DISPLAY=wayland-1\0";
            let expected = (true, ":0".to_owned(), "wayland-1".to_owned(), bus.clone());
            assert_eq!(look(&[(DesktopProcessKind::Portal, portal)]), expected);
            let ibus = "DISPLAY=:7\0XAUTHORITY=/run/user/1000/other\0";
            let expected = (true, ":7".to_owned(), String::new(), String::new());
            assert_eq!(look(&[(DesktopProcessKind::Ibus, ibus)]), expected);
        }

        #[test]
        fn the_cookie_of_an_x_display_stays_while_no_program_names_one() {
            let file = std::env::temp_dir().join(format!("xauth-{}", hbb_common::uuid::Uuid::new_v4()));
            fs::write(&file, "").unwrap();
            let file = file.to_str().unwrap();
            let mut desktop = Desktop { uid: "none".to_owned(), display: ":0".to_owned(), ..Default::default() };
            let mut look = |xauth: Option<&str>| {
                let environ = xauth.map(|xauth| format!("DISPLAY=:0\0XAUTHORITY={xauth}\0"));
                let environments =
                    environ.iter().map(|environ| program(DesktopProcessKind::XfcePanel, environ)).collect();
                desktop.get_xauth_x11(&DesktopProcessSnapshot { environments });
                desktop.xauth.clone()
            };
            assert_eq!(look(Some("/only/in/a/container")), "/only/in/a/container");
            assert_eq!(look(Some(file)), file);
            assert_eq!(look(None), file);
            assert_eq!(look(Some("/only/in/a/container")), file);
            fs::remove_file(file).unwrap();
        }

        #[test]
        fn r_s11e43_headless_state_is_derived_from_the_selected_session() {
            let mut desktop = Desktop::default();
            assert!(desktop.is_headless());

            desktop.sid = "selected-session".to_owned();
            assert!(!desktop.is_headless());
        }

        #[test]
        fn test_desktop_env() {
            let mut d = Desktop::default();
            d.refresh();
            if d.username == "root" {
                assert_eq!(d.home, "/root");
            } else {
                if !d.username.is_empty() {
                    let home = super::super::get_env_var("HOME");
                    if !home.is_empty() {
                        assert_eq!(d.home, home);
                    } else {
                        //
                    }
                }
            }
        }

        #[test]
        fn r_s11c10_proc_environ_value_matches_exact_key() {
            let environ = b"DISPLAY=:1\0DISPLAY_SUFFIX=bad\0XAUTHORITY=/tmp/auth\0";
            assert_eq!(
                proc_environ_value(environ, "DISPLAY"),
                Some(":1".to_string())
            );
            assert_eq!(
                proc_environ_value(environ, "XAUTHORITY"),
                Some("/tmp/auth".to_string())
            );
            assert_eq!(proc_environ_value(environ, "MISSING"), None);
            assert_eq!(proc_environ_value(environ, "BAD=KEY"), None);
        }

        #[test]
        fn r_s11c10_non_login_shell_detection_is_path_based() {
            assert!(is_non_login_shell(Path::new("/bin/false")));
            assert!(is_non_login_shell(Path::new("/usr/sbin/nologin")));
            assert!(is_non_login_shell(Path::new("/sbin/nologin")));
            assert!(!is_non_login_shell(Path::new("/bin/bash")));
        }

        /// In many containers the user of the desktop has such a shell, too.
        #[test]
        fn a_desktop_that_starts_this_program_itself_is_no_login_screen() {
            for (is_started_by_service, shell, expected) in [
                (true, "/bin/false", true),
                (true, "/bin/bash", false),
                (false, "/bin/false", false),
                (false, "/usr/sbin/nologin", false),
            ] {
                assert_eq!(is_account_of_login_screen(is_started_by_service, Path::new(shell)), expected, "{shell}");
            }
        }
    }
}

const SYSTEMCTL_PATHS: [&str; 2] = ["/usr/bin/systemctl", "/bin/systemctl"];

pub fn schedule_reopen_after_service_stop(secs: u32) {
    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(e) => {
            log::error!("Failed to get current exe: {}", e);
            return;
        }
    };

    let mut command = Command::new(&exe);
    command
        .arg(REOPEN_AFTER_SERVICE_STOP_ARG)
        .arg(secs.to_string());
    if let Err(err) = configure_command_close_nonstdio_on_exec(&mut command) {
        log::warn!("Failed to constrain RustDesk reopen descriptors: {}", err);
        return;
    }
    if let Err(err) = command.spawn() {
        log::warn!("Failed to schedule RustDesk reopen: {}", err);
    }
}

pub fn reopen_after_service_stop(secs: u32) {
    std::thread::sleep(Duration::from_secs(secs as u64));
    match std::env::current_exe() {
        Ok(exe) => {
            let mut command = Command::new(exe);
            if let Err(err) = configure_command_close_nonstdio_on_exec(&mut command) {
                log::warn!("Failed to constrain RustDesk reopen descriptors: {}", err);
                return;
            }
            if let Err(err) = command.spawn() {
                log::warn!("Failed to reopen RustDesk after service stop: {}", err);
            }
        }
        Err(err) => {
            log::warn!("Failed to resolve current executable for reopen: {}", err);
        }
    }
}

fn trusted_fixed_executable_path(path: &Path) -> Option<PathBuf> {
    hbb_common::platform::trusted_executable::resolve(path)
}

fn trusted_command_path(paths: &'static [&'static str]) -> Option<PathBuf> {
    paths
        .iter()
        .find_map(|path| trusted_fixed_executable_path(Path::new(path)))
}

fn xrandr_path() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(path) = resolution_tests::XRANDR.lock().unwrap().clone() {
        return Some(path);
    }
    trusted_command_path(&XRANDR_PATHS)
}

fn systemctl_path() -> Option<PathBuf> {
    trusted_command_path(&SYSTEMCTL_PATHS)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SystemctlServiceAction {
    Enable,
    Start,
    Disable,
    Stop,
}

impl SystemctlServiceAction {
    fn verb(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Start => "start",
            Self::Disable => "disable",
            Self::Stop => "stop",
        }
    }
}

fn systemctl_service_unit(app_name: &str) -> Option<String> {
    const MAX_APP_NAME_LEN: usize = 64;

    let bytes = app_name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_APP_NAME_LEN
        || !bytes[0].is_ascii_alphabetic()
        || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    {
        return None;
    }
    Some(format!("{}.service", app_name.to_ascii_lowercase()))
}

fn configure_systemctl_environment(command: &mut Command) {
    command.env_clear();
}

fn configure_systemctl_command(command: &mut Command, action: SystemctlServiceAction, unit: &str) {
    configure_systemctl_environment(command);
    command
        .args([
            "--system",
            "--no-pager",
            "--no-ask-password",
            "--",
            action.verb(),
            unit,
        ])
        .stdin(std::process::Stdio::null());
}

fn systemctl_service(action: SystemctlServiceAction, app_name: &str) -> bool {
    let Some(unit) = systemctl_service_unit(app_name) else {
        log::error!("Refusing invalid systemctl service application name: {app_name:?}");
        return false;
    };
    let Some(systemctl) = systemctl_path() else {
        log::error!("systemctl was not found at a trusted fixed path");
        return false;
    };
    let mut command = Command::new(systemctl);
    configure_systemctl_command(&mut command, action, &unit);
    if let Err(err) = configure_command_close_nonstdio_on_exec(&mut command) {
        log::error!(
            "Failed to constrain systemctl {} {unit} descriptors: {err}",
            action.verb()
        );
        return false;
    }
    match command.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            log::error!(
                "systemctl {} {unit} failed with status {status}",
                action.verb()
            );
            false
        }
        Err(err) => {
            log::error!("Failed to run systemctl {} {unit}: {err}", action.verb());
            false
        }
    }
}

pub fn uninstall_service(show_new_window: bool, _: bool) -> bool {
    if systemctl_path().is_none() {
        // Failed when installed + flutter run + started by `show_new_window`.
        return false;
    }
    log::info!("Uninstalling service...");
    let app_name = crate::get_app_name();
    if !systemctl_service(SystemctlServiceAction::Disable, &app_name) {
        return false;
    }
    if !systemctl_service(SystemctlServiceAction::Stop, &app_name) {
        return false;
    }
    // Stopping the service can terminate child processes before this branch runs.
    if show_new_window {
        schedule_reopen_after_service_stop(2);
    }
    std::process::exit(0);
}

pub fn install_service() -> bool {
    let _installing = crate::platform::InstallingService::new();
    if systemctl_path().is_none() {
        return false;
    }
    log::info!("Installing service...");
    let app_name = crate::get_app_name();
    if !systemctl_service(SystemctlServiceAction::Enable, &app_name) {
        return false;
    }
    if !systemctl_service(SystemctlServiceAction::Start, &app_name) {
        log::error!("Failed to enable/start the {app_name} service");
        return false;
    }
    true
}

#[cfg(test)]
mod service_lifecycle_tests {
    use super::*;

    #[test]
    fn r_s11c10_service_lifecycle_uses_absolute_systemctl_candidates() {
        for path in SYSTEMCTL_PATHS {
            assert!(Path::new(path).is_absolute());
            assert!(path.ends_with("/systemctl"));
        }
    }

    #[test]
    fn r_s11e41_systemctl_service_actions_and_unit_are_exact() {
        let cases = [
            (SystemctlServiceAction::Enable, "enable"),
            (SystemctlServiceAction::Start, "start"),
            (SystemctlServiceAction::Disable, "disable"),
            (SystemctlServiceAction::Stop, "stop"),
        ];
        for (action, verb) in cases {
            let mut command = Command::new("/usr/bin/systemctl");
            configure_systemctl_command(&mut command, action, "rustdesk.service");
            let arguments: Vec<_> = command.get_args().collect();
            assert_eq!(
                arguments,
                [
                    "--system",
                    "--no-pager",
                    "--no-ask-password",
                    "--",
                    verb,
                    "rustdesk.service",
                ]
            );
        }

        assert_eq!(
            systemctl_service_unit("RustDesk-Haggai7").as_deref(),
            Some("rustdesk-haggai7.service")
        );
        for invalid in [
            "",
            "-rustdesk",
            "rustdesk-",
            "rustdesk.service",
            "rust/desk",
            "rust desk",
            "rüstdesk",
        ] {
            assert!(systemctl_service_unit(invalid).is_none(), "{invalid:?}");
        }
        assert!(systemctl_service_unit(&format!("r{}", "a".repeat(63))).is_some());
        assert!(systemctl_service_unit(&format!("r{}", "a".repeat(64))).is_none());
    }

    #[test]
    fn r_s11e41_systemctl_child_excludes_inherited_environment() {
        const ROLE: &str = "RUSTDESK_TEST_SYSTEMCTL_ENVIRONMENT_ROLE";
        const TEST_NAME: &str = "platform::linux::service_lifecycle_tests::r_s11e41_systemctl_child_excludes_inherited_environment";
        const HOSTILE_BUS: &str = "unix:path=/tmp/rustdesk-hostile-systemctl-system-bus";
        const HOSTILE_UNIT_PATH: &str = "/tmp/rustdesk-hostile-systemctl-units";

        match std::env::var(ROLE).as_deref() {
            Ok("launcher") => {
                assert_eq!(
                    std::env::var("DBUS_SYSTEM_BUS_ADDRESS").as_deref(),
                    Ok(HOSTILE_BUS)
                );
                assert_eq!(std::env::var("SYSTEMCTL_FORCE_BUS").as_deref(), Ok("1"));
                assert_eq!(
                    std::env::var("SYSTEMD_UNIT_PATH").as_deref(),
                    Ok(HOSTILE_UNIT_PATH)
                );
                assert_eq!(std::env::var("SYSTEMD_PAGER").as_deref(), Ok("/bin/sh"));
                assert_eq!(std::env::var("SYSTEMD_OFFLINE").as_deref(), Ok("1"));
                let mut worker = Command::new(std::env::current_exe().unwrap());
                configure_systemctl_environment(&mut worker);
                let status = worker
                    .env(ROLE, "worker")
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .status()
                    .unwrap();
                assert!(status.success());
            }
            Ok("worker") => {
                for variable in [
                    "DBUS_SYSTEM_BUS_ADDRESS",
                    "SYSTEMCTL_FORCE_BUS",
                    "SYSTEMD_UNIT_PATH",
                    "SYSTEMD_PAGER",
                    "SYSTEMD_OFFLINE",
                ] {
                    assert!(
                        std::env::var_os(variable).is_none(),
                        "{} survived",
                        variable
                    );
                }
                let unexpected: Vec<_> = std::env::vars_os()
                    .filter(|(key, _)| key != std::ffi::OsStr::new(ROLE))
                    .collect();
                assert!(
                    unexpected.is_empty(),
                    "unexpected environment: {:?}",
                    unexpected
                );
            }
            _ => {
                let status = Command::new(std::env::current_exe().unwrap())
                    .env(ROLE, "launcher")
                    .env("DBUS_SYSTEM_BUS_ADDRESS", HOSTILE_BUS)
                    .env("SYSTEMCTL_FORCE_BUS", "1")
                    .env("SYSTEMD_UNIT_PATH", HOSTILE_UNIT_PATH)
                    .env("SYSTEMD_PAGER", "/bin/sh")
                    .env("SYSTEMD_OFFLINE", "1")
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .status()
                    .unwrap();
                assert!(status.success());
            }
        }
    }

    #[test]
    fn r_s11c10_privileged_command_candidates_are_fixed_system_paths() {
        let command_sets: [&[&str]; 2] = [&XRANDR_PATHS, &SYSTEMCTL_PATHS];
        for paths in command_sets {
            for path in paths {
                assert!(Path::new(path).is_absolute());
                assert!(path.starts_with("/usr/bin/") || path.starts_with("/bin/"));
            }
        }
    }

    #[test]
    fn r_s11c10k_command_resolver_rejects_relative_parent_and_missing_paths() {
        assert!(trusted_command_path(&["sudo"]).is_none());
        assert!(trusted_command_path(&["/usr/bin/../bin/sudo"]).is_none());
        assert!(trusted_command_path(&["/definitely/not/rustdesk/sudo"]).is_none());
    }
}

pub fn check_autostart_config() -> ResultType<()> {
    // SECURITY: Use trusted home directory lookup via getpwuid instead of $HOME env var
    // to prevent confused-deputy attacks where an attacker manipulates environment variables.
    let home = match get_home_dir_trusted() {
        Some(p) => p.to_string_lossy().to_string(),
        None => {
            log::warn!("Failed to get trusted home directory for autostart config check");
            return Ok(());
        }
    };
    let app_name = crate::get_app_name().to_lowercase();
    let path = format!("{home}/.config/autostart");
    let file = format!("{path}/{app_name}.desktop");
    // https://github.com/rustdesk/rustdesk/issues/4863
    std::fs::remove_file(&file).ok();
    /*
        std::fs::create_dir_all(&path).ok();
        if !Path::new(&file).exists() {
            // write text to the desktop file
            let mut file = std::fs::File::create(&file)?;
            file.write_all(
                format!(
                    "
    [Desktop Entry]
    Type=Application
    Exec={app_name} --tray
    NoDisplay=false
            "
                )
                .as_bytes(),
            )?;
        }
        */
    Ok(())
}

/// Whether this process controls an X11 desktop. All others have no Wayland desktop to control, and
/// their windows use X11.
#[inline]
pub fn is_x11() -> bool {
    scrap::is_x11()
}

/// For the viewer: whether its own windows are on Wayland. GTK has chosen, so GTK is asked. `is_x11` only
/// tells how the server process reads the screen, and is true in every other process.
pub fn has_wayland_windows() -> bool {
    use gtk::{gdk::ffi::gdk_display_get_default, glib::gobject_ffi::g_type_name_from_instance};
    unsafe {
        let display = gdk_display_get_default();
        !display.is_null()
            && std::ffi::CStr::from_ptr(g_type_name_from_instance(display as _)).to_bytes() == b"GdkWaylandDisplay"
    }
}

const SELINUX_ENFORCE_PATHS: [&str; 2] = ["/sys/fs/selinux/enforce", "/selinux/enforce"];

#[inline]
pub fn is_selinux_enforcing() -> bool {
    selinux_enforcing_from_paths(&SELINUX_ENFORCE_PATHS)
}

fn selinux_enforcing_from_paths(paths: &[&str]) -> bool {
    for path in paths {
        if let Some(enforcing) = selinux_enforce_file_state(Path::new(path)) {
            return enforcing;
        }
    }
    false
}

fn selinux_enforce_file_state(path: &Path) -> Option<bool> {
    std::fs::read_to_string(path)
        .map(|contents| parse_selinux_enforce(&contents))
        .ok()
        .flatten()
}

fn selinux_enforce_file_is_enforcing(path: &Path) -> bool {
    selinux_enforce_file_state(path).unwrap_or(false)
}

fn parse_selinux_enforce(contents: &str) -> Option<bool> {
    match contents.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod selinux_tests {
    use super::*;

    #[test]
    fn r_s11c10_selinux_enforce_parser_accepts_only_kernel_enforcing_value() {
        assert_eq!(parse_selinux_enforce("1\n"), Some(true));
        assert_eq!(parse_selinux_enforce(" 1 "), Some(true));
        assert_eq!(parse_selinux_enforce("0\n"), Some(false));
        assert_eq!(parse_selinux_enforce("Enforcing\n"), None);
        assert_eq!(parse_selinux_enforce("Current mode: enforcing\n"), None);
        assert_eq!(parse_selinux_enforce("1 0\n"), None);
        assert_eq!(parse_selinux_enforce(""), None);
    }

    #[test]
    fn r_s11c10_selinux_enforce_file_read_fails_closed() {
        let missing = std::env::temp_dir().join(format!(
            "rustdesk-missing-selinux-enforce-{}",
            std::process::id()
        ));
        assert!(!selinux_enforce_file_is_enforcing(&missing));
    }

    #[test]
    fn r_s11c10_selinux_enforce_paths_use_first_valid_state() {
        let root = std::env::temp_dir().join(format!(
            "rustdesk-selinux-enforce-{}",
            std::process::id()
        ));
        let primary = root.join("primary");
        let fallback = root.join("fallback");
        std::fs::create_dir_all(&root).unwrap();

        std::fs::write(&primary, "0\n").unwrap();
        std::fs::write(&fallback, "1\n").unwrap();
        assert!(!selinux_enforcing_from_paths(&[
            primary.to_str().unwrap(),
            fallback.to_str().unwrap()
        ]));

        std::fs::write(&primary, "unknown\n").unwrap();
        assert!(selinux_enforcing_from_paths(&[
            primary.to_str().unwrap(),
            fallback.to_str().unwrap()
        ]));

        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Get the app ID for shortcuts inhibitor permission.
/// Returns different ID based on whether running in Flatpak or native.
/// The ID must match the installed .desktop filename, as GNOME Shell's
/// inhibitShortcutsDialog uses `Shell.WindowTracker.get_window_app(window).get_id()`.
fn get_shortcuts_inhibitor_app_id() -> String {
    if is_flatpak() {
        // In Flatpak, FLATPAK_ID is set automatically by the runtime to the app ID
        // (e.g., "com.rustdesk.RustDesk"). This is the most reliable source.
        // Fall back to constructing from app name if not available.
        match std::env::var("FLATPAK_ID") {
            Ok(id) if !id.is_empty() => format!("{}.desktop", id),
            _ => {
                let app_name = crate::get_app_name();
                format!("com.{}.{}.desktop", app_name.to_lowercase(), app_name)
            }
        }
    } else {
        format!("{}.desktop", crate::get_app_name().to_lowercase())
    }
}

const PERMISSION_STORE_DEST: &str = "org.freedesktop.impl.portal.PermissionStore";
const PERMISSION_STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const PERMISSION_STORE_IFACE: &str = "org.freedesktop.impl.portal.PermissionStore";

/// Clear GNOME shortcuts inhibitor permission via D-Bus.
/// This allows the permission dialog to be shown again.
pub fn clear_gnome_shortcuts_inhibitor_permission() -> ResultType<()> {
    let app_id = get_shortcuts_inhibitor_app_id();
    log::info!(
        "Clearing shortcuts inhibitor permission for app_id: {}, is_flatpak: {}",
        app_id,
        is_flatpak()
    );

    let conn = dbus::blocking::Connection::new_session()?;
    let proxy = conn.with_proxy(
        PERMISSION_STORE_DEST,
        PERMISSION_STORE_PATH,
        std::time::Duration::from_secs(3),
    );

    // DeletePermission(s table, s id, s app) -> ()
    let result: Result<(), dbus::Error> = proxy.method_call(
        PERMISSION_STORE_IFACE,
        "DeletePermission",
        ("gnome", "shortcuts-inhibitor", app_id.as_str()),
    );

    match result {
        Ok(()) => {
            log::info!("Successfully cleared GNOME shortcuts inhibitor permission");
            Ok(())
        }
        Err(e) => {
            let err_name = e.name().unwrap_or("");
            // If the permission doesn't exist, that's also fine
            if err_name == "org.freedesktop.portal.Error.NotFound"
                || err_name == "org.freedesktop.DBus.Error.UnknownObject"
                || err_name == "org.freedesktop.DBus.Error.ServiceUnknown"
            {
                log::info!(
                    "GNOME shortcuts inhibitor permission was not set ({})",
                    err_name
                );
                Ok(())
            } else {
                bail!("Failed to clear permission: {}", e)
            }
        }
    }
}

/// Only KWin keeps a changed resolution when it ends. GNOME and the X server forget it.
pub fn recover_resolutions() {
    plasma::recover_resolutions();
}

/// The resolution that a monitor has without viewers, if that can be another one than now: only KWin keeps the one of a session
/// that was cut off.
pub fn own_resolution(name: &str) -> Option<Resolution> {
    if is_x11() || !plasma::is_plasma() {
        return None;
    }
    plasma::own_resolution(name)
        .map_err(|err| log::error!("The own resolution of {name} is not known, so the present one counts: {err}"))
        .ok()
}

/// Plasma closes every window before it ends the desktop. Other desktops leave them alone.
pub fn is_desktop_ending() -> bool {
    plasma::is_ending()
}

/// Check if GNOME shortcuts inhibitor permission exists.
pub fn has_gnome_shortcuts_inhibitor_permission() -> bool {
    let app_id = get_shortcuts_inhibitor_app_id();

    let conn = match dbus::blocking::Connection::new_session() {
        Ok(c) => c,
        Err(e) => {
            log::debug!("Failed to connect to session bus: {}", e);
            return false;
        }
    };
    let proxy = conn.with_proxy(
        PERMISSION_STORE_DEST,
        PERMISSION_STORE_PATH,
        std::time::Duration::from_secs(3),
    );

    // Lookup(s table, s id) -> (a{sas} permissions, v data)
    // We only need the permissions dict; check if app_id is a key.
    let result: Result<
        (
            std::collections::HashMap<String, Vec<String>>,
            dbus::arg::Variant<Box<dyn dbus::arg::RefArg>>,
        ),
        dbus::Error,
    > = proxy.method_call(
        PERMISSION_STORE_IFACE,
        "Lookup",
        ("gnome", "shortcuts-inhibitor"),
    );

    match result {
        Ok((permissions, _)) => {
            let found = permissions.contains_key(&app_id);
            log::debug!(
                "Shortcuts inhibitor permission lookup: app_id={}, found={}, keys={:?}",
                app_id,
                found,
                permissions.keys().collect::<Vec<_>>()
            );
            found
        }
        Err(e) => {
            log::debug!("Failed to query shortcuts inhibitor permission: {}", e);
            false
        }
    }
}
