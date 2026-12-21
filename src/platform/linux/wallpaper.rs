//! Hides the desktop picture of the controlled session and puts it back.
//!
//! Only the picture *style* changes: `picture-options` on the GNOME family, where one key governs
//! the light and the dark picture, and `image-style` of every configured monitor and workspace on
//! Xfce. Each desktop defines a "none" style for this. Picture paths are never written, so a
//! picture that the user or a slideshow selects meanwhile simply stays selected.
//!
//! The original styles are made durable before the first change and forgotten only after every
//! original was written back and read again. A crash, a kill or a lost session bus therefore leaves
//! a record that the next attempt completes. A setting is left alone if it then holds a third
//! value, because only the user can have chosen that.
//!
//! What this cannot do:
//! - "None" chosen by the user while a record exists looks like the change made here, and is undone.
//! - xfconfd saves five seconds after a change. Losing power or xfconfd within that time after a
//!   restoration can bring the hidden style back, without a record.
//! - Xfce 4.20 draws a built-in picture for a monitor or workspace that was never configured. It
//!   has no setting to list, so that picture stays visible.
//!
//! The tools run as the session user from fixed root-owned paths, with only the variables that
//! locate that session's settings. Their libraries parse user-controlled files and session-bus
//! traffic, and therefore stay outside the server process, which holds service-owned credentials.

use super::{
    configure_command_kill_on_parent_death, local_x_display_names_share_server,
    trusted_command_path, xrandr_command,
};
use hbb_common::{
    anyhow::anyhow,
    bail, libc, log,
    platform::linux::{configure_command_close_nonstdio_on_exec, get_effective_home_dir_trusted},
    ResultType,
};
use serde_derive::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const GNOME_SCHEMA: &str = "org.gnome.desktop.background";
const GNOME_STYLE: &str = "picture-options";
const XFCE_CHANNEL: &str = "--channel=xfce4-desktop";
const BUSCTL_PATHS: [&str; 2] = ["/usr/bin/busctl", "/bin/busctl"];
const SESSION_ENVIRONMENT: [&str; 8] = [
    "--user",
    "--no-pager",
    "--json=short",
    "get-property",
    "org.freedesktop.systemd1",
    "/org/freedesktop/systemd1",
    "org.freedesktop.systemd1.Manager",
    "Environment",
];
/// Everything besides the runtime directory that selects a desktop process's settings store.
const STORE_VARIABLES: [&str; 9] = [
    "HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "DCONF_PROFILE",
    "GSETTINGS_BACKEND",
];
const SESSION_TIMEOUT: Duration = Duration::from_secs(2);
/// Bounds hiding and restoring separately. A service stop allows eight seconds for everything.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CHANGES: usize = 64;
const RECORD_LIMIT: u64 = 64 * 1024;

/// Style of each background setting; `None` is a background whose style is unset.
type Styles = BTreeMap<String, Option<String>>;
type Variables = Vec<(&'static str, String)>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Backend {
    Gnome,
    Xfce,
}

impl Backend {
    const ALL: [Self; 2] = [Self::Gnome, Self::Xfce];

    /// `names` is the colon-separated `XDG_CURRENT_DESKTOP` list. Any other desktop is refused:
    /// Plasma, Cinnamon, MATE, LXDE and Deepin keep their pictures in stores not handled here.
    fn from_names(names: &str) -> Option<Self> {
        // The login screen has no user picture to hide.
        if names.split(':').any(|name| name == "GNOME-Greeter") {
            return None;
        }
        names.split(':').find_map(|name| match name {
            "GNOME" | "Unity" | "Pantheon" => Some(Self::Gnome),
            "XFCE" => Some(Self::Xfce),
            _ => None,
        })
    }

