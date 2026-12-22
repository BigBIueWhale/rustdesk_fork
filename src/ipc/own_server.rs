//! A computer without the service, a container for example.
//!
//! There, an account has started `rustdesk --server` itself. The program is the installed one, but no
//! service would answer it. The password, the port and the settings are those of this account.

use super::{
    connect, connect_for_uid, connect_unix_endpoint, ensure_user_owned_main_server_is_trusted,
    SensitivePassword,
};
use hbb_common::{
    bail,
    config::{Config, APP_NAME},
    timeout, tokio,
    users::{get_user_by_uid, os::unix::UserExt as _, User},
    ResultType,
};
use std::{
    fs::DirEntry,
    io::{ErrorKind, Write as _},
    os::{
        fd::OwnedFd,
        unix::{fs::MetadataExt as _, net::UnixStream, process::CommandExt as _},
    },
    path::Path,
    process::{Command, Output, Stdio},
};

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

/// The account whose server root means, if no service runs here. Such a server listens only to its own
/// account.
pub(crate) struct Account(User);

impl Account {
    pub(crate) fn that_root_means() -> ResultType<Option<Self>> {
        if !crate::platform::is_root()
            || !crate::platform::is_installed()
            || has_had_a_service(Path::new("/run"))
        {
            return Ok(None);
        }
        let mut accounts = accounts_with_a_server()?;
        let Some(account) = accounts.pop() else {
            return Ok(None);
        };
        if !accounts.is_empty() {
            bail!("Several accounts run a server here. Say which one: runuser -u NAME -- rustdesk ...");
        }
        let name = account.name().to_string_lossy();
        eprintln!("RustDesk runs here without its service, under the account {name}.");
        Ok(Some(Self(account)))
    }

    /// Runs this program as the account, shows what it says and returns its exit status.
    pub(crate) fn run(&self, args: &[String], password: Option<&SensitivePassword>) -> ResultType<i32> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(args);
        let input = password.map_or(vec![], |password| vec![password.as_bytes(), b"\n"]);
        let output = run_apart(command, &self.0, &input)?;
        print!("{}", plain(&output.stdout));
        eprint!("{}", plain(&output.stderr));
        Ok(output.status.code().unwrap_or(1))
    }
}

/// Whether a service has run since the start of the computer. If it is not there now, it was stopped or
/// has crashed, and root means it. Its new password must not go to an account that also has a server.
fn has_had_a_service(run: &Path) -> bool {
    run.join("systemd/system").exists() || run.join("rustdesk/service-supervisor.lock").exists()
}

/// Other programs of the account can look into this process and write for it. So it gets nothing of root
/// but this input: neither the terminal, into which it could type, nor the environment.
fn run_apart(mut command: Command, account: &User, input: &[&[u8]]) -> ResultType<Output> {
    // All of the input fits in here before anybody reads it, and nobody has to wait for the other.
    let (mut writer, reader) = UnixStream::pair()?;
    for part in input {
        writer.write_all(part)?;
    }
    drop(writer);
    let kept = ["PATH", "LANG"].map(|name| (name, std::env::var_os(name)));
    command
        .env_clear()
        .envs(kept.into_iter().filter_map(|(name, value)| Some((name, value?))))
        .env("HOME", account.home_dir())
        .env("USER", account.name())
        .env("LOGNAME", account.name())
        .current_dir("/")
        // This also takes the groups of root away.
        .gid(account.primary_group_id())
        .uid(account.uid())
        .stdin(OwnedFd::from(reader))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::linux::separate_from_terminal(&mut command)?;
    Ok(command.spawn()?.wait_with_output()?)
}

/// Without what a terminal would take for a command.
fn plain(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    said.chars().filter(|char| *char == '\n' || !char.is_control()).collect()
}

/// Nobody, if the service runs, or a server of root.
#[tokio::main(flavor = "current_thread")]
async fn accounts_with_a_server() -> ResultType<Vec<User>> {
    if service_runs().await || stands_in().await {
        return Ok(Vec::new());
    }
    let mut accounts = accounts_with_a_folder(Path::new("/tmp"))?;
    let mut answers = Vec::new();
    for account in &accounts {
        // The kernel says whose server answers.
        answers.push(connect_for_uid(ANSWER_LIMIT_MS, account.uid(), "").await.is_ok());
    }
    let mut answers = answers.into_iter();
    accounts.retain(|_| answers.next() == Some(true));
    Ok(accounts)
}

