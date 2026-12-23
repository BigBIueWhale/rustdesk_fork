//! For tests on Linux: from now on, no thread of this process can change a file, a folder or a link anywhere, or listen
//! for connections. A system call that would do so ends the process with `ENDED`, and names itself. It does not matter
//! whether it would have succeeded, or whether the program would have hidden an error.

use super::libc::{self, c_int, c_long, c_void, sock_filter};

pub(crate) const ENDED: c_int = 99;

const FORBIDDEN: &[c_long] = &[
    libc::SYS_creat, libc::SYS_openat2, libc::SYS_mkdir, libc::SYS_mkdirat, libc::SYS_mknod, libc::SYS_mknodat,
    libc::SYS_rename, libc::SYS_renameat, libc::SYS_renameat2, libc::SYS_unlink, libc::SYS_unlinkat, libc::SYS_rmdir,
    libc::SYS_link, libc::SYS_linkat, libc::SYS_symlink, libc::SYS_symlinkat, libc::SYS_truncate, libc::SYS_ftruncate,
    libc::SYS_fallocate, libc::SYS_chmod, libc::SYS_fchmod, libc::SYS_fchmodat, libc::SYS_chown, libc::SYS_fchown,
    libc::SYS_lchown, libc::SYS_fchownat, libc::SYS_utime, libc::SYS_utimes, libc::SYS_utimensat, libc::SYS_futimesat,
    libc::SYS_setxattr, libc::SYS_lsetxattr, libc::SYS_fsetxattr, libc::SYS_removexattr, libc::SYS_lremovexattr,
    libc::SYS_fremovexattr, libc::SYS_mount, libc::SYS_io_uring_setup, libc::SYS_listen,
];
const OPENS_TO_CHANGE: c_int = libc::O_WRONLY | libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC;

/// Where the kernel puts them for a filter: the number, and the lower half of an argument.
const NUMBER: u32 = 0;
const fn argument(index: u32) -> u32 {
    16 + 8 * index
}

fn step(code: u32, k: u32) -> sock_filter {
    sock_filter { code: code as u16, jt: 0, jf: 0, k }
}

/// Goes on with the next step, or leaves this one out if `code` does not apply to `k`.
fn only_if(code: u32, k: u32) -> sock_filter {
    sock_filter { jt: 0, jf: 1, ..step(libc::BPF_JMP | code | libc::BPF_K, k) }
}

fn filter() -> Vec<sock_filter> {
    let load = |at| step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at);
    let end = |with| step(libc::BPF_RET | libc::BPF_K, with);
    let mut steps = vec![load(NUMBER)];
    for number in FORBIDDEN {
        steps.extend([only_if(libc::BPF_JEQ, *number as u32), end(libc::SECCOMP_RET_TRAP)]);
    }
    for (number, flags) in [(libc::SYS_open, argument(1)), (libc::SYS_openat, argument(2))] {
        let look = [
            load(flags),
            only_if(libc::BPF_JSET, OPENS_TO_CHANGE as u32),
            end(libc::SECCOMP_RET_TRAP),
            end(libc::SECCOMP_RET_ALLOW),
        ];
        let is_other = sock_filter { jf: look.len() as u8, ..only_if(libc::BPF_JEQ, number as u32) };
        steps.push(is_other);
        steps.extend(look);
    }
    steps.push(end(libc::SECCOMP_RET_ALLOW));
    steps
}

/// Only calls that a signal handler may make.
extern "C" fn report(_: c_int, info: *mut libc::siginfo_t, _: *mut c_void) {
    // `si_syscall` lies behind three numbers, a gap and an address.
    let number = unsafe { info.cast::<u8>().add(24).cast::<c_int>().read() };
    let mut text = *b"system call     would change a file\n";
    let digits = [number / 100 % 10, number / 10 % 10, number % 10];
    for (at, digit) in digits.iter().enumerate() {
        text[12 + at] = b'0' + *digit as u8;
    }
    unsafe {
        libc::write(2, text.as_ptr().cast(), text.len());
        libc::_exit(ENDED);
    }
}

pub(crate) fn forbid() {
    let mut steps = filter();
    let program = libc::sock_fprog { len: steps.len() as u16, filter: steps.as_mut_ptr() };
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = report as extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) as usize;
        action.sa_flags = libc::SA_SIGINFO;
        assert_eq!(libc::sigaction(libc::SIGSYS, &action, std::ptr::null_mut()), 0);
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        let flags = libc::SECCOMP_FILTER_FLAG_TSYNC;
        assert_eq!(libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, flags, &program), 0);
    }
    // It has to work here, or the test that follows would prove nothing.
    let path = b"/tmp/no-file-changes\0".as_ptr().cast::<libc::c_char>();
    assert!(ends(|| unsafe { libc::mkdir(path, 0o700) }));
    assert!(ends(|| unsafe { libc::open(path, libc::O_CREAT | libc::O_WRONLY, 0o600) }));
    assert!(ends(|| unsafe { libc::rename(path, path) }));
    assert!(ends(|| unsafe { libc::unlink(path) }));
    assert!(!ends(|| unsafe { libc::open(path, libc::O_RDONLY) }));
}

/// Makes the call in a process of its own.
fn ends(call: impl Fn() -> c_int) -> bool {
    unsafe {
        let child = libc::fork();
        assert!(child >= 0);
        if child == 0 {
            call();
            libc::_exit(0);
        }
        let mut status = 0;
        assert_eq!(libc::waitpid(child, &mut status, 0), child);
        assert!(libc::WIFEXITED(status));
        libc::WEXITSTATUS(status) == ENDED
    }
}