    fn tool_paths(self) -> &'static [&'static str] {
        match self {
            Self::Gnome => &["/usr/bin/gsettings", "/bin/gsettings"],
            Self::Xfce => &["/usr/bin/xfconf-query", "/bin/xfconf-query"],
        }
    }

    fn record_name(self) -> &'static str {
        match self {
            Self::Gnome => "wallpaper-gnome.json",
            Self::Xfce => "wallpaper-xfce.json",
        }
    }

    /// The desktop's own style for "no picture".
    fn hidden(self) -> &'static str {
        match self {
            Self::Gnome => "none",
            Self::Xfce => "0",
        }
    }

    fn accepts_setting(self, setting: &str) -> bool {
        match self {
            Self::Gnome => setting == GNOME_STYLE,
            Self::Xfce => setting
                .strip_suffix("/image-style")
                .map_or(false, is_xfce_background),
        }
    }

    fn accepts_style(self, style: &str) -> bool {
        match self {
            Self::Gnome => {
                (1..=32).contains(&style.len())
                    && style
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            }
            Self::Xfce => {
                (1..=2).contains(&style.len()) && style.bytes().all(|byte| byte.is_ascii_digit())
            }
        }
    }

    fn read_arguments(self) -> Vec<String> {
        match self {
            Self::Gnome => ["get", GNOME_SCHEMA, GNOME_STYLE]
                .map(str::to_owned)
                .to_vec(),
            Self::Xfce => [XFCE_CHANNEL, "--list", "--verbose"]
                .map(str::to_owned)
                .to_vec(),
        }
    }

    fn parse(self, output: &str) -> ResultType<Styles> {
        match self {
            Self::Gnome => parse_gnome(output),
            Self::Xfce => parse_xfce(output),
        }
    }

    /// `None` removes the setting; `create` is needed for one that does not exist yet.
    fn write_arguments(self, setting: &str, style: Option<&str>, create: bool) -> Vec<String> {
        match (self, style) {
            (Self::Gnome, Some(style)) => vec![
                "set".to_owned(),
                GNOME_SCHEMA.to_owned(),
                setting.to_owned(),
                format!("'{style}'"),
            ],
            (Self::Gnome, None) => ["reset", GNOME_SCHEMA, setting].map(str::to_owned).to_vec(),
            (Self::Xfce, Some(style)) => {
                let mut arguments = vec![
                    XFCE_CHANNEL.to_owned(),
                    format!("--property={setting}"),
                    format!("--set={style}"),
                ];
                if create {
                    arguments.push("--create".to_owned());
                    arguments.push("--type=int".to_owned());
                }
                arguments
            }
            (Self::Xfce, None) => vec![
                XFCE_CHANNEL.to_owned(),
                format!("--property={setting}"),
                "--reset".to_owned(),
            ],
        }
    }

    /// Selects every background that shows a picture, unless one has a style that could not be
    /// written back.
    fn plan_hide(self, styles: Styles) -> ResultType<Vec<Change>> {
        let mut changes = Vec::new();
        for (setting, original) in styles {
            match original.as_deref() {
                Some(style) if style == self.hidden() => continue,
                Some(style) if !self.accepts_style(style) => {
                    bail!("{setting} has an unsupported value")
                }
                _ => changes.push(Change { setting, original }),
            }
        }
        Ok(changes)
    }

    /// Selects every setting that does not hold a value chosen by the user meanwhile.
    ///
    /// A setting that already shows its original is included. dconf is read from its file, so a
    /// write whose confirmation was lost may still be queued behind that value. Both settings
    /// daemons apply writes in order, so writing the original again settles it.
    fn plan_restore<'a>(self, changes: &'a [Change], current: &Styles) -> Vec<&'a Change> {
        changes
            .iter()
            .filter(|change| {
                current.get(&change.setting) == Some(&change.original)
                    || self.is_hidden(current, &change.setting)
            })
            .collect()
    }

    fn is_hidden(self, current: &Styles, setting: &str) -> bool {
        matches!(current.get(setting), Some(Some(style)) if style == self.hidden())
    }

    /// Returns `None` for anything but a complete record of changes this backend could have made.
    fn parse_record(self, bytes: &[u8]) -> Option<Vec<Change>> {
        let changes: Vec<Change> = serde_json::from_slice(bytes).ok()?;
        changes
            .iter()
            .all(|change| {
                self.accepts_setting(&change.setting)
                    && change.original.as_deref().map_or(true, |style| {
                        self.accepts_style(style) && style != self.hidden()
                    })
            })
            .then_some(changes)
    }
}

fn parse_gnome(output: &str) -> ResultType<Styles> {
    let style = output
        .trim_end()
        .strip_prefix('\'')
        .and_then(|style| style.strip_suffix('\''))
        .ok_or_else(|| anyhow!("{GNOME_STYLE} is not a string"))?;
    Ok(Styles::from([(
        GNOME_STYLE.to_owned(),
        Some(style.to_owned()),
    )]))
}

/// Reads `property<spaces>value` lines. Property names contain no space or line break, but a
/// string value may, so a background that appears to be listed twice is refused.
fn parse_xfce(output: &str) -> ResultType<Styles> {
    let mut styles = Styles::new();
    for line in output.lines() {
        let Some((property, value)) = line.split_once(' ') else {
            continue;
        };
        let Some((background, setting)) = property.rsplit_once('/') else {
            continue;
        };
        if !is_xfce_background(background) {
            continue;
        }
        match setting {
            "image-style" => {
                let style = Some(value.trim().to_owned());
                let previous = styles.insert(property.to_owned(), style);
                if previous.flatten().is_some() {
                    bail!("{property} is listed more than once");
                }
            }
            // Xfce 4.20 leaves the style unset until the user chooses one.
            "last-image" => {
                styles
                    .entry(format!("{background}/image-style"))
                    .or_insert(None);
            }
            _ => {}
        }
    }
    Ok(styles)
}

