//! A computer without the service, a container for example.
//!
//! There, an account has started `rustdesk --server` itself. The program is the installed one, but no
//! service would answer it. The password, the port and the settings are those of this account.

use super::{
    connect, connect_for_uid, connect_unix_endpoint, ensure_user_owned_main_server_is_trusted,
};
use hbb_common::{
    bail,
    config::{Config, APP_NAME},
    timeout, tokio,
    users::{get_user_by_uid, os::unix::UserExt as _},
    ResultType,
};
use std::{io::ErrorKind, os::unix::process::CommandExt as _, path::Path, process::Command};

const ANSWER_LIMIT_MS: u64 = 1_000;

/// Whether the server of this account stands in for the service. If both run, the service decides.
pub(crate) async fn stands_in() -> bool {
    let Ok(server) = connect(ANSWER_LIMIT_MS, "").await else {
        return false;
    };
    // The one that the service has started has another command line.
    ensure_user_owned_main_server_is_trusted(&server).is_ok() && !service_runs().await
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn stands_in_now() -> bool {
    stands_in().await
}

async fn service_runs() -> bool {
    let service = Config::ipc_path(crate::POSTFIX_SERVICE);
    match timeout(ANSWER_LIMIT_MS, connect_unix_endpoint(&service)).await {
        Ok(Err(err)) => !matches!(err.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused),
        _ => true,
    }
}

/// Such a server listens only to its own account. So root, who has entered a container to set the
/// password, goes on as this account here. This returns if there is nothing to do.
pub(crate) fn continue_as_its_account() -> ResultType<()> {
    // Under systemd, a service that does not run is only stopped, and root means the service.
    if !crate::platform::is_root()
        || !crate::platform::is_installed()
        || Path::new("/run/systemd/system").exists()
    {
        return Ok(());
    }
    let account = match accounts_with_a_server()?[..] {
        [] => return Ok(()),
        [uid] => get_user_by_uid(uid),
        _ => bail!("Several accounts run a server here. Say which one: runuser -u NAME -- rustdesk ..."),
    };
    let Some(account) = account else {
        bail!("The account that runs the server has no name");
    };
    let name = account.name();
    eprintln!(
        "RustDesk runs here without its service, under the account {}.",
        name.to_string_lossy()
    );
    // The account gets neither the groups nor the environment of root.
    let kept = ["PATH", "TERM", "LANG"].map(|name| (name, std::env::var_os(name)));
    Err(Command::new(std::env::current_exe()?)
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(kept.into_iter().filter_map(|(name, value)| Some((name, value?))))
        .env("HOME", account.home_dir())
        .env("USER", name)
        .env("LOGNAME", name)
        .current_dir("/")
        .gid(account.primary_group_id())
        .uid(account.uid())
        .exec()
        .into())
}

/// Nobody, if the service runs, or a server of root.
#[tokio::main(flavor = "current_thread")]
async fn accounts_with_a_server() -> ResultType<Vec<u32>> {
    let mut accounts = Vec::new();
    if service_runs().await || stands_in().await {
        return Ok(accounts);
    }
    let folder = format!("{}-", *APP_NAME.read().unwrap());
    for entry in std::fs::read_dir("/tmp")?.flatten() {
        let name = entry.file_name();
        let uid = name.to_str().and_then(|name| name.strip_prefix(&folder)?.parse().ok());
        if let Some(uid) = uid {
            // The kernel says whose server answers.
            if connect_for_uid(ANSWER_LIMIT_MS, uid, "").await.is_ok() {
                accounts.push(uid);
            }
        }
    }
    Ok(accounts)
}
