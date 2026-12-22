//! How the server child changes from root to the user of the desktop.
//!
//! Root starts the child as root, and the new program gives root up as its first step. If the
//! child had the user's rights before its program is loaded, a program of that user could stop it
//! there, and the service would wait for it for good.
//!
//! Until then, the child must not touch anything of the user. So the service passes what belongs
//! to the user under other names, and no library finds it while it is loaded.

use super::ServiceChildCredentials;
use hbb_common::{anyhow::anyhow, bail, libc, ResultType};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};

const PARENT: &str = "RUSTDESK_SERVICE_PID";
const ACCOUNT: &str = "RUSTDESK_SERVICE_ACCOUNT";
const OF_THE_USER: &str = "RUSTDESK_SERVICE_USER_";
/// The child stays root, for a login screen that belongs to root.
const ROOT: &str = "root";

fn encode(credentials: Option<&ServiceChildCredentials>) -> String {
    let Some(credentials) = credentials else {
        return ROOT.to_owned();
    };
    let groups: Vec<_> = credentials
        .supplementary_groups
        .iter()
        .map(|group| group.to_string())
        .collect();
    format!("{} {} {}", credentials.uid, credentials.gid, groups.join(","))
}

type Account = (libc::uid_t, libc::gid_t, Vec<libc::gid_t>);

fn decode(text: &str) -> Option<Option<Account>> {
    if text == ROOT {
        return Some(None);
    }
    let mut parts = text.split(' ');
    let uid = parts.next()?.parse().ok().filter(|uid| *uid != 0)?;
    let gid = parts.next()?.parse().ok()?;
    let groups = match parts.next()? {
        "" => Vec::new(),
        groups => groups.split(',').map(|group| group.parse().ok()).collect::<Option<_>>()?,
    };
    parts.next().is_none().then_some(Some((uid, gid, groups)))
}

/// Tell the child who starts it, and which account it gets.
pub(super) fn pass(
    command: &mut Command,
    service: libc::pid_t,
    credentials: Option<&ServiceChildCredentials>,
    of_the_user: &[(&str, OsString)],
) {
    command
        .env(PARENT, service.to_string())
        .env(ACCOUNT, encode(credentials));
    for (name, value) in of_the_user {
        if !value.is_empty() {
            command.env(format!("{OF_THE_USER}{name}"), value);
        }
    }
}

/// The program of the service, for a start as root. Nobody but root can change it, or put a library
/// beside it. After an update, this is the new one.
pub(super) fn program() -> ResultType<PathBuf> {
    let running = std::fs::read_link("/proc/self/exe")?;
    let path = running
        .to_str()
        .map(|path| path.strip_suffix(" (deleted)").unwrap_or(path))
        .ok_or_else(|| anyhow!("The path of the service is not text"))?;
    hbb_common::platform::trusted_executable::resolve(Path::new(path)).ok_or_else(|| {
        anyhow!("{path} or a folder above it does not belong to root alone, so it is not started as root")
    })
}

fn give_up_root((uid, gid, groups): Account) -> ResultType<()> {
    // These functions of libc change every thread, the system calls only one.
    let changed = unsafe {
        libc::setgroups(groups.len(), groups.as_ptr()) == 0
            && libc::setresgid(gid, gid, gid) == 0
            && libc::setresuid(uid, uid, uid) == 0
    };
    if !changed {
        return Err(io::Error::last_os_error().into());
    }
    let (mut uids, mut gids) = ([0; 3], [0; 3]);
    let known = unsafe {
        libc::getresuid(&mut uids[0], &mut uids[1], &mut uids[2]) == 0
            && libc::getresgid(&mut gids[0], &mut gids[1], &mut gids[2]) == 0
    };
    if !known || uids != [uid; 3] || gids != [gid; 3] {
        bail!("The server child still has other rights than those of its user");
    }
    Ok(())
}

/// In the child, before anything else: change to the account, and return the PID of the service.
pub(super) fn enter() -> ResultType<libc::pid_t> {
    if unsafe { libc::getuid() != 0 || libc::geteuid() != 0 } {
        bail!("Only the service starts a server child");
    }
    let passed = |name| std::env::var(name).map_err(|_| anyhow!("The service passed no {name}"));
    let service = passed(PARENT)?.parse()?;
    let account = decode(&passed(ACCOUNT)?).ok_or_else(|| anyhow!("{ACCOUNT} is malformed"))?;
    if let Some(account) = account {
        give_up_root(account)?;
    }
    Ok(service)
}

/// In the child, after `enter`: give the names back. No program that the child starts, a terminal
/// for example, sees the others.
pub(super) fn take_over_environment() {
    for (name, value) in std::env::vars_os() {
        let Some(text) = name.to_str() else {
            continue;
        };
        if let Some(own) = text.strip_prefix(OF_THE_USER) {
            std::env::set_var(own, value);
        } else if text != PARENT && text != ACCOUNT {
            continue;
        }
        std::env::remove_var(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credentials(supplementary_groups: Vec<libc::gid_t>) -> ServiceChildCredentials {
        ServiceChildCredentials {
            uid: 1000,
            gid: 100,
            supplementary_groups,
            username: "alice".to_owned(),
            home: "/home/alice".into(),
        }
    }

    #[test]
    fn an_account_arrives_as_it_was_passed_and_never_as_root_by_mistake() {
        for groups in [vec![], vec![100], vec![100, 27, 44]] {
            let text = encode(Some(&credentials(groups.clone())));
            assert_eq!(decode(&text), Some(Some((1000, 100, groups))));
        }
        assert_eq!(decode(&encode(None)), Some(None));
        for bad in ["", "0 0 ", "0 100 27", "1000", "1000 100", "1000 100 27 ", "1000 100 x", "-1 1 ", " 1 "] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn what_belongs_to_the_user_has_another_name_until_the_child_is_the_user() {
        let mut command = Command::new("/bin/true");
        command.env_clear();
        let values = [("HOME", "/home/alice".into()), ("DISPLAY", ":0".into()), ("XAUTHORITY", "".into())];
        pass(&mut command, 7, Some(&credentials(vec![27])), &values);
        let mut names: Vec<_> = command.get_envs().map(|(name, _)| name.to_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, [ACCOUNT, PARENT, "RUSTDESK_SERVICE_USER_DISPLAY", "RUSTDESK_SERVICE_USER_HOME"]);
    }

    #[test]
    fn only_root_starts_a_server_child() {
        if unsafe { libc::geteuid() } != 0 {
            assert!(enter().is_err());
        }
    }

    #[test]
    fn a_program_that_others_can_change_is_not_started_as_root() {
        // This test program lies in a folder of the account that built it.
        if unsafe { libc::geteuid() } != 0 {
            assert!(program().is_err());
        }
    }
}
