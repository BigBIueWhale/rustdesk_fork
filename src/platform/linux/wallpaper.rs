//! Hides the desktop picture of the controlled session and puts it back exactly.
//!
//! Only the picture *style* changes: `picture-options` on the GNOME family, where one key governs
//! the light and the dark picture, and `image-style` of every monitor and workspace on Xfce. Each
//! desktop defines a "none" style for this. Picture paths are never written, so a picture that the
//! user or a slideshow selects meanwhile simply stays selected.
//!
//! A setting is restored only while it still holds the style written here. The original styles are
//! made durable before the first change and forgotten only after they are verified again, so a
//! crash, a kill or a lost session bus leaves a record that the next attempt completes.
//!
//! The settings tools run as the session user from fixed root-owned paths, with only the variables
//! that locate that session's settings. Their libraries parse user-controlled files and session-bus
//! traffic, and therefore stay outside the server process, which holds service-owned credentials.

use super::{
    local_x_display_names_share_server, observe_desktop_processes, proc_environ_value,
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
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

const GNOME_SCHEMA: &str = "org.gnome.desktop.background";
const GNOME_STYLE: &str = "picture-options";
const XFCE_CHANNEL: &str = "--channel=xfce4-desktop";
const DESKTOP_NAMES: &str = "XDG_CURRENT_DESKTOP";
/// Everything that selects which settings store a desktop process of the session uses.
const SESSION_VARIABLES: [&str; 10] = [
    DESKTOP_NAMES,
    "HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "DCONF_PROFILE",
    "GSETTINGS_BACKEND",
];
/// No further tool starts after this; one that is already running has the runner's own deadline.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_CHANGES: usize = 128;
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

    /// Selects the changes that are still in effect. Any other current value is the user's.
    fn plan_restore<'a>(self, changes: &'a [Change], current: &Styles) -> Vec<&'a Change> {
        changes
            .iter()
            .filter(|change| self.is_hidden(current, &change.setting))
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

fn session_variables(read: impl Fn(&str) -> Option<String>) -> Variables {
    SESSION_VARIABLES
        .into_iter()
        .filter_map(|name| {
            let value = read(name).filter(|value| !value.is_empty())?;
            Some((name, value))
        })
        .collect()
}

fn session_backend(variables: &Variables) -> Option<Option<Backend>> {
    variables
        .iter()
        .find(|(name, _)| *name == DESKTOP_NAMES)
        .map(|(_, names)| Backend::from_names(names))
}

/// Picks the first process on `display` that names its desktop. All of them must agree.
fn select_session<'a>(
    environs: impl Iterator<Item = &'a [u8]>,
    display: &str,
) -> ResultType<Variables> {
    let mut selected: Option<Variables> = None;
    for environ in environs {
        let shares_display = proc_environ_value(environ, "DISPLAY").map_or(false, |observed| {
            local_x_display_names_share_server(&observed, display)
        });
        if !shares_display {
            continue;
        }
        let variables = session_variables(|name| proc_environ_value(environ, name));
        let Some(backend) = session_backend(&variables) else {
            continue;
        };
        match &selected {
            Some(selected) if session_backend(selected) != Some(backend) => {
                bail!("the desktop processes on {display} name different desktops")
            }
            Some(_) => {}
            None => selected = Some(variables),
        }
    }
    selected.ok_or_else(|| anyhow!("no desktop process on {display} names its desktop"))
}

/// The settings store of the desktop session on this process's display.
struct Session {
    backend: Backend,
    tool: PathBuf,
    variables: Variables,
}

impl Session {
    fn current() -> ResultType<Self> {
        let uid = unsafe { libc::geteuid() };
        if uid == 0 {
            bail!("a root process does not change desktop settings");
        }
        // The service starts its server without the session's desktop variables; the settings UI
        // and a server started inside the session already have them.
        let mut variables = session_variables(|name| std::env::var(name).ok());
        if session_backend(&variables).is_none() {
            let display = std::env::var("DISPLAY")
                .map_err(|_| anyhow!("no X11 display identifies the desktop session"))?;
            let snapshot =
                observe_desktop_processes(&uid.to_string()).map_err(|error| anyhow!("{error}"))?;
            variables = select_session(
                snapshot
                    .environments
                    .iter()
                    .map(|process| process.environ.as_slice()),
                &display,
            )?;
        }
        let backend = session_backend(&variables)
            .flatten()
            .ok_or_else(|| anyhow!("hiding the background is not supported on this desktop"))?;
        let tool = trusted_command_path(backend.tool_paths()).ok_or_else(|| {
            anyhow!(
                "{} was not found at a trusted fixed path",
                backend.tool_paths()[0]
            )
        })?;
        Ok(Self {
            backend,
            tool,
            variables,
        })
    }

