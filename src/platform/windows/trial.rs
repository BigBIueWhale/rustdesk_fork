//! The trial of a new version.
//!
//! During an update, Windows Installer starts the program three times (`Safeguard`, `Trial` and `Watch` in
//! res/msi/Package/Package.wxs). If one of the last two fails, it puts everything back, and the version before goes on.
//!   --trial prepare  The version before, while nothing has changed yet. If the power fails during the update, some of the new
//!                    files can be full of zeros, and nothing of ours runs any more. So it leaves a task with Windows, which
//!                    makes Windows Installer undo an interrupted update at the next start.
//!   --trial          The new version, when its files are in their place and the service has not started yet. It logs in to
//!                    itself.
//!   --trial service  The service of the new version runs, and the computer can be reached. The program looks for a moment
//!                    whether it stays.
//! After that nothing leads back.
//!
//! A note beside the program says which version was tried and how that went. The way back leaves it there, and the version
//! before tells the owner. The new version may store the settings in another form. So a copy of the former ones lies beside
//! them until nothing leads back any more. The version before puts it in its place when it starts.

use super::{
    current_service_session_id, get_session_id_of_process, launch_windows_service_server, pending,
    port_reservation, process_entry_image_name, program_data_dir, WinHandleGuard, WindowsServiceProcessTree,
    WINDOWS_SERVICE_FORCED_CHILD_EXIT_TIMEOUT,
};
use crate::{
    direct_service::door::{self, Door, ReservedPorts},
    ipc::SensitivePassword,
    trial::{self, connect_to_itself, prove, ANSWER_LIMIT, FAILED_UPDATE, LIMIT, SETTINGS_WITH_PASSWORD},
};
use hbb_common::{
    anyhow::anyhow,
    bail,
    config::{self, Config, PermanentPasswordPrsRead},
    log, ResultType,
};
use std::{
    cell::Cell,
    fs, io,
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_service::{
    service::{ServiceAccess, ServiceExitCode, ServiceState},
    service_manager::{ServiceManager, ServiceManagerAccess},
};

const VERSION: &str = env!("RUSTDESK_FORK_VERSION");
const PASSED: &str = "passed";
const PASSWORD_PATIENCE: Duration = Duration::from_secs(30);
const SETTINGS: [&str; 3] = ["RustDesk.toml", "RustDesk_password.toml", "RustDesk2.toml"];
const TASK: &str = "RustDeskUpdate";
const SLOW_DISK: Duration = Duration::from_secs(15 * 60);

/// Returns the exit code for Windows Installer.
pub(crate) fn run() -> i32 {
    if !super::is_root() {
        eprintln!("Only Windows Installer tries a version.");
        return 1;
    }
    let alarm = Alarm::begin(SLOW_DISK, || say_failed("it hangs"));
    leave_note("");
    store_everything();
    alarm.begin_anew(Duration::from_secs(2 * 60));
    let result = require_new_files().and_then(|()| prepare()).and_then(|password| {
        alarm.begin_anew(LIMIT + Duration::from_secs(60));
        try_this_version(password)
    });
    match result {
        Ok(()) => {
            log::info!("This version has let its owner in");
            leave_note(PASSED);
            0
        }
        Err(err) => {
            say_failed(&err.to_string());
            1
        }
    }
}

fn say_failed(reason: &str) {
    leave_note(&format!("failed: {reason}"));
    log::error!("This version does not work, so the one before comes back: {reason}");
    Config::report_windows_event(&format!(
        "The update to {} did not work, so the version before comes back: {reason}",
        version_on_trial()
    ));
}

/// The one that Windows Installer has just installed. If another program holds the library, this code is still that of the
/// version before.
fn version_on_trial() -> String {
    super::current_package_registry_value("DisplayVersion").unwrap_or_else(|_| VERSION.to_owned())
}

/// Windows replaces a file that another program holds only at its next start. Until then, the old and the new files would be
/// mixed, and after that a version would run that nobody has tried. Setup waits for such a program before it begins.
fn require_new_files() -> ResultType<()> {
    let folder = program_folder().ok_or_else(|| anyhow!("the program has no folder"))?;
    let held = pending::waiting(&folder).or_else(|| (version_on_trial() != VERSION).then(|| "librustdesk.dll".to_owned()));
    match held {
        Some(file) => bail!("another program uses {file}. Close it, or restart Windows, and repeat the update"),
        None => Ok(()),
    }
}

/// Ends the process if a step hangs. Windows Installer waits without an end, and nobody can connect meanwhile. The time in
/// which the computer sleeps does not count.
struct Alarm(Arc<AtomicU32>);

impl Alarm {
    fn begin(limit: Duration, say: fn()) -> Self {
        let left = Arc::new(AtomicU32::new(limit.as_secs() as u32));
        let seconds = Arc::clone(&left);
        std::thread::spawn(move || {
            while seconds.fetch_sub(1, Ordering::Relaxed) > 1 {
                std::thread::sleep(Duration::from_secs(1));
            }
            // What hangs may also hold the log.
            std::thread::spawn(say);
            std::thread::sleep(Duration::from_secs(5));
            unsafe { super::TerminateProcess(super::GetCurrentProcess(), 1) };
        });
        Self(left)
    }

    fn begin_anew(&self, limit: Duration) {
        self.0.store(limit.as_secs() as u32, Ordering::Relaxed);
    }
}

/// As the service does it, but without the right to write the settings. Returns the password, if there is one.
fn prepare() -> ResultType<Option<SensitivePassword>> {
    if !super::bootstrap() || !crate::common::global_init() {
        bail!("the program does not start");
    }
    super::require_current_exe_is_fixed_service_runtime()?;
    crate::load_custom_client();
    let keep = |folder: &Path| keep_settings(folder);
    Config::initialize_windows_service_owned_root(&program_data_dir()?, false, keep)?;
    hbb_common::init_log(false, "trial");
    stored_password()
}

/// What the note says of this version, if it is about this one.
fn state_of_own_trial() -> Option<String> {
    let note = fs::read_to_string(place_of_note()?).ok()?;
    let mut lines = note.lines();
    (lines.next()?.trim() == VERSION).then(|| lines.next().unwrap_or_default().trim().to_owned())
}

/// The version before gets ready for its own return. If that fails, the update goes on.
pub(crate) fn prepare_update() -> i32 {
    if !super::is_root() {
        eprintln!("Only Windows Installer prepares an update.");
        return 1;
    }
    let _alarm = Alarm::begin(SLOW_DISK, || Config::report_windows_event("The preparation of an update hangs"));
    crate::common::global_init();
    crate::load_custom_client();
    if let Err(err) = leave_task() {
        Config::report_windows_event(&format!("If the power fails during this update, nothing brings {VERSION} back: {err}"));
        return 1;
    }
    0
}

/// Whatever Windows Installer does, it first undoes an update that was interrupted. So the task repairs this version. If
/// the update was complete, there is no such product any more, and nothing happens.
fn leave_task() -> ResultType<()> {
    let product = super::current_package_registry_value("HardenedProductCode")?;
    if !product.starts_with('{') || !product.chars().all(|c| c.is_ascii_alphanumeric() || "{-}".contains(c)) {
        bail!("Windows does not know which product this is");
    }
    let msiexec = super::trusted_system_tool_path("msiexec.exe")?;
    // The service deletes it. If there is none any more, Windows does.
    let expires = (chrono::Local::now() + chrono::Duration::days(30)).format("%Y-%m-%dT%H:%M:%S");
    let task = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>If the power has failed during an update of RustDesk, this brings back the version before.</Description></RegistrationInfo>
  <Triggers><BootTrigger><EndBoundary>{expires}</EndBoundary></BootTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <DeleteExpiredTaskAfter>PT0S</DeleteExpiredTaskAfter>
  </Settings>
  <Actions Context="Author"><Exec>
    <Command>{}</Command>
    <Arguments>/fa {product} /qn REBOOT=ReallySuppress</Arguments>
  </Exec></Actions>
</Task>
"#,
        msiexec.display()
    );
    let file = settings_folder()?.join("task.unfinished");
    let content: Vec<u8> = std::iter::once(0xFEFF).chain(task.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    write_to_disk(&file, &content)?;
    let created = run_schtasks(&["/create", "/tn", TASK, "/f", "/xml", &file.to_string_lossy()]);
    fs::remove_file(&file).ok();
    created?;
    store_registry();
    store_everything();
    Ok(())
}

fn run_schtasks(arguments: &[&str]) -> ResultType<()> {
    let output = std::process::Command::new(super::trusted_system_tool_path("schtasks.exe")?).args(arguments).output()?;
    if !output.status.success() {
        bail!("schtasks.exe: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

/// The registry only gets to the disk after some time.
fn store_registry() {
    for name in ["SOFTWARE", "SYSTEM"] {
        let stored = winreg::RegKey::predef(super::HKEY_LOCAL_MACHINE)
            .open_subkey(name)
            .map(|key| unsafe { winapi::um::winreg::RegFlushKey(key.raw_handle() as _) });
        if !matches!(stored, Ok(0)) {
            log::warn!("The registry may not be on the disk yet: {stored:?}");
        }
    }
}

/// "Stop service" in the settings leaves this value, and the package does not start the service then.
fn is_stopped_by_owner() -> bool {
    super::current_package_registry_value("service_stopped").is_ok_and(|value| value == "true")
}

/// If another program held one of our files, Windows may plan to delete it at the next start, although the new one has the
/// name now. After a way back, nothing of what the update has planned may happen.
fn settle_files() {
    let Some(folder) = program_folder() else { return };
    let result = if trial::failed_update().is_some() { pending::forget(&folder) } else { pending::settle(&folder) };
    if let Err(err) = result {
        Config::report_windows_event(&format!("Files of RustDesk may be missing after the next start of Windows: {err}"));
    }
}

/// What the way back has put aside, because a program of the new version was still running.
fn delete_leftovers() {
    let Some(folder) = program_folder() else { return };
    // One of these may be a new file that gets its name at the next start.
    if pending::waiting(&folder).is_some() {
        return;
    }
    for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_uppercase();
        if name.starts_with("TB") && name.ends_with(".TMP") {
            fs::remove_file(entry.path()).ok();
        }
    }
}

/// In the service, some time after its start: an update is over then, whichever version has stayed.
pub(super) fn clean_up_later() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        settle_files();
        let has_passed = state_of_own_trial().as_deref() == Some(PASSED);
        if has_passed {
            // Windows Installer has finished behind the second step.
            store_registry();
            store_everything();
        }
        std::thread::sleep(Duration::from_secs(10 * 60));
        delete_leftovers();
        let task = super::trusted_system_dir().map(|system| system.join("Tasks").join(TASK));
        if task.is_ok_and(|task| task.exists()) {
            if let Err(err) = run_schtasks(&["/delete", "/tn", TASK, "/f"]) {
                log::warn!("The task for an interrupted update stays: {err}");
            }
        }
        if has_passed {
            forget_settings();
            if let Some(note) = place_of_note() {
                fs::remove_file(note).ok();
            }
        }
    });
}

