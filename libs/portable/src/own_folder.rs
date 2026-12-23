//! The folder that holds the program of the viewer while it runs. It lies below the local folder of the account, gets
//! another name each time, and only this account can open it. If somebody runs the viewer as administrator, it lies below
//! the program files, and only administrators can open it: other programs of the user could change the files otherwise, or
//! lead the viewer to another place, and get his rights that way.
//!
//! Each file stays open until the end, and nobody else can write, rename or delete it meanwhile. It is compared after
//! that begins, so what runs is what was packed.
//!
//! If the computer loses its power, the folder stays, and the next start removes it. It holds only the program.

use crate::protection::{has_reparse_point, HandleGuard};
use std::{
    collections::hash_map::RandomState,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, Hasher},
    io::{self, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    core::{GUID, PCWSTR, PWSTR},
    Win32::{
        Foundation::{LocalFree, ERROR_SHARING_VIOLATION, HANDLE, HLOCAL},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            GetTokenInformation, TokenElevation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateDirectoryW, GetFinalPathNameByHandleW, DELETE, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, READ_CONTROL,
        },
        System::{
            Com::CoTaskMemFree,
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_System, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    },
};

const FOLDER: &str = "RustDesk Viewer";
/// For somebody who has just looked at a new file, such as a virus scanner.
const PATIENCE: Duration = Duration::from_secs(10);

fn text_of(text: PWSTR) -> OsString {
    OsString::from_wide(unsafe { text.as_wide() })
}

fn known_folder(id: &GUID) -> Result<PathBuf, String> {
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
        .map_err(|err| format!("Windows does not name one of its folders: {err}"))?;
    let folder = PathBuf::from(text_of(path));
    unsafe { CoTaskMemFree(Some(path.0 as _)) };
    Ok(folder)
}

fn text_of_sid(sid: PSID) -> windows::core::Result<String> {
    unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text)?;
        let copy = text_of(text).to_string_lossy().into_owned();
        LocalFree(Some(HLOCAL(text.0 as _)));
        Ok(copy)
    }
}

pub(crate) struct Account {
    /// Who alone may open the folder, besides the system.
    sid: String,
    /// Where the folders of all copies lie that this account runs at the moment.
    place: PathBuf,
}

impl Account {
    pub(crate) fn of_this_process() -> Result<Self, String> {
        let sid = owner().map_err(|err| format!("Windows does not say who runs this: {err}"))?;
        let is_administrator = sid == ADMINISTRATORS;
        let parent = known_folder(if is_administrator { &FOLDERID_ProgramFiles } else { &FOLDERID_LocalAppData })?;
        Ok(Self { sid, place: parent.join(FOLDER) })
    }
}

const ADMINISTRATORS: &str = "S-1-5-32-544";

/// This account, or all administrators if this process has their rights.
fn owner() -> windows::core::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }?;
    let token = HandleGuard(token);
    let mut size = 0;
    let mut elevation = TOKEN_ELEVATION::default();
    unsafe {
        let length = std::mem::size_of_val(&elevation) as u32;
        GetTokenInformation(token.0, TokenElevation, Some(&mut elevation as *mut _ as _), length, &mut size)?;
    }
    if elevation.TokenIsElevated != 0 {
        return Ok(ADMINISTRATORS.to_owned());
    }
    // A SID has at most 68 bytes. The words align what the structure points into.
    let mut user = [0u64; 32];
    unsafe {
        let length = std::mem::size_of_val(&user) as u32;
        GetTokenInformation(token.0, TokenUser, Some(user.as_mut_ptr() as _), length, &mut size)?;
        text_of_sid((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn owner_of(folder: &File) -> windows::core::Result<String> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        let handle = HANDLE(folder.as_raw_handle());
        let (what, owner) = (OWNER_SECURITY_INFORMATION, Some(&mut sid as *mut _));
        GetSecurityInfo(handle, SE_FILE_OBJECT, what, owner, None, None, None, Some(&mut descriptor)).ok()?;
        let text = text_of_sid(sid);
        LocalFree(Some(HLOCAL(descriptor.0)));
        text
    }
}

/// Fails if there is something with this name.
fn create_private(path: &Path, owner: &str) -> windows::core::Result<()> {
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let permissions = wide(format!("O:{owner}D:P(A;OICI;FA;;;{owner})(A;OICI;FA;;;SY)").as_ref());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        let text = PCWSTR(permissions.as_ptr());
        ConvertStringSecurityDescriptorToSecurityDescriptorW(text, SDDL_REVISION_1, &mut descriptor, None)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let result = CreateDirectoryW(PCWSTR(wide(path.as_os_str()).as_ptr()), Some(&attributes));
        LocalFree(Some(HLOCAL(descriptor.0)));
        result
    }
}

