use super::{system_time_to_filetime, BLOCK_SIZE};
use crate::{
    platform::unix::{
        FLAGS_FD_ATTRIBUTES, FLAGS_FD_LAST_WRITE, FLAGS_FD_PROGRESSUI, FLAGS_FD_SIZE,
        FLAGS_FD_UNIX_MODE,
    },
    CliprdrError, LeftOut,
};
use hbb_common::{
    bytes::{BufMut, BytesMut},
    fs::{explain_io, Links, Task},
    libc, log,
};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader, Read, Seek},
    os::unix::prelude::PermissionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};
use utf16string::WString;

/// How long the path of a pasted file can be in UTF-16. Windows has given the format, and so this limit, for
/// the paste between all systems.
const MAX_PATH_UNITS: usize = 259;
const PATH_TOO_LONG: &str = "its path is too long for a paste, but not for the file transfer";

#[derive(Debug)]
pub(super) struct LocalFile {
    pub relative_root: PathBuf,
    pub path: PathBuf,

    pub handle: Option<BufReader<File>>,
    pub offset: AtomicU64,

    pub name: String,
    pub size: u64,
    pub last_write_time: SystemTime,
    pub is_dir: bool,
    pub perm: u32,
    pub read_only: bool,
    pub hidden: bool,
    pub system: bool,
    pub archive: bool,
    pub normal: bool,
}

impl LocalFile {
    pub(super) fn new(relative_root: &Path, path: &Path, mt: &std::fs::Metadata) -> std::io::Result<Self> {
        let size = mt.len();
        let is_dir = mt.is_dir();
        let read_only = mt.permissions().readonly();
        let system = false;
        let hidden = path.to_string_lossy().starts_with('.');
        let archive = false;
        let normal = !(is_dir || read_only || system || hidden || archive);
        let last_write_time = mt.modified()?;

        let perm = mt.permissions().mode();

        let name = path
            .display()
            .to_string()
            .trim_start_matches('/')
            .replace('/', "\\");

        // NOTE: open files lazily
        let handle = None;
        let offset = AtomicU64::new(0);

        Ok(Self {
            name,
            relative_root: relative_root.to_path_buf(),
            path: path.to_path_buf(),
            handle,
            offset,
            size,
            last_write_time,
            is_dir,
            read_only,
            system,
            hidden,
            perm,
            archive,
            normal,
        })
    }
    pub fn as_bin(&self) -> Result<Vec<u8>, CliprdrError> {
        let mut buf = BytesMut::with_capacity(592);

        let read_only_flag = if self.read_only { 0x1 } else { 0 };
        let hidden_flag = if self.hidden { 0x2 } else { 0 };
        let system_flag = if self.system { 0x4 } else { 0 };
        let directory_flag = if self.is_dir { 0x10 } else { 0 };
        let archive_flag = if self.archive { 0x20 } else { 0 };
        let normal_flag = if self.normal { 0x80 } else { 0 };

        let file_attributes: u32 = read_only_flag
            | hidden_flag
            | system_flag
            | directory_flag
            | archive_flag
            | normal_flag;

        let win32_time = system_time_to_filetime(self.last_write_time).ok_or_else(|| {
            CliprdrError::InvalidRequest {
                description: "file modification time is outside the FILETIME range".to_string(),
            }
        })?;

        let size_high = (self.size >> 32) as u32;
        let size_low = (self.size & (u32::MAX as u64)) as u32;

        let path = self
            .path
            .strip_prefix(&self.relative_root)
            .unwrap_or(&self.path)
            .to_string_lossy()
            .into_owned();

        let wstr: WString<utf16string::LE> = WString::from(&path);
        let name = wstr.as_bytes();

        log::trace!(
            "put file to list: name_len {}, name {}",
            name.len(),
            &self.name
        );

        let flags = FLAGS_FD_SIZE
            | FLAGS_FD_LAST_WRITE
            | FLAGS_FD_ATTRIBUTES
            | FLAGS_FD_PROGRESSUI
            | FLAGS_FD_UNIX_MODE;

        // flags, 4 bytes
        buf.put_u32_le(flags);
        // 32 bytes reserved
        buf.put(&[0u8; 32][..]);
        // file attributes, 4 bytes
        buf.put_u32_le(file_attributes);

        // NOTE: this is not used in windows
        // in the specification, this is 16 bytes reserved
        // lets use the last 4 bytes to store the file mode
        //
        // 12 bytes reserved
        buf.put(&[0u8; 12][..]);
        // file permissions, 4 bytes
        buf.put_u32_le(self.perm);

        // last write time, 8 bytes
        buf.put_u64_le(win32_time);
        // file size (high)
        buf.put_u32_le(size_high);
        // file size (low)
        buf.put_u32_le(size_low);
        // The field has a fixed size, and the name in it ends with a zero.
        if name.len() > MAX_PATH_UNITS * 2 {
            return Err(CliprdrError::InvalidRequest { description: PATH_TOO_LONG.to_owned() });
        }
        buf.put(name);
        buf.put(&vec![0u8; 520 - name.len()][..]);

        Ok(buf.to_vec())
    }

