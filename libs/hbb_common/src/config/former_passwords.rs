//! The passwords of hardened.6 and older on Linux, after an update.
//!
//! In these versions, each account had a password of its own, in its own settings. It opened only
//! the desktop of this account, and all programs of the account could read it. The password of the
//! service opens the whole computer, so none of the former ones may become that. Instead, the
//! package leaves a mark in the settings of root. As long as it is there, each server child goes on
//! using the settings of its account, like before. It goes when an administrator sets a password.

use super::Config;
use std::{fs, io, path::PathBuf};

fn mark() -> PathBuf {
    Config::path("former_passwords")
}

impl Config {
    /// In the service: whether they count, and not its own password.
    pub fn has_former_passwords() -> bool {
        // What cannot be read must not open more than before.
        !matches!(fs::symlink_metadata(mark()), Err(err) if err.kind() == io::ErrorKind::NotFound)
    }
}

/// Ends all of them, for good.
pub(super) fn forget() -> io::Result<()> {
    let mark = mark();
    match fs::remove_file(&mark) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
        // Not even a power cut brings them back.
        Ok(()) => mark.parent().map_or(Ok(()), |folder| fs::File::open(folder)?.sync_all()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::last_password::tests::with_empty_settings;

    #[test]
    fn every_change_of_the_password_ends_the_former_ones() {
        with_empty_settings(|_| {
            for password in ["new password", ""] {
                assert!(!Config::has_former_passwords());
                fs::create_dir_all(mark().parent().unwrap()).unwrap();
                fs::write(mark(), "").unwrap();
                assert!(Config::has_former_passwords());
                assert!(Config::set_permanent_password_persisted(password).unwrap());
            }
            assert!(!Config::has_former_passwords());
        });
    }
}