/// Holds a folder: nobody can delete it, or rename it or a folder that contains it. [`owner_of`] needs the right to read its permissions.
fn hold(folder: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode((FILE_LIST_DIRECTORY | READ_CONTROL).0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(folder)
}

/// Where this folder really lies. Links on the way there could lead to another one later.
fn real_path(folder: &File) -> Result<PathBuf, String> {
    let mut buffer = [0; 1024];
    let length = unsafe { GetFinalPathNameByHandleW(HANDLE(folder.as_raw_handle()), &mut buffer, FILE_NAME_NORMALIZED) };
    let path = buffer
        .get(..length as usize)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("the folder of the viewer has no name: {}", io::Error::last_os_error()))?;
    let path = String::from_utf16(path).map_err(|_| "the folder of the viewer has a name that is no text".to_owned())?;
    if path.starts_with(r"\\?\UNC\") {
        return Err("the local folder of this account is on another computer, which could change the program".to_owned());
    }
    // Few programs know this notation, and Flutter is none of them.
    Ok(path.strip_prefix(r"\\?\").unwrap_or(&path).into())
}

/// Repeats what fails because somebody else has the file open for a moment.
fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match action() {
            Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

pub(crate) struct OwnFolder {
    path: PathBuf,
    /// The folder, and then its files.
    held: Vec<File>,
}

impl OwnFolder {
    pub(crate) fn create(account: &Account) -> Result<Self, String> {
        let Account { sid: owner, place } = account;
        let failed = |err: &dyn std::fmt::Display| format!("No folder can be created in {}: {err}", place.display());
        let mut last = None;
        for _ in 0..8 {
            // A copy that ends at this moment removes it.
            fs::create_dir_all(place).map_err(|err| failed(&err))?;
            let random = || RandomState::new().build_hasher().finish();
            let path = place.join(format!("{:016x}{:016x}", random(), random()));
            if let Err(err) = create_private(&path, owner) {
                last = Some(failed(&err));
                continue;
            }
            match hold(&path).and_then(|folder| Ok((owner_of(&folder)?, folder))) {
                // The user may exchange a folder of an administrator until it is held, but cannot make one of theirs.
                Ok((found, _)) if found != *owner => {
                    last = Some(failed(&"somebody has exchanged it"));
                }
                Ok((_, folder)) => {
                    let mut own = Self { path, held: Vec::new() };
                    let real = real_path(&folder);
                    own.held.push(folder);
                    own.path = real?;
                    return Ok(own);
                }
                // Another copy that starts at this moment takes it for one that was left behind.
                Err(err) => last = Some(failed(&err)),
            }
        }
        Err(last.unwrap_or_else(|| failed(&"no name is free")))
    }

    /// Writes one of the files, and holds it.
    pub(crate) fn add(&mut self, path: &str, content: &[u8]) -> Result<(), String> {
        let target = self.path.join(path.replace('/', r"\"));
        let write = || -> io::Result<File> {
            fs::create_dir_all(target.parent().unwrap_or(&self.path))?;
            let mut file = OpenOptions::new().write(true).create_new(true).share_mode(0).open(&target)?;
            file.write_all(content)?;
            drop(file);
            // From here on, nobody can change it any more. So this is the time to compare it.
            let mut held = patiently(|| {
                let mut options = OpenOptions::new();
                options.read(true).share_mode(FILE_SHARE_READ.0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
                options.open(&target)
            })?;
            let mut written = Vec::with_capacity(content.len());
            held.read_to_end(&mut written)?;
            if !held.metadata()?.is_file() || written != content {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "somebody has changed it"));
            }
            Ok(held)
        };
        let held = write().map_err(|err| format!("{} cannot be used: {err}", target.display()))?;
        self.held.push(held);
        Ok(())
    }

    /// Runs one of the files until it ends, and returns its exit code. It ends with this process as well.
    pub(crate) fn run(&self, program: &str, arguments: impl Iterator<Item = OsString>) -> io::Result<i32> {
        let system = known_folder(&FOLDERID_System).map_err(|err| io::Error::new(io::ErrorKind::NotFound, err))?;
        // What the program starts, such as a browser, stays in the folder where it began. It must not be this one.
        let mut program = Command::new(self.path.join(program)).args(arguments).current_dir(system).spawn()?;
        let _job = end_together(HANDLE(program.as_raw_handle()));
        Ok(program.wait()?.code().unwrap_or(1))
    }
}

impl Drop for OwnFolder {
    fn drop(&mut self) {
        self.held.clear();
        remove(&self.path);
        if let Some(place) = self.path.parent() {
            // Not while there are others in it.
            fs::remove_dir(place).ok();
        }
    }
}

/// The program ends when the last handle of the job is closed, however this process ends. What the program starts, such
/// as a browser, goes on. An old Windows may refuse this; then only the end of the program ends it.
fn end_together(program: HANDLE) -> windows::core::Result<HandleGuard> {
    unsafe {
        let job = HandleGuard(CreateJobObjectW(None, PCWSTR::null())?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        let length = std::mem::size_of_val(&limits) as u32;
        SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &limits as *const _ as _, length)?;
        AssignProcessToJobObject(job.0, program)?;
        Ok(job)
    }
}

/// The system may need a moment to let go of a program that has ended, and a virus scanner may look at it once more.
fn remove(folder: &Path) {
    let deadline = Instant::now() + PATIENCE;
    while let Err(err) = fs::remove_dir_all(folder) {
        if err.kind() == io::ErrorKind::NotFound || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Removes the folders of copies that could not do it themselves, for example because the power failed.
pub(crate) fn remove_abandoned(account: &Account) {
    let is_ours = |name: &str| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    let place = &account.place;
    // Held, so that it stays the same. A link could lead an administrator to somewhere else.
    let held = hold(place).and_then(|held| Ok((held.metadata()?, held)));
    if !matches!(&held, Ok((metadata, _)) if metadata.is_dir() && !has_reparse_point(metadata)) {
        return;
    }
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().map_or(false, is_ours) {
            continue;
        }
        // A copy that runs does not allow this, see `hold`.
        let is_abandoned = OpenOptions::new()
            .access_mode(DELETE.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(entry.path())
            .is_ok();
        if is_abandoned {
            // This never follows a link.
            fs::remove_dir_all(entry.path()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_gets_its_folder_keeps_it_and_removes_it() {
        let place = std::env::temp_dir().join(format!("viewer-folder-{}", std::process::id()));
        let account = Account { sid: owner().unwrap(), place: place.clone() };
        let mut own = OwnFolder::create(&account).unwrap();
        own.add("data/a.txt", b"content").unwrap();
        // What another copy does when it starts.
        fs::create_dir(place.join("0123456789abcdef0123456789abcdef")).unwrap();
        remove_abandoned(&account);
        assert_eq!(fs::read_dir(&place).unwrap().count(), 1);
        assert_eq!(fs::read(own.path.join(r"data\a.txt")).unwrap(), b"content");
        drop(own);
        assert!(!place.exists());
    }
}
