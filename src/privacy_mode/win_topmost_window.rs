//! Windows privacy mode: every screen is covered by windows of a process that this module owns.
//!
//! Windows sorts windows into bands. An ordinary topmost window stays below the Start menu,
//! notifications, Task Manager and the touch keyboard. The topmost windows of a process whose token
//! has the UIAccess flag are above all of them, and only a holder of SeTcbPrivilege can set that flag.
//! The service-owned server therefore starts `libs/privacy_cover` on a copy of its own LocalSystem
//! token. It never puts the flag on a token of the logged-on user: any program of that user could
//! copy such a token and then control elevated windows.
//!
//! The process is the cover. It is started to blank the screens and ended to show them again, so no
//! hidden window or idle helper is left between sessions, and the end of either process shows the
//! screens. A server without the service's token cannot offer privacy mode, and one that has it offers
//! privacy mode only after a trial with invisible covers has shown that this machine allows it.

use super::{PrivacyMode, PrivacyModeConnectionOwner, PrivacyModeState};
use crate::platform::windows::{
    is_root, require_current_exe_is_fixed_service_runtime, require_existing_file_no_reparse,
};
use contract::CoverExit;
use hbb_common::{anyhow::anyhow, bail, log, ResultType};
use std::{
    ffi::OsStr,
    io::Error,
    mem,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU64, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant},
};
use winapi::{
    ctypes::c_void,
    shared::{
        minwindef::{BOOL, DWORD, FALSE, LPARAM, TRUE},
        ntdef::HANDLE,
        windef::HWND,
        winerror::WAIT_TIMEOUT,
    },
    um::{
        jobapi2::{CreateJobObjectW, SetInformationJobObject, TerminateJobObject},
        processthreadsapi::{
            CreateProcessAsUserW, DeleteProcThreadAttributeList, GetCurrentProcess,
            GetExitCodeProcess, InitializeProcThreadAttributeList, OpenProcessToken,
            UpdateProcThreadAttribute, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
        },
        securitybaseapi::{
            CreateRestrictedToken, CreateWellKnownSid, DuplicateTokenEx, SetTokenInformation,
        },
        synchapi::WaitForSingleObject,
        userenv::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        winbase::{
            CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
            STARTF_USESHOWWINDOW, STARTUPINFOEXW, WAIT_OBJECT_0,
        },
        winnt::{
            JobObjectExtendedLimitInformation, SecurityAnonymous, TokenOwner, TokenPrimary,
            TokenUIAccess, WinBuiltinAdministratorsSid, WinLocalSystemSid, DISABLE_MAX_PRIVILEGE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT,
            TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_OWNER, TOKEN_QUERY, WELL_KNOWN_SID_TYPE,
        },
        winuser::{
            EnumThreadWindows, FindWindowExW, GetClassNameW, GetWindowThreadProcessId, SW_HIDE,
        },
    },
};

#[allow(dead_code)]
#[path = "../../libs/privacy_cover/src/contract.rs"]
pub(super) mod contract;
const _: () = assert!(contract::INPUT_OF_VIEWER as usize == enigo::ENIGO_INPUT_EXTRA_VALUE);

const READY_DEADLINE: Duration = Duration::from_millis(4_000);
const READY_POLL_MS: DWORD = 20;
const STOP_DEADLINE_MS: DWORD = 2_000;
/// A trial can fail for a passing reason, such as a session without a screen or a slow start of
/// Windows, so it is repeated after a pause that doubles. After this many failures, about half a
/// minute, it is repeated only when a Remote login or a request asks: every trial puts invisible windows
/// over the screens, which a machine that cannot pass should not see for ever.
const TRIALS_WITHOUT_REQUEST: u32 = 5;
const FIRST_TRIAL_PAUSE: Duration = Duration::from_secs(2);