/// Each account can have one such folder for the sockets of its server, and make none for another one.
fn accounts_with_a_folder(place: &Path) -> std::io::Result<Vec<User>> {
    let app = APP_NAME.read().unwrap().clone();
    let account_of = |entry: DirEntry| {
        let found = entry.metadata().ok().filter(|found| found.is_dir())?;
        let is_its_own = entry.file_name().to_str()? == format!("{app}-{}", found.uid());
        is_its_own.then(|| get_user_by_uid(found.uid())).flatten()
    };
    Ok(std::fs::read_dir(place)?.flatten().filter_map(account_of).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::{libc, users::get_current_uid};
    use std::{fs, path::PathBuf};

    fn empty_folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("own-server-{name}-{}", std::process::id()));
        fs::remove_dir_all(&path).ok();
        fs::create_dir(&path).unwrap();
        path
    }

    fn this_account() -> User {
        get_user_by_uid(get_current_uid()).unwrap()
    }

    #[test]
    fn root_means_a_service_that_has_run_since_the_start() {
        for (made, expected) in [
            ("", false),
            // The folder alone says nothing.
            ("rustdesk", false),
            ("rustdesk/service-supervisor.lock", true),
            ("systemd/system", true),
        ] {
            let run = empty_folder("run");
            fs::create_dir_all(run.join(made)).unwrap();
            assert_eq!(has_had_a_service(&run), expected, "{made:?}");
            fs::remove_dir_all(run).unwrap();
        }
    }

    #[test]
    fn a_folder_counts_only_for_the_account_that_owns_it() {
        let place = empty_folder("tmp");
        let own = get_current_uid();
        let found = || {
            let accounts = accounts_with_a_folder(&place).unwrap();
            accounts.iter().map(User::uid).collect::<Vec<_>>()
        };
        let folder = |uid: &str| place.join(format!("RustDesk-{uid}"));
        for planted in ["0".to_owned(), (own + 1).to_string(), format!("0{own}"), format!("+{own}")] {
            fs::create_dir(folder(&planted)).unwrap();
        }
        fs::write(folder(&own.to_string()), "").unwrap();
        assert!(found().is_empty());
        fs::remove_file(folder(&own.to_string())).unwrap();
        std::os::unix::fs::symlink(&place, folder(&own.to_string())).unwrap();
        assert!(found().is_empty());
        fs::remove_file(folder(&own.to_string())).unwrap();
        fs::create_dir(folder(&own.to_string())).unwrap();
        assert_eq!(found(), [own]);
        fs::remove_dir_all(place).unwrap();
    }

    /// Only root can start it as another account, so here it is the same one.
    #[test]
    fn the_program_of_the_account_gets_nothing_of_root_but_the_input() {
        // Something that is open here and would go along.
        let open = fs::File::open("/dev/null").unwrap();
        let leaked = unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&open), libc::F_DUPFD, 3) };
        assert!(leaked > 2);
        std::env::set_var("SECRET_OF_ROOT", "1");
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "cat; ls /proc/$$/fd; read -r _ _ _ _ _ session tty _ </proc/$$/stat; \
             [ $session = $$ ] && echo own session, terminal $tty; pwd; env | cut -d= -f1 | sort; \
             printf '\\033[31mred\\a\\n' >&2; exit 7",
        ]);
        let output = run_apart(command, &this_account(), &[b"password", b"\n"]);
        std::env::remove_var("SECRET_OF_ROOT");
        unsafe { libc::close(leaked) };
        let output = output.unwrap();
        let said = plain(&output.stdout);
        let names = said.strip_prefix("password\n0\n1\n2\nown session, terminal 0\n/\n");
        for name in names.unwrap_or_else(|| panic!("{said}")).lines() {
            // The shell adds the last ones itself.
            let expected = ["HOME", "LANG", "LOGNAME", "PATH", "USER", "PWD", "OLDPWD", "SHLVL", "_"];
            assert!(expected.contains(&name), "{name}");
        }
        assert_eq!(plain(&output.stderr), "[31mred\n");
        assert_eq!(output.status.code(), Some(7));
    }
}
