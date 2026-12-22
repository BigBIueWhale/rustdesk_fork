//! What only a Plasma desktop answers: whether it is about to end, and the resolution of its monitors on Wayland.
//! Plasma always brings `kscreen-doctor`.
//!
//! KWin stores every change, also for the next start. `display_service` takes it back at the end of the session, and `former` when
//! the session had none.

use super::{
    gnome_displays::{rearranged, Area},
    trusted_command_path, xrandr_command,
};
use former::{Formers, Timing};
use hbb_common::{anyhow::anyhow, bail, log, message_proto::Resolution, ResultType};
use serde_derive::Deserialize;
use std::{process::Command, sync::Mutex, time::Duration};

mod former;

const PROGRAM: [&str; 1] = ["/usr/bin/kscreen-doctor"];
/// `KScreen::Output::Rotation`: a quarter to the left or right, also mirrored.
const ON_ITS_SIDE: u32 = 1 << 1 | 1 << 3 | 1 << 5 | 1 << 7;

#[derive(Deserialize)]
struct Desktop {
    outputs: Vec<Output>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    name: String,
    enabled: bool,
    current_mode_id: String,
    modes: Vec<Mode>,
    pos: Point,
    #[serde(default, rename = "sizeMM")]
    size_mm: Size,
    scale: f64,
    rotation: u32,
    /// The output whose picture it shows too, or 0.
    #[serde(default)]
    replication_source: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mode {
    id: String,
    size: Size,
    refresh_rate: f64,
}

#[derive(Default, Deserialize)]
struct Size {
    width: i32,
    height: i32,
}

#[derive(Deserialize)]
struct Point {
    x: i32,
    y: i32,
}

impl Output {
    /// The kernel and GNOME write `HDMI-1` where KWin writes `HDMI-A-1`.
    fn is(&self, connector: &str) -> bool {
        self.name.replacen("HDMI-A", "HDMI", 1) == connector
    }

    fn mode(&self) -> ResultType<&Mode> {
        let mode = self.modes.iter().find(|mode| self.enabled && mode.id == self.current_mode_id);
        mode.ok_or_else(|| anyhow!("{} is switched off", self.name))
    }

    /// Of the upright picture, as the viewer knows it.
    fn size(&self, mode: &Mode) -> [i32; 2] {
        let Size { width, height } = mode.size;
        if self.rotation & ON_ITS_SIDE != 0 { [height, width] } else { [width, height] }
    }

    /// On the desktop, where a scaled monitor takes less room.
    fn area(&self, mode: &Mode) -> Area {
        let size = self.size(mode).map(|length| (f64::from(length) / self.scale.max(0.1)).round() as i32);
        Area { from: [self.pos.x, self.pos.y], size }
    }
}

/// Another account can be logged in with another desktop, so the bus of this one is asked.
fn ask(to: [&str; 3], method: &str, arguments: impl dbus::arg::AppendAll) -> bool {
    let answer = || -> Result<bool, dbus::Error> {
        let connection = dbus::blocking::Connection::new_session()?;
        let proxy = connection.with_proxy(to[0], to[1], Duration::from_secs(1));
        let (answer,): (bool,) = proxy.method_call(to[2], method, arguments)?;
        Ok(answer)
    };
    answer().unwrap_or(false)
}

pub(super) fn is_plasma() -> bool {
    let bus = ["org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus"];
    ask(bus, "NameHasOwner", ("org.kde.KWin",))
}

/// True from the wish to log out, restart or shut down until the end, or until somebody cancels it.
pub(super) fn is_ending() -> bool {
    let sessions = ["org.kde.ksmserver", "/KSMServer", "org.kde.KSMServerInterface"];
    // Asked on Plasma only: elsewhere D-Bus might start KDE's program for the answer.
    is_plasma() && ask(sessions, "isShuttingDown", ())
}

fn run(arguments: &[String]) -> ResultType<Vec<u8>> {
    let program = trusted_command_path(&PROGRAM).ok_or_else(|| anyhow!("{} is not installed", PROGRAM[0]))?;
    let mut command = Command::new(program);
    command.args(arguments).envs([("XDG_SESSION_TYPE", "wayland"), ("QT_QPA_PLATFORM", "wayland")]);
    let output = xrandr_command::run(command)?;
    if !output.status.success() {
        bail!("{} {arguments:?}: {}", PROGRAM[0], output.status);
    }
    Ok(output.stdout)
}

fn desktop() -> ResultType<Desktop> {
    Ok(serde_json::from_slice(&run(&["--json".to_owned()])?)?)
}

fn output<'a>(desktop: &'a Desktop, connector: &str) -> ResultType<&'a Output> {
    let found = desktop.outputs.iter().find(|output| output.is(connector));
    found.ok_or_else(|| anyhow!("Plasma knows no monitor {connector}"))
}

