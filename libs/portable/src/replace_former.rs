//! Replaces a release up to hardened.6, which Windows Installer cannot do in one step (see Package.wxs).
//! It can be deleted, with what only it uses, when no computer has hardened.1 to .6 any more and nobody offers them.
//!
//! Between the removal of the former program and the start of the new one nobody can reach the computer, and nobody
//! sits in front of it. So all that is needed lies in a protected folder first, together with a copy of the former
//! program, and a service does the work. It does not end with the RustDesk terminal, in which setup may have been
//! started, and it starts again with the computer if the power fails. It ends only when the computer can be reached as
//! before: through the new release, or else through the former one. Once it is on the way back, it never tries the new
//! release again by itself, so that a slow computer does not go to and fro at every start.
//!
//! After a power cut Windows may have forgotten the last changes of the registry, but not that files were deleted. The
//! former release is installed again then, without its files. So before anything is deleted that could still help, all
//! that was done before has to be on the disk.

use super::{held_files::wait_until_files_are_free, reachable::*, viewer::USUAL_PORT, win::*};
use crate::{pending, InstallerPackage, FINISH_UPDATE_ARG, INSTALLER_MSI_NAME};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::{w, PCWSTR, PWSTR},
    Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS},
    Win32::{
        Foundation::{
            ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_MARKED_FOR_DELETE, HANDLE, NO_ERROR, WAIT_ABANDONED, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            FileDispositionInfo, GetFinalPathNameByHandleW, MoveFileExW, SetFileInformationByHandle, DELETE,
            FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
            FILE_NAME_NORMALIZED, FILE_SHARE_READ, MOVEFILE_DELAY_UNTIL_REBOOT,
        },
        System::{
            Services::*,
            Threading::{
                GetCurrentProcess, OpenMutexW, ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE,
                SYNCHRONIZATION_SYNCHRONIZE,
            },
        },
    },
};

const UPDATE_SERVICE: PCWSTR = w!("RustDeskUpdate");
/// The product code of the .msi of hardened.1 to .6.
const FIRST_RELEASES: &str = "{C4E8B0DE-D2EF-5BF7-B9BC-A9B244BDB532}";
const SETUP: &str = "rustdesk-setup.exe";
const FORMER: &str = "former";
/// What Windows keeps of the former package to remove it. After a power cut it may be gone, and still be needed.
const FORMER_PACKAGE: &str = "former.msi";
/// The same, but its removal leaves the service.
const CHANGED_PACKAGE: &str = "former-changed.msi";
/// The settings of the former release, from which the new one takes the password and the options.
const SETTINGS: &str = "settings";
const SETTINGS_FILES: [&str; 2] = ["RustDesk.toml", "RustDesk2.toml"];
/// What was installed before. Without it, the folder is not complete.
const STATE: &str = "state.txt";
/// The new release is installed completely. Windows keeps an installation that was interrupted until the next one, of
/// any program, and undoes it then. Its entries in the registry do not tell such a one from a complete one.
const INSTALLED: &str = "installed.txt";
/// The new release did not serve, and why.
const WAY_BACK: &str = "way-back.txt";
const RESULT: &str = "result.txt";
const LOG: &str = "update.log";
/// In front of the exit code of Windows Installer.
const REPLACED: &str = "replaced ";
/// For the start of the new release on a slow computer whose power has just come back.
const START_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// For the installation of another program, which has to end first.
const INSTALLER_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// For the program that holds a deleted service.
const RESTART_PATIENCE: Duration = Duration::from_secs(5 * 60);

/// The installed release that has to be replaced.
pub(super) struct Former {
    /// The number in `1.4.7-hardened.N`.
    number: u32,
    /// Somebody could connect to it.
    was_open: bool,
    /// "false" if the sessions of Windows Remote Desktop are not shown, or what the registry says otherwise.
    share_rdp: String,
    folder: PathBuf,
}

