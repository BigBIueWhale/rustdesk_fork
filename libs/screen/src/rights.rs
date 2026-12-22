//! What is left of root after the start.
//!
//! Each of the two processes keeps one right of root. Both use an account that nobody uses, and can make
//! no system calls but those that they need.

use std::io;

/// No system gives this number to an account: it lies above 2^31. Programs of one account may
/// send each other signals, so this must not be one that others use, such as `nobody`.
const ACCOUNT: u32 = 3_999_921_118;
/// Displayed buffers.
pub const CAP_SYS_ADMIN: u32 = 21;
/// Which console is displayed.
pub const CAP_SYS_TTY_CONFIG: u32 = 26;

fn done(result: libc::c_long) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// This process ends with the `service` from now on. `groups` may open the graphics cards, and
/// `requests` are the calls to devices that remain.
pub fn give_up(
    service: libc::pid_t,
    groups: &[libc::gid_t],
    capability: u32,
    requests: &[u32],
) -> io::Result<()> {
    #[repr(C)]
    struct Head(u32, i32);
    let keep = 1u32 << capability;
    // `_LINUX_CAPABILITY_VERSION_3`: two times effective, permitted and inheritable.
    let head = Head(0x2008_0522, 0);
    let sets = [[keep, keep, 0], [0u32; 3]];
    unsafe {
        done(libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0) as _)?;
        done(libc::setgroups(groups.len(), groups.as_ptr()) as _)?;
        done(libc::setresgid(ACCOUNT, ACCOUNT, ACCOUNT) as _)?;
        done(libc::setresuid(ACCOUNT, ACCOUNT, ACCOUNT) as _)?;
        done(libc::syscall(libc::SYS_capset, &head, sets.as_ptr()))?;
        done(libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) as _)?;
        done(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) as _)?;
        // The change of the account has removed every earlier wish of this kind.
        done(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) as _)?;
        if libc::getppid() != service {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "the service has ended",
            ));
        }
    }
    filter(requests)
}

/// How files are opened after the filter is in place.
pub const OPEN: libc::c_int = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;

fn filter(requests: &[u32]) -> io::Result<()> {
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as _;
    const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as _;
    const ANY_BIT: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as _;
    const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as _;
    let allow = libc::sock_filter {
        code: RETURN,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ALLOW,
    };
    let refuse = libc::sock_filter {
        code: RETURN,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
    };
    let load = |offset| libc::sock_filter {
        code: LOAD,
        jt: 0,
        jf: 0,
        k: offset,
    };
    // Skips the next instruction unless the loaded number is `k`.
    let only = |k| libc::sock_filter {
        code: EQUAL,
        jt: 0,
        jf: 1,
        k,
    };
    // The lower half of an argument in `seccomp_data`.
    let argument = |index: u32| load(16 + 8 * index);

    let mut program = vec![
        load(4),
        libc::sock_filter {
            code: EQUAL,
            jt: 1,
            jf: 0,
            k: ARCHITECTURE,
        },
        refuse,
        load(0),
    ];
    for call in [
        libc::SYS_ppoll,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_poll,
        libc::SYS_recvfrom,
        libc::SYS_sendmsg,
        libc::SYS_read,
        libc::SYS_pread64,
        libc::SYS_write,
        libc::SYS_close,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_nanosleep,
        libc::SYS_restart_syscall,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigprocmask,
        libc::SYS_sigaltstack,
        libc::SYS_exit_group,
    ] {
        program.extend([only(call as u32), allow]);
    }
    // Each of the three looks at one argument, and what does not fit is refused.
    let block = |call: libc::c_long, body: Vec<libc::sock_filter>| {
        let skip = libc::sock_filter {
            code: EQUAL,
            jt: 0,
            jf: body.len() as u8,
            k: call as u32,
        };
        std::iter::once(skip).chain(body)
    };
    program.extend(block(
        libc::SYS_openat,
        vec![argument(2), only(OPEN as u32), allow, refuse],
    ));
    program.extend(block(
        libc::SYS_mmap,
        vec![
            argument(2),
            libc::sock_filter {
                code: ANY_BIT,
                jt: 0,
                jf: 1,
                k: libc::PROT_EXEC as u32,
            },
            refuse,
            allow,
        ],
    ));
    let mut calls = vec![argument(1)];
    calls.extend(requests.iter().flat_map(|&request| [only(request), allow]));
    calls.push(refuse);
    program.extend(block(libc::SYS_ioctl, calls));
    program.push(refuse);

    let program = libc::sock_fprog {
        len: program.len() as u16,
        filter: program.as_mut_ptr(),
    };
    done(unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) as _ })
}
