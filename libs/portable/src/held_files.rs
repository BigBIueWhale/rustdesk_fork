//! Files of RustDesk that another program holds, for example one that makes a backup or checksums. Windows Installer can
//! neither delete nor rename them then (see pending.rs). So setup asks before it changes anything whether all files are free.

use std::{
    fs,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::ERROR_SHARING_VIOLATION,
        Storage::FileSystem::{DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::RestartManager::*,
    },
};

/// RustDesk itself holds its files in a way that lets Windows Installer rename them, so it can go on running meanwhile.
pub(crate) fn wait_until_files_are_free(folder: &Path, patience: Duration) -> Result<(), String> {
    let begin = Instant::now();
    while let Some(file) = first_held_file(folder) {
        if begin.elapsed() > patience {
            return Err(format!("{} uses {}", holders(&file), file.display()));
        }
        sleep(Duration::from_secs(2));
    }
    Ok(())
}

fn first_held_file(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            return first_held_file(&path);
        }
        let all = (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0;
        let opened = fs::OpenOptions::new().access_mode(DELETE.0).share_mode(all).open(&path);
        opened.is_err_and(|err| err.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32)).then_some(path)
    })
}

/// The names and numbers of the programs, so that the owner can end them from afar.
fn holders(file: &Path) -> String {
    let path = file.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut programs = [RM_PROCESS_INFO::default(); 8];
    let (mut session, mut key) = (0, [0; CCH_RM_SESSION_KEY as usize + 1]);
    let (mut needed, mut count, mut reasons) = (0, programs.len() as u32, 0);
    let found = unsafe {
        RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())).is_ok() && {
            let found = RmRegisterResources(session, Some(&[PCWSTR(path.as_ptr())]), None, None).is_ok()
                && RmGetList(session, &mut needed, &mut count, Some(programs.as_mut_ptr()), &mut reasons).is_ok();
            let _ = RmEndSession(session);
            found
        }
    };
    if !found || count == 0 {
        return "another program".to_owned();
    }
    let name = |program: &RM_PROCESS_INFO| {
        let end = program.strAppName.iter().position(|unit| *unit == 0).unwrap_or(program.strAppName.len());
        let name = String::from_utf16_lossy(&program.strAppName[..end]);
        format!("{name} (process {})", program.Process.dwProcessId)
    };
    programs[..count as usize].iter().map(name).collect::<Vec<_>>().join(", ")
}