// `winapi` does not define these.
const PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY: usize = 0x0002_0007;
const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002_000D;
const PROCESS_CREATION_MITIGATION_POLICY_EXTENSION_POINT_DISABLE_ALWAYS_ON: u64 = 1 << 32;

/// The cover that the current privacy owner has on the screens.
struct ActiveCover {
    generation: u64,
    process_id: DWORD,
}

static ACTIVE_COVER: Mutex<Option<ActiveCover>> = Mutex::new(None);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Whether this machine lets the cover do its work, as far as this server has seen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Capability {
    Untried,
    /// A trial is running.
    Trying,
    /// No trial has succeeded yet. The next one follows after a pause or a request.
    Failing,
    Works,
    /// A real cover failed where every trial had succeeded, so a trial proves nothing here. This
    /// lasts until the server restarts.
    Withdrawn,
}

struct Trials {
    capability: Capability,
    failures: u32,
    /// Someone asks for the next trial, so the pause before it ends at once.
    is_wanted: bool,
}

static TRIALS: Mutex<Trials> = Mutex::new(Trials {
    capability: Capability::Untried,
    failures: 0,
    is_wanted: false,
});
static TRIALS_CHANGED: Condvar = Condvar::new();

#[derive(Clone, Copy, Eq, PartialEq)]
enum Purpose {
    Cover,
    /// The same process with invisible covers. It ends by itself.
    Trial,
}

/// The exact process this module started. It is created inside the job, which admits no second
/// process, and this is the only handle to the job: when the handle closes, for example because the
/// server crashed, Windows ends the cover.
struct CoverProcess {
    job: OwnedHandle,
    process: OwnedHandle,
    process_id: DWORD,
    generation: u64,
}

