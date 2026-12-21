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
//! screens. A server without the service's token cannot offer privacy mode and does not advertise it.

use super::{PrivacyMode, PrivacyModeConnectionOwner, PrivacyModeState};
use crate::platform::windows::{
    is_root, require_current_exe_is_fixed_service_runtime, require_existing_file_no_reparse,
};
use contract::CoverExit;
use hbb_common::{allow_err, anyhow::anyhow, bail, log, ResultType};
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
        Mutex,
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
        jobapi2::{
            AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject, TerminateJobObject,
        },
        processthreadsapi::{
            CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
            ResumeThread, TerminateProcess, PROCESS_INFORMATION, STARTUPINFOW,
        },
        securitybaseapi::{CreateRestrictedToken, DuplicateTokenEx, SetTokenInformation},
        synchapi::WaitForSingleObject,
        userenv::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        winbase::{CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, INFINITE, WAIT_OBJECT_0},
        winnt::{
            JobObjectExtendedLimitInformation, SecurityAnonymous, TokenPrimary, TokenUIAccess,
            DISABLE_MAX_PRIVILEGE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
            TOKEN_DUPLICATE, TOKEN_QUERY,
        },
        winuser::{EnumThreadWindows, FindWindowExW, GetClassNameW, GetWindowThreadProcessId},
    },
};

#[allow(dead_code)]
#[path = "../../libs/privacy_cover/src/contract.rs"]
pub(super) mod contract;

/// Named only by the unused RuntimeBroker copier in `platform/windows.rs`; remove them together.
pub const INJECTED_PROCESS_EXE: &str = "RuntimeBroker_rustdesk.exe";

const READY_DEADLINE: Duration = Duration::from_millis(4_000);
const READY_POLL_MS: DWORD = 20;
const STOP_DEADLINE_MS: DWORD = 2_000;

/// The cover that the current privacy owner has on the screens.
struct ActiveCover {
    generation: u64,
    process_id: DWORD,
}

static ACTIVE_COVER: Mutex<Option<ActiveCover>> = Mutex::new(None);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// The exact process this module started. It is the only process in the job, and this is the only
/// handle to the job: when the handle closes, for example because the server crashed, Windows ends
/// the cover.
struct CoverProcess {
    job: OwnedHandle,
    process: OwnedHandle,
    process_id: DWORD,
    generation: u64,
}

impl CoverProcess {
    fn start() -> ResultType<Self> {
        let cover_exe = cover_executable()?;
        let install_dir = cover_exe
            .parent()
            .ok_or_else(|| anyhow!("the privacy cover has no parent directory"))?;
        let token = cover_token()?;
        let environment = TokenEnvironment::new(&token)?;
        let job = create_cover_job()?;

        let application = wide(cover_exe.as_os_str());
        let directory = wide(install_dir.as_os_str());
        let mut desktop = wide(OsStr::new("winsta0\\default"));
        let mut startup: STARTUPINFOW = unsafe { mem::zeroed() };
        startup.cb = mem::size_of::<STARTUPINFOW>() as DWORD;
        startup.lpDesktop = desktop.as_mut_ptr();
        let mut created: PROCESS_INFORMATION = unsafe { mem::zeroed() };
        if unsafe {
            CreateProcessAsUserW(
                raw(&token),
                application.as_ptr(),
                null_mut(),
                null_mut(),
                null_mut(),
                FALSE,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                environment.0,
                directory.as_ptr(),
                &mut startup,
                &mut created,
            )
        } == FALSE
        {
            bail!(
                "failed to start the privacy cover: {}",
                Error::last_os_error()
            );
        }
        let (process, thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(created.hProcess as _),
                OwnedHandle::from_raw_handle(created.hThread as _),
            )
        };
        if unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) } == FALSE {
            let error = Error::last_os_error();
            // The job does not own the process yet, so closing it would leave the process behind.
            unsafe { TerminateProcess(raw(&process), CoverExit::Stopped.code()) };
            bail!("failed to own the privacy cover: {error}");
        }
        let cover = Self {
            job,
            process,
            process_id: created.dwProcessId,
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
        };
        let suspend_count = unsafe { ResumeThread(raw(&thread)) };
        if suspend_count != 1 {
            bail!("the privacy cover had the unexpected suspend count {suspend_count}");
        }
        cover.wait_until_ready(created.dwThreadId)?;
        Ok(cover)
    }

    /// The cover creates its ready window on its first thread, after it has covered every screen of
    /// both standing desktops. The thread belongs to the retained process, so no other process can
    /// supply the window.
    fn wait_until_ready(&self, first_thread_id: DWORD) -> ResultType<()> {
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            let ready = has_ready_window(first_thread_id, self.process_id);
            if !self.is_running(READY_POLL_MS)? {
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
                let state = match exit_reason(&process) {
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
            allow_err!(super::set_privacy_mode_state(
                &owner,
                state,
                self.impl_key.clone(),
                1_000
            ));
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

/// Whether this process can cover the screens. A portable run, or any other server that the
/// installed service did not start, has neither the token for the highest window band nor access to
/// the secure desktop, where UAC prompts and the lock screen appear.
pub(super) fn is_available() -> bool {
    crate::common::is_service_owned_server_process() && is_root() && cover_executable().is_ok()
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

/// A copy of this process's LocalSystem token, without privileges and with the UIAccess flag.
fn cover_token() -> ResultType<OwnedHandle> {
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

        // The new handle has the access rights of the handle it is made from.
        if CreateRestrictedToken(
            raw(&copy),
            DISABLE_MAX_PRIVILEGE,
            0,
            null_mut(),
            0,
            null_mut(),
            0,
            null_mut(),
            &mut handle,
        ) == FALSE
        {
            bail!(
                "failed to remove the privileges of the privacy cover: {}",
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
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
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
