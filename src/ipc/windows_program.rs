//! Tells our own program from any other by the name that the kernel gives a running process.
//!
//! Nothing here opens the program of another process. Whoever started it chose where it lies, and
//! a network share of theirs can keep a thread waiting that opens it. The thread that asks also
//! answers everybody else.

/// Whether `name` means the file that the kernel calls `long`. `short` is the DOS path of that file
/// in 8.3 names, because a program that was started with such a path keeps them.
fn means_our_program(name: &str, long: &str, short: &str) -> bool {
    let mut parts = name.rsplit('\\');
    // The two paths differ in front of the directories: `\Device\HarddiskVolume3` and `C:`.
    let mut short = short.rsplit('\\').take_while(|part| !part.contains(':'));
    let same = long.rsplit('\\').all(|long| {
        let short = short.next().unwrap_or(long);
        parts.next().is_some_and(|part| {
            part.eq_ignore_ascii_case(long) || part.eq_ignore_ascii_case(short)
        })
    });
    same && parts.next().is_none()
}

#[cfg(windows)]
pub(super) use native::{kernel_name, require_ours, OurProgram};

#[cfg(windows)]
mod native {
    use super::means_our_program;
    use hbb_common::{anyhow::anyhow, bail, ResultType};
    use std::{
        fs, io,
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
        sync::OnceLock,
    };
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                GetFinalPathNameByHandleW, GetShortPathNameW, FILE_READ_ATTRIBUTES, VOLUME_NAME_NT,
            },
            System::Threading::{GetCurrentProcess, QueryFullProcessImageNameW, PROCESS_NAME_NATIVE},
        },
    };

    const PATH_UNITS: usize = 32 * 1024;

    /// The name under which the kernel started a process, like
    /// `\Device\HarddiskVolume3\Program Files\RustDesk\RustDesk.exe`.
    pub(in crate::ipc) fn kernel_name(process: HANDLE) -> ResultType<String> {
        let mut buffer = vec![0u16; PATH_UNITS];
        let mut length = PATH_UNITS as u32;
        unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_NATIVE,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
            .map_err(|err| anyhow!("Windows does not name the program of a process: {err}"))?;
        }
        text(&buffer, length)
    }

    fn text(buffer: &[u16], length: u32) -> ResultType<String> {
        match buffer.get(..length as usize) {
            Some(name) if !name.is_empty() => Ok(String::from_utf16_lossy(name)),
            _ => bail!("Could not read a path: {}", io::Error::last_os_error()),
        }
    }

    pub(in crate::ipc) struct OurProgram {
        long: String,
        short: String,
        // A program on a network drive has a name here that its file does not have.
        running: Option<String>,
    }

    impl OurProgram {
        /// The program that this process runs.
        pub(in crate::ipc) fn current() -> ResultType<&'static Self> {
            static CURRENT: OnceLock<OurProgram> = OnceLock::new();
            if let Some(program) = CURRENT.get() {
                return Ok(program);
            }
            let mut program = Self::at(&std::env::current_exe()?)?;
            program.running = Some(kernel_name(unsafe { GetCurrentProcess() })?);
            Ok(CURRENT.get_or_init(|| program))
        }

        /// The installed program of the service.
        pub(in crate::ipc) fn service() -> ResultType<&'static Self> {
            static SERVICE: OnceLock<OurProgram> = OnceLock::new();
            if let Some(program) = SERVICE.get() {
                return Ok(program);
            }
            let program = Self::at(&crate::platform::windows::fixed_service_install_exe_path()?)?;
            Ok(SERVICE.get_or_init(|| program))
        }

        fn at(path: &Path) -> ResultType<Self> {
            let file = fs::OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .open(path)
                .map_err(|err| anyhow!("Could not open our program '{}': {err}", path.display()))?;
            let mut long = vec![0u16; PATH_UNITS];
            let length = unsafe {
                GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut long, VOLUME_NAME_NT)
            };
            let long = text(&long, length)?;
            let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut short = vec![0u16; PATH_UNITS];
            let length = unsafe { GetShortPathNameW(PCWSTR(path.as_ptr()), Some(&mut short)) };
            Ok(Self {
                long,
                short: text(&short, length)?,
                running: None,
            })
        }

        pub(in crate::ipc) fn is(&self, name: &str) -> bool {
            means_our_program(name, &self.long, &self.short)
                || self
                    .running
                    .as_ref()
                    .is_some_and(|running| running.eq_ignore_ascii_case(name))
        }
    }

    /// Refuses a process that runs neither this program nor the installed one. Only after that may
    /// anything be read from the memory of the process: it can put its command line into a file on
    /// a share as well.
    pub(in crate::ipc) fn require_ours(name: &str) -> ResultType<()> {
        if OurProgram::current()?.is(name) || OurProgram::service().is_ok_and(|ours| ours.is(name)) {
            return Ok(());
        }
        bail!("'{name}' is another program")
    }
}

#[cfg(test)]
mod tests {
    use super::means_our_program;

    #[test]
    fn only_our_own_file_has_our_name() {
        const LONG: &str = r"\Device\HarddiskVolume3\Program Files\RustDesk\RustDesk.exe";
        const SHORT: &str = r"C:\PROGRA~1\RustDesk\RustDesk.exe";
        let ours = |name| means_our_program(name, LONG, SHORT);
        assert!(ours(LONG));
        assert!(ours(r"\Device\HarddiskVolume3\PROGRA~1\rustdesk\RUSTDESK.EXE"));
        for other in [
            r"\Device\Mup\host\share\Program Files\RustDesk\RustDesk.exe",
            r"\Device\HarddiskVolume4\Program Files\RustDesk\RustDesk.exe",
            r"\Device\HarddiskVolume3\Users\guest\Program Files\RustDesk\RustDesk.exe",
            r"\Device\HarddiskVolume3\Program Files\RustDesk\RustDesk.exe\RustDesk.exe",
            r"C:\Program Files\RustDesk\RustDesk.exe",
            r"\Program Files\RustDesk\RustDesk.exe",
            r"RustDesk.exe",
            "",
        ] {
            assert!(!ours(other), "{other}");
        }
    }
}