impl CoverProcess {
    fn create(purpose: Purpose) -> ResultType<(Self, DWORD)> {
        let cover_exe = cover_executable()?;
        let install_dir = cover_exe
            .parent()
            .ok_or_else(|| anyhow!("the privacy cover has no parent directory"))?;
        let token = cover_token()?;
        let environment = TokenEnvironment::new(&token)?;
        let job = create_cover_job()?;
        let mut attributes = CreationAttributes::new(&job)?;

        let application = wide(cover_exe.as_os_str());
        let directory = wide(install_dir.as_os_str());
        let mut desktop = wide(OsStr::new("winsta0\\default"));
        let mut startup: STARTUPINFOEXW = unsafe { mem::zeroed() };
        startup.StartupInfo.cb = mem::size_of::<STARTUPINFOEXW>() as DWORD;
        startup.StartupInfo.lpDesktop = desktop.as_mut_ptr();
        startup.lpAttributeList = attributes.as_mut_ptr();
        if purpose == Purpose::Trial {
            startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
            startup.StartupInfo.wShowWindow = SW_HIDE as u16;
        }
        let mut created: PROCESS_INFORMATION = unsafe { mem::zeroed() };
        if unsafe {
            CreateProcessAsUserW(
                raw(&token),
                application.as_ptr(),
                null_mut(),
                null_mut(),
                null_mut(),
                FALSE,
                CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.0,
                directory.as_ptr(),
                &mut startup.StartupInfo,
                &mut created,
            )
        } == FALSE
        {
            bail!(
                "failed to start the privacy cover: {}",
                Error::last_os_error()
            );
        }
        let (process, _thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(created.hProcess as _),
                OwnedHandle::from_raw_handle(created.hThread as _),
            )
        };
        let cover = Self {
            job,
            process,
            process_id: created.dwProcessId,
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
        };
        Ok((cover, created.dwThreadId))
    }

    fn start() -> ResultType<Self> {
        let (cover, first_thread_id) = Self::create(Purpose::Cover)?;
        cover.wait_until_ready(first_thread_id)?;
        Ok(cover)
    }

    /// Lets the cover try everything on this machine with invisible windows.
    fn try_out() -> ResultType<()> {
        let (cover, _) = Self::create(Purpose::Trial)?;
        if cover.is_running(READY_DEADLINE.as_millis() as DWORD)? {
            bail!("it did not end in time");
        }
        match exit_reason(&cover.process) {
            Some(CoverExit::Probed) => Ok(()),
            _ => bail!("{}", cover.end_description()),
        }
    }

    /// The cover creates its ready window on its first thread, after it has covered every screen of
    /// both standing desktops. The thread belongs to the retained process, so no other process can
    /// supply the window.
    fn wait_until_ready(&self, first_thread_id: DWORD) -> ResultType<()> {
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            let ready = has_ready_window(first_thread_id, self.process_id);
            if !self.is_running(READY_POLL_MS)? {
                withdraw_offer_for(exit_reason(&self.process));
                bail!(
                    "The privacy cover did not start: {}",
                    self.end_description()
                );
            }
            if ready {
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!("The privacy cover did not become ready in time");
            }
        }
    }

    fn is_running(&self, wait_ms: DWORD) -> ResultType<bool> {
        match unsafe { WaitForSingleObject(raw(&self.process), wait_ms) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            _ => bail!(
                "failed to query the privacy cover process: {}",
                Error::last_os_error()
            ),
        }
    }

    /// Shows the screens again. The windows are gone once the process has ended.
    fn stop(&self) -> ResultType<()> {
        if unsafe { TerminateJobObject(raw(&self.job), CoverExit::Stopped.code()) } == FALSE {
            bail!(
                "failed to end the privacy cover: {}",
                Error::last_os_error()
            );
        }
        if self.is_running(STOP_DEADLINE_MS)? {
            bail!("the privacy cover did not end in time");
        }
        Ok(())
    }

    fn end_description(&self) -> &'static str {
        exit_reason(&self.process).map_or("it ended unexpectedly", CoverExit::describe)
    }

    /// Reports a cover that ends without being told to, because the screens are then visible while
    /// the remote user still relies on privacy. The person at the machine ends it with Ctrl+P, which
    /// the cover handles itself so that it works even if this server hangs.
    fn watch(&self, owner: &PrivacyModeConnectionOwner) -> ResultType<()> {
        let process = self.process.try_clone()?;
        let generation = self.generation;
        let conn_id = owner.conn_id();
        let cm_auth_token = owner.cm_auth_token().to_owned();
        std::thread::Builder::new()
            .name("rustdesk-privacy-cover".to_owned())
            .spawn(move || {
                if unsafe { WaitForSingleObject(raw(&process), INFINITE) } != WAIT_OBJECT_0 {
                    log::error!(
                        "Failed to watch the privacy cover: {}",
                        Error::last_os_error()
                    );
                }
                let reason = exit_reason(&process);
                withdraw_offer_for(reason);
                let state = match reason {
                    Some(CoverExit::Stopped) => return,
                    Some(CoverExit::EscapePressed) => PrivacyModeState::OffByPeer,
                    reason => {
                        log::error!(
                            "The privacy cover was lost: {}",
                            reason.map_or("it ended unexpectedly", CoverExit::describe)
                        );
                        PrivacyModeState::OffUnknown
                    }
                };
                if let Some(Err(error)) =
                    super::turn_off_lost_privacy(conn_id, &cm_auth_token, state, || {
                        active_generation() == Some(generation)
                    })
                {
                    log::error!("Failed to turn off privacy mode after its cover ended: {error}");
                }
            })
            .map_err(|error| anyhow!("failed to watch the privacy cover: {error}"))?;
        Ok(())
    }
}

/// An environment block made for the cover's own token.
struct TokenEnvironment(*mut c_void);

impl TokenEnvironment {
    fn new(token: &OwnedHandle) -> ResultType<Self> {
        let mut environment = null_mut();
        if unsafe { CreateEnvironmentBlock(&mut environment, raw(token), FALSE) } == FALSE {
            bail!(
                "failed to create the privacy cover environment: {}",
                Error::last_os_error()
            );
        }
        if environment.is_null() {
            bail!("Windows returned no privacy cover environment");
        }
        Ok(Self(environment))
    }
}

