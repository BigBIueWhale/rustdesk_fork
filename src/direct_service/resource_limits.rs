use hbb_common::{libc, log};
use std::io;

/// Enough for `Room` at its full size and for the sessions beside it.
const WANTED: u64 = 16_384;
/// macOS refuses more than `OPEN_MAX` while the hard limit is infinite.
const MACOS_MOST: u64 = 10_240;

/// Raises the soft limit of file descriptors as far as the hard limit allows, and returns it.
///
/// Shells and launchd start programs with 1024 or 256, for programs that still use `select`. The
/// connections of strangers alone can need more. The hard limit stays as it is, and so does a soft
/// limit that is high enough.
pub(super) fn raise_descriptor_limit() -> io::Result<usize> {
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: fixed resource identifier and a valid writable rlimit.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let wanted = if cfg!(target_os = "macos") {
        MACOS_MOST
    } else {
        WANTED
    };
    let raised = limits.rlim_max.min(wanted as libc::rlim_t);
    if limits.rlim_cur < raised {
        let inherited = limits.rlim_cur;
        limits.rlim_cur = raised;
        // SAFETY: the soft limit stays within the unchanged inherited hard limit.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) } != 0 {
            log::warn!(
                "The limit of {inherited} file descriptors could not be raised: {}",
                io::Error::last_os_error()
            );
            limits.rlim_cur = inherited;
        }
    }
    Ok(usize::try_from(limits.rlim_cur).unwrap_or(usize::MAX))
}