impl Former {
    pub(super) fn installed() -> Option<Self> {
        let folder = installed_folder()?;
        let number = crate::former_release_number(&fs::read(folder.join("librustdesk.dll")).ok()?)?;
        if new_product().is_some() {
            return None;
        }
        let share_rdp = read_uninstall_text(w!("share_rdp")).unwrap_or_default();
        Some(Self { number, was_open: false, share_rdp, folder })
    }

    /// The only one of these releases, if a viewer got an answer before. Otherwise it is enough that the service runs.
    fn port(&self) -> Option<u16> {
        self.was_open.then_some(USUAL_PORT)
    }

    fn write(&self, file: &Path) -> Result<(), String> {
        let Self { number, was_open, share_rdp, folder } = self;
        let text = format!("{number}\n{was_open}\n{share_rdp}\n{}\n", folder.display());
        write_file(file, text.as_bytes())
    }

    fn read(file: &Path) -> Option<Self> {
        let text = fs::read_to_string(file).ok()?;
        let mut lines = text.lines();
        Some(Self {
            number: lines.next()?.parse().ok()?,
            was_open: lines.next()? == "true",
            share_rdp: lines.next()?.to_owned(),
            folder: lines.next()?.into(),
        })
    }
}

/// In setup, with administrator rights. Returns when the service has finished.
pub(super) fn replace(mut former: Former, package: InstallerPackage<'_>, silent: bool) -> Result<u32, String> {
    if silent {
        return replace_without_asking(&mut former, package, silent);
    }
    let question = format!(
        "RustDesk 1.4.7-hardened.{} is installed. Setup replaces it and keeps its password. \
         Its windows close, and for some minutes nobody can connect to this computer.",
        former.number
    );
    if !ask(&question) {
        return Err("setup was cancelled".to_owned());
    }
    let result = replace_without_asking(&mut former, package, silent);
    match &result {
        Ok(0) => tell("RustDesk was updated."),
        // See what_waits_for_a_restart.
        Ok(_) => {}
        Err(err) => show_error(err),
    }
    result
}

fn replace_without_asking(former: &mut Former, package: InstallerPackage<'_>, silent: bool) -> Result<u32, String> {
    require_what_the_former_package_needs(former).map_err(|err| {
        // For the case that the terminal has gone.
        report("ERROR", &err).map_err(|err| eprintln!("{err}")).ok();
        err
    })?;
    wait_for_free_files(&former.folder, silent)?;
    let folder = create_staging_dir()?.keep();
    let prepared = prepare(&folder, former, package).and_then(|_| start_update_service(&folder));
    if let Err(err) = prepared {
        fs::remove_dir_all(&folder).ok();
        return Err(format!("RustDesk was not replaced: {err}"));
    }
    while service_state(UPDATE_SERVICE).is_some_and(|state| state != SERVICE_STOPPED) {
        sleep(Duration::from_millis(500));
    }
    let result = fs::read_to_string(folder.join(RESULT))
        .map_err(|err| format!("the update did not finish, and goes on when Windows starts: {err}"))?;
    let code = result.strip_prefix(REPLACED).and_then(|code| code.parse().ok());
    code.ok_or(result)
}

/// The package of hardened.5 fails when it cannot ask the firewall for its rules, and those before did not mind.
fn require_what_the_former_package_needs(former: &Former) -> Result<(), String> {
    let has_package = kept_package(FIRST_RELEASES).is_some();
    if former.number != 5 || !has_package || service_state(w!("mpssvc")) == Some(SERVICE_RUNNING) {
        return Ok(());
    }
    Err("RustDesk was not updated, and the installed 1.4.7-hardened.5 goes on running. Windows cannot remove it while the \
         service Windows Defender Firewall is switched off. Switch it on, restart Windows, and start setup again."
        .to_owned())
}

/// In the event log of Windows, where the release notes tell the owner to look.
pub(super) fn report(kind: &str, text: &str) -> Result<(), String> {
    let text = text.replace(['"', '\r', '\n'], " ");
    let event = format!("/L APPLICATION /SO \"RustDesk Update\" /ID 1 /T {kind} /D \"{text}\"");
    run_system_program("eventcreate.exe", &event)
}

