//! A second place for the password that was set last, for the day the settings file is damaged.
//!
//! Without a password the computer opens no port, and nobody sits in front of it to set another
//! one. So a small file beside the settings holds the password once more, sealed like there.
//!
//! It never holds an older password than the one that was set last: before another one takes its
//! place in the settings, the copy is removed. A crash in between leaves no copy, and the next
//! start makes a new one. Therefore, if there is a copy, it says what the settings say, and
//! settings without a readable password are damaged. Who can write the copy can write the settings
//! as well: both lie in the same folder, with the same permissions and the same checks.
//!
//! The chosen port lies beside the password in both files. An owner who knows the password and finds
//! the usual port open instead of his own would stand before a closed door as well.

use super::{
    advance_permanent_password_credential_generation, memory,
    permanent_password::{
        decrypt_permanent_password_prs_storage, encode_permanent_password_encrypted_storage_from_h1,
        encrypt_permanent_password_prs_storage, open_permanent_password_prs_storage_with,
    },
    read_config_record, read_config_view, store_path, Config, Config2, CONFIG, PERMANENT_PASSWORD_CREDENTIAL_GENERATION,
};
#[cfg(any(target_os = "linux", test))]
use super::permanent_password::is_sealed_with;
use anyhow::{anyhow, Result};
use serde_derive::{Deserialize, Serialize};
use sodiumoxide::base64;
#[cfg(any(windows, target_os = "linux", test))]
use std::path::Path;
use std::{convert::TryInto, io, path::PathBuf};

/// What the copy is for.
#[derive(PartialEq)]
struct Needed {
    prs: String,
    public_ports: Vec<u16>,
}

#[derive(Default, Serialize, Deserialize)]
struct LastPassword {
    #[serde(default)]
    password_prs: String,
    /// What the password is sealed with. That is the ID of the machine, which every program can
    /// read, and which changes when a disk moves to another computer, or when a repair of the
    /// system makes a new one. A phone seals it with a key of its key store, which is not written
    /// down.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    storage_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    public_ports: Vec<u16>,
}

impl LastPassword {
    fn new(needed: &Needed) -> Result<Self> {
        let password_prs = encrypt_permanent_password_prs_storage(&needed.prs)
            .ok_or_else(|| anyhow!("the password cannot be sealed"))?;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let storage_key = String::new();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let storage_key = base64::encode(crate::at_rest_storage_key()?, base64::Variant::Original);
        Ok(Self {
            password_prs,
            storage_key,
            public_ports: needed.public_ports.clone(),
        })
    }

    fn open(self) -> Option<Needed> {
        let prs = decrypt_permanent_password_prs_storage(&self.password_prs)
            .or_else(|| {
                let key = base64::decode(&self.storage_key, base64::Variant::Original).ok()?;
                open_permanent_password_prs_storage_with(&self.password_prs, key)
            })
            .filter(|prs| !prs.is_empty())?;
        Some(Needed {
            prs,
            public_ports: self.public_ports,
        })
    }
}

pub(super) fn file() -> PathBuf {
    Config::file_("_password")
}

