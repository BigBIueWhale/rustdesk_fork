use super::{filetime_to_system_time, FLAGS_FD_ATTRIBUTES, FLAGS_FD_LAST_WRITE, FLAGS_FD_UNIX_MODE};
use crate::{copied_files::MAX_LONG_PATH_UNITS, CliprdrError};
use hbb_common::{
    bytes::{Buf, Bytes},
    path_style::{storable_paths, PathStyle},
};
use serde_derive::{Deserialize, Serialize};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

#[cfg(target_os = "linux")]
pub type Inode = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileType {
    File,
    Directory,
    // todo: support symlink
    Symlink,
}

/// read only permission
pub const PERM_READ: u16 = 0o444;
/// read and write permission
pub const PERM_RW: u16 = 0o644;
/// only self can read and readonly
pub const PERM_SELF_RO: u16 = 0o400;
/// rwx
pub const PERM_RWX: u16 = 0o755;
#[allow(dead_code)]
/// max length of file name
pub const MAX_NAME_LEN: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDescription {
    pub conn_id: i32,
    pub name: PathBuf,
    pub kind: FileType,
    pub atime: SystemTime,
    pub last_modified: SystemTime,
    pub last_metadata_changed: SystemTime,
    pub creation_time: SystemTime,
    pub size: u64,
    pub perm: u16,
}

impl FileDescription {
    fn parse_file_descriptor(
        bytes: &mut Bytes,
        conn_id: i32,
    ) -> Result<(FileDescription, bool), CliprdrError> {
        let flags = bytes.get_u32_le();
        // skip reserved 32 bytes
        bytes.advance(32);
        let attributes = bytes.get_u32_le();

        // in original specification, this is 16 bytes reserved
        // we use the last 4 bytes to store the file mode
        // skip reserved 12 bytes
        bytes.advance(12);
        let perm = bytes.get_u32_le() as u16;

        // last write time from 1601-01-01 00:00:00, in 100ns
        let last_write_time = bytes.get_u64_le();
        // file size
        let file_size_high = bytes.get_u32_le();
        let file_size_low = bytes.get_u32_le();
        // utf16 file name, double \0 terminated, in 520 bytes block
        // read with another pointer, and advance the main pointer
        let block = bytes.clone();
        bytes.advance(520);

        let block = &block[..520];
        let units: Vec<u16> = block
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        // Half of a surrogate pair is replaced like any other character that has no meaning.
        let name = String::from_utf16_lossy(&units);

        let from_unix = flags & FLAGS_FD_UNIX_MODE != 0;

        let valid_attributes = flags & FLAGS_FD_ATTRIBUTES != 0;
        if !valid_attributes {
            return Err(CliprdrError::InvalidRequest {
                description: "file description must have valid attributes".to_string(),
            });
        }

        // todo: check normal, hidden, system, readonly, archive...
        let directory = attributes & 0x10 != 0;
        let normal = attributes == 0x80;
        let hidden = attributes & 0x02 != 0;
        let readonly = attributes & 0x01 != 0;

        let perm = if from_unix {
            // Only the rights. The type comes from the attributes: the bits of a link or a device beside it would
            // make another type of it, and no pasted program runs as somebody else.
            perm & 0o777
        } else if normal {
            PERM_RWX
        } else if readonly {
            PERM_READ
        } else if hidden {
            PERM_SELF_RO
        } else if directory {
            PERM_RWX
        } else {
            PERM_RW
        };

        let kind = if directory {
            FileType::Directory
        } else {
            FileType::File
        };

        // to-do: use `let valid_size = flags & FLAGS_FD_SIZE != 0;`
        // We use `true` to for compatibility with Windows.
        // let valid_size = flags & FLAGS_FD_SIZE != 0;
        let valid_size = true;
        let size = if valid_size {
            ((file_size_high as u64) << 32) + file_size_low as u64
        } else {
            0
        };

        let valid_write_time = flags & FLAGS_FD_LAST_WRITE != 0;
        let last_modified = if valid_write_time {
            filetime_to_system_time(last_write_time).ok_or_else(|| CliprdrError::InvalidRequest {
                description: "file descriptor timestamp is outside the supported system time range".to_string(),
            })?
        } else {
            SystemTime::UNIX_EPOCH
        };

        let name = path_of(name, from_unix);

        let desc = FileDescription {
            conn_id,
            name,
            kind,
            atime: last_modified,
            last_modified,
            last_metadata_changed: last_modified,
            creation_time: last_modified,
            size,
            perm,
        };

        Ok((desc, from_unix))
    }

