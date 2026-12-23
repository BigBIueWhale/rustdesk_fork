//! The proxy that the user has chosen for the connections of the viewer. What it does is in `crate::proxy`.
//!
//! The choice has a file of its own, which every connection reads. So a window that is a process of its own follows a new
//! choice at once, and damage in the other settings cannot turn it into direct connections. Without the file they are direct.

use super::{read_config_file, store_path, Config, PASSWORD_ENC_VERSION};
use crate::{
    password_security::{decrypt_str_or_original, encrypt_str_or_original},
    proxy::{may_log_in_again, Proxy, ProxyError},
};
use anyhow::bail;
use serde_derive::{Deserialize, Serialize};
use std::{
    fs, io,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

/// For the user name and the password. RFC 1929 has one byte for the length of each.
const MAX_LENGTH: usize = 255;
/// Sealed together with the password. What looks as if it was sealed already is not sealed again.
const FIRST: &str = "=";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ProxySettings {
    /// `socks5://proxy.example:1080` or `http://proxy.example:3128`. Never empty in the file.
    pub address: String,
    #[serde(default)]
    pub user: String,
    /// Sealed, like the passwords of the computers.
    #[serde(default)]
    password: String,
}

fn file() -> PathBuf {
    Config::file_("_proxy")
}

/// The last choice that this process has read, or that there was none.
static LAST: Mutex<Option<Option<ProxySettings>>> = Mutex::new(None);
/// So long an unreadable file is tried again. A disk or a scanner for viruses can keep it for a moment.
const TRIES_AGAIN: Duration = Duration::from_secs(1);

impl ProxySettings {
    /// `None` for direct connections.
    pub fn saved() -> Result<Option<Self>, ProxyError> {
        let file = file();
        // The system names no folder for settings, so nobody can have saved one.
        if !file.is_absolute() {
            return Ok(None);
        }
        let settings = match read_config_file::<Self>(&file) {
            Ok(settings) if settings.as_ref().map_or(true, |settings| !settings.address.is_empty()) => settings,
            _ => {
                let is_there = fs::symlink_metadata(&file).is_ok();
                let folder = file.parent().filter(|_| !is_there);
                return Err(ProxyError::choice_unreadable(folder.unwrap_or(&file)));
            }
        };
        *LAST.lock().unwrap() = Some(settings.clone());
        Ok(settings)
    }

    /// The one that counts if the file cannot be read. Without a proxy it is only for the case that there is no file to be seen:
    /// if there is one, somebody has chosen a proxy meanwhile.
    fn last() -> Option<Option<Self>> {
        let last = LAST.lock().unwrap().clone()?;
        (last.is_some() || fs::symlink_metadata(file()).is_err()).then_some(last)
    }

    pub fn has_password(&self) -> bool {
        !self.password.is_empty()
    }

    fn opened(&self) -> Result<Proxy, ProxyError> {
        let password = if self.password.is_empty() {
            String::new()
        } else {
            let (password, is_opened, _) = decrypt_str_or_original(&self.password, PASSWORD_ENC_VERSION);
            let password = password.strip_prefix(FIRST).filter(|_| is_opened);
            password.ok_or_else(|| ProxyError::password_unreadable(&self.address))?.to_owned()
        };
        Proxy::new(&self.address, &self.user, &password).ok_or_else(|| ProxyError::unusable(&self.address))
    }
}

/// `None` for direct connections. If one is chosen that cannot be used, this is an error, so that nothing connects
/// directly instead.
pub async fn chosen_proxy() -> Result<Option<Proxy>, ProxyError> {
    let begun = Instant::now();
    let settings = loop {
        match ProxySettings::saved() {
            Ok(settings) => break settings,
            Err(_) if begun.elapsed() < TRIES_AGAIN => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(error) => match ProxySettings::last() {
                Some(last) => {
                    log::warn!("{error} The choice from before counts.");
                    break last;
                }
                None => return Err(error),
            },
        }
    };
    settings.map(|settings| settings.opened()).transpose()
}

/// Then nothing goes directly to another computer. One that cannot be used is still one.
pub fn is_behind_proxy() -> bool {
    match ProxySettings::saved() {
        Ok(settings) => settings.is_some(),
        Err(_) => ProxySettings::last().map_or(true, |last| last.is_some()),
    }
}

/// An empty address means direct connections, and forgets the rest. Without a `password`, the saved one stays, which is only
/// possible for the same proxy and user: another one must not get it.
pub fn choose_proxy(address: &str, user: &str, password: Option<&str>) -> crate::ResultType<()> {
    if address.is_empty() {
        match fs::remove_file(file()) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
        may_log_in_again();
        return Ok(());
    }
    let is_typed = password.is_some();
    let password = match password {
        Some("") => String::new(),
        Some(password) => {
            let sealed = encrypt_str_or_original(&format!("{FIRST}{password}"), FIRST.len() + MAX_LENGTH);
            if sealed.is_empty() {
                bail!("the password of the proxy cannot be sealed");
            }
            sealed
        }
        None => match ProxySettings::saved() {
            Ok(Some(saved)) if (saved.address.as_str(), saved.user.as_str()) == (address, user) => saved.password,
            Ok(Some(saved)) if saved.password.is_empty() => String::new(),
            Ok(None) => String::new(),
            _ => bail!("Enter the password again. Without one, press OK once more."),
        },
    };
    let settings = ProxySettings { address: address.to_owned(), user: user.to_owned(), password };
    if settings.opened().is_err() && (is_typed || settings.password.is_empty()) {
        bail!("the settings of the proxy are not valid");
    }
    settings.opened()?;
    store_path(file(), &settings)?;
    may_log_in_again();
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::config::option_tests::in_private_process;

    fn chosen() -> Result<Option<Proxy>, ProxyError> {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(chosen_proxy())
    }

    /// As in a process that has just begun.
    fn forget() {
        *LAST.lock().unwrap() = None;
    }

    #[test]
    fn only_a_proxy_that_can_be_used_is_saved_and_a_damaged_one_stays_one() {
        in_private_process("config::proxy_settings::tests::only_a_proxy_that_can_be_used_is_saved_and_a_damaged_one_stays_one", |_| {
            // What the system or its variables say is not a choice of the user.
            for name in ["http_proxy", "https_proxy", "all_proxy", "ALL_PROXY", "HTTPS_PROXY"] {
                std::env::set_var(name, "http://192.0.2.1:1");
            }
            assert!(chosen().unwrap().is_none());
            for (address, user, password) in [
                ("proxy.example:1080", "", ""), ("https://proxy.example:443", "", ""), ("socks5://proxy.example", "", ""),
                ("socks5://", "", ""), ("socks5://a b:1", "", ""), ("socks5://proxy.example:0", "", ""),
                ("http://me:secret@proxy.example:1", "", ""), ("http://proxy.example:1", "a:b", "x"),
                ("socks5://proxy.example:1", "", "without a user"), ("socks5://proxy.example:1", "new\nline", ""),
            ] {
                assert!(choose_proxy(address, user, Some(password)).is_err(), "{address} {user}");
            }
            assert!(chosen().unwrap().is_none() && !file().exists());

            const FIRST_ONE: &str = "socks5://[2001:db8::1]:1080";
            const OTHER: &str = "http://other.example:1080";
            choose_proxy(FIRST_ONE, "me", Some("Proxy-Password")).unwrap();
            assert!(chosen().unwrap() == Proxy::new(FIRST_ONE, "me", "Proxy-Password"));
            let text = fs::read_to_string(file()).unwrap();
            assert!(text.contains("2001:db8::1") && !text.contains("Proxy-Password"));

            // The password stays for the same proxy and user. For another one it is asked for, and nothing changes before.
            choose_proxy(FIRST_ONE, "me", None).unwrap();
            for (address, user) in [(OTHER, "me"), (FIRST_ONE, "you")] {
                let error = choose_proxy(address, user, None).unwrap_err();
                assert!(error.to_string().starts_with("Enter the password again."), "{error}");
            }
            assert!(chosen().unwrap() == Proxy::new(FIRST_ONE, "me", "Proxy-Password"));
            choose_proxy(OTHER, "me", Some("")).unwrap();
            assert!(!ProxySettings::saved().unwrap().unwrap().has_password());
            choose_proxy(FIRST_ONE, "me", None).unwrap();

            let looks_sealed = format!("{PASSWORD_ENC_VERSION}{}", "Abcd".repeat(20));
            choose_proxy(OTHER, "me", Some(&looks_sealed)).unwrap();
            assert!(chosen().unwrap() == Proxy::new(OTHER, "me", &looks_sealed));
            assert!(!ProxySettings::saved().unwrap().unwrap().password.contains(&looks_sealed));

            // The disk is in another computer, or somebody has damaged the file. Every connection sees it.
            let good = fs::read_to_string(file()).unwrap();
            let sealed = ProxySettings::saved().unwrap().unwrap().password;
            fs::write(file(), good.replace(&sealed, "00damaged")).unwrap();
            assert!(chosen().err().unwrap().to_string().contains("{http://other.example:1080}"));
            for damaged in ["", "address = ''", "user = 'me'", "address = 'socks5://pro", "\0\0\0"] {
                fs::write(file(), damaged).unwrap();
                forget();
                let error = chosen().err().unwrap();
                assert!(error.needs_user() && error.to_string().contains("_proxy.toml}"), "{error}");
                assert!(is_behind_proxy());
            }
            assert!(choose_proxy(OTHER, "me", None).is_err());
            choose_proxy(OTHER, "me", Some("new")).unwrap();
            assert!(chosen().unwrap() == Proxy::new(OTHER, "me", "new"));

            fs::write(file(), "damaged").unwrap();
            choose_proxy("", "", None).unwrap();
            assert!(chosen().unwrap().is_none() && !is_behind_proxy() && !file().exists());
            choose_proxy("", "", None).unwrap();
        });
    }

    /// Another window, which is a process of its own, changes the choice, and the other settings are damaged.
    #[test]
    fn every_connection_follows_the_file_and_nothing_else() {
        in_private_process("config::proxy_settings::tests::every_connection_follows_the_file_and_nothing_else", |_| {
            choose_proxy("socks5://new.example:1", "", Some("")).unwrap();
            let new = fs::read(file()).unwrap();
            choose_proxy("", "", None).unwrap();
            assert!(!is_behind_proxy());
            fs::write(file(), &new).unwrap();
            fs::write(Config::file_("_local"), "damaged").unwrap();
            assert!(chosen().unwrap() == Proxy::new("socks5://new.example:1", "", ""));
            fs::remove_file(file()).unwrap();
            assert!(chosen().unwrap().is_none());
        });
    }

    #[test]
    fn a_read_that_fails_neither_ends_a_search_nor_leads_around_the_proxy() {
        const NAME: &str = "config::proxy_settings::tests::a_read_that_fails_neither_ends_a_search_nor_leads_around_the_proxy";
        in_private_process(NAME, |_| {
            use std::os::unix::fs::PermissionsExt;
            let folder = file().parent().unwrap().to_owned();
            let set = |path: &std::path::Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            const GATE: &str = "socks5://gate.example:1";
            choose_proxy(GATE, "", Some("")).unwrap();
            assert!(chosen().unwrap() == Proxy::new(GATE, "", ""));

            // For a moment, and then for good. The choice from before counts.
            set(&file(), 0);
            let back = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                fs::set_permissions(file(), fs::Permissions::from_mode(0o600)).unwrap();
            });
            let begun = Instant::now();
            assert!(chosen().unwrap() == Proxy::new(GATE, "", ""));
            assert!(begun.elapsed() < TRIES_AGAIN);
            back.join().unwrap();
            for path in [&file(), &folder] {
                set(path, 0);
                assert!(chosen().unwrap() == Proxy::new(GATE, "", "") && is_behind_proxy());
                forget();
                let error = chosen().err().unwrap().to_string();
                assert!(error.starts_with(&format!("{{{}}} cannot be read.", path.display())), "{error}");
                set(path, if *path == folder { 0o700 } else { 0o600 });
                assert!(chosen().is_ok());
            }

            // Somebody who has never chosen one is not stopped, but one that somebody has chosen since then counts.
            choose_proxy("", "", None).unwrap();
            assert!(chosen().unwrap().is_none());
            set(&folder, 0);
            assert!(chosen().unwrap().is_none() && !is_behind_proxy());
            set(&folder, 0o700);
            fs::write(file(), "damaged").unwrap();
            assert!(chosen().is_err() && is_behind_proxy());
        });
    }
}
