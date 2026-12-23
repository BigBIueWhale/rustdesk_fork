use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{Mutex, RwLock, RwLockWriteGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use rand::Rng;
use serde as de;
use serde_derive::{Deserialize, Serialize};
use serde_json;
use sodiumoxide::{base64, crypto::auth::hmacsha256};
use tokio::sync::watch;

#[cfg(target_os = "linux")]
mod former_passwords;
mod permanent_password;
mod last_password;
mod beside;
mod memory;
pub use beside::{
    delete_settings_beside, finish_settings_beside, keep_settings_beside, leave_settings_beside, look_beside,
    settings_beside, SettingsBeside,
};
pub use memory::{keep_nothing, keeps_nothing};
mod proxy_settings;
mod system_password;
pub use proxy_settings::{choose_proxy, chosen_proxy, is_behind_proxy, ProxySettings};
pub use system_password::check_system_password;

#[cfg(target_os = "linux")]
mod linux_directory;

#[cfg(test)]
use permanent_password::compute_permanent_password_h1;
use permanent_password::{
    decode_permanent_password_h1_from_hashed_storage, decrypt_permanent_password_prs_storage,
    decrypt_permanent_password_storage, derive_permanent_password_storages,
    DEFAULT_SALT_LEN, PERMANENT_PASSWORD_H1_LEN,
};
pub use permanent_password::{
    decode_permanent_password_h1_from_storage, derive_cpace_prs, ENCRYPT_MAX_LEN,
};

use crate::{
    log,
    public_port::Family,
    password_security::{
        decrypt_str_or_original, decrypt_vec_or_original, encrypt_str_or_original,
        encrypt_vec_or_original, PASSWORD_ENC_VERSION,
    },
};

pub const CONNECT_TIMEOUT: u64 = 18_000;
pub const READ_TIMEOUT: u64 = 18_000;
pub const COMPRESS_LEVEL: i32 = 3;
pub const MAX_OWNED_PORT_FORWARD_MAPPINGS: usize = 32;

#[cfg(target_os = "macos")]
lazy_static::lazy_static! {
    pub static ref ORG: RwLock<String> = RwLock::new("com.carriez".to_owned());
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Debug, Eq, PartialEq)]
struct MacosServiceOwnedConfigRoot {
    home: PathBuf,
    path: PathBuf,
    log_path: PathBuf,
}

#[cfg(target_os = "macos")]
static MACOS_SERVICE_OWNED_CONFIG_ROOT: OnceLock<MacosServiceOwnedConfigRoot> = OnceLock::new();

#[cfg(any(target_os = "macos", test))]
fn macos_service_owned_config_root_from(
    home: &Path,
    organization: &str,
    app_name: &str,
) -> Result<MacosServiceOwnedConfigRoot> {
    if !home.is_absolute()
        || !home.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return Err(anyhow!("invalid macOS service-owned home directory"));
    }
    let identity_component_is_valid = |value: &str| {
        let mut components = Path::new(value).components();
        !value.is_empty()
            && !value
                .chars()
                .any(|character| character.is_control() || matches!(character, '/' | '\\'))
            && matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none()
    };
    if !identity_component_is_valid(organization) || !identity_component_is_valid(app_name) {
        return Err(anyhow!("invalid macOS service-owned config identity"));
    }

    // Match directories-next 2.0's macOS project-name mapping while replacing
    // its ambient HOME base with the effective principal's passwd-owned home.
    let project_name = format!(
        "{}.{}",
        organization.replace(' ', "-"),
        app_name.replace(' ', "-")
    );
    let mut components = Path::new(&project_name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(anyhow!("invalid macOS service-owned config project name"));
    }

    Ok(MacosServiceOwnedConfigRoot {
        home: home.to_path_buf(),
        path: home
            .join("Library")
            .join("Application Support")
            .join(project_name),
        log_path: home.join("Library").join("Logs").join(app_name),
    })
}

#[cfg(target_os = "macos")]
fn macos_service_owned_config_root() -> Option<&'static MacosServiceOwnedConfigRoot> {
    MACOS_SERVICE_OWNED_CONFIG_ROOT.get()
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, Eq, PartialEq)]
struct LinuxServiceOwnedConfigRoot {
    home: PathBuf,
    path: PathBuf,
}

#[cfg(target_os = "linux")]
static LINUX_SERVICE_OWNED_CONFIG_ROOT: OnceLock<LinuxServiceOwnedConfigRoot> = OnceLock::new();

#[cfg(target_os = "linux")]
fn linux_service_owned_config_root_from(home: &Path, app_name: &str) -> Result<PathBuf> {
    if !home.is_absolute()
        || !home.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return Err(anyhow!("invalid Linux service-owned home directory"));
    }
    if app_name.is_empty()
        || app_name
            .chars()
            .any(|value| value.is_control() || matches!(value, '/' | '\\'))
    {
        return Err(anyhow!("invalid Linux service-owned config app name"));
    }
    // Match directories-next 2.0's Linux project-name mapping while replacing
    // its ambient HOME/XDG_CONFIG_HOME base with the passwd-owned home.
    let project_name = app_name
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<String>();
    let mut components = Path::new(&project_name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(anyhow!("invalid Linux service-owned config project name"));
    }
    Ok(home.join(".config").join(project_name))
}

#[cfg(target_os = "linux")]
fn linux_service_owned_config_root() -> Option<&'static LinuxServiceOwnedConfigRoot> {
    LINUX_SERVICE_OWNED_CONFIG_ROOT.get()
}

/// The settings of this process are those of a service, which nobody else may change.
fn is_service_owned() -> bool {
    #[cfg(target_os = "linux")]
    return linux_service_owned_config_root().is_some();
    #[cfg(target_os = "macos")]
    return macos_service_owned_config_root().is_some();
    #[cfg(windows)]
    return windows_machine_config::root_path().is_some();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    return false;
}

#[cfg(any(windows, test))]
fn windows_service_owned_config_root_from(program_data: &Path, app_name: &str) -> Result<PathBuf> {
    if !program_data.is_absolute() || app_name.is_empty() {
        return Err(anyhow!("invalid Windows service-owned config root input"));
    }
    if app_name == "."
        || app_name == ".."
        || app_name.ends_with([' ', '.'])
        || app_name
            .chars()
            .any(|value| value.is_control() || r#"<>:"/\|?*"#.contains(value))
    {
        return Err(anyhow!("invalid Windows service-owned config app name"));
    }
    Ok(program_data.join(app_name).join("config"))
}

#[cfg(windows)]
mod windows_machine_config {
    use super::{
        config_temp_file_name, windows_config_acl, ConfigStoreFault, Contents, UserListing,
    };
    use anyhow::{anyhow, Result};
    use ntapi::ntioapi::{
        FileAttributeTagInformation, FileBasicInformation, FileDispositionInformation,
        FileRenameInformation, NtCreateFile, NtFlushBuffersFile, NtQueryInformationFile,
        NtSetInformationFile, FILE_ATTRIBUTE_TAG_INFORMATION, FILE_BASIC_INFORMATION, FILE_CREATE,
        FILE_DELETE_ON_CLOSE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_INFORMATION,
        FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
        FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT, FILE_WRITE_THROUGH, IO_STATUS_BLOCK,
    };
    use std::{
        collections::HashMap,
        convert::TryFrom,
        ffi::OsStr,
        fs::File,
        io::{self, Read, Write},
        mem::{size_of, zeroed},
        os::windows::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        },
        path::{Component, Path, PathBuf, Prefix},
        ptr::{copy_nonoverlapping, null_mut},
        sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
        time::Duration,
    };
    use winapi::{
        shared::{
            ntdef::{
                HANDLE, NTSTATUS, NT_SUCCESS, OBJECT_ATTRIBUTES, OBJ_CASE_INSENSITIVE, PVOID,
                UNICODE_STRING,
            },
            winerror::{ERROR_ACCESS_DENIED, ERROR_DIRECTORY, ERROR_SHARING_VIOLATION},
        },
        um::{
            fileapi::{
                CreateFileW, FlushFileBuffers, GetVolumeInformationByHandleW,
                BY_HANDLE_FILE_INFORMATION, OPEN_EXISTING,
            },
            handleapi::INVALID_HANDLE_VALUE,
            winbase::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
            winnt::{
                DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_DIRECTORY,
                FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
                FILE_ATTRIBUTE_SYSTEM, FILE_DELETE_CHILD, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
                FILE_LIST_DIRECTORY, FILE_PERSISTENT_ACLS, FILE_READ_ATTRIBUTES,
                FILE_READ_ONLY_VOLUME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, GENERIC_WRITE, READ_CONTROL, SYNCHRONIZE,
                WRITE_DAC, WRITE_OWNER,
            },
        },
    };

    const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // While a handle opened this way exists, nobody can open the object for delete access, which
    // both renaming and deleting it require.
    const SHARE_PINNED: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    const STATUS_OBJECT_NAME_NOT_FOUND: NTSTATUS = 0xC000_0034u32 as NTSTATUS;
    const STATUS_OBJECT_NAME_COLLISION: NTSTATUS = 0xC000_0035u32 as NTSTATUS;
    const STATUS_OBJECT_PATH_NOT_FOUND: NTSTATUS = 0xC000_003Au32 as NTSTATUS;
    const STATUS_ACCESS_DENIED: NTSTATUS = 0xC000_0022u32 as NTSTATUS;
    const STATUS_SHARING_VIOLATION: NTSTATUS = 0xC000_0043u32 as NTSTATUS;
    const STATUS_NOT_A_DIRECTORY: NTSTATUS = 0xC000_0103u32 as NTSTATUS;

    pub(super) struct Root {
        path: PathBuf,
        // The directory above `path`, which also holds the service's logs and recordings.
        product: OwnedHandle,
        // The directory `path` names. The durable writer may have to replace it.
        config: Mutex<Arc<OwnedHandle>>,
        durability_volume: Option<OwnedHandle>,
        write_authority: bool,
    }

    impl Root {
        fn config(&self) -> Arc<OwnedHandle> {
            let config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(&config)
        }

        fn config_name(&self) -> io::Result<Vec<u16>> {
            component_wide(self.path.file_name().unwrap_or_default())
        }

        /// Whether `path` still names the directory this process uses.
        fn is_in_place(&self) -> io::Result<bool> {
            let named = unsafe {
                nt_create_at(
                    self.product.as_raw_handle() as HANDLE,
                    &self.config_name()?,
                    FILE_READ_ATTRIBUTES,
                    SHARE_ALL,
                    FILE_OPEN,
                    0,
                    null_mut(),
                )
            };
            let named = match named {
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
                named => identity(named?.as_raw_handle() as HANDLE)?,
            };
            // A directory that was deleted while it was in use may no longer answer.
            let used = identity(self.config().as_raw_handle() as HANDLE);
            Ok(used.map_or(false, |used| used == named))
        }
    }

    /// What the durable writer remembers of the configuration.
    #[derive(Default)]
    struct Durable {
        // What it last read or stored, by path.
        files: HashMap<PathBuf, Vec<u8>>,
        // Why the directory has to make way for a new one, if it has to.
        replace: Option<&'static str>,
        // What is on disk does not count until it has been compared with `files`.
        rewrite: bool,
        // A replaced directory whose files are still to be deleted.
        former: Option<Arc<OwnedHandle>>,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct FileIdentity {
        volume: u32,
        index_high: u32,
        index_low: u32,
    }

    static ROOT: OnceLock<Root> = OnceLock::new();
    static PINNED: Mutex<Option<HashMap<PathBuf, PinnedDirectory>>> = Mutex::new(None);
    // Holding the lock is what makes a read, a store and a repair of the same file exclude each
    // other.
    static DURABLE: Mutex<Option<Durable>> = Mutex::new(None);

    fn invalid(message: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }

    fn nt_error(status: NTSTATUS) -> io::Error {
        if status == STATUS_OBJECT_NAME_NOT_FOUND || status == STATUS_OBJECT_PATH_NOT_FOUND {
            io::Error::from(io::ErrorKind::NotFound)
        } else if status == STATUS_OBJECT_NAME_COLLISION {
            io::Error::from(io::ErrorKind::AlreadyExists)
        } else if status == STATUS_ACCESS_DENIED {
            io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32)
        } else if status == STATUS_SHARING_VIOLATION {
            io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION as i32)
        } else if status == STATUS_NOT_A_DIRECTORY {
            io::Error::from_raw_os_error(ERROR_DIRECTORY as i32)
        } else {
            io::Error::new(
                io::ErrorKind::Other,
                format!("NTSTATUS 0x{:08x}", status as u32),
            )
        }
    }

    fn component_wide(value: &OsStr) -> io::Result<Vec<u16>> {
        let value = value.encode_wide().collect::<Vec<_>>();
        if value.is_empty() || value.iter().any(|value| matches!(*value, 0 | 47 | 58 | 92)) {
            return Err(invalid("invalid Windows machine-config path component"));
        }
        Ok(value)
    }

    fn decompose(path: &Path) -> io::Result<(u8, Vec<Vec<u16>>)> {
        let mut components = path.components();
        let drive = match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
                _ => return Err(invalid("machine config requires a local drive path")),
            },
            _ => return Err(invalid("machine config path is not absolute")),
        };
        if components.next() != Some(Component::RootDir) {
            return Err(invalid("machine config path is not rooted"));
        }
        let mut result = Vec::new();
        for component in components {
            match component {
                Component::Normal(value) => result.push(component_wide(value)?),
                Component::CurDir => {}
                _ => return Err(invalid("machine config path contains traversal")),
            }
        }
        Ok((drive, result))
    }

    fn open_volume_root(drive: u8) -> io::Result<OwnedHandle> {
        let path = format!(r"\\?\{}:\", drive as char);
        let access =
            FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
        let file = std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(OwnedHandle::from(file))
    }

    fn open_durability_volume(drive: u8) -> io::Result<OwnedHandle> {
        let path = format!(r"\\.\{}:", drive as char)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE,
                SHARE_ALL,
                null_mut(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
    }

    fn volume_information(handle: HANDLE) -> io::Result<(u32, u32)> {
        let mut serial = 0;
        let mut flags = 0;
        if unsafe {
            GetVolumeInformationByHandleW(
                handle,
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((serial, flags))
    }

    unsafe fn nt_create_at(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        share: u32,
        disposition: u32,
        options: u32,
        security_descriptor: PVOID,
    ) -> io::Result<OwnedHandle> {
        let name_bytes = name
            .len()
            .checked_mul(2)
            .filter(|length| *length <= u16::MAX as usize)
            .ok_or_else(|| invalid("machine config path component is too long"))?;
        let mut unicode = UNICODE_STRING {
            Length: name_bytes as u16,
            MaximumLength: name_bytes as u16,
            Buffer: name.as_ptr() as *mut u16,
        };
        let mut attributes: OBJECT_ATTRIBUTES = zeroed();
        attributes.Length = size_of::<OBJECT_ATTRIBUTES>() as u32;
        attributes.RootDirectory = parent;
        attributes.ObjectName = &mut unicode;
        attributes.Attributes = OBJ_CASE_INSENSITIVE;
        attributes.SecurityDescriptor = security_descriptor;
        let mut handle: HANDLE = null_mut();
        let mut status_block: IO_STATUS_BLOCK = zeroed();
        let status = NtCreateFile(
            &mut handle,
            desired_access,
            &mut attributes,
            &mut status_block,
            null_mut(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options | FILE_OPEN_REPARSE_POINT,
            null_mut(),
            0,
        );
        if !NT_SUCCESS(status) {
            return Err(nt_error(status));
        }
        Ok(OwnedHandle::from_raw_handle(handle as RawHandle))
    }

    unsafe fn open_at(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        disposition: u32,
        options: u32,
    ) -> io::Result<OwnedHandle> {
        open_shared_at(
            parent,
            name,
            desired_access,
            SHARE_ALL,
            disposition,
            options,
            null_mut(),
        )
    }

    unsafe fn open_shared_at(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        share: u32,
        disposition: u32,
        options: u32,
        security_descriptor: PVOID,
    ) -> io::Result<OwnedHandle> {
        let handle = nt_create_at(
            parent,
            name,
            desired_access | SYNCHRONIZE | FILE_READ_ATTRIBUTES | READ_CONTROL,
            share,
            disposition,
            options | FILE_SYNCHRONOUS_IO_NONALERT,
            security_descriptor,
        )?;
        require_ordinary(handle.as_raw_handle() as HANDLE)?;
        Ok(handle)
    }

    fn attributes(handle: HANDLE) -> io::Result<u32> {
        let mut tag: FILE_ATTRIBUTE_TAG_INFORMATION = unsafe { zeroed() };
        let mut query_status: IO_STATUS_BLOCK = unsafe { zeroed() };
        let status = unsafe {
            NtQueryInformationFile(
                handle,
                &mut query_status,
                (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFORMATION).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFORMATION>() as u32,
                FileAttributeTagInformation,
            )
        };
        if !NT_SUCCESS(status) {
            return Err(nt_error(status));
        }
        Ok(tag.FileAttributes)
    }

    fn require_ordinary(handle: HANDLE) -> io::Result<()> {
        match attributes(handle) {
            Ok(attributes) if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path component is a reparse point or could not be proven ordinary",
            )),
        }
    }

    /// Marks the configuration directory Hidden and System. Explorer offers to give an account
    /// full control of a folder it may not read, unless the folder carries both marks.
    fn hide_from_explorer(handle: HANDLE) -> io::Result<()> {
        const MARKS: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
        let current = attributes(handle)?;
        if current & MARKS == MARKS {
            return Ok(());
        }
        // Times that are zero are left as they are.
        let mut information: FILE_BASIC_INFORMATION = unsafe { zeroed() };
        information.FileAttributes = current | MARKS;
        let mut status_block: IO_STATUS_BLOCK = unsafe { zeroed() };
        let status = unsafe {
            NtSetInformationFile(
                handle,
                &mut status_block,
                (&mut information as *mut FILE_BASIC_INFORMATION).cast(),
                size_of::<FILE_BASIC_INFORMATION>() as u32,
                FileBasicInformation,
            )
        };
        if NT_SUCCESS(status) {
            Ok(())
        } else {
            Err(nt_error(status))
        }
    }

    fn directory_access(write_authority: bool) -> u32 {
        let mut access = FILE_LIST_DIRECTORY | FILE_TRAVERSE;
        if write_authority {
            access |=
                FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_WRITE_ATTRIBUTES | FILE_DELETE_CHILD;
        }
        access
    }

    /// For the directories the durable writer keeps in order.
    fn owned_directory_access() -> u32 {
        directory_access(true) | WRITE_DAC | WRITE_OWNER
    }

    fn open_directory_at(parent: HANDLE, name: &[u16], access: u32) -> io::Result<OwnedHandle> {
        unsafe {
            open_at(
                parent,
                name,
                access,
                FILE_OPEN,
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
            )
        }
    }

    fn information(handle: HANDLE) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { winapi::um::fileapi::GetFileInformationByHandle(handle, &mut information) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(information)
    }

    fn identity(handle: HANDLE) -> io::Result<FileIdentity> {
        let information = information(handle)?;
        Ok(FileIdentity {
            volume: information.dwVolumeSerialNumber,
            index_high: information.nFileIndexHigh,
            index_low: information.nFileIndexLow,
        })
    }

    /// Opens the service's configuration directory and, in the durable writer, first makes it and
    /// the product directory around it trustworthy. See `secure_directory`.
    pub(super) fn initialize(path: PathBuf, write_authority: bool) -> Result<PathBuf> {
        let (drive, components) = decompose(&path)?;
        let [above @ .., product_name, config_name] = components.as_slice() else {
            return Err(anyhow!(
                "machine config root has no product directory above it"
            ));
        };
        let mut program_data = open_volume_root(drive)?;
        for name in above {
            program_data = open_directory_at(
                program_data.as_raw_handle() as HANDLE,
                name,
                directory_access(false),
            )?;
        }
        let program_data = program_data.as_raw_handle() as HANDLE;
        let (product, current) = if write_authority {
            establish(program_data, &path, product_name, config_name)?
        } else {
            let product = open_directory_at(program_data, product_name, directory_access(false))?;
            let config = open_directory_at(
                product.as_raw_handle() as HANDLE,
                config_name,
                directory_access(false),
            )?;
            (product, config)
        };
        for directory in [&product, &current] {
            windows_config_acl::verify_machine_root_handle(directory.as_raw_handle() as HANDLE)?;
        }
        let root_identity = identity(current.as_raw_handle() as HANDLE)?;
        let (root_volume_serial, root_volume_flags) =
            volume_information(current.as_raw_handle() as HANDLE)?;
        if root_volume_serial != root_identity.volume
            || root_volume_flags & FILE_PERSISTENT_ACLS == 0
            || root_volume_flags & FILE_READ_ONLY_VOLUME != 0
        {
            return Err(anyhow!(
                "machine config root volume identity or persistent-ACL support is invalid"
            ));
        }
        let durability_volume = if write_authority {
            let volume = open_durability_volume(drive)?;
            let (volume_serial, volume_flags) =
                volume_information(volume.as_raw_handle() as HANDLE)?;
            if volume_serial != root_volume_serial
                || volume_flags & FILE_PERSISTENT_ACLS == 0
                || volume_flags & FILE_READ_ONLY_VOLUME != 0
            {
                return Err(anyhow!(
                    "machine config durability volume does not match the retained root"
                ));
            }
            Some(volume)
        } else {
            None
        };
        let root = Root {
            path: path.clone(),
            product,
            config: Mutex::new(Arc::new(current)),
            durability_volume,
            write_authority,
        };
        match ROOT.set(root) {
            Ok(()) => Ok(path),
            Err(candidate) => {
                let Some(existing) = ROOT.get() else {
                    return Err(anyhow!("machine config root initialization was lost"));
                };
                if existing.path == candidate.path
                    && identity(existing.config().as_raw_handle() as HANDLE)? == root_identity
                    && existing.write_authority == candidate.write_authority
                {
                    Ok(existing.path.clone())
                } else {
                    Err(anyhow!(
                        "machine config root was initialized inconsistently"
                    ))
                }
            }
        }
    }

    fn establish(
        program_data: HANDLE,
        path: &Path,
        product_name: &[u16],
        config_name: &[u16],
    ) -> Result<(OwnedHandle, OwnedHandle)> {
        let product_path = path
            .parent()
            .ok_or_else(|| anyhow!("machine config root has no product directory above it"))?;
        let product = secure_directory(
            program_data,
            product_name,
            product_path,
            owned_directory_access(),
            SHARE_ALL,
            Contents::Fixed,
            UserListing::Allowed,
        )?;
        let config = secure_directory(
            product.handle.as_raw_handle() as HANDLE,
            config_name,
            path,
            owned_directory_access(),
            SHARE_ALL,
            Contents::Trusted,
            UserListing::Denied,
        )?;
        if product.replaced || config.replaced {
            windows_config_acl::report_event(&format!(
                "The service does not use any settings or password found below '{}'. Remote access \
                 stays off until an administrator sets a new password.",
                product_path.display()
            ));
        }
        if let Err(err) = hide_from_explorer(config.handle.as_raw_handle() as HANDLE) {
            windows_config_acl::report_event(&format!(
                "'{}' could not be hidden from Explorer: {err}",
                path.display()
            ));
        }
        Ok((product.handle, config.handle))
    }

    const SET_NEW_PASSWORD: &str =
        "If it holds the password for remote access, an administrator must set a new one.";

    struct SecuredDirectory {
        handle: OwnedHandle,
        // Something else had the name and was moved aside.
        replaced: bool,
    }

    enum Examined {
        Absent,
        Private,
        Foreign(String),
    }

    /// Opens or creates a directory that only SYSTEM and Administrators can change.
    ///
    /// If an administrator owns the directory, its ACL is put right in place, unless what others
    /// could do to its contents matters. Anything else that has the name is moved aside untouched,
    /// whether it is a link or a directory somebody prepared: its owner may hold a handle that can
    /// undo a new ACL. A replacement is created with its final ACL, so nobody else ever had a
    /// handle to it.
    fn secure_directory(
        parent: HANDLE,
        name: &[u16],
        path: &Path,
        access: u32,
        share: u32,
        contents: Contents,
        listing: UserListing,
    ) -> io::Result<SecuredDirectory> {
        let descriptor = windows_config_acl::private_directory_descriptor(listing)?;
        let mut replaced = false;
        let mut problem = "other objects kept taking its name".to_owned();
        for _ in 0..4 {
            let (disposition, descriptor) = match examine(parent, name, path, contents, listing)? {
                Examined::Absent => (FILE_CREATE, descriptor.as_ptr()),
                Examined::Private => (FILE_OPEN, null_mut()),
                Examined::Foreign(reason) => {
                    match displace(parent, name, path, &reason) {
                        Ok(_) => replaced = true,
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                    continue;
                }
            };
            let opened = retry_sharing(|| unsafe {
                open_shared_at(
                    parent,
                    name,
                    access,
                    share,
                    disposition,
                    FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                    descriptor,
                )
            });
            match opened {
                // Whoever can write `parent` may have exchanged the directory after `examine` closed
                // it. Only what this handle refers to counts.
                Ok(handle) => {
                    let security =
                        windows_config_acl::object_security(handle.as_raw_handle() as HANDLE)?;
                    if security.is_private_directory(listing) {
                        return Ok(SecuredDirectory { handle, replaced });
                    }
                }
                Err(err) if says_name_changed(&err) => problem = err.to_string(),
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::Other,
            format!("'{}' could not be secured: {problem}", path.display()),
        ))
    }

    /// Whether opening an object that was just examined can fail this way because another one took
    /// its name.
    fn says_name_changed(err: &io::Error) -> bool {
        matches!(
            err.kind(),
            io::ErrorKind::AlreadyExists
                | io::ErrorKind::NotFound
                | io::ErrorKind::PermissionDenied
        ) || err.raw_os_error() == Some(ERROR_DIRECTORY as i32)
    }

    fn examine(
        parent: HANDLE,
        name: &[u16],
        path: &Path,
        contents: Contents,
        listing: UserListing,
    ) -> io::Result<Examined> {
        // An owner always has these rights, so an administrator's directory answers here even if
        // its ACL shuts this process out.
        let opened = unsafe {
            nt_create_at(
                parent,
                name,
                READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
                SHARE_ALL,
                FILE_OPEN,
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                null_mut(),
            )
        };
        let directory = match opened {
            Ok(directory) => directory,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Examined::Absent),
            Err(err)
                if err.kind() == io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(ERROR_DIRECTORY as i32) =>
            {
                return Ok(Examined::Foreign(err.to_string()));
            }
            Err(err) => return Err(err),
        };
        let handle = directory.as_raw_handle() as HANDLE;
        if require_ordinary(handle).is_err() {
            return Ok(Examined::Foreign("it is a link".to_owned()));
        }
        let security = windows_config_acl::object_security(handle)?;
        if let Some(reason) = security.distrust_as(contents) {
            return Ok(Examined::Foreign(reason));
        }
        if !security.is_private_directory(listing) {
            windows_config_acl::make_directory_private(handle, listing, false)?;
            if security.others_can_change() {
                report_restored(path);
            }
        }
        Ok(Examined::Private)
    }

    fn report_restored(path: &Path) {
        windows_config_acl::report_event(&format!(
            "Restricted '{}' to SYSTEM and Administrators, because other accounts could change it",
            path.display()
        ));
    }

    /// Another program may have a directory open for a moment, for example to scan it.
    fn retry_sharing<T>(mut open: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        for _ in 0..20 {
            match open() {
                Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                result => return result,
            }
        }
        open()
    }

    /// Moves whatever has a name aside, without reading or following it, and says where it went.
    ///
    /// If the object is no longer the one that was examined, somebody who can write `parent`
    /// exchanged it, and could have moved either of them without this.
    fn displace(
        parent: HANDLE,
        name: &[u16],
        path: &Path,
        reason: &str,
    ) -> io::Result<OwnedHandle> {
        // Our rights on the parent grant these two whatever the ACL of the object says.
        let object = retry_sharing(|| unsafe {
            nt_create_at(
                parent,
                name,
                DELETE | FILE_READ_ATTRIBUTES,
                SHARE_ALL,
                FILE_OPEN,
                FILE_OPEN_FOR_BACKUP_INTENT,
                null_mut(),
            )
        })?;
        let aside = path.with_file_name(format!(
            "{}.untrusted.{}",
            String::from_utf16_lossy(name),
            crate::uuid::Uuid::new_v4().simple()
        ));
        let aside_name = component_wide(aside.file_name().unwrap_or_default())?;
        unsafe {
            rename_at(object.as_raw_handle() as HANDLE, parent, &aside_name, false)?;
        }
        windows_config_acl::report_event(&format!(
            "'{}' could not be trusted ({reason}). It was moved to '{}' and is not used.",
            path.display(),
            aside.display()
        ));
        Ok(object)
    }

    /// Directories held so that `path` cannot come to name anything else while this value lives.
    ///
    /// Every component is opened relative to its parent without following a reparse point and
    /// without sharing delete access, so none can be renamed, removed or replaced. Windows also
    /// refuses to turn a nonempty directory into a junction, and each one contains the next or, at
    /// the end, a file this process holds. Code that opens files below `path` by name therefore
    /// always reaches this directory.
    struct PinnedDirectory {
        _components: Vec<OwnedHandle>,
        _occupant: OwnedHandle,
    }

    fn last_handle(components: &[OwnedHandle]) -> io::Result<HANDLE> {
        components
            .last()
            .map(|handle| handle.as_raw_handle() as HANDLE)
            .ok_or_else(|| invalid("pinned path has no components"))
    }

    fn pin_components(path: &Path, create: bool) -> io::Result<Vec<OwnedHandle>> {
        let (drive, names) = decompose(path)?;
        let mut components = vec![open_volume_root(drive)?];
        for name in &names {
            let parent = last_handle(&components)?;
            let open = |disposition| {
                retry_sharing(|| unsafe {
                    open_shared_at(
                        parent,
                        name,
                        FILE_LIST_DIRECTORY | FILE_TRAVERSE,
                        SHARE_PINNED,
                        disposition,
                        FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                        null_mut(),
                    )
                })
            };
            let handle = match open(FILE_OPEN) {
                Err(err) if create && err.kind() == io::ErrorKind::NotFound => {
                    match open(FILE_CREATE) {
                        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => open(FILE_OPEN)?,
                        result => result?,
                    }
                }
                result => result?,
            };
            components.push(handle);
        }
        Ok(components)
    }

    fn pin(path: &Path, open: impl FnOnce() -> io::Result<Vec<OwnedHandle>>) -> io::Result<()> {
        let mut pinned = PINNED
            .lock()
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "pinned directory lock poisoned"))?;
        let pinned = pinned.get_or_insert_with(HashMap::new);
        if !pinned.contains_key(path) {
            let components = open()?;
            let occupant = format!(".in-use-{}", crate::uuid::Uuid::new_v4().simple());
            let occupant = unsafe {
                open_shared_at(
                    last_handle(&components)?,
                    &component_wide(OsStr::new(&occupant))?,
                    DELETE,
                    FILE_SHARE_READ,
                    FILE_CREATE,
                    FILE_NON_DIRECTORY_FILE | FILE_DELETE_ON_CLOSE,
                    null_mut(),
                )?
            };
            // An empty component could have become a junction before its child existed. By now each
            // has a child that cannot be removed, so none can change after this check.
            for component in &components {
                require_ordinary(component.as_raw_handle() as HANDLE)?;
            }
            pinned.insert(
                path.to_path_buf(),
                PinnedDirectory {
                    _components: components,
                    _occupant: occupant,
                },
            );
        }
        Ok(())
    }

    /// Pins `<base>\<names...>` for the rest of the process, where only SYSTEM and Administrators
    /// can change the directories in `names`.
    fn pin_private(
        base: &Path,
        create_base: bool,
        names: &[(&str, Contents)],
        verify_base: impl FnOnce(HANDLE) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        let mut path = base.to_path_buf();
        path.extend(names.iter().map(|(name, _)| name));
        pin(&path, || {
            let mut components = pin_components(base, create_base)?;
            verify_base(last_handle(&components)?)?;
            let mut location = base.to_path_buf();
            for (name, contents) in names {
                location.push(name);
                let directory = secure_directory(
                    last_handle(&components)?,
                    &component_wide(OsStr::new(name))?,
                    &location,
                    FILE_LIST_DIRECTORY | FILE_TRAVERSE,
                    SHARE_PINNED,
                    *contents,
                    UserListing::Allowed,
                )?;
                components.push(directory.handle);
            }
            Ok(components)
        })?;
        Ok(path)
    }

    /// Pins a private directory of the service, next to its configuration.
    pub(super) fn pin_service_directory(names: &[(&str, Contents)]) -> io::Result<PathBuf> {
        let root = ROOT
            .get()
            .ok_or_else(|| invalid("machine config root is not initialized"))?;
        let product = root
            .path
            .parent()
            .ok_or_else(|| invalid("machine config root has no product directory"))?;
        pin_private(product, false, names, |handle| {
            if identity(handle)? != identity(root.product.as_raw_handle() as HANDLE)? {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "product data directory was replaced after startup",
                ));
            }
            Ok(())
        })
    }

    /// How many entries of the recording directory one start looks at.
    const RECORDINGS_PER_START: usize = 100_000;

    /// Earlier releases let every user read recordings. This closes the ones they left, and says
    /// so. `path` must be the pinned recording directory.
    pub(super) fn restrict_recordings(path: &Path) {
        let result = (|| -> io::Result<()> {
            let root = ROOT
                .get()
                .ok_or_else(|| invalid("machine config root is not initialized"))?;
            let directory = open_directory_at(
                root.product.as_raw_handle() as HANDLE,
                &component_wide(path.file_name().unwrap_or_default())?,
                directory_access(false),
            )?;
            let mut restricted = 0usize;
            let mut failure = None;
            for (index, entry) in std::fs::read_dir(path)?.enumerate() {
                if index == RECORDINGS_PER_START {
                    failure = Some(format!(
                        "there are more than {RECORDINGS_PER_START} entries"
                    ));
                    break;
                }
                let name = component_wide(&entry?.file_name())?;
                match restrict_file(directory.as_raw_handle() as HANDLE, &name) {
                    Ok(true) => restricted += 1,
                    Ok(false) => {}
                    Err(err) => failure = Some(err.to_string()),
                }
            }
            if restricted > 0 {
                windows_config_acl::report_event(&format!(
                    "Restricted {restricted} earlier recordings in '{}' to SYSTEM and Administrators",
                    path.display()
                ));
            }
            failure.map_or(Ok(()), |failure| {
                Err(io::Error::new(io::ErrorKind::Other, failure))
            })
        })();
        if let Err(err) = result {
            windows_config_acl::report_event(&format!(
                "Some earlier recordings in '{}' may still be readable by every user: {err}",
                path.display()
            ));
        }
    }

    /// Makes a file private if SYSTEM or an administrator owns it and it has no other name. With
    /// another name it may be somebody's hard link to a file that is not the service's.
    fn restrict_file(directory: HANDLE, name: &[u16]) -> io::Result<bool> {
        let file = match unsafe {
            nt_create_at(
                directory,
                name,
                READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
                SHARE_ALL,
                FILE_OPEN,
                0,
                null_mut(),
            )
        } {
            // Gone, or not ours: an owner always gets these rights.
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(false)
            }
            result => result?,
        };
        let handle = file.as_raw_handle() as HANDLE;
        let information = information(handle)?;
        if information.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != 0
            || information.nNumberOfLinks != 1
        {
            return Ok(false);
        }
        let security = windows_config_acl::object_security(handle)?;
        if !security.owner_is_privileged() || security.is_private_file() {
            return Ok(false);
        }
        windows_config_acl::make_file_private(handle)?;
        Ok(true)
    }

    /// Pins a private directory below the user's profile for an elevated process.
    pub(super) fn pin_elevated_directory(
        base: &Path,
        names: &[(&str, Contents)],
    ) -> io::Result<PathBuf> {
        pin_private(base, true, names, |_| Ok(()))
    }

    /// Pins a directory the unelevated user can write, for an elevated process that is about to
    /// use names in it.
    pub(super) fn pin_shared_directory(path: &Path, create: bool) -> io::Result<()> {
        pin(path, || pin_components(path, create))
    }

    pub(super) fn root_path() -> Option<&'static Path> {
        ROOT.get().map(|root| root.path.as_path())
    }

    pub(super) fn contains(path: &Path) -> bool {
        root_path().is_some_and(|root| path.starts_with(root))
    }

    fn relative_components(path: &Path) -> io::Result<Vec<Vec<u16>>> {
        let root = ROOT
            .get()
            .ok_or_else(|| invalid("machine config root is not initialized"))?;
        let relative = path
            .strip_prefix(&root.path)
            .map_err(|_| invalid("machine config path escaped its root"))?;
        let mut result = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(value) => result.push(component_wide(value)?),
                Component::CurDir => {}
                _ => return Err(invalid("machine config path contains traversal")),
            }
        }
        if result.is_empty() {
            return Err(invalid("machine config operation requires a child path"));
        }
        Ok(result)
    }

    fn with_parent<T>(
        path: &Path,
        write: bool,
        operation: impl FnOnce(HANDLE, &[u16]) -> io::Result<T>,
    ) -> io::Result<T> {
        let root = ROOT
            .get()
            .ok_or_else(|| invalid("machine config root is not initialized"))?;
        with_parent_in(&root.config(), path, write, operation)
    }

    fn with_parent_in<T>(
        config: &OwnedHandle,
        path: &Path,
        write: bool,
        operation: impl FnOnce(HANDLE, &[u16]) -> io::Result<T>,
    ) -> io::Result<T> {
        let root = ROOT
            .get()
            .ok_or_else(|| invalid("machine config root is not initialized"))?;
        if write && !root.write_authority {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "service child has no machine-config disk authority",
            ));
        }
        let components = relative_components(path)?;
        let (file_name, directories) = components
            .split_last()
            .ok_or_else(|| invalid("machine config path has no file name"))?;
        let mut owned = Vec::new();
        let mut parent = config.as_raw_handle() as HANDLE;
        for directory in directories {
            let handle = open_directory_at(parent, directory, directory_access(write))?;
            verify_machine_child_handle(handle.as_raw_handle() as HANDLE, true)?;
            parent = handle.as_raw_handle() as HANDLE;
            owned.push(handle);
        }
        operation(parent, file_name)
    }

    fn verify_machine_child_handle(handle: HANDLE, expected_directory: bool) -> io::Result<()> {
        windows_config_acl::verify_machine_child_handle(handle, expected_directory).map_err(|err| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("machine config object trust validation failed: {err:#}"),
            )
        })
    }

    fn durable() -> io::Result<MutexGuard<'static, Option<Durable>>> {
        DURABLE
            .lock()
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "machine config lock poisoned"))
    }

    fn is_durable_writer() -> bool {
        ROOT.get().is_some_and(|root| root.write_authority)
    }

    pub(super) fn read(path: &Path) -> io::Result<Vec<u8>> {
        let mut durable = durable()?;
        let bytes = read_file(path)?;
        if is_durable_writer() {
            durable
                .get_or_insert_with(Durable::default)
                .files
                .insert(path.to_path_buf(), bytes.clone());
        }
        Ok(bytes)
    }

    /// Whether something other than a file has a configuration file's name. A store could not
    /// replace a directory, and nothing here follows a link.
    fn obstacle(parent: HANDLE, name: &[u16]) -> io::Result<Option<&'static str>> {
        let object = match unsafe {
            nt_create_at(
                parent,
                name,
                FILE_READ_ATTRIBUTES,
                SHARE_ALL,
                FILE_OPEN,
                0,
                null_mut(),
            )
        } {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let attributes = attributes(object.as_raw_handle() as HANDLE)?;
        Ok(if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Some("it is a link")
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Some("it is a directory")
        } else {
            None
        })
    }

    /// Starts without what has a configuration file's name, and frees the name so that an
    /// administrator can set the value again.
    fn refuse_file(parent: HANDLE, name: &[u16], path: &Path, reason: &str) -> io::Error {
        match displace(parent, name, path, reason) {
            Ok(_) => {
                windows_config_acl::report_event(&format!(
                    "The service runs without '{}'. If it held the password for remote access, and \
                     the copy of that is of no use either, remote access stays off until an \
                     administrator sets a new one.",
                    path.display()
                ));
                io::Error::from(io::ErrorKind::NotFound)
            }
            Err(err) => err,
        }
    }

    fn read_file(path: &Path) -> io::Result<Vec<u8>> {
        with_parent(path, false, |parent, name| {
            if is_durable_writer() {
                if let Some(reason) = obstacle(parent, name)? {
                    return Err(refuse_file(parent, name, path, reason));
                }
            }
            let handle = unsafe {
                open_at(
                    parent,
                    name,
                    FILE_GENERIC_READ,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                )?
            };
            let security = windows_config_acl::object_security(handle.as_raw_handle() as HANDLE)?;
            if let Some(reason) = security.distrust() {
                return Err(if is_durable_writer() {
                    refuse_file(parent, name, path, &reason)
                } else {
                    io::Error::new(io::ErrorKind::PermissionDenied, reason)
                });
            }
            let opened_identity = identity(handle.as_raw_handle() as HANDLE)?;
            let mut file = File::from(handle);
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            if identity(file.as_raw_handle() as HANDLE)? != opened_identity {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "machine config file identity changed while open",
                ));
            }
            Ok(bytes)
        })
    }

    /// Undoes, in the durable writer, changed permissions on the configuration, for example after an
    /// administrator gave an account full control of it.
    pub(super) fn maintain() -> io::Result<()> {
        let Some(root) = ROOT.get().filter(|root| root.write_authority) else {
            return Ok(());
        };
        // Whoever holds the lock is reading or storing, and a store does the same work first.
        let Ok(mut durable) = DURABLE.try_lock() else {
            return Ok(());
        };
        let durable = durable.get_or_insert_with(Durable::default);
        if let Some(err) = restore_configuration(root, durable)? {
            return Err(err);
        }
        hide_from_explorer(root.config().as_raw_handle() as HANDLE)
    }

    /// Restores from memory every file that programs of another account may have changed or
    /// replaced, and the directory too if they could change that. What an administrator changes
    /// without opening the configuration to others is kept.
    ///
    /// Returns why an exposed directory is still in use. Its ACL and files are restored even then,
    /// so the configuration works; replacing it is tried again the next time.
    fn restore_configuration(root: &Root, durable: &mut Durable) -> io::Result<Option<io::Error>> {
        restore_directories(root, durable)?;
        let mut pending = None;
        if let Some(reason) = durable.replace {
            match replace_directory(root, reason) {
                Ok(former) => {
                    durable.replace = None;
                    durable.former = former;
                }
                Err(err) => {
                    // What is stored in a directory that lost its name is gone after a restart.
                    if !root.is_in_place()? {
                        return Err(err);
                    }
                    pending = Some(err);
                }
            }
        }
        let mut removed = Vec::new();
        for (path, bytes) in durable.files.iter_mut() {
            let rewrite = match inspect_file(path)? {
                FileState::Trusted(current) if !durable.rewrite => {
                    *bytes = current;
                    false
                }
                FileState::Missing if !durable.rewrite => {
                    removed.push(path.clone());
                    false
                }
                // Where others could change the directory, a file only an administrator can have
                // written may still stand under the wrong name.
                FileState::Trusted(current) => current != *bytes,
                FileState::Missing | FileState::Untrusted => true,
            };
            if rewrite {
                store_file(path, bytes, ConfigStoreFault::None, None)?;
                windows_config_acl::report_event(&format!(
                    "Restored '{}' from memory, because other accounts could have changed or \
                     replaced it. {SET_NEW_PASSWORD}",
                    path.display()
                ));
            }
        }
        for path in removed {
            durable.files.remove(&path);
        }
        durable.rewrite = durable.replace.is_some();
        if let Some(former) = durable.former.take() {
            discard_files(&former, durable);
        }
        Ok(pending)
    }

    /// Moves the configuration directory aside and creates another in its place. A program that
    /// was given control of the old one may keep a handle that can change its ACL again, and may
    /// have left old copies of the files in it.
    ///
    /// The new directory is empty until the caller has written the files, so a crash in between
    /// loses them; the event log says where the old ones are. Returns the directory in use so far,
    /// if it is the one that was moved aside.
    fn replace_directory(root: &Root, reason: &str) -> io::Result<Option<Arc<OwnedHandle>>> {
        let product = root.product.as_raw_handle() as HANDLE;
        let name = root.config_name()?;
        let descriptor = windows_config_acl::private_directory_descriptor(UserListing::Denied)?;
        let was_in_place = root.is_in_place()?;
        let displaced = match displace(product, &name, &root.path, reason) {
            Ok(displaced) => Some(displaced),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        let created = unsafe {
            open_shared_at(
                product,
                &name,
                owned_directory_access(),
                SHARE_ALL,
                FILE_CREATE,
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                descriptor.as_ptr(),
            )
        };
        let created = match (created, displaced) {
            (Ok(created), _) => Arc::new(created),
            (Err(err), Some(displaced)) => {
                unsafe { rename_at(displaced.as_raw_handle() as HANDLE, product, &name, false)? };
                return Err(err);
            }
            (Err(err), None) => return Err(err),
        };
        let mut config = root.config.lock().unwrap_or_else(PoisonError::into_inner);
        let former = std::mem::replace(&mut *config, created);
        Ok(Some(former).filter(|_| was_in_place))
    }

    /// Deletes from a directory that was replaced the files that now exist in the new one, so that
    /// no second copy of the credential stays behind.
    fn discard_files(directory: &OwnedHandle, durable: &Durable) {
        for path in durable.files.keys() {
            let result = with_parent_in(directory, path, true, |parent, name| unsafe {
                let file = nt_create_at(parent, name, DELETE, SHARE_ALL, FILE_OPEN, 0, null_mut())?;
                mark_delete(file.as_raw_handle() as HANDLE)
            });
            match result {
                Err(err) if err.kind() != io::ErrorKind::NotFound => {
                    windows_config_acl::report_event(&format!(
                        "The former copy of '{}' could not be deleted: {err}",
                        path.display()
                    ));
                }
                _ => {}
            }
        }
    }

    enum FileState {
        Trusted(Vec<u8>),
        Untrusted,
        Missing,
    }

    fn inspect_file(path: &Path) -> io::Result<FileState> {
        with_parent(path, false, |parent, name| {
            if obstacle(parent, name)?.is_some() {
                return Ok(FileState::Untrusted);
            }
            let handle = match unsafe {
                open_at(
                    parent,
                    name,
                    FILE_GENERIC_READ | WRITE_DAC,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                )
            } {
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(FileState::Missing),
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    return Ok(FileState::Untrusted)
                }
                result => result?,
            };
            let raw = handle.as_raw_handle() as HANDLE;
            let security = windows_config_acl::object_security(raw)?;
            if security.distrust().is_some() {
                return Ok(FileState::Untrusted);
            }
            windows_config_acl::make_file_private(raw)?;
            if security.admits_others() {
                windows_config_acl::report_event(&format!(
                    "Other accounts could read '{}'. {SET_NEW_PASSWORD}",
                    path.display()
                ));
            }
            let mut bytes = Vec::new();
            File::from(handle).read_to_end(&mut bytes)?;
            Ok(FileState::Trusted(bytes))
        })
    }

    /// Closes both directories, and notes whether the configuration has to be replaced because
    /// other accounts could change its directory or put another one under its name.
    fn restore_directories(root: &Root, durable: &mut Durable) -> io::Result<()> {
        let product = root.product.as_raw_handle() as HANDLE;
        let security = windows_config_acl::object_security(product)?;
        if !security.is_private_directory(UserListing::Allowed) {
            windows_config_acl::make_directory_private(product, UserListing::Allowed, true)?;
            if security.distrust().is_some() {
                report_restored(root.path.parent().unwrap_or(&root.path));
            }
        }
        if !root.is_in_place()? {
            durable.replace = Some("it is not the directory the service has been using");
            durable.rewrite = true;
            return Ok(());
        }
        let config = root.config();
        let config = config.as_raw_handle() as HANDLE;
        let security = windows_config_acl::object_security(config)?;
        if security.is_private_directory(UserListing::Denied) {
            return Ok(());
        }
        let exposed = security.distrust().is_some();
        if exposed {
            durable.replace = Some("other accounts could change it");
            durable.rewrite = true;
        }
        windows_config_acl::make_directory_private(config, UserListing::Denied, true)?;
        if exposed {
            windows_config_acl::report_event(&format!(
                "Other accounts could change '{}' and may have read the password for remote \
                 access. The service restores what it had stored, but an administrator must set a \
                 new password.",
                root.path.display()
            ));
        }
        Ok(())
    }

    pub(super) fn preserve_corrupt(path: &Path) -> io::Result<()> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let backup_name =
            component_wide(OsStr::new(&super::config_recovery_file_name(path, stamp)?))?;
        if let Some(durable) = durable()?.as_mut() {
            durable.files.remove(path);
        }
        with_parent(path, true, |parent, name| {
            let handle = unsafe {
                open_at(
                    parent,
                    name,
                    DELETE | FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                )?
            };
            verify_machine_child_handle(handle.as_raw_handle() as HANDLE, false)?;
            unsafe {
                rename_at(
                    handle.as_raw_handle() as HANDLE,
                    parent,
                    &backup_name,
                    false,
                )?;
            }
            if flush_renamed_file(handle.as_raw_handle() as HANDLE).is_err()
                || flush_namespace_volume().is_err()
            {
                std::process::abort();
            }
            Ok(())
        })
    }

    unsafe fn mark_delete(handle: HANDLE) -> io::Result<()> {
        let mut information = FILE_DISPOSITION_INFORMATION { DeleteFileA: 1 };
        let mut status_block: IO_STATUS_BLOCK = zeroed();
        let status = NtSetInformationFile(
            handle,
            &mut status_block,
            (&mut information as *mut FILE_DISPOSITION_INFORMATION).cast(),
            size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
            FileDispositionInformation,
        );
        if NT_SUCCESS(status) {
            Ok(())
        } else {
            Err(nt_error(status))
        }
    }

    unsafe fn rename_at(
        handle: HANDLE,
        parent: HANDLE,
        name: &[u16],
        replace: bool,
    ) -> io::Result<()> {
        let name_bytes = name
            .len()
            .checked_mul(2)
            .ok_or_else(|| invalid("machine config rename name is too long"))?;
        let name_bytes_u32 = u32::try_from(name_bytes)
            .map_err(|_| invalid("machine config rename name is too long"))?;
        let total = size_of::<FILE_RENAME_INFORMATION>()
            .checked_add(name_bytes)
            .ok_or_else(|| invalid("machine config rename buffer overflow"))?;
        let mut buffer = vec![0u64; (total + 7) / 8];
        let information = buffer.as_mut_ptr() as *mut FILE_RENAME_INFORMATION;
        (*information).ReplaceIfExists = u8::from(replace);
        (*information).RootDirectory = parent;
        (*information).FileNameLength = name_bytes_u32;
        copy_nonoverlapping(
            name.as_ptr(),
            (*information).FileName.as_mut_ptr(),
            name.len(),
        );
        let name_offset =
            ((*information).FileName.as_ptr() as usize).saturating_sub(information as usize);
        let length = name_offset
            .checked_add(name_bytes)
            .and_then(|length| u32::try_from(length).ok())
            .ok_or_else(|| invalid("machine config rename length overflow"))?;
        let mut status_block: IO_STATUS_BLOCK = zeroed();
        let status = NtSetInformationFile(
            handle,
            &mut status_block,
            information.cast(),
            length,
            FileRenameInformation,
        );
        if NT_SUCCESS(status) {
            Ok(())
        } else {
            Err(nt_error(status))
        }
    }

    fn flush_renamed_file(handle: HANDLE) -> io::Result<()> {
        let mut status_block: IO_STATUS_BLOCK = unsafe { zeroed() };
        let status = unsafe { NtFlushBuffersFile(handle, &mut status_block) };
        if NT_SUCCESS(status) {
            Ok(())
        } else {
            Err(nt_error(status))
        }
    }

    fn flush_namespace_volume() -> io::Result<()> {
        let root = ROOT
            .get()
            .ok_or_else(|| invalid("machine config root is not initialized"))?;
        let volume = root.durability_volume.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "service child has no machine-config durability authority",
            )
        })?;
        if unsafe { FlushFileBuffers(volume.as_raw_handle() as HANDLE) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// `obsolete` is a file that has to be gone before the new one takes its place.
    pub(super) fn store(
        path: &Path,
        bytes: &[u8],
        fault: ConfigStoreFault,
        obsolete: Option<&Path>,
    ) -> Result<()> {
        let mut durable = durable()?;
        let durable = durable.get_or_insert_with(Durable::default);
        if let Some(root) = ROOT.get().filter(|root| root.write_authority) {
            // The new file inherits its ACL from the directory. If that could not be replaced yet,
            // `maintain` reports it.
            let _ = restore_configuration(root, durable)?;
        }
        if let Some(obsolete) = obsolete {
            durable.files.remove(obsolete);
        }
        store_file(path, bytes, fault, obsolete)?;
        durable.files.insert(path.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    fn remove_file(path: &Path) -> io::Result<()> {
        with_parent(path, true, |parent, name| {
            let file = retry_sharing(|| unsafe {
                open_at(
                    parent,
                    name,
                    DELETE,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE,
                )
            });
            match file {
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                file => unsafe { mark_delete(file?.as_raw_handle() as HANDLE) },
            }
        })
    }

    fn store_file(
        path: &Path,
        bytes: &[u8],
        fault: ConfigStoreFault,
        obsolete: Option<&Path>,
    ) -> io::Result<()> {
        with_parent(path, true, |parent, final_name| {
            if let Some(reason) = obstacle(parent, final_name)? {
                displace(parent, final_name, path, reason)?;
            }
            for attempt in 0..128 {
                let temporary_name = config_temp_file_name(path, attempt)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
                let temporary_name = component_wide(OsStr::new(&temporary_name))?;
                let handle = match unsafe {
                    open_at(
                        parent,
                        &temporary_name,
                        FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
                        FILE_CREATE,
                        FILE_NON_DIRECTORY_FILE | FILE_WRITE_THROUGH,
                    )
                } {
                    Ok(handle) => handle,
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(err) => return Err(err),
                };
                // Checked before the first byte is written, because these bytes are secret.
                if !windows_config_acl::object_security(handle.as_raw_handle() as HANDLE)?
                    .is_private_file()
                {
                    unsafe { mark_delete(handle.as_raw_handle() as HANDLE)? };
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "a new machine config file would be accessible to other accounts",
                    ));
                }
                let opened_identity = identity(handle.as_raw_handle() as HANDLE)?;
                let mut file = File::from(handle);
                let precommit = (|| -> io::Result<()> {
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    super::require_written(&mut file, bytes)?;
                    if fault == ConfigStoreFault::BeforeReplace {
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            "injected machine config failure before replacement",
                        ));
                    }
                    if identity(file.as_raw_handle() as HANDLE)? != opened_identity {
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            "machine config temporary file identity changed",
                        ));
                    }
                    if let Some(obsolete) = obsolete {
                        remove_file(obsolete)?;
                    }
                    Ok(())
                })();
                if let Err(err) = precommit {
                    let cleanup = unsafe { mark_delete(file.as_raw_handle() as HANDLE) };
                    return match cleanup {
                        Ok(()) => Err(err),
                        Err(cleanup) => Err(io::Error::new(
                            io::ErrorKind::Other,
                            format!("{err}; temporary cleanup failed: {cleanup}"),
                        )),
                    };
                }
                let raw = file.as_raw_handle() as HANDLE;
                if let Err(err) = unsafe { rename_at(raw, parent, final_name, true) } {
                    // The old file is still in place; do not leave the new one beside it.
                    unsafe { mark_delete(raw)? };
                    return Err(err);
                }
                if fault == ConfigStoreFault::AfterReplace {
                    std::process::abort();
                }
                if flush_renamed_file(file.as_raw_handle() as HANDLE).is_err()
                    || flush_namespace_volume().is_err()
                {
                    std::process::abort();
                }
                if identity(file.as_raw_handle() as HANDLE)? != opened_identity {
                    std::process::abort();
                }
                return Ok(());
            }
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a machine config temporary file",
            ))
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_service_owned_root_native_walk_requires_a_local_drive() {
            let (drive, components) = decompose(Path::new(r"C:\ProgramData\RustDesk\config"))
                .expect("fixed ProgramData path should decompose");
            assert_eq!(drive, b'C');
            assert_eq!(components.len(), 3);
            assert!(decompose(Path::new(r"\\server\share\RustDesk\config")).is_err());
        }

        fn security_of(path: &Path) -> super::super::WindowsObjectSecurity {
            let mut options = std::fs::OpenOptions::new();
            options.access_mode(READ_CONTROL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            let file = options.open(path).expect("open to read the access rights");
            windows_config_acl::object_security(file.as_raw_handle() as HANDLE).expect("read the access rights")
        }

        /// What `secure_directory` finds at the name: a junction that leads elsewhere, or a folder that others could
        /// have filled. Run by an administrator, who makes all of it; no other account takes part.
        #[test]
        fn what_has_the_name_of_a_folder_of_ours_is_moved_aside_untouched() {
            let base = std::env::temp_dir().join(format!("secure-{}", crate::uuid::Uuid::new_v4().simple()));
            std::fs::create_dir(&base).unwrap();
            let target = base.join("target");
            std::fs::create_dir(&target).unwrap();
            std::fs::write(target.join("kept"), b"of the target").unwrap();
            let target_before = security_of(&target);
            for (name, is_junction) in [("junction", true), ("folder", false)] {
                let path = base.join(name);
                if is_junction {
                    let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"])
                        .arg(&path).arg(&target).output().unwrap();
                    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
                } else {
                    std::fs::create_dir(&path).unwrap();
                    std::fs::write(path.join("planted"), b"of the folder").unwrap();
                }
                let components = pin_components(&base, false).unwrap();
                let parent = last_handle(&components).unwrap();
                let secured = secure_directory(parent, &component_wide(OsStr::new(name)).unwrap(), &path,
                    owned_directory_access(), SHARE_ALL, Contents::Trusted, UserListing::Denied).unwrap();
                assert!(secured.replaced, "{name}");
                let security = windows_config_acl::object_security(secured.handle.as_raw_handle() as HANDLE).unwrap();
                assert!(security.is_private_directory(UserListing::Denied), "{name}: {security:?}");
                drop((secured, components));
                // The new folder is empty, and what was there lies beside it as it was.
                assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0, "{name}");
                let prefix = format!("{name}.untrusted.");
                let aside: Vec<_> = std::fs::read_dir(&base).unwrap().map(|entry| entry.unwrap().path())
                    .filter(|entry| entry.file_name().unwrap().to_string_lossy().starts_with(&prefix)).collect();
                assert_eq!(aside.len(), 1, "{name}");
                let metadata = std::fs::symlink_metadata(&aside[0]).unwrap();
                assert_eq!(metadata.file_type().is_symlink(), is_junction, "{name}");
                if is_junction {
                    assert_eq!(std::fs::read(target.join("kept")).unwrap(), b"of the target");
                    assert_eq!(security_of(&target), target_before, "the access rights of the target");
                    std::fs::remove_dir(&aside[0]).unwrap();
                } else {
                    assert_eq!(std::fs::read(aside[0].join("planted")).unwrap(), b"of the folder");
                    std::fs::remove_dir_all(&aside[0]).unwrap();
                }
                std::fs::remove_dir(&path).unwrap();
            }
            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}

