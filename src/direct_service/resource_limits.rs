use hbb_common::libc;
use std::io;

/// Apply the controlled server's fd ceiling before it listens (R-T1(a)).
///
/// The hard limit never changes, so an authorized child can still raise its own soft limit. On
/// Linux the inherited soft limit is only ever lowered. A macOS launchd job starts at a soft limit
/// of 256 (xnu `NOFILE`), which a full pre-key slot table exhausts by itself: `accept` and local
/// IPC would fail with EMFILE before the table refused anyone. The soft limit is raised to the
/// same ceiling there, within the inherited hard limit.
pub(super) fn enforce_fd_ceiling() -> io::Result<libc::rlimit> {
    const SOFT_NOFILE: libc::rlim_t = 8192;
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: fixed resource identifier and a valid writable rlimit.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "macos")]
    let soft = SOFT_NOFILE.min(limits.rlim_max);
    #[cfg(not(target_os = "macos"))]
    let soft = SOFT_NOFILE.min(limits.rlim_cur);
    if limits.rlim_cur != soft {
        limits.rlim_cur = soft;
        // SAFETY: the soft limit stays within the unchanged inherited hard limit.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(limits)
}
