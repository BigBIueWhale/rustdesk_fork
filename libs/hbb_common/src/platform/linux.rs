use std::{
    convert::TryInto,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio},
};
use users::{get_current_uid, get_effective_uid, get_user_by_uid, os::unix::UserExt};

lazy_static::lazy_static! {
    pub static ref DISTRO: Distro = Distro::new();
}

const LOGINCTL_PATHS: [&str; 2] = ["/usr/bin/loginctl", "/bin/loginctl"];
const LOGINCTL_STDOUT_MAX_BYTES: usize = 1024 * 1024;
const LOGINCTL_LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
/// The service itself waits longer: a busy computer must not cost the owner his desktop.
const CONTROLLED_SESSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub struct LoginctlLookup<'a> {
    deadline: std::time::Instant,
    remaining_stdout_bytes: usize,
    stdout_budget_exceeded: bool,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> LoginctlLookup<'a> {
    pub fn new(deadline: std::time::Instant, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            deadline,
            remaining_stdout_bytes: LOGINCTL_STDOUT_MAX_BYTES,
            stdout_budget_exceeded: false,
            cancelled,
        }
    }

    pub fn check_pending(&self) -> io::Result<()> {
        if (self.cancelled)() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "loginctl lookup cancelled",
            ));
        }
        if std::time::Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "loginctl lookup deadline exceeded",
            ));
        }
        if self.stdout_budget_exceeded {
            return Err(invalid_loginctl_output(
                "loginctl lookup stdout budget exceeded",
            ));
        }
        Ok(())
    }

    fn properties(
        &mut self,
        session: &str,
        properties: &[LoginctlProperty],
    ) -> io::Result<Vec<String>> {
        if session.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "loginctl session identifier is empty",
            ));
        }
        let output = self.query(LoginctlQuery::SessionProperties {
            session,
            properties,
        })?;
        parse_loginctl_session_properties(&output.stdout, properties)
    }

    fn query(&mut self, query: LoginctlQuery<'_>) -> io::Result<std::process::Output> {
        self.check_pending()?;
        let loginctl = trusted_command_path(&LOGINCTL_PATHS).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "loginctl was not found at a trusted fixed path",
            )
        })?;
        let mut command = Command::new(loginctl);
        configure_loginctl_environment(&mut command);
        command.args(query.arguments());
        configure_command_close_nonstdio_on_exec(&mut command)?;
        let output = capture_loginctl_output(&mut command, self)?;
        if !output.status.success() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("loginctl query failed with {}", output.status),
            ));
        }
        Ok(output)
    }

    pub fn active_session_values(
        &mut self,
        indices: &[usize],
    ) -> io::Result<Vec<String>> {
        self.active_session_values_after(indices, "")
    }

    /// `current` is the session that is controlled now. Beside the physical screen, a computer can
    /// have several desktops of xrdp or VNC, and another login must not take its place.
    pub fn active_session_values_after(
        &mut self,
        indices: &[usize],
        current: &str,
    ) -> io::Result<Vec<String>> {
        let session = find_controlled_session(
            &mut |query| self.query(query).map(|output| output.stdout),
            &SessionRecord::read,
            current,
        )?;
        self.check_pending()?;
        Ok(session_values(indices, session.as_ref()))
    }
}

type AskLogind<'a> = &'a mut dyn FnMut(LoginctlQuery) -> io::Result<Vec<u8>>;
type ReadRecord<'a> = &'a dyn Fn(&str) -> io::Result<Option<SessionRecord>>;

fn find_controlled_session(
    ask: AskLogind,
    record: ReadRecord,
    current: &str,
) -> io::Result<Option<LoginctlSession>> {
    // The desktop on the screen comes before everything else. These two questions find it, however many
    // sessions others open and close meanwhile.
    if let Some(id) = id_on_screen(ask) {
        let session = observe_session(ask, record, id, current)?;
        if session.as_ref().is_some_and(LoginctlSession::is_desktop_on_screen) {
            return Ok(session);
        }
    }
    let mut sessions = Vec::new();
    for id in parse_loginctl_session_ids(&ask(LoginctlQuery::ListSessions)?)? {
        sessions.extend(observe_session(ask, record, id, current)?);
    }
    Ok(controlled_session_of(&sessions, current).cloned())
}

/// The session on the screen. A computer without a screen may have no such seat.
fn id_on_screen(ask: AskLogind) -> Option<String> {
    let answer = ask(LoginctlQuery::SessionOnScreen).ok()?;
    let id = parse_loginctl_session_properties(&answer, &[LoginctlProperty::ActiveSession]).ok()?.pop()?;
    parse_loginctl_session_ids(id.as_bytes()).ok()?.pop()
}

/// `None` if the session has ended meanwhile, or if it can be no desktop.
fn observe_session(
    ask: AskLogind,
    record: ReadRecord,
    id: String,
    current: &str,
) -> io::Result<Option<LoginctlSession>> {
    let record_of_it = record(&id)?;
    if record_of_it.as_ref().is_some_and(SessionRecord::is_only_text_from_elsewhere) {
        return Ok(None);
    }
    let properties = &LOGINCTL_SELECTION_PROPERTIES;
    match ask(LoginctlQuery::SessionProperties { session: &id, properties }) {
        Ok(answer) => {
            let values = parse_loginctl_session_properties(&answer, properties)?;
            let session = LoginctlSession::from_properties(id, values)?;
            // At a seat, `startx` makes a desktop of a text login. Whoever is there sits in front of the
            // computer. logind deletes a record that it cannot write, for example while /run is full, and
            // the session goes on. The one that is controlled was looked at when it was chosen.
            let counts = !session.seat.is_empty()
                || record_of_it.map_or(session.id == current, |record| record.began_as_desktop);
            Ok(Some(session).filter(|_| counts))
        }
        Err(err) if is_without_answer(&err) => Err(err),
        // Many end every minute on a busy computer, and one of them says nothing about the others.
        Err(err) => match record(&id)? {
            Some(_) => Err(err),
            None => Ok(None),
        },
    }
}

fn is_without_answer(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::TimedOut | io::ErrorKind::Interrupted)
}

/// Whether this session is over for certain. It is for the case that a lookup fails: the others may keep it
/// from its end for as long as they like, and a desktop that is gone must not be served that long.
pub fn session_has_ended(id: &str) -> bool {
    let deadline = std::time::Instant::now() + CONTROLLED_SESSION_TIMEOUT;
    let mut lookup = LoginctlLookup::new(deadline, &|| false);
    has_ended(&mut |query| lookup.query(query).map(|output| output.stdout), &SessionRecord::read, id)
}

fn has_ended(ask: AskLogind, record: ReadRecord, id: &str) -> bool {
    let properties = &[LoginctlProperty::State];
    match ask(LoginctlQuery::SessionProperties { session: id, properties }) {
        Ok(answer) => parse_loginctl_session_properties(&answer, properties)
            .is_ok_and(|values| values == ["closing"]),
        Err(err) if is_without_answer(&err) => false,
        // This is also the answer while logind itself is away.
        Err(_) => matches!(record(id), Ok(None)),
    }
}

/// What logind has written down about a session. Only this says as what the session began: whoever
/// owns a session may call it a desktop later (`SetType`). An SSH login that does so would become the
/// desktop of a computer that has no other one, with a screen that this account draws.
struct SessionRecord {
    /// logind up to v245 does not write this down, and there nobody can change the type.
    began_as_desktop: bool,
    names_a_seat: bool,
}

impl SessionRecord {
    /// `None` if there is no record. In most cases the session has ended.
    fn read(id: &str) -> io::Result<Option<Self>> {
        const LIMIT: u64 = 64 * 1024;
        let mut text = Vec::new();
        match std::fs::File::open(Path::new("/run/systemd/sessions").join(id)) {
            Ok(file) => file.take(LIMIT).read_to_end(&mut text)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        Ok(Some(Self::parse(&String::from_utf8_lossy(&text))))
    }

    fn parse(text: &str) -> Self {
        // The owner of a session also chooses the name of its display, with line breaks if he likes. The
        // types and the seat stand before it.
        let is_from_logind = |line: &&str| !line.starts_with("DISPLAY=");
        let value_of = |name| {
            text.lines().take_while(is_from_logind).find_map(|line| line.strip_prefix(name))
        };
        let began_as = value_of("ORIGINAL_TYPE=").or_else(|| value_of("TYPE="));
        Self {
            began_as_desktop: began_as.is_some_and(is_type_of_desktop),
            names_a_seat: value_of("SEAT=").is_some(),
        }
    }

    /// Saves the question to logind. There can be thousands of these.
    fn is_only_text_from_elsewhere(&self) -> bool {
        !self.began_as_desktop && !self.names_a_seat
    }
}

fn is_type_of_desktop(session_type: &str) -> bool {
    matches!(session_type, "x11" | "wayland" | "mir")
}

/// The desktop on the screen comes first. Without one, the session that is controlled stays. Then
/// comes a desktop behind a text console, which is "online" only, then one that has no screen, of
/// xrdp for example, and last whoever has logged in on the text console.
fn controlled_session_of<'a>(
    sessions: &'a [LoginctlSession],
    current: &str,
) -> Option<&'a LoginctlSession> {
    let is_active = |session: &&LoginctlSession| session.state == "active";
    let is_there = |session: &&LoginctlSession| is_active(session) || session.state == "online";
    let is_desktop = |session: &&LoginctlSession| is_type_of_desktop(&session.display_server);
    let on_screen = |session: &&LoginctlSession| session.seat == "seat0";
    sessions.iter()
        .find(|session| session.is_desktop_on_screen())
        .or_else(|| {
            sessions.iter().find(|session| {
                session.id == current
                    && is_there(session)
                    && (on_screen(session) || is_desktop(session))
            })
        })
        .or_else(|| {
            sessions.iter().find(|session| on_screen(session) && is_desktop(session) && is_there(session))
        })
        .or_else(|| sessions.iter().find(|session| is_desktop(session) && is_active(session)))
        .or_else(|| sessions.iter().find(|session| on_screen(session) && is_active(session)))
}

/// The id, UID, user name, display server and type of the session that is controlled, or empty texts
/// without one. The type of a login on a text console is "tty", while its display server counts as X11.
/// An error says nothing about the session.
pub fn controlled_session(current: &str) -> io::Result<[String; 5]> {
    let deadline = std::time::Instant::now() + CONTROLLED_SESSION_TIMEOUT;
    LoginctlLookup::new(deadline, &|| false)
        .active_session_values_after(&[0, 1, 2, 4, 5], current)?
        .try_into()
        .map_err(|_| invalid_loginctl_output("loginctl selection property count differs"))
}

pub struct OwnedAuthorizationChild {
    child: Child,
    pidfd: Option<OwnedFd>,
    reaped: bool,
}

