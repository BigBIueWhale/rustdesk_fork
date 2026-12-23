//! What Windows Installer does not do when it removes the program (res/msi/Package/Package.wxs): it ends no program whose
//! files it deletes. Such a file goes at the next start of Windows, so the tray icon of every session would stay until
//! then, and an empty folder for good.

use super::*;

/// Returns the exit code for Windows Installer, which runs this as SYSTEM before it deletes the files. It ends every
/// program that runs from the folder of this one, except this one.
pub(crate) fn end_programs() -> i32 {
    if !is_root() {
        eprintln!("Only Windows Installer removes the program.");
        return 1;
    }
    match end_all_of_this_folder() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn end_all_of_this_folder() -> ResultType<()> {
    let own = std::env::current_exe()?;
    let folder = own.parent().ok_or_else(|| anyhow!("the program has no folder"))?;
    let below = normalized_windows_path_text(folder) + "\\";
    unsafe {
        let processes = WinHandleGuard::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?)?;
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = Process32FirstW(processes.get(), &mut entry);
        while found.is_ok() {
            if entry.th32ProcessID != GetCurrentProcessId() {
                end_if_below(entry.th32ProcessID, &below);
            }
            found = Process32NextW(processes.get(), &mut entry);
        }
    }
    Ok(())
}

fn end_if_below(process_id: DWORD, below: &str) {
    let access = WIN_PROCESS_QUERY_LIMITED_INFORMATION | WIN_PROCESS_TERMINATE | WIN_PROCESS_SYNCHRONIZE;
    // Through one handle, so that the number cannot go to another program in between.
    let Ok(Ok(process)) = unsafe { WinOpenProcess(access, false, process_id) }.map(WinHandleGuard::new) else {
        return;
    };
    let is_ours = executable_path_of(&process).is_ok_and(|path| normalized_windows_path_text(&path).starts_with(below));
    if is_ours && unsafe { WinTerminateProcess(process.get(), 0) }.is_ok() {
        unsafe { WinWaitForSingleObject(process.get(), 5000) };
    }
}