fn read() -> Option<Needed> {
    let file = file();
    let needed = match read_config_record(&file) {
        Ok(record) => std::str::from_utf8(&record.bytes)
            .ok()
            .and_then(|text| toml::from_str::<LastPassword>(text).ok())
            .and_then(|last| last.open())
            .ok_or_else(|| "it is damaged".to_owned()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => Err(err.to_string()),
    };
    needed
        .map_err(|err| log::error!("The password in '{}' is of no use: {err}", file.display()))
        .ok()
}

/// What this release and older ones have made of damaged settings, and what a crash has left of unfinished ones.
/// The name of the latter does not say which settings they are, and a program may be writing them right now. So only
/// whoever looks into them gets all of those, the others get those that nobody has written for a minute.
#[cfg(any(windows, target_os = "linux", test))]
fn former_copies(settings: &Path, looks_into_them: bool) -> Vec<PathBuf> {
    if super::keeps_nothing() {
        return Vec::new();
    }
    let (Some(folder), Some(name)) = (settings.parent(), settings.file_name().and_then(|name| name.to_str())) else {
        return Vec::new();
    };
    let mut begins = vec![format!("{name}.corrupt."), format!(".{name}.tmp.")];
    begins.extend(super::config_recovery_file_name(settings, 0).ok().and_then(|name| {
        Some(name.strip_suffix('0')?.to_owned())
    }));
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let is_copy = |entry: &std::fs::DirEntry| {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { return false };
        let is_abandoned = || {
            let changed = entry.metadata().and_then(|found| found.modified()).ok()?;
            Some(changed.elapsed().ok()? > std::time::Duration::from_secs(60))
        };
        begins.iter().any(|begin| name.starts_with(begin.as_str()))
            || name.starts_with(".config.tmp.") && (looks_into_them || is_abandoned() == Some(true))
    };
    entries.filter(is_copy).map(|entry| entry.path()).collect()
}

fn write(needed: &Needed) -> Result<()> {
    store_path(file(), LastPassword::new(needed)?)
}

impl Config {
    pub(super) fn readable_password(&self) -> Option<String> {
        decrypt_permanent_password_prs_storage(&self.password_prs).filter(|prs| !prs.is_empty())
    }

    fn needed(&self) -> Option<Needed> {
        Some(Needed {
            prs: self.readable_password()?,
            public_ports: self.public_ports.clone(),
        })
    }

    fn hold(&mut self, needed: Needed) -> Option<()> {
        self.hold_password(&needed.prs)?;
        self.public_ports = needed.public_ports;
        Some(())
    }

    fn hold_password(&mut self, prs: &str) -> Option<()> {
        let raw = base64::decode(prs, base64::Variant::Original).ok()?;
        let password = encode_permanent_password_encrypted_storage_from_h1(&raw.try_into().ok()?)?;
        self.password_prs = encrypt_permanent_password_prs_storage(prs)?;
        self.password = password;
        Self::ensure_permanent_password_salt(self);
        Some(())
    }

    /// Takes the password and the port from the copy if these settings have none that can be read.
    pub(super) fn restore_last_password(&mut self) {
        if self.readable_password().is_some() {
            return;
        }
        let Some(needed) = read() else {
            return;
        };
        if self.hold(needed).is_some() {
            log::error!(
                "'{}' holds no password that can be read. The one that was set last comes from '{}'",
                Self::file().display(),
                file().display()
            );
        }
    }

    /// Stores these settings, which hold another password than before, or none.
    pub(super) fn store_password(&self) -> crate::ResultType<()> {
        let former = read();
        if let Err(err) = self.store_result_without(Some(&file())) {
            // The former password stays in force, and its copy may be gone already.
            keep_copy_of(former);
            return Err(err);
        }
        keep_copy_of(self.needed());
        Ok(())
    }

    /// Stores these settings, which name other ports than before. The former password is in both files.
    pub(super) fn store_public_ports(&self) -> crate::ResultType<()> {
        self.store_result()?;
        keep_copy_of(self.needed());
        Ok(())
    }

    /// Whether the files say that there is no password. Settings that are missing, damaged or cannot be
    /// read do not say so.
    pub fn stores_no_password() -> bool {
        let settings = Self::file();
        memory::exists(&settings)
            && !memory::exists(&file())
            && read_config_view::<Config>(&settings).map_or(false, |stored| stored.password_prs.is_empty())
    }

    /// Reads the files again if this process has no password that can be read. They may not have
    /// been readable for a moment when it started, for example because another program had them
    /// open. A process that found damaged ones goes on, so that a new password can be set.
    pub fn find_missing_password() {
        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let mut config = CONFIG.write().unwrap();
        if config.readable_password().is_some() {
            return;
        }
        let found = Self::load();
        if found.readable_password().is_none() {
            return;
        }
        *config = found;
        drop(config);
        advance_permanent_password_credential_generation(&mut generation);
        Self::publish_permanent_password_state(&generation);
        drop(generation);
        log::info!("The password can be read now");
        Self::repair_stored_password();
    }

    /// Takes over the password and the options from the settings of a release up to hardened.5, which kept them in
    /// another place. They replace what is known here, and so does the port, which nobody could choose at that time.
    /// Returns whether there was a password.
    #[cfg(any(windows, test))]
    pub fn take_former_settings(folder: &std::path::Path) -> Result<bool> {
        let read = |file: PathBuf| match std::fs::read_to_string(folder.join(file.file_name().unwrap_or_default())) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            text => text.map(Some),
        };
        // Nobody is locked out without them, so they do not stop the password.
        let take_options = || -> Result<()> {
            let Some(text) = read(Config2::file())? else {
                return Ok(());
            };
            let former = toml::from_str::<Config2>(&text)?;
            Config2::update(|config| config.options = former.options.clone())
        };
        if let Err(err) = take_options() {
            log::error!("The options of the former release cannot be taken over: {err}");
        }
        let Some(text) = read(Self::file())? else {
            return Ok(false);
        };
        let Some(prs) = toml::from_str::<Config>(&text)?.readable_password() else {
            return Ok(false);
        };
        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let mut config = CONFIG.write().unwrap();
        let mut next = config.clone();
        let needed = Needed { prs, public_ports: Vec::new() };
        next.hold(needed).ok_or_else(|| anyhow!("the former password cannot be sealed"))?;
        // As with every change, the copy goes first.
        next.store_result_without(Some(&file()))?;
        *config = next;
        drop(config);
        advance_permanent_password_credential_generation(&mut generation);
        Self::publish_permanent_password_state(&generation);
        Ok(true)
    }

    /// Whether the settings of this account hold a password of this computer, in whatever state, or what older
    /// releases have left of them.
    #[cfg(any(windows, test))]
    pub fn keeps_password() -> bool {
        let is_kept = |config: &Self| !config.password.is_empty() || !config.password_prs.is_empty();
        is_kept(&CONFIG.read().unwrap())
            || is_kept(&read_config_view::<Config>(&Self::file()).unwrap_or_default())
            || memory::exists(&file())
            || !former_copies(&Self::file(), false).is_empty()
    }

    /// Removes the password from the settings of this account, for the case that the service of the computer has
    /// it. Every program of the user can read them here, and whoever has the password gets the whole computer.
    #[cfg(any(windows, test))]
    pub fn forget_password_of_service() -> crate::ResultType<()> {
        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let mut config = CONFIG.write().unwrap();
        let mut next = config.clone();
        next.password.clear();
        next.password_prs.clear();
        next.store_result_without(Some(&file()))?;
        *config = next;
        drop(config);
        advance_permanent_password_credential_generation(&mut generation);
        Self::publish_permanent_password_state(&generation);
        for copy in former_copies(&Self::file(), false) {
            std::fs::remove_file(&copy).map_err(|err| anyhow!("'{}' stays: {err}", copy.display()))?;
        }
        Ok(())
    }

    /// The same for the settings of an account on Linux, and only for a password that this machine has sealed with
    /// its own ID. A container that shares the folder has another one, and keeps its password. The key in the copy
    /// does not count, because it opens the copy anywhere.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn remove_password_of_this_machine() -> crate::ResultType<()> {
        Self::remove_password_of_this_machine_with(Self::store_result)
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) fn remove_password_of_this_machine_with(
        store: impl Fn(&Self) -> crate::ResultType<()>,
    ) -> crate::ResultType<()> {
        let key = crate::at_rest_storage_key()?;
        let is_of_this_machine = |path: &Path| {
            let bytes = std::fs::read(path).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let mut values = text.lines().filter_map(|line| {
                let (name, value) = line.split_once(" = ")?;
                let is_password = matches!(name, "password" | "password_prs");
                is_password.then(|| value.trim_matches(|quote| matches!(quote, '\'' | '"')))
            });
            values.any(|value| is_sealed_with(value, &key))
        };
        let settings = Self::file();
        let remove_copies = || -> Result<()> {
            for copy in std::iter::once(file()).chain(former_copies(&settings, true)) {
                if is_of_this_machine(&copy) {
                    std::fs::remove_file(&copy).map_err(|err| anyhow!("'{}' stays: {err}", copy.display()))?;
                }
            }
            Ok(())
        };
        // They go first. After a crash, the next start would restore the password from one.
        remove_copies()?;
        if !is_of_this_machine(&settings) {
            return Ok(());
        }
        loop {
            // A login needs the locks, and the service ends a process that does not answer for some seconds. So
            // nothing holds them while a slow disk writes.
            let next = Self::without_password_in_memory();
            store(&next)?;
            if *CONFIG.read().unwrap() == next {
                return Ok(());
            }
            // Another thread has changed a setting meanwhile, which is not in the file now, or it has read the
            // password once more.
            remove_copies()?;
        }
    }

    #[cfg(any(target_os = "linux", test))]
    fn without_password_in_memory() -> Self {
        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let in_force = Self::read_permanent_password_prs_unlocked();
        let mut config = CONFIG.write().unwrap();
        config.password.clear();
        config.password_prs.clear();
        let next = config.clone();
        drop(config);
        // This process may have its password from the service. Then nothing changes for its sessions.
        if Self::read_permanent_password_prs_unlocked() != in_force {
            advance_permanent_password_credential_generation(&mut generation);
            Self::publish_permanent_password_state(&generation);
        }
        next
    }

    /// Makes the settings and the copy say the same again after damage or a crash. Only the process
    /// that changes the password may do this, when it starts.
    pub fn repair_stored_password() {
        #[cfg(target_os = "linux")]
        super::former_passwords::rename_ended_mark();
        // Nobody can store an option over a file that cannot be read. This moves it out of the way.
        if read_config_view::<Config2>(&Config2::file()).is_err() {
            Self::load_::<Config2>("2");
        }
        // Excludes a change in this process. Another one may still change the password meanwhile, so
        // only the files count, and not what this process knows.
        let _generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.read().unwrap();
        let stored = || Self::load_::<Config>("").needed();
        if stored().is_none() {
            let mut config = CONFIG.read().unwrap().clone();
            if read().and_then(|needed| config.hold(needed)).is_none() {
                return;
            }
            match config.store_result() {
                Ok(()) => log::info!("Repaired '{}'", Self::file().display()),
                Err(err) => log::error!("Could not repair '{}': {err}", Self::file().display()),
            }
        }
        // The second time only for a password that was changed while the first copy was made.
        keep_copy_of(stored());
        keep_copy_of(stored());
    }
}