fn prepare(folder: &Path, former: &mut Former, package: InstallerPackage<'_>) -> Result<(), String> {
    // The password will lie here, sealed with something that every program can read. S-1-5-18 is the system itself, and
    // S-1-5-32-544 are the administrators.
    let access = "/inheritance:r /grant *S-1-5-18:(OI)(CI)F /grant *S-1-5-32-544:(OI)(CI)F";
    run_system_program("icacls.exe", &format!("\"{}\" {access}", folder.display()))?;
    package.write_to_new_file(folder)?;
    copy_running_program(&folder.join(SETUP))?;
    copy_folder(&former.folder, &folder.join(FORMER))?;
    if let Some(kept) = kept_package(FIRST_RELEASES) {
        copy_file(&kept, &folder.join(FORMER_PACKAGE))?;
        copy_file(&kept, &folder.join(CHANGED_PACKAGE))?;
        leave_out_deletion_of_service(&folder.join(CHANGED_PACKAGE))?;
    }
    // It may just be starting.
    former.was_open = answers_within(USUAL_PORT, Duration::from_secs(10));
    former.write(&folder.join(STATE))
}

/// The service will run this copy as SYSTEM. Setup lies where any program of the user may exchange its file, so the
/// kernel is asked whether this is the file that runs here.
fn copy_running_program(to: &Path) -> Result<(), String> {
    const IS_IMAGE_OF_PROCESS: PROCESSINFOCLASS = PROCESSINFOCLASS(44);
    let program = std::env::current_exe().map_err(|err| format!("setup does not find itself: {err}"))?;
    let mut file = fs::OpenOptions::new()
        .access_mode((FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).0)
        .share_mode(FILE_SHARE_READ.0)
        .open(&program)
        .map_err(|err| format!("setup cannot read itself: {err}"))?;
    let mut handle = HANDLE(file.as_raw_handle());
    let size = std::mem::size_of::<HANDLE>() as u32;
    let handle = std::ptr::addr_of_mut!(handle).cast();
    unsafe { NtQueryInformationProcess(GetCurrentProcess(), IS_IMAGE_OF_PROCESS, handle, size, &mut 0) }
        .ok()
        .map_err(|err| format!("the file of setup was exchanged: {err}"))?;
    let mut content = Vec::new();
    file.read_to_end(&mut content).map_err(|err| format!("setup cannot read itself: {err}"))?;
    write_file(to, &content)
}

/// The power may fail at any time later.
fn write_file(path: &Path, content: &[u8]) -> Result<(), String> {
    let write = || {
        let mut file = File::create(path)?;
        file.write_all(content)?;
        file.sync_all()
    };
    write().map_err(|err| format!("failed to write {}: {err}", path.display()))
}

/// Leaves files alone that are the same already. They may be in use. One that cannot be copied does not stop the others.
fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    let failed = |err| format!("failed to copy {}: {err}", from.display());
    fs::create_dir_all(to).map_err(failed)?;
    let mut result = Ok(());
    for entry in fs::read_dir(from).map_err(failed)? {
        let copied = entry.and_then(|entry| Ok((entry.file_type()?, entry))).map_err(failed).and_then(|(kind, entry)| {
            let target = to.join(entry.file_name());
            if kind.is_dir() {
                copy_folder(&entry.path(), &target)
            } else if kind.is_file() {
                copy_file(&entry.path(), &target)
            } else {
                Ok(())
            }
        });
        result = result.and(copied);
    }
    result
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    let content = fs::read(from).map_err(|err| format!("failed to read {}: {err}", from.display()))?;
    if fs::read(to).is_ok_and(|there| there == content) {
        return Ok(());
    }
    write_file(to, &content)
}

fn former_settings_folder() -> Result<PathBuf, String> {
    const FOLDER: &str = r"ServiceProfiles\LocalService\AppData\Roaming\RustDesk\config";
    let system = system_program("")?;
    Ok(system.parent().ok_or("Windows has no folder")?.join(FOLDER))
}