fn resolution([width, height]: [i32; 2]) -> Resolution {
    Resolution { width, height, ..Default::default() }
}

pub(super) fn resolutions(connector: &str) -> ResultType<Vec<Resolution>> {
    let desktop = desktop()?;
    let output = output(&desktop, connector)?;
    let mut sizes = Vec::new();
    for mode in &output.modes {
        let size = resolution(output.size(mode));
        if !sizes.contains(&size) {
            sizes.push(size);
        }
    }
    Ok(sizes)
}

pub(super) fn current_resolution(connector: &str) -> ResultType<Resolution> {
    let desktop = desktop()?;
    let output = output(&desktop, connector)?;
    Ok(resolution(output.size(output.mode()?)))
}

/// Whether what an earlier session has left behind was looked for, or a viewer of this process has changed something since.
static IS_RECOVERED: Mutex<bool> = Mutex::new(false);

pub(super) fn change_resolution(connector: &str, width: usize, height: usize) -> ResultType<()> {
    let mut is_recovered = IS_RECOVERED.lock().unwrap();
    *is_recovered = true;
    let desktop = desktop()?;
    let changed = output(&desktop, connector)?;
    let mut formers = Formers::load();
    let after = mode_for(changed, [width as i32, height as i32], formers.original(changed))?;
    change(&desktop, changed, after, &mut formers)
}

/// Gives a monitor back its own mode if the session that had changed it was cut off.
pub(super) fn recover_resolutions() {
    if !Formers::exist() {
        return;
    }
    // The server process can be there before KWin.
    if !(0..30).any(|_| is_plasma() || { std::thread::sleep(Duration::from_secs(1)); false }) {
        return;
    }
    let mut is_recovered = IS_RECOVERED.lock().unwrap();
    if std::mem::replace(&mut *is_recovered, true) {
        return;
    }
    let mut formers = Formers::load();
    let recover = |formers: &mut Formers| -> ResultType<()> {
        for (name, original) in formers.left_behind(&desktop()?) {
            // The one before may have moved it.
            let desktop = desktop()?;
            let changed = output(&desktop, &name.replacen("HDMI-A", "HDMI", 1))?;
            let own = changed.modes.iter().find(|mode| mode.timing() == original);
            change(&desktop, changed, own.ok_or_else(|| anyhow!("{name} has no mode {original:?} any more"))?, formers)?;
            log::info!("{name} has its own mode {original:?} again, after a session without an end");
        }
        Ok(())
    };
    if let Err(error) = recover(&mut formers) {
        log::error!("A resolution that a viewer has changed stays: {error}");
    }
    formers.store();
}

/// The way back is on the disk before KWin hears of the change.
fn change(desktop: &Desktop, changed: &Output, after: &Mode, formers: &mut Formers) -> ResultType<()> {
    let before = changed.mode()?.timing();
    let orders = orders(desktop, changed, after)?;
    formers.note(changed, before, after.timing());
    formers.store();
    let result = run(&orders);
    // It says that it was successful even if KWin has refused.
    let desktop = self::desktop()?;
    let now = desktop.outputs.iter().find(|output| output.name == changed.name);
    let now = now.ok_or_else(|| anyhow!("{} has gone", changed.name))?.mode()?.timing();
    formers.note(changed, before, now);
    formers.store();
    result?;
    if now != after.timing() {
        bail!("KWin did not take {:?} for {}", after.timing(), changed.name);
    }
    Ok(())
}