impl OwnedAuthorizationChild {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let mut disposition = unsafe { std::mem::zeroed::<libc::sigaction>() };
        if unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut disposition) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if disposition.sa_sigaction == libc::SIG_IGN || disposition.sa_flags & libc::SA_NOCLDWAIT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "authorization child cannot retain wait ownership",
            ));
        }
        let mut owner = Self {
            child: command.spawn()?,
            pidfd: None,
            reaped: false,
        };
        // No other waiter receives this child; its unreaped PID cannot be reused during acquisition.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, owner.child.id(), 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        owner.pidfd = Some(unsafe { OwnedFd::from_raw_fd(fd as RawFd) });
        Ok(owner)
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = self.child.try_wait()?;
        if result.is_some() {
            self.reaped = true;
        }
        Ok(result)
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    pub fn terminate_and_reap(&mut self) -> io::Result<()> {
        if self.reaped {
            return Ok(());
        }
        let termination = match &self.pidfd {
            Some(fd) => {
                let rc = unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        fd.as_raw_fd(),
                        libc::SIGKILL,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    )
                };
                if rc == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            }
            None => self.child.kill(),
        };
        if let Err(err) = termination {
            log::warn!("Authorization child termination returned: {err}; retaining wait ownership");
        }
        loop {
            match self.child.wait() {
                Ok(_) => {
                    self.reaped = true;
                    return Ok(());
                }
                Err(err) if err.raw_os_error() == Some(libc::ECHILD) => {
                    if let Some(fd) = &self.pidfd {
                        let mut poll = libc::pollfd {
                            fd: fd.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        loop {
                            let rc = unsafe { libc::poll(&mut poll, 1, 50) };
                            if rc > 0 && poll.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                                break;
                            }
                            if rc < 0 {
                                let error = io::Error::last_os_error();
                                if error.kind() != io::ErrorKind::Interrupted {
                                    log::error!("Authorization child drain poll failed: {error}");
                                    std::thread::sleep(std::time::Duration::from_millis(50));
                                }
                            } else if poll.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                                log::error!("Authorization child drain descriptor failed; retaining owner");
                                std::thread::sleep(std::time::Duration::from_millis(50));
                            }
                        }
                    }
                    self.reaped = true;
                    return Err(err);
                }
                Err(err) => {
                    log::error!("Authorization child wait failed: {err}; retaining owner and retrying");
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        }
    }
}

impl Drop for OwnedAuthorizationChild {
    fn drop(&mut self) {
        if let Err(err) = self.terminate_and_reap() {
            log::error!("Authorization child drain lost exclusive wait ownership: {err}");
        }
    }
}

pub const DISPLAY_SERVER_WAYLAND: &str = "wayland";
pub const DISPLAY_SERVER_X11: &str = "x11";

pub struct Distro {
    pub name: String,
    pub version_id: String,
}

impl Distro {
    fn new() -> Self {
        let os_release = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let name = parse_os_release_field(&os_release, "NAME").unwrap_or_default();
        let version_id = parse_os_release_field(&os_release, "VERSION_ID").unwrap_or_default();
        Self { name, version_id }
    }
}

fn parse_os_release_field(contents: &str, key: &str) -> Option<String> {
    let mut value = None;
    for line in contents.lines() {
        if let Some(parsed) = parse_os_release_line(line, key) {
            value = Some(parsed);
        }
    }
    value
}

fn parse_os_release_line(line: &str, key: &str) -> Option<String> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (line_key, raw_value) = line.split_once('=')?;
    if line_key != key {
        return None;
    }
    Some(unquote_os_release_value(raw_value.trim()))
}

fn unquote_os_release_value(raw: &str) -> String {
    let Some(quote) = raw.chars().next() else {
        return String::new();
    };
    if !matches!(quote, '"' | '\'') || !raw.ends_with(quote) || raw.len() < 2 {
        return raw.to_string();
    }
    unescape_os_release_quoted_value(&raw[1..raw.len() - 1])
}

fn unescape_os_release_quoted_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next @ ('$' | '"' | '\'' | '\\' | '`')) => out.push(next),
                Some(next) => {
                    out.push(ch);
                    out.push(next);
                }
                None => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn trusted_fixed_executable_path(path: &Path) -> Option<PathBuf> {
    crate::platform::trusted_executable::resolve(path)
}

fn trusted_command_path(paths: &'static [&'static str]) -> Option<PathBuf> {
    paths
        .iter()
        .find_map(|path| trusted_fixed_executable_path(Path::new(path)))
}

fn linux_descriptor_upper_bound() -> io::Result<RawFd> {
    let raw = std::fs::read_to_string("/proc/sys/fs/nr_open")?;
    let value = raw.trim_end_matches('\n');
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Linux descriptor-table bound is not canonical decimal",
        ));
    }
    let descriptor_limit = value.parse::<RawFd>().map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Linux descriptor-table bound is invalid: {err}"),
        )
    })?;
    let last_fd = descriptor_limit.checked_sub(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Linux descriptor-table bound has no valid descriptor",
        )
    })?;
    if last_fd <= libc::STDERR_FILENO {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Linux descriptor-table bound does not cover non-stdio descriptors",
        ));
    }
    Ok(last_fd)
}

fn validated_nonstdio_descriptor_allowlist(
    descriptors: &[RawFd],
    last_fd: RawFd,
) -> io::Result<Vec<RawFd>> {
    let mut validated = Vec::with_capacity(descriptors.len());
    for &fd in descriptors {
        if fd <= libc::STDERR_FILENO || fd > last_fd {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("allowed child descriptor {fd} is outside the non-stdio descriptor range"),
            ));
        }
        if validated.contains(&fd) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("allowed child descriptor {fd} is duplicated"),
            ));
        }
        validated.push(fd);
    }
    Ok(validated)
}

