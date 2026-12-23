//! The passwords of hardened.6 and older on Linux, after an update.
//!
//! In these versions, the password was in the settings of an account, where all programs of the account could
//! read it, and hardened.1 also took it to those of root and from there to other accounts. The password of the
//! service opens the whole computer, so none of the former ones may become that. Instead, the package leaves a
//! mark in the settings of root. As long as it is there, each server child goes on using the settings of its
//! account, like before. Where root itself served the login screen, with GDM or SDDM on Wayland, the password in
//! its settings goes on opening that one.
//!
//! When an administrator sets a password, the settings of root say together with it which mark it has ended. So no
//! crash comes between the two. Then the mark gets another name, and the server process of each account removes the
//! former password from the settings of that account, at the latest at its next login. Root itself writes nothing into
//! a folder where others can put links.

use super::{permanent_password, Config, CONFIG};
use sha2::{Digest, Sha256};
use std::{convert::TryInto, fs, io, path::PathBuf};

fn mark() -> PathBuf {
    Config::path("former_passwords")
}

/// In the settings of root, the mark after the end. In those of an account, a note about which end it has followed.
fn ended() -> PathBuf {
    Config::path("former_passwords_ended")
}

/// Tells one end from the next: the package writes another text into each mark.
fn number(text: &[u8]) -> u64 {
    let hash = Sha256::digest(text);
    u64::from_le_bytes(hash[..8].try_into().unwrap_or_default()).max(1)
}

fn written(end: u64) -> String {
    format!("{end:016x}")
}

