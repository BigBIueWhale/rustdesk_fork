//! Only administrators change the password of the service. A program without their rights hands the new one to a
//! process that Windows starts with them, after it has asked the person at the screen.
//!
//! Others can read a command line, so the password goes through a pipe, and only to the process that was started.

use super::{
    ipc_listener::create_instance, is_elevated, wide_string, windows_error_is, ResultType,
    WindowsSensitiveHandle,
};
use crate::{
    ipc::{self, SensitivePassword},
    password_mutation::PasswordMutationOutcome,
};
use hbb_common::{
    anyhow::anyhow,
    bail, log, sleep,
    tokio::{self, io::AsyncWriteExt},
    uuid::Uuid,
};
use std::{
    io::Read,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::{
            Pipes::GetNamedPipeClientProcessId,
            Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject},
        },
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::{GetForegroundWindow, SW_HIDE},
        },
    },
};

/// `rustdesk --password-from NAME` is that process.
pub(crate) const ARGUMENT: &str = "--password-from";

const EXIT_CODES: [(i32, PasswordMutationOutcome); 4] = [
    (0, PasswordMutationOutcome::Applied),
    (1, PasswordMutationOutcome::Failed),
    (3, PasswordMutationOutcome::Denied),
    (4, PasswordMutationOutcome::Uncertain),
];

fn pipe_path(name: Uuid) -> String {
    format!(r"\\.\pipe\{}\password-{}", crate::get_app_name(), name.simple())
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn change(password: &SensitivePassword) -> ResultType<PasswordMutationOutcome> {
    let name = Uuid::new_v4();
    let only_us_and_administrators = format!("D:P(A;;GA;;;{})(A;;GA;;;BA)", ipc::windows_user_sid()?);
    let mut pipe = create_instance(&pipe_path(name), &only_us_and_administrators, true, false)?;
    let Some(process) = start_as_administrator(&format!("{ARGUMENT} {name}"))? else {
        return Ok(PasswordMutationOutcome::Denied);
    };
    tokio::select! {
        connected = pipe.connect() => connected?,
        code = exit_code(&process) => bail!("The process for the password ended with {}", code?),
    }
    let mut client = 0;
    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut client)? };
    if client == 0 || client != unsafe { GetProcessId(process.0) } {
        bail!("Another process has asked for the password");
    }
    let bytes = password.as_bytes();
    pipe.write_u32_le(bytes.len() as u32).await?;
    pipe.write_all(bytes).await?;
    let code = exit_code(&process).await?;
    let known = EXIT_CODES.iter().find(|(known, _)| *known as u32 == code);
    known.map(|(_, outcome)| *outcome).ok_or_else(|| anyhow!("The process for the password ended with {code}"))
}

/// Returns nothing if the person says no.
fn start_as_administrator(arguments: &str) -> ResultType<Option<WindowsSensitiveHandle>> {
    let (verb, arguments) = (wide_string("runas"), wide_string(arguments));
    let program = wide_string(&std::env::current_exe()?.to_string_lossy());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        // Otherwise Windows may ask in the taskbar only.
        hwnd: unsafe { GetForegroundWindow() },
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) if info.hProcess.is_invalid() => bail!("Windows does not name the process that it started"),
        Ok(()) => Ok(Some(WindowsSensitiveHandle(info.hProcess))),
        Err(err) if windows_error_is(&err, ERROR_CANCELLED) => Ok(None),
        Err(err) => bail!("Windows does not start RustDesk as administrator: {err}"),
    }
}

async fn exit_code(process: &WindowsSensitiveHandle) -> ResultType<u32> {
    loop {
        match unsafe { WaitForSingleObject(process.0, 0) } {
            WAIT_TIMEOUT => sleep(0.05).await,
            WAIT_OBJECT_0 => {
                let mut code = 0;
                unsafe { GetExitCodeProcess(process.0, &mut code)? };
                return Ok(code);
            }
            _ => return Err(std::io::Error::last_os_error().into()),
        }
    }
}

/// The process that Windows has started. Returns its exit code. It does not check who gives it the password: a
/// program that can start it can also control our window.
pub(crate) fn run(name: &str) -> i32 {
    let outcome = take(name).and_then(ipc::set_permanent_password_sensitive).unwrap_or_else(|err| {
        log::error!("Failed to set the password as administrator: {err}");
        PasswordMutationOutcome::Failed
    });
    EXIT_CODES.iter().find(|(_, known)| *known == outcome).map_or(1, |(code, _)| *code)
}

fn take(name: &str) -> ResultType<SensitivePassword> {
    if !is_elevated(None)? {
        bail!("this process has no administrator rights");
    }
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        // The other side has fewer rights, and must not borrow ours.
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(pipe_path(Uuid::parse_str(name)?))?;
    let mut length = [0; 4];
    pipe.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > ipc::UNATTENDED_PASSWORD_MAX_BYTES {
        bail!("the password is too long");
    }
    let mut bytes = vec![0; length];
    pipe.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map(SensitivePassword::new).map_err(|err| {
        ipc::zeroize_sensitive_bytes(&mut err.into_bytes());
        anyhow!("the password is no text")
    })
}
