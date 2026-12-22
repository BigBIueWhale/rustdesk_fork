//! The resolution of the monitors of a GNOME desktop on Wayland, over `org.gnome.Mutter.DisplayConfig`.
//!
//! A change is asked for as a temporary one: GNOME does not store it, and does not ask anybody at the
//! desk whether to keep it.

use dbus::arg::{prop_cast, PropMap};
use hbb_common::{anyhow::anyhow, bail, message_proto::Resolution, ResultType};
use std::time::Duration;

const NAME: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const TEMPORARY: u32 = 1;
const PHYSICAL_LAYOUT: u32 = 2;
/// A monitor needs some time for another mode.
const LIMIT: Duration = Duration::from_secs(10);

/// Connector, vendor, product, serial.
type Id = (String, String, String, String);
/// Id, width, height, refresh rate, preferred scale, supported scales.
type Mode = (String, i32, i32, f64, f64, Vec<f64>, PropMap);
type Monitor = (Id, Vec<Mode>, PropMap);
/// x, y, scale, transform, whether it is the main one, monitors.
type Logical = (i32, i32, f64, u32, bool, Vec<Id>, PropMap);
type State = (u32, Vec<Monitor>, Vec<Logical>, PropMap);
type Wanted = (i32, i32, f64, u32, bool, Vec<(String, String, PropMap)>);

fn has(properties: &PropMap, name: &str) -> bool {
    prop_cast::<bool>(properties, name).copied().unwrap_or(false)
}

fn call<A: dbus::arg::AppendAll, R: dbus::arg::ReadAll + 'static>(method: &str, arguments: A) -> ResultType<R> {
    let connection = dbus::blocking::Connection::new_session()?;
    Ok(connection.with_proxy(NAME, PATH, LIMIT).method_call(NAME, method, arguments)?)
}

fn state() -> ResultType<State> {
    call("GetCurrentState", ())
}

/// Whether the picture that the owner sees is as wide as the monitor is high.
fn is_on_its_side(state: &State, connector: &str) -> bool {
    let logical = state.2.iter().find(|logical| logical.5.iter().any(|id| id.0 == connector));
    logical.map_or(false, |logical| logical.3 % 2 == 1)
}

fn monitor<'a>(state: &'a State, connector: &str) -> ResultType<&'a Monitor> {
    let found = state.1.iter().find(|monitor| monitor.0 .0 == connector);
    found.ok_or_else(|| anyhow!("GNOME knows no monitor {connector}"))
}

fn current(monitor: &Monitor) -> Option<&Mode> {
    monitor.1.iter().find(|mode| has(&mode.6, "is-current"))
}

/// Of the upright picture, as the viewer knows it.
fn size(mode: &Mode, on_its_side: bool) -> Resolution {
    let (width, height) = if on_its_side { (mode.2, mode.1) } else { (mode.1, mode.2) };
    Resolution { width, height, ..Default::default() }
}

pub(super) fn resolutions(connector: &str) -> ResultType<Vec<Resolution>> {
    let state = state()?;
    let on_its_side = is_on_its_side(&state, connector);
    let mut sizes = Vec::new();
    for mode in &monitor(&state, connector)?.1 {
        let size = size(mode, on_its_side);
        if !sizes.contains(&size) {
            sizes.push(size);
        }
    }
    Ok(sizes)
}

pub(super) fn current_resolution(connector: &str) -> ResultType<Resolution> {
    let state = state()?;
    let mode = current(monitor(&state, connector)?).ok_or_else(|| anyhow!("{connector} is switched off"))?;
    Ok(size(mode, is_on_its_side(&state, connector)))
}

pub(super) fn change_resolution(connector: &str, width: usize, height: usize) -> ResultType<()> {
    let state = state()?;
    let wanted = with_resolution(&state, connector, (width as i32, height as i32))?;
    call("ApplyMonitorsConfig", (state.0, TEMPORARY, wanted, PropMap::new()))
}

/// How much room a monitor with this mode takes on the desktop.
fn room(mode: &Mode, scale: f64, on_its_side: bool, is_physical: bool) -> [i32; 2] {
    let size = size(mode, on_its_side);
    let scale = if is_physical { 1.0 } else { scale };
    [size.width, size.height].map(|length| (f64::from(length) / scale).round() as i32)
}

/// A monitor on the desktop: where it begins and how long it is, across and down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    pub(super) from: [i32; 2],
    pub(super) size: [i32; 2],
}

impl Area {
    fn to(&self, axis: usize) -> i32 {
        self.from[axis] + self.size[axis]
    }

