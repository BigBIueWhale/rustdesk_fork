//! What went wrong with a file, in words for people who do not know error codes. The log has the code.

use crate::{anyhow, log};
use std::io::{self, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Task {
    Read,
    Write,
}

pub fn explain(error: &anyhow::Error, task: Task) -> String {
    match error.downcast_ref::<io::Error>() {
        Some(error) => explain_io(error, task),
        None => error.to_string(),
    }
}

pub fn explain_io(error: &io::Error, task: Task) -> String {
    let words = words(error, task);
    if let Some(words) = words {
        log::warn!("{words}: {error}");
        return words.to_owned();
    }
    error.to_string()
}

/// What Linux says when a stick or a network drive cannot store a name such as "12:30". Windows has an error of its own for
/// that. There, an invalid parameter is a question that the drive does not know, and the name is not the reason.
pub(super) fn is_refused_name(error: &io::Error) -> bool {
    error.kind() == ErrorKind::InvalidInput && (cfg!(unix) || error.raw_os_error().is_none())
}

/// Whether what the error is about is not there, or the drive with it.
pub(super) fn is_away(error: &io::Error) -> bool {
    error.kind() == ErrorKind::NotFound || error.raw_os_error().and_then(words_for_code) == Some(DRIVE)
}

fn words(error: &io::Error, task: Task) -> Option<&'static str> {
    // An error with a text of its own needs no other.
    if error.get_ref().is_some() { return None; }
    if let Some(words) = error.raw_os_error().and_then(words_for_code) { return Some(words); }
    Some(match (error.kind(), task) {
        (ErrorKind::PermissionDenied, Task::Read) => "no permission to read this",
        (ErrorKind::PermissionDenied, Task::Write) => "no permission to write here",
        (ErrorKind::NotFound, Task::Read) => "it no longer exists",
        (ErrorKind::NotFound, Task::Write) => "the file or folder no longer exists",
        (ErrorKind::AlreadyExists, _) => "something with this name exists already",
        (ErrorKind::OutOfMemory, _) => "this computer has not enough memory",
        (_, Task::Write) if is_refused_name(error) => NAME,
        _ => return None,
    })
}

const FULL: &str = "the drive is full";
const QUOTA: &str = "the storage quota of this account is used up";
const READ_ONLY: &str = "the drive is read-only";
const TOO_LARGE: &str = "the file is too large for this drive";
pub(super) const NAME: &str = "the file name is not allowed on this drive";
pub(super) const CHANGED: &str = "there is a file with this name that was changed after the transfer began";
const LONG_NAME: &str = "the file name is too long for this drive";
const NOT_EMPTY: &str = "the folder is not empty";
const IN_USE: &str = "another program is using it";
pub(super) const DEVICE: &str = "it is a device, a pipe or a socket";
const DRIVE: &str = "the drive was removed or is damaged";
pub(super) const SOURCE_GONE: &str = "the folder with these files or its drive is gone";
const NETWORK: &str = "the network drive does not answer";

#[cfg(unix)]
fn words_for_code(code: i32) -> Option<&'static str> {
    use crate::libc::*;
    Some(match code {
        ENOSPC => FULL,
        EDQUOT => QUOTA,
        EROFS => READ_ONLY,
        EFBIG => TOO_LARGE,
        ENAMETOOLONG => LONG_NAME,
        ENOTEMPTY => NOT_EMPTY,
        EBUSY | ETXTBSY => IN_USE,
        EIO | ENXIO | ENODEV => DRIVE,
        ESTALE | ETIMEDOUT | ENETDOWN | ENETUNREACH | EHOSTDOWN | EHOSTUNREACH | ENOTCONN => NETWORK,
        _ => return None,
    })
}

#[cfg(windows)]
fn words_for_code(code: i32) -> Option<&'static str> {
    use winapi::shared::winerror::*;
    Some(match code as u32 {
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => FULL,
        ERROR_DISK_QUOTA_EXCEEDED => QUOTA,
        ERROR_WRITE_PROTECT => READ_ONLY,
        ERROR_FILE_TOO_LARGE => TOO_LARGE,
        ERROR_INVALID_NAME => NAME,
        ERROR_FILENAME_EXCED_RANGE => LONG_NAME,
        ERROR_DIR_NOT_EMPTY => NOT_EMPTY,
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_USER_MAPPED_FILE => IN_USE,
        ERROR_NOT_READY | ERROR_CRC | ERROR_IO_DEVICE | ERROR_DEV_NOT_EXIST | ERROR_FILE_CORRUPT => DRIVE,
        ERROR_BAD_NETPATH | ERROR_BAD_NET_NAME | ERROR_NETNAME_DELETED | ERROR_UNEXP_NET_ERR
            | ERROR_SEM_TIMEOUT => NETWORK,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_have_words_and_other_texts_stay() {
        #[cfg(unix)]
        let full = crate::libc::ENOSPC;
        #[cfg(windows)]
        let full = winapi::shared::winerror::ERROR_DISK_FULL as i32;
        for (error, task, words) in [
            (io::Error::from_raw_os_error(full), Task::Write, "the drive is full"),
            (ErrorKind::PermissionDenied.into(), Task::Write, "no permission to write here"),
            (ErrorKind::PermissionDenied.into(), Task::Read, "no permission to read this"),
            #[cfg(unix)]
            (io::Error::from_raw_os_error(crate::libc::EINVAL), Task::Write, NAME),
            #[cfg(windows)]
            (io::Error::from_raw_os_error(winapi::shared::winerror::ERROR_INVALID_NAME as i32), Task::Write, NAME),
            (io::Error::new(ErrorKind::PermissionDenied, "a text"), Task::Write, "a text"),
        ] {
            assert_eq!(explain(&error.into(), task), words);
        }
        assert_eq!(explain(&anyhow::anyhow!("another text"), Task::Read), "another text");
        #[cfg(windows)]
        {
            let parameter = io::Error::from_raw_os_error(winapi::shared::winerror::ERROR_INVALID_PARAMETER as i32);
            assert!(!is_refused_name(&parameter));
            assert!(explain(&parameter.into(), Task::Write).ends_with("(os error 87)"));
        }
    }
}