/// Which end the mark will have, or nothing if there is no mark.
fn end_of_mark() -> io::Result<Option<String>> {
    if super::keeps_nothing() {
        return Ok(None);
    }
    match fs::read(mark()) {
        Ok(text) => Ok(Some(written(number(&text)))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl Config {
    /// In the service: whether they count, and not its own password.
    pub fn has_former_passwords() -> bool {
        match end_of_mark() {
            Ok(None) => false,
            Ok(Some(end)) => CONFIG.read().unwrap().ended_former_passwords != end,
            // What cannot be read must not open more than before.
            Err(_) => true,
        }
    }

    /// In the service: whether this is the password that hardened.1 took to the settings of root. Set once more, it
    /// would open the whole computer, although all programs of an account could have read it.
    pub fn is_former_password(password: &str) -> bool {
        Self::has_former_passwords()
            && CONFIG.read().unwrap().readable_password().map_or(false, |former| {
                permanent_password::derive_cpace_prs(password) == Some(former)
            })
    }

    /// In the service: which end they have had, or 0. The package writes another text into each mark.
    pub fn end_of_former_passwords() -> u64 {
        fs::read(ended()).map_or(0, |text| number(&text))
    }

    /// In the server process of an account, after `end`: removes its former password. This happens once for each end,
    /// because the user may later set one for a server of his own. Returns whether it was the first time.
    pub fn follow_end_of_former_passwords(end: u64) -> crate::ResultType<bool> {
        let note = ended();
        let end = written(end);
        let is_known = fs::read_to_string(&note).map_or(false, |known| known == end);
        if is_known || !note.parent().map_or(false, |folder| folder.exists()) {
            return Ok(false);
        }
        Self::remove_password_of_this_machine()?;
        fs::write(note, end)?;
        Ok(true)
    }
}

/// Lets the password in these settings end all of them, for good, as soon as the settings are stored.
pub(super) fn end_with(settings: &mut Config) -> crate::ResultType<()> {
    let end = end_of_mark().map_err(|err| {
        anyhow::anyhow!("'{}' says whether passwords of an older version count, and cannot be read: {err}", mark().display())
    })?;
    if let Some(end) = end {
        settings.ended_former_passwords = end;
    }
    Ok(())
}

/// From this name on, the accounts remove theirs. After a crash or an error, the next start of the service does it.
pub(super) fn rename_ended_mark() {
    if !matches!(end_of_mark(), Ok(Some(_))) || Config::has_former_passwords() {
        return;
    }
    // This needs no room on a full disk.
    if let Err(err) = fs::rename(mark(), ended()) {
        log::error!("Until the next start, the accounts keep the passwords of the older version, which open nothing: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::last_password::{
        self,
        tests::{after_restart, set, with_empty_settings},
    };

    /// As root and as an account at once: both have the same folder here.
    fn with_mark(text: &str, test: impl FnOnce(&std::path::Path)) {
        with_empty_settings(|settings| {
            let _notes = [mark(), ended()].map(|file| {
                fs::remove_file(&file).ok();
                RemovedAtTheEnd(file)
            });
            fs::create_dir_all(mark().parent().unwrap()).unwrap();
            fs::write(mark(), text).unwrap();
            test(settings);
        });
    }

    struct RemovedAtTheEnd(PathBuf);

    impl Drop for RemovedAtTheEnd {
        fn drop(&mut self) {
            fs::remove_file(&self.0).ok();
        }
    }

    #[test]
    fn every_change_of_the_password_ends_the_former_ones() {
        for password in ["new password", ""] {
            with_mark("1", |_| {
                assert!(Config::has_former_passwords());
                assert_eq!(Config::end_of_former_passwords(), 0);
                assert!(!Config::is_former_password(password));
                assert!(Config::set_permanent_password_persisted(password).unwrap());
                assert!(!Config::has_former_passwords());
                let first = Config::end_of_former_passwords();
                assert_ne!(first, 0);
                // An older version was here again.
                fs::write(mark(), "2").unwrap();
                set("another password");
                assert_ne!(Config::end_of_former_passwords(), first);
            });
        }
    }

    #[test]
    fn the_former_password_is_known_until_there_is_another() {
        with_mark("1", |_| {
            fs::remove_file(mark()).unwrap();
            set("former password");
            assert!(!Config::is_former_password("former password"), "nothing is former without the mark");
            fs::write(mark(), "1").unwrap();
            assert!(Config::is_former_password("former password"));
            assert!(!Config::is_former_password("another password"));
            set("another password");
            assert!(!Config::is_former_password("another password"));
        });
    }

    /// It comes after the settings are stored and before the mark has its other name. An error there leaves the same.
    #[test]
    fn a_crash_leaves_no_end_that_is_half_done() {
        with_mark("1", |_| {
            fs::remove_file(mark()).unwrap();
            set("former password");
            fs::write(mark(), "1").unwrap();
            // Here, nothing can take the other name.
            fs::create_dir(ended()).unwrap();
            set("new password");
            let new = after_restart();
            assert_eq!(new, permanent_password::derive_cpace_prs("new password"));
            assert!(mark().exists() && !Config::has_former_passwords());
            assert!(!Config::is_former_password("new password"));

            fs::remove_dir(ended()).unwrap();
            Config::repair_stored_password();
            assert!(!mark().exists() && Config::end_of_former_passwords() != 0);
            assert_eq!(after_restart(), new);

            // An older version was here again, and the settings still name the end before.
            fs::write(mark(), "2").unwrap();
            Config::repair_stored_password();
            assert!(mark().exists() && Config::has_former_passwords());
        });
    }

    #[test]
    fn a_mark_that_cannot_be_read_changes_nothing() {
        with_mark("1", |_| {
            set("password");
            fs::create_dir(mark()).unwrap();
            assert!(Config::has_former_passwords());
            let refused = Config::set_permanent_password_persisted("another password");
            fs::remove_dir(mark()).unwrap();
            assert!(refused.is_err());
            assert_eq!(after_restart(), permanent_password::derive_cpace_prs("password"));
        });
    }

    /// The disk is as slow as the other thread needs. It logs somebody in, chooses a port, and reads the password
    /// of the account once more.
    #[test]
    fn nobody_waits_while_a_password_is_removed() {
        with_mark("1", |settings| {
            set("former password");
            let is_first = std::cell::Cell::new(true);
            let port = || crate::config::load_path::<Config>(settings.to_path_buf()).public_ports == [4443];
            Config::remove_password_of_this_machine_with(|next| {
                if is_first.replace(false) {
                    let (done, is_done) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        Config::read_permanent_password_prs();
                        Config::find_missing_password();
                        Config::set_public_ports(&[4443]).unwrap();
                        done.send(()).unwrap();
                    });
                    is_done.recv_timeout(std::time::Duration::from_secs(20)).expect("a lock is held");
                    assert!(port() && last_password::file().exists());
                }
                next.store_result()
            })
            .unwrap();
            assert!(!is_first.get() && port());
            assert!(!last_password::file().exists());
            assert_eq!(after_restart(), None);
        });
    }

    #[test]
    fn an_account_removes_its_password_once_for_each_end() {
        with_mark("1", |settings| {
            set("former password");
            let left = || {
                let folder = settings.parent().unwrap();
                let files = fs::read_dir(folder).unwrap().flatten();
                files.map(|file| fs::read_to_string(file.path()).unwrap_or_default()).collect::<String>()
            };
            let text = fs::read_to_string(settings).unwrap();
            let sealed = text.split("password_prs = ").nth(1).unwrap().lines().next().unwrap().to_owned();
            // What a crash has left, cut off in the middle.
            let name = settings.file_name().unwrap().to_str().unwrap();
            let unfinished = [format!(".{name}.tmp.1.1.0"), super::super::config_temp_file_name(settings, 0).unwrap()]
                .map(|name| settings.with_file_name(name));
            for file in &unfinished {
                fs::write(file, text.split("salt").next().unwrap()).unwrap();
            }
            // Somebody is writing other settings at this moment.
            let other = settings.with_file_name(".config.tmp.1.1.1");
            fs::write(&other, "[options]\n").unwrap();
            assert!(left().contains(&sealed) && last_password::file().exists());

            assert!(Config::follow_end_of_former_passwords(7).unwrap());
            assert!(!left().contains(&sealed) && !last_password::file().exists());
            assert!(unfinished.iter().all(|file| !file.exists()));
            fs::remove_file(other).expect("it holds no password");
            assert_eq!(after_restart(), None);

            // One that the user has set for a server of his own.
            set("own password");
            assert!(!Config::follow_end_of_former_passwords(7).unwrap());
            assert!(after_restart().is_some());
            assert!(Config::follow_end_of_former_passwords(8).unwrap());
            assert_eq!(after_restart(), None);
        });
    }

    #[test]
    fn a_container_in_the_same_folder_keeps_its_password() {
        with_mark("1", |settings| {
            set("password of the container");
            let elsewhere = b"the ID of another machine".to_vec();
            let prs = after_restart().unwrap();
            let seal = |text: &str| {
                let sealed = crate::password_security::seal(text.as_bytes(), elsewhere.clone()).unwrap();
                format!("01{}", sodiumoxide::base64::encode(sealed, sodiumoxide::base64::Variant::Original))
            };
            let key = sodiumoxide::base64::encode(&elsewhere, sodiumoxide::base64::Variant::Original);
            fs::write(settings, format!("password_prs = '{}'\n", seal(&prs))).unwrap();
            let copy = format!("password_prs = '{}'\nstorage_key = '{key}'\n", seal(&prs));
            fs::write(last_password::file(), copy).unwrap();
            let files = || [settings, &last_password::file()].map(|file| fs::read(file).unwrap());
            let before = files();
            assert!(Config::follow_end_of_former_passwords(7).unwrap());
            assert_eq!(files(), before);
        });
    }
}
