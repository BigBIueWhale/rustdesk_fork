//! The proxy that the user has chosen for the connections of the viewer. What it does is in `crate::proxy`.

use super::{read_config_view, Config, LocalConfig, LOCAL_CONFIG, PASSWORD_ENC_VERSION};
use crate::{
    password_security::{decrypt_str_or_original, encrypt_str_or_original},
    proxy::{may_log_in_again, Proxy, ProxyError},
};
use anyhow::bail;
use serde_derive::{Deserialize, Serialize};

/// For the user name and the password. RFC 1929 has one byte for the length of each.
const MAX_LENGTH: usize = 255;
/// Sealed together with the password. What looks as if it was sealed already is not sealed again.
const FIRST: &str = "=";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ProxySettings {
    /// `socks5://proxy.example:1080` or `http://proxy.example:3128`. Empty stands for direct connections.
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub user: String,
    /// Sealed, like the passwords of the computers.
    #[serde(default)]
    password: String,
}

impl ProxySettings {
    pub(super) fn is_direct(&self) -> bool {
        self.address.is_empty()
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
pub fn chosen_proxy() -> Result<Option<Proxy>, ProxyError> {
    let settings = LOCAL_CONFIG.read().unwrap().proxy.clone();
    if settings.is_direct() {
        return Ok(None);
    }
    settings.opened().map(Some)
}

/// Then nothing goes directly to another computer. One that cannot be used is still one.
pub fn is_behind_proxy() -> bool {
    !LOCAL_CONFIG.read().unwrap().proxy.is_direct()
}

impl LocalConfig {
    pub fn get_proxy() -> ProxySettings {
        LOCAL_CONFIG.read().unwrap().proxy.clone()
    }

    /// An empty address means direct connections, and forgets the rest. Without a `password`, the saved one stays, as long as
    /// it is for the same proxy and user: another one must not get it.
    pub fn set_proxy(address: &str, user: &str, password: Option<&str>) -> crate::ResultType<()> {
        let mut settings = ProxySettings::default();
        if !address.is_empty() {
            let saved = Self::get_proxy();
            settings.address = address.to_owned();
            settings.user = user.to_owned();
            settings.password = match password {
                Some("") => String::new(),
                Some(password) => encrypt_str_or_original(&format!("{FIRST}{password}"), FIRST.len() + MAX_LENGTH),
                None if (&saved.address, &saved.user) == (&settings.address, &settings.user) => saved.password,
                None => String::new(),
            };
            if password.map_or(false, |password| !password.is_empty()) && settings.password.is_empty() {
                bail!("the password of the proxy cannot be sealed");
            }
            if settings.opened().is_err() && password.is_some() {
                bail!("the settings of the proxy are not valid");
            }
            settings.opened()?;
        }
        Self::update(|candidate| candidate.proxy = settings.clone())?;
        may_log_in_again();
        Ok(())
    }

    /// The user himself connects or tries again. After a login that was refused, nothing else asks the proxy.
    pub fn may_ask_proxy_again() {
        // A window that runs on its own does not learn of new settings otherwise. If there is no proxy in them, this one
        // still does not connect directly.
        match read_config_view::<Self>(&Config::file_("_local")) {
            Ok(saved) if !saved.proxy.is_direct() => LOCAL_CONFIG.write().unwrap().proxy = saved.proxy,
            _ => {}
        }
        may_log_in_again();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::config::option_tests::in_private_process;
    use std::fs;

    #[test]
    fn only_a_proxy_that_can_be_used_is_saved_and_a_damaged_one_stays_one() {
        in_private_process("config::proxy_settings::tests::only_a_proxy_that_can_be_used_is_saved_and_a_damaged_one_stays_one", |_| {
            // What the system or its variables say is not a choice of the user.
            for name in ["http_proxy", "https_proxy", "all_proxy", "ALL_PROXY", "HTTPS_PROXY"] {
                std::env::set_var(name, "http://192.0.2.1:1");
            }
            assert!(chosen_proxy().unwrap().is_none());
            for (address, user, password) in [
                ("proxy.example:1080", "", ""), ("https://proxy.example:443", "", ""), ("socks5://proxy.example", "", ""),
                ("socks5://", "", ""), ("socks5://a b:1", "", ""), ("socks5://proxy.example:0", "", ""),
                ("http://me:secret@proxy.example:1", "", ""), ("http://proxy.example:1", "a:b", "x"),
                ("socks5://proxy.example:1", "", "without a user"), ("socks5://proxy.example:1", "new\nline", ""),
            ] {
                assert!(LocalConfig::set_proxy(address, user, Some(password)).is_err(), "{address} {user}");
            }
            assert!(chosen_proxy().unwrap().is_none());

            LocalConfig::set_proxy("socks5://[2001:db8::1]:1080", "me", Some("Proxy-Password")).unwrap();
            assert!(chosen_proxy().unwrap() == Proxy::new("socks5://[2001:db8::1]:1080", "me", "Proxy-Password"));
            let text = fs::read_to_string(Config::file_("_local")).unwrap();
            assert!(text.contains("2001:db8::1") && !text.contains("Proxy-Password"));

            // The password stays for the same proxy, and only there.
            LocalConfig::set_proxy("socks5://[2001:db8::1]:1080", "me", None).unwrap();
            assert!(chosen_proxy().unwrap() == Proxy::new("socks5://[2001:db8::1]:1080", "me", "Proxy-Password"));
            LocalConfig::set_proxy("http://other.example:1080", "me", None).unwrap();
            assert!(!LocalConfig::get_proxy().has_password());

            let looks_sealed = format!("{PASSWORD_ENC_VERSION}{}", "Abcd".repeat(20));
            LocalConfig::set_proxy("http://other.example:1080", "me", Some(&looks_sealed)).unwrap();
            assert!(chosen_proxy().unwrap() == Proxy::new("http://other.example:1080", "me", &looks_sealed));
            assert!(!LocalConfig::get_proxy().password.contains(&looks_sealed));

            // Somebody has damaged it, or the disk is in another computer.
            LocalConfig::update(|local| local.proxy.password = "00damaged".to_owned()).unwrap();
            assert!(chosen_proxy().err().unwrap().to_string().contains("{http://other.example:1080}"));
            assert!(is_behind_proxy());
            LocalConfig::update(|local| local.proxy.address = "nonsense".to_owned()).unwrap();
            assert!(chosen_proxy().is_err() && is_behind_proxy());

            LocalConfig::set_proxy("", "me", None).unwrap();
            assert!(chosen_proxy().unwrap().is_none() && !is_behind_proxy());
            assert!(!fs::read_to_string(Config::file_("_local")).unwrap().contains("proxy"));
        });
    }

    /// Another window, which is a process of its own, has saved new settings.
    #[test]
    fn a_click_takes_the_settings_of_another_window_but_never_none() {
        in_private_process("config::proxy_settings::tests::a_click_takes_the_settings_of_another_window_but_never_none", |_| {
            let file = Config::file_("_local");
            LocalConfig::set_proxy("socks5://new.example:1", "me", Some("new")).unwrap();
            let new = fs::read(&file).unwrap();
            LocalConfig::set_proxy("socks5://old.example:1", "me", Some("old")).unwrap();
            fs::write(&file, new).unwrap();
            assert_eq!(LocalConfig::get_proxy().address, "socks5://old.example:1");
            LocalConfig::may_ask_proxy_again();
            assert!(chosen_proxy().unwrap() == Proxy::new("socks5://new.example:1", "me", "new"));
            fs::remove_file(&file).unwrap();
            LocalConfig::may_ask_proxy_again();
            assert!(chosen_proxy().unwrap() == Proxy::new("socks5://new.example:1", "me", "new"));
        });
    }
}