    #[inline]
    pub fn load_handle(&mut self) -> Result<(), CliprdrError> {
        if !self.is_dir && self.handle.is_none() {
            let handle = std::fs::File::open(&self.path).map_err(|e| CliprdrError::FileError {
                path: self.path.to_string_lossy().to_string(),
                err: e,
            })?;
            let mut reader = BufReader::with_capacity(BLOCK_SIZE as usize * 2, handle);
            reader.fill_buf().map_err(|e| CliprdrError::FileError {
                path: self.path.to_string_lossy().to_string(),
                err: e,
            })?;
            self.handle = Some(reader);
        };
        Ok(())
    }

    pub fn read_exact_at(&mut self, buf: &mut [u8], offset: u64) -> Result<(), CliprdrError> {
        self.load_handle()?;

        let Some(handle) = self.handle.as_mut() else {
            return Err(CliprdrError::FileError {
                path: self.path.to_string_lossy().to_string(),
                err: std::io::Error::new(std::io::ErrorKind::NotFound, "file handle not found"),
            });
        };

        if offset != self.offset.load(Ordering::Relaxed) {
            handle
                .seek(std::io::SeekFrom::Start(offset))
                .map_err(|e| CliprdrError::FileError {
                    path: self.path.to_string_lossy().to_string(),
                    err: e,
                })?;
        }
        handle
            .read_exact(buf)
            .map_err(|e| CliprdrError::FileError {
                path: self.path.to_string_lossy().to_string(),
                err: e,
            })?;
        let new_offset = offset + (buf.len() as u64);
        self.offset.store(new_offset, Ordering::Relaxed);

        // gc file handle
        if new_offset >= self.size {
            self.offset.store(0, Ordering::Relaxed);
            self.handle = None;
        }

        Ok(())
    }
}

/// The copied files, and folders with all that is in them. What cannot be pasted is left out, because one
/// locked folder must not keep all the others from being pasted.
pub(super) fn construct_file_list(paths: &[PathBuf]) -> Result<(Vec<LocalFile>, LeftOut), CliprdrError> {
    let relative_root = paths
        .first()
        .ok_or(CliprdrError::InvalidRequest {
            description: "empty file list".to_string(),
        })?
        .parent()
        .ok_or(CliprdrError::InvalidRequest {
            description: "empty parent".to_string(),
        })?;
    let mut listing = Listing {
        relative_root,
        files: Vec::new(),
        visited: HashSet::new(),
        links: Links::new(paths.iter().map(PathBuf::as_path), true),
        left_out: LeftOut::default(),
        first_error: None,
    };
    for path in paths {
        listing.add(path, true);
    }
    match listing.first_error {
        Some(error) if listing.files.is_empty() => Err(error),
        _ => Ok((listing.files, listing.left_out)),
    }
}

struct Listing<'a> {
    relative_root: &'a Path,
    files: Vec<LocalFile>,
    visited: HashSet<PathBuf>,
    links: Links,
    left_out: LeftOut,
    first_error: Option<CliprdrError>,
}