/// The second step: whether the service that Windows Installer has started stays. No program without administrator rights can
/// end it or its server.
pub(crate) fn watch_service() -> i32 {
    if !super::is_root() {
        eprintln!("Only Windows Installer looks after a new version.");
        return 1;
    }
    crate::common::global_init();
    crate::load_custom_client();
    settle_files();
    let Some(problem) = problem_of_service() else {
        forget_settings();
        return 0;
    };
    say_failed(problem);
    1
}

fn problem_of_service() -> Option<&'static str> {
    const PAUSE: Duration = Duration::from_millis(100);
    const LOOKS: u32 = 150;
    const TOO_MANY_SERVERS: usize = 3;
    /// Since the last start of Windows.
    const NEVER_STARTED: u32 = 1077;
    if is_stopped_by_owner() {
        return None;
    }
    let service = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|manager| manager.open_service(crate::get_app_name(), ServiceAccess::QUERY_STATUS))
        .ok()?;
    let mut watched = None;
    // Those that were started for the same session one after the other.
    let mut session = None;
    let mut servers = Vec::new();
    for _ in 0..LOOKS {
        std::thread::sleep(PAUSE);
        // What cannot be seen is no fault of this version.
        let Ok(status) = service.query_status() else { continue };
        let process = status.process_id.filter(|_| status.current_state != ServiceState::Stopped);
        match process {
            // Windows Installer has not started it, because the owner has switched it off.
            None if watched.is_none() && status.exit_code == ServiceExitCode::Win32(NEVER_STARTED) => return None,
            Some(process) if *watched.get_or_insert(process) == process => {
                for (server, its_session) in servers_of(process).unwrap_or_default() {
                    if session != Some(its_session) {
                        session = Some(its_session);
                        servers.clear();
                    }
                    if !servers.contains(&server) {
                        servers.push(server);
                    }
                }
                if servers.len() >= TOO_MANY_SERVERS {
                    return Some("its server ends again and again");
                }
            }
            // An administrator has stopped it.
            None if status.exit_code == ServiceExitCode::Win32(0) => return None,
            _ => return Some("its service ends by itself"),
        }
    }
    None
}

