//! The passwords of hardened.6 and older on Linux, after an update.
//!
//! In these versions, each account had a password of its own, in its own settings. It opened only
//! the desktop of this account, and all programs of the account could read it. The password of the
//! service opens the whole computer. So the update keeps the former ones apart, in a file that the
//! preinst script of the package writes, and each goes on opening what it has opened before. All of
//! them end when an administrator sets a password.

use super::{permanent_password::decrypt_permanent_password_prs_storage, read_config_record, Config};
use std::{collections::HashMap, fs, io, path::PathBuf, sync::RwLock};

/// Beside the numbers of the accounts, for the login screen.
const LOGIN_SCREEN: &str = "login";

lazy_static::lazy_static! {
    static ref PASSWORDS: RwLock<HashMap<String, String>> = RwLock::new(read());
}

fn file() -> PathBuf {
    Config::file_("_former_passwords")
}

fn read() -> HashMap<String, String> {
    let file = file();
    let passwords = match read_config_record(&file) {
        Ok(record) => std::str::from_utf8(&record.bytes)
            .map_err(|err| err.to_string())
            .and_then(|text| toml::from_str(text).map_err(|err| err.to_string())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return HashMap::new(),
        Err(err) => Err(err.to_string()),
    };
    match passwords {
        Ok(passwords) => {
            log::warn!(
                "The passwords of the older version go on, each only for the desktop of its account. \
                 Set a new one to open the whole computer: sudo rustdesk --password"
            );
            passwords
        }
        Err(err) => {
            log::error!("The passwords of the older version in '{}' are of no use: {err}", file.display());
            HashMap::new()
        }
    }
}

/// Ends all of them, for good.
pub(super) fn forget() -> io::Result<()> {
    let mut passwords = PASSWORDS.write().unwrap();
    let file = file();
    match fs::remove_file(&file) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
        // Not even a power cut brings them back.
        Ok(()) => file.parent().map_or(Ok(()), |folder| fs::File::open(folder)?.sync_all())?,
    }
    passwords.clear();
    Ok(())
}

impl Config {
    /// Whether they count, and the password of the service does not.
    pub fn has_former_passwords() -> bool {
        !PASSWORDS.read().unwrap().is_empty()
    }

    /// The one for the session of this account, or an empty text without one. `None` if they do not
    /// count.
    pub fn former_password(account: u32, is_login_screen: impl FnOnce() -> bool) -> Option<String> {
        let (own, login_screen) = {
            let passwords = PASSWORDS.read().unwrap();
            if passwords.is_empty() {
                return None;
            }
            let of = |whose: &str| passwords.get(whose).cloned();
            (of(&account.to_string()), of(LOGIN_SCREEN))
        };
        own.or_else(|| login_screen.filter(|_| is_login_screen()))
            .and_then(|sealed| decrypt_permanent_password_prs_storage(&sealed))
            .or_else(|| Some(String::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::{super::*, *};
    use crate::config::{
        last_password::tests::{prs, with_empty_settings},
        permanent_password::encrypt_permanent_password_prs_storage,
    };

    #[test]
    fn a_former_password_opens_only_its_own_desktop_until_another_one_is_set() {
        with_empty_settings(|_| {
            let sealed = |password| {
                encrypt_permanent_password_prs_storage(&prs(password).unwrap()).unwrap()
            };
            let of = |account, is_login_screen: bool| {
                Config::former_password(account, move || is_login_screen)
            };
            let text = format!(
                "1000 = '{}'\n1001 = '{}'\nlogin = '{}'\n1003 = 'damaged'\n",
                sealed("anna's"),
                sealed("ben's"),
                sealed("anna's"),
            );
            store_config_bytes_transaction(&file(), text.as_bytes(), ConfigStoreFault::None).unwrap();
            *PASSWORDS.write().unwrap() = read();

            assert!(Config::has_former_passwords());
            assert_eq!(of(1000, false), prs("anna's"));
            assert_eq!(of(1001, false), prs("ben's"));
            assert_eq!(of(117, true), prs("anna's"));
            for nobody in [0, 100, 1002, 1003] {
                assert_eq!(of(nobody, false).as_deref(), Some(""));
            }

            assert!(Config::set_permanent_password_persisted("new password").unwrap());
            assert!(!Config::has_former_passwords());
            assert_eq!(of(1000, false), None);
            // And after the next start.
            assert!(!file().exists());
        });
    }
}