/// What former releases have left there of settings that were damaged or not finished.
fn copies_of_former_settings() -> Result<Vec<String>, String> {
    let entries = match fs::read_dir(former_settings_folder()?) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(|err| format!("the folder of the former settings cannot be read: {err}"))?,
    };
    let names = entries.flatten().filter_map(|entry| entry.file_name().into_string().ok());
    Ok(names.filter(|name| crate::is_copy_of_former_settings(name)).collect())
}

/// The settings of a release up to hardened.5, `RustDesk.toml` or `RustDesk2.toml`. Every service with the account LocalService can write there, and a link
/// on the way could lead to any other file.
fn open_former_settings(name: &str) -> Result<Option<File>, String> {
    const MAX_SIZE: u64 = 64 * 1024;
    let path = former_settings_folder()?.join(name);
    let failed = |err: std::io::Error| format!("{} cannot be read: {err}", path.display());
    let opened = fs::OpenOptions::new()
        .access_mode((FILE_GENERIC_READ | DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path);
    let file = match opened {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(failed)?,
    };
    let metadata = file.metadata().map_err(failed)?;
    let mut place = [0u16; 1024];
    let length = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut place, FILE_NAME_NORMALIZED) };
    let place = String::from_utf16_lossy(place.get(..length as usize).unwrap_or_default());
    if !metadata.is_file()
        || crate::has_reparse_point(&metadata)
        || metadata.len() > MAX_SIZE
        || !place.eq_ignore_ascii_case(&format!(r"\\?\{}", path.display()))
    {
        return Err(format!("{} is not the file of RustDesk", path.display()));
    }
    Ok(Some(file))
}

fn create_service(name: PCWSTR, title: PCWSTR, command_line: &str) -> Result<Service, String> {
    let command_line = wide_text(command_line);
    let manager = manager()?;
    unsafe {
        CreateServiceW(
            manager.0,
            name,
            title,
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(command_line.as_ptr()),
            None,
            None,
            None,
            None,
            None,
        )
    }
    .map(Service)
    .map_err(|err| format!("failed to create a service: {err}"))
}

fn change_service(service: &Service, command_line: &str) -> Result<(), String> {
    let (command_line, account) = (wide_text(command_line), w!("LocalSystem"));
    let (kind, start, errors) = (SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL);
    let program = PCWSTR(command_line.as_ptr());
    unsafe { ChangeServiceConfigW(service.0, kind, start, errors, program, None, None, None, account, None, None) }
        .map_err(|err| format!("the service cannot be changed: {err}"))
}

fn service_waits_for_deletion() -> bool {
    let unchanged = (ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), SERVICE_START_TYPE(SERVICE_NO_CHANGE), SERVICE_ERROR(SERVICE_NO_CHANGE));
    open_service(RUSTDESK_SERVICE).is_some_and(|service| {
        unsafe { ChangeServiceConfigW(service.0, unchanged.0, unchanged.1, unchanged.2, None, None, None, None, None, None, None) }
            .is_err_and(|err| err.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult())
    })
}

fn start_update_service(folder: &Path) -> Result<(), String> {
    match service_state(UPDATE_SERVICE) {
        None => {}
        // It would go on when Windows starts, but this setup is here now.
        Some(SERVICE_STOPPED) => {
            if let Some(service) = open_service(UPDATE_SERVICE) {
                unsafe { DeleteService(service.0) }.ok();
            }
        }
        Some(_) => return Err("another setup is at work".to_owned()),
    }
    let command_line = format!("\"{}\" {FINISH_UPDATE_ARG}", folder.join(SETUP).display());
    let service = create_service(UPDATE_SERVICE, w!("RustDesk Update"), &command_line)?;
    let started = write_registry()
        .and_then(|_| unsafe { StartServiceW(service.0, None) }.map_err(|err| format!("failed to start the update: {err}")));
    if started.is_err() {
        unsafe { DeleteService(service.0) }.ok();
    }
    started
}