fn advance_permanent_password_credential_generation(generation: &mut u64) {
    let Some(next) = generation.checked_add(1) else {
        log::error!(
            "Permanent-password credential generation exhausted; refusing ABA by terminating"
        );
        std::process::abort();
    };
    *generation = next;
}

type Size = (i32, i32, i32, i32);
type KeyPair = (Vec<u8>, Vec<u8>);

lazy_static::lazy_static! {
    static ref CONFIG: RwLock<Config> = RwLock::new(Config::load());
    static ref CONFIG2: RwLock<Config2> = RwLock::new(Config2::load());
    static ref LOCAL_CONFIG: RwLock<LocalConfig> = RwLock::new(LocalConfig::load());
    // R-X4: EXE_RENDEZVOUS_SERVER (the exe-name license rendezvous server) removed.
    pub static ref APP_NAME: RwLock<String> = RwLock::new("RustDesk".to_owned());
    static ref KEY_PAIR: Mutex<Option<KeyPair>> = Default::default();
    static ref USER_DEFAULT_CONFIG: RwLock<(UserDefaultConfig, Instant)> = RwLock::new((UserDefaultConfig::load(), Instant::now()));
    pub static ref DEFAULT_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref OVERWRITE_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref DEFAULT_DISPLAY_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref OVERWRITE_DISPLAY_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref DEFAULT_LOCAL_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref OVERWRITE_LOCAL_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref HARD_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    pub static ref BUILTIN_SETTINGS: RwLock<HashMap<String, String>> = Default::default();
    static ref RUNTIME_PERMANENT_PASSWORD_PRS: RwLock<Option<String>> = RwLock::new(None);
    // Set only where the runtime PRS is a lease.
    static ref RUNTIME_PERMANENT_PASSWORD_LEASE: RwLock<Option<ReplicaLease>> = RwLock::new(None);
    // This lock is the credential publication/authorization linearization point. Writers hold it
    // while publishing a changed persisted or runtime credential and advancing the generation;
    // a new session holds the read side while validating its captured generation and committing
    // its authorization state. An authorized session does not retain the lock. It compares the
    // credential that it authenticated with against `PERMANENT_PASSWORD_STATE` and ends when
    // another one is in force.
    static ref PERMANENT_PASSWORD_CREDENTIAL_GENERATION: RwLock<u64> = RwLock::new(1);
    static ref PERMANENT_PASSWORD_STATE: watch::Sender<PermanentPasswordState> =
        watch::channel(Config::permanent_password_state()).0;
    static ref PERMANENT_PASSWORD_COMPARISON_KEY: hmacsha256::Key = hmacsha256::Key(rand::random());
}

/// How long this process may use the replica of a credential that a service owns.
#[derive(Clone, Copy)]
enum ReplicaLease {
    /// The clock does not run while a Mac sleeps, so neither does the lease.
    Until(Instant),
    /// The service no longer gives this process the credential.
    Revoked,
}

impl ReplicaLease {
    fn has_ended(self, now: Instant) -> bool {
        match self {
            Self::Until(end) => now >= end,
            Self::Revoked => true,
        }
    }
}

/// What a process can say about the credential in force, in a form that can only be compared. A
/// generation also advances when a replica is withdrawn and the same credential returns; this does
/// not change then, so it tells a new password from an interruption.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum PermanentPasswordInForce {
    /// A keyed digest of the PRS. The key is random and never leaves this process.
    Set([u8; 32]),
    /// The process holds an empty credential.
    Empty,
    /// The owner of the credential has not renewed the replica since then.
    OwnerSilent(Instant),
    /// The process is not entitled to the replica any more, so it cannot learn of a change.
    NotEntitled,
}

/// The credential that this process holds, and its lease.
#[derive(Clone, Copy)]
pub struct PermanentPasswordState {
    held: PermanentPasswordInForce,
    lease: Option<ReplicaLease>,
}

impl PermanentPasswordState {
    /// A lease ends by itself, without a publication, so the answer depends on the time.
    pub fn at(&self, now: Instant) -> PermanentPasswordInForce {
        match self.lease {
            Some(ReplicaLease::Revoked) => PermanentPasswordInForce::NotEntitled,
            Some(ReplicaLease::Until(end)) if now >= end => {
                PermanentPasswordInForce::OwnerSilent(end)
            }
            _ => self.held,
        }
    }
}

lazy_static::lazy_static! {
    pub static ref APP_DIR: RwLock<String> = Default::default();
}

#[cfg(any(target_os = "android", test))]
fn is_absolute_clean_android_app_dir(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|part| {
            matches!(
                part,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
        && path
            .to_str()
            .map(|value| {
                !value
                    .split('/')
                    .any(|component| matches!(component, "." | ".."))
            })
            .unwrap_or(false)
}

#[cfg(target_os = "android")]
pub fn initialize_android_app_dir(path: String) -> Result<PathBuf> {
    let candidate = PathBuf::from(&path);
    if !is_absolute_clean_android_app_dir(&candidate) {
        return Err(anyhow!(
            "Android app directory is not an absolute clean path"
        ));
    }

    let mut current = APP_DIR
        .write()
        .map_err(|_| anyhow!("Android app-directory lock is poisoned"))?;
    if current.is_empty() {
        *current = path;
    } else if Path::new(current.as_str()) != candidate.as_path() {
        return Err(anyhow!(
            "Android app directory was initialized inconsistently"
        ));
    }
    Ok(candidate)
}

#[cfg(target_os = "android")]
pub fn android_app_dir() -> Result<PathBuf> {
    let current = APP_DIR
        .read()
        .map_err(|_| anyhow!("Android app-directory lock is poisoned"))?;
    let path = PathBuf::from(current.as_str());
    if !is_absolute_clean_android_app_dir(&path) {
        return Err(anyhow!(
            "Android app directory is not an absolute clean path"
        ));
    }
    Ok(path)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
lazy_static::lazy_static! {
    pub static ref APP_HOME_DIR: RwLock<String> = Default::default();
}

#[cfg(target_os = "android")]
lazy_static::lazy_static! {
    /// The app's own directory on the shared storage of a phone. No other app can read it, and
    /// Android deletes it with the app. Empty until `scrap::android::own_storage_dir` has found it.
    pub static ref ANDROID_OWN_DIR: RwLock<String> = Default::default();
}

lazy_static::lazy_static! {
    pub static ref HELPER_URL: HashMap<&'static str, &'static str> = HashMap::new();
}

const PERMANENT_PASSWORD_STORAGE_SALT_CHARS: &[char] = &[
    '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k',
    'm', 'n', 'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z',
];

pub const RS_PUB_KEY: &str = "OeVuKk5nlHiXp+APNn0Y3pC1Iwpwn44JGqrQCsWqmBw=";

// Upstream's RELAY_PORT (21117) / WS_RENDEZVOUS_PORT (21118) / WS_RELAY_PORT (21119) are REMOVED:
// the rendezvous, relay, and WebSocket transports are excised.
/// The port that a host listens on and a viewer connects to unless somebody names another one (R-F4).
/// See `Config::public_ports`. The key exchange always uses this number (`CI`, R-P1), because a viewer
/// cannot know the port behind a router.
pub const DIRECT_PORT: i32 = 21118;

#[inline]
pub fn is_service_ipc_postfix(postfix: &str) -> bool {
    matches!(postfix, "_service" | "_service_password")
        || cfg!(target_os = "macos") && postfix == "_service_credential"
}

// Keep Linux/macOS IPC parent directory rules in one place to avoid drift between
// `ipc_path()` and Unix `ipc_path_for_uid()`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[inline]
fn ipc_parent_dir_for_uid(uid: u32, postfix: &str) -> String {
    let app_name = APP_NAME.read().unwrap().clone();
    if is_service_ipc_postfix(postfix) {
        #[cfg(target_os = "linux")]
        return format!("/run/{app_name}-service");
        #[cfg(target_os = "macos")]
        format!("/tmp/{app_name}-service")
    } else {
        #[cfg(target_os = "linux")]
        if let Some(folder) = own_folder(Config::ipc_folder_from_service(uid), uid) {
            return folder;
        }
        format!("/tmp/{app_name}-{uid}")
    }
}

#[cfg(target_os = "linux")]
fn own_folder(folder: String, uid: u32) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;

    let found = fs::symlink_metadata(&folder).ok()?;
    (found.is_dir() && found.uid() == uid).then_some(folder)
}

macro_rules! serde_field_string {
    ($default_func:ident, $de_func:ident, $default_expr:expr) => {
        fn $default_func() -> String {
            $default_expr
        }

        fn $de_func<'de, D>(deserializer: D) -> Result<String, D::Error>
        where
            D: de::Deserializer<'de>,
        {
            let s: String = de::Deserialize::deserialize(deserializer)?;
            if s.is_empty() {
                return Ok(Self::$default_func());
            }
            Ok(s)
        }
    };
}

macro_rules! serde_field_bool {
    ($struct_name: ident, $field_name: literal, $func: ident, $default: literal) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        pub struct $struct_name {
            #[serde(default = $default, rename = $field_name)]
            pub v: bool,
        }
        impl Default for $struct_name {
            fn default() -> Self {
                Self { v: Self::$func() }
            }
        }
        impl $struct_name {
            pub fn $func() -> bool {
                UserDefaultConfig::read($field_name) == "Y"
            }
        }
        impl Deref for $struct_name {
            type Target = bool;

            fn deref(&self) -> &Self::Target {
                &self.v
            }
        }
        impl DerefMut for $struct_name {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.v
            }
        }
    };
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct Config {
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "deserialize_string"
    )]
    pub id: String, // use
    #[serde(default, deserialize_with = "deserialize_string")]
    enc_id: String, // store
    #[serde(default, deserialize_with = "deserialize_string")]
    password: String,
    // R-P1/R-S16: the permanent password's DERIVED CPace PRS at rest — the base64 of
    // Argon2id(NFC(password), fixed R-P1 salt): a memory-hard salted hash, NEVER the
    // plaintext — encrypted under the same machine-UUID wrapper as `password`. The
    // balanced CPace handshake reads it live on every connection (no cached PRS) and
    // feeds it to the PAKE verbatim. set_permanent_password writes it together with
    // `password`, which holds the SAME PRS's raw 32 bytes in the legacy hashed-storage
    // envelope; an empty password clears both, so the handshake fails closed (R-S9).
    #[serde(default, deserialize_with = "deserialize_string")]
    password_prs: String,
    /// Which former passwords this one has ended, if there were any. See `former_passwords`.
    #[serde(default, deserialize_with = "deserialize_string", skip_serializing_if = "String::is_empty")]
    ended_former_passwords: String,
    #[serde(default, deserialize_with = "deserialize_string")]
    salt: String,
    /// See `Config::public_ports`. Empty stands for the usual one.
    #[serde(default, deserialize_with = "deserialize_ports", skip_serializing_if = "Vec::is_empty")]
    public_ports: Vec<u16>,
    /// With what somebody has come in from the internet through the chosen port, while there is a former
    /// one.
    #[serde(default, deserialize_with = "deserialize_families", skip_serializing_if = "Vec::is_empty")]
    public_port_reached: Vec<Family>,
    #[serde(default, deserialize_with = "deserialize_keypair")]
    key_pair: KeyPair, // sk, pk
}

// more variable configs
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct Config2 {
    #[serde(default)]
    pub options: HashMap<String, String>,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct Resolution {
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct PeerConfig {
    // R-S9: the viewer's derived Argon2id CPace PRS, encrypted at rest.
    // Feed it to CPace without re-derivation; empty means no remembered credential.
    #[serde(default)]
    pub password_prs: Vec<u8>,
    // What the file holds instead of `password_prs` if this computer cannot decrypt it. It stays in
    // the file until the user saves another credential or forgets this one.
    #[serde(skip)]
    undecryptable_password_prs: Vec<u8>,
    /// See `system_password`. Always sealed, here as well.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    system_password: Vec<u8>,
    #[serde(default)]
    pub size: Size,
    #[serde(default)]
    pub size_ft: Size,
    #[serde(default)]
    pub size_pf: Size,
    #[serde(
        default = "PeerConfig::default_view_style",
        deserialize_with = "PeerConfig::deserialize_view_style",
        skip_serializing_if = "String::is_empty"
    )]
    pub view_style: String,
    // Image scroll style, scrolledge, scrollbar or scroll auto
    #[serde(
        default = "PeerConfig::default_scroll_style",
        deserialize_with = "PeerConfig::deserialize_scroll_style",
        skip_serializing_if = "String::is_empty"
    )]
    pub scroll_style: String,
    #[serde(
        default = "PeerConfig::default_edge_scroll_edge_thickness",
        deserialize_with = "PeerConfig::deserialize_edge_scroll_edge_thickness"
    )]
    pub edge_scroll_edge_thickness: i32,
    #[serde(
        default = "PeerConfig::default_image_quality",
        deserialize_with = "PeerConfig::deserialize_image_quality",
        skip_serializing_if = "String::is_empty"
    )]
    pub image_quality: String,
    #[serde(
        default = "PeerConfig::default_custom_image_quality",
        deserialize_with = "PeerConfig::deserialize_custom_image_quality",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub custom_image_quality: Vec<i32>,
    #[serde(flatten)]
    pub show_remote_cursor: ShowRemoteCursor,
    #[serde(flatten)]
    pub lock_after_session_end: LockAfterSessionEnd,
    #[serde(flatten)]
    pub terminal_persistent: TerminalPersistent,
    #[serde(flatten)]
    pub privacy_mode: PrivacyMode,
    #[serde(flatten)]
    pub allow_swap_key: AllowSwapKey,
    #[serde(default)]
    pub port_forwards: Vec<(i32, String, i32)>,
    #[serde(flatten)]
    pub disable_audio: DisableAudio,
    #[serde(flatten)]
    pub disable_clipboard: DisableClipboard,
    #[serde(flatten)]
    pub enable_file_copy_paste: EnableFileCopyPaste,
    #[serde(flatten)]
    pub show_quality_monitor: ShowQualityMonitor,
    #[serde(flatten)]
    pub follow_remote_cursor: FollowRemoteCursor,
    #[serde(flatten)]
    pub follow_remote_window: FollowRemoteWindow,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub keyboard_mode: String,
    #[serde(flatten)]
    pub view_only: ViewOnly,
    #[serde(flatten)]
    pub show_my_cursor: ShowMyCursor,
    // Mouse wheel or touchpad scroll mode
    #[serde(
        default = "PeerConfig::default_reverse_mouse_wheel",
        deserialize_with = "PeerConfig::deserialize_reverse_mouse_wheel",
        skip_serializing_if = "String::is_empty"
    )]
    pub reverse_mouse_wheel: String,
    #[serde(
        default = "PeerConfig::default_displays_as_individual_windows",
        deserialize_with = "PeerConfig::deserialize_displays_as_individual_windows",
        skip_serializing_if = "String::is_empty"
    )]
    pub displays_as_individual_windows: String,
    #[serde(
        default = "PeerConfig::default_use_all_my_displays_for_the_remote_session",
        deserialize_with = "PeerConfig::deserialize_use_all_my_displays_for_the_remote_session",
        skip_serializing_if = "String::is_empty"
    )]
    pub use_all_my_displays_for_the_remote_session: String,
    #[serde(
        rename = "trackpad-speed",
        default = "PeerConfig::default_trackpad_speed",
        deserialize_with = "PeerConfig::deserialize_trackpad_speed"
    )]
    pub trackpad_speed: i32,

    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub custom_resolutions: HashMap<String, Resolution>,

    // The other scalar value must before this
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub options: HashMap<String, String>, // not use delete to represent default values
    // Various data for flutter ui
    #[serde(default)]
    pub ui_flutter: HashMap<String, String>,
    #[serde(default)]
    pub info: PeerInfoSerde,
    #[serde(default)]
    pub transfer: TransferSerde,
    /// How the computer can be woken (`wake`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_cards: Vec<crate::wake::SavedCard>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermanentPasswordPrsRead {
    Available(String),
    Empty,
    UndecryptableStorage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermanentPasswordCredentialSnapshot {
    prs: PermanentPasswordPrsRead,
    generation: u64,
}

impl PermanentPasswordCredentialSnapshot {
    pub fn into_parts(self) -> (PermanentPasswordPrsRead, u64) {
        (self.prs, self.generation)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl PermanentPasswordPrsRead {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self {
            password_prs: Default::default(), // R-S16 viewer twin
            undecryptable_password_prs: Default::default(),
            system_password: Default::default(),
            size: Default::default(),
            size_ft: Default::default(),
            size_pf: Default::default(),
            view_style: Self::default_view_style(),
            scroll_style: Self::default_scroll_style(),
            edge_scroll_edge_thickness: Self::default_edge_scroll_edge_thickness(),
            image_quality: Self::default_image_quality(),
            custom_image_quality: Self::default_custom_image_quality(),
            show_remote_cursor: Default::default(),
            lock_after_session_end: Default::default(),
            terminal_persistent: Default::default(),
            privacy_mode: Default::default(),
            allow_swap_key: Default::default(),
            port_forwards: Default::default(),
            disable_audio: Default::default(),
            disable_clipboard: Default::default(),
            enable_file_copy_paste: Default::default(),
            show_quality_monitor: Default::default(),
            follow_remote_cursor: Default::default(),
            follow_remote_window: Default::default(),
            keyboard_mode: Default::default(),
            view_only: Default::default(),
            show_my_cursor: Default::default(),
            reverse_mouse_wheel: Self::default_reverse_mouse_wheel(),
            displays_as_individual_windows: Self::default_displays_as_individual_windows(),
            use_all_my_displays_for_the_remote_session:
                Self::default_use_all_my_displays_for_the_remote_session(),
            trackpad_speed: Self::default_trackpad_speed(),
            custom_resolutions: Default::default(),
            options: Self::default_options(),
            ui_flutter: Default::default(),
            info: Default::default(),
            transfer: Default::default(),
            network_cards: Default::default(),
        }
    }
}

#[derive(Debug, PartialEq, Default, Serialize, Deserialize, Clone)]
pub struct PeerInfoSerde {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub platform: String,
}

/// R-S15: a keyed-but-hostile peer must not write unbounded or attacker-controlled strings into
/// the viewer's persistent PeerConfig via the in-session PeerInfo / BackNotification arms — these
/// survive R-S13 keying (keying authenticates the peer; it does not make a hostile-but-keyed
/// peer's payload trustworthy, Appendix C #19). Every peer-supplied config string is funnelled
/// through this bound: control characters are stripped (no TOML / terminal / UI-injection bytes
/// reach the on-disk config) and the length is clamped (no config-bloat DoS). The initiator-side
/// twin of the responder's R-S11 config-write gate.
pub fn bound_peer_config_string(s: &str) -> String {
    const MAX_PEER_CONFIG_STRING: usize = 256;
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_PEER_CONFIG_STRING)
        .collect()
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct TransferSerde {
    #[serde(default)]
    pub write_jobs: Vec<String>,
    #[serde(default)]
    pub read_jobs: Vec<String>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn patch(path: PathBuf) -> PathBuf {
    if let Some(_tmp) = path.to_str() {
        #[cfg(target_os = "macos")]
        return _tmp.replace("Application Support", "Preferences").into();
        #[cfg(target_os = "linux")]
        {
            if _tmp == "/root" {
                if let Some(home) = crate::platform::linux::get_home_dir_trusted() {
                    return home;
                }
            }
        }
    }
    path
}

#[cfg(all(test, target_os = "linux"))]
mod host_settings_tests;
#[cfg(all(test, target_os = "linux"))]
pub(crate) mod option_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod memory_tests;

impl Config2 {
    fn load() -> Config2 {
        match read_config_view(&Self::file()) {
            Ok(loaded) => loaded,
            Err(err) => {
                log::error!("Failed to load options: {err}");
                Self::default()
            }
        }
    }

    pub fn file() -> PathBuf {
        Config::file_("2")
    }

    fn update(mutate: impl Fn(&mut Self)) -> crate::ResultType<()> {
        let mut config = CONFIG2.write().unwrap();
        update_preferences(Self::file(), &mut *config, "Failed to read options", mutate)
    }
}

fn keep_encrypted_storage_if_plaintext_unchanged(plain: &str, stored: &str) -> String {
    let (stored_plain, encrypted, _) = decrypt_str_or_original(stored, PASSWORD_ENC_VERSION);
    if encrypted && stored_plain == plain {
        return stored.to_owned();
    }
    encrypt_str_or_original(plain, ENCRYPT_MAX_LEN)
}

// F1: preserve a present-but-corrupt config for operator recovery instead of letting a
// fresh default overwrite it. Rename it aside to a bounded, native-name-tagged recovery
// sibling, harden the recovery file, then let callers create a fresh config at the vacated
// path. Repeated corruption events never clobber an earlier backup.
fn config_recovery_file_name(file: &Path, ts: u128) -> io::Result<String> {
    let name = file.file_name().ok_or_else(|| io::Error::new(
        io::ErrorKind::InvalidInput, "Configuration recovery path has no file name",
    ))?;
    #[cfg(any(unix, windows))]
    {
        use crate::sha2::{Digest, Sha256};

        // Hash native bytes/code units without lossy conversion. The ASCII leaf is at most 119 bytes;
        // exclusive publication refuses any tag/timestamp collision.
        let mut tag = Sha256::new();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            tag.update(b"unix\0");
            tag.update(name.as_bytes());
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            tag.update(b"windows\0");
            for unit in name.encode_wide() { tag.update(unit.to_le_bytes()); }
        }
        Ok(format!("config.corrupt.{:x}.{ts}", tag.finalize()))
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::Error::new(io::ErrorKind::Unsupported, "native config recovery names are unavailable"))
}

impl ConfigFileRead<'_> {
    fn preserve_corrupt(self) -> Result<()> {
        let ts = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        self.preserve_corrupt_at_with(ts, |_| Ok(()))
    }