impl Listing<'_> {
    fn add(&mut self, path: &Path, is_chosen: bool) {
        if !self.visited.insert(path.to_path_buf()) {
            return;
        }
        if let Err(err) = self.try_add(path, is_chosen) {
            let name = path.strip_prefix(self.relative_root).unwrap_or(path);
            self.left_out.add(&name.to_string_lossy(), &explain_io(&err, Task::Read));
            self.first_error.get_or_insert_with(|| CliprdrError::FileError {
                path: path.to_string_lossy().to_string(),
                err,
            });
        }
    }

    fn try_add(&mut self, path: &Path, is_chosen: bool) -> std::io::Result<()> {
        let refused = |reason: &str| std::io::Error::new(std::io::ErrorKind::Other, reason);
        let is_link = !is_chosen && std::fs::symlink_metadata(path)?.file_type().is_symlink();
        let metadata = if is_link {
            let folder = path.parent().unwrap_or(self.relative_root);
            self.links.follow(folder, path).map_err(|reason| refused(&reason))?
        } else {
            std::fs::metadata(path)?
        };
        let name = path.strip_prefix(self.relative_root).unwrap_or(path);
        if name.to_string_lossy().encode_utf16().count() > MAX_PATH_UNITS {
            return Err(refused(PATH_TOO_LONG));
        }
        if metadata.is_file() {
            // Nobody is asked for a file that cannot be read when it is pasted.
            if unsafe { libc::access(cstring(path)?.as_ptr(), libc::R_OK) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            self.files.push(LocalFile::new(self.relative_root, path, &metadata)?);
            return Ok(());
        }
        if !metadata.is_dir() {
            // Reading a pipe would wait for somebody who writes to it.
            return Err(refused("it is a device, a pipe or a socket"));
        }
        if path.file_name().is_none() {
            return Err(refused("a whole file system has no name"));
        }
        let entries = std::fs::read_dir(path)?;
        self.files.push(LocalFile::new(self.relative_root, path, &metadata)?);
        for entry in entries.flatten() {
            self.add(&entry.path(), false);
        }
        Ok(())
    }
}

fn cstring(path: &Path) -> std::io::Result<std::ffi::CString> {
    Ok(std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))?)
}

#[cfg(test)]
mod file_list_test {
    use std::{path::PathBuf, sync::atomic::AtomicU64};

    use hbb_common::bytes::{BufMut, BytesMut};

    use crate::{
        platform::unix::filetype::FileDescription,
        CliprdrError,
    };

    use super::LocalFile;

    #[inline]
    fn generate_tree(prefix: &str) -> Vec<LocalFile> {
        // generate a tree of local files, no handles
        // - /
        // |- a.txt
        // |- b
        //    |- c.txt
        #[inline]
        fn generate_file(path: &str, name: &str, is_dir: bool) -> LocalFile {
            LocalFile {
                relative_root: PathBuf::from("."),
                path: PathBuf::from(path),
                handle: None,
                name: name.to_string(),
                size: 0,
                offset: AtomicU64::new(0),
                last_write_time: std::time::SystemTime::UNIX_EPOCH,
                read_only: false,
                is_dir,
                perm: 0o754,
                hidden: false,
                system: false,
                archive: false,
                normal: false,
            }
        }

        let p = prefix;

        let (r_path, a_path, b_path, c_path) = if !prefix.is_empty() {
            (
                p.to_string(),
                format!("{}/a.txt", p),
                format!("{}/b", p),
                format!("{}/b/c.txt", p),
            )
        } else {
            (
                ".".to_string(),
                "a.txt".to_string(),
                "b".to_string(),
                "b/c.txt".to_string(),
            )
        };

        let root = generate_file(&r_path, ".", true);
        let a = generate_file(&a_path, "a.txt", false);
        let b = generate_file(&b_path, "b", true);
        let c = generate_file(&c_path, "c.txt", false);

        vec![root, a, b, c]
    }