impl Drop for TokenEnvironment {
    fn drop(&mut self) {
        if unsafe { DestroyEnvironmentBlock(self.0) } == FALSE {
            log::warn!(
                "Failed to destroy the privacy cover environment: {}",
                Error::last_os_error()
            );
        }
    }
}

pub struct PrivacyModeImpl {
    impl_key: String,
    owner: Option<PrivacyModeConnectionOwner>,
    cover: Option<CoverProcess>,
}

impl PrivacyModeImpl {
    pub fn new(impl_key: &str) -> Self {
        Self {
            impl_key: impl_key.to_owned(),
            owner: None,
            cover: None,
        }
    }
}

impl PrivacyMode for PrivacyModeImpl {
    fn clear(&mut self) -> ResultType<()> {
        self.turn_off_privacy(None)
    }

    fn turn_on_privacy(&mut self, mut owner: PrivacyModeConnectionOwner) -> ResultType<bool> {
        if !super::can_notify_connection(owner.conn_id()) {
            bail!("The end of privacy mode could not be reported to this connection");
        }
        if self.check_on_owner(&owner)? {
            if let Some(cover) = self.cover.as_ref() {
                if cover.is_running(0)? {
                    return Ok(true);
                }
            }
        }
        // Retires a cover that has just ended, or one that an earlier attempt could not end.
        self.turn_off_privacy(None)?;

        owner.ensure_activation_current()?;
        let cover = CoverProcess::start()?;
        cover.watch(&owner)?;
        if let Err(activation_error) = owner.commit_activation() {
            return Err(match cover.stop() {
                Ok(()) => activation_error,
                Err(error) => anyhow!("{activation_error}; {error}"),
            });
        }
        *ACTIVE_COVER.lock().unwrap() = Some(ActiveCover {
            generation: cover.generation,
            process_id: cover.process_id,
        });
        self.cover = Some(cover);
        self.owner = Some(owner);
        Ok(true)
    }

    fn turn_off_privacy(&mut self, state: Option<PrivacyModeState>) -> ResultType<()> {
        if let Some(cover) = self.cover.as_ref() {
            // On failure the cover stays owned, so that the next attempt can end it.
            cover.stop()?;
        }
        self.cover = None;
        *ACTIVE_COVER.lock().unwrap() = None;
        if let (Some(owner), Some(state)) = (self.owner.take(), state) {
            super::notify_connection(owner.conn_id(), state, &self.impl_key);
        }
        Ok(())
    }

    #[inline]
    fn connection_owner(&self) -> Option<&PrivacyModeConnectionOwner> {
        self.owner.as_ref()
    }

    #[inline]
    fn get_impl_key(&self) -> &str {
        &self.impl_key
    }
}

/// Whether this process can cover the screens at all. A portable run, or any other server that the
/// installed service did not start, has neither the token for the highest window band nor access to
/// the secure desktop, where UAC prompts and the lock screen appear.
fn has_authority() -> bool {
    crate::common::is_service_owned_server_process() && is_root()
}

/// Whether a trial has shown that this machine lets the cover do its work. This never waits.
pub(super) fn is_available() -> bool {
    TRIALS.lock().unwrap().capability == Capability::Works
}

/// Whether the answer of `is_available` can still become yes.
pub(super) fn is_undecided() -> bool {
    matches!(
        TRIALS.lock().unwrap().capability,
        Capability::Trying | Capability::Failing
    )
}

/// Whether it is too early to call the machine unable.
pub(super) fn is_not_ready_yet() -> bool {
    let trials = TRIALS.lock().unwrap();
    match trials.capability {
        Capability::Trying => true,
        Capability::Failing => trials.failures < TRIALS_WITHOUT_REQUEST,
        _ => false,
    }
}