/// An update that is not finished yet needs its folder.
pub(super) fn is_going_on() -> bool {
    service_state(UPDATE_SERVICE).is_some()
}

/// Windows starts setup like this as the update service.
pub(super) fn run_service() -> Result<(), String> {
    let mut name = wide_text("RustDeskUpdate");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(|err| format!("not started as a service: {err}"))
}

unsafe extern "system" fn on_control(control: u32, _: u32, _: *mut std::ffi::c_void, _: *mut std::ffi::c_void) -> u32 {
    if control == SERVICE_CONTROL_INTERROGATE { NO_ERROR.0 } else { ERROR_CALL_NOT_IMPLEMENTED.0 }
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let Ok(service) = RegisterServiceCtrlHandlerExW(UPDATE_SERVICE, Some(on_control), None) else {
        return;
    };
    let report = |state| {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            ..Default::default()
        };
        let _ = SetServiceStatus(service, &status);
    };
    report(SERVICE_RUNNING);
    if let Some(folder) = std::env::current_exe().ok().and_then(|program| Some(program.parent()?.to_owned())) {
        Update { folder }.run();
    }
    report(SERVICE_STOPPED);
}

struct Update {
    folder: PathBuf,
}

impl Update {
    fn log(&self, text: &str) {
        let file = fs::OpenOptions::new().create(true).append(true).open(self.folder.join(LOG));
        if let Ok(mut file) = file {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |now| now.as_secs());
            let _ = writeln!(file, "{now} {text}");
            let _ = file.sync_all();
        }
    }

    /// Something that may fail without harm.
    fn attempt<T>(&self, result: Result<T, String>) -> Option<T> {
        result.map_err(|err| self.log(&err)).ok()
    }

    fn run(&self) {
        let Some(former) = Former::read(&self.folder.join(STATE)) else {
            return self.log("the folder is not complete");
        };
        self.log(&format!("hardened.{} could be reached: {}", former.number, former.was_open));
        let way_back = self.folder.join(WAY_BACK);
        // The file may be empty after a power cut.
        let mut problem = way_back.exists().then(|| fs::read_to_string(&way_back).unwrap_or_default());
        if problem.is_none() {
            match self.update(&former) {
                Ok(code) => {
                    self.attempt(installed_folder().map_or(Ok(()), |folder| pending::settle(&folder)));
                    self.remove_what_is_left(&former);
                    return self.finish(&former, &format!("{REPLACED}{code}"));
                }
                Err(err) => {
                    self.log(&format!("the new release does not serve: {err}"));
                    self.attempt(write_file(&way_back, err.as_bytes()));
                    problem = Some(err);
                }
            }
        }
        // Nobody else can help the computer.
        let begin = Instant::now();
        while let Err(err) = self.restore(&former).and_then(|_| wait_until_reachable(former.port(), Duration::from_secs(60))) {
            self.log(&format!("the former release does not run yet: {err}"));
            // Another program has deleted the service, and one holds a handle of it. A restart closes that, and this service
            // goes on afterwards.
            if service_waits_for_deletion() && begin.elapsed() > RESTART_PATIENCE {
                self.log("Windows restarts, because it cannot make the service again before");
                self.attempt(run_system_program("shutdown.exe", "/r /t 60 /c \"RustDesk cannot run again before a restart.\""));
                sleep(RESTART_PATIENCE);
            }
            sleep(Duration::from_secs(10));
        }
        let problem = problem.unwrap_or_default();
        self.finish(&former, &format!("RustDesk 1.4.7-hardened.{} still runs. It was not replaced: {problem}", former.number));
    }

    fn finish(&self, former: &Former, result: &str) {
        remove_note();
        self.log(result);
        // For the case that setup has ended with the terminal.
        let (kind, text) = match result.strip_prefix(REPLACED) {
            Some(code) if code == crate::RESTART_REQUIRED.to_string() => what_waits_for_a_restart(),
            Some(_) => ("INFORMATION", "RustDesk was updated.".to_owned()),
            None => ("ERROR", result.to_owned()),
        };
        self.attempt(report(kind, &text));
        self.attempt(write_file(&self.folder.join(RESULT), result.as_bytes()));
        self.attempt(write_everything(&former.folder));
        if let Some(service) = open_service(UPDATE_SERVICE) {
            unsafe { DeleteService(service.0) }.ok();
        }
        // If the power fails before this, the service starts once more, and finds all that it needs.
        if self.attempt(write_registry()).is_some() {
            self.clean_up();
        }
    }

    /// Returns what Windows Installer returned.
    fn update(&self, former: &Former) -> Result<u32, String> {
        let installed = self.folder.join(INSTALLED);
        let code = if installed.exists() {
            fs::read_to_string(&installed).unwrap_or_default().parse().unwrap_or(0)
        } else {
            // After a power cut the former release may be half removed, and nobody reaches the computer.
            if service_state(RUSTDESK_SERVICE) == Some(SERVICE_RUNNING) {
                wait_for_windows_installer(LONG_PATIENCE)?;
                wait_for_free_files(&former.folder, true)?;
            } else {
                wait_for_windows_installer(INSTALLER_PATIENCE)?;
                wait_until_files_are_free(&former.folder, INSTALLER_PATIENCE)?;
            }
            if former.number < 6 {
                self.copy_former_settings()?;
            }
            // The former release has not waited until its password was on the disk, and may need it again.
            write_everything(&former.folder)?;
            let code = self.install(former).or_else(|err| {
                self.log(&err);
                // A power cut may have interrupted an attempt before this one. Windows Installer has undone it now. If it
                // was the removal of hardened.5, its files are gone, and its package cannot be removed without them.
                self.attempt(copy_folder(&self.folder.join(FORMER), &former.folder));
                self.install(former)
            })?;
            write_everything(&former.folder)?;
            self.attempt(write_file(&installed, code.to_string().as_bytes()));
            code
        };
        wait_until_reachable(former.port(), START_PATIENCE)?;
        // One that crashes again and again can answer once in between.
        sleep(Duration::from_secs(10));
        wait_until_reachable(former.port(), Duration::from_secs(5))?;
        Ok(code)
    }

    /// They stay in their place, because the former release may need them again.
    fn copy_former_settings(&self) -> Result<(), String> {
        let folder = self.folder.join(SETTINGS);
        fs::create_dir_all(&folder).map_err(|err| format!("failed to create {}: {err}", folder.display()))?;
        for name in SETTINGS_FILES {
            // After a power cut the first copy is better than the file itself, which may not have been on the disk.
            if folder.join(name).exists() {
                continue;
            }
            if let Some(mut file) = open_former_settings(name)? {
                let mut content = Vec::new();
                file.read_to_end(&mut content).map_err(|err| format!("{name} cannot be read: {err}"))?;
                let unfinished = folder.join("unfinished");
                write_file(&unfinished, &content)?;
                fs::rename(&unfinished, folder.join(name)).map_err(|err| format!("{name} cannot be copied: {err}"))?;
            }
        }
        Ok(())
    }

    fn install(&self, former: &Former) -> Result<u32, String> {
        let new_package = self.folder.join(INSTALLER_MSI_NAME);
        // Without "a", a former file that is still there stays, if it has no version.
        let install = format!("/i \"{}\" REPLACES_FORMER_RELEASE=1 REINSTALLMODE=amus", new_package.display());
        if new_product().is_some() && !an_installation_was_interrupted() {
            // The power failed just after the installation, and some files may not have been on the disk.
            end_program(&former.folder);
            if former.number < 6 {
                leave_note(&self.folder.join(SETTINGS))?;
            }
            return self.msiexec(&format!("{install} REINSTALL=ALL"));
        }
        self.attempt(pending::forget(&former.folder));
        keep_service_at_removal(FIRST_RELEASES)?;
        // hardened.5 cannot be removed if its service needs more than a second to stop.
        end_program(&former.folder);
        let kept = self.folder.join(CHANGED_PACKAGE);
        let package = if kept.exists() { format!("\"{}\"", kept.display()) } else { FIRST_RELEASES.to_owned() };
        self.msiexec(&format!("/x {package}"))?;
        write_everything(&former.folder)?;
        remove_former_firewall_rules();
        // A release that installed itself, or came back, is still there. Its own setup removed the whole folder, too.
        if former.folder.join("RustDesk.exe").exists() && former.folder.ends_with("RustDesk") {
            fs::remove_dir_all(&former.folder).map_err(|err| self.log(&format!("some former files stay: {err}"))).ok();
        }
        // hardened.6 already keeps its settings where the new release looks for them.
        if former.number < 6 {
            leave_note(&self.folder.join(SETTINGS))?;
        }
        if ["true", "false"].contains(&former.share_rdp.as_str()) {
            return self.msiexec(&format!("{install} SHARE_RDP={}", former.share_rdp));
        }
        self.msiexec(&install)
    }

    fn msiexec(&self, arguments: &str) -> Result<u32, String> {
        const UNKNOWN_PRODUCT: u32 = 1605;
        const ANOTHER_INSTALLATION_RUNS: u32 = 1618;
        let deadline = Instant::now() + INSTALLER_PATIENCE;
        loop {
            let code = run_msiexec(&format!("{arguments} /qn REBOOT=ReallySuppress"))?;
            self.log(&format!("msiexec {arguments}: {code}"));
            match code {
                ANOTHER_INSTALLATION_RUNS if Instant::now() < deadline => sleep(Duration::from_secs(5)),
                UNKNOWN_PRODUCT if arguments.starts_with("/x") => return Ok(0),
                code => return accept_msi_exit_code(code),
            }
        }
    }

    /// Puts the former release back as its own setup would have left it. The service comes first, and the rest as far
    /// as it goes.
    fn restore(&self, former: &Former) -> Result<(), String> {
        remove_note();
        if new_product().is_some() || an_installation_was_interrupted() {
            end_program(&former.folder);
            self.attempt(new_product().map_or(Ok(()), |product| keep_service_at_removal(&product)));
            let package = format!("\"{}\"", self.folder.join(INSTALLER_MSI_NAME).display());
            self.attempt(self.msiexec(&format!("/x {}", new_product().unwrap_or(package))));
        }
        // If the former package was not removed, somebody may do it later, and then the service has to go as well.
        let kept = self.folder.join(FORMER_PACKAGE);
        self.attempt(replace_kept_package(FIRST_RELEASES, &kept, |_| Ok(())));
        self.attempt(pending::forget(&former.folder));
        let copy = self.folder.join(FORMER);
        if copy_folder(&copy, &former.folder).is_err() {
            end_program(&former.folder);
            self.attempt(copy_folder(&copy, &former.folder));
        }
        let program = former.folder.join("RustDesk.exe");
        let command_line = format!("\"{}\" --service", program.display());
        match open_service(RUSTDESK_SERVICE) {
            // As the new package has left it.
            Some(service) => _ = self.attempt(change_service(&service, &command_line)),
            None => _ = create_service(RUSTDESK_SERVICE, w!("RustDesk Service"), &command_line)?,
        }
        remove_port_reservation(USUAL_PORT);
        let started = match open_service(RUSTDESK_SERVICE) {
            None => Err("the former service is not there".to_owned()),
            Some(service) => match unsafe { StartServiceW(service.0, None) } {
                Err(err) if err.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {
                    Err(format!("the former service does not start: {err}"))
                }
                _ => Ok(()),
            },
        };
        if installed_folder().is_none() {
            self.attempt(register_self_installed(&former.folder));
        }
        if !has_firewall_rule() {
            self.attempt(add_former_firewall_rule(&program));
        }
        started
    }

    /// The new package knows nothing of these.
    fn remove_what_is_left(&self, former: &Former) {
        // If the password has not arrived, nobody answers, and only the former settings still have it.
        if former.number < 6 && write_everything(&former.folder).is_ok() && answers_within(USUAL_PORT, Duration::from_secs(15)) {
            let copies = self.attempt(copies_of_former_settings()).unwrap_or_default();
            for name in SETTINGS_FILES.into_iter().chain(copies.iter().map(String::as_str)) {
                self.attempt(remove_former_settings(name));
            }
        }
        let programs = common_programs_dir().unwrap_or_default();
        for file in [
            former.folder.join("RuntimeBroker_rustdesk.exe"),
            former.folder.join("Uninstall RustDesk.lnk"),
            programs.join(r"RustDesk\Uninstall RustDesk.lnk"),
        ] {
            fs::remove_file(file).ok();
        }
    }

    /// The running program cannot be deleted before the next start.
    fn clean_up(&self) {
        fs::remove_dir_all(self.folder.join(FORMER)).ok();
        fs::remove_file(self.folder.join(FORMER_PACKAGE)).ok();
        fs::remove_file(self.folder.join(CHANGED_PACKAGE)).ok();
        fs::remove_file(self.folder.join(INSTALLER_MSI_NAME)).ok();
        fs::remove_dir_all(self.folder.join(SETTINGS)).ok();
        let files = [SETUP, STATE, INSTALLED, WAY_BACK, RESULT, LOG].map(|name| self.folder.join(name));
        for path in files.iter().chain([&self.folder]) {
            let path = wide(path.as_os_str());
            unsafe { MoveFileExW(PCWSTR(path.as_ptr()), None, MOVEFILE_DELAY_UNTIL_REBOOT) }.ok();
        }
    }
}