    fn run(&self, arguments: Vec<String>, deadline: Instant) -> ResultType<String> {
        let tool = self.tool.display();
        if Instant::now() >= deadline {
            bail!("{tool} was not started: the background operation exceeded its deadline");
        }
        let mut command = Command::new(&self.tool);
        command
            .args(arguments)
            .current_dir("/")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .envs(self.variables.iter().map(|(name, value)| (name, value)));
        configure_command_close_nonstdio_on_exec(&mut command)?;
        // The shared runner words its errors for xrandr, so only the kind is reported.
        let output = xrandr_command::run(command)
            .map_err(|error| anyhow!("{tool} did not complete: {}", error.kind()))?;
        if !output.status.success() {
            bail!("{tool} failed: {}", output.status);
        }
        // Picture paths need not be UTF-8; the settings and styles parsed here are ASCII.
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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

    fn restore(&self, changes: &[Change]) -> ResultType<()> {
        let deadline = Instant::now() + OPERATION_TIMEOUT;
        let current = self.read(deadline)?;
        let pending = self.backend.plan_restore(changes, &current);
        if pending.is_empty() {
            return Ok(());
        }
        // One failure must not keep the other backgrounds hidden; the final read decides.
        let mut failure = None;
        for change in pending {
            let arguments =
                self.backend
                    .write_arguments(&change.setting, change.original.as_deref(), false);
            if let Err(error) = self.run(arguments, deadline) {
                failure = Some(error);
            }
        }
        let current = self.read(deadline)?;
        let hidden = self.backend.plan_restore(changes, &current).len();
        if hidden != 0 {
            let cause = failure.map_or_else(String::new, |error| format!(": {error}"));
            bail!("{hidden} background setting(s) are still hidden{cause}");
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

    fn lock(backend: Backend) -> ResultType<Self> {
        let path = Self::path(backend)?;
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
            .open(&path)?;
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
    fn recover(&mut self, session: &Session) -> ResultType<()> {
        let bytes = self.load()?;
        if bytes.is_empty() {
            return Ok(());
        }
        match session.backend.parse_record(&bytes) {
            Some(changes) => {
                session.restore(&changes)?;
                log::info!("Restored the background after an interrupted session");
            }
            // Settings change only after the whole record is durable, so none changed here.
            None => log::warn!("Discarded an incomplete background record"),
        }
        self.clear()
    }
}

pub struct WallPaperRemover {
    session: Session,
    record: Record,
    changes: Vec<Change>,
}

impl WallPaperRemover {
    pub fn new() -> ResultType<Self> {
        let session = Session::current()?;
        let mut record = Record::lock(session.backend)?;
        record.recover(&session)?;
        let styles = session.read(Instant::now() + OPERATION_TIMEOUT)?;
        let changes = session.backend.plan_hide(styles)?;
        if changes.is_empty() {
            bail!("the desktop shows no background picture");
        }
        if changes.len() > MAX_CHANGES {
            bail!(
                "the desktop has too many background settings: {}",
                changes.len()
            );
        }
        record.store(&changes)?;
        // From here on every exit drops the remover, which restores whatever was hidden.
        let remover = Self {
            session,
            record,
            changes,
        };
        remover.session.hide(&remover.changes)?;
        log::info!(
            "Hid the desktop background: {} setting(s)",
            remover.changes.len()
        );
        Ok(remover)
    }

    /// Restores a background that a crashed or killed process left hidden.
    pub fn recover() -> ResultType<()> {
        if !Backend::ALL.into_iter().any(Record::exists) {
            return Ok(());
        }
        let session = Session::current()?;
        Record::lock(session.backend)?.recover(&session)
    }

    /// Restores the background and returns the outcome without logging it.
    pub fn restore(mut self) -> ResultType<()> {
        self.finish()
    }

    /// Runs once: a failed restoration is retried from the record, not by this owner.
    fn finish(&mut self) -> ResultType<()> {
        let changes = std::mem::take(&mut self.changes);
        if changes.is_empty() {
            return Ok(());
        }
        self.session.restore(&changes)?;
        self.record.clear()
    }

    pub fn support() -> bool {
        Session::current()
            .and_then(|session| session.read(Instant::now() + OPERATION_TIMEOUT))
            .map_or(false, |styles| !styles.is_empty())
    }
}

impl Drop for WallPaperRemover {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            log::error!("The desktop background stays recorded for a later restoration: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn restore_touches_only_settings_that_are_still_hidden() {
        let changes = xfce_changes();
        let mut current: Styles = changes
            .iter()
            .map(|change| (change.setting.clone(), Some("0".to_owned())))
            .collect();
        assert_eq!(Backend::Xfce.plan_restore(&changes, &current).len(), 3);

        // The user chose another style for one background and removed the next one.
        current.insert(changes[0].setting.clone(), Some("1".to_owned()));
        current.remove(&changes[1].setting);
        assert_eq!(
            Backend::Xfce.plan_restore(&changes, &current),
            [&changes[2]]
        );

        current.insert(changes[2].setting.clone(), None);
        assert!(Backend::Xfce.plan_restore(&changes, &current).is_empty());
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
        for foreign in [
            change(
                "/backdrop/screen0/monitor0/workspace0/last-image",
                Some("5"),
            ),
            change(
                "/backdrop/screen0/monitor0/workspace0/image-style",
                Some("0"),
            ),
            change(
                "/backdrop/screen0/monitor0/workspace0/image-style",
                Some("--reset"),
            ),
        ] {
            let bytes = serde_json::to_vec(&[foreign]).unwrap();
            assert_eq!(Backend::Xfce.parse_record(&bytes), None);
        }
    }

    #[test]
    fn session_comes_from_processes_on_the_same_display() {
        let other = b"DISPLAY=:1\0XDG_CURRENT_DESKTOP=KDE\0".as_slice();
        let unnamed = b"DISPLAY=:0\0HOME=/home/u\0".as_slice();
        let panel = b"DISPLAY=:0.0\0XDG_CURRENT_DESKTOP=XFCE\0LD_PRELOAD=/x\0\
            DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\0"
            .as_slice();
        let gnome = b"DISPLAY=:0\0XDG_CURRENT_DESKTOP=ubuntu:GNOME\0".as_slice();

        let selected = select_session([other, unnamed, panel].into_iter(), ":0").unwrap();
        assert_eq!(
            selected,
            [
                (DESKTOP_NAMES, "XFCE".to_owned()),
                (
                    "DBUS_SESSION_BUS_ADDRESS",
                    "unix:path=/run/user/1000/bus".to_owned()
                ),
            ]
        );
        assert!(select_session([panel, gnome].into_iter(), ":0").is_err());
        assert!(select_session([other, unnamed].into_iter(), ":0").is_err());
    }
}
