//! A turned monitor shows a turned picture, and the viewer needs it upright.

/// `wl_output.transform`: quarters counter-clockwise, and 4 more if left and right are exchanged before.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn(pub u32);

impl Turn {
    pub fn is_upright(self) -> bool {
        self.0 == 0
    }

    /// The size of the upright picture for that of the monitor, and the other way round.
    pub fn size<T>(self, (width, height): (T, T)) -> (T, T) {
        if self.0 & 1 == 0 { (width, height) } else { (height, width) }
    }

    /// Where a point of the upright picture with this size is on the monitor.
    pub fn on_monitor(self, (x, y): (i32, i32), (width, height): (i32, i32)) -> (i32, i32) {
        let x = if self.0 & 4 == 0 { x } else { width - 1 - x };
        match self.0 & 3 {
            0 => (x, y),
            1 => (y, width - 1 - x),
            2 => (width - 1 - x, height - 1 - y),
            _ => (height - 1 - y, x),
        }
    }

    /// The other direction. `size` is still that of the upright picture.
    pub fn upright(self, (column, row): (i32, i32), (width, height): (i32, i32)) -> (i32, i32) {
        let (x, y) = match self.0 & 3 {
            0 => (column, row),
            1 => (width - 1 - row, column),
            2 => (width - 1 - column, height - 1 - row),
            _ => (row, height - 1 - column),
        };
        (if self.0 & 4 == 0 { x } else { width - 1 - x }, y)
    }

    /// Both have 4 bytes for each pixel, and `width` and `height` are those of the upright picture.
    pub fn picture(self, monitor: &[u8], upright: &mut [u8], (width, height): (usize, usize)) {
        let size = (width as i32, height as i32);
        let pitch = self.size((width, height)).0 as i32;
        // Along a row of the upright picture, the place on the monitor moves by the same step.
        let place = |x: usize, y: usize| {
            let (column, row) = self.on_monitor((x as i32, y as i32), size);
            (row * pitch + column) as isize * 4
        };
        for (y, target) in upright.chunks_exact_mut(width * 4).enumerate() {
            let mut from = place(0, y);
            let step = if width > 1 { place(1, y) - from } else { 0 };
            for pixel in target.chunks_exact_mut(4) {
                pixel.copy_from_slice(&monitor[from as usize..][..4]);
                from += step;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_turn_gives_the_upright_picture_back() {
        // 1 2 3
        // 4 5 6
        let upright: Vec<u8> = (1..=6).flat_map(|pixel| [pixel; 4]).collect();
        // What the monitor gets, from the text of the protocol: a quarter counter-clockwise, and so on.
        let monitors = [
            [1, 2, 3, 4, 5, 6],
            [3, 6, 2, 5, 1, 4],
            [6, 5, 4, 3, 2, 1],
            [4, 1, 5, 2, 6, 3],
            [3, 2, 1, 6, 5, 4],
            [1, 4, 2, 5, 3, 6],
            [4, 5, 6, 1, 2, 3],
            [6, 3, 5, 2, 4, 1],
        ];
        for (turn, monitor) in monitors.iter().enumerate() {
            let turn = Turn(turn as u32);
            let monitor: Vec<u8> = monitor.iter().flat_map(|&pixel| [pixel; 4]).collect();
            let mut result = vec![0; 24];
            turn.picture(&monitor, &mut result, (3, 2));
            assert_eq!(result, upright, "{turn:?}");
            for point in [(0, 0), (2, 0), (1, 1)] {
                assert_eq!(turn.upright(turn.on_monitor(point, (3, 2)), (3, 2)), point);
            }
        }
        assert_eq!(Turn(1).size((3, 2)), (2, 3));
    }
}