    /// parse file descriptions from a format data response PDU
    /// which containing a CSPTR_FILEDESCRIPTORW indicated format data
    pub fn parse_file_descriptors(
        file_descriptor_pdu: Vec<u8>,
        conn_id: i32,
    ) -> Result<Vec<Self>, CliprdrError> {
        let mut data = Bytes::from(file_descriptor_pdu);
        if data.remaining() < 4 {
            return Err(CliprdrError::InvalidRequest {
                description: "file descriptor request with infficient length".to_string(),
            });
        }

        let count = data.get_u32_le() as usize;
        if data.remaining() == 0 && count == 0 {
            return Ok(Vec::new());
        }

        // The count is the peer's. What has arrived limits it, and so the allocation below.
        let invalid = || CliprdrError::InvalidRequest {
            description: "file descriptor request with invalid length".to_string(),
        };
        if count.checked_mul(592).map_or(true, |length| length > data.remaining()) { return Err(invalid()); }

        let mut files = Vec::with_capacity(count);
        for _ in 0..count { files.push(Self::parse_file_descriptor(&mut data, conn_id)?); }
        // See `write_long_paths`.
        if data.has_remaining() {
            if data.remaining() < 4 { return Err(invalid()); }
            for _ in 0..data.get_u32_le() {
                if data.remaining() < 8 { return Err(invalid()); }
                let (index, length) = (data.get_u32_le() as usize, data.get_u32_le() as usize);
                if length > MAX_LONG_PATH_UNITS || length * 2 > data.remaining() { return Err(invalid()); }
                let units: Vec<u16> = (0..length).map(|_| data.get_u16_le()).collect();
                let (file, from_unix) = files.get_mut(index).ok_or_else(invalid)?;
                file.name = path_of(String::from_utf16_lossy(&units), *from_unix);
            }
            if data.has_remaining() { return Err(invalid()); }
        }
        Ok(files.into_iter().map(|(file, _)| file).collect())
    }

    /// Rejects names that try to leave the paste target directory (absolute, parent/current-dir or NUL),
    /// and gives the others one that this system can store. Windows counts characters,
    /// so its names in many scripts are longer than Linux allows.
    pub fn sanitize_relative_names(mut files: Vec<Self>) -> Result<Vec<Self>, CliprdrError> {
        let mut names = Vec::with_capacity(files.len());
        for file in &files {
            let name = Self::normalize_relative_name(&file.name)?;
            names.push(name.to_string_lossy().into_owned());
        }
        let adapted = storable_paths(
            names.iter().map(String::as_str),
            PathStyle::Unix,
            PathStyle::Unix,
        )
        .map_err(|error| CliprdrError::InvalidRequest {
            description: error.to_string(),
        })?;
        let names = adapted.map_or(names, |(adapted, _)| adapted);
        for (file, name) in files.iter_mut().zip(names) {
            file.name = PathBuf::from(name);
        }
        Ok(files)
    }

    pub fn normalize_relative_name(name: &Path) -> Result<PathBuf, CliprdrError> {
        let mut normalized = PathBuf::new();
        let mut parts = 0usize;

        for component in name.components() {
            match component {
                Component::Normal(part) => {
                    let bytes = part.as_bytes();
                    if bytes.is_empty() {
                        return Err(unsafe_name_error(name, "empty path component"));
                    }
                    if bytes.contains(&0) {
                        return Err(unsafe_name_error(name, "embedded NUL byte"));
                    }
                    normalized.push(part);
                    parts += 1;
                }
                Component::CurDir => {
                    return Err(unsafe_name_error(name, "current-directory component"));
                }
                Component::ParentDir => {
                    return Err(unsafe_name_error(name, "parent-directory component"));
                }
                Component::RootDir => {
                    return Err(unsafe_name_error(name, "absolute path component"));
                }
                _ => {
                    return Err(unsafe_name_error(name, "unsupported path prefix"));
                }
            }
        }

        if parts == 0 {
            return Err(unsafe_name_error(name, "empty relative path"));
        }

        Ok(normalized)
    }
}

/// Unix separates the names with a slash, and a backslash is a character of a name there.
fn path_of(name: String, from_unix: bool) -> PathBuf {
    PathBuf::from(if from_unix { name } else { name.replace('\\', "/") })
}