/// In the service: when a version crashes in the second step, Windows starts it once more, while Windows Installer is
/// already bringing the one before back.
pub(super) fn is_failed() -> bool {
    state_of_own_trial().is_some_and(|state| state.starts_with("failed"))
}

/// Waits for the version before. Returns whether it is there.
pub(super) fn makes_way(is_running: impl Fn() -> bool) -> bool {
    for _ in 0..300 {
        if !is_running() {
            return false;
        }
        if !is_still_there() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // A bad version is better than none.
    false
}

/// Whether the file of the program beside this process is still that of this version.
fn is_still_there() -> bool {
    let library = std::env::current_exe().and_then(|program| fs::read(program.with_file_name("librustdesk.dll")));
    library.map_or(false, |library| library.windows(VERSION.len()).any(|part| part == VERSION.as_bytes()))
}

/// The servers that the service has started, and their sessions.
fn servers_of(service: u32) -> ResultType<Vec<(u32, u32)>> {
    let own_name = std::env::current_exe()?.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut found = Vec::new();
    unsafe {
        let processes = WinHandleGuard::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?)?;
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut next = Process32FirstW(processes.get(), &mut entry);
        while next.is_ok() {
            if entry.th32ParentProcessID == service && process_entry_image_name(&entry).eq_ignore_ascii_case(&own_name) {
                let session = get_session_id_of_process(entry.th32ProcessID);
                found.extend(session.map(|session| (entry.th32ProcessID, session)));
            }
            next = Process32NextW(processes.get(), &mut entry);
        }
    }
    Ok(found)
}