    fn preserve_corrupt_at_with(
        self, ts: u128, before_harden: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let file = self.path;
        if let Some(mut files) = memory::instead_of_files() {
            files.remove(file);
            return Ok(());
        }
        let mut backup = file.to_path_buf();
        backup.set_file_name(config_recovery_file_name(file, ts)?);
        #[cfg(target_os = "linux")]
        self.source.ok_or_else(|| anyhow!("The source is not a file"))?.preserve(&backup, before_harden)?;
        #[cfg(not(target_os = "linux"))]
        {
            move_config_to_vacant_recovery(file, &backup).map_err(|err| anyhow!(
                "Could not move corrupt config '{}' to '{}': {err}", file.display(), backup.display()
            ))?;
            before_harden(&backup)?;
            harden_preserved_config_file(&backup).map_err(|err| anyhow!(
                "Config was moved to '{}', but recovery-file hardening failed: {err}", backup.display()
            ))?;
        }
        log::error!(
            "Preserved corrupt config '{}' as '{}' for recovery (original not overwritten)",
            file.display(), backup.display()
        );
        Ok(())
    }
}

#[cfg(test)]
fn preserve_corrupt_config_at(file: &Path, ts: u128) -> Result<()> {
    read_config_record(file)?.preserve_corrupt_at_with(ts, |_| Ok(()))
}

#[cfg(not(target_os = "linux"))]
fn move_config_to_vacant_recovery(file: &Path, backup: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let source = CString::new(file.as_os_str().as_bytes())?;
        let target = CString::new(backup.as_os_str().as_bytes())?;
        #[cfg(target_os = "android")]
        let result = unsafe {
            crate::libc::syscall(
                crate::libc::SYS_renameat2,
                crate::libc::AT_FDCWD, source.as_ptr(),
                crate::libc::AT_FDCWD, target.as_ptr(),
                crate::libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let result = unsafe {
            crate::libc::renameatx_np(
                crate::libc::AT_FDCWD, source.as_ptr(),
                crate::libc::AT_FDCWD, target.as_ptr(),
                crate::libc::RENAME_EXCL,
            )
        };
        #[cfg(any(target_os = "android", target_os = "macos", target_os = "ios"))]
        {
            if result != 0 { return Err(io::Error::last_os_error().into()); }
            return Ok(());
        }
    }
    #[cfg(windows)]
    {
        let name = backup.file_name().and_then(|name| name.to_str())
            .ok_or_else(|| anyhow!("Invalid recovery file name"))?;
        return crate::fs::rename_entry_no_replace(file, name);
    }
    #[cfg(not(any(target_os = "android", target_os = "macos", target_os = "ios", windows)))]
    Err(io::Error::new(io::ErrorKind::Unsupported, "exclusive config recovery is unavailable").into())
}

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn harden_preserved_config_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            crate::libc::O_CLOEXEC
                | crate::libc::O_NOFOLLOW
                | crate::libc::O_NONBLOCK
                | crate::libc::O_NOCTTY,
        )
        .open(path)
        .map_err(|err| {
            anyhow!(
                "Failed to open preserved config '{}' for hardening: {err}",
                path.display()
            )
        })?;
    harden_open_recovery_file(&file, path)
}

#[cfg(unix)]
fn harden_open_recovery_file(file: &fs::File, path: &Path) -> Result<()> {
    use std::os::unix::{fs::MetadataExt, io::AsRawFd};

    let metadata = file.metadata().map_err(|err| {
        anyhow!(
            "Failed to inspect preserved config '{}': {err}",
            path.display()
        )
    })?;
    if !metadata.file_type().is_file() || metadata.nlink() != 1
        || metadata.uid() != unsafe { crate::libc::geteuid() }
    {
        return Err(anyhow!(
            "Preserved config '{}' is not an owned single-link regular file",
            path.display()
        ));
    }
    if unsafe { crate::libc::fchmod(file.as_raw_fd(), 0o600 as crate::libc::mode_t) } != 0 {
        return Err(anyhow!(
            "Failed to set owner-only permissions on preserved config '{}': {}",
            path.display(),
            io::Error::last_os_error()
        ));
    }
    let metadata = file
        .metadata()
        .map_err(|err| {
            anyhow!(
                "Failed to re-check preserved config '{}': {err}",
                path.display()
            )
        })?;
    let mode = metadata.mode() & 0o777;
    if mode != 0o600 || metadata.nlink() != 1
        || metadata.uid() != unsafe { crate::libc::geteuid() }
    {
        return Err(anyhow!(
            "Preserved config '{}' ownership/link/mode verification failed (mode {:o}, expected 600)",
            path.display(),
            mode
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn harden_preserved_config_file(path: &Path) -> Result<()> {
    windows_config_acl::harden_config_file(path)
}

#[cfg(not(any(unix, windows)))]
fn harden_preserved_config_file(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(any(windows, test))]
fn windows_config_acl_sddl(user_sid: &str, inherit_to_children: bool) -> String {
    let inherit = if inherit_to_children { "OICI" } else { "" };
    let ace = |sid: &str| format!("(A;{inherit};FA;;;{sid})");
    if user_sid.eq_ignore_ascii_case("S-1-5-18") {
        format!("D:P{}", ace("SY"))
    } else {
        format!("D:P{}{}", ace("SY"), ace(user_sid))
    }
}

/// One entry of a Windows ACL.
#[cfg(any(windows, test))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WindowsAce {
    /// False only for a plain deny entry. An entry of a kind this code does not know is read as
    /// granting everything, so that it never looks harmless.
    pub(crate) allow: bool,
    pub(crate) flags: u8,
    pub(crate) mask: u32,
    /// Empty for an entry of an unknown kind.
    pub(crate) sid: String,
}

/// Whether users may see the names in a private directory of the service. They can never read or
/// change what is inside.
///
/// Explorer offers a user who may not read a folder to "permanently get access", and then gives the
/// account full control of the folder and its files. A folder users can list never gets that far.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UserListing {
    Allowed,
    /// For the configuration, which is hidden from Explorer instead. Releases that let Windows
    /// Installer create it accept no other entry than these two, and an upgrade that is rolled
    /// back returns to one of them.
    Denied,
}

/// What code relies on in a directory of the service.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Contents {
    /// Nothing: each object inside is checked before it is used, or only new names are created.
    Checked,
    /// That others cannot have exchanged one object inside for another, such as an old copy.
    /// Adding one is harmless, because each is checked before it is used. This is what users can
    /// do in a directory that merely inherited the ACL of ProgramData.
    Fixed,
    /// Every name in it: nobody else may have been able to put one there.
    Trusted,
}

/// Who owns a Windows file or directory and what its ACL says.
#[cfg(any(windows, test))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WindowsObjectSecurity {
    pub(crate) owner: String,
    pub(crate) protected: bool,
    pub(crate) aces: Vec<WindowsAce>,
}

#[cfg(any(windows, test))]
impl WindowsObjectSecurity {
    pub(crate) const SYSTEM: &'static str = "S-1-5-18";
    pub(crate) const ADMINISTRATORS: &'static str = "S-1-5-32-544";
    pub(crate) const USERS: &'static str = "S-1-5-32-545";
    pub(crate) const FULL: u32 = 0x001f_01ff;
    const LIST: u32 = 0x0012_00a9;
    // Write data or add a file, append or add a directory, write extended attributes, delete a
    // child, write attributes, delete, change the ACL, take ownership, and generic write and all.
    const CHANGE: u32 = 0x5000_0000 | 0x000d_0000 | 0x0000_0156;
    // Delete a child, change the ACL, take ownership, and generic all.
    const EXCHANGE: u32 = 0x1000_0000 | 0x000c_0000 | 0x0000_0040;
    const PROPAGATE: u8 = 0x03;
    pub(crate) const INHERIT_ONLY: u8 = 0x08;

    /// The ACLs `is_private_directory` accepts. The entry for users is not inherited, so it opens
    /// no file and no subdirectory.
    #[cfg(windows)]
    fn private_directory_sddl(listing: UserListing) -> &'static str {
        match listing {
            UserListing::Allowed => "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;BU)",
            UserListing::Denied => "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
        }
    }

    fn is_privileged(sid: &str) -> bool {
        sid.eq_ignore_ascii_case(Self::SYSTEM) || sid.eq_ignore_ascii_case(Self::ADMINISTRATORS)
    }

    fn owner_is_privileged(&self) -> bool {
        Self::is_privileged(&self.owner)
    }

    /// Whether the ACL gives anybody but SYSTEM and Administrators one of these rights on the
    /// object itself.
    fn others_have(&self, rights: u32) -> bool {
        self.aces.iter().any(|ace| {
            ace.allow
                && ace.flags & Self::INHERIT_ONLY == 0
                && ace.mask & rights != 0
                && !Self::is_privileged(&ace.sid)
        })
    }

    /// Whether others can change the object, what it contains, or the ACL itself.
    fn others_can_change(&self) -> bool {
        self.others_have(Self::CHANGE)
    }

    fn admits_others(&self) -> bool {
        self.others_have(u32::MAX)
    }

    /// Why this object may hold something SYSTEM or an administrator did not put there.
    fn distrust(&self) -> Option<String> {
        self.distrust_as(Contents::Trusted)
    }

    /// Why a directory cannot be kept for what code relies on in it.
    fn distrust_as(&self, contents: Contents) -> Option<String> {
        let rights = match contents {
            Contents::Checked => 0,
            Contents::Fixed => Self::EXCHANGE,
            Contents::Trusted => Self::CHANGE,
        };
        if !self.owner_is_privileged() {
            Some(format!("it belongs to {}", self.owner))
        } else if self.others_have(rights) {
            Some("other accounts can change it".to_owned())
        } else {
            None
        }
    }

    fn is_private_directory(&self, listing: UserListing) -> bool {
        let entry = |sid: &str, flags, mask| WindowsAce {
            allow: true,
            flags,
            mask,
            sid: sid.to_owned(),
        };
        let mut expected = vec![
            entry(Self::SYSTEM, Self::PROPAGATE, Self::FULL),
            entry(Self::ADMINISTRATORS, Self::PROPAGATE, Self::FULL),
        ];
        if listing == UserListing::Allowed {
            expected.push(entry(Self::USERS, 0, Self::LIST));
        }
        self.owner_is_privileged()
            && self.protected
            && self.aces.len() == expected.len()
            && expected.iter().all(|entry| self.aces.contains(entry))
    }

    fn is_private_file(&self) -> bool {
        let grants_full = |sid: &str| {
            self.aces
                .iter()
                .any(|ace| ace.sid == sid && ace.mask == Self::FULL)
        };
        self.owner_is_privileged()
            && self
                .aces
                .iter()
                .all(|ace| ace.allow && Self::is_privileged(&ace.sid))
            && grants_full(Self::SYSTEM)
            && grants_full(Self::ADMINISTRATORS)
    }
}

/// Compares two SDDL DACLs, ignoring the auto-inherited flag: it records how an ACL was written
/// and grants nothing.
#[cfg(any(windows, test))]
fn same_windows_dacl(left: &str, right: &str) -> bool {
    fn parts(sddl: &str) -> (String, &str) {
        let aces = sddl.find('(').unwrap_or(sddl.len());
        (sddl[..aces].replace("AI", ""), &sddl[aces..])
    }
    let ((left_flags, left_aces), (right_flags, right_aces)) = (parts(left), parts(right));
    left_flags.eq_ignore_ascii_case(&right_flags) && left_aces.eq_ignore_ascii_case(right_aces)
}

/// Who owns an open object and what its ACL says.
#[cfg(windows)]
pub(crate) fn windows_object_security(handle: winapi::shared::ntdef::HANDLE) -> std::io::Result<WindowsObjectSecurity> {
    windows_config_acl::object_security(handle)
}

/// The account of this process, unless the user has programs without its rights. Those have the same account.
#[cfg(windows)]
pub(crate) fn windows_trusted_user() -> std::io::Result<Option<String>> {
    if windows_config_acl::is_split_elevated() {
        return Ok(None);
    }
    windows_config_acl::current_user_sid_string()
        .map(Some)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, format!("{error:#}")))
}

#[cfg(windows)]
mod windows_config_acl {
    use super::{
        same_windows_dacl, windows_config_acl_sddl, windows_machine_config, Contents, UserListing,
        WindowsAce, WindowsObjectSecurity, APP_NAME,
    };
    use anyhow::{anyhow, Result};
    use std::{
        fs::{self, File},
        io::{self, Read},
        mem::{size_of, zeroed},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::{Path, PathBuf},
        ptr,
        sync::OnceLock,
    };
    use winapi::{
        shared::{
            minwindef::{DWORD, FALSE, HLOCAL, LPVOID},
            ntdef::{HANDLE, LPWSTR, PVOID},
            sddl::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            winerror::ERROR_SUCCESS,
        },
        um::{
            accctrl::SE_FILE_OBJECT,
            aclapi::GetSecurityInfo,
            errhandlingapi::GetLastError,
            fileapi::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
            handleapi::CloseHandle,
            processthreadsapi::{GetCurrentProcess, OpenProcessToken},
            securitybaseapi::{
                GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation,
                SetKernelObjectSecurity,
            },
            winbase::{
                DeregisterEventSource, LocalFree, RegisterEventSourceW, ReportEventW,
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            },
            winnt::{
                AclSizeInformation, TokenElevationType, TokenElevationTypeFull, TokenUser,
                ACCESS_ALLOWED_ACE, ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, ACE_HEADER,
                ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, EVENTLOG_WARNING_TYPE,
                FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_READ,
                FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                OWNER_SECURITY_INFORMATION, PACL, PROTECTED_DACL_SECURITY_INFORMATION,
                PSECURITY_DESCRIPTOR, PSID, READ_CONTROL, SECURITY_DESCRIPTOR_CONTROL,
                SECURITY_INFORMATION, SE_DACL_PROTECTED, TOKEN_ELEVATION_TYPE, TOKEN_QUERY,
                TOKEN_USER, WRITE_DAC,
            },
        },
    };

    struct LocalFreeGuard(HLOCAL);

    impl Drop for LocalFreeGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
            }
        }
    }

    struct HandleGuard(winapi::um::winnt::HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct SecurityDescriptor(LocalFreeGuard);

    impl SecurityDescriptor {
        pub(super) fn from_sddl(sddl: &str) -> Result<Self> {
            let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            let converted = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide_null(sddl).as_ptr(),
                    SDDL_REVISION_1 as DWORD,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            };
            if converted == FALSE || descriptor.is_null() {
                return Err(anyhow!(
                    "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: win32_error={}",
                    unsafe { GetLastError() }
                ));
            }
            Ok(Self(LocalFreeGuard(descriptor as HLOCAL)))
        }

        pub(super) fn as_ptr(&self) -> PVOID {
            self.0 .0 as PVOID
        }
    }

    /// Whether the same user also runs programs without this process's rights. Those programs
    /// control the profile, so its paths and files must not steer what this process does.
    pub(super) fn is_split_elevated() -> bool {
        static SPLIT_ELEVATED: OnceLock<bool> = OnceLock::new();
        *SPLIT_ELEVATED.get_or_init(|| match current_token_elevation_type() {
            Ok(elevation) => elevation == TokenElevationTypeFull,
            Err(err) => {
                report_event(&format!(
                    "Treating this process as elevated because its token is unreadable: {err:#}"
                ));
                true
            }
        })
    }

    fn current_token_elevation_type() -> Result<TOKEN_ELEVATION_TYPE> {
        let mut token = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == FALSE
            || token.is_null()
        {
            return Err(anyhow!("OpenProcessToken failed: win32_error={}", unsafe {
                GetLastError()
            }));
        }
        let _token_guard = HandleGuard(token);
        let mut elevation: TOKEN_ELEVATION_TYPE = 0;
        let mut length: DWORD = 0;
        if unsafe {
            GetTokenInformation(
                token,
                TokenElevationType,
                (&mut elevation as *mut TOKEN_ELEVATION_TYPE).cast(),
                size_of::<TOKEN_ELEVATION_TYPE>() as DWORD,
                &mut length,
            )
        } == FALSE
        {
            return Err(anyhow!(
                "GetTokenInformation(TokenElevationType) failed: win32_error={}",
                unsafe { GetLastError() }
            ));
        }
        Ok(elevation)
    }

    /// Returns the directory to log into, or an error if no trustworthy one exists.
    ///
    /// The file logger creates, renames and deletes by path. Where it runs with more rights than
    /// the users of the machine, it gets a pinned directory only administrators can write.
    pub(super) fn pin_log_directory(path: PathBuf) -> Result<PathBuf> {
        let service_owned = windows_machine_config::root_path().is_some();
        if !service_owned && !is_split_elevated() {
            return Ok(path);
        }
        let (log, role) = match path.file_name().and_then(|name| name.to_str()) {
            Some("log") => (path.as_path(), None),
            Some(role) => (
                path.parent()
                    .ok_or_else(|| anyhow!("log directory has no parent"))?,
                Some(role),
            ),
            None => return Err(anyhow!("log directory has no name")),
        };
        let top = if service_owned { "log" } else { "log-elevated" };
        // The logger trusts the names of old log files, so it gets a directory no other account
        // could ever add one to, or exchange.
        let mut names = match role {
            Some(_) => vec![(top, Contents::Fixed)],
            None => vec![(top, Contents::Trusted)],
        };
        names.extend(role.map(|role| (role, Contents::Trusted)));
        let pinned = if service_owned {
            windows_machine_config::pin_service_directory(&names)
        } else {
            let base = log
                .parent()
                .ok_or_else(|| anyhow!("log directory has no application directory"))?;
            windows_machine_config::pin_elevated_directory(base, &names)
        };
        pinned.map_err(|err| anyhow!("no protected log directory is available: {err}"))
    }

    /// Writes to the Application event log, which is where a service can still say that its own
    /// log or its start failed.
    pub(super) fn report_event(message: &str) {
        let source = wide_null(&APP_NAME.read().unwrap());
        let message = wide_null(message);
        let mut strings = [message.as_ptr()];
        unsafe {
            let log = RegisterEventSourceW(ptr::null(), source.as_ptr());
            if log.is_null() {
                return;
            }
            ReportEventW(
                log,
                EVENTLOG_WARNING_TYPE,
                0,
                1,
                ptr::null_mut(),
                1,
                0,
                strings.as_mut_ptr(),
                ptr::null_mut(),
            );
            DeregisterEventSource(log);
        }
    }

    /// Reads a profile's configuration file through the handle on which its ACL was verified. A file
    /// or directory of an earlier release, or a restored copy, gets that ACL first.
    pub(super) fn read_verified(path: &Path) -> Result<Option<Vec<u8>>> {
        if !pin_parent(path, false)? {
            return Ok(None);
        }
        if let Some(parent) = path.parent() {
            if parent.try_exists()? {
                open_adopted(parent, true, 0)?;
            }
        }
        if !path.try_exists()? {
            return Ok(None);
        }
        let mut file = open_adopted(path, false, FILE_GENERIC_READ)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    pub(super) fn prepare_config_path_for_store(path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("Config path '{}' has no parent directory", path.display()))?;
        if !pin_parent(path, true)? {
            return Err(anyhow!(
                "Config directory '{}' does not exist",
                parent.display()
            ));
        }
        fs::create_dir_all(parent).map_err(|err| {
            anyhow!(
                "Failed to create config directory '{}': {err}",
                parent.display()
            )
        })?;
        harden_path(parent, true)
    }

    /// For an elevated process, fixes what the names in `path`'s directory refer to before any of
    /// them is used. Returns false if that directory does not exist.
    pub(super) fn pin_parent(path: &Path, create: bool) -> Result<bool> {
        if !is_split_elevated() {
            return Ok(true);
        }
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("Config path '{}' has no parent directory", path.display()))?;
        match windows_machine_config::pin_shared_directory(parent, create) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(anyhow!(
                "Elevated access to '{}' was refused because its path is not fixed: {err}",
                parent.display()
            )),
        }
    }

    /// A directory the service reads its configuration through.
    pub(super) fn verify_machine_root_handle(handle: HANDLE) -> Result<()> {
        verify_machine_child_handle(handle, true)
    }

    /// Accepts an object only SYSTEM and Administrators can have changed. Others may be able to
    /// read it: that does not make its contents doubtful, and `maintain` ends it.
    pub(super) fn verify_machine_child_handle(
        handle: HANDLE,
        expected_directory: bool,
    ) -> Result<()> {
        let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut information) } == FALSE {
            return Err(anyhow!(
                "GetFileInformationByHandle failed for machine config object: win32_error={}",
                unsafe { GetLastError() }
            ));
        }
        let is_directory = information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        if is_directory != expected_directory
            || information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(anyhow!(
                "Machine config object type or reparse-point validation failed"
            ));
        }
        match object_security(handle)?.distrust() {
            Some(reason) => Err(anyhow!(reason)),
            None => Ok(()),
        }
    }

    pub(super) fn object_security(handle: HANDLE) -> io::Result<WindowsObjectSecurity> {
        read_object_security(handle).map_err(|err| {
            io::Error::new(
                io::ErrorKind::Other,
                format!("could not read who can access a service object: {err:#}"),
            )
        })
    }

    fn read_object_security(handle: HANDLE) -> Result<WindowsObjectSecurity> {
        let mut owner: PSID = ptr::null_mut();
        let mut dacl: PACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let result = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        let _descriptor_guard = LocalFreeGuard(descriptor as HLOCAL);
        if result != ERROR_SUCCESS || descriptor.is_null() || owner.is_null() {
            return Err(anyhow!("GetSecurityInfo failed: win32_error={result}"));
        }
        let mut control: SECURITY_DESCRIPTOR_CONTROL = 0;
        let mut revision = 0;
        if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == FALSE
        {
            return Err(anyhow!(
                "GetSecurityDescriptorControl failed: win32_error={}",
                unsafe { GetLastError() }
            ));
        }
        let everything = |flags| WindowsAce {
            allow: true,
            flags,
            mask: WindowsObjectSecurity::FULL,
            sid: String::new(),
        };
        let mut aces = Vec::new();
        if dacl.is_null() {
            // No ACL at all admits everybody.
            aces.push(WindowsAce { sid: "S-1-1-0".to_owned(), ..everything(0) });
        } else {
            let mut information: ACL_SIZE_INFORMATION = unsafe { zeroed() };
            if unsafe {
                GetAclInformation(
                    dacl,
                    (&mut information as *mut ACL_SIZE_INFORMATION).cast(),
                    size_of::<ACL_SIZE_INFORMATION>() as DWORD,
                    AclSizeInformation,
                )
            } == FALSE
            {
                return Err(anyhow!(
                    "GetAclInformation failed: win32_error={}",
                    unsafe { GetLastError() }
                ));
            }
            for index in 0..information.AceCount {
                let mut ace: LPVOID = ptr::null_mut();
                if unsafe { GetAce(dacl, index, &mut ace) } == FALSE || ace.is_null() {
                    return Err(anyhow!("GetAce failed: win32_error={}", unsafe {
                        GetLastError()
                    }));
                }
                let header = unsafe { &*(ace as *const ACE_HEADER) };
                if header.AceType != ACCESS_ALLOWED_ACE_TYPE
                    && header.AceType != ACCESS_DENIED_ACE_TYPE
                {
                    aces.push(everything(header.AceFlags));
                    continue;
                }
                // Plain allow and deny entries share one layout, which ends in the SID.
                let entry = ace as *const ACCESS_ALLOWED_ACE;
                let sid = unsafe { ptr::addr_of!((*entry).SidStart) } as PSID;
                aces.push(WindowsAce {
                    allow: header.AceType == ACCESS_ALLOWED_ACE_TYPE,
                    flags: header.AceFlags,
                    mask: unsafe { (*entry).Mask },
                    sid: sid_to_string(sid)?,
                });
            }
        }
        Ok(WindowsObjectSecurity {
            owner: sid_to_string(owner)?,
            protected: control & SE_DACL_PROTECTED != 0,
            aces,
        })
    }

    pub(super) fn private_directory_descriptor(
        listing: UserListing,
    ) -> io::Result<SecurityDescriptor> {
        SecurityDescriptor::from_sddl(WindowsObjectSecurity::private_directory_sddl(listing))
            .map_err(|err| io::Error::new(io::ErrorKind::Other, format!("{err:#}")))
    }

    /// Gives a directory the service's private ACL and, if asked, makes Administrators its owner.
    pub(super) fn make_directory_private(
        handle: HANDLE,
        listing: UserListing,
        take_ownership: bool,
    ) -> io::Result<()> {
        let owner = if take_ownership {
            OWNER_SECURITY_INFORMATION
        } else {
            0
        };
        set_security(handle, owner, &private_directory_descriptor(listing)?)?;
        if object_security(handle)?.is_private_directory(listing) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a service directory did not accept its private ACL",
            ))
        }
    }

    pub(super) fn make_file_private(handle: HANDLE) -> io::Result<()> {
        if object_security(handle)?.is_private_file() {
            return Ok(());
        }
        let descriptor = SecurityDescriptor::from_sddl("D:P(A;;FA;;;SY)(A;;FA;;;BA)")
            .map_err(|err| io::Error::new(io::ErrorKind::Other, format!("{err:#}")))?;
        set_security(handle, 0, &descriptor)
    }

    /// Sets the ACL, and the owner if `also` says so, of this one object.
    ///
    /// Microsoft advises SetSecurityInfo for files, because it also passes inheritable entries on
    /// to what a directory already contains. Here that is the danger: an entry in the directory
    /// may be a hard link somebody planted, and its file would then get the new permissions.
    fn set_security(
        handle: HANDLE,
        also: SECURITY_INFORMATION,
        descriptor: &SecurityDescriptor,
    ) -> io::Result<()> {
        if unsafe {
            SetKernelObjectSecurity(
                handle,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION | also,
                descriptor.as_ptr() as PSECURITY_DESCRIPTOR,
            )
        } == FALSE
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn harden_config_file(path: &Path) -> Result<()> {
        harden_path(path, false)
    }

    pub(super) fn verify_config_file(path: &Path) -> Result<()> {
        verify_hardened_path(path, false)
    }

    /// Opens a profile object so that its ACL is checked and changed on the object itself.
    ///
    /// An elevated process also requires it to be what the path says: not a link, a file with no
    /// other name, and owned by this user or the system. Otherwise the user's unelevated programs
    /// could have a protected file's ACL rewritten for them.
    fn open_config_object(path: &Path, directory: bool, access: DWORD) -> Result<File> {
        open_object(path, directory, access, false)
    }

    /// `owned` requires a trusted owner for an ordinary process too.
    fn open_object(path: &Path, directory: bool, access: DWORD, owned: bool) -> Result<File> {
        let elevated = is_split_elevated();
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if elevated {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        let object = fs::OpenOptions::new()
            .access_mode(access | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(path)
            .map_err(|err| anyhow!("Could not open config path '{}': {err}", path.display()))?;
        let handle = object.as_raw_handle() as HANDLE;
        let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut information) } == FALSE {
            return Err(anyhow!(
                "GetFileInformationByHandle failed for config path '{}': win32_error={}",
                path.display(),
                unsafe { GetLastError() }
            ));
        }
        if (information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory {
            return Err(anyhow!(
                "Config path '{}' has the wrong object type",
                path.display()
            ));
        }
        if elevated
            && (information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || (!directory && information.nNumberOfLinks != 1))
        {
            return Err(anyhow!("Config path '{}' is a link", path.display()));
        }
        if elevated || owned {
            let owner = object_owner(handle)?;
            let user = current_user_sid_string()?;
            let trusted = [user.as_str(), "S-1-5-18", "S-1-5-32-544"];
            if !trusted.iter().any(|sid| owner.eq_ignore_ascii_case(sid)) {
                return Err(anyhow!(
                    "Config path '{}' belongs to {owner}",
                    path.display()
                ));
            }
        }
        Ok(object)
    }

    fn object_owner(handle: HANDLE) -> Result<String> {
        let mut owner: PSID = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let result = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        let _descriptor_guard = LocalFreeGuard(descriptor as HLOCAL);
        if result != ERROR_SUCCESS || descriptor.is_null() || owner.is_null() {
            return Err(anyhow!(
                "GetSecurityInfo returned no config owner: win32_error={result}"
            ));
        }
        sid_to_string(owner)
    }

    fn harden_path(path: &Path, inherit_to_children: bool) -> Result<()> {
        let object = open_config_object(path, inherit_to_children, WRITE_DAC)?;
        let handle = object.as_raw_handle() as HANDLE;
        let expected = windows_config_acl_sddl(&current_user_sid_string()?, inherit_to_children);
        if same_windows_dacl(&object_dacl_sddl(handle, path)?, &expected) {
            return Ok(());
        }
        set_security(handle, 0, &SecurityDescriptor::from_sddl(&expected)?).map_err(|err| {
            anyhow!(
                "Could not set the ACL of config path '{}': {err}",
                path.display()
            )
        })?;
        require_dacl(handle, path, &expected)
    }

    fn verify_hardened_path(path: &Path, inherit_to_children: bool) -> Result<()> {
        open_verified(path, inherit_to_children, 0).map(drop)
    }

    /// Opens a profile object and, if it lacks the expected ACL, sets that first.
    ///
    /// Releases before this ACL, other programs and a restored backup leave the ACL that the
    /// directory passes on. Refusing such a file would cost the user every setting in it, and would
    /// not undo what another account may have written to it before. A user may also have moved the
    /// directory elsewhere and left a junction.
    fn open_adopted(path: &Path, directory: bool, access: DWORD) -> Result<File> {
        let unverified = match open_verified(path, directory, access) {
            Ok(object) => return Ok(object),
            Err(err) => err,
        };
        adopt(path, directory)
            .map_err(|err| anyhow!("{unverified:#}. Its ACL could not be repaired: {err:#}"))?;
        open_verified(path, directory, access)
    }

    fn adopt(path: &Path, directory: bool) -> Result<()> {
        let user = current_user_sid_string()?;
        let object = open_object(path, directory, WRITE_DAC, true)?;
        let handle = object.as_raw_handle() as HANDLE;
        // The new ACL admits this account and SYSTEM only, so SYSTEM must not take a user's file.
        if user == "S-1-5-18" && !object_owner(handle)?.eq_ignore_ascii_case(&user) {
            return Err(anyhow!("'{}' belongs to another account", path.display()));
        }
        let expected = windows_config_acl_sddl(&user, directory);
        set_security(handle, 0, &SecurityDescriptor::from_sddl(&expected)?)?;
        require_dacl(handle, path, &expected)
    }

    fn open_verified(path: &Path, directory: bool, access: DWORD) -> Result<File> {
        let object = open_config_object(path, directory, access)?;
        let expected = windows_config_acl_sddl(&current_user_sid_string()?, directory);
        require_dacl(object.as_raw_handle() as HANDLE, path, &expected)?;
        Ok(object)
    }

    fn require_dacl(handle: HANDLE, path: &Path, expected: &str) -> Result<()> {
        let actual = object_dacl_sddl(handle, path)?;
        if !same_windows_dacl(&actual, expected) {
            return Err(anyhow!(
                "Config ACL verification failed for '{}': expected '{}', got '{}'",
                path.display(),
                expected,
                actual
            ));
        }
        Ok(())
    }

    fn object_dacl_sddl(handle: HANDLE, path: &Path) -> Result<String> {
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let result = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut sd,
            )
        };
        let _sd_guard = LocalFreeGuard(sd as HLOCAL);
        if result != ERROR_SUCCESS || sd.is_null() {
            return Err(anyhow!(
                "GetSecurityInfo failed for config ACL '{}': win32_error={result}",
                path.display()
            ));
        }
        let mut sddl_w: LPWSTR = ptr::null_mut();
        let converted = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                sd,
                SDDL_REVISION_1 as DWORD,
                DACL_SECURITY_INFORMATION,
                &mut sddl_w,
                ptr::null_mut(),
            )
        };
        if converted == FALSE || sddl_w.is_null() {
            return Err(anyhow!(
                "Could not serialize config ACL '{}': win32_error={}",
                path.display(),
                unsafe { GetLastError() }
            ));
        }
        let _sddl_guard = LocalFreeGuard(sddl_w as HLOCAL);
        let mut len = 0usize;
        while unsafe { *sddl_w.add(len) } != 0 {
            len += 1;
        }
        String::from_utf16(unsafe { std::slice::from_raw_parts(sddl_w, len) }).map_err(Into::into)
    }

    pub(super) fn current_user_sid_string() -> Result<String> {
        let mut token = ptr::null_mut();
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == FALSE || token.is_null() {
            return Err(anyhow!(
                "OpenProcessToken failed while securing config ACL: win32_error={}",
                unsafe { GetLastError() }
            ));
        }
        let _token_guard = HandleGuard(token);

        let mut len: DWORD = 0;
        unsafe {
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut len);
        }
        if len == 0 {
            return Err(anyhow!(
                "GetTokenInformation(TokenUser) returned no buffer length while securing config ACL: win32_error={}",
                unsafe { GetLastError() }
            ));
        }

        let mut buf = vec![0u8; len as usize];
        let read = unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as LPVOID, len, &mut len)
        };
        if read == FALSE {
            return Err(anyhow!(
                "GetTokenInformation(TokenUser) failed while securing config ACL: win32_error={}",
                unsafe { GetLastError() }
            ));
        }

        let token_user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        let sid = token_user.User.Sid;
        if sid.is_null() {
            return Err(anyhow!(
                "Current process token has no user SID while securing config ACL"
            ));
        }
        sid_to_string(sid)
    }

    pub(super) fn current_process_is_local_system() -> Result<bool> {
        Ok(current_user_sid_string()?.eq_ignore_ascii_case("S-1-5-18"))
    }

    fn sid_to_string(sid: PSID) -> Result<String> {
        let mut sid_w: LPWSTR = ptr::null_mut();
        let converted = unsafe { ConvertSidToStringSidW(sid, &mut sid_w) };
        if converted == FALSE || sid_w.is_null() {
            return Err(anyhow!(
                "ConvertSidToStringSidW failed while securing config ACL: win32_error={}",
                unsafe { GetLastError() }
            ));
        }
        let _sid_guard = LocalFreeGuard(sid_w as HLOCAL);
        let mut len = 0usize;
        while unsafe { *sid_w.add(len) } != 0 {
            len += 1;
        }
        let sid_slice = unsafe { std::slice::from_raw_parts(sid_w, len) };
        String::from_utf16(sid_slice)
            .map_err(|err| anyhow!("ConvertSidToStringSidW returned invalid UTF-16: {err}"))
    }

    fn wide_null(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfigLoadStatus {
    Loaded,
    NotFound,
    Corrupt,
    TransientError,
}

struct ConfigLoad<T> {
    value: T,
    status: ConfigLoadStatus,
}

impl<T> ConfigLoad<T> {
    fn new(value: T, status: ConfigLoadStatus) -> Self {
        Self { value, status }
    }

    fn into_value(self) -> T {
        self.value
    }
}

#[cfg(unix)]
fn checked_config_file_name(path: &Path) -> crate::ResultType<&std::ffi::OsStr> {
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= crate::libc::PATH_MAX as usize {
        return Err(io::Error::from_raw_os_error(crate::libc::ENAMETOOLONG).into());
    }
    if bytes.contains(&0) {
        return Err(anyhow!("Configuration path contains a NUL byte"));
    }
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("Configuration path has no file name"))?;
    if bytes.rsplit(|byte| *byte == b'/').next() != Some(name.as_bytes()) {
        return Err(anyhow!("Invalid configuration file path component"));
    }
    Ok(name)
}

#[cfg(target_os = "linux")]
fn open_existing_config_parent(path: &Path) -> crate::ResultType<Option<fs::File>> {
    use std::{
        ffi::{CStr, CString},
        os::unix::{
            ffi::OsStrExt,
            io::{AsRawFd, FromRawFd},
        },
        path::Component,
    };

    fn open_directory(parent: i32, name: &CStr) -> io::Result<fs::File> {
        let fd = unsafe {
            crate::libc::openat(
                parent,
                name.as_ptr(),
                crate::libc::O_PATH
                    | crate::libc::O_DIRECTORY
                    | crate::libc::O_NOFOLLOW
                    | crate::libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { fs::File::from_raw_fd(fd) })
        }
    }

    checked_config_file_name(path)?;
    let path = path
        .parent()
        .ok_or_else(|| anyhow!("Configuration path has no parent directory"))?;
    let path = linux_directory::without_links(path)?;
    let mut names = Vec::new();
    for component in path.components() {
        let name = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(name) => CString::new(name.as_bytes())?,
            Component::ParentDir | Component::Prefix(_) => {
                return Err(anyhow!("Invalid configuration directory path component"));
            }
        };
        names.push(name);
    }
    let start = CString::new(if path.is_absolute() { "/" } else { "." })?;
    let mut parent = open_directory(crate::libc::AT_FDCWD, &start)?;
    for name in names {
        match open_directory(parent.as_raw_fd(), &name) {
            Ok(next) => parent = next,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(parent))
}

#[derive(Debug)]
enum ConfigReadFailure {
    Corrupt,
    Unreadable,
}