    /// Whether they share a part of this axis, or at least touch there.
    fn meets(&self, other: &Area, axis: usize, touching: bool) -> bool {
        let shared = self.to(axis).min(other.to(axis)) - self.from[axis].max(other.from[axis]);
        shared > 0 || touching && shared == 0
    }
}

/// GNOME refuses gaps and overlaps.
fn is_accepted(areas: &[Area]) -> bool {
    let overlap = |a: &Area, b: &Area| a.meets(b, 0, false) && a.meets(b, 1, false);
    let beside = |a: &Area, b: &Area| {
        a.meets(b, 0, false) && a.meets(b, 1, true) || a.meets(b, 0, true) && a.meets(b, 1, false)
    };
    let others = |index: usize| areas.iter().enumerate().filter(move |(other, _)| *other != index).map(|(_, area)| area);
    areas.iter().enumerate().all(|(index, area)| {
        !others(index).any(|other| overlap(area, other)) && (areas.len() == 1 || others(index).any(|other| beside(area, other)))
    })
}

/// Where the monitors go when one gets another size. Each follows those that it stands beside.
pub(super) fn rearranged(areas: &[Area], changed: usize, size: [i32; 2]) -> Vec<Area> {
    let mut new = areas.to_vec();
    new[changed].size = size;
    for axis in [0, 1] {
        let mut order: Vec<usize> = (0..areas.len()).collect();
        order.sort_by_key(|&index| areas[index].from[axis]);
        for (position, &index) in order.iter().enumerate() {
            let area = &areas[index];
            let before = order[..position].iter().copied().filter(|&other| {
                areas[other].to(axis) <= area.from[axis] && areas[other].meets(area, 1 - axis, false)
            });
            let gap = |other: usize| area.from[axis] - areas[other].to(axis);
            let Some(nearest) = before.clone().map(gap).min() else { continue };
            let place = before.map(|other| new[other].to(axis) + if gap(other) == nearest { nearest } else { 0 }).max();
            new[index].from[axis] = place.unwrap_or(area.from[axis]);
        }
    }
    if !is_accepted(&new) {
        // In a row, which is always accepted.
        let mut order: Vec<usize> = (0..areas.len()).collect();
        order.sort_by_key(|&index| (areas[index].from[0], areas[index].from[1]));
        let mut next = 0;
        for index in order {
            new[index].from = [next, 0];
            next = new[index].to(0);
        }
    }
    new
}