/// The end of the trial that is running or was asked for.
#[derive(Clone, Copy)]
pub(super) struct NextTrial {
    failures_before: u32,
}

impl NextTrial {
    /// Ends the pause before the next trial, if there is one. Returns `None` if nothing is left to
    /// find out.
    pub(super) fn ask() -> Option<Self> {
        let mut trials = TRIALS.lock().unwrap();
        match trials.capability {
            Capability::Trying => {}
            Capability::Failing => {
                trials.is_wanted = true;
                TRIALS_CHANGED.notify_all();
            }
            _ => return None,
        }
        Some(Self {
            failures_before: trials.failures,
        })
    }

    fn is_pending(self, trials: &Trials) -> bool {
        matches!(trials.capability, Capability::Trying | Capability::Failing)
            && trials.failures == self.failures_before
    }

    pub(super) fn has_ended(self) -> bool {
        !self.is_pending(&TRIALS.lock().unwrap())
    }

    pub(super) fn wait(self, limit: Duration) {
        let trials = TRIALS.lock().unwrap();
        let _ = TRIALS_CHANGED.wait_timeout_while(trials, limit, |trials| self.is_pending(trials));
    }
}

/// Finds out in the background whether this machine lets the cover do its work.
pub(super) fn start_trials() {
    let mut trials = TRIALS.lock().unwrap();
    if trials.capability != Capability::Untried || !has_authority() {
        return;
    }
    let thread = std::thread::Builder::new()
        .name("rustdesk-privacy-trial".to_owned())
        .spawn(run_trials);
    match thread {
        Ok(_) => trials.capability = Capability::Trying,
        Err(error) => log::error!("Failed to start the trial of the privacy cover: {error}"),
    }
}

/// Ends with the first success. The thread sleeps when it has to be asked for another trial.
fn run_trials() {
    let mut last_failure = String::new();
    loop {
        let result = CoverProcess::try_out();
        let mut trials = TRIALS.lock().unwrap();
        let Err(error) = result else {
            trials.capability = Capability::Works;
            TRIALS_CHANGED.notify_all();
            return;
        };
        trials.capability = Capability::Failing;
        trials.failures = trials.failures.saturating_add(1);
        TRIALS_CHANGED.notify_all();
        let failure = error.to_string();
        if failure != last_failure {
            log::warn!("Privacy mode is not offered, because its trial failed: {failure}");
            last_failure = failure;
        }
        let is_idle = |trials: &mut Trials| !trials.is_wanted;
        let mut trials = if trials.failures < TRIALS_WITHOUT_REQUEST {
            let pause = FIRST_TRIAL_PAUSE * 2u32.pow(trials.failures - 1);
            let (trials, _) = TRIALS_CHANGED
                .wait_timeout_while(trials, pause, is_idle)
                .unwrap();
            trials
        } else {
            TRIALS_CHANGED.wait_while(trials, is_idle).unwrap()
        };
        trials.is_wanted = false;
        trials.capability = Capability::Trying;
    }
}

/// Withdraws the offer when a real cover shows that this machine does not allow it after all.
fn withdraw_offer_for(reason: Option<CoverExit>) {
    if reason.map_or(false, CoverExit::withdraws_offer) {
        TRIALS.lock().unwrap().capability = Capability::Withdrawn;
        TRIALS_CHANGED.notify_all();
    }
}

/// Whether the first window with this title on the calling thread's desktop belongs to the active
/// cover. Windows searches from the top, where the cover is.
pub(super) fn owns_window_titled(title: &str) -> bool {
    let title = wide(OsStr::new(title));
    let mut process_id = 0;
    unsafe {
        let window = FindWindowExW(null_mut(), null_mut(), null(), title.as_ptr());
        if window.is_null() {
            return false;
        }
        GetWindowThreadProcessId(window, &mut process_id);
    }
    process_id != 0
        && ACTIVE_COVER
            .lock()
            .unwrap()
            .as_ref()
            .map_or(false, |active| active.process_id == process_id)
}

