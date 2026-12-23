//! The password of an account on a remote computer, for its login screen. The user saves it at the viewer, and a click
//! types it there. R-S18 says what it must not become: nobody but that click opens it, the remote computer cannot ask for
//! it, and it is not among the options, which the interface reads.
//!
//! The one for connecting is saved as a value that only proves it. This one has to be typed again, so whatever opens it
//! here, other programs of the same account can do as well. The dialog says that.

use super::{PeerConfig, PASSWORD_ENC_VERSION, PEER_STORE};
use crate::password_security::{decrypt_vec_or_original, encrypt_vec_or_original};
use anyhow::{anyhow, bail};

/// In bytes. Linux takes no longer one, and it has to fit into one message for the keyboard.
const MAX_LENGTH: usize = 512;

/// Sealed together with it. What looks as if it was sealed already is not sealed again, and a password may look like that.
const FIRST: &[u8] = b"=";

/// Typed on the remote computer, a new line would be Enter, and no other control character belongs into a password.
pub fn check_system_password(password: &str) -> crate::ResultType<()> {
    if password.is_empty() || password.len() > MAX_LENGTH || password.chars().any(char::is_control) {
        bail!("this cannot be typed as a password");
    }
    Ok(())
}

impl PeerConfig {
    pub fn has_system_password(id: &str) -> crate::ResultType<bool> {
        Ok(!Self::load_for_write(id)?.system_password.is_empty())
    }

    /// Nothing if none is saved. It is an error if one is saved that this computer cannot open, as after a move of the
    /// disk to another one.
    pub fn read_system_password(id: &str) -> crate::ResultType<Option<String>> {
        let sealed = Self::load_for_write(id)?.system_password;
        if sealed.is_empty() {
            return Ok(None);
        }
        let (password, is_opened, _) = decrypt_vec_or_original(&sealed, PASSWORD_ENC_VERSION);
        let password = password.strip_prefix(FIRST).filter(|_| is_opened).map(|password| password.to_vec());
        let password = password.and_then(|password| String::from_utf8(password).ok());
        let password = password.ok_or_else(|| anyhow!("the saved password cannot be read on this computer"))?;
        check_system_password(&password)?;
        Ok(Some(password))
    }

    pub fn save_system_password(id: &str, password: &str) -> crate::ResultType<()> {
        check_system_password(password)?;
        if super::keeps_nothing() {
            bail!("the viewer in a single file saves no such password");
        }
        let sealed = encrypt_vec_or_original(&[FIRST, password.as_bytes()].concat(), FIRST.len() + MAX_LENGTH);
        if sealed.is_empty() {
            bail!("the password cannot be sealed");
        }
        Self::replace_system_password(id, sealed)
    }

    pub fn delete_system_password(id: &str) -> crate::ResultType<()> {
        Self::replace_system_password(id, Vec::new())
    }

    fn replace_system_password(id: &str, sealed: Vec<u8>) -> crate::ResultType<()> {
        let _order = PEER_STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = Self::load_for_write(id)?;
        if config.system_password == sealed {
            return Ok(());
        }
        config.system_password = sealed;
        config.store_all(id)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::config::option_tests::in_private_process;
    use std::fs;

    const ID: &str = "192.0.2.7";
    const PASSWORD: &str = " Fenster-Zug ☂ 17 ";

    #[test]
    fn it_is_sealed_and_no_window_with_old_settings_takes_it_away() {
        in_private_process("config::system_password::tests::it_is_sealed_and_no_window_with_old_settings_takes_it_away", |_| {
            let mut other_window = PeerConfig::default();
            other_window.password_prs = b"derived".to_vec();
            other_window.options.insert("alias".into(), "mine".into());
            other_window.store(ID).unwrap();
            assert_eq!(PeerConfig::read_system_password(ID).unwrap(), None);
            assert!(!PeerConfig::has_system_password(ID).unwrap());

            PeerConfig::save_system_password(ID, PASSWORD).unwrap();
            assert_eq!(PeerConfig::read_system_password(ID).unwrap().as_deref(), Some(PASSWORD));
            let text = fs::read_to_string(PeerConfig::path(ID)).unwrap();
            let as_numbers = |bytes: &[u8]| bytes.iter().map(|byte| byte.to_string()).collect::<Vec<_>>();
            assert!(!text.contains("Fenster"));
            let numbers: Vec<_> = text.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).collect();
            let plain = as_numbers(b"Fenster");
            assert!(!numbers.windows(plain.len()).any(|part| part == plain.as_slice()));

            // It has read the settings before, and saves them once more.
            other_window.store(ID).unwrap();
            assert_eq!(PeerConfig::read_system_password(ID).unwrap().as_deref(), Some(PASSWORD));
            PeerConfig::set_option(ID, "alias", "other".into()).unwrap();
            assert_eq!(PeerConfig::read_system_password(ID).unwrap().as_deref(), Some(PASSWORD));
            PeerConfig::delete_system_password(ID).unwrap();
            other_window.store(ID).unwrap();
            assert!(!PeerConfig::has_system_password(ID).unwrap());
            let config = PeerConfig::load(ID).unwrap();
            assert_eq!((config.password_prs.as_slice(), config.options["alias"].as_str()), (&b"derived"[..], "mine"));
        });
    }