fn kept(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.before-update"))
}

/// Without a copy, the version before finds the settings as the new one has left them.
fn keep_settings(folder: &Path) {
    for name in SETTINGS {
        let keep = || {
            let unfinished = folder.join(format!("{name}.unfinished"));
            let content = match fs::read(folder.join(name)) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => return fs::remove_file(kept(folder, name)),
                content => content?,
            };
            write_to_disk(&unfinished, &content)?;
            fs::rename(&unfinished, kept(folder, name))
        };
        match keep() {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                Config::report_windows_event(&format!("There is no copy of {name} for the way back: {err}"));
            }
            _ => {}
        }
    }
}

/// At the start of the service, before it reads them. Each copy is used once: what is changed later stays.
pub(super) fn put_settings_back(folder: &Path) {
    if trial::failed_update().is_none() {
        return;
    }
    for name in SETTINGS {
        match fs::rename(kept(folder, name), folder.join(name)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                Config::report_windows_event(&format!("The former {name} cannot be put back: {err}"));
            }
            _ => {}
        }
    }
}

fn settings_folder() -> ResultType<PathBuf> {
    Ok(program_data_dir()?.join(crate::get_app_name()).join("config"))
}

fn forget_settings() {
    let Ok(folder) = settings_folder() else { return };
    for name in SETTINGS {
        fs::remove_file(kept(&folder, name)).ok();
    }
}

fn try_this_version(password: Option<SensitivePassword>) -> ResultType<()> {
    let (mut door, mut reserved) = (Door::default(), ReservedPorts::default());
    let mut is_ready = || {
        // Nobody is served there yet, but the service has to open it right after this.
        if is_stopped_by_owner() {
            return Ok(());
        }
        let open = |port| port_reservation::open_public_port(&mut reserved, port);
        door.keep(door::is_wanted(), &Config::public_ports(), Instant::now(), open);
        match door.failure() {
            Some(err) => Err(anyhow!("it cannot open its port: {err}")),
            None => Ok(()),
        }
    };
    let had_session = Cell::new(false);
    let start = |_: &SensitivePassword| {
        let session = current_service_session_id().ok_or_else(|| anyhow!("Windows names no session"))?;
        had_session.set(true);
        launch_windows_service_server(session, None)
    };
    let lets_in = |server: &WindowsServiceProcessTree, _: &SensitivePassword| match &password {
        Some(password) => lets_owner_in(server, password),
        // Nobody could connect before either.
        None => turns(server),
    };
    let any_password = || SensitivePassword::new(String::new());
    match trial::serves(LIMIT, || true, &mut is_ready, any_password, start, lets_in) {
        // The service waits for one, too.
        Err(err) if !had_session.get() => {
            log::warn!("This version could not be tried: {err}");
            Ok(())
        }
        result => result,
    }
}

fn program_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_owned())
}

fn place_of_note() -> Option<PathBuf> {
    Some(program_folder()?.join(FAILED_UPDATE))
}