fn set_descriptor_close_on_exec(fd: RawFd, enabled: bool) -> io::Result<()> {
    let descriptor_flags = unsafe { libc::syscall(libc::SYS_fcntl, fd, libc::F_GETFD) };
    if descriptor_flags == -1 {
        return Err(io::Error::last_os_error());
    }
    let close_on_exec = libc::c_long::from(libc::FD_CLOEXEC);
    let new_flags = if enabled {
        descriptor_flags | close_on_exec
    } else {
        descriptor_flags & !close_on_exec
    };
    if new_flags != descriptor_flags
        && unsafe { libc::syscall(libc::SYS_fcntl, fd, libc::F_SETFD, new_flags) } == -1
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn mark_nonstdio_descriptors_close_on_exec(last_fd: RawFd) -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_close_range,
            (libc::STDERR_FILENO + 1) as libc::c_uint,
            libc::c_uint::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    } == 0
    {
        return Ok(());
    }

    for fd in (libc::STDERR_FILENO + 1)..=last_fd {
        match set_descriptor_close_on_exec(fd, true) {
            Ok(()) => {}
            Err(err) if err.raw_os_error() == Some(libc::EBADF) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Constrain a Linux child image to stdio plus an explicit non-stdio descriptor allowlist.
///
/// All allocation and `/proc` parsing happens in the parent. The pre-exec hook uses only raw
/// descriptor syscalls, first marking every non-stdio descriptor close-on-exec and then clearing
/// that flag only for the descriptors named by the caller.
pub fn configure_command_descriptor_allowlist_on_exec(
    command: &mut Command,
    allowed_nonstdio_descriptors: &[RawFd],
) -> io::Result<()> {
    let last_fd = linux_descriptor_upper_bound()?;
    let allowed_nonstdio_descriptors =
        validated_nonstdio_descriptor_allowlist(allowed_nonstdio_descriptors, last_fd)?;
    unsafe {
        command.pre_exec(move || {
            mark_nonstdio_descriptors_close_on_exec(last_fd)?;
            for &fd in &allowed_nonstdio_descriptors {
                set_descriptor_close_on_exec(fd, false)?;
            }
            Ok(())
        });
    }
    Ok(())
}

/// Constrain a Linux child image to argv, environment, and stdio only.
pub fn configure_command_close_nonstdio_on_exec(command: &mut Command) -> io::Result<()> {
    configure_command_descriptor_allowlist_on_exec(command, &[])
}

fn proc_entry_pid(entry: &std::fs::DirEntry) -> Option<u32> {
    let file_name = entry.file_name();
    let pid_str = file_name.to_str()?;
    if !pid_str.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    pid_str.parse::<u32>().ok()
}

fn read_proc_cmdline_args(proc_path: &Path) -> Option<Vec<String>> {
    let cmdline = std::fs::read(proc_path.join("cmdline")).ok()?;
    let args = cmdline
        .split(|&b| b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect::<Vec<_>>();
    if args.is_empty() {
        None
    } else {
        Some(args)
    }
}

fn process_basename(args: &[String]) -> Option<&str> {
    args.first()
        .and_then(|arg0| Path::new(arg0).file_name())
        .and_then(|name| name.to_str())
}

fn process_basename_is_kded(args: &[String]) -> bool {
    let Some(name) = process_basename(args) else {
        return false;
    };
    let Some(suffix) = name.strip_prefix("kded") else {
        return false;
    };
    !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
}

pub fn is_kde_session() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        if proc_entry_pid(&entry).is_none() {
            continue;
        }
        let Some(args) = read_proc_cmdline_args(&entry.path()) else {
            continue;
        };
        if process_basename_is_kded(&args) {
            return true;
        }
    }
    false
}

#[inline]
pub fn is_desktop_wayland() -> bool {
    get_display_server() == DISPLAY_SERVER_WAYLAND
}

#[inline]
pub fn is_x11_or_headless() -> bool {
    !is_desktop_wayland()
}

pub fn get_display_server() -> String {
    // R-X12 (§8): the display server is COMPILE-PINNED to X11 — a constant, not a
    // runtime probe. This fork is X11-only (the Wayland/pipewire capture path is
    // compiled out and is_x11() is a pinned `true`), so "what display server is
    // this?" has exactly one answer on every shipped binary. The earlier R-X12
    // change removed the forced-display-server env override but left THIS function
    // still probing (loginctl, with a stray session-type fallback) — a half-measure
    // that did NOT deliver R-X12's stated promise, because the session-admission
    // gate (server::connection, "Unsupported display server type") and
    // ui_interface::get_error() consult THIS function, not is_x11(). A
    // seatless/container session whose environment leaked a non-x11 type could
    // therefore still refuse an incoming connection outright — the exact failure
    // R-X12 says the x11 pin eliminates ("determinism a property of the binary, so
    // no operator ever needs the env override"). Pinning the *answer* (mirroring the
    // is_x11() pin) closes it for every caller. Per-session queries that legitimately
    // concern OTHER seats keep their own runtime path, which is unaffected.
    DISPLAY_SERVER_X11.to_owned()
}

pub fn get_display_server_of_session(session: &str) -> String {
    let display_server = loginctl_session_properties(session, &[LoginctlProperty::Type])
        .ok()
        .and_then(|mut values| values.pop());
    normalize_session_display_server(display_server.as_deref())
}

fn parse_local_x_display_name(display: &str) -> Option<(u32, Option<u32>)> {
    let rest = display.strip_prefix(':')?;
    let mut components = rest.split('.');
    let display_number = components.next()?.parse::<u32>().ok()?;
    let screen_number = match (components.next(), components.next()) {
        (None, None) => None,
        (Some(screen), None) => Some(screen.parse::<u32>().ok()?),
        _ => return None,
    };
    if rest.is_empty()
        || rest.starts_with('.')
        || rest
            .bytes()
            .any(|byte| !byte.is_ascii_digit() && byte != b'.')
    {
        return None;
    }
    Some((display_number, screen_number))
}

pub fn normalize_local_x_display_name(display: &str) -> Option<String> {
    let (display_number, screen_number) = parse_local_x_display_name(display)?;
    Some(match screen_number {
        Some(screen_number) => format!(":{display_number}.{screen_number}"),
        None => format!(":{display_number}"),
    })
}

pub fn local_x_display_names_share_server(left: &str, right: &str) -> bool {
    matches!(
        (
            parse_local_x_display_name(left),
            parse_local_x_display_name(right)
        ),
        (Some((left, _)), Some((right, _))) if left == right
    )
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct X11SessionAuthority {
    pub display: Option<String>,
    pub scope: String,
}

fn exact_loginctl_session_scope(session: &str, scope: &str) -> Option<String> {
    if session.is_empty()
        || !session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return None;
    }
    let expected = format!("session-{session}.scope");
    (scope == expected).then_some(expected)
}

/// An error means that logind gave no answer, and `None` that the session has no usable display.
pub fn get_x11_session_authority(session: &str) -> io::Result<Option<X11SessionAuthority>> {
    let values = loginctl_session_properties(
        session,
        &[LoginctlProperty::Display, LoginctlProperty::Scope],
    )?;
    let [display, scope]: [String; 2] = values
        .try_into()
        .map_err(|_| invalid_loginctl_output("loginctl display property count differs"))?;
    Ok(x11_session_authority(session, display, scope))
}

fn x11_session_authority(
    session: &str,
    display: String,
    scope: String,
) -> Option<X11SessionAuthority> {
    let display = if display.is_empty() {
        None
    } else {
        Some(normalize_local_x_display_name(&display)?)
    };
    Some(X11SessionAuthority {
        display,
        scope: exact_loginctl_session_scope(session, &scope)?,
    })
}

#[inline]
fn session_values(indices: &[usize], session: Option<&LoginctlSession>) -> Vec<String> {
    indices
        .into_iter()
        .map(|idx| {
            let Some(session) = session else {
                return String::new();
            };
            match idx {
                0 => session.id.clone(),
                1 => session.uid.clone(),
                2 => session.username.clone(),
                3 => session.seat.clone(),
                4 => normalize_session_display_server(Some(&session.display_server)),
                5 => session.display_server.clone(),
                _ => String::new(),
            }
        })
        .collect::<Vec<String>>()
}

pub fn get_values_of_seat0(indices: &[usize]) -> Vec<String> {
    let mut lookup = LoginctlLookup::new(std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT, &|| false);
    match lookup.active_session_values(indices) {
        Ok(values) => values,
        Err(err) => {
            log::debug!("Active session lookup refused: {err}");
            session_values(indices, None)
        }
    }
}

/// The number of the virtual terminal of a session, or 0 on a seat without them.
pub fn terminal_of_session(sid: &str) -> io::Result<u32> {
    // The service asks this: see `controlled_session`.
    let deadline = std::time::Instant::now() + CONTROLLED_SESSION_TIMEOUT;
    let values = LoginctlLookup::new(deadline, &|| false).properties(sid, &[LoginctlProperty::Terminal])?;
    let number = values.first().and_then(|value| value.parse().ok());
    number.ok_or_else(|| invalid_loginctl_output("loginctl session terminal is not a number"))
}

pub fn is_active(sid: &str) -> bool {
    matches!(
        loginctl_session_properties(sid, &[LoginctlProperty::State]).as_deref(),
        Ok([state]) if state == "active"
    )
}

/// The session that is used on the screen.
pub struct SessionOnScreen {
    pub x11_authority: Option<X11SessionAuthority>,
}

/// `None` if this session is not used on the screen, or if logind does not say so. One answer has everything
/// that the service has to know of it in each round.
pub fn session_on_screen(sid: &str) -> Option<SessionOnScreen> {
    on_screen(sid, loginctl_session_properties(sid, &ON_SCREEN_PROPERTIES).ok()?)
}

const ON_SCREEN_PROPERTIES: [LoginctlProperty; 4] =
    [LoginctlProperty::State, LoginctlProperty::Seat, LoginctlProperty::Display, LoginctlProperty::Scope];

/// The owner of the session chooses the name of its display, and cannot put in a seat with it: loginctl prints
/// no name with a line break, and it prints every property that was asked for, also an empty one. A second
/// line for the seat is an error.
fn on_screen(sid: &str, values: Vec<String>) -> Option<SessionOnScreen> {
    let [state, seat, display, scope]: [String; 4] = values.try_into().ok()?;
    (state == "active" && seat == "seat0")
        .then(|| SessionOnScreen { x11_authority: x11_session_authority(sid, display, scope) })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoginctlProperty {
    ActiveSession,
    Display,
    Name,
    Scope,
    Seat,
    State,
    Terminal,
    Type,
    User,
}

impl LoginctlProperty {
    fn name(self) -> &'static str {
        match self {
            Self::ActiveSession => "ActiveSession",
            Self::Display => "Display",
            Self::Name => "Name",
            Self::Scope => "Scope",
            Self::Seat => "Seat",
            Self::State => "State",
            Self::Terminal => "VTNr",
            Self::Type => "Type",
            Self::User => "User",
        }
    }

    fn argument(self) -> &'static str {
        match self {
            Self::ActiveSession => "--property=ActiveSession",
            Self::Display => "--property=Display",
            Self::Name => "--property=Name",
            Self::Scope => "--property=Scope",
            Self::Seat => "--property=Seat",
            Self::State => "--property=State",
            Self::Terminal => "--property=VTNr",
            Self::Type => "--property=Type",
            Self::User => "--property=User",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct LoginctlSession {
    id: String,
    uid: String,
    username: String,
    seat: String,
    state: String,
    display_server: String,
}

const LOGINCTL_SELECTION_PROPERTIES: [LoginctlProperty; 5] = [
    LoginctlProperty::User,
    LoginctlProperty::Name,
    LoginctlProperty::Seat,
    LoginctlProperty::State,
    LoginctlProperty::Type,
];

impl LoginctlSession {
    fn is_desktop_on_screen(&self) -> bool {
        self.seat == "seat0" && self.state == "active" && is_type_of_desktop(&self.display_server)
    }

    fn from_properties(id: String, values: Vec<String>) -> io::Result<Self> {
        let [uid, username, seat, state, display_server]: [String; 5] = values
            .try_into()
            .map_err(|_| invalid_loginctl_output("loginctl selection property count differs"))?;
        let parsed_uid = uid
            .parse::<u32>()
            .map_err(|_| invalid_loginctl_output("loginctl session uid is not decimal"))?;
        if parsed_uid.to_string() != uid {
            return Err(invalid_loginctl_output(
                "loginctl session uid is not canonical decimal",
            ));
        }
        if username.is_empty() {
            return Err(invalid_loginctl_output("loginctl session username is empty"));
        }
        if !matches!(state.as_str(), "opening" | "active" | "online" | "closing") {
            return Err(invalid_loginctl_output("loginctl session state is unknown"));
        }
        if !matches!(
            display_server.as_str(),
            "x11" | "wayland" | "mir" | "web" | "tty" | "unspecified"
        ) {
            return Err(invalid_loginctl_output("loginctl session type is unknown"));
        }
        Ok(Self {
            id,
            uid,
            username,
            seat,
            state,
            display_server,
        })
    }
}

enum LoginctlQuery<'a> {
    ListSessions,
    SessionOnScreen,
    SessionProperties {
        session: &'a str,
        properties: &'a [LoginctlProperty],
    },
}

impl LoginctlQuery<'_> {
    fn arguments(&self) -> Vec<&str> {
        match self {
            Self::ListSessions => vec!["--no-pager", "--no-legend", "list-sessions"],
            Self::SessionOnScreen => vec![
                "--no-pager",
                LoginctlProperty::ActiveSession.argument(),
                "show-seat",
                "--",
                "seat0",
            ],
            Self::SessionProperties {
                session,
                properties,
            } => {
                let mut arguments = Vec::with_capacity(properties.len() + 4);
                arguments.push("--no-pager");
                arguments.extend(properties.iter().map(|property| property.argument()));
                arguments.push("show-session");
                arguments.push("--");
                arguments.push(session);
                arguments
            }
        }
    }
}

fn normalize_session_display_server(display_server: Option<&str>) -> String {
    let display_server = display_server.map(str::to_ascii_lowercase);
    match display_server.as_deref() {
        Some(display_server)
            if !display_server.is_empty()
                && display_server != "tty"
                && display_server != "unspecified" =>
        {
            display_server.to_owned()
        }
        _ => DISPLAY_SERVER_X11.to_owned(),
    }
}

fn invalid_loginctl_output(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn parse_loginctl_session_ids(stdout: &[u8]) -> io::Result<Vec<String>> {
    let stdout = std::str::from_utf8(stdout)
        .map_err(|_| invalid_loginctl_output("loginctl session list is not UTF-8"))?;
    let mut sessions = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in stdout.lines() {
        if line.is_empty() {
            return Err(invalid_loginctl_output(
                "loginctl session list contains an empty row",
            ));
        }
        // Only the generated ID is enumerated here. Empty table cells and username
        // whitespace cannot encode UID/seat authority; named properties supply it.
        let Some(id) = line.split_ascii_whitespace().next() else {
            return Err(invalid_loginctl_output(
                "loginctl session row has no identifier",
            ));
        };
        let number = id.strip_prefix('c').unwrap_or(id);
        let parsed = number
            .parse::<u64>()
            .map_err(|_| invalid_loginctl_output("loginctl session identifier is invalid"))?;
        if parsed.to_string() != number || !seen.insert(id) {
            return Err(invalid_loginctl_output(
                "loginctl session identifier is noncanonical or duplicated",
            ));
        }
        sessions.push(id.to_owned());
    }
    Ok(sessions)
}

fn parse_loginctl_session_properties(
    stdout: &[u8],
    properties: &[LoginctlProperty],
) -> io::Result<Vec<String>> {
    if properties.is_empty() {
        return Err(invalid_loginctl_output(
            "loginctl property query has no properties",
        ));
    }
    let stdout = std::str::from_utf8(stdout)
        .map_err(|_| invalid_loginctl_output("loginctl property output is not UTF-8"))?;
    let mut values = vec![None; properties.len()];
    for line in stdout.lines() {
        let Some((name, value)) = line.split_once('=') else {
            return Err(invalid_loginctl_output(
                "loginctl property row has no separator",
            ));
        };
        if value.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(invalid_loginctl_output(
                "loginctl property value contains control bytes",
            ));
        }
        let Some(index) = properties
            .iter()
            .position(|property| property.name() == name)
        else {
            return Err(invalid_loginctl_output(
                "loginctl returned an unrequested property",
            ));
        };
        if values[index].replace(value.to_owned()).is_some() {
            return Err(invalid_loginctl_output(
                "loginctl returned a duplicate property",
            ));
        }
    }
    let mut parsed = Vec::with_capacity(values.len());
    for value in values {
        let Some(value) = value else {
            return Err(invalid_loginctl_output(
                "loginctl omitted a requested property",
            ));
        };
        parsed.push(value);
    }
    Ok(parsed)
}

fn loginctl_session_properties(
    session: &str,
    properties: &[LoginctlProperty],
) -> io::Result<Vec<String>> {
    if session.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "loginctl session identifier is empty",
        ));
    }
    let output = run_loginctl(LoginctlQuery::SessionProperties {
        session,
        properties,
    })?;
    parse_loginctl_session_properties(&output.stdout, properties)
}

