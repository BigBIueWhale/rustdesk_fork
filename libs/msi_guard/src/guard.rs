use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    thread::sleep,
    time::Duration,
};

/// Longer than every limit that the program sets itself (src/platform/windows/trial.rs), so this only ends what cannot end
/// itself: a version that does not know the step, or one that hangs before it can watch the clock.
pub(crate) const LIMIT: Duration = Duration::from_secs(16 * 60);
const ERROR_TIMEOUT: i32 = 1460;
/// For Windows' own programs.
const MOMENT: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(100);

pub(crate) fn run(program: &Path, arguments: Vec<OsString>, limit: Duration) -> i32 {
    let mut command = Command::new(program);
    command.args(&arguments);
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return err.raw_os_error().unwrap_or(1),
    };
    if let Some(status) = wait(&mut child, limit) {
        return status.code().unwrap_or(1);
    }
    // What it has started first: once it has ended, that cannot be found any more.
    let process = child.id().to_string();
    system("taskkill.exe", &["/f", "/t", "/pid", &process]);
    child.kill().ok();
    wait(&mut child, MOMENT);
    let step = arguments.iter().map(|argument| argument.to_string_lossy()).collect::<Vec<_>>().join(" ");
    report(&format!(
        "A step of the update of RustDesk did not end within {} minutes and was ended: {} {step}",
        limit.as_secs() / 60,
        program.display()
    ));
    ERROR_TIMEOUT
}

/// Counts the waits and not the clock: the time in which the computer sleeps must not count.
fn wait(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let mut left = limit;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        left = left.checked_sub(TICK)?;
        sleep(TICK);
    }
}

/// Runs a program of Windows, for a moment at most.
fn system(name: &str, arguments: &[&str]) {
    if let Ok(mut child) = Command::new(system_folder().join(name)).args(arguments).spawn() {
        wait(&mut child, MOMENT);
    }
}

fn system_folder() -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32")
}

/// In the event log of Windows, where the release notes tell the owner to look (as setup does).
fn report(message: &str) {
    let message = message.replace(['"', '\r', '\n'], " ");
    system("eventcreate.exe", &["/L", "APPLICATION", "/SO", "RustDesk Update", "/ID", "1", "/T", "WARNING", "/D", &message]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    fn cmd(arguments: &[&str], limit: Duration) -> i32 {
        let arguments = ["/d", "/c"].iter().chain(arguments).map(OsString::from).collect();
        run(&system_folder().join("cmd.exe"), arguments, limit)
    }

    #[test]
    fn a_program_that_ends_gives_its_exit_code() {
        let begin = Instant::now();
        assert_eq!(cmd(&["exit", "7"], Duration::from_secs(60)), 7);
        assert!(begin.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_program_that_hangs_ends_with_all_that_it_has_started() {
        let folder = env::temp_dir().join(format!("msi-guard-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // It starts another one, which writes a file after five seconds, and then waits for a minute.
        let script = "@echo off\r\ncd /d \"%~dp0\"\r\n\
            start \"\" /b cmd /d /c \"ping -n 6 127.0.0.1 >nul & echo x>survived\"\r\n\
            ping -n 60 127.0.0.1 >nul\r\n";
        let file = folder.join("hang.cmd");
        fs::write(&file, script).unwrap();
        let begin = Instant::now();
        assert_eq!(cmd(&[file.to_str().unwrap()], Duration::from_secs(2)), ERROR_TIMEOUT);
        assert!(begin.elapsed() < Duration::from_secs(30), "{:?}", begin.elapsed());
        sleep(Duration::from_secs(10));
        assert!(!folder.join("survived").exists(), "what the program had started went on");
        fs::remove_dir_all(&folder).unwrap();
    }
}
