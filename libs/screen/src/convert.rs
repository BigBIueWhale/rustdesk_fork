//! Buffers in the layout of a graphics card become a plain picture in a process of their own.
//!
//! The libraries of the graphics driver read settings of the user and load what these name, and a driver
//! can crash. The server process has secrets and all sessions, so they do not belong into it. The process
//! here has the rights of the user, none of his settings, and nothing but the buffers and the memory for
//! the result.

use crate::{
    wire::{self, Shared},
    Converted, Picture, OK,
};
use std::{
    io,
    os::{
        fd::{AsFd as _, BorrowedFd, OwnedFd},
        unix::process::CommandExt as _,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

/// The first picture includes the start of the driver.
const LIMIT: Duration = Duration::from_secs(5);

struct Process {
    child: Option<Child>,
    socket: OwnedFd,
    /// Where the pictures arrive. The process has it already.
    memory: Option<Shared>,
}

/// Starts the process when it is needed, and again after a failure.
pub struct Converter {
    program: PathBuf,
    card: u32,
    serial: u32,
    process: Option<Process>,
}

impl Converter {
    /// `card` is the one that shows the picture.
    pub fn new(program: PathBuf, card: u32) -> Self {
        Self {
            program,
            card,
            serial: 0,
            process: None,
        }
    }

    /// `target` gets blue, green, red, and an unused byte for each pixel of the monitor.
    pub fn convert(
        &mut self,
        picture: &Picture,
        buffers: &[OwnedFd],
        target: &mut [u8],
    ) -> io::Result<()> {
        let result = self.try_convert(picture, buffers, target);
        // What the driver has said is an answer. After anything else, its state is unknown.
        if matches!(&result, Err(err) if err.kind() != io::ErrorKind::Unsupported) {
            self.process = None;
        }
        result
    }

    fn try_convert(
        &mut self,
        picture: &Picture,
        buffers: &[OwnedFd],
        target: &mut [u8],
    ) -> io::Result<()> {
        self.serial = self.serial.wrapping_add(1);
        let process = match &mut self.process {
            Some(process) => process,
            none => none.insert(Process::start(&self.program, self.card)?),
        };
        let mut request = Picture {
            serial: self.serial,
            ..*picture
        };
        let mut descriptors: Vec<BorrowedFd> =
            buffers.iter().map(|buffer| buffer.as_fd()).collect();
        let is_new = process
            .memory
            .as_ref()
            .map_or(true, |memory| memory.len() != target.len());
        if is_new {
            process.memory = Some(Shared::new(target.len())?);
        }
        let Some(memory) = &process.memory else {
            return Err(io::ErrorKind::Other.into());
        };
        if is_new {
            descriptors.push(memory.descriptor.as_fd());
            request.new_memory = 1;
        }
        wire::send(process.socket.as_fd(), &request, &descriptors, 0)?;
        let (answer, _) = wire::receive::<Converted>(process.socket.as_fd())?;
        match answer {
            Some(answer) if answer.serial != self.serial => Err(io::ErrorKind::InvalidData.into()),
            Some(answer) if answer.status == OK => memory.copy_to(target),
            Some(answer) => Err(io::Error::new(io::ErrorKind::Unsupported, answer.reason())),
            None => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

impl Process {
    fn start(program: &std::path::Path, card: u32) -> io::Result<Self> {
        let [socket, of_the_child] = wire::socket_pair()?;
        wire::limit(socket.as_fd(), LIMIT)?;
        let mut command = Command::new(program);
        // Without HOME, no library finds settings of the user, nor a place to keep its programs in.
        command
            .args(["convert", &card.to_string()])
            .current_dir("/")
            .env_clear()
            .env("MESA_SHADER_CACHE_DISABLE", "true")
            .env("__GL_SHADER_DISK_CACHE", "0")
            .stdin(Stdio::from(of_the_child))
            .stdout(Stdio::null());
        // SAFETY: one system call. The standard descriptors are all that the process gets.
        unsafe {
            command.pre_exec(|| {
                let first = libc::STDERR_FILENO + 1;
                if libc::syscall(
                    libc::SYS_close_range,
                    first,
                    libc::c_uint::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) != 0
                {
                    let err = io::Error::last_os_error();
                    // Before Linux 5.9. All descriptors of our own code are closed anyway.
                    if err.raw_os_error() != Some(libc::ENOSYS) {
                        return Err(err);
                    }
                }
                Ok(())
            });
        }
        Ok(Self {
            child: Some(command.spawn()?),
            socket,
            memory: None,
        })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        // It may have ended already.
        let _ = child.kill();
        // One that hangs in a driver ends when the driver lets it go. Nobody waits for that.
        std::thread::spawn(move || child.wait());
    }
}

impl Converted {
    pub fn new(serial: u32, result: &io::Result<()>) -> Self {
        let mut answer = Self {
            serial,
            ..Default::default()
        };
        if let Err(err) = result {
            answer.status = err.raw_os_error().unwrap_or(libc::EIO);
            let text = err.to_string();
            let length = text.len().min(answer.text.len());
            answer.text[..length].copy_from_slice(&text.as_bytes()[..length]);
            answer.length = length as u32;
        }
        answer
    }

    /// It goes into the log and to the viewer, so only ordinary letters stay.
    fn reason(&self) -> String {
        let text = &self.text[..(self.length as usize).min(self.text.len())];
        text.iter()
            .map(|&byte| {
                if (0x20..0x7f).contains(&byte) {
                    byte as char
                } else {
                    '?'
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_arrives_as_harmless_text() {
        let failed = |text: &str| {
            Converted::new(
                1,
                &Err(io::Error::new(io::ErrorKind::Other, text.to_owned())),
            )
        };
        assert_eq!(failed("error 0x3009").reason(), "error 0x3009");
        assert_eq!(failed("a\nb\u{1b}[2J").reason(), "a?b?[2J");
        assert_eq!(failed(&"x".repeat(1000)).reason().len(), 224);
        let lie = Converted {
            length: u32::MAX,
            ..failed("x")
        };
        assert_eq!(lie.reason().len(), 224);
    }

    #[test]
    fn a_program_that_ends_or_is_missing_is_an_error_and_can_be_tried_again() {
        let picture = Picture {
            width: 2,
            height: 2,
            ..Default::default()
        };
        for program in ["/bin/true", "/nowhere/rustdesk-screen"] {
            let mut converter = Converter::new(program.into(), 0);
            for _ in 0..2 {
                assert!(converter.convert(&picture, &[], &mut [0; 16]).is_err());
                assert!(converter.process.is_none());
            }
        }
    }
}
