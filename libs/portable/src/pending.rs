//! Files of RustDesk that another program holds, for example one that makes a backup or checksums. Windows Installer can
//! neither delete nor rename them then. It plans that for the next start of Windows, and leaves old and new files mixed
//! until then. So setup asks first whether all files are free. For a program that comes later, it looks at the plan.

#[cfg(windows)]
use std::{os::windows::fs::OpenOptionsExt, time::Duration};
use std::path::Path;
#[cfg(windows)]
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::Registry::*,
    },
};

/// A file and its new name. Without one, Windows deletes the file.
type Step = [Vec<u16>; 2];

#[cfg(windows)]
const KEY: PCWSTR = w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager");
#[cfg(windows)]
const VALUE: PCWSTR = w!("PendingFileRenameOperations");

/// RustDesk itself holds its files in a way that lets Windows Installer rename them, so it can go on running meanwhile.
#[cfg(windows)]
pub(crate) fn wait_until_files_are_free(folder: &Path, patience: Duration) -> Result<(), String> {
    let begin = std::time::Instant::now();
    while let Some(file) = first_held_file(folder) {
        if begin.elapsed() > patience {
            return Err(format!("another program uses {}", file.display()));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}

#[cfg(windows)]
fn first_held_file(folder: &Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            return first_held_file(&path);
        }
        let all = (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0;
        let opened = std::fs::OpenOptions::new().access_mode(DELETE.0).share_mode(all).open(&path);
        opened.is_err_and(|err| err.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32)).then_some(path)
    })
}

/// Nothing of what was planned for the folder happens any more.
#[cfg(windows)]
pub(crate) fn forget(folder: &Path) -> Result<(), String> {
    let steps = read()?;
    // What should have got the name of one of our files.
    let unused = steps.iter().filter(|step| !step[1].is_empty() && concerns(step, folder)).filter_map(|step| inside(&step[0], folder));
    let others = |steps: &[Step]| steps.iter().filter(|step| !concerns(step, folder)).cloned().collect();
    change(read, write, others)?;
    for file in unused {
        std::fs::remove_file(file).ok();
    }
    Ok(())
}

/// After an installation: a new file stays, although the one before it should be deleted.
#[cfg(windows)]
pub(crate) fn settle(folder: &Path) -> Result<(), String> {
    let mut there = read()?.iter().filter_map(|step| inside(&step[0], folder)).collect::<Vec<_>>();
    there.retain(|file| Path::new(file).exists());
    change(read, write, |steps| settled(steps, folder, |file| there.iter().any(|path| path == file)))
}

/// The plan belongs to all programs, and Windows has no lock for it. What another one adds between the reading and the writing
/// is lost, and nobody can see that afterwards. So `edit` only sorts what is in the memory, and that moment is short. What
/// can be seen is another program that writes back an older plan: then ours is changed again, and what it lost is added.
fn change(
    mut read: impl FnMut() -> Result<Vec<Step>, String>,
    mut write: impl FnMut(&[Step]) -> Result<(), String>,
    edit: impl Fn(&[Step]) -> Vec<Step>,
) -> Result<(), String> {
    let mut written = Vec::<Step>::new();
    for _ in 0..5 {
        let steps = read()?;
        let mut wanted = edit(&steps);
        wanted.extend(written.iter().filter(|step| !steps.contains(step)).cloned());
        if wanted == steps {
            return Ok(());
        }
        write(&wanted)?;
        written = wanted;
    }
    Err("other programs change the plan of Windows for its next start all the time".to_owned())
}

/// A file whose new version gets its name only when Windows starts the next time.
#[cfg(windows)]
pub(crate) fn waiting(folder: &Path) -> Option<String> {
    waiting_in(&read().ok()?, folder)
}

fn waiting_in(steps: &[Step], folder: &Path) -> Option<String> {
    steps.iter().find_map(|step| inside(&step[1], folder))
}

fn settled(steps: &[Step], folder: &Path, exists: impl Fn(&str) -> bool) -> Vec<Step> {
    let stays = |(at, step): &(usize, &Step)| {
        let Some(file) = inside(&step[0], folder).filter(|file| step[1].is_empty() && exists(file)) else {
            return true;
        };
        // The new version waits behind it.
        let next = steps.get(at + 1).and_then(|next| inside(&next[1], folder));
        next.is_some_and(|next| next.to_lowercase() == file.to_lowercase())
    };
    steps.iter().enumerate().filter(stays).map(|(_, step)| step.clone()).collect()
}

fn concerns(step: &Step, folder: &Path) -> bool {
    step.iter().any(|name| inside(name, folder).is_some())
}