/// `/backdrop/screen<N>/monitor<NAME>/workspace<N>`, which holds the settings of one background.
fn is_xfce_background(path: &str) -> bool {
    path.starts_with("/backdrop/screen")
        && path.bytes().all(|byte| byte.is_ascii_graphic())
        && path.rsplit_once("/workspace").map_or(false, |(_, number)| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Change {
    setting: String,
    original: Option<String>,
}

trait Tool {
    /// Runs the settings tool to completion. After an error its effect is unknown.
    fn run(&self, arguments: &[String], timeout: Duration) -> ResultType<String>;
}

struct SessionTool {
    path: PathBuf,
    variables: Variables,
}

impl Tool for SessionTool {
    fn run(&self, arguments: &[String], timeout: Duration) -> ResultType<String> {
        run_tool(&self.path, arguments, &self.variables, timeout)
    }
}

fn run_tool(
    path: &Path,
    arguments: &[impl AsRef<OsStr>],
    variables: &Variables,
    timeout: Duration,
) -> ResultType<String> {
    let tool = path.display();
    let mut command = Command::new(path);
    command
        .args(arguments)
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .envs(variables.iter().map(|(name, value)| (name, value)));
    // A tool that outlived a killed server could change a setting after its successor restored it.
    configure_command_kill_on_parent_death(&mut command)?;
    configure_command_close_nonstdio_on_exec(&mut command)?;
    let output = xrandr_command::run_within(command, timeout)
        .map_err(|error| anyhow!("{tool} did not complete: {error}"))?;
    if !output.status.success() {
        bail!("{tool} failed: {}", output.status);
    }
    // Picture paths need not be UTF-8; everything parsed here is ASCII.
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The background settings of one desktop session.
struct Settings<T> {
    backend: Backend,
    tool: T,
}

impl Settings<SessionTool> {
    /// Finds the session on this process's X display.
    ///
    /// The desktop and its settings store come from the environment that the session uploaded to
    /// its user's systemd manager. The settings page, the service's server and a server started by
    /// the user all read it the same way, so the page offers the option only where it works. The
    /// service's server cannot look at desktop processes instead: its unit gives it another mount
    /// namespace (R-S11ht). Without such a manager, or with a session bus outside it, the option
    /// is refused.
    ///
    /// The session user controls these values. They only choose which settings of that same user
    /// the tools change, as that user.
    fn current() -> ResultType<Self> {
        let uid = unsafe { libc::geteuid() };
        if uid == 0 {
            bail!("a root process does not change desktop settings");
        }
        let display = std::env::var("DISPLAY")
            .map_err(|_| anyhow!("no X11 display identifies the desktop session"))?;
        let runtime = ("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
        let busctl = trusted_command_path(&BUSCTL_PATHS)
            .ok_or_else(|| anyhow!("busctl was not found at a trusted fixed path"))?;
        let mut variables = vec![runtime];
        let property = run_tool(&busctl, &SESSION_ENVIRONMENT, &variables, SESSION_TIMEOUT)?;
        let (backend, store) = select_session(&parse_environment(&property)?, &display)?;
        variables.extend(store);
        let path = trusted_command_path(backend.tool_paths()).ok_or_else(|| {
            anyhow!(
                "{} was not found at a trusted fixed path",
                backend.tool_paths()[0]
            )
        })?;
        let tool = SessionTool { path, variables };
        Ok(Self { backend, tool })
    }
}

fn parse_environment(property: &str) -> ResultType<Vec<String>> {
    #[derive(Deserialize)]
    struct Property {
        data: Vec<String>,
    }
    let property: Property = serde_json::from_str(property)?;
    Ok(property.data)
}

fn environment_value<'a>(environment: &'a [String], name: &str) -> Option<&'a str> {
    environment
        .iter()
        .find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='))
}

fn select_session(environment: &[String], display: &str) -> ResultType<(Backend, Variables)> {
    // The manager outlives a session and serves all sessions of the user, so it may describe
    // another one.
    let shares_display = environment_value(environment, "DISPLAY").map_or(false, |observed| {
        local_x_display_names_share_server(observed, display)
    });
    if !shares_display {
        bail!("the user's session environment does not describe {display}");
    }
    if environment_value(environment, "XDG_SESSION_TYPE") == Some("wayland") {
        bail!("the desktop session does not use X11");
    }
    let backend = environment_value(environment, "XDG_CURRENT_DESKTOP")
        .and_then(Backend::from_names)
        .ok_or_else(|| anyhow!("hiding the background is not supported on this desktop"))?;
    let variables = STORE_VARIABLES
        .into_iter()
        .filter_map(|name| {
            let value = environment_value(environment, name).filter(|value| !value.is_empty())?;
            Some((name, value.to_owned()))
        })
        .collect();
    Ok((backend, variables))
}

impl<T: Tool> Settings<T> {
    fn run(&self, arguments: Vec<String>, deadline: Instant) -> ResultType<String> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("the background operation exceeded its deadline");
        }
        self.tool.run(&arguments, remaining)
    }

    fn read(&self, deadline: Instant) -> ResultType<Styles> {
        self.backend
            .parse(&self.run(self.backend.read_arguments(), deadline)?)
    }

    fn hide(&self, changes: &[Change]) -> ResultType<()> {
        let deadline = Instant::now() + OPERATION_TIMEOUT;
        for change in changes {
            let arguments = self.backend.write_arguments(
                &change.setting,
                Some(self.backend.hidden()),
                change.original.is_none(),
            );
            self.run(arguments, deadline)?;
        }
        // Both tools can exit successfully although the settings daemon rejected the change.
        let current = self.read(deadline)?;
        for change in changes {
            if !self.backend.is_hidden(&current, &change.setting) {
                bail!("{} did not change", change.setting);
            }
        }
        Ok(())
    }

    /// Succeeds only if every original was written back and is in effect.
    fn restore(&self, changes: &[Change]) -> ResultType<()> {
        let deadline = Instant::now() + OPERATION_TIMEOUT;
        let current = self.read(deadline)?;
        // One failure must not keep the other backgrounds hidden.
        let mut failure = None;
        for change in self.backend.plan_restore(changes, &current) {
            let arguments =
                self.backend
                    .write_arguments(&change.setting, change.original.as_deref(), false);
            if let Err(error) = self.run(arguments, deadline) {
                failure = Some(error);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        let current = self.read(deadline)?;
        for change in changes {
            if self.backend.is_hidden(&current, &change.setting) {
                bail!("{} is still hidden", change.setting);
            }
        }
        Ok(())
    }
}

/// The locked, durable record of the styles to restore. An empty file means nothing is hidden.
///
/// The lock belongs to the process that hid the background and ends with it, so a non-empty record
/// that can be locked was left by an owner that is gone. The file is never unlinked: replacing it
/// would let two processes lock different files.
struct Record {
    file: File,
}

impl Record {
    fn path(backend: Backend) -> ResultType<PathBuf> {
        let home = get_effective_home_dir_trusted()
            .ok_or_else(|| anyhow!("the home directory is unavailable"))?;
        Ok(home
            .join(".config")
            .join(crate::get_app_name().to_lowercase())
            .join(backend.record_name()))
    }

    fn exists(backend: Backend) -> bool {
        Self::path(backend)
            .ok()
            .and_then(|path| fs::symlink_metadata(path).ok())
            .map_or(false, |metadata| metadata.len() != 0)
    }

    fn lock(path: &Path) -> ResultType<Self> {
        let directory = path
            .parent()
            .ok_or_else(|| anyhow!("the background record has no directory"))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)?;
        if !file.metadata()?.is_file() {
            bail!("{} is not a regular file", path.display());
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                bail!("another process is already hiding the background");
            }
            return Err(error.into());
        }
        File::open(directory)?.sync_all()?;
        Ok(Self { file })
    }

    fn load(&mut self) -> ResultType<Vec<u8>> {
        let mut bytes = Vec::new();
        self.file.rewind()?;
        (&self.file)
            .take(RECORD_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn store(&mut self, changes: &[Change]) -> ResultType<()> {
        let bytes = serde_json::to_vec(changes)?;
        if bytes.len() as u64 > RECORD_LIMIT {
            bail!("the background record exceeds its limit");
        }
        self.clear()?;
        self.file.rewind()?;
        self.file.write_all(&bytes)?;
        self.file.sync_all()?;
        Ok(())
    }

    fn clear(&mut self) -> ResultType<()> {
        self.file.set_len(0)?;
        self.file.sync_all()?;
        Ok(())
    }

    /// Completes the restoration that a previous owner of this record did not finish.
    fn recover(&mut self, settings: &Settings<impl Tool>) -> ResultType<()> {
        let bytes = self.load()?;
        if bytes.is_empty() {
            return Ok(());
        }
        match settings.backend.parse_record(&bytes) {
            Some(changes) => {
                settings.restore(&changes)?;
                log::info!("Restored the background after an interrupted session");
            }
            // Settings change only after the whole record is durable, so none changed here.
            None => log::warn!("Discarded an incomplete background record"),
        }
        self.clear()
    }
}

/// A hidden background and everything needed to show it again.
struct Removal<T: Tool> {
    settings: Settings<T>,
    record: Record,
    changes: Vec<Change>,
}

impl<T: Tool> Removal<T> {
    fn begin(settings: Settings<T>, mut record: Record) -> ResultType<Self> {
        record.recover(&settings)?;
        let styles = settings.read(Instant::now() + OPERATION_TIMEOUT)?;
        let changes = settings.backend.plan_hide(styles)?;
        if changes.is_empty() {
            bail!("the desktop has no configured background picture");
        }
        if changes.len() > MAX_CHANGES {
            bail!(
                "the desktop has too many background settings: {}",
                changes.len()
            );
        }
        record.store(&changes)?;
        // From here on every exit drops the removal, which restores whatever was hidden.
        let removal = Self {
            settings,
            record,
            changes,
        };
        removal.settings.hide(&removal.changes)?;
        log::info!(
            "Hid the desktop background: {} setting(s)",
            removal.changes.len()
        );
        Ok(removal)
    }

    /// Runs once: a failed restoration is retried from the record, not by this owner.
    fn finish(&mut self) -> ResultType<()> {
        let changes = std::mem::take(&mut self.changes);
        if changes.is_empty() {
            return Ok(());
        }
        self.settings.restore(&changes)?;
        self.record.clear()
    }
}

impl<T: Tool> Drop for Removal<T> {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            log::error!("The desktop background stays recorded for a later restoration: {error}");
        }
    }
}

