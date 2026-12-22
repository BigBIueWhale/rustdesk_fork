//! Replaces a release up to hardened.6, which Windows Installer cannot do in one step (see Package.wxs).
//!
//! Between the removal of the former program and the start of the new one nobody can reach the computer, and nobody
//! sits in front of it. So all that is needed lies in a protected folder first, together with a copy of the former
//! program, and a service does the work. It does not end with the RustDesk terminal, in which setup may have been
//! started, and it starts again with the computer if the power fails. It gives up its place only when the computer can
//! be reached as before: through the new release, or else through the former one.

use super::win::*;
use crate::{InstallerPackage, FINISH_UPDATE_ARG, INSTALLER_MSI_NAME};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::{w, PCWSTR, PWSTR},
    Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS},
    Win32::{
        Foundation::{ERROR_CALL_NOT_IMPLEMENTED, HANDLE, NO_ERROR},
        Storage::FileSystem::{
            FileDispositionInfo, GetFinalPathNameByHandleW, MoveFileExW, SetFileInformationByHandle, DELETE,
            FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
            FILE_NAME_NORMALIZED, FILE_SHARE_READ, MOVEFILE_DELAY_UNTIL_REBOOT,
        },
        System::{Services::*, Threading::GetCurrentProcess},
    },
};

const UPDATE_SERVICE: PCWSTR = w!("RustDeskUpdate");
const RUSTDESK_SERVICE: PCWSTR = w!("RustDesk");
/// The product code of the .msi of hardened.1 to .6.
const FIRST_RELEASES: &str = "{C4E8B0DE-D2EF-5BF7-B9BC-A9B244BDB532}";
/// The only port of these releases.
const PORT: u16 = 21118;
const SETUP: &str = "rustdesk-setup.exe";
const FORMER: &str = "former";
/// The settings of the former release, from which the new one takes the password.
const SETTINGS: &str = "settings.toml";
/// It says whether the former release could be reached. Without it, the folder is not complete.
const STATE: &str = "state.txt";
const RESULT: &str = "result.txt";
const LOG: &str = "update.log";
/// In front of the exit code of Windows Installer, which can say that Windows has to be restarted.
const REPLACED: &str = "replaced ";

/// The installed release that has to be replaced.
pub(super) struct Former {
    /// The number in `1.4.7-hardened.N`.
    pub(super) number: u32,
    pub(super) folder: PathBuf,
}

/// In setup, with administrator rights. Returns when the service has finished.
pub(super) fn replace(former: Former, package: InstallerPackage<'_>, silent: bool) -> Result<u32, String> {
    if silent {
        return replace_without_asking(former, package);
    }
    let question = format!(
        "RustDesk 1.4.7-hardened.{} is installed. Setup replaces it and keeps its password. \
         For about a minute nobody can connect to this computer.",
        former.number
    );
    if !ask(&question) {
        return Err("setup was cancelled".to_owned());
    }
    let result = replace_without_asking(former, package);
    match &result {
        Ok(0) => tell("RustDesk was updated."),
        // See tell_user_to_restart.
        Ok(_) => {}
        Err(err) => show_error(err),
    }
    result
}

fn replace_without_asking(former: Former, package: InstallerPackage<'_>) -> Result<u32, String> {
    let folder = create_staging_dir()?.keep();
    let prepared = prepare(&folder, &former, package).and_then(|_| start_update_service(&folder));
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

fn prepare(folder: &Path, former: &Former, package: InstallerPackage<'_>) -> Result<(), String> {
    // The password will lie here, sealed with something that every program can read. S-1-5-18 is the system itself, and
    // S-1-5-32-544 are the administrators.
    let access = "/inheritance:r /grant *S-1-5-18:(OI)(CI)F /grant *S-1-5-32-544:(OI)(CI)F";
    run_system_program("icacls.exe", &format!("\"{}\" {access}", folder.display()))?;
    package.write_to_new_file(folder)?;
    copy_running_program(&folder.join(SETUP))?;
    copy_folder(&former.folder, &folder.join(FORMER))?;
    let state = format!("{}\n{}\n{}\n", former.number, port_is_open(), former.folder.display());
    write_file(&folder.join(STATE), state.as_bytes())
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

/// Leaves files alone that are the same already. They may be in use.
fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    let failed = |err| format!("failed to copy {}: {err}", from.display());
    fs::create_dir_all(to).map_err(failed)?;
    for entry in fs::read_dir(from).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type().map_err(failed)?;
        if kind.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else if kind.is_file() {
            let content = fs::read(entry.path()).map_err(failed)?;
            if !fs::read(&target).is_ok_and(|there| there == content) {
                write_file(&target, &content)?;
            }
        }
    }
    Ok(())
}