/// The path, if it lies in the folder. Before it stand signs of Windows, for example `*1\??\` or `!\??\`.
fn inside(name: &[u16], folder: &Path) -> Option<String> {
    let name = String::from_utf16(name).ok()?;
    let path = name.split_once(r"\??\")?.1;
    let folder = folder.to_string_lossy().to_lowercase() + "\\";
    path.to_lowercase().starts_with(&folder).then(|| path.to_owned())
}

/// Two texts for each step, the second one often empty, and an empty one at the end.
fn parse(value: &[u16]) -> Vec<Step> {
    let texts = value.split(|unit| *unit == 0).map(<[u16]>::to_vec).collect::<Vec<_>>();
    let steps = texts.chunks_exact(2).map(|step| [step[0].clone(), step[1].clone()]);
    steps.take_while(|step| !step[0].is_empty()).collect()
}

fn joined(steps: &[Step]) -> Vec<u16> {
    let texts = steps.iter().flatten().flat_map(|text| text.iter().copied().chain([0]));
    texts.chain([0]).collect()
}

#[cfg(windows)]
fn read() -> Result<Vec<Step>, String> {
    let failed = |err| format!("the plan of Windows for its next start cannot be read: {err}");
    let mut size = 0;
    match unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, KEY, VALUE, RRF_RT_REG_MULTI_SZ, None, None, Some(&mut size)) } {
        ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
        result => result.ok().map_err(failed)?,
    }
    // Another program may add something meanwhile.
    let mut value = vec![0u16; size as usize / 2 + 4096];
    size = std::mem::size_of_val(&value[..]) as u32;
    let to = Some(value.as_mut_ptr().cast());
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, KEY, VALUE, RRF_RT_REG_MULTI_SZ, None, to, Some(&mut size)) }
        .ok()
        .map_err(failed)?;
    value.truncate(size as usize / 2);
    let steps = parse(&value);
    if !value.starts_with(&joined(&steps)) || value[joined(&steps).len()..].iter().any(|unit| *unit != 0) {
        return Err("the plan of Windows for its next start has an unknown form".to_owned());
    }
    Ok(steps)
}

#[cfg(windows)]
fn write(steps: &[Step]) -> Result<(), String> {
    let value = joined(steps);
    let result = if steps.is_empty() {
        unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, KEY, VALUE) }
    } else {
        let (from, size) = (value.as_ptr().cast(), std::mem::size_of_val(&value[..]) as u32);
        unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, KEY, VALUE, REG_MULTI_SZ.0, Some(from), size) }
    };
    result.ok().map_err(|err| format!("the plan of Windows for its next start cannot be changed: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDER: &str = r"C:\Program Files\RustDesk";

    fn steps(texts: &[(&str, &str)]) -> Vec<Step> {
        let name = |text: &str| if text.is_empty() { Vec::new() } else { format!(r"*1\??\{text}").encode_utf16().collect() };
        texts.iter().map(|(file, new_name)| [name(file), name(new_name)]).collect()
    }

    #[test]
    fn what_windows_planned_for_a_held_file_is_read_and_settled() {
        // From an update on Windows 11 while another program read two files. Windows deletes the new ones in the end.
        let ours = [
            (r"C:\Program Files\RustDesk\librustdesk.dll", ""),
            (r"C:\Program Files\RustDesk\TBM2630.tmp", r"C:\Program Files\RustDesk\librustdesk.dll"),
            (r"C:\Program Files\RustDesk\rustdesk.exe", ""),
            (r"C:\Program Files\RustDesk\TBM2661.tmp", r"C:\Program Files\RustDesk\RustDesk.exe"),
            (r"C:\Program Files\RustDesk\rustdesk.exe", ""),
            (r"C:\Program Files\RustDesk\librustdesk.dll", ""),
        ];
        let other = [(r"C:\Program Files\RustDesk-staging-1\state.txt", ""), (r"C:\Config.Msi\1a2b.rbf", ""), (r"C:\x.tmp", r"C:\x.dll")];
        let plan = [&steps(&other[..1])[..], &steps(&ours), &steps(&other[1..])].concat();
        assert_eq!(parse(&joined(&plan)), plan);
        assert_eq!(parse(&joined(&[])), Vec::<Step>::new());

        let folder = Path::new(FOLDER);
        let expected = [&steps(&other[..1])[..], &steps(&ours[..4]), &steps(&other[1..])].concat();
        assert_eq!(settled(&plan, folder, |_| true), expected);
        assert_eq!(settled(&plan, folder, |_| false), plan);
        assert_eq!(waiting_in(&plan, folder).as_deref(), Some(r"C:\Program Files\RustDesk\librustdesk.dll"));
        assert_eq!(waiting_in(&steps(&other), folder), None);
        assert_eq!(plan.iter().filter(|step| concerns(step, folder)).count(), ours.len());
    }

    #[test]
    fn the_plans_of_other_programs_stay() {
        use std::cell::RefCell;
        let ours = steps(&[(r"C:\Program Files\RustDesk\librustdesk.dll", "")]);
        let first = steps(&[(r"C:\a.dll", ""), (r"C:\a.tmp", r"C:\a.dll")]);
        let second = steps(&[(r"C:\b.dll", "")]);
        let others = |steps: &[Step]| steps.iter().filter(|step| !concerns(step, Path::new(FOLDER))).cloned().collect::<Vec<_>>();

        // Nothing is written if nothing of ours is in it.
        change(|| Ok(first.clone()), |_| panic!("written"), others).unwrap();

        // Another program has read the plan before, and writes it back with a step of its own, but without `first`.
        let (plan, writes) = (RefCell::new([&first[..], &ours].concat()), RefCell::new(0));
        let write = |steps: &[Step]| {
            *plan.borrow_mut() = steps.to_vec();
            *writes.borrow_mut() += 1;
            if *writes.borrow() == 1 {
                *plan.borrow_mut() = [&ours[..], &second].concat();
            }
            Ok(())
        };
        change(|| Ok(plan.borrow().clone()), write, others).unwrap();
        assert_eq!(*plan.borrow(), [&second[..], &first].concat());
        assert_eq!(*writes.borrow(), 2);

        assert!(change(|| Ok(ours.clone()), |_| Ok(()), others).is_err());
    }
}