fn keep_copy_of(needed: Option<Needed>) {
    let Some(needed) = needed.filter(|needed| read().as_ref() != Some(needed)) else {
        return;
    };
    if let Err(err) = write(&needed) {
        log::error!("There is no copy of the password until the next start: {err}");
    }
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../portable/src/viewer.rs"]
mod setup;

#[cfg(test)]
pub(super) mod tests {
    use super::{super::*, *};
    use crate::config::tests::{
        ConfigFileRestoreGuard, ConfigStateTestGuard, CONFIG_STATE_TEST_LOCK,
    };

    /// Runs with an empty folder for the settings as far as the password is concerned.
    pub(in crate::config) fn with_empty_settings(test: impl FnOnce(&Path)) {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let settings = Config::file();
        let _guards = [&settings, &file()].map(|file| {
            let guard = ConfigFileRestoreGuard::new(file.clone());
            fs::remove_file(file).ok();
            guard
        });
        let _state = ConfigStateTestGuard::new(Config::default());
        test(&settings);
    }

    pub(in crate::config) fn set(password: &str) {
        assert!(Config::set_permanent_password_persisted(password).unwrap());
    }

    /// What the next start would know.
    pub(in crate::config) fn after_restart() -> Option<String> {
        *CONFIG.write().unwrap() = Config::load();
        CONFIG.read().unwrap().readable_password()
    }

    fn copied_password() -> Option<String> {
        read().map(|needed| needed.prs)
    }

    fn prs(password: &str) -> Option<String> {
        permanent_password::derive_cpace_prs(password)
    }

    #[test]
    fn a_damaged_settings_file_does_not_lose_the_password() {
        with_empty_settings(|settings| {
            set("first password");
            set("second password");
            let whole = fs::read_to_string(settings).unwrap();
            let cut_before_prs = whole.split("password_prs").next().unwrap();
            let sealed_elsewhere = whole.replace("password_prs = \"01", "password_prs = \"01AAAA");
            for damaged in [
                "",
                "\0\0\0\0\0\0\0\0",
                &whole[..whole.len() / 2],
                cut_before_prs,
                &sealed_elsewhere,
            ] {
                store_path_bytes(settings, damaged);
                assert_eq!(after_restart(), prs("second password"), "{damaged:?}");
                Config::repair_stored_password();
                // The file is good again by itself.
                let raw = Config::load_::<Config>("");
                assert_eq!(raw.readable_password(), prs("second password"));
            }
            fs::remove_file(settings).unwrap();
            assert_eq!(after_restart(), prs("second password"));

            // And the other way round.
            Config::repair_stored_password();
            store_path_bytes(&file(), "damaged");
            assert_eq!(after_restart(), prs("second password"));
            Config::repair_stored_password();
            assert_eq!(copied_password(), prs("second password"));
        });
    }

    #[test]
    fn setup_reads_the_settings_like_the_program() {
        with_empty_settings(|settings| {
            let read = || setup::answering_port(&fs::read_to_string(settings).unwrap_or_default());
            assert_eq!(read(), None);
            set("password");
            assert_eq!(read(), Some(DIRECT_PORT as u16));
            for (chosen, port) in [(&[4443, 21118][..], 4443), (&[443], 443), (&[21118], 21118)] {
                Config::set_public_ports(chosen).unwrap();
                assert_eq!(read(), Some(port));
            }
            set("");
            assert_eq!(read(), None);
        });
    }

    #[test]
    fn a_port_of_ones_own_survives_with_the_password() {
        with_empty_settings(|settings| {
            const USUAL: u16 = DIRECT_PORT as u16;
            assert_eq!(Config::public_ports(), [USUAL]);
            set("password");
            for (chosen, stored) in [
                (&[443, USUAL][..], &[443, USUAL][..]),
                (&[443], &[443]),
                // The usual one alone needs no word in the files.
                (&[USUAL], &[]),
                (&[4443, 443], &[4443, 443]),
            ] {
                Config::set_public_ports(chosen).unwrap();
                for damaged in [None, Some(""), Some("\0\0\0"), Some("public_ports = [80]")] {
                    if let Some(damaged) = damaged {
                        store_path_bytes(settings, damaged);
                    }
                    assert_eq!(after_restart(), prs("password"));
                    assert_eq!(Config::public_ports(), chosen, "{damaged:?}");
                    Config::repair_stored_password();
                    let raw = Config::load_::<Config>("");
                    assert_eq!(raw.public_ports, stored, "{damaged:?}");
                    assert_eq!(read().unwrap().public_ports, stored, "{damaged:?}");
                }
            }
            // Another password changes nothing about the port, and the other way round.
            let generation = Config::read_permanent_password_credential_snapshot().generation();
            let both = &Family::BOTH[..];
            Config::confirm_public_port(443, Family::Ipv4, both).unwrap();
            assert_eq!(Config::public_port_waits_for(both), both, "only the chosen one counts");
            // The router may let the new port in for IPv6 only.
            Config::confirm_public_port(4443, Family::Ipv6, both).unwrap();
            assert_eq!(after_restart(), prs("password"));
            assert_eq!(Config::public_ports(), [4443, 443]);
            assert_eq!(Config::public_port_waits_for(both), [Family::Ipv4]);
            Config::confirm_public_port(4443, Family::Ipv4, both).unwrap();
            assert_eq!(Config::public_ports(), [4443]);
            assert!(Config::public_port_waits_for(both).is_empty());
            // A computer that has only one of them waits for no other.
            Config::set_public_ports(&[80, 4443]).unwrap();
            assert_eq!(Config::public_port_waits_for(&both[..1]), both[..1]);
            Config::confirm_public_port(80, Family::Ipv4, &both[..1]).unwrap();
            assert_eq!(Config::public_ports(), [80]);
            // What was known about another port says nothing about the next one.
            Config::set_public_ports(&[443, 80]).unwrap();
            Config::confirm_public_port(443, Family::Ipv6, both).unwrap();
            Config::set_public_ports(&[4443, 80]).unwrap();
            assert_eq!(Config::public_port_waits_for(both), both);
            Config::set_public_ports(&[4443]).unwrap();
            let now = Config::read_permanent_password_credential_snapshot().generation();
            assert_eq!(now, generation, "sessions go on");
            set("another password");
            store_path_bytes(settings, "damaged");
            assert_eq!(after_restart(), prs("another password"));
            assert_eq!(Config::public_ports(), [4443]);
        });
    }

    #[test]
    fn an_option_can_be_stored_again_after_damage() {
        with_empty_settings(|settings| {
            let _options = ConfigFileRestoreGuard::new(Config2::file());
            let set = || Config::set_option("direct-access-port".to_owned(), "1".to_owned());
            store_path_bytes(&Config2::file(), "\0\0\0");
            assert!(set().is_err());
            Config::repair_stored_password();
            set().unwrap();
            let kept = fs::read_dir(settings.parent().unwrap()).unwrap().flatten();
            let is_damaged = |entry: &fs::DirEntry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.starts_with("config.corrupt.") && fs::read(entry.path()).unwrap() == b"\0\0\0"
            };
            assert!(kept.filter(is_damaged).count() > 0, "the damaged file is gone");
            set().unwrap();
            Config::set_option("direct-access-port".to_owned(), String::new()).unwrap();
        });
    }

    fn store_path_bytes(path: &Path, text: &str) {
        store_config_bytes_transaction(path, text.as_bytes(), ConfigStoreFault::None).unwrap();
    }

    #[test]
    fn the_settings_of_a_former_release_move_here() {
        with_empty_settings(|settings| {
            let folder = settings.with_file_name("former");
            fs::create_dir_all(&folder).unwrap();
            let former = folder.join(settings.file_name().unwrap());
            let former_options = folder.join(Config2::file().file_name().unwrap());
            let _options = ConfigFileRestoreGuard::new(Config2::file());
            let before = CONFIG2.read().unwrap().clone();
            assert!(!Config::take_former_settings(&folder).unwrap());
            assert_eq!(*CONFIG2.read().unwrap(), before);

            set("former password");
            fs::copy(settings, &former).unwrap();
            for file in [settings, &file()] {
                fs::remove_file(file).unwrap();
            }
            *CONFIG.write().unwrap() = Config::default();
            // As hardened.1 wrote them.
            let text = "rendezvous_server = ''\nnat_type = 0\nserial = 0\nunlock_pin = ''\ntrusted_devices = ''\n\n\
                [options]\nenable-clipboard = 'N'\nallow-auto-disconnect = 'Y'\n";
            fs::write(&former_options, text).unwrap();
            assert!(Config::take_former_settings(&folder).unwrap());
            assert_eq!(after_restart(), prs("former password"));
            assert_eq!(Config::get_option("allow-auto-disconnect"), "Y");
            let stored = toml::from_str::<Config2>(&fs::read_to_string(Config2::file()).unwrap()).unwrap();
            assert_eq!(stored.options["enable-clipboard"], "N");

            // They were in force until now, unlike those that a later release has left here.
            set("password of a release that was removed");
            Config::set_public_ports(&[4443]).unwrap();
            fs::write(&former_options, "damaged").unwrap();
            let news = Config::watch_permanent_password_state();
            assert!(Config::take_former_settings(&folder).unwrap());
            assert!(news.has_changed().unwrap());
            assert_eq!(after_restart(), prs("former password"));
            assert_eq!(Config::public_ports(), [DIRECT_PORT as u16]);
            assert_eq!(Config::get_option("allow-auto-disconnect"), "Y");
            Config::repair_stored_password();
            assert_eq!(copied_password(), prs("former password"));

            fs::write(&former, "id = 'x'").unwrap();
            assert!(!Config::take_former_settings(&folder).unwrap());
            fs::write(&former, "not a file of ours").unwrap();
            assert!(Config::take_former_settings(&folder).is_err());
            assert_eq!(after_restart(), prs("former password"));
            fs::remove_dir_all(&folder).unwrap();
            *CONFIG2.write().unwrap() = before;
        });
    }

    #[test]
    fn the_password_of_the_service_leaves_the_settings_of_the_user() {
        with_empty_settings(|settings| {
            let folder = settings.parent().unwrap();
            let name = settings.file_name().unwrap().to_str().unwrap();
            let read_all = || {
                let files = fs::read_dir(folder).unwrap().flatten().filter(|entry| entry.path().is_file());
                files.map(|entry| fs::read_to_string(entry.path()).unwrap_or_default()).collect::<String>()
            };
            // Other tests damage these settings.
            for copy in former_copies(settings, true) {
                fs::remove_file(copy).unwrap();
            }
            assert!(!Config::keeps_password());
            set("the password of the computer");
            let sealed = CONFIG.read().unwrap().password_prs.clone();
            let copies = [
                format!("{name}.corrupt.1783200000"),
                format!(".{name}.tmp.4711.1783200000.0"),
                super::super::config_recovery_file_name(settings, 1_783_200_000).unwrap(),
                super::super::config_temp_file_name(settings, 0).unwrap(),
            ];
            let other = folder.join(format!("{name}-of-somebody-else"));
            fs::write(&other, "stays").unwrap();
            let written_now = folder.join(super::super::config_temp_file_name(settings, 1).unwrap());
            fs::write(&written_now, "stays for now").unwrap();
            for copy in &copies {
                fs::copy(settings, folder.join(copy)).unwrap();
                let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(90);
                fs::File::options().write(true).open(folder.join(copy)).unwrap().set_modified(long_ago).unwrap();
            }
            CONFIG.write().unwrap().salt = "stays as well".to_owned();
            assert!(Config::keeps_password() && read_all().contains(&sealed));

            Config::forget_password_of_service().unwrap();
            assert!(!Config::keeps_password() && !read_all().contains(&sealed), "{}", read_all());
            assert_eq!(after_restart(), None);
            assert_eq!(CONFIG.read().unwrap().salt, "stays as well");
            assert_eq!(fs::read_to_string(&other).unwrap(), "stays");
            assert_eq!(fs::read_to_string(&written_now).unwrap(), "stays for now");
            for file in [other, written_now] {
                fs::remove_file(file).unwrap();
            }

            // Another program of the same account may still know it, and store it again.
            fs::write(settings, format!("password_prs = '{sealed}'")).unwrap();
            assert!(Config::keeps_password());
            Config::forget_password_of_service().unwrap();
            assert!(!Config::keeps_password());
        });
    }

    #[test]
    fn a_password_that_could_not_be_read_at_the_start_is_found_later() {
        with_empty_settings(|settings| {
            set("password");
            let files = [settings, &file()].map(|file| (file.to_owned(), fs::read(file).unwrap()));
            for (file, _) in &files {
                fs::remove_file(file).unwrap();
            }
            assert_eq!(after_restart(), None);
            Config::find_missing_password();
            assert!(!Config::has_permanent_password());

            let generation = Config::read_permanent_password_credential_snapshot().generation();
            for (file, bytes) in &files {
                fs::write(file, bytes).unwrap();
            }
            Config::find_missing_password();
            assert!(Config::has_permanent_password());
            let found = Config::read_permanent_password_credential_snapshot().generation();
            assert_ne!(found, generation);
        });
    }

    #[test]
    fn no_password_is_not_the_same_as_one_that_cannot_be_read() {
        with_empty_settings(|settings| {
            assert!(!Config::stores_no_password(), "nothing says anything yet");
            set("password");
            assert!(!Config::stores_no_password());
            let whole = fs::read_to_string(settings).unwrap();
            for damaged in ["damaged", ""] {
                store_path_bytes(settings, damaged);
                assert!(!Config::stores_no_password(), "settings: '{damaged}'");
            }
            store_path_bytes(settings, &whole);
            set("");
            assert!(Config::stores_no_password());
        });
    }

    #[test]
    fn a_password_that_was_replaced_never_comes_back() {
        with_empty_settings(|settings| {
            set("leaked password");
            assert_eq!(copied_password(), prs("leaked password"));

            // A crash right after the settings were replaced.
            let mut next = CONFIG.read().unwrap().clone();
            next.hold_password(&prs("new password").unwrap()).unwrap();
            next.store_result_without(Some(&file())).unwrap();
            assert_eq!(copied_password(), None);
            let whole = fs::read_to_string(settings).unwrap();
            store_path_bytes(settings, "damaged");
            assert_eq!(after_restart(), None);

            // Without the damage, the next start makes a copy.
            store_path_bytes(settings, &whole);
            assert_eq!(after_restart(), prs("new password"));
            Config::repair_stored_password();
            assert_eq!(copied_password(), prs("new password"));

            // A second process that still knows the former password does not bring it back.
            let mut stale = CONFIG.read().unwrap().clone();
            stale.hold_password(&prs("leaked password").unwrap()).unwrap();
            *CONFIG.write().unwrap() = stale;
            Config::repair_stored_password();
            assert_eq!(after_restart(), prs("new password"));
            assert_eq!(copied_password(), prs("new password"));

            // No password is a password that was set, too.
            set("");
            assert!(!file().exists());
            let mut stale = CONFIG.read().unwrap().clone();
            stale.hold_password(&prs("new password").unwrap()).unwrap();
            *CONFIG.write().unwrap() = stale;
            Config::repair_stored_password();
            store_path_bytes(settings, "damaged");
            assert_eq!(after_restart(), None);
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_change_that_fails_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;

        with_empty_settings(|settings| {
            set("password in force");
            let before = [settings, &file()].map(|file| fs::read(file).unwrap());
            let folder = settings.parent().unwrap();
            let permissions = fs::metadata(folder).unwrap().permissions();
            fs::set_permissions(folder, fs::Permissions::from_mode(0o500)).unwrap();
            let changed = Config::set_permanent_password_persisted("another password");
            fs::set_permissions(folder, permissions).unwrap();
            assert!(changed.is_err());
            assert_eq!([settings, &file()].map(|file| fs::read(file).unwrap()), before);
            assert_eq!(after_restart(), prs("password in force"));
        });
    }

    #[test]
    fn the_password_survives_another_machine_id() {
        with_empty_settings(|settings| {
            set("password");
            // As if both files had been written under the ID that the machine had before.
            let former = b"the former machine ID".to_vec();
            let sealed = crate::password_security::seal(
                prs("password").unwrap().as_bytes(),
                former.clone(),
            )
            .unwrap();
            let password_prs =
                "01".to_owned() + &base64::encode(sealed, base64::Variant::Original);
            let mut config = Config::load_::<Config>("");
            config.password_prs = password_prs.clone();
            store_path(settings.to_path_buf(), &config).unwrap();
            let last = LastPassword {
                password_prs,
                storage_key: base64::encode(former, base64::Variant::Original),
                ..LastPassword::default()
            };
            store_path(file(), &last).unwrap();

            assert_eq!(config.readable_password(), None);
            assert_eq!(after_restart(), prs("password"));
            Config::repair_stored_password();
            let raw = Config::load_::<Config>("");
            assert_eq!(raw.readable_password(), prs("password"));
        });
    }
}
