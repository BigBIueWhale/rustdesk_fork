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

/// What a change needs of KWin. In the tests it refuses, hangs and dies.
trait Kwin {
    fn desktop(&self) -> ResultType<Desktop>;
    fn order(&self, orders: &[String]) -> ResultType<()>;
}

struct KscreenDoctor;

impl Kwin for KscreenDoctor {
    fn desktop(&self) -> ResultType<Desktop> {
        desktop()
    }

    fn order(&self, orders: &[String]) -> ResultType<()> {
        run(orders).map(drop)
    }
}

/// Whether what an earlier session has left behind was looked for, or a viewer of this process wants a mode. The end of its
/// session gives the monitor its own one back then.
static IS_RECOVERED: Mutex<bool> = Mutex::new(false);

pub(super) fn change_resolution(connector: &str, width: usize, height: usize) -> ResultType<()> {
    let mut is_recovered = IS_RECOVERED.lock().unwrap();
    *is_recovered = true;
    change_size(&KscreenDoctor, &mut Formers::load()?, connector, [width as i32, height as i32])
}

/// The resolution that this monitor has without viewers. After a session that was cut off, it can still have another one.
pub(super) fn own_resolution(connector: &str) -> ResultType<Resolution> {
    let mut is_recovered = IS_RECOVERED.lock().unwrap();
    let own = own_size(&KscreenDoctor, &mut Formers::load()?, connector)?;
    *is_recovered = true;
    Ok(resolution(own))
}

fn own_size(kwin: &impl Kwin, formers: &mut Formers, connector: &str) -> ResultType<[i32; 2]> {
    let desktop = kwin.desktop()?;
    let output = output(&desktop, connector)?;
    let now = output.mode()?;
    let original = formers.original(output, now.timing());
    let own = output.modes.iter().find(|mode| Some(mode.timing()) == original);
    Ok(output.size(own.unwrap_or(now)))
}

/// Gives a monitor back its own mode if the session that had changed it was cut off.
pub(super) fn recover_resolutions() {
    if !Formers::exist() {
        return;
    }
    // The server process can be there before KWin, and that has much to do at first.
    for _ in 0..30 {
        std::thread::sleep(Duration::from_secs(1));
        if !is_plasma() {
            continue;
        }
        let mut is_recovered = IS_RECOVERED.lock().unwrap();
        if *is_recovered {
            return;
        }
        match Formers::load().and_then(|mut formers| recover(&KscreenDoctor, &mut formers)) {
            Ok(()) => {
                *is_recovered = true;
                return;
            }
            Err(error) => log::error!("A resolution that a viewer has changed is still there: {error}"),
        }
    }
}

fn recover(kwin: &impl Kwin, formers: &mut Formers) -> ResultType<()> {
    for (name, original) in formers.left_behind(&kwin.desktop()?) {
        // The one before may have moved it.
        let desktop = kwin.desktop()?;
        let changed = desktop.outputs.iter().find(|output| output.name == name).ok_or_else(|| anyhow!("{name} has gone"))?;
        let own = changed.modes.iter().find(|mode| mode.timing() == original);
        change(kwin, &desktop, changed, own.ok_or_else(|| anyhow!("{name} has no mode {original:?}"))?, formers)?;
        log::info!("{name} has its own mode {original:?} again, after a session without an end");
    }
    Ok(())
}

fn change_size(kwin: &impl Kwin, formers: &mut Formers, connector: &str, wished: [i32; 2]) -> ResultType<()> {
    let desktop = kwin.desktop()?;
    let changed = output(&desktop, connector)?;
    let original = formers.original(changed, changed.mode()?.timing());
    change(kwin, &desktop, changed, mode_for(changed, wished, original)?, formers)
}