fn configure_loginctl_environment(command: &mut Command) {
    command.env_clear();
}

fn run_loginctl(query: LoginctlQuery<'_>) -> std::io::Result<std::process::Output> {
    let mut lookup = LoginctlLookup::new(
        std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT,
        &|| false,
    );
    lookup.query(query)
}

fn capture_loginctl_output(
    command: &mut Command,
    lookup: &mut LoginctlLookup<'_>,
) -> io::Result<std::process::Output> {
    lookup.check_pending()?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut owner = OwnedAuthorizationChild::spawn(command)?;
    let mut stdout = owner.child.stdout.take().ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "loginctl stdout pipe is missing")
    })?;
    let flags = unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut eof = false;
    let mut status = None;
    loop {
        lookup.check_pending()?;
        if !eof {
            match stdout.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(count) => {
                    let Some(remaining) = lookup.remaining_stdout_bytes.checked_sub(count) else {
                        lookup.stdout_budget_exceeded = true;
                        return Err(invalid_loginctl_output(
                            "loginctl lookup stdout budget exceeded",
                        ));
                    };
                    lookup.remaining_stdout_bytes = remaining;
                    bytes.extend_from_slice(&buffer[..count]);
                    continue;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        if status.is_none() {
            status = owner.try_wait()?;
        }
        if eof {
            if let Some(status) = status {
                lookup.check_pending()?;
                return Ok(std::process::Output {
                    status,
                    stdout: bytes,
                    stderr: Vec::new(),
                });
            }
        }
        let output = (!eof).then(|| stdout.as_raw_fd());
        let child = owner.pidfd.as_ref().filter(|_| status.is_none()).map(|pidfd| pidfd.as_raw_fd());
        wait_for_child(output, child, lookup.deadline);
    }
}

/// Until there is output, until the child has ended, or until it is time to look for a cancellation or at the
/// deadline. What has come already is left out, or this would return at once for ever.
fn wait_for_child(output: Option<RawFd>, child: Option<RawFd>, deadline: std::time::Instant) {
    const LOOK: std::time::Duration = std::time::Duration::from_millis(50);
    // The kernel skips negative numbers.
    let mut waited = [output, child]
        .map(|fd| libc::pollfd { fd: fd.unwrap_or(-1), events: libc::POLLIN, revents: 0 });
    let left = deadline.saturating_duration_since(std::time::Instant::now()).min(LOOK);
    let failed = unsafe { libc::poll(waited.as_mut_ptr(), 2, left.as_millis() as libc::c_int + 1) } < 0;
    if failed && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Get the current user's home directory via getpwuid (trusted source).
///
/// This function uses the system's password database (via `getpwuid`) to retrieve
/// the home directory, avoiding the security risk of relying on the `HOME`
/// environment variable which can be manipulated by untrusted input.
///
/// # Returns
/// - `Some(PathBuf)` if the password database names a home directory. It may not exist: such a user
///   can be controlled as well, only his settings are not kept.
/// - `None` if the user lookup failed
///
/// # Security
/// This function is designed to be safe against confused-deputy attacks where
/// an attacker might manipulate environment variables to influence privileged
/// operations.
fn get_home_dir_for_uid_trusted(uid: libc::uid_t) -> Option<PathBuf> {
    match get_user_by_uid(uid) {
        Some(user) => Some(user.home_dir().to_owned()),
        None => {
            log::warn!("Failed to get user info for uid {}", uid);
            None
        }
    }
}

pub fn get_home_dir_trusted() -> Option<PathBuf> {
    get_home_dir_for_uid_trusted(get_current_uid())
}

/// Get the effective user's home directory from the password database.
///
/// Service-owned roles use effective authority, so their configuration namespace
/// must follow `geteuid` rather than the invoking process's real uid.
pub fn get_effective_home_dir_trusted() -> Option<PathBuf> {
    get_home_dir_for_uid_trusted(get_effective_uid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a real logind: runs in the VM with --native-tests logind"]
    fn r_s11at_loginctl_native_session_selection() {
        assert_eq!(get_current_uid(), 1000);
        assert_eq!(get_effective_uid(), 1000);
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        assert!(status.lines().any(|line| line == "CapEff:\t0000000000000000"));
        assert!(status.lines().any(|line| line == "NoNewPrivs:\t1"));
        let expected = std::env::var("RUSTDESK_NATIVE_LOGINCTL_EXPECTED_UID").unwrap();
        assert!(matches!(expected.as_str(), "" | "4001" | "4002"));
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT,
            &|| false,
        );
        assert_eq!(
            lookup.active_session_values(&[1]).unwrap(),
            vec![expected]
        );
    }

    const LOGINCTL_FIXTURE_ROLE: &str = "RUSTDESK_TEST_LOGINCTL_FIXTURE_ROLE";
    const LOGINCTL_FIXTURE_PID: &str = "RUSTDESK_TEST_LOGINCTL_FIXTURE_PID";

    struct LoginctlFixtureDirectory(PathBuf);

    impl LoginctlFixtureDirectory {
        fn new() -> Self {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::env::temp_dir().join(format!(
                "rustdesk-loginctl-fixture-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for LoginctlFixtureDirectory {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_dir_all(&self.0) {
                eprintln!("Failed to retire owned loginctl fixture directory: {err}");
            }
        }
    }

    #[test]
    fn loginctl_output_fixture_child() {
        use std::io::Write;
        let Ok(role) = std::env::var(LOGINCTL_FIXTURE_ROLE) else {
            return;
        };
        let pid_file = std::env::var(LOGINCTL_FIXTURE_PID).unwrap();
        let ready_file = format!("{pid_file}.ready");
        std::fs::write(&ready_file, std::process::id().to_string()).unwrap();
        std::fs::rename(ready_file, pid_file).unwrap();
        match role.as_str() {
            "silent" => std::thread::sleep(std::time::Duration::from_secs(10)),
            "oversized" => {
                std::io::stdout()
                    .write_all(&vec![b'X'; 2 * LOGINCTL_STDOUT_MAX_BYTES])
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_secs(10));
            }
            "moderate" => std::io::stdout().write_all(&vec![b'X'; 600 * 1024]).unwrap(),
            "released-success" => {
                let mut release = [0_u8; 1];
                std::io::stdin().read_exact(&mut release).unwrap();
                assert_eq!(release, [b'G']);
            }
            "success" => std::io::stdout()
                .write_all(b"loginctl fixture payload\n")
                .unwrap(),
            _ => panic!("unknown loginctl fixture role"),
        }
    }

    fn loginctl_fixture_command(role: &str, pid_file: &Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        configure_loginctl_environment(&mut command);
        command
            .env(LOGINCTL_FIXTURE_ROLE, role)
            .env(LOGINCTL_FIXTURE_PID, pid_file)
            .args([
                "--exact",
                "platform::linux::tests::loginctl_output_fixture_child",
                "--nocapture",
                "--test-threads=1",
            ]);
        configure_command_close_nonstdio_on_exec(&mut command).unwrap();
        command
    }

    fn assert_loginctl_fixture_reaped(pid_file: &Path) {
        let pid = std::fs::read_to_string(pid_file)
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!(
            !Path::new("/proc").join(pid.to_string()).exists(),
            "owned fixture child remains"
        );
    }

    #[test]
    fn r_s11at_loginctl_output_deadline_reaps_silent_child() {
        let temp = LoginctlFixtureDirectory::new();
        let pid_file = temp.path().join("child.pid");
        let mut command = loginctl_fixture_command("silent", &pid_file);
        let started = std::time::Instant::now();
        let mut lookup = LoginctlLookup::new(started + LOGINCTL_LOOKUP_TIMEOUT, &|| false);
        let result = capture_loginctl_output(&mut command, &mut lookup);
        assert_loginctl_fixture_reaped(&pid_file);
        match result {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::TimedOut),
            Ok(output) => panic!(
                "silent child ignored deadline: elapsed_ms={} stdout_bytes={}",
                started.elapsed().as_millis(),
                output.stdout.len()
            ),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn r_s11at_loginctl_output_limit_reaps_writing_child() {
        let temp = LoginctlFixtureDirectory::new();
        let pid_file = temp.path().join("child.pid");
        let mut command = loginctl_fixture_command("oversized", &pid_file);
        let started = std::time::Instant::now();
        let mut lookup = LoginctlLookup::new(started + LOGINCTL_LOOKUP_TIMEOUT, &|| false);
        let result = capture_loginctl_output(&mut command, &mut lookup);
        assert_loginctl_fixture_reaped(&pid_file);
        match result {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::InvalidData),
            Ok(output) => panic!(
                "writing child exceeded output limit: elapsed_ms={} stdout_bytes={}",
                started.elapsed().as_millis(),
                output.stdout.len()
            ),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn r_s11at_loginctl_output_cancellation_reaps_active_child() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let temp = LoginctlFixtureDirectory::new();
        let pid_file = temp.path().join("child.pid");
        let mut command = loginctl_fixture_command("silent", &pid_file);
        let cancelled = Arc::new(AtomicBool::new(false));
        let controller_cancelled = cancelled.clone();
        let controller_pid_file = pid_file.clone();
        let controller = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !controller_pid_file.exists() {
                assert!(std::time::Instant::now() < deadline, "fixture did not start");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            controller_cancelled.store(true, Ordering::Release);
        });
        let is_cancelled = || cancelled.load(Ordering::Acquire);
        let started = std::time::Instant::now();
        let mut lookup = LoginctlLookup::new(started + LOGINCTL_LOOKUP_TIMEOUT, &is_cancelled);
        let result = capture_loginctl_output(&mut command, &mut lookup);
        controller.join().unwrap();
        assert_loginctl_fixture_reaped(&pid_file);
        assert!(cancelled.load(Ordering::Acquire));
        match result {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::Interrupted),
            Ok(output) => panic!(
                "active child ignored cancellation: elapsed_ms={} stdout_bytes={}",
                started.elapsed().as_millis(),
                output.stdout.len()
            ),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn r_s11at_loginctl_output_success_preserves_payload_and_reaps_child() {
        let temp = LoginctlFixtureDirectory::new();
        let pid_file = temp.path().join("child.pid");
        let mut command = loginctl_fixture_command("success", &pid_file);
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT,
            &|| false,
        );
        let output = capture_loginctl_output(&mut command, &mut lookup).unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8(output.stdout)
            .unwrap()
            .contains("loginctl fixture payload\n"));
        assert_loginctl_fixture_reaped(&pid_file);
    }

    #[test]
    fn r_s11at_loginctl_output_budget_is_shared_by_successive_children() {
        let temp = LoginctlFixtureDirectory::new();
        let first_pid = temp.path().join("first.pid");
        let second_pid = temp.path().join("second.pid");
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT,
            &|| false,
        );
        let first = capture_loginctl_output(
            &mut loginctl_fixture_command("moderate", &first_pid), &mut lookup,
        ).unwrap();
        assert!(first.status.success());
        assert!(first.stdout.len() >= 600 * 1024);
        let second = capture_loginctl_output(
            &mut loginctl_fixture_command("moderate", &second_pid), &mut lookup,
        );
        assert_loginctl_fixture_reaped(&first_pid);
        assert_loginctl_fixture_reaped(&second_pid);
        match second {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::InvalidData),
            Ok(output) => panic!("successive children exceeded the shared output budget: {}", first.stdout.len() + output.stdout.len()),
        }
    }

    #[test]
    fn r_s11at_loginctl_output_expired_lookup_refuses_the_next_spawn() {
        let temp = LoginctlFixtureDirectory::new();
        let first_pid = temp.path().join("first.pid");
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT,
            &|| false,
        );
        let first = capture_loginctl_output(
            &mut loginctl_fixture_command("success", &first_pid), &mut lookup,
        ).unwrap();
        assert!(first.status.success());
        assert_loginctl_fixture_reaped(&first_pid);
        std::thread::sleep(LOGINCTL_LOOKUP_TIMEOUT);
        let mut absent_program = Command::new(temp.path().join("not-an-executable"));
        let second = capture_loginctl_output(&mut absent_program, &mut lookup);
        match second {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::TimedOut),
            Ok(_) => panic!("expired lookup accepted another command"),
        }
    }

    #[test]
    fn r_s11at_loginctl_output_overflow_refuses_later_children() {
        let directory = LoginctlFixtureDirectory::new();
        let pid_file = directory.path().join("child.pid");
        let cancelled = || false;
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            &cancelled,
        );
        let result = capture_loginctl_output(
            &mut loginctl_fixture_command("oversized", &pid_file),
            &mut lookup,
        );
        assert_loginctl_fixture_reaped(&pid_file);
        assert_eq!(result.as_ref().err().map(io::Error::kind), Some(io::ErrorKind::InvalidData));
        let mut missing = Command::new(directory.path().join("missing-executable"));
        assert_eq!(
            capture_loginctl_output(&mut missing, &mut lookup).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
        );
    }

    #[test]
    fn r_s11at_loginctl_output_owner_reaps_and_closes_pidfd_on_unwind() {
        use std::sync::atomic::{AtomicI32, Ordering};
        let temp = LoginctlFixtureDirectory::new();
        let pid_file = temp.path().join("child.pid");
        let descriptor = AtomicI32::new(-1);
        let started = std::time::Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut command = loginctl_fixture_command("silent", &pid_file);
            command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let owner = OwnedAuthorizationChild::spawn(&mut command).unwrap();
            descriptor.store(owner.pidfd.as_ref().unwrap().as_raw_fd(), Ordering::Release);
            while !pid_file.exists() {
                assert!(started.elapsed() < std::time::Duration::from_secs(1));
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("unwind the exact authorization child owner");
        }));
        assert!(result.is_err());
        assert_loginctl_fixture_reaped(&pid_file);
        assert_eq!(unsafe { libc::fcntl(descriptor.load(Ordering::Acquire), libc::F_GETFD) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn r_s11at_loginctl_output_requires_waitable_children() {
        const ROLE: &str = "RUSTDESK_TEST_LOGINCTL_WAIT_DISPOSITION";
        const TEST: &str = "platform::linux::tests::r_s11at_loginctl_output_requires_waitable_children";
        let Ok(role) = std::env::var(ROLE) else {
            for role in ["ignored", "no-child-wait"] {
                let output = Command::new(std::env::current_exe().unwrap())
                    .env_clear()
                    .env(ROLE, role)
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .output()
                    .unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 8192);
                let stdout = String::from_utf8(output.stdout).unwrap();
                assert!(output.status.success(), "{role}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr));
                assert!(stdout.contains("test result: ok. 1 passed; 0 failed; 0 ignored;"));
                let receipt = format!("LOGINCTL_WAIT_AUTHORITY=pass disposition={role} refusal=before-spawn restored=success children=reaped descriptors=unchanged");
                assert!(stdout.contains(&receipt));
                println!("{receipt}");
            }
            return;
        };
        assert!(matches!(role.as_str(), "ignored" | "no-child-wait"));
        let temp = LoginctlFixtureDirectory::new();
        let descriptors = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before = descriptors();
        let run_healthy = |name: &str| {
            let pid_file = temp.path().join(name);
            let mut lookup = LoginctlLookup::new(
                std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT, &|| false,
            );
            let output = capture_loginctl_output(
                &mut loginctl_fixture_command("success", &pid_file), &mut lookup,
            ).unwrap();
            assert!(output.status.success());
            assert!(output.stdout.windows(b"loginctl fixture payload\n".len())
                .any(|bytes| bytes == b"loginctl fixture payload\n"));
            assert_loginctl_fixture_reaped(&pid_file);
        };
        run_healthy("before.pid");
        let pid_file = temp.path().join("refused.pid");
        let mut command = loginctl_fixture_command("success", &pid_file);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());

        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = if role == "ignored" { libc::SIG_IGN } else { libc::SIG_DFL };
        action.sa_flags = if role == "no-child-wait" { libc::SA_NOCLDWAIT } else { 0 };
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::sigemptyset(&mut action.sa_mask) }, 0);
        assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, &action, &mut previous) }, 0);
        let mut observed: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut observed) }, 0);
        assert_eq!(observed.sa_sigaction, action.sa_sigaction);
        assert_eq!(observed.sa_flags & libc::SA_NOCLDWAIT, action.sa_flags);
        let result = OwnedAuthorizationChild::spawn(&mut command);
        assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, &previous, std::ptr::null_mut()) }, 0);
        match result {
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::Other);
                assert_eq!(error.to_string(), "authorization child cannot retain wait ownership");
            }
            Ok(mut child) => {
                child.terminate_and_reap().unwrap();
                panic!("unwaitable child was admitted");
            }
        }
        assert!(!pid_file.exists());
        assert!(!temp.path().join("refused.pid.ready").exists());
        run_healthy("after.pid");
        assert_eq!(descriptors(), before);
        println!("LOGINCTL_WAIT_AUTHORITY=pass disposition={role} refusal=before-spawn restored=success children=reaped descriptors=unchanged");
    }

    #[test]
    fn r_s11at_loginctl_output_lost_wait_status_refuses_and_retires() {
        use std::io::Write;
        const ROLE: &str = "RUSTDESK_TEST_LOGINCTL_LOST_WAIT";
        const TEST: &str = "platform::linux::tests::r_s11at_loginctl_output_lost_wait_status_refuses_and_retires";
        let Ok(role) = std::env::var(ROLE) else {
            for role in ["ignored", "no-child-wait", "other-waiter"] {
                let output = Command::new(std::env::current_exe().unwrap())
                    .env_clear()
                    .env(ROLE, role)
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .output()
                    .unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 8192);
                let stdout = String::from_utf8(output.stdout).unwrap();
                assert!(output.status.success(), "{role}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr));
                assert!(stdout.contains("test result: ok. 1 passed; 0 failed; 0 ignored;"));
                let receipt = format!("LOGINCTL_LOST_WAIT=pass cause={role} admitted=live status=refused owner=retired recovery=success descriptors=unchanged");
                assert!(stdout.contains(&receipt));
                println!("{receipt}");
            }
            return;
        };
        assert!(matches!(role.as_str(), "ignored" | "no-child-wait" | "other-waiter"));
        let temp = LoginctlFixtureDirectory::new();
        let descriptors = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before = descriptors();
        let pid_file = temp.path().join("child.pid");
        let mut command = loginctl_fixture_command("released-success", &pid_file);
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut owner = OwnedAuthorizationChild::spawn(&mut command).unwrap();
        let pid = owner.child.id() as libc::pid_t;
        let descriptor = owner.pidfd.as_ref().unwrap().as_raw_fd();
        let mut release = owner.child.stdin.take().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !pid_file.exists() {
            assert!(std::time::Instant::now() < deadline, "fixture did not start");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(std::fs::read_to_string(&pid_file).unwrap(), pid.to_string());
        assert!(owner.try_wait().unwrap().is_none());

        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut previous) }, 0);
        if role != "other-waiter" {
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = if role == "ignored" { libc::SIG_IGN } else { libc::SIG_DFL };
            action.sa_flags = if role == "no-child-wait" { libc::SA_NOCLDWAIT } else { 0 };
            assert_eq!(unsafe { libc::sigemptyset(&mut action.sa_mask) }, 0);
            assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) }, 0);
            let mut observed: libc::sigaction = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut observed) }, 0);
            assert_eq!(observed.sa_sigaction, action.sa_sigaction);
            assert_eq!(observed.sa_flags & libc::SA_NOCLDWAIT, action.sa_flags);
        }
        release.write_all(b"G").unwrap();
        drop(release);
        if role == "other-waiter" {
            let mut status = 0;
            loop {
                let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                if result == pid {
                    break;
                }
                assert_eq!(result, 0, "foreign wait failed: {}", io::Error::last_os_error());
                assert!(std::time::Instant::now() < deadline, "fixture did not exit");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 0);
        }
        let mut poll = libc::pollfd { fd: descriptor, events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 3000) }, 1);
        assert_ne!(poll.revents & (libc::POLLIN | libc::POLLHUP), 0);
        assert_eq!(poll.revents & (libc::POLLERR | libc::POLLNVAL), 0);
        assert_eq!(owner.try_wait().unwrap_err().raw_os_error(), Some(libc::ECHILD));
        assert!(!owner.reaped);
        assert_eq!(owner.terminate_and_reap().unwrap_err().raw_os_error(), Some(libc::ECHILD));
        assert!(owner.reaped);
        owner.terminate_and_reap().unwrap();
        drop(owner);
        assert_eq!(unsafe { libc::fcntl(descriptor, libc::F_GETFD) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
        assert_loginctl_fixture_reaped(&pid_file);
        assert_eq!(unsafe { libc::sigaction(libc::SIGCHLD, &previous, std::ptr::null_mut()) }, 0);

        let healthy_pid = temp.path().join("healthy.pid");
        let mut lookup = LoginctlLookup::new(
            std::time::Instant::now() + LOGINCTL_LOOKUP_TIMEOUT, &|| false,
        );
        let output = capture_loginctl_output(
            &mut loginctl_fixture_command("success", &healthy_pid), &mut lookup,
        ).unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8(output.stdout).unwrap().contains("loginctl fixture payload\n"));
        assert_loginctl_fixture_reaped(&healthy_pid);
        assert_eq!(descriptors(), before);
        println!("LOGINCTL_LOST_WAIT=pass cause={role} admitted=live status=refused owner=retired recovery=success descriptors=unchanged");
    }

    #[test]
    fn r_s11e40_loginctl_queries_are_typed_and_noninteractive() {
        assert_eq!(
            LoginctlQuery::ListSessions.arguments(),
            ["--no-pager", "--no-legend", "list-sessions"]
        );
        assert_eq!(
            LoginctlQuery::SessionProperties {
                session: "c7",
                properties: &[LoginctlProperty::Display, LoginctlProperty::Scope],
            }
            .arguments(),
            [
                "--no-pager",
                "--property=Display",
                "--property=Scope",
                "show-session",
                "--",
                "c7",
            ]
        );
        assert_eq!(
            LoginctlQuery::SessionProperties {
                session: "c7",
                properties: &[LoginctlProperty::State, LoginctlProperty::Seat],
            }
            .arguments(),
            [
                "--no-pager",
                "--property=State",
                "--property=Seat",
                "show-session",
                "--",
                "c7",
            ]
        );
        assert_eq!(
            LoginctlQuery::SessionProperties {
                session: "c7",
                properties: &LOGINCTL_SELECTION_PROPERTIES,
            }
            .arguments(),
            [
                "--no-pager",
                "--property=User",
                "--property=Name",
                "--property=Seat",
                "--property=State",
                "--property=Type",
                "show-session",
                "--",
                "c7",
            ]
        );
    }

    #[test]
    fn r_s11e40_loginctl_session_list_supplies_only_generated_ids() {
        assert_eq!(
            parse_loginctl_session_ids(b"1 1000 owner seat0 tty2\nc4 1001 other   \n").unwrap(),
            ["1", "c4"]
        );
        assert_eq!(
            parse_loginctl_session_ids(b"c8 01000 name with spaces seat0\n").unwrap(),
            ["c8"]
        );
        for invalid in [
            b"SESSION UID USER SEAT TTY\n".as_slice(),
            b"c01 1000 owner\n",
            b"1 1000 owner\n1 1000 owner\n",
            b"\n",
            b"c 1000 owner\n",
        ] {
            assert!(parse_loginctl_session_ids(invalid).is_err());
        }
    }

    #[test]
    fn r_s11e40_loginctl_selection_uses_named_properties_and_preserves_empty_seat() {
        let values = parse_loginctl_session_properties(
            b"State=active\nType=x11\nSeat=\nName=seat0 owner\nUser=1000\n",
            &LOGINCTL_SELECTION_PROPERTIES,
        )
        .unwrap();
        let session = LoginctlSession::from_properties("c1".to_owned(), values).unwrap();
        assert_eq!(session.uid, "1000");
        assert_eq!(session.username, "seat0 owner");
        assert!(session.seat.is_empty());
        for (index, invalid) in [
            (0, "01000"),
            (0, "4294967296"),
            (1, ""),
            (3, "stale"),
            (4, "future"),
        ] {
            let mut values: Vec<String> = ["1000", "owner", "", "active", "x11"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect();
            values[index] = invalid.to_owned();
            assert!(LoginctlSession::from_properties("c1".to_owned(), values).is_err());
        }
    }

    #[test]
    fn another_login_does_not_take_the_place_of_the_controlled_desktop() {
        let session = |id: &str, seat: &str, state: &str, kind: &str| {
            let values = ["1000", "alice", seat, state, kind].map(str::to_owned);
            LoginctlSession::from_properties(id.to_owned(), values.to_vec()).unwrap()
        };
        let chosen = |sessions: &[LoginctlSession], current| {
            controlled_session_of(sessions, current).map(|found| found.id.clone())
        };
        let mut sessions = vec![
            session("1", "", "active", "tty"),
            session("10", "", "active", "x11"),
            session("9", "", "active", "x11"),
            session("8", "", "closing", "x11"),
        ];
        // Only the type tells a login on a text console from a desktop.
        assert_eq!(session_values(&[4, 5], Some(&sessions[0])), ["x11", "tty"]);
        assert_eq!(chosen(&sessions, "9").as_deref(), Some("9"));
        for current in ["", "1", "8", "77"] {
            assert_eq!(chosen(&sessions, current).as_deref(), Some("10"));
        }
        // The desktop of the screen stays behind a text console, also for a service that has just
        // started, and gives way when it ends.
        let mut screen = vec![session("2", "seat0", "online", "x11")];
        assert_eq!(chosen(&screen, "").as_deref(), Some("2"));
        screen.push(session("9", "", "active", "x11"));
        assert_eq!(chosen(&screen, "9").as_deref(), Some("9"));
        assert_eq!(chosen(&screen, "2").as_deref(), Some("2"));
        screen.push(session("c1", "seat0", "active", "wayland"));
        assert_eq!(chosen(&screen, "2").as_deref(), Some("c1"));
        screen[0].state = "closing".to_owned();
        assert_eq!(chosen(&screen[..2], "2").as_deref(), Some("9"));
        // Whoever logs in on the text console does not take the place of a desktop, with a screen or
        // without. Where there is no desktop, the console is controlled.
        let console = session("11", "seat0", "active", "tty");
        sessions.push(console.clone());
        assert_eq!(chosen(&sessions, "9").as_deref(), Some("9"));
        assert_eq!(chosen(&sessions, "").as_deref(), Some("10"));
        let behind = [session("2", "seat0", "online", "x11"), console.clone()];
        for current in ["", "2"] {
            assert_eq!(chosen(&behind, current).as_deref(), Some("2"));
        }
        assert_eq!(chosen(&[sessions[0].clone(), console], "").as_deref(), Some("11"));
        // `startx` makes a desktop in a session of the text console. It stays as well.
        assert_eq!(chosen(&sessions, "11").as_deref(), Some("11"));
        // The desktop on the screen comes before everything else.
        sessions.push(session("12", "seat0", "active", "x11"));
        for current in ["", "9", "11"] {
            assert_eq!(chosen(&sessions, current).as_deref(), Some("12"));
        }
        assert!(chosen(&sessions[..1], "").is_none());
    }

    /// What logind says: the session on the screen, and of each session its state, its seat, its type now
    /// and what is written down about it. One whose state is "ended" does so between the two looks at it.
    fn choose(
        on_screen: &str,
        sessions: &[(&str, &str, &str, &str, Option<&str>)],
        current: &str,
    ) -> io::Result<Option<String>> {
        let of = |id: &str| sessions.iter().find(|session| session.0 == id).unwrap();
        let mut ask = |query: LoginctlQuery| match query {
            LoginctlQuery::SessionOnScreen if on_screen == "no seat" => {
                Err(io::Error::new(io::ErrorKind::Other, "no such seat"))
            }
            LoginctlQuery::SessionOnScreen => Ok(format!("ActiveSession={on_screen}\n").into_bytes()),
            LoginctlQuery::ListSessions => {
                Ok(sessions.iter().map(|session| format!("{} 1000 owner\n", session.0)).collect::<String>().into_bytes())
            }
            LoginctlQuery::SessionProperties { session, .. } => {
                let (id, state, seat, kind, record) = of(session);
                assert!(record.map_or(true, |record| !SessionRecord::parse(record).is_only_text_from_elsewhere()));
                if ["ended", "no answer"].contains(state) {
                    return Err(io::Error::new(io::ErrorKind::Other, "loginctl query failed"));
                }
                Ok(format!("User=1000\nName=owner-{id}\nSeat={seat}\nState={state}\nType={kind}\n").into_bytes())
            }
        };
        let looked_at = std::cell::RefCell::new(std::collections::HashSet::new());
        let record = |id: &str| {
            let is_first = looked_at.borrow_mut().insert(id.to_owned());
            let is_there = is_first || of(id).1 != "ended";
            Ok(of(id).4.filter(|_| is_there).map(SessionRecord::parse))
        };
        Ok(find_controlled_session(&mut ask, &record, current)?.map(|session| session.id))
    }

    const SSH: Option<&str> = Some("UID=1001\nTYPE=x11\nORIGINAL_TYPE=tty\nCLASS=user\n");
    const XRDP: Option<&str> = Some("UID=1000\nTYPE=x11\nORIGINAL_TYPE=x11\nCLASS=user\nDISPLAY=:10\n");

    #[test]
    fn the_wait_for_an_answer_rests_and_ends_with_it() {
        let sleeps = || -> u64 {
            let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
            let count = status.lines().find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"));
            count.unwrap().trim().parse().unwrap()
        };
        // It says something late, and ends still later. Or something goes on after it that keeps the output open.
        for script in ["sleep 0.5; echo answer; exec >&-; sleep 0.5", "echo answer; sleep 1 &"] {
            let began = std::time::Instant::now();
            let mut lookup = LoginctlLookup::new(began + std::time::Duration::from_secs(20), &|| false);
            let before = sleeps();
            let mut command = Command::new("/bin/sh");
            let output = capture_loginctl_output(command.args(["-c", script]), &mut lookup).unwrap();
            assert_eq!(output.stdout, b"answer\n");
            assert!(output.status.success());
            let (sleeps, took) = (sleeps() - before, began.elapsed().as_millis() as u64);
            assert!(sleeps < 15 + took / 25, "{} times in {} ms: {}", sleeps, took, script);
            assert!(took < 1500, "{} ms: {}", took, script);
        }
    }

    #[test]
    fn one_answer_tells_whether_a_session_is_on_the_screen_and_where_its_x_server_is() {
        // As loginctl prints it, in its own order.
        let look = |seat: &str, display: &str, scope: &str, state: &str| {
            let answer = format!("Seat={seat}\nDisplay={display}\nScope={scope}\nState={state}\n");
            on_screen("2", parse_loginctl_session_properties(answer.as_bytes(), &ON_SCREEN_PROPERTIES).ok()?)
        };
        let own = "session-2.scope";
        for (name, display) in [(":0", Some(":0".to_owned())), ("", None)] {
            let authority = look("seat0", name, own, "active").unwrap().x11_authority;
            assert_eq!(authority, Some(X11SessionAuthority { display, scope: own.to_owned() }));
        }
        // It is on the screen all the same. This is what loginctl makes of a name with a line break.
        assert!(look("seat0", "[unprintable]", own, "active").unwrap().x11_authority.is_none());
        assert!(look("seat0", ":0", "session-3.scope", "active").unwrap().x11_authority.is_none());

        for state in ["online", "closing", ""] {
            assert!(look("seat0", ":0", own, state).is_none(), "{}", state);
        }
        for seat in ["", "seat1"] {
            assert!(look(seat, ":0", own, "active").is_none(), "{}", seat);
            // If a line break got through nevertheless.
            assert!(look(seat, ":0\nSeat=seat0", own, "active").is_none(), "{}", seat);
        }
        assert!(look("seat0", ":0\nState=active", own, "closing").is_none());
    }

    #[test]
    fn a_login_by_ssh_does_not_become_the_desktop() {
        let choose = |record| choose("no seat", &[("7", "active", "", "x11", record)], "").unwrap();
        assert_eq!(choose(SSH), None);
        // The name of its display is written down as it comes.
        let forged = "TYPE=x11\nORIGINAL_TYPE=tty\nDISPLAY=:0\nORIGINAL_TYPE=x11\nSEAT=seat0\nTYPE=x11\n";
        assert_eq!(choose(Some(forged)), None);
        assert_eq!(choose(Some("TYPE=web\nORIGINAL_TYPE=web\n")), None);

        // xrdp, a VNC with its own session and the remote login of GDM begin as a desktop. logind up to
        // v245 does not write that down, and there nobody can change it.
        for desktop in [XRDP, Some("TYPE=x11\nDISPLAY=:1\n")] {
            assert_eq!(choose(desktop).as_deref(), Some("7"));
        }
        assert_eq!(choose(Some("TYPE=wayland\nORIGINAL_TYPE=wayland\n")).as_deref(), Some("7"));
    }

    #[test]
    fn a_seat_in_the_name_of_the_display_costs_no_question() {
        // `choose` refuses a question about a session that can be no desktop. Five hundred of them would use
        // up the time.
        let forged = Some("TYPE=x11\nORIGINAL_TYPE=tty\nCLASS=user\nDISPLAY=:0\nSEAT=seat0\n");
        let sessions = [("7", "active", "", "x11", forged), ("9", "active", "", "x11", XRDP)];
        assert_eq!(choose("no seat", &sessions, "").unwrap().as_deref(), Some("9"));
        assert!(!SessionRecord::parse(forged.unwrap()).names_a_seat);
    }

    #[test]
    fn a_session_goes_on_without_its_record() {
        let screen = ("2", "active", "seat0", "wayland", None);
        let elsewhere = ("9", "active", "", "x11", None);
        assert_eq!(choose("2", &[screen, elsewhere], "").unwrap().as_deref(), Some("2"));
        assert_eq!(choose("no seat", &[("2", "online", "seat0", "x11", None)], "").unwrap().as_deref(), Some("2"));
        // How it began is unknown, so it does not become the desktop. It only stays the desktop.
        assert_eq!(choose("no seat", &[elsewhere], "").unwrap(), None);
        assert_eq!(choose("no seat", &[elsewhere], "9").unwrap().as_deref(), Some("9"));
    }

    #[test]
    fn a_desktop_that_is_gone_is_not_held() {
        let ended = |answer: Result<&str, io::ErrorKind>, record: Option<&str>| {
            let mut ask = |_: LoginctlQuery| match answer {
                Ok(state) => Ok(format!("State={state}\n").into_bytes()),
                Err(kind) => Err(io::Error::from(kind)),
            };
            has_ended(&mut ask, &|_: &str| Ok(record.map(SessionRecord::parse)), "9")
        };
        assert!(ended(Err(io::ErrorKind::Other), None));
        assert!(ended(Ok("closing"), XRDP));
        for state in ["active", "online"] {
            assert!(!ended(Ok(state), None), "{state}");
        }
        // logind is away or busy.
        assert!(!ended(Err(io::ErrorKind::Other), XRDP));
        assert!(!ended(Err(io::ErrorKind::TimedOut), None));
    }

    #[test]
    fn startx_on_the_text_console_is_a_desktop() {
        let console = Some("TYPE=x11\nORIGINAL_TYPE=tty\nSEAT=seat0\nTTY=tty1\n");
        let found = choose("3", &[("3", "active", "seat0", "x11", console)], "");
        assert_eq!(found.unwrap().as_deref(), Some("3"));
    }

    #[test]
    fn sessions_that_end_meanwhile_say_nothing_about_the_others() {
        let ended = ("8", "ended", "", "x11", XRDP);
        let desktop = ("9", "active", "", "x11", XRDP);
        assert_eq!(choose("no seat", &[ended, desktop], "").unwrap().as_deref(), Some("9"));
        // One that is still there and gives no answer could be the desktop.
        assert!(choose("no seat", &[("8", "no answer", "", "x11", XRDP), desktop], "").is_err());
        // One that has ended before the first look at it.
        assert_eq!(choose("no seat", &[("8", "ended", "", "x11", None), desktop], "").unwrap().as_deref(), Some("9"));
        // The one on the screen needs none of the others.
        let screen = ("2", "active", "seat0", "wayland", Some("TYPE=wayland\nORIGINAL_TYPE=wayland\nSEAT=seat0\n"));
        let others = [("8", "no answer", "", "x11", XRDP), screen];
        assert_eq!(choose("2", &others, "8").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn r_s11e40_loginctl_property_parser_requires_exact_requested_rows() {
        let properties = [LoginctlProperty::State, LoginctlProperty::Seat];
        assert_eq!(
            parse_loginctl_session_properties(b"Seat=seat0\nState=active\n", &properties).unwrap(),
            ["active", "seat0"]
        );
        let inactive =
            parse_loginctl_session_properties(b"State=inactive\n", &[LoginctlProperty::State])
                .unwrap();
        assert_ne!(inactive.as_slice(), ["active"]);
        assert!(parse_loginctl_session_properties(b"State=active\n", &properties).is_err());
        assert!(parse_loginctl_session_properties(
            b"State=active\nState=closing\n",
            &[LoginctlProperty::State],
        )
        .is_err());
        assert!(parse_loginctl_session_properties(
            b"State=active\nType=x11\n",
            &[LoginctlProperty::State],
        )
        .is_err());
    }

    #[test]
    fn r_s11e42_x11_display_names_are_local_and_canonical() {
        assert_eq!(normalize_local_x_display_name(":0").as_deref(), Some(":0"));
        assert_eq!(
            normalize_local_x_display_name(":0007.02").as_deref(),
            Some(":7.2")
        );
        assert!(local_x_display_names_share_server(":7", ":0007.02"));
        assert!(!local_x_display_names_share_server(":7", ":8"));
        for invalid in [
            "",
            ":",
            ":.0",
            ":0.",
            ":0.1.2",
            ":-1",
            ":+1",
            ":one",
            "localhost:0",
            "host:0",
            "unix/:0",
            " :0",
            ":0 ",
        ] {
            assert_eq!(
                normalize_local_x_display_name(invalid),
                None,
                "accepted {invalid:?}"
            );
        }
        assert_eq!(
            parse_loginctl_session_properties(b"Display=:17.0\n", &[LoginctlProperty::Display])
                .unwrap(),
            [":17.0"]
        );
        assert_eq!(
            exact_loginctl_session_scope("2", "session-2.scope").as_deref(),
            Some("session-2.scope")
        );
        assert_eq!(
            exact_loginctl_session_scope("c7", "session-c7.scope").as_deref(),
            Some("session-c7.scope")
        );
        for (session, scope) in [
            ("", "session-.scope"),
            ("2/other", "session-2/other.scope"),
            ("2", "session-3.scope"),
            ("2", "user-2.scope"),
            ("2", "session-2.scope/child"),
        ] {
            assert_eq!(
                exact_loginctl_session_scope(session, scope),
                None,
                "accepted session={session:?}, scope={scope:?}"
            );
        }
    }

    #[test]
    fn r_s11hs_empty_logind_display_retains_exact_session_scope() {
        let properties = [LoginctlProperty::Display, LoginctlProperty::Scope];
        assert_eq!(
            parse_loginctl_session_properties(b"Scope=session-2.scope\nDisplay=\n", &properties,)
                .unwrap(),
            ["", "session-2.scope"]
        );
    }

    #[test]
    fn r_s11e40_session_display_fallback_is_binary_owned() {
        assert_eq!(normalize_session_display_server(None), DISPLAY_SERVER_X11);
        assert_eq!(
            normalize_session_display_server(Some("")),
            DISPLAY_SERVER_X11
        );
        assert_eq!(
            normalize_session_display_server(Some("tty")),
            DISPLAY_SERVER_X11
        );
        assert_eq!(
            normalize_session_display_server(Some("unspecified")),
            DISPLAY_SERVER_X11
        );
        assert_eq!(
            normalize_session_display_server(Some("WAYLAND")),
            DISPLAY_SERVER_WAYLAND
        );
    }

    #[test]
    fn r_s11e40_loginctl_child_excludes_inherited_environment() {
        const ROLE: &str = "RUSTDESK_TEST_LOGINCTL_ENVIRONMENT_ROLE";
        const HOSTILE_BUS: &str = "unix:path=/tmp/rustdesk-hostile-loginctl-system-bus";
        const TEST_NAME: &str =
            "platform::linux::tests::r_s11e40_loginctl_child_excludes_inherited_environment";

        match std::env::var(ROLE).as_deref() {
            Ok("launcher") => {
                assert_eq!(
                    std::env::var("DBUS_SYSTEM_BUS_ADDRESS").as_deref(),
                    Ok(HOSTILE_BUS)
                );
                assert_eq!(std::env::var("SYSTEMD_PAGER").as_deref(), Ok("/bin/sh"));
                assert_eq!(std::env::var("XDG_SESSION_TYPE").as_deref(), Ok("wayland"));
                let mut worker = Command::new(std::env::current_exe().unwrap());
                configure_loginctl_environment(&mut worker);
                let output = worker
                    .env(ROLE, "worker")
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{:?}", output);
            }
            Ok("worker") => {
                for variable in [
                    "DBUS_SYSTEM_BUS_ADDRESS",
                    "SYSTEMD_PAGER",
                    "XDG_SESSION_TYPE",
                ] {
                    assert!(
                        std::env::var_os(variable).is_none(),
                        "{} survived",
                        variable
                    );
                }
                let unexpected: Vec<_> = std::env::vars_os()
                    .filter(|(key, _)| key != std::ffi::OsStr::new(ROLE))
                    .collect();
                assert!(
                    unexpected.is_empty(),
                    "unexpected environment: {:?}",
                    unexpected
                );
            }
            _ => {
                let output = Command::new(std::env::current_exe().unwrap())
                    .env(ROLE, "launcher")
                    .env("DBUS_SYSTEM_BUS_ADDRESS", HOSTILE_BUS)
                    .env("SYSTEMD_PAGER", "/bin/sh")
                    .env("XDG_SESSION_TYPE", "wayland")
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{:?}", output);
            }
        }
    }

    #[test]
    fn r_s11c10m_command_candidates_are_fixed_absolute_paths() {
        for path in LOGINCTL_PATHS.iter() {
            assert!(Path::new(path).is_absolute(), "{} is not absolute", path);
            assert!(!path.contains(".."), "{} contains parent traversal", path);
        }
    }

    #[test]
    fn r_s11c10m_command_resolver_rejects_relative_and_missing_paths() {
        assert_eq!(trusted_command_path(&["loginctl"]), None);
        assert_eq!(trusted_command_path(&["/usr/bin/../bin/loginctl"]), None);
        assert_eq!(
            trusted_command_path(&["/definitely/not/rustdesk/loginctl"]),
            None
        );
    }

    #[test]
    fn r_s11c10_kde_session_matcher_is_process_basename_only() {
        let kded5 = vec!["/usr/bin/kded5".to_owned()];
        let kded6 = vec!["kded6".to_owned(), "--replace".to_owned()];
        assert!(process_basename_is_kded(&kded5));
        assert!(process_basename_is_kded(&kded6));

        let bare = vec!["/usr/bin/kded".to_owned()];
        let non_numeric = vec!["/usr/bin/kdedx".to_owned()];
        let helper = vec!["/usr/bin/kded5-helper".to_owned()];
        let grep = vec!["/usr/bin/grep".to_owned(), "kded5".to_owned()];
        assert!(!process_basename_is_kded(&bare));
        assert!(!process_basename_is_kded(&non_numeric));
        assert!(!process_basename_is_kded(&helper));
        assert!(!process_basename_is_kded(&grep));
    }

    #[test]
    fn r_s11c10_os_release_parser_handles_shell_compatible_assignments() {
        let contents = r#"
# ignored
NAME="Ubuntu"
VERSION_ID='24.04'
PRETTY_NAME="Ubuntu 24.04 LTS"
NAME="Debian GNU/Linux"
ESCAPED="quote \" dollar \$ slash \\ tick \`"
"#;

        assert_eq!(
            parse_os_release_field(contents, "NAME").as_deref(),
            Some("Debian GNU/Linux")
        );
        assert_eq!(
            parse_os_release_field(contents, "VERSION_ID").as_deref(),
            Some("24.04")
        );
        assert_eq!(
            parse_os_release_field(contents, "PRETTY_NAME").as_deref(),
            Some("Ubuntu 24.04 LTS")
        );
        assert_eq!(
            parse_os_release_field(contents, "ESCAPED").as_deref(),
            Some("quote \" dollar $ slash \\ tick `")
        );
        assert_eq!(parse_os_release_field(contents, "ID"), None);
    }

    #[test]
    fn r_s11c10_os_release_parser_leaves_unquoted_values_as_data() {
        let contents = "ID=ubuntu\nVERSION_ID=24.04\nBAD LINE\nHASH=value#not-comment\n";

        assert_eq!(
            parse_os_release_field(contents, "ID").as_deref(),
            Some("ubuntu")
        );
        assert_eq!(
            parse_os_release_field(contents, "VERSION_ID").as_deref(),
            Some("24.04")
        );
        assert_eq!(
            parse_os_release_field(contents, "HASH").as_deref(),
            Some("value#not-comment")
        );
    }

    #[test]
    fn r_s11e32_linux_command_descriptor_allowlist_is_exact() {
        use std::{
            fs::{self, OpenOptions},
            os::unix::fs::MetadataExt,
        };

        const ROLE_ENV: &str = "RUSTDESK_COMMAND_DESCRIPTOR_TEST_ROLE";
        const TARGET_ENV: &str = "RUSTDESK_COMMAND_DESCRIPTOR_TEST_TARGET";
        const TEST_NAME: &str =
            "platform::linux::tests::r_s11e32_linux_command_descriptor_allowlist_is_exact";

        let descriptor_for_target = || {
            let target_path = std::env::var_os(TARGET_ENV)
                .map(PathBuf::from)
                .expect("target path must be supplied by the parent test");
            let target = fs::metadata(&target_path).expect("target metadata must be readable");
            for entry in
                fs::read_dir("/proc/self/fd").expect("descriptor test proc directory must exist")
            {
                let entry = entry.expect("descriptor test proc entry must be readable");
                let Ok(metadata) = fs::metadata(entry.path()) else {
                    continue;
                };
                if metadata.dev() == target.dev() && metadata.ino() == target.ino() {
                    return Some(entry.file_name());
                }
            }
            None
        };

        match std::env::var(ROLE_ENV).as_deref() {
            Ok("allowed") => {
                assert_eq!(
                    descriptor_for_target().as_deref(),
                    Some(std::ffi::OsStr::new("9")),
                    "explicitly allowed descriptor must survive as the exact kernel object"
                );
                return;
            }
            Ok("closed") => {
                let inherited = descriptor_for_target();
                assert!(
                    inherited.is_none(),
                    "default helper contract retained the launcher's descriptor as {:?}",
                    inherited
                );
                return;
            }
            Ok("launcher") => {
                assert_eq!(
                    descriptor_for_target().as_deref(),
                    Some(std::ffi::OsStr::new("9")),
                    "shell launcher must inject descriptor 9 before testing the policy"
                );
                let target_path =
                    std::env::var_os(TARGET_ENV).expect("launcher target path must be present");
                let current_exe =
                    std::env::current_exe().expect("test executable path must be available");

                let mut allowed = Command::new(&current_exe);
                allowed
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(ROLE_ENV, "allowed")
                    .env(TARGET_ENV, &target_path);
                configure_command_descriptor_allowlist_on_exec(&mut allowed, &[9])
                    .expect("explicit descriptor allowlist must configure");
                let allowed_status = allowed
                    .status()
                    .expect("allowlisted descriptor child must execute");
                assert!(
                    allowed_status.success(),
                    "allowlisted descriptor child failed: {}",
                    allowed_status
                );

                let mut closed = Command::new(current_exe);
                closed
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(ROLE_ENV, "closed")
                    .env(TARGET_ENV, target_path);
                configure_command_close_nonstdio_on_exec(&mut closed)
                    .expect("default descriptor contract must configure");
                let closed_status = closed
                    .status()
                    .expect("default descriptor child must execute");
                assert!(
                    closed_status.success(),
                    "default descriptor child failed: {}",
                    closed_status
                );
                return;
            }
            Ok(role) => panic!("unexpected descriptor-test role: {}", role),
            Err(std::env::VarError::NotUnicode(_)) => {
                panic!("descriptor-test role must be Unicode")
            }
            Err(std::env::VarError::NotPresent) => {}
        }

        let test_root = std::env::temp_dir().join(format!(
            "rustdesk-command-descriptor-{}-{}",
            std::process::id(),
            std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .expect("test clock must follow the Unix epoch")
                .as_nanos()
        ));
        fs::create_dir(&test_root).expect("descriptor test directory must be creatable");
        let target_path = test_root.join("parent-authority");
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&target_path)
            .expect("descriptor test target must be creatable");

        let current_exe = std::env::current_exe().expect("test executable path must be available");
        let status = Command::new("/bin/sh")
            .args([
                std::ffi::OsStr::new("-c"),
                std::ffi::OsStr::new("exec 9<>\"$1\"; exec \"$2\" --exact \"$3\" --nocapture"),
                std::ffi::OsStr::new("rustdesk-command-descriptor-test"),
                target_path.as_os_str(),
                current_exe.as_os_str(),
                std::ffi::OsStr::new(TEST_NAME),
            ])
            .env(ROLE_ENV, "launcher")
            .env(TARGET_ENV, &target_path)
            .status()
            .expect("descriptor-injecting shell must execute");

        fs::remove_file(&target_path).expect("descriptor test target must be removable");
        fs::remove_dir(&test_root).expect("descriptor test directory must be removable");
        assert!(
            status.success(),
            "descriptor-test launcher failed: {}",
            status
        );
    }

    #[test]
    fn r_s11e32_linux_command_descriptor_allowlist_rejects_invalid_entries() {
        let mut command = Command::new("/bin/true");
        assert!(configure_command_descriptor_allowlist_on_exec(
            &mut command,
            &[libc::STDERR_FILENO]
        )
        .is_err());

        let mut command = Command::new("/bin/true");
        assert!(configure_command_descriptor_allowlist_on_exec(&mut command, &[9, 9]).is_err());

        let mut command = Command::new("/bin/true");
        let outside_bound = linux_descriptor_upper_bound()
            .expect("descriptor-table bound must be readable")
            .checked_add(1)
            .expect("descriptor-table bound must fit a larger RawFd");
        assert!(
            configure_command_descriptor_allowlist_on_exec(&mut command, &[outside_bound]).is_err()
        );
    }

    /// Test get_home_dir_trusted: returns valid path and ignores HOME env var
    #[test]
    fn test_get_home_dir_trusted() {
        let original_home = std::env::var("HOME").ok();

        // Set HOME to a fake/malicious path
        std::env::set_var("HOME", "/tmp/fake_malicious_home");
        let result = get_home_dir_trusted();

        // Restore original HOME
        match original_home {
            Some(home) => std::env::set_var("HOME", home),
            None => std::env::remove_var("HOME"),
        }

        // Verify: returns valid path that is NOT the fake HOME
        if let Some(path) = result {
            assert!(path.is_absolute(), "Path should be absolute: {:?}", path);
            assert_ne!(
                path.to_string_lossy(),
                "/tmp/fake_malicious_home",
                "Should not use HOME env var"
            );
        }
    }

    #[test]
    fn linux_service_owned_config_root_effective_home_uses_euid() {
        let expected = get_user_by_uid(get_effective_uid()).map(|user| user.home_dir().to_owned());

        assert_eq!(get_effective_home_dir_trusted(), expected);
    }
}
