#![windows_subsystem = "windows"]

#[cfg(windows)]
use bin_reader::InstallerPackage;
#[cfg(windows)]
use package_format::INSTALLER_MSI_NAME;
#[cfg(windows)]
use protection::has_reparse_point;

#[cfg(windows)]
mod bin_reader;
#[cfg(windows)]
mod decompress;
#[cfg(windows)]
mod package_format;
#[cfg(windows)]
mod held_files;
#[cfg(any(windows, test))]
mod pending;
#[cfg(windows)]
mod protection;

#[cfg(any(windows, test))]
const ELEVATED_INSTALL_ARG: &str = "--rustdesk-protected-install";
#[cfg(any(windows, test))]
const ELEVATED_SILENT_INSTALL_ARG: &str = "--rustdesk-protected-silent-install";
#[cfg(windows)]
const FINISH_UPDATE_ARG: &str = "--rustdesk-finish-update";

#[cfg(any(windows, test))]
fn parse_installer_invocation(args: &[std::ffi::OsString]) -> Result<(bool, bool), String> {
    match args {
        [] => Ok((false, false)),
        [arg] if arg == "--silent-install" => Ok((true, false)),
        [arg] if arg == ELEVATED_INSTALL_ARG => Ok((false, true)),
        [arg] if arg == ELEVATED_SILENT_INSTALL_ARG => Ok((true, true)),
        _ => Err("invalid setup command line".to_owned()),
    }
}

/// ERROR_SUCCESS_REBOOT_REQUIRED: the new version runs, but some files of the one before go only when Windows starts again.
#[cfg(any(windows, test))]
const RESTART_REQUIRED: u32 = 3010;

#[cfg(any(windows, test))]
fn is_accepted_msi_exit_code(code: u32) -> bool {
    matches!(code, 0 | 3010)
}

/// The number of a release up to hardened.6. Every release of this fork carries its version in its library, and the
/// original does not.
#[cfg(any(windows, test))]
fn former_release_number(library: &[u8]) -> Option<u32> {
    const FORK: &[u8] = b"1.4.7-hardened.";
    let found = library.windows(FORK.len()).position(|part| part == FORK)?;
    let digits = library[found + FORK.len()..].iter().take(4).take_while(|byte| byte.is_ascii_digit());
    let number = digits.fold(0, |number, digit| number * 10 + u32::from(digit - b'0'));
    (1..=6).contains(&number).then_some(number)
}

/// Whether a release up to hardened.6 has made this file of settings that were damaged or not finished. It can hold the
/// password, like `former_copies` in last_password.rs says of the newer ones.
#[cfg(any(windows, test))]
fn is_copy_of_former_settings(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["rustdesk.toml.corrupt.", "rustdesk2.toml.corrupt.", ".rustdesk.toml.tmp.", ".rustdesk2.toml.tmp.", "config.corrupt.",
        ".config.tmp."].iter().any(|begin| name.starts_with(begin))
}

#[cfg(windows)]
mod reachable;
#[cfg(windows)]
mod replace_former;
#[cfg(windows)]
mod viewer;