fn active_generation() -> Option<u64> {
    ACTIVE_COVER
        .lock()
        .unwrap()
        .as_ref()
        .map(|active| active.generation)
}

/// The cover beside the running service executable, in the directory that only administrators can
/// change.
fn cover_executable() -> ResultType<PathBuf> {
    let service_exe = require_current_exe_is_fixed_service_runtime()?;
    let cover_exe = service_exe.with_file_name(contract::COVER_EXE);
    require_existing_file_no_reparse(&cover_exe, "Windows privacy cover")?;
    Ok(cover_exe)
}

/// A copy of this process's LocalSystem token, without privileges, without the rights of
/// Administrators and with the UIAccess flag.
///
/// The account stays LocalSystem. The window station and the desktops admit only that account,
/// Administrators and the logon of the present user. `LogonUserExExW` could give a lesser account
/// that logon's group, but reaching the secure desktop from it is neither documented nor tried.
fn cover_token() -> ResultType<OwnedHandle> {
    let mut system = well_known_sid(WinLocalSystemSid)?;
    let mut administrators = well_known_sid(WinBuiltinAdministratorsSid)?;
    unsafe {
        let mut handle: HANDLE = null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut handle,
        ) == FALSE
        {
            bail!(
                "failed to open the server token: {}",
                Error::last_os_error()
            );
        }
        let own = OwnedHandle::from_raw_handle(handle as _);

        if DuplicateTokenEx(
            raw(&own),
            TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY,
            null_mut(),
            SecurityAnonymous,
            TokenPrimary,
            &mut handle,
        ) == FALSE
        {
            bail!(
                "failed to copy the server token: {}",
                Error::last_os_error()
            );
        }
        let copy = OwnedHandle::from_raw_handle(handle as _);

        // New objects of LocalSystem belong to Administrators by default, a group that cannot own
        // anything once it only serves to deny.
        let mut owner = TOKEN_OWNER {
            Owner: system.as_mut_ptr() as _,
        };
        if SetTokenInformation(
            raw(&copy),
            TokenOwner,
            &mut owner as *mut TOKEN_OWNER as _,
            mem::size_of::<TOKEN_OWNER>() as DWORD,
        ) == FALSE
        {
            bail!(
                "failed to set the owner for objects of the privacy cover: {}",
                Error::last_os_error()
            );
        }

        // The new handle has the access rights of the handle it is made from.
        let mut deny_only = SID_AND_ATTRIBUTES {
            Sid: administrators.as_mut_ptr() as _,
            Attributes: 0,
        };
        if CreateRestrictedToken(
            raw(&copy),
            DISABLE_MAX_PRIVILEGE,
            1,
            &mut deny_only,
            0,
            null_mut(),
            0,
            null_mut(),
            &mut handle,
        ) == FALSE
        {
            bail!(
                "failed to reduce the rights of the privacy cover: {}",
                Error::last_os_error()
            );
        }
        let token = OwnedHandle::from_raw_handle(handle as _);

        let mut ui_access: DWORD = 1;
        if SetTokenInformation(
            raw(&token),
            TokenUIAccess,
            &mut ui_access as *mut DWORD as _,
            mem::size_of::<DWORD>() as DWORD,
        ) == FALSE
        {
            bail!(
                "failed to allow the privacy cover above system windows: {}",
                Error::last_os_error()
            );
        }
        Ok(token)
    }
}

/// Room for the largest SID, aligned for its parts.
fn well_known_sid(kind: WELL_KNOWN_SID_TYPE) -> ResultType<[u32; 17]> {
    let mut sid = [0u32; 17];
    let mut size = mem::size_of_val(&sid) as DWORD;
    if unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr() as _, &mut size) } == FALSE {
        bail!(
            "failed to name a Windows account: {}",
            Error::last_os_error()
        );
    }
    Ok(sid)
}

