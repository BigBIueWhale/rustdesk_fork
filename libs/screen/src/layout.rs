//! Between our desktop, which consists of pixels, and that of the compositor.

/// A monitor on both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub id: u32,
    pub origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    /// For the compositor: x, y, width, height.
    pub logical: [f64; 4],
}

/// Where a point of our desktop is for the pointer device, which has 0 to 65535 over the whole desktop.
/// A point beside all monitors goes to the nearest one.
pub fn pointer_position(areas: &[Area], x: i32, y: i32) -> Option<(u32, u32)> {
    let away = |value: i32, from: i32, length: u32| {
        let (value, from) = (i64::from(value), i64::from(from));
        (from - value)
            .max(value - (from + i64::from(length) - 1))
            .max(0)
    };
    let nearest =
        |area: &&Area| away(x, area.origin.0, area.width) + away(y, area.origin.1, area.height);
    let area = areas.iter().min_by_key(nearest)?;
    let on_desktop = |value: i32, from: i32, length: u32, axis: usize| {
        let pixel = (i64::from(value) - i64::from(from)).clamp(0, i64::from(length) - 1);
        // Its middle.
        let logical =
            area.logical[axis] + (pixel as f64 + 0.5) / f64::from(length) * area.logical[axis + 2];
        let begin = areas
            .iter()
            .map(|area| area.logical[axis])
            .fold(f64::MAX, f64::min);
        let end = areas
            .iter()
            .map(|area| area.logical[axis] + area.logical[axis + 2])
            .fold(f64::MIN, f64::max);
        ((logical - begin) / (end - begin) * 65536.0).clamp(0.0, 65535.0) as u32
    };
    Some((
        on_desktop(x, area.origin.0, area.width, 0),
        on_desktop(y, area.origin.1, area.height, 1),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_reaches_its_monitor() {
        // A fine monitor at 200 %, and an ordinary one to its right.
        let area = |id, x, width, height, left| Area {
            id,
            origin: (x, 0),
            width,
            height,
            logical: [left, 0.0, 1920.0, 1080.0],
        };
        let areas = [
            area(1, 0, 3840, 2160, 0.0),
            area(2, 3840, 1920, 1080, 1920.0),
        ];
        // What the compositor makes of it, on its desktop with a width of 3840.
        let across = |x| pointer_position(&areas, x, 0).unwrap().0 * 3840 / 65536;
        assert_eq!(
            [0, 1, 2, 3839, 3840, 3841, 5759].map(across),
            [0, 0, 1, 1919, 1920, 1921, 3839]
        );
        assert_eq!(across(i32::MAX), 3839);
        assert_eq!(
            pointer_position(&areas, 10, i32::MIN),
            pointer_position(&areas, 10, 0)
        );
        assert_eq!(pointer_position(&[], 1, 1), None);
    }
}