#[cfg(windows)]
fn main() {
    // First, because build.rs delay-loads the DLLs that Windows would otherwise look for beside setup.
    if let Err(err) = win::search_system32_only() {
        eprintln!("{err}");
        std::process::exit(1);
    }
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args == [FINISH_UPDATE_ARG] {
        if let Err(err) = replace_former::run_service() {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    let (silent, protected) = match parse_installer_invocation(&args) {
        Ok(invocation) => invocation,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = win::refuse_dll_redirection() {
        eprintln!("{err}");
        if !silent {
            win::show_error(&err);
        }
        std::process::exit(1);
    }
    let package = match InstallerPackage::embedded() {
        Ok(package) => package,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    if !protected {
        win::keep_console_of_caller();
    }
    match win::run_protected_installer(package, silent, protected) {
        Ok(code) => {
            // An elevated child leaves the message to the setup process that started it.
            // Somebody may also have chosen in the window of the installer to remove it.
            if code == RESTART_REQUIRED && !protected && win::new_product().is_some() {
                let show = if silent { win::say } else { win::tell };
                show(&win::what_waits_for_a_restart().1);
            }
            std::process::exit(code as i32);
        }
        Err(err) => {
            win::say(&err);
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This installer requires Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
mod win {
    use std::{
        ffi::{OsStr, OsString},
        fs,
        io::{IsTerminal, Write},
        os::windows::{ffi::OsStrExt, ffi::OsStringExt},
        path::{Path, PathBuf},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use windows::{
        core::{w, PCWSTR, PWSTR},
        Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation},
        Win32::{
            Foundation::{HANDLE, UNICODE_STRING, WAIT_FAILED, WAIT_OBJECT_0},
            Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
            System::{
                Com::CoTaskMemFree,
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
                },
                Registry::{
                    RegCloseKey, RegFlushKey, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE,
                    KEY_READ, KEY_WOW64_64KEY, REG_ROUTINE_FLAGS, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
                },
                ApplicationInstallationAndServicing::{
                    MsiCloseHandle, MsiDatabaseCommit, MsiDatabaseOpenViewW, MsiGetProductInfoW, MsiOpenDatabaseW,
                    MsiViewExecute, MSIDBOPEN_TRANSACT, MSIHANDLE,
                },
                Console::{AttachConsole, FreeConsole, ATTACH_PARENT_PROCESS},
                SystemInformation::GetSystemDirectoryW,
                Threading::{
                    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
                    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
                    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, DETACHED_PROCESS, INFINITE, PROCESS_INFORMATION,
                    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                    PROCESS_TERMINATE, STARTUPINFOW,
                },
            },
            UI::{
                Shell::{
                    FOLDERID_CommonPrograms, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, SHGetKnownFolderPath,
                    ShellExecuteExW, KF_FLAG_DEFAULT, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                },
                WindowsAndMessaging::{
                    MessageBoxW, IDOK, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL, MESSAGEBOX_STYLE,
                    SW_SHOWNORMAL,
                },
            },
        },
    };

    use crate::{
        is_accepted_msi_exit_code, pending, reachable::wait_until_reachable, replace_former::Former, viewer::answering_port, InstallerPackage, ELEVATED_INSTALL_ARG,
        ELEVATED_SILENT_INSTALL_ARG, INSTALLER_MSI_NAME,
    };

    pub(crate) use crate::protection::{
        ensure_clean_parent_chain, ensure_non_reparse_dir, refuse_dll_redirection, search_system32_only, HandleGuard,
    };

    /// As long as the installed version still runs.
    pub(crate) const LONG_PATIENCE: Duration = Duration::from_secs(60 * 60);
    const APP_INSTALL_DIR_NAME: &str = "RustDesk";
    const INSTALL_STAGING_PREFIX: &str = "RustDesk-staging";

    fn show_message(text: &str, icon: MESSAGEBOX_STYLE) {
        let text = wide_text(text);
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                w!("RustDesk Setup"),
                MB_OK | icon,
            );
        }
    }

    pub(crate) fn show_error(text: &str) {
        show_message(text, MB_ICONERROR);
    }

    pub(crate) fn tell(text: &str) {
        show_message(text, MB_ICONINFORMATION);
    }

    /// Windows gives a program with windows no console, so the RustDesk terminal, in which setup may have been started, would
    /// not show what it says. The process without administrator rights only waits, and may end with the terminal. The one
    /// with these rights finds the console through it.
    pub(super) fn keep_console_of_caller() {
        if !current_process_is_elevated().unwrap_or(true) {
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.ok();
        }
    }

    /// To the terminal, if there is one, and to the file of a script. A process that stayed attached would end with the
    /// terminal, in the middle of the update.
    pub(crate) fn say(text: &str) {
        if !std::io::stderr().is_terminal() {
            eprintln!("{text}");
        }
        let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok();
        if let Ok(mut console) = fs::OpenOptions::new().write(true).open("CONOUT$") {
            write!(console, "\r\n{text}\r\n").ok();
        }
        if attached {
            unsafe { FreeConsole() }.ok();
        }
    }

    /// Before anything is changed. A backup or a virus scanner may hold a file for some minutes, and the installed version
    /// goes on meanwhile.
    pub(crate) fn wait_for_free_files(folder: &Path, silent: bool) -> Result<(), String> {
        let mut patience = Duration::from_secs(10);
        while let Err(err) = crate::held_files::wait_until_files_are_free(folder, patience) {
            if !silent {
                if ask(&format!("RustDesk cannot be updated now: {err}. End that program and choose OK.")) {
                    continue;
                }
                return Err("setup was cancelled".to_owned());
            }
            let (kind, text) = if patience < LONG_PATIENCE {
                ("INFORMATION", format!("Setup waits up to one hour: {err}. The installed RustDesk goes on until then."))
            } else {
                ("ERROR", format!("RustDesk was not updated, and the installed one goes on: {err}."))
            };
            crate::replace_former::report(kind, &text).map_err(|err| eprintln!("{err}")).ok();
            if patience >= LONG_PATIENCE {
                return Err(text);
            }
            say(&text);
            patience = LONG_PATIENCE;
        }
        Ok(())
    }

    /// For the message and the event log, after Windows Installer returned RESTART_REQUIRED.
    pub(crate) fn what_waits_for_a_restart() -> (&'static str, String) {
        match installed_folder().and_then(|folder| pending::waiting(&folder)) {
            Some(file) => {
                let what = "RustDesk was updated, but another program uses its files. Restart Windows to finish the update";
                ("WARNING", format!("{what}: {file}"))
            }
            None => ("INFORMATION", "RustDesk was updated. Some old files go when Windows starts the next time.".to_owned()),
        }
    }

    pub(crate) struct StagingDir {
        path: PathBuf,
    }

    impl StagingDir {
        pub(crate) fn keep(self) -> PathBuf {
            let path = self.path.clone();
            std::mem::forget(self);
            path
        }
    }

    impl Drop for StagingDir {
        fn drop(&mut self) {
            match fs::symlink_metadata(&self.path) {
                Ok(metadata)
                    if metadata.is_dir()
                        && !metadata.file_type().is_symlink()
                        && !crate::has_reparse_point(&metadata) =>
                {
                    if let Err(err) = fs::remove_dir(&self.path) {
                        eprintln!(
                            "Failed to remove installer staging dir {}: {err}",
                            self.path.display()
                        );
                    }
                }
                Ok(_) => eprintln!(
                    "Refusing to remove non-directory or reparse installer staging path {}",
                    self.path.display()
                ),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => eprintln!(
                    "Failed to inspect installer staging dir {}: {err}",
                    self.path.display()
                ),
            }
        }
    }

    pub(crate) fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(Some(0)).collect()
    }

    pub(crate) fn wide_text(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }

    fn path_from_cotaskmem_pwstr(path: PWSTR, label: &str) -> Result<PathBuf, String> {
        let ptr = path.0;
        if ptr.is_null() {
            return Err(format!("{label} returned a null path"));
        }
        let mut len = 0usize;
        unsafe {
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let value = OsString::from_wide(std::slice::from_raw_parts(ptr, len));
            CoTaskMemFree(Some(ptr as _));
            Ok(PathBuf::from(value))
        }
    }

    fn program_files_dir() -> Result<PathBuf, String> {
        let folder = if cfg!(target_pointer_width = "32") {
            &FOLDERID_ProgramFilesX86
        } else {
            &FOLDERID_ProgramFiles
        };
        let path = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) }
            .map_err(|err| format!("SHGetKnownFolderPath(Program Files) failed: {err}"))?;
        path_from_cotaskmem_pwstr(path, "SHGetKnownFolderPath(Program Files)")
    }

    pub(crate) fn normalized_windows_path_text(path: &Path) -> String {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
    }

    fn final_install_dir() -> Result<PathBuf, String> {
        Ok(program_files_dir()?.join(APP_INSTALL_DIR_NAME))
    }

    fn staging_is_outside_final_install_dir(staging: &Path) -> Result<bool, String> {
        let staging = normalized_windows_path_text(staging);
        let final_dir = normalized_windows_path_text(&final_install_dir()?);
        Ok(staging != final_dir && !staging.starts_with(&(final_dir + "\\")))
    }

    pub(crate) fn create_staging_dir() -> Result<StagingDir, String> {
        let root = program_files_dir()?;
        ensure_non_reparse_dir(&root)?;
        for attempt in 0..32 {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = root.join(format!(
                "{INSTALL_STAGING_PREFIX}-{}-{now}-{attempt}",
                std::process::id()
            ));
            if !staging_is_outside_final_install_dir(&path)? {
                return Err(format!(
                    "installer staging path overlaps the final install directory: {}",
                    path.display()
                ));
            }
            match fs::create_dir(&path) {
                Ok(()) => {
                    let metadata = fs::symlink_metadata(&path)
                        .map_err(|err| format!("failed to inspect {}: {err}", path.display()))?;
                    if metadata.file_type().is_symlink() || crate::has_reparse_point(&metadata) {
                        return Err(format!(
                            "installer staging path is a reparse point: {}",
                            path.display()
                        ));
                    }
                    return Ok(StagingDir { path });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "failed to create protected installer staging dir {}: {err}",
                        path.display()
                    ))
                }
            }
        }
        Err("failed to allocate protected installer staging dir".to_owned())
    }

    fn current_process_is_elevated() -> Result<bool, String> {
        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|err| format!("OpenProcessToken(current) failed: {err}"))?;
        }
        let token = HandleGuard(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&mut elevation) as *mut _ as *mut std::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut size,
            )
            .map_err(|err| format!("GetTokenInformation(TokenElevation) failed: {err}"))?;
        }
        Ok(elevation.TokenIsElevated != 0)
    }

    fn relaunch_self_for_protected_install(silent: bool) -> Result<u32, String> {
        let exe = std::env::current_exe()
            .map_err(|err| format!("failed to resolve current installer executable: {err}"))?;
        let operation = wide_text("runas");
        let file = wide(exe.as_os_str());
        let args = wide_text(if silent {
            ELEVATED_SILENT_INSTALL_ARG
        } else {
            ELEVATED_INSTALL_ARG
        });
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(operation.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            ShellExecuteExW(&mut info)
                .map_err(|err| format!("failed to relaunch protected installer: {err}"))?;
        }
        if info.hProcess.is_invalid() {
            return Err("protected installer relaunch returned no process handle".to_owned());
        }
        let exit_code = wait_for_exit_code(HandleGuard(info.hProcess))?;
        if !is_accepted_msi_exit_code(exit_code) {
            return Err(format!(
                "Setup with administrator rights ended with code {exit_code}."
            ));
        }
        Ok(exit_code)
    }

    fn wait_for_exit_code(process: HandleGuard) -> Result<u32, String> {
        let wait = unsafe { WaitForSingleObject(process.0, INFINITE) };
        if wait == WAIT_FAILED {
            return Err(format!(
                "failed to wait for the installer process: {}",
                std::io::Error::last_os_error()
            ));
        }
        if wait != WAIT_OBJECT_0 {
            return Err(format!(
                "the installer process returned unexpected wait state {}",
                wait.0
            ));
        }
        let mut exit_code = 0u32;
        unsafe {
            GetExitCodeProcess(process.0, &mut exit_code)
                .map_err(|err| format!("failed to read the installer exit code: {err}"))?;
        }
        Ok(exit_code)
    }

    fn remove_payload_file(root: &Path, file: &Path) -> Result<(), String> {
        match fs::symlink_metadata(file) {
            Ok(metadata) => {
                ensure_clean_parent_chain(root, file)?;
                if !metadata.is_file()
                    || metadata.file_type().is_symlink()
                    || crate::has_reparse_point(&metadata)
                {
                    return Err(format!(
                        "refusing to remove non-file or reparse payload path {}",
                        file.display()
                    ));
                }
                fs::remove_file(file)
                    .map_err(|err| format!("failed to remove {}: {err}", file.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("failed to inspect {}: {err}", file.display())),
        }
    }

    fn finish_with_payload_cleanup(
        staging: &StagingDir,
        result: Result<u32, String>,
    ) -> Result<u32, String> {
        let cleanup = remove_payload_file(&staging.path, &staging.path.join(INSTALLER_MSI_NAME));
        match (result, cleanup) {
            (result, Ok(())) => result,
            (Ok(_), Err(cleanup_err)) => Err(cleanup_err),
            (Err(err), Err(cleanup_err)) => Err(format!("{err}; cleanup failed: {cleanup_err}")),
        }
    }

    fn validate_staged_installer_msi(staging: &Path, msi: &Path) -> Result<(), String> {
        ensure_clean_parent_chain(staging, msi)?;
        let metadata = fs::symlink_metadata(msi)
            .map_err(|err| format!("failed to inspect staged MSI {}: {err}", msi.display()))?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || crate::has_reparse_point(&metadata)
        {
            return Err(format!(
                "staged MSI is not a regular non-reparse file: {}",
                msi.display()
            ));
        }
        Ok(())
    }

    /// Windows Installer reports success even if it took the new files for older ones, left them out, and removed the
    /// program with the former release. So the result is what counts.
    fn install(msi: &Path, silent: bool) -> Result<u32, String> {
        if let Some(folder) = installed_folder() {
            wait_for_free_files(&folder, silent)?;
        }
        let code = install_and_check(msi, silent)?;
        if let Some(folder) = installed_folder() {
            pending::settle(&folder).map_err(|err| eprintln!("{err}")).ok();
        }
        if code == crate::RESTART_REQUIRED {
            let (kind, text) = what_waits_for_a_restart();
            crate::replace_former::report(kind, &text).map_err(|err| eprintln!("{err}")).ok();
        }
        Ok(code)
    }

    fn install_and_check(msi: &Path, silent: bool) -> Result<u32, String> {
        let code = run_staged_msi(msi, silent)?;
        if !silent && new_product().is_none() {
            // Somebody has chosen in the window of the installer to remove it.
            return Ok(code);
        }
        let Err(problem) = check_installation(Duration::from_secs(60)) else {
            return Ok(code);
        };
        eprintln!("RustDesk was installed, but {problem}. Setup tries it once more.");
        let once_more = "/qn REBOOT=ReallySuppress REINSTALL=ALL REINSTALLMODE=amus";
        run_msiexec(&format!("/i \"{}\" {once_more}", msi.display()))
            .and_then(accept_msi_exit_code)
            .and_then(|code| check_installation(Duration::from_secs(5 * 60)).map(|_| code))
            .map_err(|err| {
                let err = format!("RustDesk was installed, but it does not work: {err}");
                if !silent {
                    show_error(&err);
                }
                err
            })
    }

    fn check_installation(patience: Duration) -> Result<(), String> {
        let folder = installed_folder().ok_or("Windows does not know it")?;
        if !folder.join("rustdesk.exe").exists() {
            return Err("its program is not there".to_owned());
        }
        let path = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None) }
            .map_err(|err| format!("SHGetKnownFolderPath(ProgramData) failed: {err}"))?;
        let settings = path_from_cotaskmem_pwstr(path, "SHGetKnownFolderPath(ProgramData)")?
            .join(r"RustDesk\config\RustDesk.toml");
        // Without a password nobody can connect, and there may be no settings yet.
        let settings = fs::read_to_string(settings).unwrap_or_default();
        wait_until_reachable(answering_port(&settings), patience)
    }

    /// Lets Windows' own installer program do the work, outside of the jobs and the console of this process. Started in
    /// the RustDesk terminal, setup ends together with the service, which the installation stops, and Windows would then
    /// go back to the version before. Setup itself is not started again for this, because its file may lie where any
    /// program can exchange it.
    ///
    /// This process can end halfway. The staged package stays behind then, until the next setup.
    fn run_staged_msi(msi: &Path, silent: bool) -> Result<u32, String> {
        end_tray_icon();
        let quiet = if silent { " /qn" } else { "" };
        run_msiexec(&format!("/i \"{}\"{quiet} REBOOT=ReallySuppress", msi.display())).and_then(accept_msi_exit_code)
    }

    /// Returns the exit code.
    pub(crate) fn run_msiexec(arguments: &str) -> Result<u32, String> {
        let program = system_program("msiexec.exe")?;
        let system = program.parent().unwrap_or(&program);
        let mut command_line = wide_text(&format!("\"{}\" {arguments}", program.display()));
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        let mut start = |flags| unsafe {
            CreateProcessW(
                PCWSTR(wide(program.as_os_str()).as_ptr()),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                PCWSTR(wide(system.as_os_str()).as_ptr()),
                &startup,
                &mut started,
            )
        };
        // Some jobs let nothing out. They do not belong to the RustDesk terminal.
        start(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
            .or_else(|_| start(DETACHED_PROCESS))
            .map_err(|err| format!("failed to start {}: {err}", program.display()))?;
        drop(HandleGuard(started.hThread));
        wait_for_exit_code(HandleGuard(started.hProcess))
    }

    /// Removes what earlier runs left behind that ended halfway.
    fn remove_abandoned_staging_dirs() {
        if crate::replace_former::is_going_on() {
            return;
        }
        let Ok(entries) = program_files_dir().and_then(|root| {
            fs::read_dir(root).map_err(|err| err.to_string())
        }) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            // Another setup may still use a new one.
            let is_old = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .is_ok_and(|time| time.elapsed().is_ok_and(|age| age.as_secs() > 60 * 60));
            if is_old && name.to_string_lossy().starts_with(&format!("{INSTALL_STAGING_PREFIX}-")) {
                if let Err(err) = fs::remove_dir_all(entry.path()) {
                    eprintln!("failed to remove {}: {err}", entry.path().display());
                }
            }
        }
    }

    fn read_uninstall_value(name: PCWSTR, kind: REG_ROUTINE_FLAGS, value: &mut [u16]) -> bool {
        let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustDesk");
        let mut size = std::mem::size_of_val(value) as u32;
        let (kind, value) = (kind | RRF_SUBKEY_WOW6464KEY, value.as_mut_ptr().cast());
        unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, kind, None, Some(value), Some(&mut size)) }.is_ok()
    }

    const NOTE_KEY: &str = r"HKLM\SOFTWARE\RustDesk Update";
    const UNINSTALL_KEYS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

    fn open_machine_key(name: PCWSTR) -> windows::core::Result<HKEY> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, name, None, KEY_READ | KEY_WOW64_64KEY, &mut key) }.ok()?;
        Ok(key)
    }

    /// Windows writes a change of the registry to the disk after some seconds. If the power fails before, it is lost.
    pub(crate) fn write_registry() -> Result<(), String> {
        for name in [w!("SOFTWARE"), w!("SYSTEM")] {
            let written = open_machine_key(name).and_then(|key| {
                let written = unsafe { RegFlushKey(key) }.ok();
                let _ = unsafe { RegCloseKey(key) };
                written
            });
            written.map_err(|err| format!("the registry cannot be written to the disk: {err}"))?;
        }
        Ok(())
    }

    /// The copy that Windows made of an installed package.
    pub(crate) fn kept_package(product: &str) -> Option<PathBuf> {
        let product = wide_text(product);
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let text = PWSTR(path.as_mut_ptr());
        let name = w!("LocalPackage");
        let found = unsafe { MsiGetProductInfoW(PCWSTR(product.as_ptr()), name, Some(text), Some(&mut length)) };
        (found == 0 && length > 0).then(|| OsString::from_wide(&path[..length as usize]).into())
    }

    /// Lets the service stay when an installed package is removed. If any program holds a handle of it, like the window
    /// "Services" or a monitor, Windows only marks a deleted service, and nobody can make it again before the last handle
    /// is closed. The next package finds this one and changes it.
    pub(crate) fn keep_service_at_removal(product: &str) -> Result<(), String> {
        let package = kept_package(product).filter(|package| package.exists());
        package.map_or(Ok(()), |package| replace_kept_package(product, &package, leave_out_deletion_of_service))
    }

    /// `change` gets a copy in the same folder, so that the power can fail at any time.
    pub(crate) fn replace_kept_package(
        product: &str,
        by: &Path,
        change: fn(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(package) = kept_package(product) else {
            return Ok(());
        };
        let changed = package.with_extension("new");
        let failed = |err| format!("the package {} cannot be changed: {err}", package.display());
        fs::copy(by, &changed).map_err(failed)?;
        change(&changed)?;
        fs::OpenOptions::new().write(true).open(&changed).and_then(|file| file.sync_all()).map_err(failed)?;
        fs::rename(&changed, &package).map_err(failed)
    }

    pub(crate) fn leave_out_deletion_of_service(package: &Path) -> Result<(), String> {
        struct Handle(MSIHANDLE);
        impl Drop for Handle {
            fn drop(&mut self) {
                unsafe { MsiCloseHandle(self.0) };
            }
        }
        let check = |code| match code {
            0 => Ok(()),
            code => Err(format!("the package {} cannot be changed: error {code}", package.display())),
        };
        let path = wide(package.as_os_str());
        let mut database = Handle(MSIHANDLE(0));
        check(unsafe { MsiOpenDatabaseW(PCWSTR(path.as_ptr()), MSIDBOPEN_TRANSACT, &mut database.0) })?;
        // The first is a step of our own in hardened.1 to .5, the second is one of Windows Installer.
        for step in ["TryStopDeleteService", "DeleteServices"] {
            let command = wide_text(&format!("DELETE FROM `InstallExecuteSequence` WHERE `Action` = '{step}'"));
            let mut view = Handle(MSIHANDLE(0));
            check(unsafe { MsiDatabaseOpenViewW(database.0, PCWSTR(command.as_ptr()), &mut view.0) })?;
            check(unsafe { MsiViewExecute(view.0, MSIHANDLE(0)) })?;
        }
        check(unsafe { MsiDatabaseCommit(database.0) })
    }

    pub(crate) fn read_uninstall_text(name: PCWSTR) -> Option<String> {
        let mut text = [0u16; 1024];
        if !read_uninstall_value(name, RRF_RT_REG_SZ, &mut text) {
            return None;
        }
        let length = text.iter().position(|unit| *unit == 0)?;
        String::from_utf16(&text[..length]).ok().filter(|text| !text.is_empty())
    }

    /// The code of an installed release after hardened.6. Only they write it down.
    pub(crate) fn new_product() -> Option<String> {
        read_uninstall_text(w!("HardenedProductCode"))
    }

    pub(crate) fn installed_folder() -> Option<PathBuf> {
        read_uninstall_text(w!("InstallLocation")).map(PathBuf::from)
    }

    pub(crate) fn system_program(name: &str) -> Result<PathBuf, String> {
        let mut system = [0u16; 1024];
        let length = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
        if length == 0 || length >= system.len() {
            return Err("Windows does not name its system directory".to_owned());
        }
        Ok(PathBuf::from(OsString::from_wide(&system[..length])).join(name))
    }

    pub(crate) fn run_system_program(name: &str, arguments: &str) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let program = system_program(name)?;
        let status = std::process::Command::new(&program).raw_arg(arguments).creation_flags(CREATE_NO_WINDOW.0).status();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("{name} {arguments}: {status}")),
            Err(err) => Err(format!("failed to start {name}: {err}")),
        }
    }

    fn set_uninstall_value(name: &str, kind: &str, value: &str) -> Result<(), String> {
        let key = format!("HKLM\\{UNINSTALL_KEYS}\\RustDesk");
        run_system_program("reg.exe", &format!("add \"{key}\" /f /reg:64 /v {name} /t {kind} /d \"{value}\""))
    }

    /// Tells the new service where the settings of the former release are. See take_former_settings in
    /// src/platform/windows.rs. Nothing in the package writes this, because an ordinary user may start a repair of the
    /// package with values of his own. It is not in the list of programs, where Windows lets more than administrators
    /// write.
    pub(crate) fn leave_note(settings: &Path) -> Result<(), String> {
        let value = format!("/v FormerSettings /t REG_SZ /d \"{}\"", settings.display());
        run_system_program("reg.exe", &format!("add \"{NOTE_KEY}\" /f /reg:64 {value}"))
    }

    pub(crate) fn remove_note() {
        // It fails if there is none.
        run_system_program("reg.exe", &format!("delete \"{NOTE_KEY}\" /f /reg:64")).ok();
    }

    /// Windows goes on with it, or undoes it, at the next installation of any program.
    pub(crate) fn an_installation_was_interrupted() -> bool {
        let key = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\InProgress");
        open_machine_key(key).map(|key| unsafe { RegCloseKey(key) }).is_ok()
    }

    /// The entries by which Windows, and the next setup, know a release that installed itself.
    pub(crate) fn register_self_installed(folder: &Path) -> Result<(), String> {
        let folder = folder.display().to_string();
        let folder = folder.trim_end_matches('\\');
        set_uninstall_value("DisplayName", "REG_SZ", "RustDesk")?;
        set_uninstall_value("InstallLocation", "REG_SZ", folder)?;
        set_uninstall_value("UninstallString", "REG_SZ", &format!("\\\"{folder}\\RustDesk.exe\\\" --uninstall"))?;
        set_uninstall_value("WindowsInstaller", "REG_DWORD", "0")
    }

    /// The former releases let the network reach the program on every port. The rule of the new package has the same
    /// name and is for one port only.
    pub(crate) fn remove_former_firewall_rules() {
        // It fails if there is none.
        run_system_program("netsh.exe", "advfirewall firewall delete rule name=\"RustDesk Service\"").ok();
    }

    pub(crate) fn has_firewall_rule() -> bool {
        run_system_program("netsh.exe", "advfirewall firewall show rule name=\"RustDesk Service\"").is_ok()
    }

    pub(crate) fn add_former_firewall_rule(program: &Path) -> Result<(), String> {
        let rule = "advfirewall firewall add rule name=\"RustDesk Service\" dir=in action=allow enable=yes";
        run_system_program("netsh.exe", &format!("{rule} program=\"{}\"", program.display()))
    }

    /// The new service reserves its port, and the reservation stays if it is killed or the power fails. A former
    /// release knows nothing of that and could not have the port.
    pub(crate) fn remove_port_reservation(port: u16) {
        let range = format!("protocol=tcp startport={port} numberofports=1");
        // It fails if there is none.
        run_system_program("netsh.exe", &format!("int ipv4 delete excludedportrange {range} store=persistent")).ok();
    }

    /// The start menu of all users.
    pub(crate) fn common_programs_dir() -> Result<PathBuf, String> {
        let path = unsafe { SHGetKnownFolderPath(&FOLDERID_CommonPrograms, KF_FLAG_DEFAULT, None) }
            .map_err(|err| format!("SHGetKnownFolderPath(Common Programs) failed: {err}"))?;
        path_from_cotaskmem_pwstr(path, "SHGetKnownFolderPath(Common Programs)")
    }

    pub(crate) fn ask(question: &str) -> bool {
        let question = wide_text(question);
        let style = MB_OKCANCEL | MB_ICONINFORMATION;
        unsafe { MessageBoxW(None, PCWSTR(question.as_ptr()), w!("RustDesk Setup"), style) == IDOK }
    }

    /// Ends the tray icon of the installed release. Those up to hardened.5 do not end it when Windows asks, which then
    /// waits for 30 seconds with the service stopped, and wants a restart. The new service starts a new one.
    fn end_tray_icon() {
        if let Some(folder) = installed_folder() {
            let tray = normalized_windows_path_text(&folder.join("rustdesk.exe"));
            end_processes(|process, program| normalized_windows_path_text(program) == tray && is_tray_icon(process));
        }
    }

    /// Ends the processes that are meant by their handle and their program.
    pub(crate) fn end_processes(is_meant: impl Fn(&HandleGuard, &Path) -> bool) {
        let Ok(processes) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }).map(HandleGuard) else {
            return;
        };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = unsafe { Process32FirstW(processes.0, &mut entry) };
        while found.is_ok() {
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
            if let Ok(process) = unsafe { OpenProcess(access, false, entry.th32ProcessID) }.map(HandleGuard) {
                let is_meant = program_of(&process).is_some_and(|program| is_meant(&process, &program));
                if is_meant && unsafe { TerminateProcess(process.0, 0) }.is_ok() {
                    unsafe { WaitForSingleObject(process.0, 5000) };
                }
            }
            found = unsafe { Process32NextW(processes.0, &mut entry) };
        }
    }

    fn program_of(process: &HandleGuard) -> Option<PathBuf> {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let text = PWSTR(path.as_mut_ptr());
        unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, text, &mut length) }.ok()?;
        Some(OsString::from_wide(&path[..length as usize]).into())
    }

    fn is_tray_icon(process: &HandleGuard) -> bool {
        // A UNICODE_STRING with its text behind it.
        let mut command_line = vec![0u64; 8192];
        let size = std::mem::size_of_val(&command_line[..]) as u32;
        let status = unsafe {
            NtQueryInformationProcess(
                process.0,
                ProcessCommandLineInformation,
                command_line.as_mut_ptr().cast(),
                size,
                &mut 0,
            )
        };
        if status.is_err() {
            return false;
        }
        let text = unsafe { &*command_line.as_ptr().cast::<UNICODE_STRING>() };
        let text = unsafe { std::slice::from_raw_parts(text.Buffer.0, usize::from(text.Length) / 2) };
        String::from_utf16_lossy(text).trim_end().ends_with(" --tray")
    }

    pub(crate) fn accept_msi_exit_code(code: u32) -> Result<u32, String> {
        if is_accepted_msi_exit_code(code) {
            Ok(code)
        } else {
            Err(format!("Windows Installer failed with code {code}"))
        }
    }

    pub(super) fn run_protected_installer(
        package: InstallerPackage<'_>,
        silent: bool,
        protected: bool,
    ) -> Result<u32, String> {
        if !current_process_is_elevated()? {
            if protected {
                return Err(
                    "protected installer invocation requires an elevated process".to_owned(),
                );
            }
            return relaunch_self_for_protected_install(silent);
        }

        remove_abandoned_staging_dirs();
        if let Some(former) = Former::installed() {
            return crate::replace_former::replace(former, package, silent);
        }
        let staging = create_staging_dir()?;
        let result = package
            .write_to_new_file(&staging.path)
            .and_then(|msi| validate_staged_installer_msi(&staging.path, &msi).map(|_| msi))
            .and_then(|msi| install(&msi, silent));
        finish_with_payload_cleanup(&staging, result)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        former_release_number, is_accepted_msi_exit_code, is_copy_of_former_settings, parse_installer_invocation, ELEVATED_INSTALL_ARG,
        ELEVATED_SILENT_INSTALL_ARG, RESTART_REQUIRED,
    };

    #[test]
    fn accepts_only_windows_installer_success_statuses() {
        for code in [0, RESTART_REQUIRED] {
            assert!(is_accepted_msi_exit_code(code), "rejected {code}");
        }
        for code in [1, 1603, 1641, 3011, u32::MAX] {
            assert!(!is_accepted_msi_exit_code(code), "accepted {code}");
        }
    }

    #[test]
    fn setup_command_line_is_closed() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(|value| std::ffi::OsString::from(*value))
                .collect::<Vec<_>>()
        };
        assert_eq!(parse_installer_invocation(&args(&[])), Ok((false, false)));
        assert_eq!(
            parse_installer_invocation(&args(&["--silent-install"])),
            Ok((true, false))
        );
        assert_eq!(
            parse_installer_invocation(&args(&[ELEVATED_INSTALL_ARG])),
            Ok((false, true))
        );
        assert_eq!(
            parse_installer_invocation(&args(&[ELEVATED_SILENT_INSTALL_ARG])),
            Ok((true, true))
        );
        assert!(parse_installer_invocation(&args(&["--unknown"])).is_err());
        assert!(parse_installer_invocation(&args(&["--silent-install", "--unknown"])).is_err());
        for value in [
            "--SILENT-INSTALL",
            "--silent-install ",
            "--silent-install=1",
            "\u{fffd}",
        ] {
            assert!(parse_installer_invocation(&args(&[value])).is_err());
        }

        #[cfg(unix)]
        {
            use std::{ffi::OsString, os::unix::ffi::OsStringExt};
            for prefix in [
                "",
                "--silent-install",
                ELEVATED_INSTALL_ARG,
                ELEVATED_SILENT_INSTALL_ARG,
            ] {
                let mut raw = prefix.as_bytes().to_vec();
                raw.push(0xff);
                let value = OsString::from_vec(raw);
                assert!(value.to_str().is_none());
                assert_eq!(
                    parse_installer_invocation(&[value]),
                    Err("invalid setup command line".to_owned())
                );
            }
        }
        #[cfg(windows)]
        {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt};
            for prefix in [
                "",
                "--silent-install",
                ELEVATED_INSTALL_ARG,
                ELEVATED_SILENT_INSTALL_ARG,
            ] {
                let mut raw = prefix.encode_utf16().collect::<Vec<_>>();
                raw.push(0xd800);
                let value = OsString::from_wide(&raw);
                assert!(value.to_str().is_none());
                assert_eq!(
                    parse_installer_invocation(&[value]),
                    Err("invalid setup command line".to_owned())
                );
            }
        }
    }

    #[test]
    fn copies_of_former_settings_are_told_from_other_files() {
        for name in [
            "RustDesk.toml.corrupt.1783200000000000000",
            "RustDesk2.toml.corrupt.1783200000000000000",
            ".RustDesk.toml.tmp.4711.1783200000000000000.0",
            "config.corrupt.1f2e.1783200000000000000",
            ".config.tmp.4711.1783200000000000000.0",
        ] {
            assert!(is_copy_of_former_settings(name), "{name}");
        }
        for name in ["RustDesk.toml", "RustDesk_local.toml", "peers", "RustDesk.toml.txt", "config"] {
            assert!(!is_copy_of_former_settings(name), "{name}");
        }
    }

    #[test]
    fn only_the_first_releases_of_this_fork_are_replaced() {
        for (library, number) in [
            (&b"\0usage\x001.4.7-hardened.5\nBuild"[..], Some(5)),
            (b"1.4.7-hardened.1", Some(1)),
            (b"1.4.7-hardened.6\0", Some(6)),
            (b"1.4.7-hardened.7", None),
            (b"1.4.7-hardened.12", None),
            (b"1.4.7-hardened.", None),
            (b"\x001.4.7\n1.4.7-1", None),
            (b"", None),
        ] {
            assert_eq!(former_release_number(library), number);
        }
    }
}
