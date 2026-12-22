//! The settings of an installed Windows.
//!
//! Only the service writes their file. Its server passes on what the user at the desktop has changed. Whether incoming sessions
//! are recorded is for an administrator to decide, and he tells the service himself.

use super::{
    set_option_here, CheckIfRestart, Connection, IpcMutationResult, MainStatusOption,
    MainStatusOptionKey, ServiceIpcRequest, ServiceIpcResponse, SERVICE_IPC_REQUEST_TIMEOUT_MS,
};
use crate::incoming_recording_status::{RecordingSettingChange, RecordingSettingOutcome};
use hbb_common::{bail, config, config::Config, log, tokio, ResultType};
use std::sync::atomic::{AtomicU32, Ordering};

/// Changes with every setting that the service stores. The page of the server shows it.
static STORED: AtomicU32 = AtomicU32::new(0);

pub(crate) fn stored() -> u32 {
    STORED.load(Ordering::Acquire)
}

fn may_change(stream: &Connection, key: MainStatusOptionKey) -> ResultType<bool> {
    match key {
        MainStatusOptionKey::AllowAutoRecordIncoming => {
            super::ipc_auth::windows_ipc_client_is_administrator(stream)
        }
        // Whoever gets this far could tell the server as well.
        _ => Ok(true),
    }
}

/// In the service.
pub(crate) async fn answer(stream: &Connection, option: MainStatusOption) -> ServiceIpcResponse {
    let (result, effective) = match may_change(stream, option.key) {
        Ok(true) => set_option_here(option).await,
        Ok(false) => (IpcMutationResult::Rejected, None),
        Err(err) => {
            log::warn!("Rejected a change of a setting: {err}");
            (IpcMutationResult::Rejected, None)
        }
    };
    if result == IpcMutationResult::Applied {
        STORED.fetch_add(1, Ordering::AcqRel);
    }
    ServiceIpcResponse::OptionSet { result, effective }
}

pub(super) async fn ask_service(
    option: MainStatusOption,
) -> ResultType<(IpcMutationResult, Option<MainStatusOption>)> {
    let request = ServiceIpcRequest::SetOption(option);
    match super::public_port::ask(request, SERVICE_IPC_REQUEST_TIMEOUT_MS).await? {
        ServiceIpcResponse::OptionSet { result, effective } => Ok((result, effective)),
        other => bail!("The service gave another answer: {other:?}"),
    }
}

/// In the server of the service.
pub(super) async fn pass_on(
    option: MainStatusOption,
) -> (IpcMutationResult, Option<MainStatusOption>) {
    let answer = ask_service(option).await.unwrap_or_else(|err| {
        log::error!("The service does not store a setting: {err}");
        (IpcMutationResult::InternalFailure, None)
    });
    if answer.0 == IpcMutationResult::Applied {
        if let Err(err) = tokio::task::spawn_blocking(read_again).await {
            log::error!("The settings were not read again: {err}");
        }
    }
    answer
}

/// In the server of the service, after a change.
pub(crate) fn read_again() {
    let _restart = CheckIfRestart::new();
    if let Err(err) = Config::reload_options() {
        log::error!("The settings were not read again: {err}");
    }
}

/// In a program with the rights of an administrator.
pub(super) async fn set_incoming_recording(enabled: bool) -> RecordingSettingChange {
    let key = config::keys::OPTION_ALLOW_AUTO_RECORD_INCOMING;
    let value = if enabled { "Y" } else { "" }.to_owned();
    let answer = match MainStatusOption::from_pair(key, value) {
        Ok(option) => ask_service(option).await,
        Err(err) => Err(err),
    };
    let outcome = match answer {
        Ok((IpcMutationResult::Applied, Some(effective))) => {
            return RecordingSettingChange {
                outcome: RecordingSettingOutcome::Applied,
                enabled: Some(config::option2bool(key, &effective.value)),
            };
        }
        Ok((IpcMutationResult::Rejected, _)) => RecordingSettingOutcome::Denied,
        other => {
            log::warn!("The change of the recording is not confirmed: {other:?}");
            RecordingSettingOutcome::Uncertain
        }
    };
    RecordingSettingChange::without_confirmation(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_setting_reaches_the_service() {
        let option = MainStatusOption::from_pair("audio-input", "Microphone".to_owned()).unwrap();
        let request = ServiceIpcRequest::SetOption(option);
        let frame = r#"{"t":"SetOption","key":"AudioInput","value":"Microphone"}"#;
        assert_eq!(serde_json::to_string(&request).unwrap(), frame);
        assert_eq!(serde_json::from_str::<ServiceIpcRequest>(frame).unwrap(), request);
        for frame in [
            r#"{"t":"SetOption","key":"PermanentPassword","value":"x"}"#,
            r#"{"t":"SetOption","key":"AudioInput"}"#,
            r#"{"t":"SetOption","key":"AudioInput","value":"x","force":true}"#,
        ] {
            assert!(serde_json::from_str::<ServiceIpcRequest>(frame).is_err(), "{frame}");
        }
    }
}
