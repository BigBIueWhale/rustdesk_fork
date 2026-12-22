//! Messages of plain numbers, and descriptors that come along, over a socket that keeps the borders of
//! messages.

use crate::{Message, MAX_DESCRIPTORS};
use std::{
    io,
    os::fd::{AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd},
};

/// One more than the buffers of a picture: the memory for the converted one.
pub const MAX_SENT: usize = MAX_DESCRIPTORS + 1;
/// Aligned for `cmsghdr`, with room for its head.
type Control = [u64; (MAX_SENT * 4 + 32) / 8 + 1];

/// Two ends of such a socket. This kind also tells when the partner has gone.
pub fn socket_pair() -> io::Result<[OwnedFd; 2]> {
    let mut pair = [0; 2];
    let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
    if unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, pair.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new, and nobody else knows their numbers.
    Ok(pair.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// The way between `rustdesk-screen` and the server process, with two ends for each: where requests go,
/// and where answers go. The first two are for `rustdesk-screen`.
///
/// A message through a socket can carry a descriptor, and whoever closes that last can have to wait for
/// as long as its sender has chosen. The sender would be a program with fewer rights. So requests come
/// through a pipe, which carries nothing but bytes, and nothing can be sent against the answers.
pub fn link() -> io::Result<([OwnedFd; 2], [OwnedFd; 2])> {
    let mut pipe = [0; 2];
    if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new, and nobody else knows their numbers.
    let [taken, asked] = pipe.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    // A process that hangs in a driver must not hold the server process up when the pipe is full.
    if unsafe { libc::fcntl(asked.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let [answers, answered] = socket_pair()?;
    if unsafe { libc::shutdown(answers.as_raw_fd(), libc::SHUT_RD) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(([taken, answers], [asked, answered]))
}

/// A call that a signal has interrupted is made again.
fn again(mut call: impl FnMut() -> isize) -> io::Result<usize> {
    loop {
        match call() {
            result if result >= 0 => return Ok(result as usize),
            _ => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
        }
    }
}

/// `flags` as for `sendmsg`.
pub fn send(
    socket: BorrowedFd,
    message: &impl Message,
    descriptors: &[BorrowedFd],
    flags: libc::c_int,
) -> io::Result<()> {
    let bytes = message.bytes();
    let mut part = libc::iovec {
        iov_base: bytes.as_ptr() as *mut _,
        iov_len: bytes.len(),
    };
    let mut control: Control = Default::default();
    let mut head: libc::msghdr = unsafe { std::mem::zeroed() };
    (head.msg_iov, head.msg_iovlen) = (&mut part, 1);
    if !descriptors.is_empty() {
        if descriptors.len() > MAX_SENT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let size = std::mem::size_of_val(descriptors) as u32;
        head.msg_control = control.as_mut_ptr().cast();
        head.msg_controllen = unsafe { libc::CMSG_SPACE(size) } as _;
        // SAFETY: `control` has room for the head and `MAX_SENT` descriptors.
        unsafe {
            let first = &mut *libc::CMSG_FIRSTHDR(&head);
            (first.cmsg_level, first.cmsg_type) = (libc::SOL_SOCKET, libc::SCM_RIGHTS);
            first.cmsg_len = libc::CMSG_LEN(size) as _;
            let target = libc::CMSG_DATA(first).cast::<libc::c_int>();
            for (index, descriptor) in descriptors.iter().enumerate() {
                target.add(index).write_unaligned(descriptor.as_raw_fd());
            }
        }
    }
    again(|| unsafe { libc::sendmsg(socket.as_raw_fd(), &head, flags | libc::MSG_NOSIGNAL) })
        .map(drop)
}

/// `None` for a message of another size. At the end of the partner it is an error.
pub fn receive<T: Message>(socket: BorrowedFd) -> io::Result<(Option<T>, Vec<OwnedFd>)> {
    let mut message = T::default();
    let bytes = message.bytes_mut();
    let size = bytes.len();
    let mut part = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: size,
    };
    let mut control: Control = Default::default();
    let mut head: libc::msghdr = unsafe { std::mem::zeroed() };
    (head.msg_iov, head.msg_iovlen) = (&mut part, 1);
    head.msg_control = control.as_mut_ptr().cast();
    head.msg_controllen = std::mem::size_of_val(&control) as _;
    // With `MSG_TRUNC`, the result is the real length of a message that is too long.
    let flags = libc::MSG_CMSG_CLOEXEC | libc::MSG_TRUNC;
    let length = again(|| unsafe { libc::recvmsg(socket.as_raw_fd(), &mut head, flags) })?;
    let mut descriptors = Vec::new();
    // SAFETY: the kernel has written the heads, and the macros stay inside of `control`.
    unsafe {
        let mut next = libc::CMSG_FIRSTHDR(&head);
        while let Some(cmsg) = next.as_ref() {
            if (cmsg.cmsg_level, cmsg.cmsg_type) == (libc::SOL_SOCKET, libc::SCM_RIGHTS) {
                let data = libc::CMSG_DATA(cmsg).cast::<libc::c_int>();
                let bytes = cmsg.cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                for index in 0..bytes / std::mem::size_of::<libc::c_int>() {
                    descriptors.push(OwnedFd::from_raw_fd(data.add(index).read_unaligned()));
                }
            }
            next = libc::CMSG_NXTHDR(&head, next);
        }
    }
    match length {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        length => Ok(((length == size).then_some(message), descriptors)),
    }
}

/// A call to the partner fails after this time.
pub fn limit(socket: BorrowedFd, time: std::time::Duration) -> io::Result<()> {
    let limit = libc::timeval {
        tv_sec: time.as_secs() as _,
        tv_usec: time.subsec_micros() as _,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        let size = std::mem::size_of_val(&limit) as libc::socklen_t;
        let address = (&limit as *const libc::timeval).cast();
        if unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, option, address, size) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Memory that two processes see. Its size is fixed for good: whoever made it shorter would end the
/// other one.
pub struct Shared {
    pub descriptor: OwnedFd,
    address: *mut libc::c_void,
    length: usize,
}

// SAFETY: the address belongs to this value alone.
unsafe impl Send for Shared {}

impl Shared {
    pub fn new(length: usize) -> io::Result<Self> {
        let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
        let descriptor =
            unsafe { libc::memfd_create(b"rustdesk-picture\0".as_ptr().cast(), flags) };
        if descriptor < 0 {
            return Err(io::Error::last_os_error());
        }
        let descriptor = unsafe { OwnedFd::from_raw_fd(descriptor) };
        let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        let fixed = unsafe {
            libc::ftruncate(descriptor.as_raw_fd(), length as _) == 0
                && libc::fcntl(descriptor.as_raw_fd(), libc::F_ADD_SEALS, seals) == 0
        };
        if !fixed {
            return Err(io::Error::last_os_error());
        }
        Self::map(descriptor, length, libc::PROT_READ)
    }

    /// The one that the partner has made.
    pub fn open(descriptor: OwnedFd) -> io::Result<Self> {
        let length = unsafe { libc::lseek(descriptor.as_raw_fd(), 0, libc::SEEK_END) };
        if length <= 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Self::map(descriptor, length as usize, libc::PROT_WRITE)
    }

    fn map(descriptor: OwnedFd, length: usize, access: libc::c_int) -> io::Result<Self> {
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                access,
                libc::MAP_SHARED,
                descriptor.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            descriptor,
            address,
            length,
        })
    }

    pub fn len(&self) -> usize {
        self.length
    }

    pub fn address(&self) -> *mut u8 {
        self.address.cast()
    }

    /// `target` has the same length.
    pub fn copy_to(&self, target: &mut [u8]) -> io::Result<()> {
        if target.len() != self.length {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: both have this length. The partner can write at the same time, and gets a torn
        // picture for that.
        unsafe { std::ptr::copy_nonoverlapping(self.address(), target.as_mut_ptr(), self.length) };
        Ok(())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.address, self.length) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Done, Request};
    use std::{fs::File, io::Write as _, os::fd::AsFd as _};

    #[test]
    fn the_server_process_can_send_no_descriptor() {
        let ([taken, answers], [asked, answered]) = link().unwrap();
        let null = File::open("/dev/null").unwrap();
        let flags = libc::MSG_DONTWAIT;
        for way in [&answered, &asked] {
            assert!(send(way.as_fd(), &Request::default(), &[null.as_fd()], flags).is_err());
        }
        send(answers.as_fd(), &Done { serial: 7, ..Default::default() }, &[null.as_fd()], flags).unwrap();
        let (answer, descriptors) = receive::<Done>(answered.as_fd()).unwrap();
        assert_eq!((answer.unwrap().serial, descriptors.len()), (7, 1));
        // Nobody takes the requests: that is an error, and nothing waits.
        let mut asked = File::from(asked);
        while asked.write(Request::default().bytes()).is_ok() {}
        drop(taken);
    }
}
