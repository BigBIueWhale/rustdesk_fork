//! What only a Plasma desktop answers: whether it is about to end, and the resolution of its monitors on Wayland.
//! Plasma always brings `kscreen-doctor`.
//!
//! KWin stores every change, also for the next start. `display_service` takes it back at the end of the session.

use super::{
    gnome_displays::{rearranged, Area},
    trusted_command_path, xrandr_command,
};
use hbb_common::{anyhow::anyhow, bail, message_proto::Resolution, ResultType};
use serde_derive::Deserialize;
use std::{process::Command, time::Duration};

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

#[derive(Deserialize)]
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

pub(super) fn change_resolution(connector: &str, width: usize, height: usize) -> ResultType<()> {
    let wished = [width as i32, height as i32];
    run(&orders(&desktop()?, connector, wished)?)?;
    // It says that it was successful even if KWin has refused.
    let now = current_resolution(connector)?;
    if now != resolution(wished) {
        bail!("KWin did not take {width}x{height} for {connector}");
    }
    Ok(())
}

/// Another mode for this monitor, and new places for those beside it.
fn orders(desktop: &Desktop, connector: &str, wished: [i32; 2]) -> ResultType<Vec<String>> {
    let changed = output(desktop, connector)?;
    let before = changed.mode()?;
    if changed.replication_source != 0 {
        bail!("{connector} shows the same picture as another monitor, so both would have to change");
    }
    // The refresh rate stays as near as possible.
    let away = |mode: &&Mode| ((mode.refresh_rate - before.refresh_rate).abs() * 1000.0) as i64;
    let after = changed.modes.iter().filter(|mode| changed.size(mode) == wished).min_by_key(away);
    let after = after.ok_or_else(|| anyhow!("{connector} has no mode with {}x{}", wished[0], wished[1]))?;

    let shown: Vec<_> = desktop.outputs.iter().filter(|output| output.mode().is_ok() && output.replication_source == 0).collect();
    let areas = shown.iter().map(|output| Ok(output.area(output.mode()?))).collect::<ResultType<Vec<_>>>()?;
    let place = shown.iter().position(|output| output.name == changed.name);
    let place = place.ok_or_else(|| anyhow!("{connector} is not part of the desktop"))?;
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
    const TEXT: &str = r#"{"features": 1, "outputs": [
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
        let orders = |connector, size| orders(&desktop, connector, size).unwrap();
        assert_eq!(orders("DP-1", [2560, 1440]), ["output.DP-1.mode.3", "output.HDMI-A-1.position.1280,0"]);
        // It is asked for as the viewer sees it.
        assert_eq!(orders("HDMI-1", [720, 1280]), ["output.HDMI-A-1.mode.2"]);
        assert!(super::orders(&desktop, "HDMI-1", [1280, 720]).is_err());
        assert!(super::orders(&desktop, "DP-2", [1280, 720]).is_err());
        assert!(super::orders(&desktop, "DP-9", [1280, 720]).is_err());
    }
}