    fn as_bin_parse_test(prefix: &str) -> Result<(), CliprdrError> {
        let tree = generate_tree(prefix);
        let mut pdu = BytesMut::with_capacity(4 + 592 * tree.len());
        pdu.put_u32_le(tree.len() as u32);
        for file in tree {
            pdu.put(file.as_bin()?.as_slice());
        }

        let parsed = FileDescription::parse_file_descriptors(pdu.to_vec(), 0)?;
        assert_eq!(parsed.len(), 4);

        if !prefix.is_empty() {
            assert_eq!(parsed[0].name.to_str().unwrap(), format!("{}", prefix));
            assert_eq!(
                parsed[1].name.to_str().unwrap(),
                format!("{}/a.txt", prefix)
            );
            assert_eq!(parsed[2].name.to_str().unwrap(), format!("{}/b", prefix));
            assert_eq!(
                parsed[3].name.to_str().unwrap(),
                format!("{}/b/c.txt", prefix)
            );
        } else {
            // The root descriptor name is relative to `relative_root`; when
            // path == relative_root, the FILEDESCRIPTOR name field is empty.
            assert_eq!(parsed[0].name.to_str().unwrap(), "");
            assert_eq!(parsed[1].name.to_str().unwrap(), "a.txt");
            assert_eq!(parsed[2].name.to_str().unwrap(), "b");
            assert_eq!(parsed[3].name.to_str().unwrap(), "b/c.txt");
        }

        assert!(parsed[0].perm & 0o777 == 0o754);
        assert!(parsed[1].perm & 0o777 == 0o754);
        assert!(parsed[2].perm & 0o777 == 0o754);
        assert!(parsed[3].perm & 0o777 == 0o754);

        Ok(())
    }

    #[test]
    fn test_parse_file_descriptors() -> Result<(), CliprdrError> {
        as_bin_parse_test("")?;
        as_bin_parse_test("/")?;
        as_bin_parse_test("test")?;
        as_bin_parse_test("/test")?;
        Ok(())
    }

    fn encoded_time(time: std::time::SystemTime) -> Result<u64, CliprdrError> {
        let mut file = generate_tree("").remove(1);
        file.last_write_time = time;
        let bytes = file.as_bin()?;
        assert_eq!(bytes.len(), 592);
        assert_ne!(u32::from_le_bytes(bytes[..4].try_into().unwrap()) & 0x20, 0);
        Ok(u64::from_le_bytes(bytes[56..64].try_into().unwrap()))
    }

    #[test]
    fn filetime_unix_epoch_is_encoded_exactly() {
        assert_eq!(encoded_time(std::time::SystemTime::UNIX_EPOCH).unwrap(),
            116_444_736_000_000_000);
    }