/// The settings of a release up to hardened.5. Every service with the account LocalService can write there, and a link
/// on the way could lead to any other file.
fn open_former_settings() -> Result<Option<File>, String> {
    const SETTINGS: &str = r"ServiceProfiles\LocalService\AppData\Roaming\RustDesk\config\RustDesk.toml";
    const MAX_SIZE: u64 = 64 * 1024;
    let system = system_program("")?;
    let path = system.parent().ok_or("Windows has no folder")?.join(SETTINGS);
    let failed = |err: std::io::Error| format!("the password cannot be read from {}: {err}", path.display());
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

fn port_is_open() -> bool {
    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, PORT).into(), Duration::from_secs(2)).is_ok()
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) }.ok();
    }
}

fn manager() -> Result<Service, String> {
    unsafe { OpenSCManagerW(None, None, SC_MANAGER_ALL_ACCESS) }
        .map(Service)
        .map_err(|err| format!("the service manager of Windows does not answer: {err}"))
}

fn open_service(name: PCWSTR) -> Option<Service> {
    unsafe { OpenServiceW(manager().ok()?.0, name, SERVICE_ALL_ACCESS) }.map(Service).ok()
}

/// Nothing if there is no such service.
fn service_state(name: PCWSTR) -> Option<SERVICE_STATUS_CURRENT_STATE> {
    let service = open_service(name)?;
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }.ok()?;
    Some(status.dwCurrentState)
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
    // The service has to be on the disk before the first file of the former release is gone.
    let started = write_registry_of_services()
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

    fn run(&self) {
        let state = fs::read_to_string(self.folder.join(STATE)).unwrap_or_default();
        let mut lines = state.lines();
        let (Some(number), Some(was_open), Some(program)) = (lines.next(), lines.next(), lines.next()) else {
            return self.log("the folder is not complete");
        };
        let was_open = was_open == "true";
        let former = Former { number: number.parse().unwrap_or(0), folder: program.into() };
        self.log(&format!("replaces hardened.{number}, which could be reached: {was_open}"));
        let result = match self.install(&former).and_then(|code| wait_until_reachable(was_open).map(|_| code)) {
            Ok(code) => {
                if let Err(err) = remove_former_settings() {
                    self.log(&err);
                }
                format!("{REPLACED}{code}")
            }
            Err(err) => {
                self.log(&format!("the new release does not run: {err}"));
                if let Err(second) = self.restore(&former).and_then(|_| wait_until_reachable(was_open)) {
                    // The service stays, and tries again when Windows starts.
                    return self.log(&format!("the former release does not run either: {second}"));
                }
                format!("RustDesk 1.4.7-hardened.{number} still runs, because it could not be replaced: {err}")
            }
        };
        self.log(&result);
        // For the case that setup has ended with the terminal.
        let kind = if result.starts_with(REPLACED) { "INFORMATION" } else { "ERROR" };
        let text = result.replace(['"', '\r', '\n'], " ");
        let event = format!("/L APPLICATION /SO \"RustDesk Update\" /ID 1 /T {kind} /D \"{text}\"");
        if let Err(err) = run_system_program("eventcreate.exe", &event) {
            self.log(&err);
        }
        if let Err(err) = write_disk(&former.folder) {
            self.log(&err);
        }
        if let Err(err) = write_file(&self.folder.join(RESULT), result.as_bytes()) {
            self.log(&err);
        }
        if let Some(service) = open_service(UPDATE_SERVICE) {
            unsafe { DeleteService(service.0) }.ok();
        }
        self.clean_up();
    }

    fn install(&self, former: &Former) -> Result<u32, String> {
        if new_product().is_some() {
            return Ok(0);
        }
        // hardened.6 already keeps its settings where the new release looks for them.
        let mut property = String::new();
        if former.number < 6 {
            let settings = self.folder.join(SETTINGS);
            if let Some(mut file) = open_former_settings()? {
                let mut content = Vec::new();
                file.read_to_end(&mut content).map_err(|err| format!("the password cannot be read: {err}"))?;
                write_file(&settings, &content)?;
            }
            property = format!(" REPLACES_FORMER_RELEASE=\"{}\"", settings.display());
        }
        end_tray_icon();
        self.msiexec(&format!("/x {FIRST_RELEASES}"))?;
        remove_former_firewall_rules();
        self.msiexec(&format!("/i \"{}\"{property}", self.folder.join(INSTALLER_MSI_NAME).display()))
    }

    fn msiexec(&self, arguments: &str) -> Result<u32, String> {
        const UNKNOWN_PRODUCT: u32 = 1605;
        const ANOTHER_INSTALLATION_RUNS: u32 = 1618;
        let deadline = Instant::now() + Duration::from_secs(15 * 60);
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

    /// Puts the former release back as its own setup would have left it.
    fn restore(&self, former: &Former) -> Result<(), String> {
        if let Some(product) = new_product() {
            self.msiexec(&format!("/x {product}"))?;
        }
        if service_state(RUSTDESK_SERVICE) != Some(SERVICE_RUNNING) {
            copy_folder(&self.folder.join(FORMER), &former.folder)?;
        }
        let program = former.folder.join("RustDesk.exe");
        if open_service(RUSTDESK_SERVICE).is_none() {
            let command_line = format!("\"{}\" --service", program.display());
            create_service(RUSTDESK_SERVICE, w!("RustDesk Service"), &command_line)?;
        }
        if installed_folder().is_none() {
            register_self_installed(&former.folder)?;
        }
        add_former_firewall_rule(&program)?;
        let service = open_service(RUSTDESK_SERVICE).ok_or("the former service is not there")?;
        // It may run already.
        unsafe { StartServiceW(service.0, None) }.ok();
        Ok(())
    }

    /// The running program cannot be deleted before the next start.
    fn clean_up(&self) {
        fs::remove_dir_all(self.folder.join(FORMER)).ok();
        fs::remove_file(self.folder.join(INSTALLER_MSI_NAME)).ok();
        fs::remove_file(self.folder.join(SETTINGS)).ok();
        let files = [SETUP, STATE, RESULT, LOG].map(|name| self.folder.join(name));
        for path in files.iter().chain([&self.folder]) {
            let path = wide(path.as_os_str());
            unsafe { MoveFileExW(PCWSTR(path.as_ptr()), None, MOVEFILE_DELAY_UNTIL_REBOOT) }.ok();
        }
    }
}

/// The former release may need them until the new one can be reached.
fn remove_former_settings() -> Result<(), String> {
    let Some(file) = open_former_settings()? else {
        return Ok(());
    };
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
    let size = std::mem::size_of_val(&delete) as u32;
    let delete = std::ptr::addr_of!(delete).cast();
    unsafe { SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo, delete, size) }
        .map_err(|err| format!("the former settings cannot be deleted: {err}"))
}

/// Windows Installer leaves new files in the memory for a while.
fn write_disk(folder: &Path) -> Result<(), String> {
    let drive = folder.to_string_lossy().chars().take(2).collect::<String>();
    fs::OpenOptions::new()
        .write(true)
        .open(format!(r"\\.\{drive}"))
        .and_then(|drive| drive.sync_all())
        .map_err(|err| format!("the drive {drive} cannot be written: {err}"))
}

/// If the port was open before, it has to be open again. Otherwise it is enough that the service runs.
fn wait_until_reachable(was_open: bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let runs = service_state(RUSTDESK_SERVICE) == Some(SERVICE_RUNNING);
        if runs && (!was_open || port_is_open()) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(if runs { "nobody can connect to it" } else { "its service does not run" }.to_owned());
        }
        sleep(Duration::from_secs(1));
    }
}