fn unsafe_name_error(name: &Path, reason: &str) -> CliprdrError {
    CliprdrError::InvalidRequest {
        description: format!(
            "unsafe peer file descriptor path {:?}: {}",
            name.to_string_lossy(),
            reason
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::FileDescription;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    fn descriptor_time(ticks: u64, valid: bool) -> SystemTime {
        let mut pdu = vec![0; 4 + 592];
        pdu[..4].copy_from_slice(&1u32.to_le_bytes());
        let flags: u32 = if valid { 0x24 } else { 0x04 };
        pdu[4..8].copy_from_slice(&flags.to_le_bytes());
        pdu[40..44].copy_from_slice(&0x80u32.to_le_bytes());
        pdu[60..68].copy_from_slice(&ticks.to_le_bytes());
        pdu[76..78].copy_from_slice(&u16::from(b'a').to_le_bytes());
        let files = FileDescription::parse_file_descriptors(pdu, 71).expect("valid descriptor");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].conn_id, 71);
        assert_eq!(files[0].name, PathBuf::from("a"));
        files[0].last_modified
    }

    #[test]
    fn filetime_unix_epoch_matches_known_wire_value() {
        assert_eq!(descriptor_time(116_444_736_000_000_000, true), SystemTime::UNIX_EPOCH);
        assert_eq!(descriptor_time(125_911_584_000_000_000, true),
            SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800));
    }

    #[test]
    fn filetime_before_unix_epoch_is_preserved() {
        assert_eq!(descriptor_time(94_354_848_000_000_000, true),
            SystemTime::UNIX_EPOCH - Duration::from_secs(2_208_988_800));
        assert_eq!(descriptor_time(0, true),
            SystemTime::UNIX_EPOCH - Duration::from_secs(11_644_473_600));
    }

    #[test]
    fn filetime_large_wire_value_does_not_overflow() {
        assert_eq!(descriptor_time(u64::MAX, true),
            SystemTime::UNIX_EPOCH + Duration::new(1_833_029_933_770, 955_161_500));
    }

    #[test]
    fn filetime_unflagged_time_is_ignored() {
        for ticks in [0, 116_444_736_000_000_000, u64::MAX] {
            assert_eq!(descriptor_time(ticks, false), SystemTime::UNIX_EPOCH);
        }
    }

    #[test]
    fn relative_name_sanitizer_rejects_escape_paths() {
        let rejected = [
            "",
            ".",
            "../escape",
            "safe/../escape",
            "/absolute",
            "bad\0name",
        ];

        for name in rejected {
            assert!(
                FileDescription::normalize_relative_name(Path::new(name)).is_err(),
                "expected {name:?} to be rejected"
            );
        }

        assert_eq!(
            FileDescription::normalize_relative_name(Path::new("safe/sub/file.txt"))
                .expect("safe relative path"),
            PathBuf::from("safe/sub/file.txt")
        );
        assert_eq!(
            FileDescription::normalize_relative_name(Path::new("logs/12:30.txt"))
                .expect("a colon is valid in a Unix file name"),
            PathBuf::from("logs/12:30.txt")
        );
    }

    #[test]
    fn a_pasted_file_has_rights_and_no_other_mode() {
        use super::{FileType, FLAGS_FD_ATTRIBUTES, FLAGS_FD_UNIX_MODE};
        let paste = |attributes: u32, mode: u32| {
            let mut pdu = vec![0; 4 + 592];
            pdu[0] = 1;
            pdu[4..8].copy_from_slice(&(FLAGS_FD_ATTRIBUTES | FLAGS_FD_UNIX_MODE).to_le_bytes());
            pdu[40..44].copy_from_slice(&attributes.to_le_bytes());
            pdu[56..60].copy_from_slice(&mode.to_le_bytes());
            pdu[76] = b'a';
            let file = FileDescription::parse_file_descriptors(pdu, 71).unwrap().remove(0);
            (file.kind, file.perm)
        };
        // A plain file, a link, a block and a character device, a pipe and a socket, each with setuid, setgid and sticky.
        for kind in [0o100_000, 0o120_000, 0o060_000, 0o020_000, 0o010_000, 0o140_000] {
            assert_eq!(paste(0x80, kind | 0o7755), (FileType::File, 0o755), "{kind:o}");
        }
        assert_eq!(paste(0x10, 0o041_777), (FileType::Directory, 0o777));
        for rights in [0o644, 0o400, 0o754, 0] {
            assert_eq!(paste(0x80, 0o100_000 | rights), (FileType::File, rights as u16));
        }
    }

    #[test]
    fn a_backslash_separates_only_the_names_of_windows() {
        let paste = |flags: u32, name: &[u16]| {
            let mut pdu = vec![0; 4 + 592];
            pdu[0] = 1;
            pdu[4..8].copy_from_slice(&flags.to_le_bytes());
            for (unit, slot) in name.iter().zip(pdu[76..].chunks_exact_mut(2)) {
                slot.copy_from_slice(&unit.to_le_bytes());
            }
            FileDescription::parse_file_descriptors(pdu, 71)
                .and_then(FileDescription::sanitize_relative_names)
                .map(|files| files[0].name.clone())
        };
        let units = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        const WINDOWS: u32 = super::FLAGS_FD_ATTRIBUTES;
        const UNIX: u32 = WINDOWS | super::FLAGS_FD_UNIX_MODE;
        assert_eq!(paste(WINDOWS, &units("a\\b\\c")).unwrap(), Path::new("a/b/c"));
        for name in ["a\\b", "a\\b/c\\d", "\\", "..\\up", "12:30", "CON", "end.", "end ", "a\nb\u{1}"] {
            assert_eq!(paste(UNIX, &units(name)).unwrap(), Path::new(name), "{name:?}");
        }
        // One name without a meaning does not end the paste of all the others.
        assert_eq!(paste(WINDOWS, &[u16::from(b'a'), 0xd800]).unwrap(), Path::new("a\u{fffd}"));
        for name in ["..\\up", "a\\..\\..\\up", "\\up", ""] { assert!(paste(WINDOWS, &units(name)).is_err(), "{name:?}"); }
        for name in ["../up", "a\\/../../up", "/up", ""] { assert!(paste(UNIX, &units(name)).is_err(), "{name:?}"); }
    }
}