/// It is on the disk when this returns. Other versions only take notice of the first line (`trial::failed_update`), and setup
/// may show the second one.
fn leave_note(state: &str) {
    let version = version_on_trial();
    let note = format!("{version}\n{}\n", state.replace(['\r', '\n'], " "));
    let written = place_of_note()
        .ok_or(io::ErrorKind::NotFound.into())
        .and_then(|place| write_to_disk(&place, note.as_bytes()));
    if let Err(err) = written {
        Config::report_windows_event(&format!("The state of the update to {version} cannot be stored: {err}"));
    }
}

fn write_to_disk(file: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(file)?;
    file.write_all(content)?;
    file.sync_all()
}

/// Windows Installer does not wait until the new files are on the disk, which can take half a minute. After a power cut in
/// that time, they would be full of zeros, and nothing would start.
fn store_everything() {
    let program = std::env::current_exe().unwrap_or_default();
    let Some(Component::Prefix(drive)) = program.components().next() else {
        return log::error!("The drive of {} is not known", program.display());
    };
    let drive = format!(r"\\.\{}", drive.as_os_str().to_string_lossy());
    let stored = fs::OpenOptions::new().write(true).open(&drive).and_then(|drive| drive.sync_all());
    if let Err(err) = stored {
        log::error!("The new files may not be on the disk {drive} yet: {err}");
    }
}

/// The password of the service, or nothing if there is none.
fn stored_password() -> ResultType<Option<SensitivePassword>> {
    // A program that only connects to others lets nobody in.
    if config::is_outgoing_only() {
        return Ok(None);
    }
    let begin = Instant::now();
    loop {
        match read_password() {
            // Another program may only have the file open for a moment.
            Err(err) if begin.elapsed() < PASSWORD_PATIENCE => log::warn!("Trying again: {err}"),
            result => return result,
        }
        std::thread::sleep(Duration::from_secs(1));
        Config::find_missing_password();
    }
}

fn read_password() -> ResultType<Option<SensitivePassword>> {
    match Config::read_permanent_password_prs() {
        PermanentPasswordPrsRead::Available(prs) => Ok(Some(SensitivePassword::new(prs))),
        PermanentPasswordPrsRead::UndecryptableStorage => bail!("it cannot read the password. Set one with rustdesk --password, and repeat the update"),
        PermanentPasswordPrsRead::Empty => {
            let is_there = |name| {
                let settings = fs::read_to_string(Config::file().with_file_name(name));
                settings.is_ok_and(|settings| trial::holds_password(&settings))
            };
            if SETTINGS_WITH_PASSWORD.into_iter().any(is_there) {
                bail!("it does not find the password that the version before had");
            }
            Ok(None)
        }
    }
}

fn lets_owner_in(server: &WindowsServiceProcessTree, password: &SensitivePassword) -> ResultType<()> {
    let (viewer, visitor) = match connect_to_itself() {
        Ok(both) => both,
        // A program for security may forbid it, which says nothing about this version.
        Err(err) => {
            log::warn!("The password cannot be tried: {err}");
            return turns(server);
        }
    };
    server.page.hand_over_connection(&visitor, server.identity.pid)?;
    drop(visitor);
    prove(viewer, password.as_str())
}

/// Whether the network runtime of the server works.
fn turns(server: &WindowsServiceProcessTree) -> ResultType<()> {
    let begin = Instant::now();
    while !server.page.network_has_ever_turned() {
        if begin.elapsed() >= ANSWER_LIMIT || server.has_ended()? {
            bail!("its server takes no connections");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

impl trial::Child for WindowsServiceProcessTree {
    fn has_ended(&self) -> ResultType<Option<String>> {
        Ok(match WindowsServiceProcessTree::has_ended(self)? {
            true => Some(self.exit_code()?),
            false => None,
        })
    }

    fn end(self) {
        if let Err(err) = self.terminate() {
            log::error!("The server of the trial does not end: {err}");
        }
        let begin = Instant::now();
        while !self.is_empty().unwrap_or(true) && begin.elapsed() < WINDOWS_SERVICE_FORCED_CHILD_EXIT_TIMEOUT {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl WindowsServiceProcessTree {
    fn exit_code(&self) -> io::Result<String> {
        let mut code = 0;
        if unsafe { winapi::um::processthreadsapi::GetExitCodeProcess(self.process.raw(), &mut code) } == super::FALSE {
            return Err(io::Error::last_os_error());
        }
        Ok(format!("exit code {code:#x}"))
    }
}