/// The saved settings of a host, or the user's defaults that they build on, could not be read. They
/// may hold a choice that protects the user, such as view-only, so the caller must not pass over this.
#[derive(Debug)]
pub struct HostSettingsError {
    path: PathBuf,
    failure: ConfigReadFailure,
}

impl std::fmt::Display for HostSettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The saved settings for this host could not be read. The file was left as it is: {}. ",
            self.path.display()
        )?;
        f.write_str(match self.failure {
            ConfigReadFailure::Corrupt => "Its contents are damaged. ",
            ConfigReadFailure::Unreadable if cfg!(unix) => {
                "It must be a regular file that belongs to you and that nobody else can write to. "
            }
            ConfigReadFailure::Unreadable => "Its permissions do not allow RustDesk to trust it. ",
        })?;
        f.write_str(if cfg!(any(target_os = "android", target_os = "ios")) {
            "Clearing the data of this app removes it."
        } else {
            "Repair it, restore it from a backup, or delete it to start again with the defaults."
        })
    }
}

impl std::error::Error for HostSettingsError {}

struct ConfigFileRead<'a> {
    path: &'a Path,
    bytes: Vec<u8>,
    #[cfg(target_os = "linux")]
    /// There is none in memory.
    source: Option<LinuxConfigReadSource>,
}

#[cfg(target_os = "linux")]
struct LinuxConfigReadSource {
    file: fs::File,
    parent: fs::File,
    name: std::ffi::CString,
}

#[cfg(target_os = "linux")]
impl LinuxConfigReadSource {
    fn named_metadata(&self, name: &std::ffi::CStr) -> io::Result<crate::libc::stat> {
        use std::os::unix::io::AsRawFd;

        let mut metadata = std::mem::MaybeUninit::uninit();
        let result = unsafe { crate::libc::fstatat(
            self.parent.as_raw_fd(), name.as_ptr(), metadata.as_mut_ptr(),
            crate::libc::AT_SYMLINK_NOFOLLOW,
        ) };
        if result != 0 { return Err(io::Error::last_os_error()); }
        Ok(unsafe { metadata.assume_init() })
    }

    fn require_named_source(&self, name: &std::ffi::CStr) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        let source = self.file.metadata()?;
        let named = self.named_metadata(name)?;
        if !source.is_file() || source.nlink() != 1
            || source.uid() != unsafe { crate::libc::geteuid() }
            || named.st_mode & crate::libc::S_IFMT != crate::libc::S_IFREG
            || named.st_nlink != 1
            || named.st_dev as u64 != source.dev() || named.st_ino as u64 != source.ino()
        {
            return Err(anyhow!("Configuration recovery entry no longer names its owned read source"));
        }
        Ok(())
    }

    fn preserve(self, backup: &Path, before_harden: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        use std::os::unix::{ffi::OsStrExt, io::{AsRawFd, FromRawFd}};

        let name = backup.file_name().ok_or_else(|| anyhow!("Recovery path has no file name"))?;
        let name = std::ffi::CString::new(name.as_bytes())?;
        let fd = unsafe { crate::libc::openat(
            self.parent.as_raw_fd(), b".\0".as_ptr() as *const crate::libc::c_char,
            crate::libc::O_RDONLY | crate::libc::O_DIRECTORY | crate::libc::O_CLOEXEC | crate::libc::O_NOFOLLOW,
        ) };
        if fd < 0 { return Err(io::Error::last_os_error().into()); }
        let sync_parent = unsafe { fs::File::from_raw_fd(fd) };
        self.require_named_source(&self.name)?;
        let result = unsafe { crate::libc::syscall(
            crate::libc::SYS_renameat2,
            self.parent.as_raw_fd(), self.name.as_ptr(),
            self.parent.as_raw_fd(), name.as_ptr(), crate::libc::RENAME_NOREPLACE,
        ) };
        if result != 0 { return Err(io::Error::last_os_error().into()); }
        let finality = (|| -> Result<()> {
            before_harden(backup)?;
            self.require_named_source(&name)?;
            harden_open_recovery_file(&self.file, backup)?;
            self.file.sync_all()?;
            sync_parent.sync_all()?;
            self.require_named_source(&name)?;
            match self.named_metadata(&self.name) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(anyhow!("Old-name absence is uncertain: {error}")),
                Ok(_) => Err(anyhow!("The old source name is present again")),
            }
        })();
        finality.map_err(|error| anyhow!("Recovery rename completed, but hardening/finality is uncertain: {error}"))
    }
}

fn read_config_record(path: &Path) -> io::Result<ConfigFileRead<'_>> {
    read_config_record_at(path, None)
}

fn read_config_record_at<'a>(path: &'a Path, _parent: Option<&fs::File>) -> io::Result<ConfigFileRead<'a>> {
    if let Some(files) = memory::instead_of_files() {
        return files.read(path);
    }
    #[cfg(windows)]
    let bytes = if windows_machine_config::contains(path) {
        windows_machine_config::read(path)
    } else {
        windows_config_acl::read_verified(path)
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err.to_string()))?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    };
    #[cfg(unix)]
    let record = (|| -> io::Result<ConfigFileRead<'_>> {
        use std::os::unix::fs::MetadataExt;

        /// What others could write counts only if they could not reach it.
        fn verify_metadata(metadata: &fs::Metadata, parent: &fs::Metadata) -> io::Result<()> {
            use std::os::unix::fs::MetadataExt;

            let user = unsafe { crate::libc::geteuid() };
            let parent_is_private = parent.uid() == user && parent.mode() & 0o077 == 0;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Configuration is not a single-link regular file",
                ));
            }
            if metadata.uid() != user || (metadata.mode() & 0o022 != 0 && !parent_is_private) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Configuration ownership or write permissions are unsafe",
                ));
            }
            Ok(())
        }

        #[cfg(target_os = "linux")]
        let (mut file, parent, name) = {
            use std::{
                ffi::CString,
                os::unix::{
                    ffi::OsStrExt,
                    fs::OpenOptionsExt,
                    io::{AsRawFd, FromRawFd},
                },
            };

            let parent = match _parent {
                Some(parent) => parent.try_clone()?,
                None => open_existing_config_parent(path)
                    .map_err(|err| io::Error::new(io::ErrorKind::Other, err.to_string()))?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
            };
            let name = path.file_name().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Configuration path has no file name",
                )
            })?;
            let name = CString::new(name.as_bytes())
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
            let fd = unsafe {
                crate::libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    crate::libc::O_PATH
                        | crate::libc::O_NOFOLLOW
                        | crate::libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let source = unsafe { fs::File::from_raw_fd(fd) };
            let metadata = source.metadata()?;
            verify_metadata(&metadata, &parent.metadata()?)?;

            let descriptors = fs::OpenOptions::new().read(true)
                .custom_flags(crate::libc::O_PATH | crate::libc::O_DIRECTORY
                    | crate::libc::O_NOFOLLOW | crate::libc::O_CLOEXEC)
                .open("/proc/thread-self/fd")
                // Not the kind "not found": that would mean that there are no settings, and here it is /proc that is missing.
                .map_err(|err| io::Error::new(io::ErrorKind::Other, format!("no settings can be read without /proc: {err}")))?;
            let mut filesystem = std::mem::MaybeUninit::<crate::libc::statfs>::uninit();
            if unsafe { crate::libc::fstatfs(descriptors.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { filesystem.assume_init() }.f_type as u64 != crate::libc::PROC_SUPER_MAGIC as u64 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                    "Configuration descriptor directory is not procfs"));
            }
            let descriptor = CString::new(source.as_raw_fd().to_string())
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
            // This kernel alias reopens the admitted inode without resolving its original name.
            let fd = unsafe { crate::libc::openat(
                descriptors.as_raw_fd(), descriptor.as_ptr(),
                crate::libc::O_RDONLY | crate::libc::O_NONBLOCK
                    | crate::libc::O_NOCTTY | crate::libc::O_CLOEXEC,
            ) };
            if fd < 0 { return Err(io::Error::last_os_error()); }
            let file = unsafe { fs::File::from_raw_fd(fd) };
            let reopened = file.metadata()?;
            if (metadata.dev(), metadata.ino()) != (reopened.dev(), reopened.ino()) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                    "Configuration source changed during descriptor reopening"));
            }
            (file, parent, name)
        };
        #[cfg(not(target_os = "linux"))]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
                .open(path)?
        };
        #[cfg(target_os = "linux")]
        let parent_metadata = parent.metadata()?;
        #[cfg(not(target_os = "linux"))]
        let parent_metadata = fs::metadata(path.parent().unwrap_or_else(|| Path::new(".")))?;
        verify_metadata(&file.metadata()?, &parent_metadata)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(ConfigFileRead {
            path, bytes,
            #[cfg(target_os = "linux")]
            source: Some(LinuxConfigReadSource { file, parent, name }),
        })
    })();
    #[cfg(not(any(unix, windows)))]
    let bytes = fs::read(path);
    #[cfg(not(unix))]
    let record = bytes.map(|bytes| ConfigFileRead { path, bytes });
    record
}

fn read_config_file<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, ConfigReadFailure> {
    read_config_file_at(path, None)
}

fn read_config_file_at<T: serde::de::DeserializeOwned>(
    path: &Path, parent: Option<&fs::File>,
) -> Result<Option<T>, ConfigReadFailure> {
    match read_config_record_at(path, parent) {
        Ok(record) => {
            let text = std::str::from_utf8(&record.bytes)
                .map_err(|_| ConfigReadFailure::Corrupt)?;
            toml::from_str(text)
                .map(Some)
                .map_err(|_| ConfigReadFailure::Corrupt)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ConfigReadFailure::Unreadable),
    }
}

fn read_config_view<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
) -> crate::ResultType<T> {
    read_config_file(path)
        .map(|value| value.unwrap_or_default())
        .map_err(|_| anyhow!("Failed to read configuration view"))
}

pub fn load_path<T: serde::de::DeserializeOwned + Default>(
    file: PathBuf,
) -> T {
    load_path_with_status(file).into_value()
}

fn load_path_with_status<
    T: serde::de::DeserializeOwned + Default,
>(
    file: PathBuf,
) -> ConfigLoad<T> {
    load_path_with_status_after_read(file, || {})
}

fn load_path_with_status_after_read<T: serde::de::DeserializeOwned + Default>(
    file: PathBuf, after_read: impl FnOnce(),
) -> ConfigLoad<T> {
    #[cfg(windows)]
    if windows_machine_config::contains(&file) {
        return match windows_machine_config::read(&file) {
            Ok(bytes) => match std::str::from_utf8(&bytes)
                .ok()
                .and_then(|value| toml::from_str(value).ok())
            {
                Some(config) => ConfigLoad::new(config, ConfigLoadStatus::Loaded),
                None => {
                    log::error!(
                        "Machine config '{}' is corrupt; preserving it and failing closed",
                        file.display()
                    );
                    if let Err(err) = windows_machine_config::preserve_corrupt(&file) {
                        log::error!(
                            "Could not preserve corrupt machine config '{}': {err}",
                            file.display()
                        );
                        ConfigLoad::new(T::default(), ConfigLoadStatus::TransientError)
                    } else {
                        ConfigLoad::new(T::default(), ConfigLoadStatus::Corrupt)
                    }
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                ConfigLoad::new(T::default(), ConfigLoadStatus::NotFound)
            }
            Err(err) => {
                log::error!(
                    "Machine config '{}' could not be read through its retained root: {err}",
                    file.display()
                );
                ConfigLoad::new(T::default(), ConfigLoadStatus::TransientError)
            }
        };
    }
    let record = match read_config_record(&file) {
        Ok(record) => record,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return ConfigLoad::new(T::default(), ConfigLoadStatus::NotFound);
        }
        Err(_) => {
            log::error!(
                "Config '{}' could not be read; leaving it untouched and starting from defaults",
                file.display()
            );
            return ConfigLoad::new(T::default(), ConfigLoadStatus::TransientError);
        }
    };
    after_read();
    let text = match std::str::from_utf8(&record.bytes) {
        Ok(text) => text,
        Err(_) => {
            log::error!(
                "Config '{}' is not valid UTF-8; leaving it untouched and starting from defaults",
                file.display()
            );
            return ConfigLoad::new(T::default(), ConfigLoadStatus::TransientError);
        }
    };
    match toml::from_str(text) {
        Ok(config) => ConfigLoad::new(config, ConfigLoadStatus::Loaded),
        Err(_) => {
            log::error!(
                "Config '{}' is unparseable; preserving it and starting from defaults",
                file.display()
            );
            if let Err(err) = record.preserve_corrupt() {
                log::error!("Could not preserve corrupt config '{}': {err}", file.display());
                return ConfigLoad::new(T::default(), ConfigLoadStatus::TransientError);
            }
            ConfigLoad::new(T::default(), ConfigLoadStatus::Corrupt)
        }
    }
}

#[inline]
pub fn store_path<T: serde::Serialize>(path: PathBuf, cfg: T) -> crate::ResultType<()> {
    let serialized = toml::to_string_pretty(&cfg)?;
    store_config_bytes_transaction(&path, serialized.as_bytes(), ConfigStoreFault::None)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfigStoreFault {
    None,
    BeforeReplace,
    AfterReplace,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplacementFailureReconciliation {
    NewAuthoritative,
    NotNew,
}

#[cfg(any(windows, test))]
fn reconcile_replacement_failure(
    observed: Option<&[u8]>,
    intended: &[u8],
) -> ReplacementFailureReconciliation {
    if observed == Some(intended) {
        ReplacementFailureReconciliation::NewAuthoritative
    } else {
        ReplacementFailureReconciliation::NotNew
    }
}

fn config_temp_file_name(path: &Path, attempt: u32) -> Result<String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("Config path '{}' has no file name", path.display()))?;
    // Different leading bytes keep the temporary and destination components distinct.
    let prefix = if name.as_encoded_bytes().starts_with(b".") {
        "_"
    } else {
        "."
    };
    Ok(format!(
        "{prefix}config.tmp.{}.{}.{}",
        std::process::id(),
        stamp,
        attempt
    ))
}

fn store_config_bytes_transaction(path: &Path, data: &[u8], fault: ConfigStoreFault) -> Result<()> {
    store_config_bytes_without(path, data, fault, None)
}

/// Whether the file system has kept what was written. Only then may the old file go.
fn require_written(file: &mut fs::File, data: &[u8]) -> io::Result<()> {
    use std::io::Seek;

    let mut written = Vec::with_capacity(data.len());
    file.seek(io::SeekFrom::Start(0))?;
    file.read_to_end(&mut written)?;
    if written != data {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a new config file does not hold what was written",
        ));
    }
    Ok(())
}

/// For settings that say something by not being there.
fn remove_path(path: &Path) -> io::Result<()> {
    if let Some(mut files) = memory::instead_of_files() {
        files.remove(path);
        drop(files);
        beside::follow(path);
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Replaces a file, and removes `obsolete` beside it when the new file is complete, but before it
/// takes its place.
fn store_config_bytes_without(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    obsolete: Option<&Path>,
) -> Result<()> {
    if let Some(mut files) = memory::instead_of_files() {
        files.write(path, data);
        if let Some(obsolete) = obsolete {
            files.remove(obsolete);
        }
        drop(files);
        beside::follow(path);
        return Ok(());
    }
    replace_config_file_without(path, data, fault, obsolete)
}

#[cfg(unix)]
fn replace_config_file_without(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    obsolete: Option<&Path>,
) -> Result<()> {
    use std::os::unix::{ffi::OsStrExt, io::AsRawFd};

    let obsolete = match obsolete {
        Some(path) => Some(std::ffi::CString::new(checked_config_file_name(path)?.as_bytes())?),
        None => None,
    };
    store_config_bytes_transaction_unix(
        path,
        data,
        fault,
        &report_unsynced_directory,
        &|parent, _, _| {
            let Some(name) = &obsolete else {
                return Ok(());
            };
            if unsafe { crate::libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(anyhow!("Failed to remove an obsolete config file: {err}"));
                }
            }
            // The replacement that follows syncs the folder again and says so if that fails.
            parent.sync_all().ok();
            Ok(())
        },
    )
}

/// The new settings are in place and in use. Some file systems cannot sync a directory, and only a
/// power failure within the next seconds could bring the old settings back.
#[cfg(unix)]
fn report_unsynced_directory(message: &str) -> Result<()> {
    log::error!("The settings were saved, but {message}");
    Ok(())
}

#[cfg(unix)]
fn store_config_bytes_transaction_unix(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    fatal_after_replace: &dyn Fn(&str) -> Result<()>,
    before_replace: &dyn Fn(&fs::File, &std::ffi::CStr, &fs::File) -> Result<()>,
) -> Result<()> {
    store_config_bytes_transaction_unix_at(path, data, fault, fatal_after_replace, before_replace, None)
}

#[cfg(unix)]
fn store_config_bytes_transaction_unix_at(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    fatal_after_replace: &dyn Fn(&str) -> Result<()>,
    before_replace: &dyn Fn(&fs::File, &std::ffi::CStr, &fs::File) -> Result<()>,
    retained_parent: Option<&fs::File>,
) -> Result<()> {
    use std::{
        ffi::{CStr, CString, OsStr},
        os::unix::{
            ffi::OsStrExt,
            io::{AsRawFd, FromRawFd},
        },
    };

    fn component(value: &OsStr, context: &str) -> Result<CString> {
        CString::new(value.as_bytes())
            .map_err(|err| anyhow!("Invalid {context} path component: {err}"))
    }

    #[cfg(target_os = "linux")]
    fn open_parent(path: &Path) -> Result<fs::File> {
        linux_directory::open_parent(path)
    }

    #[cfg(not(target_os = "linux"))]
    fn open_parent(path: &Path) -> Result<fs::File> {
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("Config path '{}' has no parent directory", path.display()))?;

        #[cfg(target_os = "android")]
        let trusted_root = Some(android_app_dir()?);
        #[cfg(not(target_os = "android"))]
        let trusted_root: Option<PathBuf> = None;

        let component_root = match trusted_root.as_deref() {
            // Android owns the prefix leading to its app-private directory and has used both a
            // symlink and a bind mount at /data/user/0. Open that exact platform-supplied root in
            // one operation, verify the resulting app-owned directory below, and keep every
            // application-controlled descendant on the descriptor-relative no-follow walk.
            Some(root) => parent.strip_prefix(root).map_err(|_| {
                anyhow!(
                    "Config path '{}' is outside the Android app directory",
                    path.display()
                )
            })?,
            None => parent,
        };
        let mut names = Vec::new();
        for part in component_root.components() {
            match part {
                std::path::Component::RootDir | std::path::Component::CurDir => {}
                std::path::Component::Normal(name) => names.push(name),
                std::path::Component::ParentDir | std::path::Component::Prefix(_) => {
                    return Err(anyhow!(
                        "Config path '{}' contains an unsupported parent component",
                        path.display()
                    ));
                }
            }
        }

        #[cfg(any(target_os = "android", target_os = "linux"))]
        fn directory_access_flag(final_parent: bool) -> crate::libc::c_int {
            if final_parent {
                crate::libc::O_RDONLY
            } else {
                crate::libc::O_PATH
            }
        }

        #[cfg(not(any(target_os = "android", target_os = "linux")))]
        fn directory_access_flag(_final_parent: bool) -> crate::libc::c_int {
            crate::libc::O_RDONLY
        }

        fn open_directory(
            parent_fd: Option<i32>,
            name: &CStr,
            final_parent: bool,
        ) -> io::Result<fs::File> {
            let flags = directory_access_flag(final_parent)
                | crate::libc::O_DIRECTORY
                | crate::libc::O_CLOEXEC
                | crate::libc::O_NOFOLLOW;
            let fd = unsafe {
                match parent_fd {
                    Some(parent_fd) => crate::libc::openat(parent_fd, name.as_ptr(), flags),
                    None => crate::libc::open(name.as_ptr(), flags),
                }
            };
            if fd < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(unsafe { fs::File::from_raw_fd(fd) })
            }
        }

        let start = match trusted_root.as_deref() {
            Some(root) => root.as_os_str(),
            None if parent.is_absolute() => OsStr::new("/"),
            None => OsStr::new("."),
        };
        let start = component(start, "config directory root")?;
        let mut dir = open_directory(None, &start, names.is_empty()).map_err(|err| {
            anyhow!("Failed to open config directory root without following links: {err}")
        })?;
        if trusted_root.is_some() {
            use std::os::unix::fs::MetadataExt;

            let metadata = dir.metadata()?;
            if !metadata.file_type().is_dir()
                || metadata.uid() != unsafe { crate::libc::geteuid() }
                || metadata.gid() != unsafe { crate::libc::getegid() }
                || metadata.mode() & 0o7002 != 0
            {
                return Err(anyhow!(
                    "Android app directory failed directory/owner/group/world-write verification"
                ));
            }
        }

        let count = names.len();
        for (index, name) in names.into_iter().enumerate() {
            let name = component(name, "config directory")?;
            let final_parent = index + 1 == count;
            match open_directory(Some(dir.as_raw_fd()), &name, final_parent) {
                Ok(next) => dir = next,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    let made = unsafe {
                        crate::libc::mkdirat(
                            dir.as_raw_fd(),
                            name.as_ptr(),
                            0o700 as crate::libc::mode_t,
                        )
                    };
                    if made != 0 {
                        let create_error = io::Error::last_os_error();
                        if create_error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(anyhow!(
                                "Failed to create config directory component: {create_error}"
                            ));
                        }
                    }
                    dir = open_directory(Some(dir.as_raw_fd()), &name, final_parent).map_err(
                        |open_error| {
                            anyhow!(
                                "Failed to open newly available config directory component without following links: {open_error}"
                            )
                        },
                    )?;
                }
                Err(err) => {
                    return Err(anyhow!(
                        "Failed to open config directory component {index} without following links: {err}"
                    ));
                }
            }
        }
        Ok(dir)
    }

    fn verify_file(file: &fs::File, path: &Path) -> Result<fs::Metadata> {
        use std::os::unix::fs::MetadataExt;

        let metadata = file.metadata()?;
        if !metadata.file_type().is_file()
            || metadata.uid() != unsafe { crate::libc::geteuid() }
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
        {
            return Err(anyhow!(
                "Config file '{}' failed regular-file/owner/mode/link verification",
                path.display()
            ));
        }
        Ok(metadata)
    }

    fn verify_temp_entry(
        parent_fd: i32,
        name: &CStr,
        file: &fs::File,
        path: &Path,
    ) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        let opened = verify_file(file, path)?;
        let mut named = std::mem::MaybeUninit::<crate::libc::stat>::uninit();
        if unsafe {
            crate::libc::fstatat(
                parent_fd,
                name.as_ptr(),
                named.as_mut_ptr(),
                crate::libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(anyhow!(
                "Failed to inspect temporary config entry: {}",
                io::Error::last_os_error()
            ));
        }
        let named = unsafe { named.assume_init() };
        if named.st_dev as u64 != opened.dev() || named.st_ino as u64 != opened.ino() {
            return Err(anyhow!(
                "Temporary config entry no longer names the retained file"
            ));
        }
        Ok(())
    }

    fn sync_temp_file(file: &fs::File) -> Result<()> {
        file.sync_all()?;
        #[cfg(target_os = "macos")]
        if unsafe { crate::libc::fcntl(file.as_raw_fd(), crate::libc::F_FULLFSYNC) } != 0 {
            return Err(anyhow!(
                "F_FULLFSYNC failed for temporary config file: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn retire_temp(parent: &fs::File, name: &CStr, file: &fs::File, path: &Path) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        if file.metadata()?.nlink() == 0 {
            return Ok(());
        }
        let parent_fd = parent.as_raw_fd();
        verify_temp_entry(parent_fd, name, file, path)?;
        if unsafe { crate::libc::unlinkat(parent_fd, name.as_ptr(), 0) } != 0 {
            return Err(anyhow!(
                "Failed to remove temporary config file: {}",
                io::Error::last_os_error()
            ));
        }
        parent.sync_all()?;
        if file.metadata()?.nlink() != 0 {
            return Err(anyhow!("Temporary config file still has links after cleanup"));
        }
        Ok(())
    }

    let final_name = component(checked_config_file_name(path)?, "config file")?;
    let parent = match retained_parent {
        Some(parent) => parent.try_clone()?,
        None => open_parent(path)?,
    };
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;

        let metadata = parent.metadata()?;
        if !metadata.file_type().is_dir()
            || metadata.uid() != unsafe { crate::libc::geteuid() }
            || metadata.mode() & 0o022 != 0
        {
            return Err(anyhow!(
                "Config directory failed ownership/write-permission verification"
            ));
        }
    }
    let parent_fd = parent.as_raw_fd();

    for attempt in 0..128 {
        let temp_name = CString::new(config_temp_file_name(path, attempt)?)?;
        let fd = unsafe {
            crate::libc::openat(
                parent_fd,
                temp_name.as_ptr(),
                crate::libc::O_RDWR
                    | crate::libc::O_CREAT
                    | crate::libc::O_EXCL
                    | crate::libc::O_CLOEXEC
                    | crate::libc::O_NOFOLLOW,
                0o600 as crate::libc::c_uint,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::AlreadyExists {
                continue;
            }
            return Err(anyhow!("Failed to create temporary config file: {err}"));
        }
        let mut temp = unsafe { fs::File::from_raw_fd(fd) };
        let mut published = false;
        let transaction = (|| -> Result<()> {
            if unsafe { crate::libc::fchmod(fd, 0o600 as crate::libc::mode_t) } != 0 {
                return Err(anyhow!(
                    "Failed to set temporary config permissions: {}",
                    io::Error::last_os_error()
                ));
            }
            verify_file(&temp, path)?;
            temp.write_all(data)?;
            sync_temp_file(&temp)?;
            require_written(&mut temp, data)?;
            before_replace(&parent, &temp_name, &temp)?;
            if fault == ConfigStoreFault::BeforeReplace {
                return Err(anyhow!("injected config failure before replacement"));
            }
            verify_temp_entry(parent_fd, &temp_name, &temp, path)?;
            if unsafe {
                crate::libc::renameat(
                    parent_fd,
                    temp_name.as_ptr(),
                    parent_fd,
                    final_name.as_ptr(),
                )
            } != 0
            {
                return Err(anyhow!(
                    "Failed to atomically replace config '{}': {}",
                    path.display(),
                    io::Error::last_os_error()
                ));
            }
            published = true;
            if fault == ConfigStoreFault::AfterReplace {
                return fatal_after_replace("injected failure before parent-directory sync");
            }
            let mut last_sync_error = None;
            for _ in 0..16 {
                match parent.sync_all() {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        last_sync_error = Some(err);
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
            }
            let message = format!(
                "could not sync parent directory for '{}' after replacement: {}",
                path.display(),
                last_sync_error
                    .map(|err| err.to_string())
                    .unwrap_or_else(|| "unknown sync failure".to_owned())
            );
            fatal_after_replace(&message)
        })();
        if let Err(error) = transaction {
            if published {
                return Err(error);
            }
            return match retire_temp(&parent, &temp_name, &temp, path) {
                Ok(()) => Err(error),
                Err(cleanup) => Err(anyhow!("{error}; cleanup also failed: {cleanup}")),
            };
        }
        return Ok(());
    }
    Err(anyhow!(
        "Could not allocate a temporary config file for '{}'",
        path.display()
    ))
}

#[cfg(windows)]
fn replace_config_file_without(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    obsolete: Option<&Path>,
) -> Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
    use winapi::um::{
        errhandlingapi::GetLastError,
        winbase::{
            MoveFileExW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        },
        winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE},
    };

    if windows_machine_config::contains(path) {
        return windows_machine_config::store(path, data, fault, obsolete);
    }
    windows_config_acl::prepare_config_path_for_store(path)?;
    for attempt in 0..128 {
        let temp_name = config_temp_file_name(path, attempt)?;
        let temp_path = path.with_file_name(temp_name);
        let mut temp = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            // Without delete sharing the name stays with this file while its ACL is set by path.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(anyhow!("Failed to create temporary config file: {err}")),
        };
        let pre_replace = (|| -> Result<()> {
            windows_config_acl::harden_config_file(&temp_path)?;
            windows_config_acl::verify_config_file(&temp_path)?;
            temp.write_all(data)?;
            temp.sync_all()?;
            require_written(&mut temp, data)?;
            if fault == ConfigStoreFault::BeforeReplace {
                return Err(anyhow!("injected config failure before replacement"));
            }
            if let Some(obsolete) = obsolete {
                match fs::remove_file(obsolete) {
                    Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
                    _ => {}
                }
            }
            Ok(())
        })();
        drop(temp);
        if let Err(error) = pre_replace {
            return match fs::remove_file(&temp_path) {
                Ok(()) => Err(error),
                Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => Err(error),
                Err(cleanup) => Err(anyhow!(
                    "{error}; temporary credential cleanup also failed: {cleanup}"
                )),
            };
        }

        let temp_w: Vec<u16> = temp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let path_w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        if unsafe {
            MoveFileExW(
                temp_w.as_ptr(),
                path_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            let error = unsafe { GetLastError() };
            match fs::remove_file(&temp_path) {
                Ok(()) => {
                    return Err(anyhow!(
                        "Failed to atomically replace config '{}': win32_error={error}",
                        path.display()
                    ));
                }
                Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => {}
                Err(cleanup) => {
                    return Err(anyhow!(
                        "MoveFileExW failed and temporary config cleanup failed: win32_error={error}, cleanup={cleanup}"
                    ));
                }
            }

            // The source name was consumed despite the reported failure. Exact no-follow
            // readback determines whether the intended bytes became authoritative; inability to
            // read a definitive state is fatal because returning either Applied or failure would
            // be an unsupported durability claim.
            let observed = (|| -> Result<Vec<u8>> {
                let mut committed = fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)?;
                let mut observed = Vec::new();
                committed.read_to_end(&mut observed)?;
                Ok(observed)
            })();
            let observed = match observed {
                Ok(observed) => observed,
                Err(readback) => {
                    log::error!(
                        "MoveFileExW consumed the temporary config name but final-state readback failed; refusing an ambiguous mutation result: path='{}', win32_error={error}, readback={readback}",
                        path.display()
                    );
                    std::process::abort();
                }
            };
            if reconcile_replacement_failure(Some(&observed), data)
                == ReplacementFailureReconciliation::NewAuthoritative
            {
                log::error!(
                    "MoveFileExW reported failure after the new config became authoritative; refusing to continue without proven write-through durability: path='{}', win32_error={error}",
                    path.display()
                );
                std::process::abort();
            }
            return Err(anyhow!(
                "Failed to atomically replace config '{}': win32_error={error}",
                path.display()
            ));
        }
        // MOVEFILE_WRITE_THROUGH is the replacement durability barrier. The temp inode's DACL
        // and contents were verified and flushed before this call, so no fallible metadata or
        // readback step remains after the successful point of no return.
        let _ = fault;
        return Ok(());
    }
    Err(anyhow!(
        "Could not allocate a temporary config file for '{}'",
        path.display()
    ))
}

#[cfg(not(any(unix, windows)))]
fn replace_config_file_without(
    path: &Path,
    data: &[u8],
    fault: ConfigStoreFault,
    obsolete: Option<&Path>,
) -> Result<()> {
    if fault != ConfigStoreFault::None {
        return Err(anyhow!("config fault injection is unavailable"));
    }
    if let Some(obsolete) = obsolete {
        fs::remove_file(obsolete).ok();
    }
    fs::write(path, data)?;
    Ok(())
}

impl Config {
    fn load_<T: serde::de::DeserializeOwned + Default>(
        suffix: &str,
    ) -> T {
        load_path(Self::file_(suffix))
    }

    fn load() -> Config {
        let file = Self::file_("");
        let mut config = Config::load_::<Config>("");
        config.restore_last_password();
        // F1: a stored Config always carries some persisted state. So a STILL-PRESENT file
        // that loads as an all-default Config is never a genuine first run (that has no file)
        // and never a parse corruption (load_path already renamed those aside, vacating the
        // path) — it is an empty power-loss torn write or a transient read failure. Never
        // store defaults OVER such a file while it still holds bytes.
        if config.is_empty() && !keeps_nothing() && file.exists() {
            let len = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            if len == 0 {
                log::error!(
                    "Config '{}' is present but empty (power-loss torn write); the prior \
                     key_pair/credential is unrecoverable. Starting from a clean default — the \
                     box is fail-closed until you re-provision with --password",
                    file.display()
                );
                // fall through: later validated config changes may self-heal over the empty file
            } else {
                log::error!(
                    "Config '{}' is present ({len} bytes) but read as default (transient read \
                     failure); refusing to overwrite it. Coming up fail-closed on an \
                     unpersisted default — it recovers automatically once the file loads",
                    file.display()
                );
            }
        }
        if let Err(err) = Self::validate_or_decrypt_permanent_password_storage(&mut config) {
            log::error!("Failed to validate or decrypt permanent password storage: {err}");
        }
        let (id, encrypted, _) = decrypt_str_or_original(&config.enc_id, PASSWORD_ENC_VERSION);
        if encrypted {
            config.id = id;
        }
        config
    }

    fn validate_or_decrypt_permanent_password_storage(config: &mut Config) -> Result<()> {
        if config.password.is_empty() {
            return Ok(());
        }

        if config.password.starts_with(PASSWORD_ENC_VERSION) {
            let (plain, decrypted, not_well_formed) =
                decrypt_str_or_original(&config.password, PASSWORD_ENC_VERSION);
            if decrypted {
                config.password = plain;
                return Ok(());
            }
            // Undecryptable "00" storage. F3: `not_well_formed` (decrypt_str_or_original's 3rd
            // return, which on a non-empty value is `!is_encrypted`) is true exactly when the
            // value is NOT a well-formed `00` secretbox envelope (invalid base64 / shorter than
            // a MAC) — a definitively-MALFORMED payload that cannot decrypt under ANY
            // machine-UUID, so it is corruption, not a transient environment blip → clear
            // (unrecoverable, fail closed).
            if not_well_formed {
                return Err(anyhow!("Malformed legacy permanent password storage"));
            }
            // Otherwise it IS a well-formed `00` secretbox that merely failed to open — the
            // signature of a TRANSIENT machine-UUID read failure (macOS login window / Windows
            // shutdown — machine_uuid, lib.rs). PRESERVE it: a coincident store() must not wipe a
            // possibly-valid credential on a blip. It fails closed at the CPace boundary
            // (the typed PRS read is unavailable) until the UUID reads again.
            return Ok(());
        }

        if let Some(decrypted_storage) = decrypt_permanent_password_storage(&config.password) {
            Self::ensure_permanent_password_hash_salt(config)?;
            if decode_permanent_password_h1_from_hashed_storage(&decrypted_storage).is_some() {
                return Ok(());
            }
            return Err(anyhow!("Invalid permanent password encrypted hash storage"));
        }

        Ok(())
    }

    fn ensure_permanent_password_hash_salt(config: &Config) -> Result<()> {
        if config.salt.is_empty() {
            return Err(anyhow!(
                "Permanent password hash storage requires a non-empty salt"
            ));
        }
        Ok(())
    }

    fn generate_permanent_password_storage_salt() -> String {
        let mut rng = rand::thread_rng();
        (0..DEFAULT_SALT_LEN)
            .map(|_| {
                PERMANENT_PASSWORD_STORAGE_SALT_CHARS
                    [rng.gen::<usize>() % PERMANENT_PASSWORD_STORAGE_SALT_CHARS.len()]
            })
            .collect()
    }

    fn ensure_permanent_password_salt(config: &mut Config) {
        if config.salt.is_empty() {
            config.salt = Self::generate_permanent_password_storage_salt();
        }
    }

    fn prepare_config_for_store(config: &mut Config) {
        match Self::validate_or_decrypt_permanent_password_storage(config) {
            Ok(_) => {}
            Err(err) => {
                // This path is for unrecoverable permanent-password storage, such as
                // hashed storage without its salt. Keep unrelated config writes working,
                // but handle future transient migration errors separately.
                log::error!(
                    "Clearing invalid permanent password storage before storing config: {err}"
                );
                // Clear ALL THREE credential forms together: dropping password/salt
                // but leaving config.password_prs would leave the CPace handshake authenticating with a
                // credential the box now reports as unset — a split-brain. Fail closed + consistent.
                config.password.clear();
                config.password_prs.clear();
                config.salt.clear();
            }
        }
    }

    fn store_result(&self) -> crate::ResultType<()> {
        self.store_result_without(None)
    }

    /// See `store_config_bytes_without`.
    fn store_result_without(&self, obsolete: Option<&Path>) -> crate::ResultType<()> {
        let mut config = self.clone();
        Self::prepare_config_for_store(&mut config);
        if !config.password.is_empty()
            && decode_permanent_password_h1_from_storage(&config.password).is_none()
            // F4: never re-wrap a well-formed current-format `01…` credential in the legacy
            // `00` envelope. An UNDECRYPTABLE `01…` blob (a transient machine-UUID failure)
            // decodes to no h1 above, so without this guard it would fall into
            // keep_encrypted_storage_if_plaintext_unchanged and be spuriously double-wrapped as
            // `00(enc("01…"))` — cosmetic (it self-corrects on the next decryptable load, and
            // the credential fails closed regardless), but avoidable: a `01…`-shaped value is
            // already the current at-rest form and must be stored verbatim.
            && !config
                .password
                .starts_with(permanent_password::PERMANENT_PASSWORD_ENC_VERSION)
        {
            let stored = Config::load_::<Config>("");
            config.password =
                keep_encrypted_storage_if_plaintext_unchanged(&config.password, &stored.password);
        }
        if config.id.is_empty() {
            config.enc_id.clear();
        }
        config.id = "".to_owned();
        let serialized = toml::to_string_pretty(&config)?;
        store_config_bytes_without(
            &Self::file_(""),
            serialized.as_bytes(),
            ConfigStoreFault::None,
            obsolete,
        )
    }

    fn store(&self) {
        if let Err(err) = self.store_result() {
            log::error!("Failed to store config: {err}");
        }
    }

    pub fn file() -> PathBuf {
        Self::file_("")
    }

    fn file_(suffix: &str) -> PathBuf {
        let name = format!("{}{}", *APP_NAME.read().unwrap(), suffix);
        Config::with_extension(Self::path(name))
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
            && self.enc_id.is_empty()
            && self.key_pair.0.is_empty()
            && self.password.is_empty()
            && self.password_prs.is_empty()
            && self.ended_former_passwords.is_empty()
            && self.salt.is_empty()
            && self.public_ports.is_empty()
    }