    #[test]
    fn nothing_but_its_own_function_gives_it_out() {
        in_private_process("config::system_password::tests::nothing_but_its_own_function_gives_it_out", |_| {
            PeerConfig::save_system_password(ID, "Secret-of-the-system").unwrap();
            for name in ["system_password", "system-password", "os-password"] {
                assert_eq!(PeerConfig::read_option(ID, name).unwrap(), "");
            }
            let config = PeerConfig::load(ID).unwrap();
            for shown in [PeerConfig::ui_info_json(ID).unwrap(), format!("{config:?}")] {
                assert!(!shown.contains("Secret"));
            }
            let status = PeerConfig::credential_status(ID).unwrap();
            assert!(!status.has_saved_prs && status.can_forget);
            PeerConfig::forget_password(ID).unwrap();
            assert!(!PeerConfig::has_system_password(ID).unwrap());
            assert!(!PeerConfig::credential_status(ID).unwrap().can_forget);
        });
    }

    #[test]
    fn what_cannot_be_opened_or_typed_is_an_error() {
        in_private_process("config::system_password::tests::what_cannot_be_opened_or_typed_is_an_error", |_| {
            for password in ["", "two\nlines", "tab\t", "\u{1b}[A", &"a".repeat(MAX_LENGTH + 1)] {
                assert!(PeerConfig::save_system_password(ID, password).is_err(), "{password:?}");
            }
            assert!(!PeerConfig::exists(ID));
            let looks_sealed = format!("{PASSWORD_ENC_VERSION}{}", "Abcd".repeat(20));
            for password in ["ä".repeat(MAX_LENGTH / 2), looks_sealed] {
                PeerConfig::save_system_password(ID, &password).unwrap();
                assert_eq!(PeerConfig::read_system_password(ID).unwrap(), Some(password.clone()));
                let sealed = PeerConfig::load_for_write(ID).unwrap().system_password;
                assert!(!sealed.windows(8).any(|part| password.as_bytes().starts_with(part)));
            }

            // From another computer.
            let sealed = crate::password_security::seal(b"password", b"the ID of another machine".to_vec()).unwrap();
            let text = crate::sodiumoxide::base64::encode(sealed, crate::sodiumoxide::base64::Variant::Original);
            let mut config = PeerConfig::load_for_write(ID).unwrap();
            config.system_password = format!("{PASSWORD_ENC_VERSION}{text}").into_bytes();
            config.store_all(ID).unwrap();
            assert!(PeerConfig::has_system_password(ID).unwrap());
            assert!(PeerConfig::read_system_password(ID).is_err());
            PeerConfig::save_system_password(ID, "a new one").unwrap();
            assert_eq!(PeerConfig::read_system_password(ID).unwrap().as_deref(), Some("a new one"));

            // Something that was never sealed is none.
            config.system_password = b"plain".to_vec();
            config.store_all(ID).unwrap();
            assert!(PeerConfig::read_system_password(ID).is_err());
        });
    }
}