fn remove_former_settings(name: &str) -> Result<(), String> {
    let Some(file) = open_former_settings(name)? else {
        return Ok(());
    };
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
    let size = std::mem::size_of_val(&delete) as u32;
    let delete = std::ptr::addr_of!(delete).cast();
    unsafe { SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo, delete, size) }
        .map_err(|err| format!("the former settings cannot be deleted: {err}"))
}

/// Whatever Windows still has only in its memory: changes of the registry, the files of Windows Installer, and those of
/// the former release.
fn write_everything(folder: &Path) -> Result<(), String> {
    write_registry()?;
    let drive = |path: &Path| path.to_string_lossy().chars().take(2).collect::<String>();
    let drives = [drive(folder), drive(&system_program("")?)];
    for drive in &drives[..if drives[0].eq_ignore_ascii_case(&drives[1]) { 1 } else { 2 }] {
        fs::OpenOptions::new()
            .write(true)
            .open(format!(r"\\.\{drive}"))
            .and_then(|drive| drive.sync_all())
            .map_err(|err| format!("the drive {drive} cannot be written: {err}"))?;
    }
    Ok(())
}

/// Ends the installed program with all its windows. One that goes on would keep files in use, and a server that hangs
/// would keep the port.
fn end_program(folder: &Path) {
    if let Some(service) = open_service(RUSTDESK_SERVICE) {
        unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) }.ok();
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while service_state(RUSTDESK_SERVICE).is_some_and(|state| state != SERVICE_STOPPED) && Instant::now() < deadline {
        sleep(Duration::from_millis(200));
    }
    let inside = normalized_windows_path_text(folder) + "\\";
    end_processes(|_, program| normalized_windows_path_text(program).starts_with(&inside));
}

/// Only one installation at a time is possible. As long as another one runs, the former release goes on.
fn wait_for_windows_installer(patience: Duration) -> Result<(), String> {
    let deadline = Instant::now() + patience;
    let access = SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE;
    while let Ok(mutex) = unsafe { OpenMutexW(access, false, w!("Global\\_MSIExecute")) }.map(HandleGuard) {
        let state = unsafe { WaitForSingleObject(mutex.0, 0) };
        if state == WAIT_OBJECT_0 || state == WAIT_ABANDONED {
            unsafe { ReleaseMutex(mutex.0) }.ok();
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("another program is being installed".to_owned());
        }
        drop(mutex);
        sleep(Duration::from_secs(5));
    }
    Ok(())
}