/// The whole desktop as it is, with another mode for this monitor.
fn with_resolution(state: &State, connector: &str, wished: (i32, i32)) -> ResultType<Vec<Wanted>> {
    let is_physical = prop_cast::<u32>(&state.3, "layout-mode") == Some(&PHYSICAL_LAYOUT);
    let on_its_side = is_on_its_side(state, connector);
    let changed = monitor(state, connector)?;
    let before = current(changed).ok_or_else(|| anyhow!("{connector} is switched off"))?;
    let fits = |mode: &&Mode| {
        let size = size(mode, on_its_side);
        (size.width, size.height) == wished
    };
    // The refresh rate stays as near as possible.
    let badness = |mode: &&Mode| (has(&mode.6, "is-interlaced"), ((mode.3 - before.3).abs() * 1000.0) as i64);
    let after = changed.1.iter().filter(fits).min_by_key(badness);
    let after = after.ok_or_else(|| anyhow!("{connector} has no mode with {}x{}", wished.0, wished.1))?;

    let place = state.2.iter().position(|logical| logical.5.iter().any(|id| id.0 == connector));
    let place = place.ok_or_else(|| anyhow!("{connector} is not part of the desktop"))?;
    if state.2[place].5.len() > 1 {
        bail!("{connector} shows the same picture as another monitor, so both would have to change");
    }
    let mut areas = Vec::new();
    for logical in &state.2 {
        let first = logical.5.first().ok_or_else(|| anyhow!("a part of the desktop has no monitor"))?;
        let mode = current(monitor(state, &first.0)?).ok_or_else(|| anyhow!("{} has no mode", first.0))?;
        let size = room(mode, logical.2, logical.3 % 2 == 1, is_physical);
        areas.push(Area { from: [logical.0, logical.1], size });
    }
    // Not every size can have every scale.
    let away = |scale: &f64| ((scale - state.2[place].2).abs() * 1e6) as i64;
    let scale = after.5.iter().copied().min_by_key(away).unwrap_or(state.2[place].2);
    let areas = rearranged(&areas, place, room(after, scale, on_its_side, is_physical));

    let mut wanted = Vec::new();
    for (index, (logical, area)) in state.2.iter().zip(areas).enumerate() {
        let mut monitors = Vec::new();
        for id in &logical.5 {
            let mode = if index == place { Some(after) } else { current(monitor(state, &id.0)?) };
            let mode = mode.ok_or_else(|| anyhow!("{} has no mode", id.0))?;
            monitors.push((id.0.clone(), mode.0.clone(), PropMap::new()));
        }
        let scale = if index == place { scale } else { logical.2 };
        wanted.push((area.from[0], area.from[1], scale, logical.3, logical.4, monitors));
    }
    Ok(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::Variant;

    fn mode(width: i32, height: i32, refresh: f64, scales: &[f64], is_current: bool) -> Mode {
        let mut properties = PropMap::new();
        if is_current {
            properties.insert("is-current".to_owned(), Variant(Box::new(true)));
        }
        (format!("{width}x{height}@{refresh}"), width, height, refresh, 1.0, scales.to_vec(), properties)
    }

    fn id(name: &str) -> Id {
        (name.to_owned(), String::new(), String::new(), String::new())
    }

    /// A fine monitor at 200 %, an ordinary one to its right, and a third one on its side below.
    fn desktop() -> State {
        let fine = vec![
            mode(3840, 2160, 60.0, &[1.0, 2.0], true),
            mode(1920, 1080, 120.0, &[1.0, 1.25], false),
            mode(1920, 1080, 59.9, &[1.0, 1.25], false),
        ];
        let ordinary = || vec![mode(1920, 1080, 60.0, &[1.0], true), mode(1280, 720, 60.0, &[1.0], false)];
        let monitors = vec![
            (id("DP-1"), fine, PropMap::new()),
            (id("HDMI-1"), ordinary(), PropMap::new()),
            (id("HDMI-2"), ordinary(), PropMap::new()),
        ];
        let logical = vec![
            (0, 0, 2.0, 0, true, vec![id("DP-1")], PropMap::new()),
            (1920, 0, 1.0, 0, false, vec![id("HDMI-1")], PropMap::new()),
            (0, 1080, 1.0, 1, false, vec![id("HDMI-2")], PropMap::new()),
        ];
        (7, monitors, logical, PropMap::new())
    }

    fn places(wanted: &[Wanted]) -> Vec<(i32, i32, f64, String)> {
        wanted.iter().map(|logical| (logical.0, logical.1, logical.2, logical.5[0].1.clone())).collect()
    }

    #[test]
    fn the_others_move_so_that_no_gap_and_no_overlap_remains() {
        let state = desktop();
        // Without 200 % for that mode, the nearest scale. 1920 / 1.25 = 1536.
        let wanted = with_resolution(&state, "DP-1", (1920, 1080)).unwrap();
        assert_eq!(
            places(&wanted),
            [
                (0, 0, 1.25, "1920x1080@59.9".to_owned()),
                (1536, 0, 1.0, "1920x1080@60".to_owned()),
                (0, 864, 1.0, "1920x1080@60".to_owned()),
            ]
        );
        let wanted = with_resolution(&state, "HDMI-1", (1280, 720)).unwrap();
        assert_eq!(places(&wanted)[2], (0, 1080, 1.0, "1920x1080@60".to_owned()));
    }

    #[test]
    fn what_gnome_would_refuse_becomes_a_row() {
        let area = |x, y, width, height| Area { from: [x, y], size: [width, height] };
        // The lower one stands at the right end of a wide one, which becomes narrow.
        let areas = [area(0, 0, 3840, 1000), area(2000, 1000, 1000, 500)];
        assert!(is_accepted(&areas));
        assert_eq!(rearranged(&areas, 0, [1920, 1000]), [area(0, 0, 1920, 1000), area(1920, 0, 1000, 500)]);
        // Three in a row, and the middle one changes.
        let areas = [area(0, 0, 100, 100), area(100, 0, 100, 100), area(200, 0, 100, 100)];
        for width in [50, 100, 300] {
            let new = rearranged(&areas, 1, [width, 100]);
            assert_eq!((new[1].from, new[2].from), ([100, 0], [100 + width, 0]));
        }
        assert!(!is_accepted(&[area(0, 0, 10, 10), area(10, 10, 10, 10)]));
        assert!(!is_accepted(&[area(0, 0, 10, 10), area(9, 0, 10, 10)]));
    }

    #[test]
    fn a_monitor_on_its_side_is_asked_for_as_the_viewer_sees_it() {
        let state = desktop();
        let wanted = with_resolution(&state, "HDMI-2", (720, 1280)).unwrap();
        assert_eq!(places(&wanted)[2].3, "1280x720@60");
        assert!(with_resolution(&state, "HDMI-2", (1280, 720)).is_err());
        assert!(with_resolution(&state, "DP-9", (1280, 720)).is_err());
    }
}