    /// Get the user's home directory for configuration purposes.
    ///
    /// # Security Note
    /// This function uses `dirs_next::home_dir()` which reads the `$HOME` environment
    /// variable on Unix systems. This is acceptable for user-space operations (config
    /// file storage, logging) where the user may intentionally redirect their home
    /// directory.
    ///
    /// **DO NOT use this function in privileged contexts** (e.g., code executed via
    /// `gtk_sudo` or system services running as root). On Linux, use
    /// `crate::platform::linux::get_home_dir_trusted()` for the real invoking user or
    /// `get_effective_home_dir_trusted()` for service-owned effective authority. Both
    /// bypass `$HOME` and query the system password database directly via `getpwuid`.
    ///
    /// Using `$HOME` in privileged contexts creates a confused-deputy vulnerability
    /// where an attacker can manipulate the environment variable to inject malicious
    /// paths into privileged operations.
    pub fn get_home() -> PathBuf {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        return PathBuf::from(APP_HOME_DIR.read().unwrap().as_str());
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            #[cfg(target_os = "macos")]
            if let Some(root) = macos_service_owned_config_root() {
                return root.home.clone();
            }
            #[cfg(target_os = "linux")]
            if let Some(root) = linux_service_owned_config_root() {
                return root.home.clone();
            }
            if let Some(path) = dirs_next::home_dir() {
                patch(path)
            } else if let Ok(path) = std::env::current_dir() {
                path
            } else {
                std::env::temp_dir()
            }
        }
    }

    #[cfg(windows)]
    /// `before_reading` gets the folder when nobody can exchange it any more.
    pub fn initialize_windows_service_owned_root(
        program_data: &Path,
        write_authority: bool,
        before_reading: impl FnOnce(&Path),
    ) -> crate::ResultType<PathBuf> {
        memory::require_files()?;
        if !windows_config_acl::current_process_is_local_system()? {
            return Err(anyhow!(
                "Windows service-owned config root requires the LocalSystem token"
            ));
        }
        let app_name = APP_NAME.read().unwrap().clone();
        let root = windows_service_owned_config_root_from(program_data, &app_name)?;
        let root = windows_machine_config::initialize(root, write_authority)?;
        before_reading(&root);
        if write_authority {
            // The durable writer can only restore what it has read, and a file it cannot trust has
            // to be out of the way before the server child looks for it.
            for file in [Self::file(), Config2::file(), last_password::file()] {
                match windows_machine_config::read(&file) {
                    Err(err) if err.kind() != io::ErrorKind::NotFound => {
                        Self::report_windows_event(&format!(
                            "Could not read '{}' at start: {err}",
                            file.display()
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(root)
    }

    /// Fixes where this process may write its log files, or refuses. See
    /// `windows_config_acl::pin_log_directory`.
    #[cfg(windows)]
    pub fn pin_windows_log_directory(path: PathBuf) -> crate::ResultType<PathBuf> {
        windows_config_acl::pin_log_directory(path)
    }

    /// Returns the service's private recording directory, held for the rest of the process so the
    /// recorder's file names below it cannot be redirected.
    #[cfg(windows)]
    pub fn pin_windows_recording_directory() -> crate::ResultType<PathBuf> {
        let recording =
            windows_machine_config::pin_service_directory(&[("recording", Contents::Checked)])
                .map_err(|err| anyhow!("no protected recording directory is available: {err}"))?;
        // There may be many, and remote access must not wait for them.
        let path = recording.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("restrict-recordings".to_owned())
            .spawn(move || windows_machine_config::restrict_recordings(&path))
        {
            Self::report_windows_event(&format!(
                "Earlier recordings may still be readable by every user: {err}"
            ));
        }
        Ok(recording)
    }

    /// Puts back the permissions of the service's configuration if somebody changed them. Only the
    /// durable writer does anything here.
    #[cfg(windows)]
    pub fn maintain_windows_service_root() -> crate::ResultType<()> {
        Ok(windows_machine_config::maintain()?)
    }

    /// Reports a failure that the log files cannot carry to the Windows Application event log.
    #[cfg(windows)]
    pub fn report_windows_event(message: &str) {
        windows_config_acl::report_event(message)
    }

    #[cfg(target_os = "macos")]
    pub fn initialize_macos_service_owned_root(home: PathBuf) -> Result<PathBuf> {
        memory::require_files()?;
        let organization = ORG.read().unwrap().clone();
        let app_name = APP_NAME.read().unwrap().clone();
        let candidate = macos_service_owned_config_root_from(&home, &organization, &app_name)?;
        match MACOS_SERVICE_OWNED_CONFIG_ROOT.set(candidate.clone()) {
            Ok(()) => Ok(candidate.path),
            Err(_) => {
                let existing = MACOS_SERVICE_OWNED_CONFIG_ROOT.get().ok_or_else(|| {
                    anyhow!("macOS service-owned config root initialization was lost")
                })?;
                if existing == &candidate {
                    Ok(existing.path.clone())
                } else {
                    Err(anyhow!(
                        "macOS service-owned config root was initialized inconsistently"
                    ))
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn initialize_linux_service_owned_root_from_home(home: PathBuf) -> Result<PathBuf> {
        memory::require_files()?;
        let app_name = APP_NAME.read().unwrap().clone();
        let candidate = LinuxServiceOwnedConfigRoot {
            path: linux_service_owned_config_root_from(&home, &app_name)?,
            home,
        };
        match LINUX_SERVICE_OWNED_CONFIG_ROOT.set(candidate.clone()) {
            Ok(()) => Ok(candidate.path),
            Err(_) => {
                let existing = LINUX_SERVICE_OWNED_CONFIG_ROOT.get().ok_or_else(|| {
                    anyhow!("Linux service-owned config root initialization was lost")
                })?;
                if existing == &candidate {
                    Ok(existing.path.clone())
                } else {
                    Err(anyhow!(
                        "Linux service-owned config root was initialized inconsistently"
                    ))
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn initialize_linux_service_owned_root() -> Result<PathBuf> {
        let home = crate::platform::linux::get_effective_home_dir_trusted()
            .ok_or_else(|| anyhow!("Linux service-owned config home is unavailable"))?;
        Self::initialize_linux_service_owned_root_from_home(home)
    }

    pub fn path<P: AsRef<Path>>(p: P) -> PathBuf {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let mut path: PathBuf = APP_DIR.read().unwrap().clone().into();
            path.push(p);
            return path;
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            #[cfg(target_os = "macos")]
            if let Some(root) = macos_service_owned_config_root() {
                let mut path = root.path.clone();
                path.push(p);
                return path;
            }
            #[cfg(target_os = "linux")]
            if let Some(root) = linux_service_owned_config_root() {
                let mut path = root.path.clone();
                path.push(p);
                return path;
            }
            #[cfg(windows)]
            if let Some(root) = windows_machine_config::root_path() {
                let mut path = root.to_path_buf();
                path.push(p);
                return path;
            }
            #[cfg(not(target_os = "macos"))]
            let org = "".to_owned();
            #[cfg(target_os = "macos")]
            let org = ORG.read().unwrap().clone();
            // /var/root for root
            if let Some(project) =
                directories_next::ProjectDirs::from("", &org, &APP_NAME.read().unwrap())
            {
                let mut path = patch(project.config_dir().to_path_buf());
                path.push(p);
                return path;
            }
            "".into()
        }
    }

    /// Get the log directory path.
    ///
    /// # Security Note
    /// On macOS, this function uses `dirs_next::home_dir()` which reads the `$HOME`
    /// environment variable. On Linux/Android, it uses `Self::get_home()`.
    /// See [`Self::get_home()`] for security considerations regarding `$HOME` usage.
    #[allow(unreachable_code)]
    pub fn log_path() -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            if let Some(root) = macos_service_owned_config_root() {
                return root.log_path.clone();
            }
            if let Some(path) = dirs_next::home_dir().as_mut() {
                path.push(format!("Library/Logs/{}", *APP_NAME.read().unwrap()));
                return path.clone();
            }
        }
        #[cfg(target_os = "linux")]
        {
            let mut path = Self::get_home();
            path.push(format!(".local/share/logs/{}", *APP_NAME.read().unwrap()));
            std::fs::create_dir_all(&path).ok();
            return path;
        }
        #[cfg(target_os = "android")]
        {
            let path = Path::new(ANDROID_OWN_DIR.read().unwrap().as_str()).join("Logs");
            std::fs::create_dir_all(&path).ok();
            return path;
        }
        if let Some(path) = Self::path("").parent() {
            let mut path: PathBuf = path.into();
            path.push("log");
            return path;
        }
        "".into()
    }

    pub fn ipc_path(postfix: &str) -> String {
        #[cfg(windows)]
        {
            // \\ServerName\pipe\PipeName
            // where ServerName is either the name of a remote computer or a period, to specify the local computer.
            // https://docs.microsoft.com/en-us/windows/win32/ipc/pipe-names
            format!(
                "\\\\.\\pipe\\{}\\query{}",
                *APP_NAME.read().unwrap(),
                postfix
            )
        }
        #[cfg(not(windows))]
        {
            #[cfg(target_os = "android")]
            use std::os::unix::fs::PermissionsExt;
            #[cfg(target_os = "android")]
            let mut path: PathBuf =
                format!("{}/{}", *APP_DIR.read().unwrap(), *APP_NAME.read().unwrap()).into();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let mut path: PathBuf = {
                let uid = unsafe { libc::geteuid() as u32 };
                ipc_parent_dir_for_uid(uid, postfix).into()
            };
            #[cfg(not(any(target_os = "android", target_os = "linux", target_os = "macos")))]
            let mut path: PathBuf = format!("/tmp/{}", *APP_NAME.read().unwrap()).into();
            // Android stores IPC sockets under app-controlled directories. Create the IPC parent
            // dir and enforce the expected mode here. On other Unix platforms, `ipc_path()` is
            // intentionally side-effect free (no mkdir/chmod); callers should enforce directory and
            // socket permissions at the IPC server boundary.
            #[cfg(target_os = "android")]
            {
                fs::create_dir_all(&path).ok();
                let path_mode = if is_service_ipc_postfix(postfix) {
                    0o0711
                } else {
                    0o0700
                };
                fs::set_permissions(&path, fs::Permissions::from_mode(path_mode)).ok();
            }
            path.push(format!("ipc{postfix}"));
            path.to_str().unwrap_or("").to_owned()
        }
    }

    /// Where a server that the service starts for this account, and all other programs of the account,
    /// have their sockets. In /tmp, any account could take the name first, and the server could not
    /// start. Here only root can create something. Programs that run without the service still use /tmp.
    #[cfg(target_os = "linux")]
    pub fn ipc_folder_from_service(uid: u32) -> String {
        format!("/run/{}-service/{uid}", *APP_NAME.read().unwrap())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn ipc_path_for_uid(uid: u32, postfix: &str) -> String {
        let parent = ipc_parent_dir_for_uid(uid, postfix);
        format!("{parent}/ipc{postfix}")
    }

    #[inline]
    pub fn get_any_listen_addr(is_ipv4: bool) -> SocketAddr {
        if is_ipv4 {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        } else {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        }
    }

    /// Get an existing legacy key pair without generating a new one.
    pub fn get_existing_key_pair() -> Option<KeyPair> {
        let mut lock = KEY_PAIR.lock().unwrap();
        if let Some(p) = lock.as_ref() {
            return Some(p.clone());
        }

        // IMPORTANT: this path is called while holding KEY_PAIR lock.
        // Config::load_ must remain a raw conf load/deserialize path and must never
        // call decrypt_* / symmetric_crypt (directly or indirectly), otherwise this
        // can re-enter key loading and deadlock.
        let config = Config::load_::<Config>("");
        if !config.key_pair.0.is_empty() {
            *lock = Some(config.key_pair.clone());
            Some(config.key_pair)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn set_existing_key_pair_cache_for_test(key_pair: Option<(Vec<u8>, Vec<u8>)>) {
        *KEY_PAIR.lock().unwrap() = key_pair;
    }

    pub fn is_disable_change_permanent_password() -> bool {
        BUILTIN_SETTINGS
            .read()
            .unwrap()
            .get(keys::OPTION_DISABLE_CHANGE_PERMANENT_PASSWORD)
            .map(|v| v == "Y")
            .unwrap_or(false)
    }

    pub fn get_id() -> String {
        CONFIG.read().unwrap().id.clone()
    }

    pub fn get_id_or(b: String) -> String {
        let a = CONFIG.read().unwrap().id.clone();
        if a.is_empty() {
            b
        } else {
            a
        }
    }

    pub fn get_options() -> HashMap<String, String> {
        let mut res = DEFAULT_SETTINGS.read().unwrap().clone();
        res.extend(CONFIG2.read().unwrap().options.clone());
        res.extend(OVERWRITE_SETTINGS.read().unwrap().clone());
        overlay_pinned_settings(&mut res);
        res
    }

    pub fn get_option(k: &str) -> String {
        // R-S16(b): pin the read funnel. The controlled-side policy table is the
        // single source of truth — a pinned key returns its compile-time value
        // before any overwrite/stored/default lookup, so every config-driven
        // resolver (permanent_enabled, hide_cm, option2bool("enable-*"),
        // the egress reads) returns the policy with no per-call-site edit. The
        // pin is UNCONDITIONAL (R-R2b): PINNED_SETTINGS is enforced on every build.
        if let Some(v) = pinned_setting(k) {
            return v.to_string();
        }
        get_or(
            &OVERWRITE_SETTINGS,
            &CONFIG2.read().unwrap().options,
            &DEFAULT_SETTINGS,
            k,
        )
        .unwrap_or_default()
    }

    pub fn get_bool_option(k: &str) -> bool {
        option2bool(k, &Self::get_option(k))
    }

    /// The ports that this host listens on: the one that an administrator has chosen, and after it the
    /// former one for as long as nobody has proved the password on the chosen one from the internet, with
    /// IPv4 and with IPv6. A firewall may block that, and whoever is far away would stand before a closed
    /// door.
    pub fn public_ports() -> Vec<u16> {
        let ports = CONFIG.read().unwrap().public_ports.clone();
        if ports.is_empty() {
            vec![DIRECT_PORT as u16]
        } else {
            ports
        }
    }

    pub fn set_public_ports(ports: &[u16]) -> crate::ResultType<()> {
        Self::change_public_ports(|config| {
            config.public_ports = ports.to_vec();
            config.public_port_reached.clear();
        })
    }

    /// Somebody has proved the password on `port` and came from the internet with `family`. When the
    /// chosen port has been reached with each family that this host `has`, nobody needs the former one.
    pub fn confirm_public_port(port: u16, family: Family, has: &[Family]) -> crate::ResultType<()> {
        Self::change_public_ports(|config| {
            if config.public_ports.len() < 2 || config.public_ports[0] != port {
                return;
            }
            if !config.public_port_reached.contains(&family) {
                config.public_port_reached.push(family);
            }
            if has.iter().all(|family| config.public_port_reached.contains(family)) {
                config.public_ports.truncate(1);
                config.public_port_reached.clear();
            }
        })
    }

    /// With what nobody has reached the chosen port yet, of the families that this host `has`. Empty if
    /// there is no former port.
    pub fn public_port_waits_for(has: &[Family]) -> Vec<Family> {
        let config = CONFIG.read().unwrap();
        if config.public_ports.len() < 2 {
            return Vec::new();
        }
        let is_missing = |family: &&Family| !config.public_port_reached.contains(family);
        has.iter().filter(is_missing).copied().collect()
    }

    fn change_public_ports(change: impl FnOnce(&mut Config)) -> crate::ResultType<()> {
        // The password lies in the same files, and nobody changes it meanwhile.
        let _generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let mut config = CONFIG.write().unwrap();
        let mut next = config.clone();
        change(&mut next);
        if next.public_ports == [DIRECT_PORT as u16] {
            next.public_ports.clear();
        }
        if next != *config {
            next.store_public_ports()?;
            *config = next;
        }
        Ok(())
    }

    pub fn read_incoming_recording_enabled() -> crate::ResultType<bool> {
        let stored: Config2 = read_config_view(&Config2::file())?;
        let key = keys::OPTION_ALLOW_AUTO_RECORD_INCOMING;
        let value = get_or(&OVERWRITE_SETTINGS, &stored.options, &DEFAULT_SETTINGS, key)
            .unwrap_or_default();
        Ok(option2bool(key, &value))
    }

    /// Reads the options again after another process has stored some.
    pub fn reload_options() -> crate::ResultType<()> {
        let mut config = CONFIG2.write().unwrap();
        *config = read_config_view(&Config2::file())?;
        Ok(())
    }

    pub fn set_option(k: String, v: String) -> crate::ResultType<()> {
        let desired = (is_option_can_save(&OVERWRITE_SETTINGS, &k, &DEFAULT_SETTINGS, &v)
            && !v.is_empty())
            .then_some(v);
        Config2::update(|candidate| {
            match &desired {
                Some(value) => {
                    candidate.options.insert(k.clone(), value.clone());
                }
                None => {
                    candidate.options.remove(&k);
                }
            }
        })
    }

    /// Sets the local permanent password.
    ///
    /// Returns `true` when the password is accepted or already matches local durable
    /// storage. Returns `false` when changing the password is disabled or the new
    /// password cannot be prepared for storage.
    pub fn set_permanent_password(password: &str) -> bool {
        match Self::set_permanent_password_persisted(password) {
            Ok(accepted) => accepted,
            Err(err) => {
                log::error!("Failed to persist permanent password: {err}");
                false
            }
        }
    }

    pub fn set_permanent_password_persisted(password: &str) -> crate::ResultType<bool> {
        Self::set_permanent_password_with_store(password, Config::store_password)
    }

    fn set_permanent_password_with_store<F>(password: &str, persist: F) -> crate::ResultType<bool>
    where
        F: FnOnce(&Config) -> crate::ResultType<()>,
    {
        if Self::is_disable_change_permanent_password() {
            return Ok(false);
        }
        memory::require_files()?;

        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let old_effective_prs = Self::read_permanent_password_prs_unlocked();
        let mut config = CONFIG.write().unwrap();
        let mut next = config.clone();

        // R-P1: BOTH at-rest forms are the memory-hard PRS (Argon2id), never the
        // plaintext and never a fast SHA256 — `config.password` holds the PRS's raw 32
        // bytes in the legacy hashed-storage envelope (so the "is set" / load / sync
        // machinery is untouched), `config.password_prs` holds the base64 PRS string the
        // handshake reads live. Empty password clears both ⇒ no shared secret, fails
        // closed (R-S9).
        let (stored, prs) = if password.is_empty() {
            (String::new(), String::new())
        } else {
            // Keep config.salt non-empty so the hashed-storage envelope reads as
            // "salt-bound, usable for auth" (R-S9). The Argon2id salt itself is the fixed
            // domain-separation constant (R-P1), NOT config.salt — config.salt is now only
            // the hash-shaped-storage marker.
            Self::ensure_permanent_password_salt(&mut next);
            match derive_permanent_password_storages(password) {
                Some(pair) => pair,
                None => {
                    return Err(anyhow!(
                        "Failed to derive the CPace PRS; refusing permanent password update"
                    ));
                }
            }
        };
        next.password = stored;
        next.password_prs = prs;
        #[cfg(target_os = "linux")]
        former_passwords::end_with(&mut next)?;
        persist(&next)?;
        *config = next;
        drop(config);
        if Self::read_permanent_password_prs_unlocked() != old_effective_prs {
            advance_permanent_password_credential_generation(&mut generation);
            Self::publish_permanent_password_state(&generation);
        }
        drop(generation);
        #[cfg(target_os = "linux")]
        former_passwords::rename_ended_mark();
        Ok(true)
    }

    /// R-P1: the live CPace PRS — the memory-hard Argon2id hash (fixed salt)
    /// (base64), NOT the plaintext. Empty when no credential is stored — the handshake
    /// then has no shared secret and fails closed. Read from this process's memory on every
    /// connection: the stored credential, or the runtime replica of a service-owned one. A
    /// replica follows a `--password` change (R-D2) before the change is reported as applied; a
    /// leased replica (macOS) counts as `Empty` once its lease has ended.
    /// The CPace layer applies NFC and the non-empty check (R-P1/R-S9); on this ASCII
    /// base64 string the NFC pass is a harmless no-op.
    pub fn read_permanent_password_prs() -> PermanentPasswordPrsRead {
        let _generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.read().unwrap();
        Self::read_permanent_password_prs_unlocked()
    }

    fn read_permanent_password_prs_unlocked() -> PermanentPasswordPrsRead {
        if Self::runtime_permanent_password_lease_has_ended() {
            return PermanentPasswordPrsRead::Empty;
        }
        Self::held_permanent_password_prs()
    }

    /// The credential in this process's memory, whether or not its lease still allows its use.
    fn held_permanent_password_prs() -> PermanentPasswordPrsRead {
        if let Some(prs) = RUNTIME_PERMANENT_PASSWORD_PRS.read().unwrap().as_ref() {
            return if prs.is_empty() {
                PermanentPasswordPrsRead::Empty
            } else {
                PermanentPasswordPrsRead::Available(prs.clone())
            };
        }
        let storage = CONFIG.read().unwrap().password_prs.clone();
        if storage.is_empty() {
            return PermanentPasswordPrsRead::Empty;
        }
        match decrypt_permanent_password_prs_storage(&storage) {
            Some(prs) if !prs.is_empty() => PermanentPasswordPrsRead::Available(prs),
            Some(_) => PermanentPasswordPrsRead::Empty,
            None => PermanentPasswordPrsRead::UndecryptableStorage,
        }
    }

    pub fn read_permanent_password_credential_snapshot() -> PermanentPasswordCredentialSnapshot {
        let generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.read().unwrap();
        PermanentPasswordCredentialSnapshot {
            prs: Self::read_permanent_password_prs_unlocked(),
            generation: *generation,
        }
    }

    /// Runs `authorize` only if `generation` is still current and the credential's lease, if it
    /// has one, has not ended. The generation read lock remains held through the synchronous
    /// callback, making the callback's authorization transition and credential publication
    /// mutually exclusive.
    pub fn with_current_permanent_password_generation<T>(
        generation: u64,
        authorize: impl FnOnce() -> T,
    ) -> Option<T> {
        let current = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.read().unwrap();
        if *current != generation || Self::runtime_permanent_password_lease_has_ended() {
            return None;
        }
        Some(authorize())
    }

    /// The same, and only if `password` is still the one that is in force. A generation also ends when a
    /// replica is withdrawn and the same password returns, so it says nothing about another session.
    pub fn with_same_permanent_password<T>(
        generation: u64,
        password: PermanentPasswordInForce,
        authorize: impl FnOnce() -> T,
    ) -> Option<T> {
        Self::with_current_permanent_password_generation(generation, || {
            let is_same = matches!(password, PermanentPasswordInForce::Set(_))
                && Self::comparable_permanent_password() == password;
            is_same.then(authorize)
        })
        .flatten()
    }

    /// Returns the locally persisted permanent password storage and salt (NOT the hard/preset one).
    ///
    /// This function is side-effect free and returns a consistent snapshot under a single lock.
    pub fn get_local_permanent_password_storage_and_salt() -> (String, String) {
        let config = CONFIG.read().unwrap();
        (config.password.clone(), config.salt.clone())
    }

    pub fn set_permanent_password_storage_for_runtime(
        storage: &str,
        salt: &str,
    ) -> crate::ResultType<bool> {
        let prs = Self::permanent_password_prs_from_storage(storage, salt)?;
        Self::set_permanent_password_prs_for_runtime(&prs)
    }

    /// Install a nonpersistent service-owned CPace PRS replica for this process.
    ///
    /// The replica is password-equivalent and therefore accepts only the canonical base64 form
    /// of exactly one PRS. It deliberately overrides every user-profile at-rest credential,
    /// including with an explicit empty value, without writing the replica back to that profile.
    pub fn set_permanent_password_prs_for_runtime(prs: &str) -> crate::ResultType<bool> {
        permanent_password::validate_permanent_password_prs(prs)
            .map_err(|kind| anyhow!("Invalid runtime permanent-password PRS {kind}"))?;
        let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        let mut runtime_prs = RUNTIME_PERMANENT_PASSWORD_PRS.write().unwrap();
        if runtime_prs.as_deref() == Some(prs) {
            return Ok(false);
        }
        if let Some(previous) = runtime_prs.as_mut() {
            sodiumoxide::utils::memzero(unsafe { previous.as_mut_vec() });
        }
        *runtime_prs = Some(prs.to_owned());
        drop(runtime_prs);
        advance_permanent_password_credential_generation(&mut generation);
        Self::publish_permanent_password_state(&generation);
        Ok(true)
    }

    /// Make the runtime PRS a lease that ends at `end`, or move the end of its lease.
    ///
    /// After the end this process has no credential: reads are `Empty`, no captured generation
    /// authorizes, and the user's own stored credential does not stand in. A caller that extends
    /// the lease has already installed the PRS the extension is for.
    pub fn set_runtime_permanent_password_lease_end(end: Instant) {
        Self::set_runtime_permanent_password_lease(ReplicaLease::Until(end));
    }

    /// End the lease because the service no longer gives this process the credential. Extending the
    /// lease again undoes this.
    pub fn revoke_runtime_permanent_password_lease() {
        Self::set_runtime_permanent_password_lease(ReplicaLease::Revoked);
    }

    fn set_runtime_permanent_password_lease(lease: ReplicaLease) {
        let generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
        *RUNTIME_PERMANENT_PASSWORD_LEASE.write().unwrap() = Some(lease);
        Self::publish_permanent_password_state(&generation);
    }

    /// Follows the credential for as long as a session lives.
    pub fn watch_permanent_password_state() -> watch::Receiver<PermanentPasswordState> {
        PERMANENT_PASSWORD_STATE.subscribe()
    }

    /// The credential of `generation`, or `None` if that generation can no longer authorize.
    pub fn permanent_password_in_force_at(generation: u64) -> Option<PermanentPasswordInForce> {
        Self::with_current_permanent_password_generation(generation, || {
            Self::comparable_permanent_password()
        })
    }

    /// The caller still holds the generation lock, so publications keep the order of the changes.
    /// Sessions wake up only if the answer changes, and not whenever a lease is renewed.
    fn publish_permanent_password_state(_generation: &RwLockWriteGuard<'_, u64>) {
        let state = Self::permanent_password_state();
        let now = Instant::now();
        PERMANENT_PASSWORD_STATE.send_if_modified(|published| {
            std::mem::replace(published, state).at(now) != state.at(now)
        });
    }

    fn permanent_password_state() -> PermanentPasswordState {
        PermanentPasswordState {
            held: Self::comparable_permanent_password(),
            lease: *RUNTIME_PERMANENT_PASSWORD_LEASE.read().unwrap(),
        }
    }

    fn comparable_permanent_password() -> PermanentPasswordInForce {
        match Self::held_permanent_password_prs() {
            PermanentPasswordPrsRead::Available(prs) => PermanentPasswordInForce::Set(
                hmacsha256::authenticate(prs.as_bytes(), &PERMANENT_PASSWORD_COMPARISON_KEY).0,
            ),
            PermanentPasswordPrsRead::Empty | PermanentPasswordPrsRead::UndecryptableStorage => {
                PermanentPasswordInForce::Empty
            }
        }
    }

    fn runtime_permanent_password_lease_has_ended() -> bool {
        RUNTIME_PERMANENT_PASSWORD_LEASE
            .read()
            .unwrap()
            .is_some_and(|lease| lease.has_ended(Instant::now()))
    }

    fn permanent_password_prs_from_storage(storage: &str, salt: &str) -> Result<String> {
        if storage.is_empty() {
            return Ok(String::new());
        }
        if salt.is_empty() {
            return Err(anyhow!("Refusing permanent password storage without salt"));
        }
        let Some(raw) = decode_permanent_password_h1_from_storage(storage) else {
            log::error!("Rejecting non-current permanent password storage payload");
            return Err(anyhow!("Invalid permanent password storage payload"));
        };
        Ok(base64::encode(raw, base64::Variant::Original))
    }

    pub fn has_permanent_password() -> bool {
        // R-S9: this presentation fact is the exact typed state consumed at CPace admission.
        // It includes the explicit nonpersistent service replica when present and otherwise the
        // durable local PRS. Storage envelopes, salts, and HARD_SETTINGS are not credential
        // authorities and cannot make the UI claim that authentication is available.
        Self::read_permanent_password_prs().is_available()
    }

    pub fn ensure_loaded() {
        drop(CONFIG.read().unwrap());
    }

    fn with_extension(path: PathBuf) -> PathBuf {
        let ext = path.extension();
        if let Some(ext) = ext {
            let ext = format!("{}.toml", ext.to_string_lossy());
            path.with_extension(ext)
        } else {
            path.with_extension("toml")
        }
    }
}

const PEERS: &str = "peers";
const MAX_PEER_FILE_STEM_BYTES: usize = 250;
const COMPACT_PEER_FILE_PREFIX: &str = "base64_sha256_";
const RETIRED_RDP_CREDENTIAL_OPTIONS: [&str; 2] = ["rdp_username", "rdp_password"];

fn remove_retired_rdp_credential_options(options: &mut HashMap<String, String>) -> bool {
    let original_len = options.len();
    options.retain(|key, _| !RETIRED_RDP_CREDENTIAL_OPTIONS.contains(&key.as_str()));
    options.len() != original_len
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PeerUiInfo {
    #[serde(default)]
    info: PeerUiHostInfo,
    #[serde(default)]
    port_forwards: Vec<(i32, String, i32)>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct PeerListInfo {
    pub info: PeerInfoSerde,
    pub alias: String,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct PeerCredentialStatus {
    pub has_saved_prs: bool,
    pub can_forget: bool,
}

#[derive(Default, Deserialize)]
struct PeerCredentialFile {
    #[serde(default)]
    password_prs: Vec<u8>,
    #[serde(default)]
    system_password: Vec<u8>,
    #[serde(rename = "password", default, deserialize_with = "discard_retired_peer_password")]
    retired_password_present: bool,
}

#[derive(Default, Deserialize)]
struct PeerListFile {
    #[serde(default)]
    info: PeerInfoSerde,
    #[serde(default)]
    options: PeerListOptions,
}

#[derive(Default, Deserialize)]
struct PeerListOptions {
    #[serde(default)]
    alias: String,
}

#[derive(Deserialize)]
struct PeerOptionsFile {
    #[serde(default)]
    options: HashMap<String, String>,
}

impl Default for PeerOptionsFile {
    fn default() -> Self {
        Self {
            options: PeerConfig::default_options(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PeerUiHostInfo {
    #[serde(default)]
    hostname: String,
}

#[derive(Default, Deserialize)]
struct PeerConfigFile {
    #[serde(flatten)]
    config: PeerConfig,
    #[serde(
        rename = "password",
        default,
        deserialize_with = "discard_retired_peer_password"
    )]
    retired_password_present: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct PeerRecord<T> {
    peer_id: String,
    #[serde(flatten)]
    value: T,
}

#[derive(Default, Deserialize)]
struct PeerRecordId {
    peer_id: String,
}

fn discard_retired_peer_password<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: de::Deserializer<'de>,
{
    let _: serde::de::IgnoredAny = de::Deserialize::deserialize(deserializer)?;
    Ok(true)
}

/// The choices of a host that protect the user, as far as its file states them.
#[derive(Default, Deserialize)]
struct ProtectingChoices {
    view_only: Option<bool>,
    disable_clipboard: Option<bool>,
    #[serde(rename = "enable-file-copy-paste")]
    enable_file_copy_paste: Option<bool>,
}

struct PeerConfigLoad {
    value: PeerConfig,
    status: ConfigLoadStatus,
    retired_password_present: bool,
}

impl PeerConfigLoad {
    fn into_value(self) -> PeerConfig {
        self.value
    }
}

fn normalize_codec_preference(value: String) -> String {
    if matches!(value.as_str(), "auto" | "vp8" | "vp9") {
        value
    } else {
        "auto".to_owned()
    }
}

fn normalize_custom_fps(value: &str) -> String {
    let fps = value.parse::<f64>().unwrap_or(30.0);
    if (5.0..=120.0).contains(&fps) {
        (fps as i32).to_string()
    } else {
        "30".to_owned()
    }
}

/// Orders what the windows of this process store about a peer.
static PEER_STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl PeerConfig {
    /// The settings of a host in the form that a session uses. A new host has the user's defaults.
    pub fn load(id: &str) -> Result<PeerConfig, HostSettingsError> {
        let mut config = Self::load_for_write_with_status(id)?.into_value();
        let key = keys::OPTION_CODEC_PREFERENCE;
        let value = config.options.remove(key).unwrap_or_default();
        config.options.insert(key.to_owned(), normalize_codec_preference(value));
        if let Some(value) = config.options.get_mut(keys::OPTION_CUSTOM_FPS) {
            *value = normalize_custom_fps(value);
        }
        Ok(config)
    }

    pub fn load_for_write(id: &str) -> crate::ResultType<PeerConfig> {
        Ok(Self::load_for_write_with_status(id)?.into_value())
    }

    fn load_for_write_with_status(id: &str) -> Result<PeerConfigLoad, HostSettingsError> {
        // Every field of a new host, and every field that an older file lacks, comes from these.
        let defaults = UserDefaultConfig::refresh();
        let path = Self::path(id);
        let loaded = Self::load_path_with_status(path.clone());
        let failure = match loaded.status {
            ConfigLoadStatus::Loaded | ConfigLoadStatus::NotFound => {
                let Err(err) = defaults else {
                    return Ok(loaded);
                };
                let stated: ProtectingChoices = Self::read_view(&path).unwrap_or_default();
                if stated.view_only.is_some()
                    && stated.disable_clipboard.is_some()
                    && stated.enable_file_copy_paste.is_some()
                {
                    log::error!("{err}");
                    return Ok(loaded);
                }
                return Err(err);
            }
            ConfigLoadStatus::Corrupt => ConfigReadFailure::Corrupt,
            ConfigLoadStatus::TransientError => ConfigReadFailure::Unreadable,
        };
        Err(HostSettingsError { path, failure })
    }

    /// For a session whose saved settings cannot be read. The user may have chosen any of these, and
    /// can lift them in the session.
    pub fn protective() -> Self {
        let mut config = Self::default();
        config.view_only.v = true;
        config.disable_clipboard.v = true;
        config.enable_file_copy_paste.v = false;
        config
    }

    /// There is a saved credential, but not one that this computer can decrypt.
    pub fn has_undecryptable_credential(&self) -> bool {
        self.password_prs.is_empty() && !self.undecryptable_password_prs.is_empty()
    }

    pub fn forget_credential(&mut self) {
        self.password_prs.clear();
        self.undecryptable_password_prs.clear();
    }

    fn load_path_with_status(path: PathBuf) -> PeerConfigLoad {
        let loaded: ConfigLoad<PeerRecord<PeerConfigFile>> = match Self::read_file(&path) {
            Ok(Some(file)) => ConfigLoad::new(file, ConfigLoadStatus::Loaded),
            Ok(None) => ConfigLoad::new(PeerRecord::default(), ConfigLoadStatus::NotFound),
            Err(failure) => {
                log::error!("Failed to read peer settings");
                let status = match failure {
                    ConfigReadFailure::Corrupt => ConfigLoadStatus::Corrupt,
                    ConfigReadFailure::Unreadable => ConfigLoadStatus::TransientError,
                };
                ConfigLoad::new(PeerRecord::default(), status)
            }
        };
        let record_id = loaded.value.peer_id;
        let mut config = loaded.value.value.config;
        let mut retired_password_present = loaded.value.value.retired_password_present;
        let status = loaded.status;
        if status != ConfigLoadStatus::Loaded {
            return PeerConfigLoad {
                value: config,
                status,
                retired_password_present,
            };
        }
        let _lock = CONFIG.read().unwrap();
        let (password_prs, is_decrypted, mut store) =
            decrypt_vec_or_original(&config.password_prs, PASSWORD_ENC_VERSION);
        // `store` without decryption means that the value was not encrypted at all.
        if is_decrypted || store {
            config.password_prs = password_prs;
        } else {
            config.password_prs.clear();
            config.undecryptable_password_prs = password_prs;
        }
        store = remove_retired_rdp_credential_options(&mut config.options) || store;
        if store {
            match Self::store_path(&path, &config, Some(&record_id)) {
                Ok(()) => retired_password_present = false,
                Err(err) => log::error!("Failed to migrate peer settings: {err}"),
            }
        }
        PeerConfigLoad {
            value: config,
            status,
            retired_password_present,
        }
    }

    /// Stores the settings of a peer, but not its interrupted transfers and its system password: another window to
    /// the same computer can have saved them since this copy was read. Only their own functions change them.
    pub fn store(&self, id: &str) -> crate::ResultType<()> {
        let _order = PEER_STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = self.clone();
        let saved = Self::load_path_with_status(Self::path(id));
        if matches!(saved.status, ConfigLoadStatus::Loaded) {
            let saved = saved.into_value();
            config.transfer = saved.transfer;
            config.system_password = saved.system_password;
        }
        config.store_all(id)
    }

    fn store_all(&self, id: &str) -> crate::ResultType<()> {
        let _lock = CONFIG.read().unwrap();
        Self::store_path(&Self::path(id), self, Some(id))
    }

    fn store_path(path: &Path, config: &PeerConfig, record_id: Option<&str>) -> crate::ResultType<()> {
        let record_id = if Self::is_compact_path(path) {
            let id = record_id.ok_or_else(|| anyhow!("Missing peer record identity"))?;
            if !Self::compact_id_matches(path, id) {
                return Err(anyhow!("Peer record identity does not match its path"));
            }
            match read_config_file::<PeerRecordId>(path) {
                Ok(Some(current)) if current.peer_id == id => {}
                Ok(None) => {}
                _ => return Err(anyhow!("Failed to verify existing peer record identity")),
            }
            Some(id)
        } else {
            None
        };
        let mut config = config.clone();
        if config.password_prs.is_empty() {
            config.password_prs = std::mem::take(&mut config.undecryptable_password_prs);
        } else {
            config.password_prs =
                encrypt_vec_or_original(&config.password_prs, ENCRYPT_MAX_LEN);
            if config.password_prs.is_empty() {
                return Err(anyhow!("Failed to encrypt peer credentials"));
            }
        }
        remove_retired_rdp_credential_options(&mut config.options);
        if let Some(id) = record_id {
            store_path(path.to_path_buf(), PeerRecord { peer_id: id.to_owned(), value: config })
        } else {
            store_path(path.to_path_buf(), config)
        }
    }

    pub fn set_option(id: &str, name: &str, value: String) -> crate::ResultType<()> {
        let loaded = Self::load_for_write_with_status(id)?;
        let missing = matches!(loaded.status, ConfigLoadStatus::NotFound);
        if missing && value.is_empty() {
            return Ok(());
        }
        let mut config = loaded.value;
        let requested = if value.is_empty() { None } else { Some(&value) };
        if !missing && config.options.get(name) == requested {
            return Ok(());
        }
        if value.is_empty() {
            config.options.remove(name);
        } else {
            config.options.insert(name.to_owned(), value);
        }
        config.store(id)
    }

    pub fn read_option(id: &str, name: &str) -> crate::ResultType<String> {
        if RETIRED_RDP_CREDENTIAL_OPTIONS.contains(&name) {
            return Ok(String::new());
        }
        let mut file: PeerOptionsFile = Self::read_view(&Self::path(id))?;
        if name == keys::OPTION_CUSTOM_FPS {
            return Ok(file.options.remove(name)
                .map(|value| normalize_custom_fps(&value)).unwrap_or_default());
        }
        let value = file.options.remove(name).unwrap_or_default();
        Ok(if name == keys::OPTION_CODEC_PREFERENCE {
            normalize_codec_preference(value)
        } else {
            value
        })
    }

    /// The one for connecting, and the one of the system.
    pub fn forget_password(id: &str) -> crate::ResultType<()> {
        let _order = PEER_STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let loaded = Self::load_for_write_with_status(id)?;
        let mut config = loaded.value;
        if config.password_prs.is_empty()
            && config.undecryptable_password_prs.is_empty()
            && config.system_password.is_empty()
            && !loaded.retired_password_present
        {
            return Ok(());
        }
        config.forget_credential();
        config.system_password.clear();
        config.store_all(id)
    }

    pub fn set_transfer(id: &str, transfer: &TransferSerde) -> crate::ResultType<()> {
        Self::change_transfer(id, |saved| *saved = transfer.clone()).map(|_| ())
    }

    /// Another window can save the list at the same time, so this reads and writes it in one step.
    pub fn change_transfer(id: &str, change: impl FnOnce(&mut TransferSerde)) -> crate::ResultType<TransferSerde> {
        let _order = PEER_STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = Self::load_for_write(id)?;
        let before = config.transfer.clone();
        change(&mut config.transfer);
        let after = config.transfer.clone();
        if after != before { config.store_all(id)?; }
        Ok(after)
    }

    pub fn add_port_forward(
        id: &str,
        mapping: &(i32, String, i32),
    ) -> crate::ResultType<(Vec<(i32, String, i32)>, bool)> {
        let mut config = Self::load_for_write(id)?;
        let changed = config.insert_port_forward(mapping)?;
        if changed {
            config.store(id)?;
        }
        Ok((config.port_forwards, changed))
    }

    /// Returns whether the mappings changed.
    pub fn insert_port_forward(&mut self, mapping: &(i32, String, i32)) -> crate::ResultType<bool> {
        if !(1..=u16::MAX as i32).contains(&mapping.0) {
            return Err(anyhow!("Invalid local port-forward port"));
        }
        let mut present = false;
        let mut changed = false;
        self.port_forwards.retain_mut(|entry| {
            if entry.0 != mapping.0 {
                return true;
            }
            if present {
                changed = true;
                return false;
            }
            present = true;
            if *entry != *mapping {
                *entry = mapping.clone();
                changed = true;
            }
            true
        });
        if !present {
            if self.port_forwards.len() >= MAX_OWNED_PORT_FORWARD_MAPPINGS {
                return Err(anyhow!(
                    "Port-forward mapping limit ({MAX_OWNED_PORT_FORWARD_MAPPINGS}) reached"
                ));
            }
            self.port_forwards.push(mapping.clone());
            changed = true;
        }
        Ok(changed)
    }

    pub fn remove_port_forward(id: &str, port: i32) -> crate::ResultType<Vec<(i32, String, i32)>> {
        let mut config = Self::load_for_write(id)?;
        let previous_len = config.port_forwards.len();
        config.port_forwards.retain(|entry| entry.0 != port);
        if config.port_forwards.len() != previous_len {
            config.store(id)?;
        }
        Ok(config.port_forwards)
    }

    pub fn credential_status(id: &str) -> crate::ResultType<PeerCredentialStatus> {
        let file: PeerCredentialFile = Self::read_view(&Self::path(id))?;
        let has_saved_prs = !file.password_prs.is_empty();
        Ok(PeerCredentialStatus {
            has_saved_prs,
            can_forget: has_saved_prs || file.retired_password_present || !file.system_password.is_empty(),
        })
    }

    pub fn ui_info_json(id: &str) -> crate::ResultType<String> {
        let info: PeerUiInfo = Self::read_view(&Self::path(id))?;
        Ok(serde_json::to_string(&info)?)
    }

    pub fn remove(id: &str) -> crate::ResultType<()> {
        Self::remove_with_unlink_hook(id, |unlink| unlink())
    }

    fn remove_with_unlink_hook(
        id: &str,
        unlink: impl FnOnce(&dyn Fn() -> io::Result<()>) -> io::Result<()>,
    ) -> crate::ResultType<()> {
        let path = Self::path(id);
        if let Some(mut files) = memory::instead_of_files() {
            files.remove(&path);
            drop(files);
            beside::follow(&path);
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        let result = {
            use std::{
                ffi::CString,
                os::unix::{ffi::OsStrExt, io::AsRawFd},
            };

            let name = path
                .file_name()
                .ok_or_else(|| anyhow!("Peer configuration path has no file name"))?;
            let name = CString::new(name.as_bytes())?;
            let Some(parent) = Self::open_removal_parent(&path)? else {
                return Ok(());
            };
            let result = unlink(&|| {
                if unsafe { crate::libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
            if result.is_ok()
                || result.as_ref().err().is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
            {
                parent.sync_all().map_err(|error| anyhow!(
                    "Peer removal durability is uncertain: {error}"
                ))?;
                let mut metadata = std::mem::MaybeUninit::<crate::libc::stat>::uninit();
                if unsafe { crate::libc::fstatat(
                    parent.as_raw_fd(), name.as_ptr(), metadata.as_mut_ptr(),
                    crate::libc::AT_SYMLINK_NOFOLLOW,
                ) } == 0 {
                    return Err(anyhow!("Peer removal completion is uncertain: the selected name is present"));
                }
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(anyhow!("Failed to verify peer removal completion: {error}"));
                }
            }
            result
        };
        #[cfg(windows)]
        if !windows_config_acl::pin_parent(&path, false)? {
            return Ok(());
        }
        #[cfg(not(target_os = "linux"))]
        let result = unlink(&|| fs::remove_file(&path));
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    #[cfg(target_os = "linux")]
    fn open_removal_parent(path: &Path) -> crate::ResultType<Option<fs::File>> {
        use std::os::unix::{fs::MetadataExt, io::{AsRawFd, FromRawFd}};

        let Some(parent) = open_existing_config_parent(path)? else {
            return Ok(None);
        };
        let metadata = parent.metadata()?;
        if !metadata.file_type().is_dir()
            || metadata.uid() != unsafe { crate::libc::geteuid() }
            || metadata.mode() & 0o022 != 0
        {
            return Err(anyhow!(
                "Peer directory failed ownership/write-permission verification"
            ));
        }
        let fd = unsafe { crate::libc::openat(
            parent.as_raw_fd(), b".\0".as_ptr() as *const crate::libc::c_char,
            crate::libc::O_RDONLY | crate::libc::O_DIRECTORY
                | crate::libc::O_NOFOLLOW | crate::libc::O_CLOEXEC,
        ) };
        if fd < 0 { return Err(io::Error::last_os_error().into()); }
        let readable = unsafe { fs::File::from_raw_fd(fd) };
        let current = readable.metadata()?;
        if (current.dev(), current.ino()) != (metadata.dev(), metadata.ino())
            || current.uid() != unsafe { crate::libc::geteuid() }
            || current.mode() & 0o022 != 0
        {
            return Err(anyhow!("Peer directory changed during synchronization admission"));
        }
        Ok(Some(readable))
    }

    fn encoded_id(id: &str) -> String {
        let reserved = id.strip_prefix("base64_").is_some_and(|suffix| !suffix.is_empty());
        if reserved || id.chars().any(|c| matches!(c, '<' | '>' | ':' | '/' | '\\' | '|' | '?' | '*')) {
            "base64_".to_string() + base64::encode(id, base64::Variant::Original).as_str()
        } else {
            id.to_string()
        }
    }

    fn path(id: &str) -> PathBuf {
        let id_encoded = Self::encoded_id(id);
        if id_encoded.len() > MAX_PEER_FILE_STEM_BYTES {
            use crate::sha2::{Digest, Sha256};
            return Config::path(PEERS).join(format!(
                "{COMPACT_PEER_FILE_PREFIX}{:x}.toml", Sha256::digest(id.as_bytes()),
            ));
        }
        let path: PathBuf = [PEERS, id_encoded.as_str()].iter().collect();
        Config::with_extension(Config::path(path))
    }

    fn is_compact_path(path: &Path) -> bool {
        path.file_stem().and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(COMPACT_PEER_FILE_PREFIX))
            .is_some_and(|tag| tag.len() == 64
                && tag.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
            && path.extension().and_then(|ext| ext.to_str()) == Some("toml")
    }

    fn compact_id_matches(path: &Path, id: &str) -> bool {
        crate::is_direct_address(id)
            && Self::encoded_id(id).len() > MAX_PEER_FILE_STEM_BYTES
            && Self::path(id) == path
    }

    fn read_file<T: serde::de::DeserializeOwned>(path: &Path)
        -> Result<Option<PeerRecord<T>>, ConfigReadFailure>
    {
        if Self::is_compact_path(path) {
            let record: Option<PeerRecord<T>> = read_config_file(path)?;
            match record {
                Some(record) if Self::compact_id_matches(path, &record.peer_id) => Ok(Some(record)),
                Some(_) => Err(ConfigReadFailure::Corrupt),
                None => Ok(None),
            }
        } else {
            read_config_file(path).map(|value| value.map(|value| PeerRecord {
                peer_id: String::new(), value,
            }))
        }
    }

    fn read_view<T: serde::de::DeserializeOwned + Default>(path: &Path) -> crate::ResultType<T> {
        Self::read_file(path)
            .map(|record| record.map(|record| record.value).unwrap_or_default())
            .map_err(|_| anyhow!("Failed to read configuration view"))
    }

    fn read_compact_id(path: &Path) -> crate::ResultType<String> {
        let record: PeerRecordId = read_config_view(path)?;
        if !Self::compact_id_matches(path, &record.peer_id) {
            return Err(anyhow!("Peer record identity does not match its path"));
        }
        Ok(record.peer_id)
    }

    /// The id of the computer at `address`. It is the one that is saved already, however its address
    /// was written then, and otherwise the canonical form.
    pub fn id_of(address: &str) -> String {
        use crate::direct_address::canonical;
        let Some(name) = canonical(address) else {
            return address.to_owned();
        };
        let saved = Self::get_vec_id_modified_time_path(&None);
        let mut ids = saved.into_iter().map(|(id, _, _)| id);
        let same: Vec<String> = ids
            .by_ref()
            .filter(|id| id == address || canonical(id).as_ref() == Some(&name))
            .collect();
        let exact = same.iter().find(|id| *id == address);
        exact.or(same.first()).cloned().unwrap_or(name)
    }

    // The number of peers to load in the first round when showing the peers card list in the main window.
    // When there're too many peers, loading all of them at once will take a long time.
    // We can load them in two rouds, the first round loads the first 100 peers, and the second round loads the rest.
    // Then the UI will show the first 100 peers first, and the rest will be loaded and shown later.
    pub const BATCH_LOADING_COUNT: usize = 100;

    /// The files of all computers, or nothing if there is no folder for them.
    fn files() -> Option<Vec<PathBuf>> {
        let folder = Config::path(PEERS);
        if let Some(files) = memory::instead_of_files() {
            return Some(files.in_folder(&folder));
        }
        let entries = folder.read_dir().ok()?.flatten().map(|entry| entry.path());
        Some(entries.filter(|path| path.is_file()).collect())
    }

    fn modified_time(path: &Path) -> SystemTime {
        match memory::instead_of_files() {
            Some(files) => files.changed(path),
            None => crate::get_modified_time(path),
        }
    }

    pub fn get_vec_id_modified_time_path(
        id_filters: &Option<Vec<String>>,
    ) -> Vec<(String, SystemTime, PathBuf)> {
        if let Some(peers) = Self::files() {
            let id_filters = id_filters.as_ref().map(|ids| {
                ids.iter().map(String::as_str).collect::<HashSet<_>>()
            });
            let mut vec_id_modified_time_path = peers
                .into_iter()
                .filter(|p| p.extension().map(|p| p.to_str().unwrap_or("")) == Some("toml"))
                .filter_map(|p| {
                    let id = p.file_stem()?.to_str()?;
                    let id = if Self::is_compact_path(&p) {
                        Self::read_compact_id(&p).ok()?
                    } else if let Some(encoded) = id.strip_prefix("base64_").filter(|encoded| !encoded.is_empty()) {
                        String::from_utf8(base64::decode(encoded, base64::Variant::Original).ok()?).ok()?
                    } else {
                        id.to_owned()
                    };
                    if Self::path(&id) != p {
                        return None;
                    }
                    Some((id, p))
                })
                .filter(|(id, _)| {
                    let Some(filters) = &id_filters else {
                        return true;
                    };
                    filters.contains(id.as_str())
                })
                .map(|(id, p)| {
                    let t = Self::modified_time(&p);
                    (id, t, p)
                })
                .collect::<Vec<_>>();
            vec_id_modified_time_path.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            vec_id_modified_time_path
        } else {
            vec![]
        }
    }

    fn load_list_info(path: PathBuf) -> crate::ResultType<PeerListInfo> {
        let file: PeerListFile = Self::read_view(&path)?;
        Ok(PeerListInfo {
            info: file.info,
            alias: file.options.alias,
        })
    }

    pub fn peers(id_filters: Option<Vec<String>>) -> Vec<(String, SystemTime, PeerListInfo)> {
        let vec_id_modified_time_path = Self::get_vec_id_modified_time_path(&id_filters);
        Self::batch_peers(
            &vec_id_modified_time_path,
            0,
            Some(vec_id_modified_time_path.len()),
        )
        .0
    }

    pub fn batch_peers(
        all: &Vec<(String, SystemTime, PathBuf)>,
        from: usize,
        to: Option<usize>,
    ) -> (Vec<(String, SystemTime, PeerListInfo)>, usize) {
        Self::batch_peers_with_loader(all, from, to, Self::load_list_info)
    }

    fn batch_peers_with_loader(
        all: &Vec<(String, SystemTime, PathBuf)>,
        from: usize,
        to: Option<usize>,
        mut load: impl FnMut(PathBuf) -> crate::ResultType<PeerListInfo>,
    ) -> (Vec<(String, SystemTime, PeerListInfo)>, usize) {
        if from >= all.len() {
            return (vec![], 0);
        }

        let to = match to {
            Some(to) => to.min(all.len()),
            None => (from + Self::BATCH_LOADING_COUNT).min(all.len()),
        };

        // to <= from is unexpected, but we can just return an empty vec in this case.
        if to <= from {
            return (vec![], from);
        }

        let peers: Vec<_> = all[from..to]
            .iter()
            .filter_map(|(id, t, p)| {
                let loaded = load(p.clone());
                let c = match loaded {
                    Ok(info) => info,
                    Err(err) => {
                        log::error!("Failed to read peer list information: {err}");
                        return None;
                    }
                };
                if c.info.platform.is_empty() {
                    return None;
                }
                Some((id.clone(), t.clone(), c))
            })
            .collect();
        (peers, to)
    }

    pub fn exists(id: &str) -> bool {
        memory::exists(&Self::path(id))
    }

    serde_field_string!(
        default_view_style,
        deserialize_view_style,
        UserDefaultConfig::read(keys::OPTION_VIEW_STYLE)
    );
    serde_field_string!(
        default_scroll_style,
        deserialize_scroll_style,
        UserDefaultConfig::read(keys::OPTION_SCROLL_STYLE)
    );
    serde_field_string!(
        default_image_quality,
        deserialize_image_quality,
        UserDefaultConfig::read(keys::OPTION_IMAGE_QUALITY)
    );
    serde_field_string!(
        default_reverse_mouse_wheel,
        deserialize_reverse_mouse_wheel,
        UserDefaultConfig::read(keys::OPTION_REVERSE_MOUSE_WHEEL)
    );
    serde_field_string!(
        default_displays_as_individual_windows,
        deserialize_displays_as_individual_windows,
        UserDefaultConfig::read(keys::OPTION_DISPLAYS_AS_INDIVIDUAL_WINDOWS)
    );
    serde_field_string!(
        default_use_all_my_displays_for_the_remote_session,
        deserialize_use_all_my_displays_for_the_remote_session,
        UserDefaultConfig::read(keys::OPTION_USE_ALL_MY_DISPLAYS_FOR_THE_REMOTE_SESSION)
    );

    fn default_custom_image_quality() -> Vec<i32> {
        let f: f64 = UserDefaultConfig::read(keys::OPTION_CUSTOM_IMAGE_QUALITY)
            .parse()
            .unwrap_or(50.0);
        vec![f as _]
    }

    fn deserialize_custom_image_quality<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let v: Vec<i32> = de::Deserialize::deserialize(deserializer)?;
        if v.len() == 1 && v[0] >= 10 && v[0] <= 0xFFF {
            Ok(v)
        } else {
            Ok(Self::default_custom_image_quality())
        }
    }

    fn default_options() -> HashMap<String, String> {
        let mut mp: HashMap<String, String> = Default::default();
        let _ = [
            keys::OPTION_CODEC_PREFERENCE,
            keys::OPTION_CUSTOM_FPS,
            keys::OPTION_ZOOM_CURSOR,
            keys::OPTION_I444,
            keys::OPTION_SWAP_LEFT_RIGHT_MOUSE,
            keys::OPTION_COLLAPSE_TOOLBAR,
        ]
        .map(|key| {
            mp.insert(key.to_owned(), UserDefaultConfig::read(key));
        });
        mp
    }

    fn default_trackpad_speed() -> i32 {
        UserDefaultConfig::read(keys::OPTION_TRACKPAD_SPEED)
            .parse()
            .unwrap_or(100)
    }

    fn deserialize_trackpad_speed<'de, D>(deserializer: D) -> Result<i32, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let v: i32 = de::Deserialize::deserialize(deserializer)?;
        if v >= 10 && v <= 1000 {
            Ok(v)
        } else {
            Ok(Self::default_trackpad_speed())
        }
    }

    fn default_edge_scroll_edge_thickness() -> i32 {
        UserDefaultConfig::read(keys::OPTION_EDGE_SCROLL_EDGE_THICKNESS)
            .parse()
            .unwrap_or(100)
    }

    fn deserialize_edge_scroll_edge_thickness<'de, D>(deserializer: D) -> Result<i32, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let v: i32 = de::Deserialize::deserialize(deserializer)?;
        if v >= 20 && v <= 150 {
            Ok(v)
        } else {
            Ok(Self::default_edge_scroll_edge_thickness())
        }
    }
}

serde_field_bool!(
    ShowRemoteCursor,
    "show_remote_cursor",
    default_show_remote_cursor,
    "ShowRemoteCursor::default_show_remote_cursor"
);
serde_field_bool!(
    FollowRemoteCursor,
    "follow_remote_cursor",
    default_follow_remote_cursor,
    "FollowRemoteCursor::default_follow_remote_cursor"
);

serde_field_bool!(
    FollowRemoteWindow,
    "follow_remote_window",
    default_follow_remote_window,
    "FollowRemoteWindow::default_follow_remote_window"
);
serde_field_bool!(
    ShowQualityMonitor,
    "show_quality_monitor",
    default_show_quality_monitor,
    "ShowQualityMonitor::default_show_quality_monitor"
);
serde_field_bool!(
    DisableAudio,
    "disable_audio",
    default_disable_audio,
    "DisableAudio::default_disable_audio"
);
serde_field_bool!(
    EnableFileCopyPaste,
    "enable-file-copy-paste",
    default_enable_file_copy_paste,
    "EnableFileCopyPaste::default_enable_file_copy_paste"
);
serde_field_bool!(
    DisableClipboard,
    "disable_clipboard",
    default_disable_clipboard,
    "DisableClipboard::default_disable_clipboard"
);
serde_field_bool!(
    LockAfterSessionEnd,
    "lock_after_session_end",
    default_lock_after_session_end,
    "LockAfterSessionEnd::default_lock_after_session_end"
);
serde_field_bool!(
    TerminalPersistent,
    "terminal-persistent",
    default_terminal_persistent,
    "TerminalPersistent::default_terminal_persistent"
);
serde_field_bool!(
    PrivacyMode,
    "privacy_mode",
    default_privacy_mode,
    "PrivacyMode::default_privacy_mode"
);

serde_field_bool!(
    AllowSwapKey,
    "allow_swap_key",
    default_allow_swap_key,
    "AllowSwapKey::default_allow_swap_key"
);

serde_field_bool!(
    ViewOnly,
    "view_only",
    default_view_only,
    "ViewOnly::default_view_only"
);

serde_field_bool!(
    ShowMyCursor,
    "show_my_cursor",
    default_show_my_cursor,
    "ShowMyCursor::default_show_my_cursor"
);

fn update_preferences<T, R>(
    file: PathBuf, cache: &mut T, read_error: &'static str, mutate: impl Fn(&mut T) -> R,
) -> crate::ResultType<R>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default + Clone + PartialEq,
{
    let loaded: T = read_config_view(&file).map_err(|_| anyhow!(read_error))?;
    let mut candidate = loaded.clone();
    let result = mutate(&mut candidate);
    #[cfg(target_os = "linux")]
    let (result, _transaction) = if candidate != loaded && !keeps_nothing() {
        let parent = linux_directory::open_parent(&file)?;
        let lease = linux_directory::Lease::local_preferences(&parent, checked_config_file_name(&file)?)?;
        // The preflight preserves read-only no-ops; only this locked reread owns a write.
        let current: T = read_config_file_at(&file, Some(&parent))
            .map_err(|_| anyhow!(read_error))?
            .unwrap_or_default();
        candidate = current.clone();
        let result = mutate(&mut candidate);
        if candidate != current {
            let serialized = toml::to_string_pretty(&candidate)?;
            store_config_bytes_transaction_unix_at(
                &file, serialized.as_bytes(), ConfigStoreFault::None,
                &report_unsynced_directory,
                &|_, _, _| lease.require_current(&parent), Some(&parent),
            )?;
        }
        (result, Some((parent, lease)))
    } else { (result, None) };
    // Without files, the lock of `cache` is enough.
    if candidate != loaded && (cfg!(not(target_os = "linux")) || keeps_nothing()) {
        store_path(file, &candidate)?;
    }
    *cache = candidate;
    Ok(result)
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct LocalConfig {
    #[serde(default)]
    remote_id: String, // latest used one
    #[serde(default)]
    kb_layout_type: String,
    #[serde(default)]
    pub fav: Vec<String>,
    #[serde(default)]
    options: HashMap<String, String>,
    // Various data for flutter ui
    #[serde(default)]
    ui_flutter: HashMap<String, String>,
    /// What each computer gave this viewer after the password (`cpace::Ticket`). They are not in
    /// the file of the computer, where a write could undo the one that saves a new password.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    tickets: HashMap<String, String>,
}

impl LocalConfig {
    fn load() -> LocalConfig {
        match read_config_view(&Config::file_("_local")) {
            Ok(loaded) => loaded,
            Err(err) => {
                log::error!("Failed to load local preferences: {err}");
                Self::default()
            }
        }
    }

    fn update(mutate: impl Fn(&mut Self)) -> crate::ResultType<()> {
        let mut config = LOCAL_CONFIG.write().unwrap();
        update_preferences(Config::file_("_local"), &mut *config, "Failed to read local preferences", mutate)
    }

    pub fn get_kb_layout_type() -> String {
        LOCAL_CONFIG.read().unwrap().kb_layout_type.clone()
    }

    pub fn set_kb_layout_type(kb_layout_type: String) -> crate::ResultType<()> {
        Self::update(|candidate| candidate.kb_layout_type.clone_from(&kb_layout_type))
    }

    pub fn set_remote_id(remote_id: &str) -> crate::ResultType<()> {
        Self::update(|candidate| candidate.remote_id = remote_id.into())
    }

    pub fn get_remote_id() -> String {
        LOCAL_CONFIG.read().unwrap().remote_id.clone()
    }

    pub fn set_favorites(ids: Vec<String>, favorite: bool) -> crate::ResultType<()> {
        Self::update(|candidate| {
            if favorite {
                let additions = {
                    let mut known: HashSet<_> = candidate.fav.iter().collect();
                    ids.iter().filter(|id| known.insert(*id)).cloned().collect::<Vec<_>>()
                };
                candidate.fav.extend(additions);
            } else {
                let selected: HashSet<_> = ids.iter().collect();
                candidate.fav.retain(|id| !selected.contains(id));
            }
        })
    }

    pub fn get_ticket(id: &str) -> Option<crate::cpace::Ticket> {
        let config = LOCAL_CONFIG.read().unwrap();
        let ticket = base64::decode(config.tickets.get(id)?, base64::Variant::Original).ok()?;
        std::convert::TryInto::try_into(&ticket[..]).ok()
    }

    pub fn set_ticket(id: &str, ticket: Option<crate::cpace::Ticket>) -> crate::ResultType<()> {
        let ticket = ticket.map(|ticket| base64::encode(ticket, base64::Variant::Original));
        Self::update(|candidate| match &ticket {
            Some(ticket) => {
                candidate.tickets.insert(id.to_owned(), ticket.clone());
            }
            None => {
                candidate.tickets.remove(id);
            }
        })
    }

    pub fn get_fav() -> Vec<String> {
        LOCAL_CONFIG.read().unwrap().fav.clone()
    }

    pub fn get_option(k: &str) -> String {
        get_or(
            &OVERWRITE_LOCAL_SETTINGS,
            &LOCAL_CONFIG.read().unwrap().options,
            &DEFAULT_LOCAL_SETTINGS,
            k,
        )
        .unwrap_or_default()
    }

    // Usually get_option should be used.
    pub fn get_option_from_file(k: &str) -> String {
        get_or(
            &OVERWRITE_LOCAL_SETTINGS,
            &Self::load().options,
            &DEFAULT_LOCAL_SETTINGS,
            k,
        )
        .unwrap_or_default()
    }

    pub fn get_bool_option(k: &str) -> bool {
        option2bool(k, &Self::get_option(k))
    }

    pub fn set_option(k: String, v: String) -> crate::ResultType<()> {
        Self::update(|candidate| {
            if !is_option_can_save(&OVERWRITE_LOCAL_SETTINGS, &k, &DEFAULT_LOCAL_SETTINGS, &v) {
                candidate.options.remove(&k);
            } else if k == keys::OPTION_LANGUAGE && v == "default" {
                // An explicit system language shadows a custom client's default language.
                candidate.options.insert(k.clone(), String::new());
            } else if v.is_empty() {
                candidate.options.remove(&k);
            } else {
                candidate.options.insert(k.clone(), v.clone());
            }
        })
    }

    pub fn get_flutter_option(k: &str) -> String {
        get_or(
            &OVERWRITE_LOCAL_SETTINGS,
            &LOCAL_CONFIG.read().unwrap().ui_flutter,
            &DEFAULT_LOCAL_SETTINGS,
            k,
        )
        .unwrap_or_default()
    }

    pub fn set_flutter_option(k: String, v: String) -> crate::ResultType<()> {
        Self::update(|candidate| {
            if v.is_empty() {
                candidate.ui_flutter.remove(&k);
            } else {
                candidate.ui_flutter.insert(k.clone(), v.clone());
            }
        })
    }
}

// R-X5 / R-SV1 / R-D7a: LAN discovery is REMOVED. The `DiscoveryPeer` / `LanPeers` config types
// (the `_lan_peers` store that cached discovered MAC/ID/hostname/username/platform) are excised —
// the discovery listener/querier that populated them is gone (322aebb), the sciter Discovered-tab
// UI + ui_interface::get_lan_peers/remove_discovered are excised, and the flutter favorites merge
// no longer reads it. Nothing reads or writes `_lan_peers` anymore. (`deserialize_vec_discoverypeer`
// went with the struct.)

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct UserDefaultConfig {
    #[serde(default)]
    options: HashMap<String, String>,
}

impl UserDefaultConfig {
    fn read(key: &str) -> String {
        let mut cfg = USER_DEFAULT_CONFIG.write().unwrap();
        // Refresh external changes at most once a second, retaining confirmed values on failure.
        if cfg.1.elapsed() > Duration::from_secs(1) {
            match read_config_view::<Self>(&Config::file_("_default")) {
                Ok(loaded) => cfg.0 = loaded,
                Err(err) => log::error!("Failed to refresh display defaults: {err}"),
            }
            cfg.1 = Instant::now();
        }
        cfg.0.get(key)
    }

    pub fn get_option(key: &str) -> String {
        Self::read(key)
    }

    /// Reads the file now. `read` keeps the last known values if that fails, but before the first
    /// success those are the defaults of the product and not the choices of the user.
    fn refresh() -> Result<(), HostSettingsError> {
        let path = Config::file_("_default");
        let mut cfg = USER_DEFAULT_CONFIG.write().unwrap();
        cfg.0 = read_config_file::<Self>(&path)
            .map_err(|failure| HostSettingsError { path, failure })?
            .unwrap_or_default();
        cfg.1 = Instant::now();
        Ok(())
    }

    pub fn load() -> UserDefaultConfig {
        match read_config_view(&Config::file_("_default")) {
            Ok(loaded) => loaded,
            Err(err) => {
                log::error!("Failed to load display defaults: {err}");
                Self::default()
            }
        }
    }

    pub fn get(&self, key: &str) -> String {
        match key {
            #[cfg(any(target_os = "android", target_os = "ios"))]
            keys::OPTION_VIEW_STYLE => self.get_string(key, "adaptive", vec!["original"]),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            keys::OPTION_VIEW_STYLE => self.get_string(key, "original", vec!["adaptive"]),
            keys::OPTION_SCROLL_STYLE => {
                self.get_string(key, "scrollauto", vec!["scrolledge", "scrollbar"])
            }
            keys::OPTION_IMAGE_QUALITY => {
                self.get_string(key, "balanced", vec!["best", "low", "custom"])
            }
            keys::OPTION_CODEC_PREFERENCE => {
                normalize_codec_preference(self.get_after(key).unwrap_or_default())
            }
            keys::OPTION_CUSTOM_IMAGE_QUALITY => {
                (self.get_num(key, 50.0, 10.0, 0xFFF as f64) as i32).to_string()
            }
            keys::OPTION_CUSTOM_FPS => {
                normalize_custom_fps(self.get_after(key).as_deref().unwrap_or_default())
            }
            keys::OPTION_ENABLE_FILE_COPY_PASTE => self.get_string(key, "Y", vec!["", "N"]),
            keys::OPTION_EDGE_SCROLL_EDGE_THICKNESS => self.get_num(key, 100, 20, 150).to_string(),
            keys::OPTION_TRACKPAD_SPEED => self.get_num(key, 100, 10, 1000).to_string(),
            _ => self
                .get_after(key)
                .map(|v| v.to_string())
                .unwrap_or_default(),
        }
    }

    fn update<R>(mutate: impl Fn(&mut Self) -> R) -> crate::ResultType<R> {
        let mut cache = USER_DEFAULT_CONFIG.write().unwrap();
        let result = update_preferences(Config::file_("_default"), &mut cache.0, "Failed to read default settings", mutate)?;
        cache.1 = Instant::now();
        Ok(result)
    }

    pub fn set_option(key: String, value: String) -> crate::ResultType<String> {
        Self::update(|candidate| {
            if !is_option_can_save(
                &OVERWRITE_DISPLAY_SETTINGS,
                &key,
                &DEFAULT_DISPLAY_SETTINGS,
                &value,
            ) || value.is_empty() {
                candidate.options.remove(&key);
            } else {
                candidate.options.insert(key.clone(), value.clone());
            }
            candidate.get(&key)
        })
    }

    #[inline]
    fn get_string(&self, key: &str, default: &str, others: Vec<&str>) -> String {
        match self.get_after(key) {
            Some(option) => {
                if others.contains(&option.as_str()) {
                    option.to_owned()
                } else {
                    default.to_owned()
                }
            }
            None => default.to_owned(),
        }
    }

    #[inline]
    fn get_num<T>(&self, key: &str, default: T, min: T, max: T) -> T
    where
        T: std::str::FromStr + std::cmp::PartialOrd + std::marker::Copy,
    {
        match self.get_after(key) {
            Some(option) => {
                let v: T = option.parse().unwrap_or(default);
                if v >= min && v <= max {
                    v
                } else {
                    default
                }
            }
            None => default,
        }
    }

    fn get_after(&self, k: &str) -> Option<String> {
        get_or(
            &OVERWRITE_DISPLAY_SETTINGS,
            &self.options,
            &DEFAULT_DISPLAY_SETTINGS,
            k,
        )
    }
}

// use default value when field type is wrong
macro_rules! deserialize_default {
    ($func_name:ident, $return_type:ty) => {
        fn $func_name<'de, D>(deserializer: D) -> Result<$return_type, D::Error>
        where
            D: de::Deserializer<'de>,
        {
            Ok(de::Deserialize::deserialize(deserializer).unwrap_or_default())
        }
    };
}

deserialize_default!(deserialize_string, String);
deserialize_default!(deserialize_keypair, KeyPair);
deserialize_default!(deserialize_ports, Vec<u16>);
deserialize_default!(deserialize_families, Vec<Family>);

#[inline]
fn get_or(
    a: &RwLock<HashMap<String, String>>,
    b: &HashMap<String, String>,
    c: &RwLock<HashMap<String, String>>,
    k: &str,
) -> Option<String> {
    a.read()
        .unwrap()
        .get(k)
        .or(b.get(k))
        .or(c.read().unwrap().get(k))
        .cloned()
}

/// R-S16(b)/(c): the pinned value for `k`, if it is in the compile-time policy
/// table ([`keys::PINNED_SETTINGS`]). `None` when `k` is not a pinned key (the
/// table itself is unconditional and non-empty on every build — R-R2b).
#[inline]
fn pinned_setting(k: &str) -> Option<&'static str> {
    keys::PINNED_SETTINGS
        .iter()
        .find(|(key, _)| *key == k)
        .map(|(_, v)| *v)
}

#[inline]
fn overlay_pinned_settings(options: &mut HashMap<String, String>) {
    for &(key, value) in keys::PINNED_SETTINGS {
        options.insert(key.to_owned(), value.to_owned());
    }
}

#[inline]
fn is_option_can_save(
    overwrite: &RwLock<HashMap<String, String>>,
    k: &str,
    defaults: &RwLock<HashMap<String, String>>,
    v: &str,
) -> bool {
    // R-S16(c): pin the write funnel. A pinned policy key is never writable — by
    // a local set, an IPC Options write (R-S11), or a server-pushed config
    // merge (R-X3) — so the persisted file cannot shadow or disable the
    // compile-time policy. The callers already drop-and-purge it from the file.
    // Pinned keys are Config server-settings keys only, so the LocalConfig /
    // DisplaySettings callers of this shared guard are unaffected (no collision).
    if pinned_setting(k).is_some() {
        return false;
    }
    if overwrite.read().unwrap().contains_key(k)
        || defaults.read().unwrap().get(k).map_or(false, |x| x == v)
    {
        return false;
    }
    true
}

#[inline]
pub fn is_incoming_only() -> bool {
    HARD_SETTINGS
        .read()
        .unwrap()
        .get("conn-type")
        .map_or(false, |x| x == ("incoming"))
}

#[inline]
pub fn is_outgoing_only() -> bool {
    HARD_SETTINGS
        .read()
        .unwrap()
        .get("conn-type")
        .map_or(false, |x| x == ("outgoing"))
}

#[inline]
fn is_some_hard_opton(name: &str) -> bool {
    HARD_SETTINGS
        .read()
        .unwrap()
        .get(name)
        .map_or(false, |x| x == ("Y"))
}

#[inline]
pub fn is_disable_settings() -> bool {
    is_some_hard_opton("disable-settings")
}

// R-G4 / R-SV6 (§19): `is_disable_ab` / `is_disable_account` removed with the excised account /
// address-book / group front-end (their only callers were the deleted flutter FFI resolvers).

#[inline]
// This function must be kept the same as the one in flutter and sciter code.
// flutter: flutter/lib/common.dart -> option2bool()
// sciter: Does not have the function, but it should be kept the same.
pub fn option2bool(option: &str, value: &str) -> bool {
    if option.starts_with("enable-") {
        value != "N"
    } else if option.starts_with("allow-") || option == "stop-service" {
        value == "Y"
    } else {
        value != "N"
    }
}

// `use_ws()` and `allow_insecure_tls_fallback()` are absent (R-G4/§8): the WebSocket and proxy
// transports are excised, including the alternate TLS connector that consumed the fallback.
// Their retired option names stay pinned `N` so stale stored values cannot reappear through broad
// option reads.

pub mod keys {
    pub const OPTION_VIEW_ONLY: &str = "view_only";
    pub const OPTION_SHOW_MONITORS_TOOLBAR: &str = "show_monitors_toolbar";
    pub const OPTION_COLLAPSE_TOOLBAR: &str = "collapse_toolbar";
    pub const OPTION_SHOW_REMOTE_CURSOR: &str = "show_remote_cursor";
    pub const OPTION_FOLLOW_REMOTE_CURSOR: &str = "follow_remote_cursor";
    pub const OPTION_FOLLOW_REMOTE_WINDOW: &str = "follow_remote_window";
    pub const OPTION_ZOOM_CURSOR: &str = "zoom-cursor";
    pub const OPTION_SHOW_QUALITY_MONITOR: &str = "show_quality_monitor";
    pub const OPTION_DISABLE_AUDIO: &str = "disable_audio";
    pub const OPTION_ENABLE_FILE_COPY_PASTE: &str = "enable-file-copy-paste";
    pub const OPTION_DISABLE_CLIPBOARD: &str = "disable_clipboard";
    pub const OPTION_LOCK_AFTER_SESSION_END: &str = "lock_after_session_end";
    pub const OPTION_PRIVACY_MODE: &str = "privacy_mode";
    pub const OPTION_TOUCH_MODE: &str = "touch-mode";
    pub const OPTION_I444: &str = "i444";
    pub const OPTION_REVERSE_MOUSE_WHEEL: &str = "reverse_mouse_wheel";
    pub const OPTION_SWAP_LEFT_RIGHT_MOUSE: &str = "swap-left-right-mouse";
    pub const OPTION_DISPLAYS_AS_INDIVIDUAL_WINDOWS: &str = "displays_as_individual_windows";
    pub const OPTION_USE_ALL_MY_DISPLAYS_FOR_THE_REMOTE_SESSION: &str =
        "use_all_my_displays_for_the_remote_session";
    pub const OPTION_VIEW_STYLE: &str = "view_style";
    pub const OPTION_SCROLL_STYLE: &str = "scroll_style";
    pub const OPTION_EDGE_SCROLL_EDGE_THICKNESS: &str = "edge-scroll-edge-thickness";
    pub const OPTION_IMAGE_QUALITY: &str = "image_quality";
    pub const OPTION_CUSTOM_IMAGE_QUALITY: &str = "custom_image_quality";
    pub const OPTION_CUSTOM_FPS: &str = "custom-fps";
    pub const OPTION_CODEC_PREFERENCE: &str = "codec-preference";
    pub const OPTION_THEME: &str = "theme";
    pub const OPTION_LANGUAGE: &str = "lang";
    pub const OPTION_REMOTE_MENUBAR_DRAG_LEFT: &str = "remote-menubar-drag-left";
    pub const OPTION_REMOTE_MENUBAR_DRAG_RIGHT: &str = "remote-menubar-drag-right";
    pub const OPTION_ENABLE_CONFIRM_CLOSING_TABS: &str = "enable-confirm-closing-tabs";
    pub const OPTION_ENABLE_OPEN_NEW_CONNECTIONS_IN_TABS: &str =
        "enable-open-new-connections-in-tabs";
    pub const OPTION_TEXTURE_RENDER: &str = "use-texture-render";
    pub const OPTION_ALLOW_D3D_RENDER: &str = "allow-d3d-render";
    // R-G4 / R-SV3 / R-X1 / §18: OPTION_ENABLE_CHECK_UPDATE ("enable-check-update") and
    // OPTION_ALLOW_AUTO_UPDATE ("allow-auto-update") are removed — the version-check (R-SV3)
    // and the fetch-and-run updater (R-X1) are excised, so no key gates a removed feature.
    // The latter is also dropped from KEYS_SETTINGS below (no longer DEFAULT/OVERWRITE-settable).
    pub const OPTION_ACCESS_MODE: &str = "access-mode";
    pub const OPTION_ENABLE_KEYBOARD: &str = "enable-keyboard";
    pub const OPTION_ENABLE_CLIPBOARD: &str = "enable-clipboard";
    pub const OPTION_ENABLE_FILE_TRANSFER: &str = "enable-file-transfer";
    pub const OPTION_ENABLE_CAMERA: &str = "enable-camera";
    pub const OPTION_ENABLE_TERMINAL: &str = "enable-terminal";
    pub const OPTION_TERMINAL_PERSISTENT: &str = "terminal-persistent";
    pub const OPTION_ENABLE_AUDIO: &str = "enable-audio";
    pub const OPTION_ENABLE_TUNNEL: &str = "enable-tunnel";
    pub const OPTION_ENABLE_REMOTE_RESTART: &str = "enable-remote-restart";
    pub const OPTION_ENABLE_RECORD_SESSION: &str = "enable-record-session";
    pub const OPTION_ENABLE_BLOCK_INPUT: &str = "enable-block-input";
    pub const OPTION_ENABLE_PRIVACY_MODE: &str = "enable-privacy-mode";
    pub const OPTION_ENABLE_VIRTUAL_DISPLAY: &str = "enable-virtual-display";
    pub const OPTION_ENABLE_PERM_CHANGE_IN_ACCEPT_WINDOW: &str =
        "enable-perm-change-in-accept-window";
    pub const OPTION_ALLOW_AUTO_DISCONNECT: &str = "allow-auto-disconnect";
    pub const OPTION_AUTO_DISCONNECT_TIMEOUT: &str = "auto-disconnect-timeout";
    pub const OPTION_ALLOW_ONLY_CONN_WINDOW_OPEN: &str = "allow-only-conn-window-open";
    pub const OPTION_ALLOW_AUTO_RECORD_INCOMING: &str = "allow-auto-record-incoming";
    pub const OPTION_ALLOW_AUTO_RECORD_OUTGOING: &str = "allow-auto-record-outgoing";
    pub const OPTION_VIDEO_SAVE_DIRECTORY: &str = "video-save-directory";
    pub const OPTION_ENABLE_ABR: &str = "enable-abr";
    pub const OPTION_ALLOW_REMOVE_WALLPAPER: &str = "allow-remove-wallpaper";
    pub const OPTION_ALLOW_ALWAYS_SOFTWARE_RENDER: &str = "allow-always-software-render";
    pub const OPTION_ALLOW_LINUX_HEADLESS: &str = "allow-linux-headless";
    pub const OPTION_APPROVE_MODE: &str = "approve-mode";
    pub const OPTION_VERIFICATION_METHOD: &str = "verification-method";
    pub const OPTION_CUSTOM_RENDEZVOUS_SERVER: &str = "custom-rendezvous-server";
    pub const OPTION_API_SERVER: &str = "api-server";
    pub const OPTION_KEY: &str = "key";
    pub const OPTION_ALLOW_WEBSOCKET: &str = "allow-websocket";
    pub const OPTION_ENABLE_DIRECTX_CAPTURE: &str = "enable-directx-capture";
    pub const OPTION_ENABLE_ANDROID_SOFTWARE_ENCODING_HALF_SCALE: &str =
        "enable-android-software-encoding-half-scale";
    pub const OPTION_TRACKPAD_SPEED: &str = "trackpad-speed";
    pub const OPTION_RELAY_SERVER: &str = "relay-server";
    pub const OPTION_ALLOW_INSECURE_TLS_FALLBACK: &str = "allow-insecure-tls-fallback";
    pub const OPTION_SHOW_VIRTUAL_MOUSE: &str = "show-virtual-mouse";
    // joystick is the virtual mouse.
    // So `OPTION_SHOW_VIRTUAL_MOUSE` should also be set if `OPTION_SHOW_VIRTUAL_JOYSTICK` is set.
    pub const OPTION_SHOW_VIRTUAL_JOYSTICK: &str = "show-virtual-joystick";
    pub const OPTION_ENABLE_FLUTTER_HTTP_ON_RUST: &str = "enable-flutter-http-on-rust";
    // built-in options
    pub const OPTION_DISPLAY_NAME: &str = "display-name";
    pub const OPTION_HIDE_SECURITY_SETTINGS: &str = "hide-security-settings";
    pub const OPTION_HIDE_NETWORK_SETTINGS: &str = "hide-network-settings";
    pub const OPTION_HIDE_SERVER_SETTINGS: &str = "hide-server-settings";
    pub const OPTION_HIDE_PROXY_SETTINGS: &str = "hide-proxy-settings";
    pub const OPTION_HIDE_WEBSOCKET_SETTINGS: &str = "hide-websocket-settings";
    pub const OPTION_HIDE_STOP_SERVICE: &str = "hide-stop-service";
    pub const OPTION_ALLOW_COMMAND_LINE_SETTINGS_WHEN_SETTINGS_DISABLED: &str =
        "allow-command-line-settings-when-settings-disabled";

    pub const OPTION_HIDE_USERNAME_ON_CARD: &str = "hide-username-on-card";
    pub const OPTION_HIDE_HELP_CARDS: &str = "hide-help-cards";
    pub const OPTION_DEFAULT_CONNECT_PASSWORD: &str = "default-connect-password";
    pub const OPTION_HIDE_TRAY: &str = "hide-tray";
    pub const OPTION_ONE_WAY_CLIPBOARD_REDIRECTION: &str = "one-way-clipboard-redirection";
    pub const OPTION_ALLOW_LOGON_SCREEN_PASSWORD: &str = "allow-logon-screen-password";
    pub const OPTION_ALLOW_DEEP_LINK_PASSWORD: &str = "allow-deep-link-password";
    pub const OPTION_ALLOW_DEEP_LINK_SERVER_SETTINGS: &str = "allow-deep-link-server-settings";
    pub const OPTION_ONE_WAY_FILE_TRANSFER: &str = "one-way-file-transfer";
    pub const OPTION_USE_RAW_TCP_FOR_API: &str = "use-raw-tcp-for-api";
    pub const OPTION_HIDE_POWERED_BY_ME: &str = "hide-powered-by-me";
    pub const OPTION_MAIN_WINDOW_ALWAYS_ON_TOP: &str = "main-window-always-on-top";
    pub const OPTION_DISABLE_CHANGE_PERMANENT_PASSWORD: &str = "disable-change-permanent-password";

    // flutter local options
    pub const OPTION_FLUTTER_REMOTE_MENUBAR_STATE: &str = "remoteMenubarState";
    pub const OPTION_FLUTTER_PEER_SORTING: &str = "peer-sorting";
    pub const OPTION_FLUTTER_PEER_TAB_INDEX: &str = "peer-tab-index";
    pub const OPTION_FLUTTER_PEER_TAB_ORDER: &str = "peer-tab-order";
    pub const OPTION_FLUTTER_PEER_TAB_VISIBLE: &str = "peer-tab-visible";
    pub const OPTION_FLUTTER_PEER_CARD_UI_TYLE: &str = "peer-card-ui-type";
    // android floating window options
    pub const OPTION_DISABLE_FLOATING_WINDOW: &str = "disable-floating-window";
    pub const OPTION_FLOATING_WINDOW_SIZE: &str = "floating-window-size";
    pub const OPTION_FLOATING_WINDOW_UNTOUCHABLE: &str = "floating-window-untouchable";
    pub const OPTION_FLOATING_WINDOW_TRANSPARENCY: &str = "floating-window-transparency";
    pub const OPTION_FLOATING_WINDOW_SVG: &str = "floating-window-svg";

    // android keep screen on
    pub const OPTION_KEEP_SCREEN_ON: &str = "keep-screen-on";

    // Server-side: keep host system awake during incoming sessions (Security setting)
    pub const OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS: &str =
        "keep-awake-during-incoming-sessions";

    // Client-side: keep client system awake during outgoing sessions (General setting)
    pub const OPTION_KEEP_AWAKE_DURING_OUTGOING_SESSIONS: &str =
        "keep-awake-during-outgoing-sessions";

    pub const OPTION_DISABLE_DISCOVERY_PANEL: &str = "disable-discovery-panel";
    pub const OPTION_PRE_ELEVATE_SERVICE: &str = "pre-elevate-service";

    // Retired proxy option names remain pinned empty so stale stored or signed-custom values cannot
    // surface through whole-map option reads. There is no proxy transport or structured proxy store.
    pub const OPTION_PROXY_URL: &str = "proxy-url";
    pub const OPTION_PROXY_USERNAME: &str = "proxy-username";
    pub const OPTION_PROXY_PASSWORD: &str = "proxy-password";

    // DEFAULT_DISPLAY_SETTINGS, OVERWRITE_DISPLAY_SETTINGS
    pub const KEYS_DISPLAY_SETTINGS: &[&str] = &[
        OPTION_VIEW_ONLY,
        OPTION_SHOW_MONITORS_TOOLBAR,
        OPTION_COLLAPSE_TOOLBAR,
        OPTION_SHOW_REMOTE_CURSOR,
        OPTION_FOLLOW_REMOTE_CURSOR,
        OPTION_FOLLOW_REMOTE_WINDOW,
        OPTION_ZOOM_CURSOR,
        OPTION_SHOW_QUALITY_MONITOR,
        OPTION_DISABLE_AUDIO,
        OPTION_ENABLE_FILE_COPY_PASTE,
        OPTION_DISABLE_CLIPBOARD,
        OPTION_LOCK_AFTER_SESSION_END,
        OPTION_PRIVACY_MODE,
        OPTION_TOUCH_MODE,
        OPTION_I444,
        OPTION_REVERSE_MOUSE_WHEEL,
        OPTION_SWAP_LEFT_RIGHT_MOUSE,
        OPTION_DISPLAYS_AS_INDIVIDUAL_WINDOWS,
        OPTION_USE_ALL_MY_DISPLAYS_FOR_THE_REMOTE_SESSION,
        OPTION_VIEW_STYLE,
        OPTION_TERMINAL_PERSISTENT,
        OPTION_SCROLL_STYLE,
        OPTION_EDGE_SCROLL_EDGE_THICKNESS,
        OPTION_IMAGE_QUALITY,
        OPTION_CUSTOM_IMAGE_QUALITY,
        OPTION_CUSTOM_FPS,
        OPTION_CODEC_PREFERENCE,
        OPTION_TRACKPAD_SPEED,
    ];
    // DEFAULT_LOCAL_SETTINGS, OVERWRITE_LOCAL_SETTINGS
    pub const KEYS_LOCAL_SETTINGS: &[&str] = &[
        OPTION_THEME,
        OPTION_LANGUAGE,
        OPTION_ENABLE_CONFIRM_CLOSING_TABS,
        OPTION_ENABLE_OPEN_NEW_CONNECTIONS_IN_TABS,
        OPTION_TEXTURE_RENDER,
        OPTION_ALLOW_D3D_RENDER,
        OPTION_REMOTE_MENUBAR_DRAG_LEFT,
        OPTION_REMOTE_MENUBAR_DRAG_RIGHT,
        OPTION_FLUTTER_REMOTE_MENUBAR_STATE,
        OPTION_FLUTTER_PEER_SORTING,
        OPTION_FLUTTER_PEER_TAB_INDEX,
        OPTION_FLUTTER_PEER_TAB_ORDER,
        OPTION_FLUTTER_PEER_TAB_VISIBLE,
        OPTION_FLUTTER_PEER_CARD_UI_TYLE,
        OPTION_DISABLE_FLOATING_WINDOW,
        OPTION_FLOATING_WINDOW_SIZE,
        OPTION_FLOATING_WINDOW_UNTOUCHABLE,
        OPTION_FLOATING_WINDOW_TRANSPARENCY,
        OPTION_FLOATING_WINDOW_SVG,
        OPTION_KEEP_SCREEN_ON,
        // Client-side: keep client system awake during outgoing sessions (General setting)
        OPTION_KEEP_AWAKE_DURING_OUTGOING_SESSIONS,
        OPTION_DISABLE_DISCOVERY_PANEL,
        OPTION_PRE_ELEVATE_SERVICE,
        OPTION_ALLOW_AUTO_RECORD_OUTGOING,
        OPTION_VIDEO_SAVE_DIRECTORY,
        OPTION_TOUCH_MODE,
        OPTION_SHOW_VIRTUAL_MOUSE,
        OPTION_SHOW_VIRTUAL_JOYSTICK,
        OPTION_ENABLE_FLUTTER_HTTP_ON_RUST,
    ];
    // DEFAULT_SETTINGS, OVERWRITE_SETTINGS
    pub const KEYS_SETTINGS: &[&str] = &[
        OPTION_ACCESS_MODE,
        OPTION_ENABLE_KEYBOARD,
        OPTION_ENABLE_CLIPBOARD,
        OPTION_ENABLE_FILE_TRANSFER,
        OPTION_ENABLE_CAMERA,
        OPTION_ENABLE_TERMINAL,
        OPTION_ENABLE_AUDIO,
        OPTION_ENABLE_TUNNEL,
        OPTION_ENABLE_REMOTE_RESTART,
        OPTION_ENABLE_RECORD_SESSION,
        OPTION_ENABLE_BLOCK_INPUT,
        OPTION_ENABLE_PRIVACY_MODE,
        OPTION_ENABLE_VIRTUAL_DISPLAY,
        OPTION_ALLOW_AUTO_DISCONNECT,
        OPTION_AUTO_DISCONNECT_TIMEOUT,
        OPTION_ALLOW_ONLY_CONN_WINDOW_OPEN,
        OPTION_ALLOW_AUTO_RECORD_INCOMING,
        OPTION_ENABLE_ABR,
        OPTION_ALLOW_REMOVE_WALLPAPER,
        OPTION_ALLOW_ALWAYS_SOFTWARE_RENDER,
        OPTION_ALLOW_LINUX_HEADLESS,
        OPTION_APPROVE_MODE,
        OPTION_VERIFICATION_METHOD,
        OPTION_PROXY_URL,
        OPTION_PROXY_USERNAME,
        OPTION_PROXY_PASSWORD,
        OPTION_CUSTOM_RENDEZVOUS_SERVER,
        OPTION_API_SERVER,
        OPTION_KEY,
        OPTION_ALLOW_WEBSOCKET,
        OPTION_ENABLE_DIRECTX_CAPTURE,
        OPTION_ENABLE_ANDROID_SOFTWARE_ENCODING_HALF_SCALE,
        OPTION_RELAY_SERVER,
        OPTION_ALLOW_INSECURE_TLS_FALLBACK,
        OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS,
        // R-G4/R-X1: OPTION_ALLOW_AUTO_UPDATE removed (the updater is excised — nothing to set).
    ];

    /// R-S16(a): the controlled side's entire security policy, pinned at compile
    /// time — one auditable source of truth. `Config::get_option` returns these
    /// verbatim (R-S16(b)) and `is_option_can_save` rejects any write to them
    /// (R-S16(c)), so no key here can be defaulted-permissive or written back on
    /// — by a local process, an IPC `Options` write, or a server-pushed config
    /// merge. Pins only `Config` server-settings keys; the
    /// parallel `LocalConfig` viewer-UI map is untouched.
    ///
    /// UNCONDITIONAL: this table is the controlled-side security policy on every
    /// shipped artifact, never behind a feature flag (spec R-S16(a), R-R2b). An
    /// operator who needs a different policy edits this table and rebuilds (the
    /// R-F4 build-time-choice discipline) — never a runtime knob.
    pub const PINNED_SETTINGS: &[(&str, &str)] = &[
        // Credential & approval: the CPace PRS is the permanent password; no
        // one-time-password path, no silent click-to-accept (R-S16, R-X7).
        (OPTION_VERIFICATION_METHOD, "use-permanent-password"),
        (OPTION_APPROVE_MODE, "password"),
        // FULL ACCESS is the ONE pinned mode (R-D8/R-X8/R-F1). The CPace-authenticated peer is the
        // sovereign OWNER who holds the password (on the §17 box that password is also the OS/sudo
        // login) — §2 explicitly does NOT confine a password-knower, and the bar is SSH (one auth →
        // a full shell + port-forwarding). Denying the owner capabilities is theater (keyboard + the
        // shared sudo password already reach a root shell, a tunnel, a reboot), so every capability is
        // GRANTED — except enable-virtual-display (a native display-DRIVER surface, R-T0/#2b, below).
        // Still defensive: post-CPace (owner-only), funnel-pinned (no runtime flip — a
        // password-knower can neither widen nor narrow it, R-S16), and the genuinely-separate
        // SECOND-OS-CREDENTIAL path stays excised (Windows LogonUserW / Linux os_login->PAM, R-X14/
        // R-S18; the Linux terminal is a plain root PTY, so granting it adds no second credential).
        (OPTION_ACCESS_MODE, "full"),
        (OPTION_ENABLE_KEYBOARD, "Y"),
        (OPTION_ENABLE_CLIPBOARD, "Y"),
        (OPTION_ENABLE_FILE_TRANSFER, "Y"),
        (OPTION_ENABLE_AUDIO, "Y"),
        (OPTION_ENABLE_CAMERA, "Y"),
        (OPTION_ENABLE_TERMINAL, "Y"),
        (OPTION_ENABLE_TUNNEL, "Y"),
        (OPTION_ENABLE_REMOTE_RESTART, "Y"),
        (OPTION_ENABLE_RECORD_SESSION, "Y"),
        (OPTION_ENABLE_BLOCK_INPUT, "Y"),
        (OPTION_ENABLE_PRIVACY_MODE, "Y"),
        // The ONE exception to full access (R-T0/Appendix C #2b): enable-virtual-display drives a
        // native display-DRIVER API (Windows IddCx; the native-code surface the fork minimizes). It is
        // NOT control the owner reaches another way, and a no-op on the §17 headless Xvfb box — so it
        // stays OFF as defense-in-depth on the native-driver surface.
        (OPTION_ENABLE_VIRTUAL_DISPLAY, "N"),
        // No TOTP, no Telegram-bot push (R-X7, R-D6); trusted-devices is fully excised, not just pinned.
        ("2fa", ""),
        ("bot", ""),
        // Egress-silent: no rendezvous / relay / api / proxy (R-D6).
        // Retired proxy strings are masked here; the structured store and alternate transport are absent.
        (OPTION_API_SERVER, ""),
        (OPTION_CUSTOM_RENDEZVOUS_SERVER, ""),
        (OPTION_RELAY_SERVER, ""),
        (OPTION_PROXY_URL, ""),
        (OPTION_PROXY_USERNAME, ""),
        (OPTION_PROXY_PASSWORD, ""),
        // The trust anchor is the baked RS_PUB_KEY; no stored override exists.
        (OPTION_KEY, ""),
        // Transport / fallback hardening (R-D6, R-X14).
        (OPTION_ALLOW_WEBSOCKET, "N"),
        (OPTION_ALLOW_INSECURE_TLS_FALLBACK, "N"),
        (OPTION_ALLOW_LINUX_HEADLESS, "N"),
        // Service un-killable by a local write (R-X9); never self-DoS a headless box.
        ("stop-service", "N"),
        (OPTION_ALLOW_ONLY_CONN_WINDOW_OPEN, ""),
    ];

    // BUILDIN_SETTINGS
    pub const KEYS_BUILDIN_SETTINGS: &[&str] = &[
        OPTION_DISPLAY_NAME,
        OPTION_HIDE_SECURITY_SETTINGS,
        OPTION_HIDE_NETWORK_SETTINGS,
        OPTION_HIDE_SERVER_SETTINGS,
        OPTION_HIDE_PROXY_SETTINGS,
        OPTION_HIDE_WEBSOCKET_SETTINGS,
        OPTION_HIDE_STOP_SERVICE,
        OPTION_HIDE_USERNAME_ON_CARD,
        OPTION_HIDE_HELP_CARDS,
        OPTION_DEFAULT_CONNECT_PASSWORD,
        OPTION_HIDE_TRAY,
        OPTION_ONE_WAY_CLIPBOARD_REDIRECTION,
        OPTION_ALLOW_LOGON_SCREEN_PASSWORD,
        OPTION_ALLOW_DEEP_LINK_PASSWORD,
        OPTION_ALLOW_DEEP_LINK_SERVER_SETTINGS,
        OPTION_ONE_WAY_FILE_TRANSFER,
        OPTION_HIDE_POWERED_BY_ME,
        OPTION_MAIN_WINDOW_ALWAYS_ON_TOP,
        OPTION_DISABLE_CHANGE_PERMANENT_PASSWORD,
        OPTION_USE_RAW_TCP_FOR_API,
        OPTION_ENABLE_PERM_CHANGE_IN_ACCEPT_WINDOW,
        OPTION_ALLOW_COMMAND_LINE_SETTINGS_WHEN_SETTINGS_DISABLED,
    ];
}

pub fn common_load<
    T: serde::de::DeserializeOwned + Default,
>(
    suffix: &str,
) -> T {
    Config::load_::<T>(suffix)
}

#[cfg(test)]
mod tests {
    use super::{permanent_password::encode_permanent_password_encrypted_storage_from_h1, *};

    // On Windows this is no absolute path.
    #[cfg(unix)]
    #[test]
    fn android_app_directory_shape_is_absolute_and_clean() {
        assert!(is_absolute_clean_android_app_dir(Path::new(
            "/data/user/0/com.carriez.flutter_hbb/app_flutter"
        )));
        assert!(!is_absolute_clean_android_app_dir(Path::new("")));
        assert!(!is_absolute_clean_android_app_dir(Path::new("app_flutter")));
        assert!(!is_absolute_clean_android_app_dir(Path::new(
            "/data/user/0/../app_flutter"
        )));
        assert!(!is_absolute_clean_android_app_dir(Path::new(
            "/data/user/0/./app_flutter"
        )));
    }

    #[test]
    fn direct_only_password_config_is_not_empty() {
        let (password, password_prs) =
            derive_permanent_password_storages("direct-only password").unwrap();
        let config = Config {
            password,
            password_prs,
            salt: "direct-only-salt".to_owned(),
            ..Default::default()
        };

        assert!(config.id.is_empty());
        assert!(config.enc_id.is_empty());
        assert!(config.key_pair.0.is_empty());
        assert!(!config.is_empty());
    }

    #[test]
    fn config2_ignores_retired_network_state_and_never_serializes_it() {
        let legacy = r#"
rendezvous_server = "legacy.example:21116"
nat_type = 2
serial = 42

[socks]
proxy = "127.0.0.1:1080"
username = "legacy-user"
password = "legacy-secret"

[options]
unrelated = "preserved"
"#;

        let config: Config2 = toml::from_str(legacy).unwrap();
        assert_eq!(
            config.options.get("unrelated").map(String::as_str),
            Some("preserved")
        );

        let serialized = toml::to_string(&config).unwrap();
        assert!(!serialized.contains("socks"));
        assert!(!serialized.contains("127.0.0.1:1080"));
        assert!(!serialized.contains("legacy-user"));
        assert!(!serialized.contains("legacy-secret"));
        assert!(!serialized.contains("rendezvous_server"));
        assert!(!serialized.contains("legacy.example:21116"));
        assert!(!serialized.contains("nat_type"));
        assert!(!serialized.contains("serial"));
    }

    #[test]
    fn runtime_password_snapshot_does_not_persist() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file.clone());
        fs::remove_file(&file).ok();
        let _state_guard = ConfigStateTestGuard::new(Config::default());
        let (storage, prs_storage) =
            derive_permanent_password_storages("runtime snapshot password").unwrap();

        assert!(
            Config::set_permanent_password_storage_for_runtime(&storage, "runtime-salt").unwrap()
        );
        assert_eq!(
            Config::read_permanent_password_prs(),
            PermanentPasswordPrsRead::Available(
                decrypt_permanent_password_prs_storage(&prs_storage).unwrap()
            )
        );
        let config = CONFIG.read().unwrap();
        assert!(config.password.is_empty());
        assert!(config.password_prs.is_empty());
        drop(config);
        let durable_config = CONFIG.read().unwrap().clone();
        durable_config.store();
        let saved_config: Config = load_path(file);
        assert!(saved_config.password.is_empty());
        assert!(saved_config.password_prs.is_empty());
    }

    #[test]
    fn runtime_password_prs_replica_is_canonical_nonpersistent_and_can_clear() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file.clone());
        fs::remove_file(&file).ok();
        let _state_guard = ConfigStateTestGuard::new(Config::default());
        assert!(Config::set_permanent_password_persisted("stale user-profile password").unwrap());
        let durable = {
            let config = CONFIG.read().unwrap();
            (config.password.clone(), config.password_prs.clone())
        };
        assert!(!durable.0.is_empty());
        assert!(!durable.1.is_empty());
        let prs = base64::encode(
            &[0x5au8; PERMANENT_PASSWORD_H1_LEN],
            base64::Variant::Original,
        );

        assert!(Config::set_permanent_password_prs_for_runtime(&prs).unwrap());
        assert_eq!(
            Config::read_permanent_password_prs(),
            PermanentPasswordPrsRead::Available(prs.clone())
        );
        assert!(!Config::set_permanent_password_prs_for_runtime(&prs).unwrap());
        for invalid in [
            "not-base64",
            "YQ==",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert!(Config::set_permanent_password_prs_for_runtime(invalid).is_err());
            assert_eq!(
                Config::read_permanent_password_prs(),
                PermanentPasswordPrsRead::Available(prs.clone())
            );
        }

        assert!(Config::set_permanent_password_prs_for_runtime("").unwrap());
        assert!(matches!(
            Config::read_permanent_password_prs(),
            PermanentPasswordPrsRead::Empty
        ));
        let config = CONFIG.read().unwrap();
        assert_eq!(
            (config.password.clone(), config.password_prs.clone()),
            durable
        );
        drop(config);
        let durable_config = CONFIG.read().unwrap().clone();
        durable_config.store();
        let saved_config: Config = load_path(file);
        assert_eq!((saved_config.password, saved_config.password_prs), durable);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_patch_root_home_uses_passwd_home() {
        let expected = crate::platform::linux::get_home_dir_trusted()
            .unwrap_or_else(|| PathBuf::from("/root"));
        let patched = patch(PathBuf::from("/root"));

        assert_eq!(patched, expected);
    }

    #[cfg(unix)]
    #[test]
    fn r_s11e52_macos_service_owned_paths_ignore_ambient_home() {
        let root =
            macos_service_owned_config_root_from(Path::new("/var/root"), "com.carriez", "RustDesk")
                .unwrap();

        assert_eq!(root.home, Path::new("/var/root"));
        assert_eq!(
            root.path,
            Path::new("/var/root/Library/Application Support/com.carriez.RustDesk")
        );
        assert_eq!(root.log_path, Path::new("/var/root/Library/Logs/RustDesk"));
        assert!(macos_service_owned_config_root_from(
            Path::new("relative/root"),
            "com.carriez",
            "RustDesk"
        )
        .is_err());
        assert!(macos_service_owned_config_root_from(
            Path::new("/var/root"),
            "com.carriez",
            "../RustDesk"
        )
        .is_err());
        assert!(
            macos_service_owned_config_root_from(Path::new("/var/root"), "com.carriez", "..")
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_service_owned_config_root_derivation_is_explicit() {
        let home = Path::new("/srv/service-home");
        assert_eq!(
            linux_service_owned_config_root_from(home, "RustDesk").unwrap(),
            home.join(".config/rustdesk")
        );
        assert!(linux_service_owned_config_root_from(Path::new("relative"), "RustDesk").is_err());
        assert!(linux_service_owned_config_root_from(home, "../bad").is_err());
        assert!(linux_service_owned_config_root_from(home, "bad\\name").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_service_owned_config_root_ignores_ambient_home_and_xdg() {
        const TEST_NAME: &str =
            "config::tests::linux_service_owned_config_root_ignores_ambient_home_and_xdg";
        const ROLE_ENV: &str = "RUSTDESK_TEST_SERVICE_CONFIG_ROOT_ROLE";
        const AMBIENT_HOME: &str = "/tmp/rustdesk-attacker-selected-home";
        const AMBIENT_XDG: &str = "/tmp/rustdesk-attacker-selected-xdg";

        if std::env::var_os(ROLE_ENV).as_deref() == Some(std::ffi::OsStr::new("worker")) {
            let trusted_home = PathBuf::from("/srv/service-home");
            let expected_root =
                linux_service_owned_config_root_from(&trusted_home, &APP_NAME.read().unwrap())
                    .unwrap();
            assert_eq!(
                std::env::var_os("HOME").as_deref(),
                Some(std::ffi::OsStr::new(AMBIENT_HOME))
            );
            assert_eq!(
                std::env::var_os("XDG_CONFIG_HOME").as_deref(),
                Some(std::ffi::OsStr::new(AMBIENT_XDG))
            );

            assert_eq!(
                Config::initialize_linux_service_owned_root_from_home(trusted_home.clone())
                    .unwrap(),
                expected_root
            );
            assert_eq!(
                Config::initialize_linux_service_owned_root_from_home(trusted_home.clone())
                    .unwrap(),
                expected_root
            );
            assert!(
                Config::initialize_linux_service_owned_root_from_home(PathBuf::from(
                    "/srv/different-service-home"
                ))
                .is_err()
            );
            assert_eq!(Config::get_home(), trusted_home);
            assert_eq!(
                Config::path("authority-probe"),
                expected_root.join("authority-probe")
            );
            assert!(!Config::path("authority-probe").starts_with(AMBIENT_HOME));
            assert!(!Config::path("authority-probe").starts_with(AMBIENT_XDG));
            return;
        }

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(ROLE_ENV, "worker")
            .env("HOME", AMBIENT_HOME)
            .env("XDG_CONFIG_HOME", AMBIENT_XDG)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "service-owned config-root worker failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs accounts of its own: runs in the VM with --native-tests accounts"]
    fn linux_service_owned_config_root_native_passwd() {
        let case = std::env::var("RUSTDESK_NATIVE_SERVICE_CONFIG_CASE").unwrap();
        // scripts/native-tests.py has started this process as the account of the case.
        let home = std::env::var("RUSTDESK_NATIVE_SERVICE_CONFIG_HOME").unwrap();
        // The service does not look whether the folder is there: on a drive that hangs that would hold it up.
        let home = matches!(case.as_str(), "root" | "user-service" | "missing-home").then_some(home.as_str());
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        for field in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
            assert!(status.lines().any(|line| {
                line.strip_prefix(&format!("{field}:"))
                    .map(|value| u64::from_str_radix(value.trim(), 16).unwrap() == 0)
                    .unwrap_or(false)
            }));
        }
        assert!(status.lines().any(|line| line == "NoNewPrivs:\t1"));
        assert!(LINUX_SERVICE_OWNED_CONFIG_ROOT.get().is_none());
        *APP_NAME.write().unwrap() = "RustDesk".to_owned();
        assert_eq!(Config::get_home(), Path::new("/ambient-home"));
        assert_eq!(
            Config::path("authority-probe"),
            Path::new("/ambient-xdg/rustdesk/authority-probe")
        );

        if let Some(home) = home {
            let expected = Path::new(home).join(".config/rustdesk");
            assert_eq!(
                Config::initialize_linux_service_owned_root().unwrap(),
                expected
            );
            std::env::set_var("HOME", "/changed-home");
            std::env::set_var("XDG_CONFIG_HOME", "/changed-xdg");
            assert_eq!(
                Config::initialize_linux_service_owned_root().unwrap(),
                expected
            );
            assert_eq!(Config::get_home(), Path::new(home));
            assert_eq!(
                Config::path("authority-probe"),
                expected.join("authority-probe")
            );
            *APP_NAME.write().unwrap() = "OtherApp".to_owned();
            assert!(Config::initialize_linux_service_owned_root().is_err());
            assert_eq!(Config::get_home(), Path::new(home));
            assert_eq!(
                Config::path("authority-probe"),
                expected.join("authority-probe")
            );
        } else if case == "user-owned" {
            std::env::set_var("HOME", "/changed-home");
            std::env::set_var("XDG_CONFIG_HOME", "/changed-xdg");
            assert_eq!(Config::get_home(), Path::new("/changed-home"));
            assert_eq!(
                Config::path("authority-probe"),
                Path::new("/changed-xdg/rustdesk/authority-probe")
            );
            assert!(LINUX_SERVICE_OWNED_CONFIG_ROOT.get().is_none());
        } else {
            // The lookup itself says what is in passwd; it is the initialization that refuses.
            assert_eq!(
                crate::platform::linux::get_effective_home_dir_trusted(),
                (case != "missing-account").then(|| std::env::var("RUSTDESK_NATIVE_SERVICE_CONFIG_HOME").unwrap().into())
            );
            assert!(Config::initialize_linux_service_owned_root().is_err());
            std::env::set_var("HOME", "/var/lib/config-root-test/user");
            std::env::set_var("XDG_CONFIG_HOME", "/var/lib/config-root-test/user/.config");
            assert!(Config::initialize_linux_service_owned_root().is_err());
            assert!(LINUX_SERVICE_OWNED_CONFIG_ROOT.get().is_none());
        }
    }

    pub(super) static CONFIG_STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(super) struct ConfigStateTestGuard {
        original_config: Config,
        original_hard_settings: HashMap<String, String>,
        original_runtime_prs: Option<String>,
    }

    pub(super) struct ConfigFileRestoreGuard {
        path: PathBuf,
        original_content: Option<Vec<u8>>,
    }

    impl ConfigStateTestGuard {
        pub(in crate::config) fn new(config: Config) -> Self {
            let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
            let original_config = CONFIG.read().unwrap().clone();
            let original_hard_settings = std::mem::take(&mut *HARD_SETTINGS.write().unwrap());
            let original_runtime_prs = RUNTIME_PERMANENT_PASSWORD_PRS.read().unwrap().clone();
            *CONFIG.write().unwrap() = config;
            *RUNTIME_PERMANENT_PASSWORD_PRS.write().unwrap() = None;
            advance_permanent_password_credential_generation(&mut generation);
            Self {
                original_config,
                original_hard_settings,
                original_runtime_prs,
            }
        }
    }

    impl Drop for ConfigStateTestGuard {
        fn drop(&mut self) {
            let mut generation = PERMANENT_PASSWORD_CREDENTIAL_GENERATION.write().unwrap();
            *CONFIG.write().unwrap() = self.original_config.clone();
            *HARD_SETTINGS.write().unwrap() = self.original_hard_settings.clone();
            *RUNTIME_PERMANENT_PASSWORD_PRS.write().unwrap() = self.original_runtime_prs.clone();
            advance_permanent_password_credential_generation(&mut generation);
        }
    }

    impl ConfigFileRestoreGuard {
        pub(in crate::config) fn new(path: PathBuf) -> Self {
            let original_content = fs::read(&path).ok();
            Self {
                path,
                original_content,
            }
        }
    }

    impl Drop for ConfigFileRestoreGuard {
        fn drop(&mut self) {
            if let Some(content) = &self.original_content {
                if let Some(parent) = self.path.parent() {
                    fs::create_dir_all(parent).ok();
                }
                fs::write(&self.path, content).ok();
            } else {
                fs::remove_file(&self.path).ok();
            }
        }
    }

    fn with_config<R>(config: Config, test: impl FnOnce() -> R) -> R {
        let _guard = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let _state_guard = ConfigStateTestGuard::new(config);
        test()
    }

    #[test]
    fn test_serialize() {
        let cfg: Config = Default::default();
        let res = toml::to_string_pretty(&cfg);
        assert!(res.is_ok());
        let cfg: PeerConfig = Default::default();
        let res = toml::to_string_pretty(&cfg);
        assert!(res.is_ok());
    }

    #[test]
    fn test_local_hashed_permanent_password_without_salt_is_not_reported_as_set() {
        let h1 = compute_permanent_password_h1("p@ssw0rd", "salt123");
        let mut config = Config::default();
        config.password = encode_permanent_password_encrypted_storage_from_h1(&h1).unwrap();

        with_config(config, || {
            assert!(!Config::has_permanent_password());
        });
    }

    #[test]
    fn test_hard_settings_password_does_not_create_credential() {
        with_config(Config::default(), || {
            *HARD_SETTINGS.write().unwrap() = HashMap::from([
                ("password".to_owned(), "signed-custom-password".to_owned()),
                ("salt".to_owned(), "signed-custom-salt".to_owned()),
            ]);

            assert_eq!(
                Config::read_permanent_password_prs(),
                PermanentPasswordPrsRead::Empty
            );
            assert!(!Config::has_permanent_password());
        });
    }

    #[test]
    fn test_set_permanent_password_persists_generated_storage_salt() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file.clone());
        fs::remove_file(&file).ok();
        let _state_guard = ConfigStateTestGuard::new(Config::default());

        assert!(Config::set_permanent_password("p@ssw0rd"));
        assert!(Config::has_permanent_password());
        let saved_config: Config = load_path(file);
        assert!(!saved_config.password.is_empty());
        assert!(!saved_config.password_prs.is_empty());
        assert_eq!(saved_config.salt.len(), DEFAULT_SALT_LEN);
        assert!(saved_config
            .salt
            .chars()
            .all(|c| PERMANENT_PASSWORD_STORAGE_SALT_CHARS.contains(&c)));
    }

    #[test]
    fn test_set_permanent_password_does_not_publish_unpersisted_state() {
        with_config(Config::default(), || {
            let result = Config::set_permanent_password_with_store("new-password", |_| {
                Err(anyhow!("injected persistence failure"))
            });
            assert!(result.is_err());
            let config = CONFIG.read().unwrap();
            assert!(config.password.is_empty());
            assert!(config.password_prs.is_empty());
            assert!(config.salt.is_empty());
        });
    }

    #[cfg(unix)]
    #[test]
    fn config_transaction_faults_preserve_precommit_and_make_postcommit_fatal() {
        use std::{
            os::unix::fs::PermissionsExt,
            sync::atomic::{AtomicBool, Ordering},
        };

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-config-transaction-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join("credential.toml");

        store_config_bytes_transaction(&path, b"old", ConfigStoreFault::None).unwrap();
        let before = store_config_bytes_transaction_unix(
            &path,
            b"new-before",
            ConfigStoreFault::BeforeReplace,
            &|_| panic!("pre-replacement failure must not be fatal"),
            &|_, _, _| Ok(()),
        );
        assert!(before.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");

        let fatal = AtomicBool::new(false);
        let after = store_config_bytes_transaction_unix(
            &path,
            b"new-after",
            ConfigStoreFault::AfterReplace,
            &|_| {
                fatal.store(true, Ordering::Release);
                Err(anyhow!("simulated process-fatal durability outcome"))
            },
            &|_, _, _| Ok(()),
        );
        assert!(after.is_err());
        assert!(fatal.load(Ordering::Acquire));
        assert_eq!(fs::read(&path).unwrap(), b"new-after");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&directory).unwrap();
    }

    #[cfg(any(target_os = "android", target_os = "linux"))]
    #[test]
    fn config_transaction_traverses_search_only_existing_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-config-search-only-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let search_only = directory.join("search-only");
        let writable_parent = search_only.join("writable-parent");
        fs::create_dir_all(&writable_parent).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&search_only, fs::Permissions::from_mode(0o111)).unwrap();
        fs::set_permissions(&writable_parent, fs::Permissions::from_mode(0o700)).unwrap();
        let path = writable_parent.join("credential.toml");

        let result =
            store_config_bytes_transaction(&path, b"committed", ConfigStoreFault::None);
        fs::set_permissions(&search_only, fs::Permissions::from_mode(0o700)).unwrap();

        result.unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"committed");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn config_transaction_creates_missing_parent_components_privately() {
        use std::os::unix::fs::PermissionsExt;

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-config-create-parent-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let first = directory.join("first");
        let second = first.join("second");
        let path = second.join("credential.toml");

        store_config_bytes_transaction(&path, b"committed", ConfigStoreFault::None).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"committed");
        assert_eq!(
            fs::metadata(&first).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&second).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn replacement_failure_readback_reconciliation_requires_exact_bytes() {
        assert_eq!(
            reconcile_replacement_failure(Some(b"new"), b"new"),
            ReplacementFailureReconciliation::NewAuthoritative
        );
        assert_eq!(
            reconcile_replacement_failure(Some(b"old"), b"new"),
            ReplacementFailureReconciliation::NotNew
        );
        assert_eq!(
            reconcile_replacement_failure(None, b"new"),
            ReplacementFailureReconciliation::NotNew
        );
    }

    #[cfg(unix)]
    #[test]
    fn config_transaction_rejects_symlink_parent_and_replaces_final_link_itself() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-config-nofollow-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let real = directory.join("real");
        fs::create_dir_all(&real).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        // Linux follows a linked folder: settings_behind_a_linked_folder_are_read_and_saved.
        #[cfg(not(target_os = "linux"))]
        {
            let linked_parent = directory.join("linked-parent");
            symlink(&real, &linked_parent).unwrap();
            assert!(store_config_bytes_transaction(
                &linked_parent.join("config.toml"),
                b"blocked",
                ConfigStoreFault::None,
            )
            .is_err());
            assert!(!real.join("config.toml").exists());
        }

        let victim = directory.join("victim");
        fs::write(&victim, b"victim").unwrap();
        let final_path = real.join("config.toml");
        symlink(&victim, &final_path).unwrap();
        store_config_bytes_transaction(&final_path, b"committed", ConfigStoreFault::None).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        assert_eq!(fs::read(&final_path).unwrap(), b"committed");
        assert!(!fs::symlink_metadata(&final_path)
            .unwrap()
            .file_type()
            .is_symlink());

        fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_precommit_failure_removes_credential_temp_file() {
        let directory = std::env::temp_dir().join(format!(
            "rustdesk-config-windows-cleanup-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("credential.toml");
        let error = store_config_bytes_transaction(
            &path,
            b"new-credential",
            ConfigStoreFault::BeforeReplace,
        )
        .unwrap_err();
        // A marker keeps the directory in its place until the program ends.
        let left: Vec<_> = fs::read_dir(&directory).unwrap().map(|entry| entry.unwrap().file_name())
            .filter(|name| !name.to_string_lossy().starts_with(".in-use-")).collect();
        assert!(left.is_empty(), "{:?} after: {}", left, error);
        let _ = fs::remove_dir(&directory);
    }

    #[test]
    fn credential_generation_linearizes_authorization_before_rotation() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Barrier,
        };

        with_config(Config::default(), || {
            let old_storage =
                encode_permanent_password_encrypted_storage_from_h1(&[1u8; 32]).unwrap();
            let new_storage =
                encode_permanent_password_encrypted_storage_from_h1(&[2u8; 32]).unwrap();
            Config::set_permanent_password_storage_for_runtime(&old_storage, "salt").unwrap();
            let generation = Config::read_permanent_password_credential_snapshot().generation();

            let gate = Arc::new(Barrier::new(2));
            let authorized = Arc::new(AtomicBool::new(false));
            let auth_gate = Arc::clone(&gate);
            let auth_flag = Arc::clone(&authorized);
            let authorization = std::thread::spawn(move || {
                Config::with_current_permanent_password_generation(generation, || {
                    auth_gate.wait();
                    auth_gate.wait();
                    auth_flag.store(true, Ordering::Release);
                })
            });

            gate.wait();
            let rotation_done = Arc::new(AtomicBool::new(false));
            let rotation_flag = Arc::clone(&rotation_done);
            let rotation = std::thread::spawn(move || {
                Config::set_permanent_password_storage_for_runtime(&new_storage, "salt").unwrap();
                rotation_flag.store(true, Ordering::Release);
            });
            std::thread::sleep(Duration::from_millis(50));
            assert!(!rotation_done.load(Ordering::Acquire));
            gate.wait();

            assert!(authorization.join().unwrap().is_some());
            rotation.join().unwrap();
            assert!(authorized.load(Ordering::Acquire));
            assert!(rotation_done.load(Ordering::Acquire));
            assert!(
                Config::with_current_permanent_password_generation(generation, || ()).is_none()
            );
        });
    }

    #[test]
    fn windows_service_owned_root_derivation_is_explicit() {
        #[cfg(windows)]
        let program_data = Path::new(r"C:\ProgramData");
        #[cfg(not(windows))]
        let program_data = Path::new("/ProgramData");
        let root = windows_service_owned_config_root_from(program_data, "RustDesk").unwrap();
        assert_eq!(root, program_data.join("RustDesk").join("config"));
        assert!(windows_service_owned_config_root_from(program_data, "../bad").is_err());
        assert!(windows_service_owned_config_root_from(Path::new("relative"), "RustDesk").is_err());
    }

    #[test]
    fn test_validate_or_decrypt_keeps_plaintext_permanent_password_unchanged() {
        let mut cfg = Config::default();
        cfg.password = "p@ssw0rd".to_owned();
        cfg.salt = "".to_owned();
        Config::validate_or_decrypt_permanent_password_storage(&mut cfg).unwrap();
        assert_eq!(cfg.password, "p@ssw0rd");
        assert!(cfg.salt.is_empty());
    }

    #[test]
    fn test_validate_or_decrypt_decrypts_00_permanent_password_without_forcing_store() {
        let mut cfg = Config::default();
        let legacy_storage =
            encrypt_str_or_original("legacy-secret", ENCRYPT_MAX_LEN);
        cfg.password = legacy_storage;
        cfg.salt = "".to_owned();
        Config::validate_or_decrypt_permanent_password_storage(&mut cfg).unwrap();
        assert_eq!(cfg.password, "legacy-secret");
        assert!(cfg.salt.is_empty());
    }

    #[test]
    fn test_validate_or_decrypt_preserves_undecryptable_wellformed_00_storage() {
        // F3: a WELL-FORMED legacy `00` secretbox that fails to open is INDISTINGUISHABLE from a
        // transient machine-UUID read failure (macOS login window / Windows shutdown), so it MUST
        // be PRESERVED, never rejected — a store() coincident with such a blip must not
        // permanently wipe a possibly-valid credential. (Bit-rot lands here too, but preserving
        // an already-dead `00` is harmless: the fork authenticates from config.password_prs, and
        // an undecryptable credential still fails closed at the CPace boundary.)
        let legacy_storage =
            encrypt_str_or_original("legacy-secret", ENCRYPT_MAX_LEN);
        let mut payload = base64::decode(
            &legacy_storage.as_bytes()[PASSWORD_ENC_VERSION.len()..],
            base64::Variant::Original,
        )
        .unwrap();
        *payload.last_mut().unwrap() ^= 1; // flip a MAC bit: still well-formed, won't open

        let mut cfg = Config::default();
        cfg.password =
            PASSWORD_ENC_VERSION.to_owned() + &base64::encode(payload, base64::Variant::Original);
        cfg.salt = "salt123".to_owned();
        let original_password = cfg.password.clone();

        assert!(Config::validate_or_decrypt_permanent_password_storage(&mut cfg).is_ok());
        assert_eq!(
            cfg.password, original_password,
            "well-formed 00 blob preserved verbatim"
        );
        assert_eq!(cfg.salt, "salt123");
    }

    #[test]
    fn test_validate_or_decrypt_clears_malformed_00_storage() {
        // F3 complement: a `00`-prefixed value that is NOT a well-formed secretbox (decoded
        // payload shorter than a MAC) cannot decrypt under ANY machine-UUID, so it is definite
        // corruption, not a transient blip — rejected (→ cleared, fail closed).
        let mut cfg = Config::default();
        cfg.password =
            PASSWORD_ENC_VERSION.to_owned() + &base64::encode(b"short", base64::Variant::Original);
        cfg.salt = "salt123".to_owned();

        assert!(Config::validate_or_decrypt_permanent_password_storage(&mut cfg).is_err());
    }

    #[test]
    fn test_prepare_config_for_store_preserves_transient_00_credential() {
        // F3 end-to-end: prepare_config_for_store runs on EVERY store(); it must NOT clear a
        // well-formed-but-undecryptable `00` credential, else a store() (e.g. saving an unrelated
        // option) coincident with a transient machine-UUID failure would permanently wipe the
        // password, salt AND prs.
        let legacy_storage =
            encrypt_str_or_original("legacy-secret", ENCRYPT_MAX_LEN);
        let mut payload = base64::decode(
            &legacy_storage.as_bytes()[PASSWORD_ENC_VERSION.len()..],
            base64::Variant::Original,
        )
        .unwrap();
        *payload.last_mut().unwrap() ^= 1;
        let mut cfg = Config::default();
        cfg.password =
            PASSWORD_ENC_VERSION.to_owned() + &base64::encode(payload, base64::Variant::Original);
        cfg.salt = "salt123".to_owned();
        cfg.password_prs = "some-prs-storage".to_owned();
        let (p, s, prs) = (
            cfg.password.clone(),
            cfg.salt.clone(),
            cfg.password_prs.clone(),
        );

        Config::prepare_config_for_store(&mut cfg);

        assert_eq!(
            cfg.password, p,
            "a transient 00 credential must be preserved"
        );
        assert_eq!(cfg.salt, s);
        assert_eq!(
            cfg.password_prs, prs,
            "prs must not be wiped on a transient blip"
        );
    }

    #[test]
    fn test_prepare_config_for_store_clears_malformed_00_credential() {
        // F3 complement, end-to-end: a definitely-malformed (unrecoverable) `00` is cleared —
        // all three credential forms together (fail closed, no split-brain).
        let mut cfg = Config::default();
        cfg.password =
            PASSWORD_ENC_VERSION.to_owned() + &base64::encode(b"short", base64::Variant::Original);
        cfg.salt = "salt123".to_owned();
        cfg.password_prs = "some-prs-storage".to_owned();

        Config::prepare_config_for_store(&mut cfg);

        assert!(cfg.password.is_empty());
        assert!(cfg.salt.is_empty());
        assert!(cfg.password_prs.is_empty());
    }

    #[test]
    fn test_has_permanent_password_reflects_live_prs_not_stale_storage() {
        // F2 (coherence): `has_permanent_password` (the UI/IPC "is a permanent password set"
        // signal) MUST track the value the CPace auth boundary actually keys from — the live PRS
        // (config.password_prs) — not config.password. A password-set/prs-empty half-state (and an
        // undecryptable `01…` blob) refuses EVERY connection, so it must read as NOT set.
        let (storage, prs_storage) =
            derive_permanent_password_storages("correct horse battery staple").unwrap();

        // Fully provisioned: both at-rest forms present and decryptable → reads as set.
        let mut provisioned = Config::default();
        provisioned.password = storage.clone();
        provisioned.password_prs = prs_storage;
        provisioned.salt = "salt123".to_owned();
        with_config(provisioned, || {
            assert!(matches!(
                Config::read_permanent_password_prs(),
                PermanentPasswordPrsRead::Available(_)
            ));
            assert!(Config::has_permanent_password());
        });

        // Half-state: config.password present (and it decodes as a valid hash), but PRS empty —
        // the OLD storage-only signal reported "set" while the box refused every connection.
        let mut half = Config::default();
        half.password = storage;
        half.salt = "salt123".to_owned();
        with_config(half, || {
            assert_eq!(
                Config::read_permanent_password_prs(),
                PermanentPasswordPrsRead::Empty
            );
            assert!(!Config::has_permanent_password());
        });

        // Undecryptable current-format blob (transient machine-UUID failure): storage present but
        // neither form decrypts → reads as NOT set, and recovers to set once the UUID reads again.
        let mut opaque = Config::default();
        opaque.password = "01AAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned();
        opaque.password_prs = "01AAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned();
        opaque.salt = "salt123".to_owned();
        with_config(opaque, || {
            assert_eq!(
                Config::read_permanent_password_prs(),
                PermanentPasswordPrsRead::UndecryptableStorage
            );
            assert!(!Config::has_permanent_password());
        });
    }

    #[test]
    fn test_get_id_is_side_effect_free() {
        let mut config = Config::default();
        config.id.clear();
        config.enc_id.clear();

        with_config(config, || {
            assert_eq!(Config::get_id(), "");
            assert!(CONFIG.read().unwrap().id.is_empty());
        });
    }

    #[test]
    fn test_load_does_not_generate_id_for_empty_config() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file.clone());
        fs::remove_file(&file).ok();

        let loaded = Config::load();

        assert!(loaded.id.is_empty());
        assert!(loaded.enc_id.is_empty());
        assert!(
            !file.exists(),
            "loading a fresh config must not store a generated ID"
        );
    }

    #[test]
    fn test_store_clears_empty_id_storage() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file);
        let mut cfg = Config::default();
        cfg.enc_id = encrypt_str_or_original("123456789", ENCRYPT_MAX_LEN);

        cfg.store();

        let raw = Config::load_::<Config>("");
        assert!(raw.id.is_empty());
        assert!(raw.enc_id.is_empty());
    }

    #[test]
    fn test_load_reads_legacy_plaintext_id_without_storing() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let file = Config::file_("");
        let _file_guard = ConfigFileRestoreGuard::new(file);
        let mut raw = Config::default();
        raw.id = "123456789".to_owned();
        store_path(Config::file_(""), &raw).unwrap();

        let loaded = Config::load();

        assert_eq!(loaded.id, "123456789");
        let stored = Config::load_::<Config>("");
        assert_eq!(stored.id, "123456789");
        assert!(stored.enc_id.is_empty());
    }

    fn unique_tmp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "rustdesk-loadpath-{tag}-{}-{ts}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn store_path_writes_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = unique_tmp_dir("mode600");
        let file = dir.join("config.toml");
        store_path(file.clone(), Config2::default()).unwrap();

        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        fs::remove_dir_all(&dir).ok();
        assert_eq!(mode, 0o600);
    }

    fn windows_ace(sid: &str, flags: u8, mask: u32) -> WindowsAce {
        WindowsAce {
            allow: true,
            flags,
            mask,
            sid: sid.to_owned(),
        }
    }

    fn windows_private_directory() -> WindowsObjectSecurity {
        WindowsObjectSecurity {
            owner: "S-1-5-32-544".to_owned(),
            protected: true,
            aces: vec![
                windows_ace("S-1-5-18", 3, 0x001f_01ff),
                windows_ace("S-1-5-32-544", 3, 0x001f_01ff),
                windows_ace("S-1-5-32-545", 0, 0x0012_00a9),
            ],
        }
    }

    #[test]
    fn windows_private_directory_accepts_exactly_the_listing_entry() {
        let private = windows_private_directory();
        assert!(private.is_private_directory(UserListing::Allowed));
        assert!(!private.is_private_directory(UserListing::Denied));
        assert_eq!(private.distrust(), None);

        // An inherited listing entry would let users read what is inside.
        let mut inherited = private.clone();
        inherited.aces[2].flags = 3;
        let mut wider = private.clone();
        wider.aces[2].mask |= 0x2;
        let mut unprotected = private.clone();
        unprotected.protected = false;
        let mut missing = private.clone();
        missing.aces.pop();
        let mut repeated = private.clone();
        repeated.aces[2] = repeated.aces[1].clone();
        let mut extra = private.clone();
        extra
            .aces
            .push(windows_ace("S-1-5-21-1-2-3-1001", 3, 0x001f_01ff));
        for changed in [inherited, wider, unprotected, missing, repeated, extra] {
            assert!(
                !changed.is_private_directory(UserListing::Allowed),
                "{:?}",
                changed
            );
        }
    }

    #[test]
    fn windows_configuration_directory_stays_acceptable_to_earlier_releases() {
        let mut config = windows_private_directory();
        config.aces.pop();
        assert!(config.is_private_directory(UserListing::Denied));
        assert!(!config.is_private_directory(UserListing::Allowed));
        // Their check, which runs again after an upgrade is rolled back: a protected ACL in which
        // every entry gives full control and is inherited by files and directories.
        assert!(config.protected);
        assert!(config
            .aces
            .iter()
            .all(|ace| ace.allow && ace.mask == 0x001f_01ff && ace.flags & 3 == 3));
    }

    #[test]
    fn windows_objects_others_could_change_are_not_trusted() {
        const USER: &str = "S-1-5-21-1-2-3-1001";
        let with = |ace: WindowsAce| {
            let mut security = windows_private_directory();
            security.aces.push(ace);
            security
        };
        // What Explorer's "Continue" adds, what ProgramData passes on to a directory made in it,
        // and each right that is enough on its own.
        for mask in [
            0x001f_01ff,
            0x0000_0116,
            0x2,
            0x4,
            0x10,
            0x40,
            0x100,
            0x0001_0000,
            0x0004_0000,
            0x0008_0000,
            0x1000_0000,
            0x4000_0000,
        ] {
            assert!(
                with(windows_ace(USER, 3, mask)).distrust().is_some(),
                "{:#x}",
                mask
            );
        }
        // Reading, a deny entry and an entry that only applies to children change nothing.
        assert_eq!(with(windows_ace(USER, 3, 0x0012_00a9)).distrust(), None);
        assert_eq!(with(windows_ace(USER, 0x0b, 0x1000_0000)).distrust(), None);
        let mut deny = windows_ace(USER, 0, 0x001f_01ff);
        deny.allow = false;
        assert_eq!(with(deny).distrust(), None);

        let mut foreign = windows_private_directory();
        foreign.owner = USER.to_owned();
        assert!(foreign.distrust().is_some());
        assert!(!foreign.is_private_directory(UserListing::Allowed));
    }

    #[test]
    fn windows_directory_is_kept_unless_others_could_change_what_code_relies_on() {
        let with = |mask| {
            let mut security = windows_private_directory();
            security
                .aces
                .push(windows_ace(WindowsObjectSecurity::USERS, 2, mask));
            [Contents::Checked, Contents::Fixed, Contents::Trusted]
                .iter()
                .map(|contents| security.distrust_as(*contents).is_none())
                .collect::<Vec<_>>()
        };
        // ProgramData lets users add names to a directory it passes its ACL on to. An upgrade must
        // keep the configuration in such a product directory.
        assert_eq!(with(0x0000_0116), [true, true, false]);
        assert_eq!(with(0x0012_00a9), [true, true, true]);
        // Any of these is enough to put an old copy under a name in use.
        for mask in [0x40, 0x0004_0000, 0x0008_0000, 0x1000_0000, 0x001f_01ff] {
            assert_eq!(with(mask), [true, false, false], "{:#x}", mask);
        }
        let mut foreign = windows_private_directory();
        foreign.owner = "S-1-5-21-1-2-3-1001".to_owned();
        assert!(foreign.distrust_as(Contents::Checked).is_some());
    }

    #[test]
    fn windows_private_file_admits_nobody_else_even_to_read() {
        let mut file = windows_private_directory();
        file.protected = false;
        assert!(
            !file.is_private_file(),
            "the listing entry must not reach a file"
        );
        assert!(file.admits_others());
        file.aces.pop();
        assert!(!file.admits_others());
        for ace in &mut file.aces {
            ace.flags = 0x10;
        }
        assert!(file.is_private_file());
        file.aces.pop();
        assert!(!file.is_private_file());
    }

    #[test]
    fn windows_dacl_comparison_ignores_only_the_auto_inherited_flag() {
        let expected = windows_config_acl_sddl("S-1-5-21-1-2-3-1001", true);
        assert!(same_windows_dacl(&expected, &expected));
        let auto_inherited = expected.replacen("D:P", "D:PAI", 1);
        assert!(same_windows_dacl(&auto_inherited, &expected));
        // Losing protection, gaining an entry or changing one is still a difference.
        for different in [
            expected.replacen("D:P", "D:AI", 1),
            format!("{expected}(A;OICI;FA;;;WD)"),
            expected.replacen("OICI", "OICIID", 1),
            "D:P".to_owned(),
        ] {
            assert!(!same_windows_dacl(&different, &expected), "{}", different);
        }
    }

    #[test]
    fn windows_config_acl_sddl_is_protected_owner_system_only() {
        let user_sid = "S-1-5-21-1-2-3-1001";
        assert_eq!(
            windows_config_acl_sddl(user_sid, false),
            "D:P(A;;FA;;;SY)(A;;FA;;;S-1-5-21-1-2-3-1001)"
        );
        assert_eq!(
            windows_config_acl_sddl(user_sid, true),
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;S-1-5-21-1-2-3-1001)"
        );
        assert_eq!(
            windows_config_acl_sddl("S-1-5-18", true),
            "D:P(A;OICI;FA;;;SY)"
        );
    }

    #[test]
    fn test_load_path_first_run_returns_default_without_creating_file() {
        // F1: a NON-existent file is a genuine first run → default, and NOTHING is created.
        let dir = unique_tmp_dir("firstrun");
        let file = dir.join("absent.toml");
        let loaded: ConfigLoad<Config2> = load_path_with_status(file.clone());
        assert_eq!(loaded.value, Config2::default());
        assert_eq!(loaded.status, ConfigLoadStatus::NotFound);
        assert!(
            !file.exists(),
            "load_path must not create a file on first run"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_load_path_valid_file_loads_unchanged() {
        // F1: a valid config round-trips unchanged (the happy path is untouched).
        let dir = unique_tmp_dir("valid");
        let file = dir.join("valid.toml");
        let mut original = Config2::default();
        original.options.insert("k".to_owned(), "v".to_owned());
        store_path(file.clone(), original.clone()).unwrap();
        let loaded: ConfigLoad<Config2> = load_path_with_status(file.clone());
        assert_eq!(loaded.value, original);
        assert_eq!(loaded.status, ConfigLoadStatus::Loaded);
        assert!(file.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_load_path_present_but_corrupt_is_preserved_not_overwritten() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        // F1: a PRESENT-but-unparseable file is corruption → a fail-closed default is returned,
        // the exact corrupt bytes are PRESERVED aside for recovery, and the original path is
        // never overwritten by a default (it is vacated for a clean self-heal instead).
        let dir = unique_tmp_dir("corrupt");
        let file = dir.join("corrupt.toml");
        let corrupt_bytes = b"= = = this is not valid toml [[[".to_vec();
        fs::write(&file, &corrupt_bytes).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();

        let loaded: ConfigLoad<Config2> = load_path_with_status(file.clone());
        assert_eq!(
            loaded.value,
            Config2::default(),
            "a corrupt load yields a fail-closed default"
        );
        assert_eq!(loaded.status, ConfigLoadStatus::Corrupt);
        assert!(
            !file.exists(),
            "the corrupt file must be moved aside, not left in place to be overwritten"
        );
        let backup = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.contains(".corrupt."))
                    .unwrap_or(false)
            })
            .expect("a `.corrupt.<ts>` backup of the exact bytes must exist");
        assert_eq!(
            fs::read(&backup).unwrap(),
            corrupt_bytes,
            "the corrupt bytes are preserved verbatim for operator recovery"
        );
        #[cfg(unix)]
        {
            let mode = fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn preserved_config_hardening_rejects_symlink_targets() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = unique_tmp_dir("recovery-symlink");
        let target = dir.join("target");
        let link = dir.join("link");
        fs::write(&target, b"secret").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&target, &link).unwrap();

        assert!(harden_preserved_config_file(&link).is_err());
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        fs::remove_dir_all(&dir).ok();
        assert_eq!(mode, 0o644);
    }

    #[test]
    fn test_load_path_present_but_unreadable_is_transient_not_stale() {
        let dir = unique_tmp_dir("transient-read");
        let file = dir.join("peer.toml");
        fs::create_dir(&file).unwrap();

        let loaded: ConfigLoad<Config2> = load_path_with_status(file.clone());
        assert_eq!(loaded.value, Config2::default());
        assert_eq!(loaded.status, ConfigLoadStatus::TransientError);
        assert!(
            file.exists(),
            "a transient read failure must leave the original path available for recovery"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn peer_store_drops_retired_rdp_credential_options() {
        let dir = unique_tmp_dir("rdp-credential-store");
        let file = dir.join("peer.toml");
        let mut config = PeerConfig::default();
        config
            .options
            .insert("rdp_username".to_owned(), "account".to_owned());
        config
            .options
            .insert("rdp_password".to_owned(), "secret".to_owned());
        config
            .options
            .insert("rdp_port".to_owned(), "3390".to_owned());

        PeerConfig::store_path(&file, &config, None).unwrap();

        let stored: PeerConfig = load_path(file);
        assert!(!stored.options.contains_key("rdp_username"));
        assert!(!stored.options.contains_key("rdp_password"));
        assert_eq!(
            stored.options.get("rdp_port").map(String::as_str),
            Some("3390")
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// The files as 1.4.7-hardened.1 to .6 wrote them, so that an update keeps the saved computers with their passwords.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_computers_that_an_older_release_has_saved_are_still_known() {
        use sodiumoxide::{base64, crypto::secretbox};
        let prs = "c29tZSB2YWx1ZSBvZiAzMiBieXRlcyBmcm9tIEFyZ29uMg==";
        let mut key = crate::at_rest_storage_key().unwrap();
        key.resize(secretbox::KEYBYTES, 0);
        let nonce = secretbox::gen_nonce();
        let sealed = secretbox::seal(prs.as_bytes(), &nonce, &secretbox::Key::from_slice(&key).unwrap());
        let sealed = [&[1][..], &nonce.0, &sealed].concat();
        let stored = format!("00{}", base64::encode(sealed, base64::Variant::Original));
        let file = format!(
            r#"password = []
password_prs = {:?}
size = [0, 0, 0, 0]
size_ft = [0, 0, 0, 0]
size_pf = [0, 0, 0, 0]
view_style = "adaptive"
scroll_style = "scrollauto"
edge_scroll_edge_thickness = 100
image_quality = "custom"
custom_image_quality = [70]
show_remote_cursor = true
lock_after_session_end = true
terminal-persistent = true
privacy_mode = false
allow_swap_key = false
port_forwards = [[5900, "localhost", 3389]]
disable_audio = true
disable_clipboard = false
enable-file-copy-paste = true
show_quality_monitor = false
follow_remote_cursor = false
follow_remote_window = false
keyboard_mode = "map"
view_only = false
show_my_cursor = false
sync-init-clipboard = false
reverse_mouse_wheel = "N"
displays_as_individual_windows = "Y"
use_all_my_displays_for_the_remote_session = "N"
trackpad-speed = 100

[custom_resolutions.0]
w = 1920
h = 1080

[options]
alias = "Office"
codec-preference = "vp9"

[ui_flutter]
wm_RemoteDesktop = "{{\"width\":1300.0}}"

[info]
username = "owner"
hostname = "office"
platform = "Windows"

[transfer]
write_jobs = []
read_jobs = []
"#,
            stored.as_bytes()
        );
        let dir = unique_tmp_dir("older-release");
        let path = dir.join("192.0.2.7.toml");
        fs::write(&path, file).unwrap();
        let loaded = PeerConfig::load_path_with_status(path);
        assert_eq!(loaded.status, ConfigLoadStatus::Loaded);
        let config = loaded.value;
        assert_eq!(config.password_prs, prs.as_bytes());
        assert!(!config.has_undecryptable_credential());
        assert_eq!(config.options["alias"], "Office");
        assert_eq!(config.port_forwards, [(5900, "localhost".to_owned(), 3389)]);
        assert_eq!(config.custom_resolutions["0"], Resolution { w: 1920, h: 1080 });
        assert_eq!((config.custom_image_quality, config.keyboard_mode), (vec![70], "map".to_owned()));
        assert!(config.lock_after_session_end.v && config.terminal_persistent.v && config.disable_audio.v);
        assert_eq!((&*config.info.hostname, &*config.info.platform), ("office", "Windows"));
        fs::remove_dir_all(&dir).ok();

        let local: LocalConfig = toml::from_str(
            "remote_id = \"192.0.2.7\"\nkb_layout_type = \"\"\nsize = [0, 0, 0, 0]\nfav = [\"192.0.2.7\"]\n\n\
             [options]\nlang = \"de\"\n\n[ui_flutter]\npeer-sorting = \"Remote ID\"\n",
        )
        .unwrap();
        assert_eq!((local.remote_id, local.fav), ("192.0.2.7".to_owned(), vec!["192.0.2.7".to_owned()]));
        assert_eq!(local.options["lang"], "de");
    }

    #[test]
    fn peer_load_removes_and_rewrites_legacy_rdp_credential_options() {
        let dir = unique_tmp_dir("rdp-credential-load");
        let file = dir.join("peer.toml");
        let mut legacy = PeerConfig::default();
        legacy
            .options
            .insert("rdp_username".to_owned(), "account".to_owned());
        legacy
            .options
            .insert("rdp_password".to_owned(), "secret".to_owned());
        legacy
            .options
            .insert("rdp_port".to_owned(), "3390".to_owned());
        store_path(file.clone(), legacy).unwrap();

        let loaded = PeerConfig::load_path_with_status(file.clone());
        assert_eq!(loaded.status, ConfigLoadStatus::Loaded);
        assert!(!loaded.value.options.contains_key("rdp_username"));
        assert!(!loaded.value.options.contains_key("rdp_password"));
        assert_eq!(
            loaded.value.options.get("rdp_port").map(String::as_str),
            Some("3390")
        );

        let rewritten: PeerConfig = load_path(file);
        assert!(!rewritten.options.contains_key("rdp_username"));
        assert!(!rewritten.options.contains_key("rdp_password"));
        assert_eq!(
            rewritten.options.get("rdp_port").map(String::as_str),
            Some("3390")
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_store_does_not_double_wrap_current_format_credential() {
        // F4: a well-formed but currently-undecryptable `01…` credential (a transient machine-UUID
        // failure) is already the current at-rest form and MUST be stored VERBATIM — never
        // re-wrapped in the legacy `00` envelope. Inspect the RAW on-disk storage
        // (Config::load_ does not decrypt) right after store(); it must be unchanged.
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let _file_guard = ConfigFileRestoreGuard::new(Config::file_(""));
        let opaque = "01AAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(); // 01-prefixed, non-decryptable
        let mut cfg = Config::default();
        cfg.id = "123456789".to_owned();
        cfg.password = opaque.clone();
        cfg.salt = "salt123".to_owned();
        cfg.store();
        let raw = Config::load_::<Config>("");
        assert_eq!(
            raw.password, opaque,
            "a 01-format credential must be stored verbatim (no spurious 00 double-wrap)"
        );
    }

    #[test]
    fn test_validate_or_decrypt_rejects_encrypted_hashed_permanent_password_without_salt() {
        let mut cfg = Config::default();
        let h1 = compute_permanent_password_h1("p@ssw0rd", "salt123");
        cfg.password = encode_permanent_password_encrypted_storage_from_h1(&h1).unwrap();
        let original_password = cfg.password.clone();

        assert!(Config::validate_or_decrypt_permanent_password_storage(&mut cfg).is_err());
        assert_eq!(cfg.password, original_password);
        assert!(cfg.salt.is_empty());
    }

    #[test]
    fn test_store_preserves_existing_enc_id() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let _file_guard = ConfigFileRestoreGuard::new(Config::file_(""));
        let mut cfg = Config::default();
        cfg.id = "123456789".to_owned();
        cfg.enc_id = encrypt_str_or_original(&cfg.id, ENCRYPT_MAX_LEN);
        let original_enc_id = cfg.enc_id.clone();

        cfg.store();

        let raw = Config::load_::<Config>("");
        assert!(raw.id.is_empty());
        assert_eq!(raw.enc_id, original_enc_id);
        assert_eq!(Config::load().id, "123456789");
    }

    #[test]
    fn test_store_does_not_rewrite_existing_enc_id() {
        let _lock = CONFIG_STATE_TEST_LOCK.lock().unwrap();
        let _file_guard = ConfigFileRestoreGuard::new(Config::file_(""));
        let original_id = "123456789";
        let updated_id = "987654321";
        let mut cfg = Config::default();
        cfg.id = updated_id.to_owned();
        let original_enc_id =
            encrypt_str_or_original(original_id, ENCRYPT_MAX_LEN);
        cfg.enc_id = original_enc_id.clone();

        cfg.store();

        let stored = Config::load_::<Config>("").enc_id;
        let (stored_id, encrypted, _) = decrypt_str_or_original(&stored, PASSWORD_ENC_VERSION);
        assert_eq!(stored, original_enc_id);
        assert!(encrypted);
        assert_eq!(stored_id, original_id);
        assert_eq!(Config::load().id, original_id);
    }

    #[test]
    fn test_validate_or_decrypt_keeps_plaintext_permanent_password_with_current_prefix_and_long_base64(
    ) {
        let mut cfg = Config::default();
        let plain = "01".to_owned() + &base64::encode([42u8; 24], base64::Variant::Original);
        cfg.password = plain.clone();
        cfg.salt = "".to_owned();

        Config::validate_or_decrypt_permanent_password_storage(&mut cfg).unwrap();
        assert_eq!(cfg.password, plain);
        assert!(cfg.salt.is_empty());
    }

    #[test]
    fn test_overwrite_settings() {
        DEFAULT_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "a".to_string());
        DEFAULT_SETTINGS
            .write()
            .unwrap()
            .insert("c".to_string(), "a".to_string());
        CONFIG2
            .write()
            .unwrap()
            .options
            .insert("a".to_string(), "b".to_string());
        CONFIG2
            .write()
            .unwrap()
            .options
            .insert("b".to_string(), "b".to_string());
        OVERWRITE_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "c".to_string());
        OVERWRITE_SETTINGS
            .write()
            .unwrap()
            .insert("c".to_string(), "f".to_string());
        OVERWRITE_SETTINGS
            .write()
            .unwrap()
            .insert("d".to_string(), "c".to_string());
        let res = Config::get_options();
        assert!(res["a"] == "b");
        assert!(res["c"] == "f");
        assert!(res["b"] == "c");
        assert!(res["d"] == "c");
        assert!(Config::get_option("a") == "b");
        assert!(Config::get_option("c") == "f");
        assert!(Config::get_option("b") == "c");
        assert!(Config::get_option("d") == "c");
        DEFAULT_SETTINGS.write().unwrap().clear();
        OVERWRITE_SETTINGS.write().unwrap().clear();
        CONFIG2.write().unwrap().options.clear();

        DEFAULT_LOCAL_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "a".to_string());
        DEFAULT_LOCAL_SETTINGS
            .write()
            .unwrap()
            .insert("c".to_string(), "a".to_string());
        LOCAL_CONFIG
            .write()
            .unwrap()
            .options
            .insert("a".to_string(), "b".to_string());
        LOCAL_CONFIG
            .write()
            .unwrap()
            .options
            .insert("b".to_string(), "b".to_string());
        OVERWRITE_LOCAL_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "c".to_string());
        OVERWRITE_LOCAL_SETTINGS
            .write()
            .unwrap()
            .insert("d".to_string(), "c".to_string());
        assert!(LocalConfig::get_option("a") == "b");
        assert!(LocalConfig::get_option("c") == "a");
        assert!(LocalConfig::get_option("b") == "c");
        assert!(LocalConfig::get_option("d") == "c");
        DEFAULT_LOCAL_SETTINGS.write().unwrap().clear();
        OVERWRITE_LOCAL_SETTINGS.write().unwrap().clear();
        LOCAL_CONFIG.write().unwrap().options.clear();

        DEFAULT_DISPLAY_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "a".to_string());
        DEFAULT_DISPLAY_SETTINGS
            .write()
            .unwrap()
            .insert("c".to_string(), "a".to_string());
        USER_DEFAULT_CONFIG
            .write()
            .unwrap()
            .0
            .options
            .insert("a".to_string(), "b".to_string());
        USER_DEFAULT_CONFIG
            .write()
            .unwrap()
            .0
            .options
            .insert("b".to_string(), "b".to_string());
        OVERWRITE_DISPLAY_SETTINGS
            .write()
            .unwrap()
            .insert("b".to_string(), "c".to_string());
        OVERWRITE_DISPLAY_SETTINGS
            .write()
            .unwrap()
            .insert("d".to_string(), "c".to_string());
        // Otherwise it reads the file again if this process is older than a second.
        USER_DEFAULT_CONFIG.write().unwrap().1 = Instant::now();
        assert!(UserDefaultConfig::read("a") == "b");
        assert!(UserDefaultConfig::read("c") == "a");
        assert!(UserDefaultConfig::read("b") == "c");
        assert!(UserDefaultConfig::read("d") == "c");
        DEFAULT_DISPLAY_SETTINGS.write().unwrap().clear();
        OVERWRITE_DISPLAY_SETTINGS.write().unwrap().clear();
        LOCAL_CONFIG.write().unwrap().options.clear();
    }

    #[test]
    fn test_config_deserialize() {
        let wrong_type_str = r#"
        id = true
        enc_id = []
        password = 1
        salt = "123456"
        key_pair = {}
        "#;
        let cfg = toml::from_str::<Config>(wrong_type_str);
        assert_eq!(
            cfg,
            Ok(Config {
                salt: "123456".to_string(),
                ..Default::default()
            })
        );

        let wrong_field_str = r#"
        hello = "world"
        salt = "abc"
        "#;
        let cfg = toml::from_str::<Config>(wrong_field_str);
        assert_eq!(
            cfg,
            Ok(Config {
                salt: "abc".to_string(),
                ..Default::default()
            })
        );
    }


    #[test]
    fn test_store_load() {
        let peerconfig_id = "123456789";
        let cfg: PeerConfig = Default::default();
        cfg.store(&peerconfig_id).unwrap();
        assert_eq!(PeerConfig::load(&peerconfig_id).unwrap(), cfg);

        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                // ignore file type information by masking with 0o777 (see https://stackoverflow.com/a/50045872)
                fs::metadata(PeerConfig::path(&peerconfig_id))
                    .expect("reading metadata failed")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_a_folder_of_the_account_itself_takes_its_sockets() {
        let uid = unsafe { libc::geteuid() } as u32;
        let base = std::env::temp_dir().join(format!("rustdesk-folder-{}", std::process::id()));
        let path = |name: &str| base.join(name).to_str().unwrap().to_owned();
        fs::create_dir_all(path("own")).unwrap();
        fs::write(path("file"), "").unwrap();
        std::os::unix::fs::symlink(path("own"), path("link")).unwrap();
        assert_eq!(own_folder(path("own"), uid), Some(path("own")));
        assert_eq!(own_folder(path("own"), uid + 1), None);
        for other in ["file", "link", "missing"] {
            assert_eq!(own_folder(path(other), uid), None);
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn test_service_ipc_path_is_shared_across_uids() {
        const ROOT_UID: u32 = 0;
        const USER_UID: u32 = 1000;

        #[cfg(target_os = "linux")]
        let service_postfixes = ["_service", "_service_password"];
        #[cfg(target_os = "macos")]
        let service_postfixes = ["_service", "_service_password", "_service_credential"];

        for postfix in service_postfixes {
            assert!(is_service_ipc_postfix(postfix));
            let path_root = Config::ipc_path_for_uid(ROOT_UID, postfix);
            let path_user = Config::ipc_path_for_uid(USER_UID, postfix);
            assert_eq!(path_root, path_user);

            let app_name = APP_NAME.read().unwrap().clone();
            #[cfg(target_os = "linux")]
            let expected_parent = format!("/run/{app_name}-service/");
            #[cfg(target_os = "macos")]
            let expected_parent = format!("/tmp/{app_name}-service/");
            assert!(
                path_root.starts_with(&expected_parent),
                "unexpected service ipc path: {}",
                path_root
            );
        }

        let non_service_root = Config::ipc_path_for_uid(ROOT_UID, "");
        let non_service_user = Config::ipc_path_for_uid(USER_UID, "");
        assert_ne!(non_service_root, non_service_user);

        assert!(!is_service_ipc_postfix("_password"));
        let password_root = Config::ipc_path_for_uid(ROOT_UID, "_password");
        let password_user = Config::ipc_path_for_uid(USER_UID, "_password");
        assert_ne!(password_root, password_user);
    }
}
