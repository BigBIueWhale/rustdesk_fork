use crate::incoming_recording_status::{IncomingRecordingSetting, RecordingSettingChange, RecordingSettingOutcome};
use std::sync::atomic::{AtomicBool, Ordering};

static CHANGING: AtomicBool = AtomicBool::new(false);

struct ChangePermit;

impl ChangePermit {
    fn acquire() -> Option<Self> {
        CHANGING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}

impl Drop for ChangePermit {
    fn drop(&mut self) {
        CHANGING.store(false, Ordering::Release);
    }
}

pub(crate) fn get() -> IncomingRecordingSetting {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut setting = {
        super::start_main_status_sync();
        desktop::SHOWN.notify_one();
        *desktop::SETTING.lock().unwrap()
    };
    #[cfg(target_os = "android")]
    let mut setting = IncomingRecordingSetting {
        enabled: Some(hbb_common::config::Config::get_bool_option(
            hbb_common::config::keys::OPTION_ALLOW_AUTO_RECORD_INCOMING)), pending: false,
    };
    #[cfg(target_os = "ios")]
    let mut setting = IncomingRecordingSetting::default();
    setting.pending |= CHANGING.load(Ordering::Acquire);
    setting
}

pub(crate) fn set(enabled: bool) -> RecordingSettingChange {
    let Some(permit) = ChangePermit::acquire() else {
        return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Denied);
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    { desktop::submit(enabled, permit) }
    #[cfg(target_os = "android")]
    {
        use hbb_common::{config::{Config, keys::OPTION_ALLOW_AUTO_RECORD_INCOMING}, log};
        let _permit = permit;
        match Config::set_option(OPTION_ALLOW_AUTO_RECORD_INCOMING.to_owned(), if enabled { "Y" } else { "" }.to_owned()) {
            Ok(()) => RecordingSettingChange { outcome: RecordingSettingOutcome::Applied,
                enabled: Some(Config::get_bool_option(OPTION_ALLOW_AUTO_RECORD_INCOMING)) },
            Err(err) => {
                log::warn!("Incoming recording change failed: {err}");
                RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Failed)
            }
        }
    }
    #[cfg(target_os = "ios")]
    {
        let _ = (enabled, permit);
        RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Denied)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn user_setting(snapshot: crate::ipc::MainStatusSnapshot) -> hbb_common::ResultType<IncomingRecordingSetting> {
    use hbb_common::config;
    let options = snapshot.options.into_map()?;
    let key = config::keys::OPTION_ALLOW_AUTO_RECORD_INCOMING;
    // An authenticated owner's absent preference has the same empty-value
    // semantics as Config::get_option. Only a missing owner is unavailable.
    let value = options.get(key).map(String::as_str).unwrap_or("");
    Ok(IncomingRecordingSetting { enabled: Some(config::option2bool(key, value)), pending: false })
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) mod desktop {
    use super::*;
    use crate::ipc;
    use hbb_common::{log, tokio, ResultType};
    use std::{sync::{mpsc, Mutex, OnceLock}, time::Duration};

    pub(super) static SETTING: Mutex<IncomingRecordingSetting> = Mutex::new(IncomingRecordingSetting {
        enabled: None, pending: false,
    });
    /// A settings page asks for the value (`get`) again and again as long as it shows it.
    pub(super) static SHOWN: tokio::sync::Notify = tokio::sync::Notify::const_new();
    static COMMANDS: OnceLock<tokio::sync::mpsc::Sender<Command>> = OnceLock::new();

    pub(crate) struct Command {
        enabled: bool,
        reply: mpsc::SyncSender<RecordingSettingChange>,
        _permit: ChangePermit,
    }

    pub(crate) fn channel() -> tokio::sync::mpsc::Receiver<Command> {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        if COMMANDS.set(sender).is_err() {
            log::error!("Incoming recording command owner was initialized twice");
        }
        receiver
    }

    pub(super) fn submit(enabled: bool, permit: ChangePermit) -> RecordingSettingChange {
        super::super::start_main_status_sync();
        let Some(sender) = COMMANDS.get() else {
            return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Failed);
        };
        let (reply, receiver) = mpsc::sync_channel(1);
        if let Err(err) = sender.try_send(Command { enabled, reply, _permit: permit }) {
            log::warn!("Incoming recording command was not admitted: {err}");
            return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Failed);
        }
        // FRB executes this synchronous export on its worker pool. The existing
        // status runtime owns the admitted command even if this wait expires.
        receiver.recv_timeout(Duration::from_secs(155)).unwrap_or_else(|err| {
            log::warn!("Incoming recording command confirmation is unavailable: {err}");
            RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Uncertain)
        })
    }

    async fn belongs_to_service() -> bool {
        #[cfg(target_os = "linux")]
        if ipc::own_server::stands_in().await {
            return false;
        }
        crate::platform::is_installed()
    }

    async fn read() -> ResultType<IncomingRecordingSetting> {
        if belongs_to_service().await {
            #[cfg(target_os = "linux")]
            { return ipc::recording_policy::client_setting().await; }
            #[cfg(not(target_os = "linux"))]
            { return Ok(IncomingRecordingSetting::default()); }
        }
        super::user_setting(ipc::get_main_status_snapshot(1000).await?)
    }

    async fn change(enabled: bool) -> RecordingSettingChange {
        // Select ownership before testing whether the owner is available.
        if belongs_to_service().await {
            #[cfg(target_os = "linux")]
            { return ipc::recording_policy::client_change(enabled).await; }
            #[cfg(not(target_os = "linux"))]
            { return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Denied); }
        }
        ipc::set_user_incoming_recording(enabled).await
    }

    pub(crate) async fn run(receiver: tokio::sync::mpsc::Receiver<Command>) {
        run_with(receiver, read).await
    }

    /// Reads once at the start, and then again only while somebody looks. The service has to find out who asks.
    async fn run_with<R>(mut receiver: tokio::sync::mpsc::Receiver<Command>, read: impl Fn() -> R)
    where
        R: std::future::Future<Output = ResultType<IncomingRecordingSetting>>,
    {
        loop {
            // Reads and changes share one owner: an older poll can never publish
            // after a newer acknowledgement. No config I/O holds the cache lock.
            let setting = match read().await {
                Ok(setting) => setting,
                Err(err) => {
                    log::trace!("Incoming recording setting unavailable: {err}");
                    IncomingRecordingSetting::default()
                }
            };
            *SETTING.lock().unwrap() = setting;
            tokio::select! {
                command = receiver.recv() => {
                    let Some(command) = command else { return; };
                    let result = change(command.enabled).await;
                    *SETTING.lock().unwrap() = IncomingRecordingSetting { enabled: result.enabled, pending: false };
                    if let Err(err) = command.reply.try_send(result) {
                        log::debug!("Incoming recording confirmation could not reach its UI waiter: {err}");
                    }
                    drop(command);
                }
                _ = async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    SHOWN.notified().await;
                } => {}
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::Cell;

        #[tokio::test]
        async fn the_setting_is_read_only_while_a_page_shows_it() {
            let reads = Cell::new(0);
            let read = || {
                reads.set(reads.get() + 1);
                async { Ok(IncomingRecordingSetting::default()) }
            };
            let (_commands, receiver) = tokio::sync::mpsc::channel(1);
            let page = async {
                let wait = |milliseconds| tokio::time::sleep(Duration::from_millis(milliseconds));
                wait(2500).await;
                assert_eq!(reads.get(), 1, "the one at the start");
                SHOWN.notify_one();
                wait(200).await;
                assert_eq!(reads.get(), 2, "at once");
                for _ in 0..3 {
                    SHOWN.notify_one();
                    wait(500).await;
                }
                assert_eq!(reads.get(), 3, "once a second");
                wait(1500).await;
                let last = reads.get();
                wait(2500).await;
                assert_eq!(reads.get(), last);
            };
            tokio::select! {
                () = run_with(receiver, read) => unreachable!(),
                () = page => {}
            }
        }
    }
}