/// The way back is on the disk before KWin hears of the change, and stays there until KWin has confirmed it.
fn change(kwin: &impl Kwin, desktop: &Desktop, changed: &Output, after: &Mode, formers: &mut Formers) -> ResultType<()> {
    let next = after.timing();
    let orders = orders(desktop, changed, after)?;
    formers.begin(changed, changed.mode()?.timing(), next);
    let result = kwin.order(&orders);
    // `kscreen-doctor` says that it was successful even if KWin has refused.
    let desktop = kwin.desktop()?;
    let now = desktop.outputs.iter().find(|output| output.name == changed.name);
    if now.ok_or_else(|| anyhow!("{} has gone", changed.name))?.mode()?.timing() != next {
        result?;
        bail!("KWin did not take {next:?} for {}", changed.name);
    }
    formers.confirm(changed, next);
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

    #[derive(Clone, Copy, PartialEq)]
    enum Mood {
        Obeys,
        Refuses,
        /// It ends when it has heard of the change, before or after it was made.
        Dies { is_done: bool },
    }

    /// The first monitor of `TEXT`, and what KWin has in its settings.
    struct FakeKwin {
        mode: std::cell::Cell<char>,
        mood: std::cell::Cell<Mood>,
        text: String,
    }

    impl Kwin for FakeKwin {
        fn desktop(&self) -> ResultType<Desktop> {
            if matches!(self.mood.get(), Mood::Dies { .. }) {
                bail!("there is no KWin");
            }
            let mode = format!(r#""currentModeId": "{}""#, self.mode.get());
            Ok(serde_json::from_str(&self.text.replacen(r#""currentModeId": "1""#, &mode, 1)).unwrap())
        }

        fn order(&self, orders: &[String]) -> ResultType<()> {
            if matches!(self.mood.get(), Mood::Obeys | Mood::Dies { is_done: true }) {
                self.mode.set(orders[0].strip_prefix("output.DP-1.mode.").unwrap().parse().unwrap());
            }
            Ok(())
        }
    }

    struct Computer {
        kwin: FakeKwin,
        path: std::path::PathBuf,
    }

    const OWN: [i32; 2] = [3840, 2160];
    const VIEWER: [i32; 2] = [2560, 1440];
    const SMALL: [i32; 2] = [1920, 1080];

    impl Computer {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("former-{}-{name}", std::process::id())).join("former.json");
            // A third size, to change from one to another.
            let small = r#"{"id": "4", "name": "1920x1080@60", "refreshRate": 60, "size": {"width": 1920, "height": 1080}}, {"id": "2""#;
            let text = TEXT.replacen(r#"{"id": "2""#, small, 1);
            Self { kwin: FakeKwin { mode: '1'.into(), mood: Mood::Obeys.into(), text }, path }
        }

        fn change(&self, mood: Mood, size: [i32; 2]) -> bool {
            // `desktop` still answers before the order.
            let kwin = Late { kwin: &self.kwin, mood };
            let result = change_size(&kwin, &mut Formers::at(self.path.clone()), "DP-1", size);
            self.kwin.mood.set(Mood::Obeys);
            result.is_ok()
        }

        /// The next start of the computer, and the mode after it.
        fn restart(&self) -> char {
            recover(&self.kwin, &mut Formers::at(self.path.clone())).unwrap();
            self.kwin.mode.get()
        }

        fn is_forgotten(&self) -> bool {
            !self.path.exists()
        }
    }

    impl Drop for Computer {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
        }
    }

    /// The mood comes with the order.
    struct Late<'a> {
        kwin: &'a FakeKwin,
        mood: Mood,
    }

    impl Kwin for Late<'_> {
        fn desktop(&self) -> ResultType<Desktop> {
            self.kwin.desktop()
        }

        fn order(&self, orders: &[String]) -> ResultType<()> {
            self.kwin.mood.set(self.mood);
            self.kwin.order(orders)
        }
    }

    #[test]
    fn a_monitor_gets_its_own_mode_back_wherever_the_session_was_cut_off() {
        for is_done in [false, true] {
            let dies = Mood::Dies { is_done };
            let computer = Computer::new(&format!("cut-{is_done}"));
            // At the first change.
            assert!(!computer.change(dies, VIEWER));
            assert_eq!(computer.restart(), '1');
            assert!(computer.is_forgotten());
            // At the second one, and on the way back.
            for cut in [SMALL, OWN] {
                assert!(computer.change(Mood::Obeys, VIEWER));
                assert!(!computer.change(dies, cut));
                assert_eq!(computer.restart(), '1', "cut off on the way to {cut:?}, done: {is_done}");
                assert!(computer.is_forgotten());
            }
            // Between two changes.
            assert!(computer.change(Mood::Obeys, VIEWER));
            assert_eq!(computer.restart(), '1');
            // And while the next start puts it back.
            assert!(computer.change(Mood::Obeys, VIEWER));
            let kwin = Late { kwin: &computer.kwin, mood: dies };
            assert!(recover(&kwin, &mut Formers::at(computer.path.clone())).is_err());
            computer.kwin.mood.set(Mood::Obeys);
            assert_eq!(computer.restart(), '1');
            assert!(computer.is_forgotten());
        }
    }

    #[test]
    fn a_way_back_that_fails_once_is_not_turned_round() {
        let computer = Computer::new("fails");
        assert!(computer.change(Mood::Obeys, VIEWER));
        assert!(!computer.change(Mood::Refuses, OWN));
        assert!(!computer.is_forgotten());
        assert!(computer.change(Mood::Obeys, OWN));
        assert_eq!(computer.kwin.mode.get(), '1');
        assert!(computer.is_forgotten());
        assert_eq!(computer.restart(), '1');

        assert!(computer.change(Mood::Obeys, VIEWER));
        assert!(!computer.change(Mood::Refuses, OWN));
        assert_eq!(computer.restart(), '1');
    }

    #[test]
    fn a_viewer_that_is_back_before_the_recovery_does_not_make_its_mode_the_own_one() {
        let computer = Computer::new("back");
        let own = || own_size(&computer.kwin, &mut Formers::at(computer.path.clone()), "DP-1").unwrap();
        assert_eq!(own(), OWN);
        assert!(computer.change(Mood::Obeys, VIEWER));
        // The computer starts again. The viewer asks for the same mode or for another one, and its session ends in order.
        for size in [VIEWER, SMALL] {
            let back = own();
            assert_eq!(back, OWN);
            assert!(computer.change(Mood::Obeys, size));
            assert_eq!(own(), OWN);
            assert!(computer.change(Mood::Obeys, back));
            assert_eq!(computer.kwin.mode.get(), '1');
            assert!(computer.is_forgotten());
            assert!(computer.change(Mood::Obeys, VIEWER));
        }
        // As the viewer sees it, for a monitor on its side.
        assert_eq!(own_size(&computer.kwin, &mut Formers::at(computer.path.clone()), "HDMI-1").unwrap(), [1080, 1920]);
    }

    #[test]
    fn the_choice_of_somebody_at_the_computer_stays() {
        let computer = Computer::new("choice");
        assert!(computer.change(Mood::Obeys, VIEWER));
        computer.kwin.mode.set('4');
        assert_eq!(computer.restart(), '4');
        assert!(computer.is_forgotten());

        assert!(computer.change(Mood::Obeys, VIEWER));
        computer.kwin.mode.set('1');
        // The next viewer comes without a restart between, so 1 is the way back.
        assert!(computer.change(Mood::Obeys, SMALL));
        assert_eq!(computer.restart(), '1');
    }

    #[test]
    fn it_is_the_same_monitor_in_another_order_and_not_another_one_at_its_socket() {
        let mut computer = Computer::new("order");
        assert!(computer.change(Mood::Obeys, VIEWER));
        let given = computer.kwin.mode.get();
        let text = computer.kwin.text.clone();
        // Another monitor, which can do more, came up in that very mode.
        let more = r#""modes": [{"id": "9", "name": "", "refreshRate": 30, "size": {"width": 640, "height": 480}},"#;
        computer.kwin.text = text.replacen(r#""modes": ["#, more, 1);
        assert_eq!(computer.restart(), given);
        assert!(!computer.is_forgotten());

        // The first one is back. KWin names its modes in another order, and one of them twice.
        let mut desktop: serde_json::Value = serde_json::from_str(&text).unwrap();
        let modes = desktop["outputs"][0]["modes"].as_array_mut().unwrap();
        modes.reverse();
        let twice = modes[0].clone();
        modes.push(twice);
        let modes = serde_json::to_string(modes).unwrap();
        let (begin, rest) = text.split_once(r#""modes": ["#).unwrap();
        computer.kwin.text = format!(r#"{begin}"modes": {modes}}}{}"#, rest.split_once("]}").unwrap().1);
        assert_eq!(computer.restart(), '1');
        assert!(computer.is_forgotten());
    }
}