/// A job that ends its process with its last handle and admits no second process.
fn create_cover_job() -> ResultType<OwnedHandle> {
    unsafe {
        let handle = CreateJobObjectW(null_mut(), null());
        if handle.is_null() {
            bail!(
                "failed to create the privacy cover job: {}",
                Error::last_os_error()
            );
        }
        let job = OwnedHandle::from_raw_handle(handle as _);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        if SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            &mut limits as *mut _ as *mut c_void,
            mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as DWORD,
        ) == FALSE
        {
            bail!(
                "failed to configure the privacy cover job: {}",
                Error::last_os_error()
            );
        }
        Ok(job)
    }
}

/// What Windows applies to the cover before any of its code runs: its job, and a ban on extension
/// points, through which AppInit DLLs, window hooks and old input methods enter other processes.
struct CreationAttributes {
    /// Storage of the attribute list, aligned for pointers. It never moves or grows.
    list: Vec<usize>,
    /// The list refers to these values until it is deleted.
    values: Box<(HANDLE, u64)>,
}

impl CreationAttributes {
    fn new(job: &OwnedHandle) -> ResultType<Self> {
        const ATTRIBUTES: DWORD = 2;
        let mut size = 0;
        // This call only asks for the size, and it always reports an error.
        unsafe { InitializeProcThreadAttributeList(null_mut(), ATTRIBUTES, 0, &mut size) };
        let mut list = vec![0usize; size.div_ceil(mem::size_of::<usize>())];
        if list.is_empty()
            || unsafe {
                InitializeProcThreadAttributeList(list.as_mut_ptr() as _, ATTRIBUTES, 0, &mut size)
            } == FALSE
        {
            bail!(
                "failed to prepare the start of the privacy cover: {}",
                Error::last_os_error()
            );
        }
        let mut attributes = Self {
            list,
            values: Box::new((
                raw(job),
                PROCESS_CREATION_MITIGATION_POLICY_EXTENSION_POINT_DISABLE_ALWAYS_ON,
            )),
        };
        let entries = [
            (
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                &mut attributes.values.0 as *mut HANDLE as *mut c_void,
                mem::size_of::<HANDLE>(),
            ),
            (
                PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                &mut attributes.values.1 as *mut u64 as *mut c_void,
                mem::size_of::<u64>(),
            ),
        ];
        for (attribute, value, size) in entries {
            if unsafe {
                UpdateProcThreadAttribute(
                    attributes.as_mut_ptr(),
                    0,
                    attribute,
                    value,
                    size,
                    null_mut(),
                    null_mut(),
                )
            } == FALSE
            {
                bail!(
                    "failed to limit the privacy cover process: {}",
                    Error::last_os_error()
                );
            }
        }
        Ok(attributes)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.list.as_mut_ptr() as _
    }
}

impl Drop for CreationAttributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

fn has_ready_window(thread_id: DWORD, process_id: DWORD) -> bool {
    struct Search {
        class: Vec<u16>,
        process_id: DWORD,
        found: bool,
    }

    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
        let search = &mut *(search as *mut Search);
        let mut process_id = 0;
        GetWindowThreadProcessId(window, &mut process_id);
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        search.found = process_id == search.process_id
            && class.get(..length.max(0) as usize) == Some(search.class.as_slice());
        if search.found {
            FALSE
        } else {
            TRUE
        }
    }

    let mut search = Search {
        class: contract::READY_CLASS.encode_utf16().collect(),
        process_id,
        found: false,
    };
    // The return value also tells whether the search was stopped, so only `found` counts.
    unsafe { EnumThreadWindows(thread_id, Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

/// The reason the ended process gave, or `None` if it ended without giving one.
fn exit_reason(process: &OwnedHandle) -> Option<CoverExit> {
    let mut code = 0;
    if unsafe { GetExitCodeProcess(raw(process), &mut code) } == FALSE {
        return None;
    }
    CoverExit::from_code(code)
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle() as HANDLE
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}