pub struct WallPaperRemover(Removal<SessionTool>);

impl WallPaperRemover {
    pub fn new() -> ResultType<Self> {
        let settings = Settings::current()?;
        let record = Record::lock(&Record::path(settings.backend)?)?;
        Ok(Self(Removal::begin(settings, record)?))
    }

    /// Restores a background that a crashed or killed process left hidden.
    pub fn recover() -> ResultType<()> {
        if !Backend::ALL.into_iter().any(Record::exists) {
            return Ok(());
        }
        let settings = Settings::current()?;
        Record::lock(&Record::path(settings.backend)?)?.recover(&settings)
    }

    /// Restores the background and returns the outcome without logging it.
    pub fn restore(mut self) -> ResultType<()> {
        self.0.finish()
    }

    /// Whether `new` can hide a background of the session on this display.
    pub fn support() -> bool {
        Settings::current()
            .and_then(|settings| settings.read(Instant::now() + OPERATION_TIMEOUT))
            .map_or(false, |styles| !styles.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    const XFCE_LISTING: &str = "\
/backdrop/screen0/monitorHDMI-1/workspace0/color-style  0
/backdrop/screen0/monitorHDMI-1/workspace0/image-style  5
/backdrop/screen0/monitorHDMI-1/workspace0/last-image   /home/u/My Pictures/a.png
/backdrop/screen0/monitorHDMI-1/workspace1/image-style  0
/backdrop/screen0/monitorHDMI-1/workspace1/last-image   /home/u/b.png
/backdrop/screen0/monitoreDP-1/workspace0/image-style   3
/backdrop/screen0/monitoreDP-1/workspace1/last-image    /home/u/c.png
/backdrop/screen0/monitor0/image-path                   /home/u/old.png
/desktop-icons/style                                    2
";

    fn change(setting: &str, original: Option<&str>) -> Change {
        Change {
            setting: setting.to_owned(),
            original: original.map(str::to_owned),
        }
    }

    fn xfce_changes() -> Vec<Change> {
        let styles = Backend::Xfce.parse(XFCE_LISTING).unwrap();
        Backend::Xfce.plan_hide(styles).unwrap()
    }

    fn gnome_store(style: &str) -> Styles {
        Styles::from([(GNOME_STYLE.to_owned(), Some(style.to_owned()))])
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Reply {
        /// The daemon is stalled: the tool gives up, but its write stays queued.
        Lost,
        /// The tool reports success although the daemon refused the write.
        Refused,
    }

    /// A settings daemon that applies queued writes in order before it answers a new one. Reads
    /// see the store directly, as with dconf.
    #[derive(Default)]
    struct Daemon {
        store: RefCell<Styles>,
        queue: RefCell<Vec<(String, Option<String>)>>,
        /// Replies to the next writes; every later write works.
        replies: RefCell<Vec<Reply>>,
    }

    impl Daemon {
        fn new(store: Styles) -> Rc<Self> {
            Rc::new(Self {
                store: RefCell::new(store),
                ..Default::default()
            })
        }

        fn apply_queue(&self) {
            for (setting, style) in self.queue.borrow_mut().drain(..) {
                self.store.borrow_mut().insert(setting, style);
            }
        }

        fn store(&self) -> Styles {
            self.store.borrow().clone()
        }

        fn set(&self, setting: &str, style: &str) {
            self.store
                .borrow_mut()
                .insert(setting.to_owned(), Some(style.to_owned()));
        }

        fn listing(&self) -> String {
            let mut listing = String::new();
            for (setting, style) in self.store.borrow().iter() {
                listing += &match style {
                    Some(style) if setting == GNOME_STYLE => format!("'{style}'\n"),
                    Some(style) => format!("{setting}  {style}\n"),
                    None => setting.replace("/image-style", "/last-image  /a.png\n"),
                };
            }
            listing
        }
    }

    impl Tool for Rc<Daemon> {
        fn run(&self, arguments: &[String], _timeout: Duration) -> ResultType<String> {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let (setting, style) = match arguments.as_slice() {
                ["set", GNOME_SCHEMA, setting, style] => (*setting, Some(style.trim_matches('\''))),
                [XFCE_CHANNEL, setting, style, ..] if setting.starts_with("--property=") => (
                    setting.trim_start_matches("--property="),
                    style.strip_prefix("--set="),
                ),
                _ => return Ok(self.listing()),
            };
            let write = (setting.to_owned(), style.map(str::to_owned));
            let reply = {
                let mut replies = self.replies.borrow_mut();
                (!replies.is_empty()).then(|| replies.remove(0))
            };
            if reply != Some(Reply::Refused) {
                self.queue.borrow_mut().push(write);
            }
            if reply == Some(Reply::Lost) {
                bail!("the tool gave up");
            }
            self.apply_queue();
            Ok(String::new())
        }
    }

    struct RecordFile(PathBuf);

    impl RecordFile {
        fn new(name: &str) -> Self {
            let directory = format!("rustdesk-wallpaper-{name}-{}", std::process::id());
            Self(std::env::temp_dir().join(directory).join("record.json"))
        }

        fn begin(&self, backend: Backend, tool: &Rc<Daemon>) -> ResultType<Removal<Rc<Daemon>>> {
            let tool = Rc::clone(tool);
            Removal::begin(Settings { backend, tool }, Record::lock(&self.0)?)
        }

        fn recover(&self, backend: Backend, tool: &Rc<Daemon>) -> ResultType<()> {
            let tool = Rc::clone(tool);
            Record::lock(&self.0)?.recover(&Settings { backend, tool })
        }

        fn is_empty(&self) -> bool {
            fs::read(&self.0).unwrap().is_empty()
        }
    }

    impl Drop for RecordFile {
        fn drop(&mut self) {
            if let Some(directory) = self.0.parent() {
                fs::remove_dir_all(directory).ok();
            }
        }
    }

    #[test]
    fn a_session_hides_every_background_and_restores_each_style() {
        let file = RecordFile::new("session");
        let original = Backend::Xfce.parse(XFCE_LISTING).unwrap();
        let daemon = Daemon::new(original.clone());
        let mut removal = file.begin(Backend::Xfce, &daemon).unwrap();
        assert!(daemon
            .store()
            .values()
            .all(|style| style.as_deref() == Some("0")));
        assert!(!file.is_empty());
        assert!(
            Record::lock(&file.0).is_err(),
            "a live owner keeps its lock"
        );

        removal.finish().unwrap();
        assert_eq!(daemon.store(), original);
        assert!(file.is_empty());
    }

    #[test]
    fn a_style_chosen_by_the_user_is_kept() {
        let file = RecordFile::new("user");
        let daemon = Daemon::new(gnome_store("zoom"));
        let removal = file.begin(Backend::Gnome, &daemon).unwrap();
        daemon.set(GNOME_STYLE, "scaled");
        drop(removal);
        assert_eq!(daemon.store(), gnome_store("scaled"));
        assert!(file.is_empty());
    }

    #[test]
    fn a_hide_that_lost_its_reply_cannot_take_effect_later() {
        let file = RecordFile::new("late");
        let daemon = Daemon::new(gnome_store("zoom"));
        daemon.replies.borrow_mut().push(Reply::Lost);
        assert!(file.begin(Backend::Gnome, &daemon).is_err());
        assert!(file.is_empty());
        daemon.apply_queue();
        assert_eq!(daemon.store(), gnome_store("zoom"));
    }

    #[test]
    fn a_stalled_daemon_keeps_the_record_until_the_original_is_confirmed() {
        let file = RecordFile::new("stalled");
        let daemon = Daemon::new(gnome_store("zoom"));
        daemon.replies.borrow_mut().extend([Reply::Lost; 3]);
        assert!(file.begin(Backend::Gnome, &daemon).is_err());
        assert!(!file.is_empty());
        assert!(file.recover(Backend::Gnome, &daemon).is_err());
        assert!(!file.is_empty());

        file.recover(Backend::Gnome, &daemon).unwrap();
        assert!(file.is_empty());
        daemon.apply_queue();
        assert_eq!(daemon.store(), gnome_store("zoom"));
    }

    #[test]
    fn a_crash_during_the_write_is_recovered() {
        let file = RecordFile::new("crash");
        let daemon = Daemon::new(gnome_store("zoom"));
        let changes = [change(GNOME_STYLE, Some("zoom"))];
        Record::lock(&file.0).unwrap().store(&changes).unwrap();
        let hide = (GNOME_STYLE.to_owned(), Some("none".to_owned()));
        daemon.queue.borrow_mut().push(hide);

        file.recover(Backend::Gnome, &daemon).unwrap();
        assert!(file.is_empty());
        assert!(daemon.queue.borrow().is_empty());
        assert_eq!(daemon.store(), gnome_store("zoom"));
    }

    #[test]
    fn one_failed_restoration_does_not_block_the_others() {
        let file = RecordFile::new("partial");
        let original = Backend::Xfce.parse(XFCE_LISTING).unwrap();
        let daemon = Daemon::new(original.clone());
        let mut removal = file.begin(Backend::Xfce, &daemon).unwrap();
        let last = removal.changes[2].clone();
        // The first write is refused, so its background stays hidden.
        daemon.replies.borrow_mut().push(Reply::Refused);
        assert!(removal.finish().is_err());
        assert_eq!(daemon.store()[&last.setting], last.original);
        assert!(!file.is_empty());
        drop(removal);

        file.recover(Backend::Xfce, &daemon).unwrap();
        assert_eq!(daemon.store(), original);
        assert!(file.is_empty());
    }

    #[test]
    fn a_refused_hide_is_reported_and_leaves_nothing_behind() {
        let file = RecordFile::new("refused");
        let daemon = Daemon::new(gnome_store("zoom"));
        daemon.replies.borrow_mut().push(Reply::Refused);
        assert!(file.begin(Backend::Gnome, &daemon).is_err());
        assert_eq!(daemon.store(), gnome_store("zoom"));
        assert!(file.is_empty());
    }

    #[test]
    fn an_incomplete_record_is_discarded_without_a_write() {
        let file = RecordFile::new("torn");
        let daemon = Daemon::new(gnome_store("none"));
        drop(Record::lock(&file.0).unwrap());
        fs::write(&file.0, br#"[{"setting":"picture-options","orig"#).unwrap();
        file.recover(Backend::Gnome, &daemon).unwrap();
        assert!(file.is_empty());
        assert_eq!(daemon.store(), gnome_store("none"));
    }

    #[test]
    fn desktop_names_select_only_supported_user_desktops() {
        for names in [
            "GNOME",
            "ubuntu:GNOME",
            "Budgie:GNOME",
            "Unity:Unity7:ubuntu",
            "Pantheon",
        ] {
            assert_eq!(Backend::from_names(names), Some(Backend::Gnome), "{names}");
        }
        assert_eq!(Backend::from_names("XFCE"), Some(Backend::Xfce));
        for names in [
            "",
            "KDE",
            "X-Cinnamon",
            "MATE",
            "LXDE",
            "Deepin",
            "GNOME-Greeter:GNOME",
        ] {
            assert_eq!(Backend::from_names(names), None, "{names}");
        }
    }

    #[test]
    fn gnome_style_is_one_quoted_word() {
        let plan = |output: &str| {
            Backend::Gnome
                .parse(output)
                .and_then(|styles| Backend::Gnome.plan_hide(styles))
        };
        let zoom = change(GNOME_STYLE, Some("zoom"));
        assert_eq!(plan("'zoom'\n").unwrap(), [zoom]);
        assert!(plan("'none'\n").unwrap().is_empty());
        for output in ["", "zoom", "''", "'zoom", "'a b'", "'a'b'", "@as []"] {
            assert!(plan(output).is_err(), "{output:?}");
        }
    }

    #[test]
    fn xfce_backgrounds_keep_their_own_styles() {
        assert_eq!(
            xfce_changes(),
            [
                change(
                    "/backdrop/screen0/monitorHDMI-1/workspace0/image-style",
                    Some("5")
                ),
                change(
                    "/backdrop/screen0/monitoreDP-1/workspace0/image-style",
                    Some("3")
                ),
                change(
                    "/backdrop/screen0/monitoreDP-1/workspace1/image-style",
                    None
                ),
            ]
        );
    }

    #[test]
    fn xfce_listing_is_refused_when_ambiguous() {
        let property = "/backdrop/screen0/monitor0/workspace0/image-style";
        let twice = format!("{property}  5\n{property}  3\n");
        assert!(Backend::Xfce.parse(&twice).is_err());
        // An unsupported style prevents hiding, but not the restoration of other backgrounds.
        for style in ["zoomed", "-1", "", "(null)"] {
            let styles = Backend::Xfce
                .parse(&format!("{property}  {style}\n"))
                .unwrap();
            assert!(!Backend::Xfce.is_hidden(&styles, property));
            assert!(Backend::Xfce.plan_hide(styles).is_err(), "{style:?}");
        }
        let empty = "Channel \"xfce4-desktop\" contains no properties.\n";
        assert!(Backend::Xfce.parse(empty).unwrap().is_empty());
    }

    #[test]
    fn writes_name_one_setting_and_never_a_picture() {
        assert_eq!(
            Backend::Gnome.write_arguments(GNOME_STYLE, Some("none"), false),
            ["set", GNOME_SCHEMA, GNOME_STYLE, "'none'"]
        );
        assert_eq!(
            Backend::Xfce.write_arguments("/p", Some("5"), false),
            [XFCE_CHANNEL, "--property=/p", "--set=5"]
        );
        assert_eq!(
            Backend::Xfce.write_arguments("/p", Some("0"), true),
            [
                XFCE_CHANNEL,
                "--property=/p",
                "--set=0",
                "--create",
                "--type=int"
            ]
        );
        assert_eq!(
            Backend::Xfce.write_arguments("/p", None, false),
            [XFCE_CHANNEL, "--property=/p", "--reset"]
        );
    }

    #[test]
    fn only_a_complete_record_of_own_changes_is_restored() {
        let changes = xfce_changes();
        let bytes = serde_json::to_vec(&changes).unwrap();
        assert_eq!(Backend::Xfce.parse_record(&bytes), Some(changes));
        for length in 0..bytes.len() {
            assert_eq!(
                Backend::Xfce.parse_record(&bytes[..length]),
                None,
                "{length}"
            );
        }
        assert_eq!(Backend::Gnome.parse_record(&bytes), None);
        let background = "/backdrop/screen0/monitor0/workspace0";
        for foreign in [
            change(&format!("{background}/last-image"), Some("5")),
            change(&format!("{background}/image-style"), Some("0")),
            change(&format!("{background}/image-style"), Some("--reset")),
        ] {
            let bytes = serde_json::to_vec(&[foreign]).unwrap();
            assert_eq!(Backend::Xfce.parse_record(&bytes), None);
        }
    }

    #[test]
    fn the_session_is_the_one_on_this_display() {
        let property = r#"{"type":"as","data":["DISPLAY=:0","XDG_CURRENT_DESKTOP=ubuntu:GNOME",
            "XDG_CONFIG_HOME=","HOME=/home/u","LD_PRELOAD=/x","XDG_SESSION_TYPE=x11"]}"#;
        let environment = parse_environment(property).unwrap();
        let (backend, variables) = select_session(&environment, ":0.0").unwrap();
        assert_eq!(backend, Backend::Gnome);
        assert_eq!(
            variables,
            [
                ("HOME", "/home/u".to_owned()),
                ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME".to_owned()),
            ]
        );
        assert!(select_session(&environment, ":1").is_err());

        let refused = |entries: &[&str]| {
            let environment: Vec<String> = entries.iter().map(|entry| entry.to_string()).collect();
            select_session(&environment, ":0").is_err()
        };
        assert!(refused(&[]));
        assert!(refused(&["DISPLAY=:0"]));
        assert!(refused(&["XDG_CURRENT_DESKTOP=XFCE"]));
        assert!(refused(&["DISPLAY=:0", "XDG_CURRENT_DESKTOP=KDE"]));
        assert!(refused(&[
            "DISPLAY=:0",
            "XDG_CURRENT_DESKTOP=GNOME",
            "XDG_SESSION_TYPE=wayland"
        ]));
        assert!(parse_environment("").is_err());
        assert!(parse_environment(r#"{"type":"s","data":"DISPLAY=:0"}"#).is_err());
    }
}