/// The refresh rate stays as near as possible, or is the original one again.
fn mode_for<'a>(output: &'a Output, wished: [i32; 2], original: Option<Timing>) -> ResultType<&'a Mode> {
    let fits = |mode: &&Mode| output.size(mode) == wished;
    if let Some(mode) = output.modes.iter().filter(fits).find(|mode| Some(mode.timing()) == original) {
        return Ok(mode);
    }
    let before = output.mode()?.timing();
    let away = |mode: &&Mode| (mode.timing()[2] - before[2]).abs();
    let mode = output.modes.iter().filter(fits).min_by_key(away);
    mode.ok_or_else(|| anyhow!("{} has no mode with {}x{}", output.name, wished[0], wished[1]))
}

/// Another mode for this monitor, and new places for those beside it.
fn orders(desktop: &Desktop, changed: &Output, after: &Mode) -> ResultType<Vec<String>> {
    if changed.replication_source != 0 {
        bail!("{} shows the same picture as another monitor, so both would have to change", changed.name);
    }
    let shown: Vec<_> = desktop.outputs.iter().filter(|output| output.mode().is_ok() && output.replication_source == 0).collect();
    let areas = shown.iter().map(|output| Ok(output.area(output.mode()?))).collect::<ResultType<Vec<_>>>()?;
    let place = shown.iter().position(|output| output.name == changed.name);
    let place = place.ok_or_else(|| anyhow!("{} is not part of the desktop", changed.name))?;
    let new = rearranged(&areas, place, changed.area(after).size);

    let mut orders = vec![format!("output.{}.mode.{}", changed.name, after.id)];
    for ((output, before), after) in shown.iter().zip(&areas).zip(&new) {
        if before.from != after.from {
            orders.push(format!("output.{}.position.{},{}", output.name, after.from[0], after.from[1]));
        }
    }
    Ok(orders)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fine monitor at 200 %, and an ordinary one on its side to its right.
    pub(super) const TEXT: &str = r#"{"features": 1, "outputs": [
        {"id": 1, "name": "DP-1", "enabled": true, "connected": true, "currentModeId": "1", "pos": {"x": 0, "y": 0}, "scale": 2,
         "rotation": 1, "replicationSource": 0, "modes": [
            {"id": "1", "name": "3840x2160@60", "refreshRate": 59.997, "size": {"width": 3840, "height": 2160}},
            {"id": "2", "name": "2560x1440@144", "refreshRate": 144.0, "size": {"width": 2560, "height": 1440}},
            {"id": "3", "name": "2560x1440@60", "refreshRate": 59.95, "size": {"width": 2560, "height": 1440}}]},
        {"id": 2, "name": "HDMI-A-1", "enabled": true, "connected": true, "currentModeId": "1", "pos": {"x": 1920, "y": 0}, "scale": 1.0,
         "rotation": 8, "modes": [
            {"id": "1", "name": "1920x1080@60", "refreshRate": 60, "size": {"width": 1920, "height": 1080}},
            {"id": "2", "name": "1280x720@60", "refreshRate": 60, "size": {"width": 1280, "height": 720}}]},
        {"id": 3, "name": "DP-2", "enabled": false, "connected": true, "currentModeId": "", "pos": {"x": 0, "y": 0}, "scale": 1,
         "rotation": 1, "modes": []}]}"#;

    #[test]
    fn another_mode_moves_the_monitor_beside_it() {
        let desktop: Desktop = serde_json::from_str(TEXT).unwrap();
        let orders = |connector, size, original| {
            let changed = output(&desktop, connector)?;
            orders(&desktop, changed, mode_for(changed, size, original)?)
        };
        assert_eq!(orders("DP-1", [2560, 1440], None).unwrap(), ["output.DP-1.mode.3", "output.HDMI-A-1.position.1280,0"]);
        let own = Some([2560, 1440, 144_000]);
        assert_eq!(orders("DP-1", [2560, 1440], own).unwrap()[0], "output.DP-1.mode.2", "the refresh rate from before");
        // It is asked for as the viewer sees it.
        assert_eq!(orders("HDMI-1", [720, 1280], None).unwrap(), ["output.HDMI-A-1.mode.2"]);
        for (connector, size) in [("HDMI-1", [1280, 720]), ("DP-2", [1280, 720]), ("DP-9", [1280, 720])] {
            assert!(orders(connector, size, None).is_err());
        }
    }
}