    #[test]
    fn filetime_before_unix_epoch_is_encoded() {
        use std::time::{Duration, SystemTime};
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH - Duration::from_secs(2_208_988_800)).unwrap(),
            94_354_848_000_000_000);
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH - Duration::from_secs(11_644_473_600)).unwrap(), 0);
    }

    #[test]
    fn filetime_sub_tick_precision_is_truncated() {
        use std::time::{Duration, SystemTime};
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH + Duration::new(1, 123_456_789)).unwrap(),
            116_444_736_011_234_567);
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH - Duration::from_nanos(1)).unwrap(),
            116_444_735_999_999_999);
    }

    #[test]
    fn filetime_large_local_time_is_encoded() {
        use std::time::{Duration, SystemTime};
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH + Duration::from_secs(32_503_680_000)).unwrap(),
            441_481_536_000_000_000);
        assert_eq!(encoded_time(SystemTime::UNIX_EPOCH + Duration::new(1_833_029_933_770, 955_161_500)).unwrap(),
            u64::MAX);
    }

    #[test]
    fn filetime_out_of_range_local_time_is_refused() {
        use std::time::{Duration, SystemTime};
        assert!(encoded_time(SystemTime::UNIX_EPOCH - Duration::new(11_644_473_600, 1)).is_err());
        assert!(encoded_time(SystemTime::UNIX_EPOCH + Duration::new(1_833_029_933_770, 955_161_600)).is_err());
    }

    #[test]
    fn what_cannot_be_read_is_left_out() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = std::env::temp_dir().join(format!("copied-{}-{:016x}", std::process::id(), rand::random::<u64>()));
        let home = root.join("home");
        std::fs::create_dir_all(home.join("locked")).unwrap();
        std::fs::create_dir_all(home.join("open/empty")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        for file in ["home/a.txt", "home/locked/b.txt", "home/open/c.txt", "elsewhere/d.txt"] {
            std::fs::write(root.join(file), file).unwrap();
        }
        symlink("/nowhere", home.join("dangling")).unwrap();
        symlink("/", home.join("system")).unwrap();
        symlink("..", home.join("open/back")).unwrap();
        symlink("../elsewhere", home.join("linked")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(home.join("pipe")).status().unwrap().success());
        let lock = |mode| std::fs::set_permissions(home.join("locked"), PermissionsExt::from_mode(mode)).unwrap();
        lock(0o000);

        symlink("open", home.join("open again")).unwrap();
        // The longest path that can be pasted, and a longer one.
        let deep = home.join(["d".repeat(100), "e".repeat(100)].join("/"));
        std::fs::create_dir_all(&deep).unwrap();
        for length in [259, 260] { std::fs::write(deep.join("f".repeat(length - "home".len() - 203)), b"").unwrap(); }
        std::fs::write(home.join("secret"), b"").unwrap();
        std::fs::set_permissions(home.join("secret"), PermissionsExt::from_mode(0)).unwrap();
        let list = |paths: &[PathBuf]| super::construct_file_list(paths).map(|(files, left_out)| {
            for file in &files { assert_eq!(file.as_bin().unwrap().len(), 592); }
            let mut names: Vec<_> = files.iter()
                .map(|file| file.path.strip_prefix(&root).unwrap().to_str().unwrap().to_owned())
                .filter(|name| !name.contains("ddd")).collect();
            names.sort();
            (names, left_out.to_string(), files.len())
        });
        let whole = list(&[home.clone()]);
        let others = list(&["dangling", "locked", "a.txt"].map(|name| home.join(name)));
        let nothing = list(&["dangling", "locked"].map(|name| home.join(name)));
        lock(0o700);
        std::fs::remove_dir_all(&root).unwrap();

        let (names, left_out, count) = whole.unwrap();
        assert_eq!(names, ["home", "home/a.txt", "home/linked", "home/linked/d.txt", "home/open",
            "home/open/c.txt", "home/open/empty"]);
        // Two folders and the file with the longest path.
        assert_eq!(count, names.len() + 3);
        // Links that lead nowhere, up twice and to a copied folder, a pipe, a locked folder and file, a long path.
        assert!(left_out.starts_with("8 of the copied files and folders cannot be pasted: ") && left_out.ends_with(" and 5 more"),
            "{left_out}");
        let (names, left_out, _) = others.unwrap();
        assert_eq!((names, left_out.as_str()), (vec!["home/a.txt".to_owned()], "2 of the copied files and folders cannot be pasted: \
            dangling (it no longer exists), locked (no permission to read this)"));
        assert!(nothing.is_err());
    }

    #[test]
    fn a_list_may_be_long_but_must_be_there() {
        let file = &generate_tree("")[1];
        let descriptor = file.as_bin().unwrap();
        // A copied source tree easily has this many.
        const FILES: usize = 60_000;
        let mut pdu = BytesMut::with_capacity(4 + FILES * descriptor.len());
        pdu.put_u32_le(FILES as u32);
        for _ in 0..FILES {
            pdu.put(descriptor.as_slice());
        }
        let files = FileDescription::parse_file_descriptors(pdu.to_vec(), 0).unwrap();
        assert_eq!(files.len(), FILES);

        for count in [FILES as u32 - 1, FILES as u32 + 1, u32::MAX, 0] {
            pdu[..4].copy_from_slice(&count.to_le_bytes());
            assert!(FileDescription::parse_file_descriptors(pdu.to_vec(), 0).is_err());
        }
    }
}
