//! The trial of a new version, `RustDesk.exe --trial`.
//!
//! Windows Installer starts it once during an update, when the files of the new version are in their place and the service
//! has not started yet (`Trial` in res/msi/Package/Package.wxs). If this fails, Windows Installer puts everything back,
//! and the version before goes on. Once it has worked, nothing leads back. A note beside the program names the version that
//! was tried. The way back leaves it there, and the version before tells the owner.
//!
//! The settings are only read. So whatever a version changes in them at its start is not tried.

use super::{
    current_service_session_id, launch_windows_service_server, port_reservation, program_data_dir,
    WindowsServiceProcessTree, WINDOWS_SERVICE_FORCED_CHILD_EXIT_TIMEOUT,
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
    path::Component,
    time::{Duration, Instant},
};

const PASSWORD_PATIENCE: Duration = Duration::from_secs(30);

/// Returns the exit code for Windows Installer.
pub(crate) fn run() -> i32 {
    // Windows Installer waits without an end, and nobody can connect meanwhile.
    std::thread::spawn(|| {
        std::thread::sleep(LIMIT + Duration::from_secs(60));
        std::process::exit(1);
    });
    if !super::is_root() {
        eprintln!("Only Windows Installer tries a version.");
        return 1;
    }
    leave_note();
    store_everything();
    match prepare().and_then(|()| try_this_version()) {
        Ok(()) => {
            log::info!("This version has let its owner in, so it stays");
            0
        }
        Err(err) => {
            log::error!("The update does not work, so the version before stays: {err:#}");
            Config::report_windows_event(&format!(
                "The update to {} did not work, so the version before stays: {err:#}",
                env!("RUSTDESK_FORK_VERSION")
            ));
            1
        }
    }
}

/// As the service does it, but without the right to write the settings.
fn prepare() -> ResultType<()> {
    if !super::bootstrap() || !crate::common::global_init() {
        bail!("the program does not start");
    }
    super::require_current_exe_is_fixed_service_runtime()?;
    crate::load_custom_client();
    Config::initialize_windows_service_owned_root(&program_data_dir()?, false)?;
    hbb_common::init_log(false, "trial");
    Ok(())
}

fn try_this_version() -> ResultType<()> {
    // A program that only connects to others lets nobody in.
    let password = if config::is_outgoing_only() { None } else { stored_password()? };
    let (mut door, mut reserved) = (Door::default(), ReservedPorts::default());
    let mut is_ready = || {
        // Nobody is served there yet, but the service has to open it right after this.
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

/// Only the version that comes back takes notice of it (`trial::failed_update`).
fn leave_note() {
    let version = concat!(env!("RUSTDESK_FORK_VERSION"), "\n");
    let written = std::env::current_exe()
        .and_then(|program| fs::write(program.with_file_name(FAILED_UPDATE), version));
    if let Err(err) = written {
        Config::report_windows_event(&format!("If this update does not work, nobody will be told: {err}"));
    }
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
        PermanentPasswordPrsRead::UndecryptableStorage => bail!("it cannot read the password"),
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
