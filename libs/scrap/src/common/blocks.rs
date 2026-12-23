//! How coarse each part of the picture is that the viewer sees now. When the screen rests, only what is coarse is sent again, and
//! only as much of it at once as the line carries in a moment, so that a letter that is typed then does not wait behind it.

use super::{EncodeYuvFormat, Pixfmt};

/// The largest block of VP9, in pixels. Active maps count in macroblocks of 16.
const SIDE: usize = 64;
const MACROBLOCK: usize = 16;
/// Nobody sees a smaller difference between two quantizers.
const NEARLY: u8 = 4;
/// Of a block of small text that becomes sharp. A photo can take more, an empty area takes nearly nothing. What comes next is not known
/// before it is encoded, so the first part is small, and after an empty area the next one is not much larger.
const FIRST_BYTES: f32 = 1_000.0;
const LEAST_BYTES: f32 = 250.0;
/// Even noise with all colours stays far below the largest picture that a viewer takes (`MAX_NATIVE_VIDEO_BATCH_BYTES`).
const MOST_BLOCKS: usize = 1_000;

/// So long a block has not changed before it counts as resting, in the time of the pictures. Between two steps of a wheel, or two letters,
/// nothing rests.
const STILL_MS: i64 = 300;
/// Something so small that moves goes with a part, such as a letter or a spinner. A film would have the finest quality then.
const SMALL: usize = 9;

pub(super) struct Blocks {
    columns: usize,
    /// A number for the content of each block that the viewers have.
    content: Vec<u64>,
    /// The quantizer that it was encoded with.
    quantizer: Vec<u8>,
    changed_at: Vec<i64>,
    /// How many bytes a block has taken lately to become sharp.
    bytes: f32,
    /// Where the next part begins.
    next: usize,
}

impl Blocks {
    pub(super) fn new(width: usize, height: usize) -> Self {
        let (columns, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
        let blocks = columns * rows;
        Self { columns, content: vec![0; blocks], quantizer: vec![u8::MAX; blocks], changed_at: vec![0; blocks], bytes: FIRST_BYTES, next: 0 }
    }

    /// The whole picture was encoded with this quantizer. A key frame has all of it anew. Any other one leaves what has not changed, and
    /// of a block that has changed only in a corner most stays as coarse as it was.
    pub(super) fn sent(&mut self, contents: Vec<u64>, quantizer: u8, is_key: bool, now: i64) {
        let changed = self.changed(&contents);
        for block in &changed {
            self.changed_at[*block] = now;
            self.quantizer[*block] = self.quantizer[*block].max(quantizer);
        }
        if is_key {
            self.quantizer.fill(quantizer);
        }
        if is_key || changed.len() > contents.len() / 2 {
            self.next = 0;
        }
        self.content = contents;
    }

    /// The blocks that the viewers have with another content.
    pub(super) fn changed(&self, contents: &[u64]) -> Vec<usize> {
        (0..contents.len()).filter(|block| self.content[*block] != contents[*block]).collect()
    }

    fn is_due(&self, block: usize, finest: u8, now: i64) -> bool {
        self.quantizer[block] > finest + NEARLY && now >= self.changed_at[block] + STILL_MS
    }

    /// Whether something that rests is coarser than it could be.
    pub(super) fn is_coarse(&self, finest: u8, now: i64) -> bool {
        (0..self.content.len()).any(|block| self.is_due(block, finest, now))
    }

    /// The next blocks that rest and are coarser than they could be, about so many bytes of them. What has changed since the last picture
    /// goes with them if there is room. `None` if there are none.
    pub(super) fn part(&self, finest: u8, bytes: usize, changed: &[usize], now: i64) -> Option<Part> {
        let room = ((bytes as f32 / self.bytes) as usize).clamp(1, MOST_BLOCKS);
        let with_changes = changed.len() < room && changed.len() <= SMALL;
        let room = if with_changes { room - changed.len() } else { room };
        let all = self.content.len();
        let mut blocks: Vec<_> = (0..all)
            .map(|block| (self.next + block) % all)
            .filter(|block| self.is_due(*block, finest, now) && changed.binary_search(block).is_err())
            .take(room)
            .collect();
        let next = (blocks.last()? + 1) % all;
        if with_changes {
            blocks.extend(changed);
        }
        Some(Part { columns: self.columns, blocks, next, is_behind: !with_changes })
    }

    /// The viewers get this part, encoded with this quantizer into so many bytes.
    pub(super) fn sent_part(&mut self, part: &Part, contents: &[u64], quantizer: u8, bytes: usize, now: i64) {
        for block in &part.blocks {
            if self.content[*block] != contents[*block] {
                self.content[*block] = contents[*block];
                self.changed_at[*block] = now;
            }
            self.quantizer[*block] = quantizer;
        }
        self.next = part.next;
        self.bytes = (bytes as f32 / part.blocks.len() as f32).max(self.bytes / 2.0).max(LEAST_BYTES);
    }

    pub(super) fn contents(&self, picture: &[u8], format: &EncodeYuvFormat) -> Vec<u64> {
        let mut contents = vec![0u64; self.content.len()];
        let is_half = !matches!(format.pixfmt, Pixfmt::I444);
        let planes = [(0, false), (format.u, is_half), (format.v, is_half)];
        for (plane, (start, is_half)) in planes.iter().enumerate() {
            let (width, height, side) = match is_half {
                true => ((format.w + 1) / 2, (format.h + 1) / 2, SIDE / 2),
                false => (format.w, format.h, SIDE),
            };
            for row in 0..height {
                let line = &picture[start + row * format.stride[plane]..][..width];
                let blocks = &mut contents[row / side * self.columns..][..self.columns];
                for (content, pixels) in blocks.iter_mut().zip(line.chunks(side)) {
                    *content = add(*content, pixels);
                }
            }
        }
        contents
    }
}

/// Any single difference changes the number, and the order counts. It has to be fast: it sees every pixel of every picture.
fn add(content: u64, pixels: &[u8]) -> u64 {
    const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
    let mix = |content: u64, eight: u64| content.rotate_left(23).wrapping_add((eight ^ (eight >> 32)).wrapping_mul(ODD));
    let words = pixels.chunks_exact(8);
    let rest = words.remainder().iter().fold(1u64, |rest, pixel| rest << 8 | u64::from(*pixel));
    let content = words.fold(content, |content, eight| mix(content, u64::from_le_bytes([
        eight[0], eight[1], eight[2], eight[3], eight[4], eight[5], eight[6], eight[7],
    ])));
    if rest == 1 { content } else { mix(content, rest) }
}

pub(super) struct Part {
    columns: usize,
    blocks: Vec<usize>,
    next: usize,
    /// There was no room for what has changed meanwhile.
    pub(super) is_behind: bool,
}

impl Part {
    /// One byte for each macroblock of a picture of this size, and how many there are in a column and in a row.
    pub(super) fn map(&self, width: usize, height: usize) -> (Vec<u8>, usize, usize) {
        let (columns, rows) = (width.div_ceil(MACROBLOCK), height.div_ceil(MACROBLOCK));
        let mut map = vec![0; columns * rows];
        let in_a_block = SIDE / MACROBLOCK;
        for block in &self.blocks {
            let (left, top) = (block % self.columns * in_a_block, block / self.columns * in_a_block);
            for row in top..rows.min(top + in_a_block) {
                map[row * columns..][left..columns.min(left + in_a_block)].fill(1);
            }
        }
        (map, rows, columns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey picture and its format, as the encoder wants it.
    fn picture(width: usize, height: usize, pixfmt: Pixfmt) -> (Vec<u8>, EncodeYuvFormat) {
        let shift = usize::from(pixfmt != Pixfmt::I444);
        let align = |width: usize| (width + 63) / 64 * 64;
        let (luma, chroma, rows) = (align(width), align((width + shift) >> shift), (height + shift) >> shift);
        let (u, v) = (luma * height, luma * height + chroma * rows);
        let format = EncodeYuvFormat { pixfmt, w: width, h: height, stride: [luma, chroma, chroma], u, v, buffer_len: v + chroma * rows };
        (vec![128; format.buffer_len], format)
    }

    /// All parts that are due now, each block of them once.
    fn rest(blocks: &mut Blocks, contents: &[u64], now: i64) -> Vec<usize> {
        let mut all = Vec::new();
        while let Some(part) = blocks.part(24, 10_000, &[], now) {
            blocks.sent_part(&part, contents, 24, 1_000 * part.blocks.len(), now);
            all.extend(part.blocks);
        }
        all
    }

    #[test]
    fn only_what_is_coarse_is_sent_again() {
        for (width, height, pixfmt) in [(1280, 800, Pixfmt::I420), (1366, 768, Pixfmt::I444), (33, 641, Pixfmt::I420), (1, 1, Pixfmt::I420)] {
            let (mut pixels, format) = picture(width, height, pixfmt);
            let mut blocks = Blocks::new(width, height);
            let all = blocks.content.len();
            let contents = blocks.contents(&pixels, &format);
            blocks.sent(contents.clone(), 40, true, 1_000);
            assert!(!blocks.is_coarse(24, 1_299), "it does not rest yet");
            // A good quality setting has more to do than a bad one.
            assert!(blocks.is_coarse(24, 1_300) && !blocks.is_coarse(36, 1_300));
            assert_eq!(rest(&mut blocks, &contents, 1_300), (0..all).collect::<Vec<_>>());
            // One pixel in each plane, at the far end.
            let (x, y) = if pixfmt == Pixfmt::I444 { (width - 1, height - 1) } else { ((width - 1) / 2, (height - 1) / 2) };
            let mut now = 2_000;
            for at in [(height - 1) * format.stride[0] + width - 1, format.u + y * format.stride[1] + x, format.v + y * format.stride[2] + x] {
                for (quantizer, is_coarse) in [(28, false), (29, true), (28, false)] {
                    pixels[at] ^= 1;
                    let contents = blocks.contents(&pixels, &format);
                    assert_eq!(blocks.changed(&contents), [all - 1]);
                    blocks.sent(contents.clone(), quantizer, false, now);
                    now += 300;
                    assert_eq!(blocks.is_coarse(24, now), is_coarse);
                    assert_eq!(rest(&mut blocks, &contents, now), if is_coarse { vec![all - 1] } else { vec![] });
                }
            }
            // What lies beside the picture does not count.
            if width % 64 != 0 {
                pixels[width] ^= 1;
                assert!(blocks.changed(&blocks.contents(&pixels, &format)).is_empty());
            }
        }
    }

    #[test]
    fn what_was_sharp_or_coarse_is_not_forgotten() {
        let mut blocks = Blocks::new(1280, 800);
        let mut contents = vec![1; 260];
        blocks.sent(contents.clone(), 50, true, 0);
        // A letter in a coarse block does not make the rest of it sharp.
        contents[7] = 2;
        blocks.sent(contents.clone(), 20, false, 0);
        assert_eq!(rest(&mut blocks, &contents, 300).len(), 260);
        // A viewer joins, and gets a key frame. Nothing has changed, and all of it is coarse again.
        blocks.sent(contents.clone(), 45, false, 400);
        assert!(!blocks.is_coarse(24, 1_000));
        blocks.sent(contents.clone(), 45, true, 1_000);
        assert_eq!(rest(&mut blocks, &contents, 1_000).len(), 260);
    }

    #[test]
    fn what_moves_all_the_time_does_not_hold_up_the_rest() {
        let mut blocks = Blocks::new(1280, 800);
        let mut contents = vec![0; 260];
        blocks.sent(contents.clone(), 50, true, 0);
        // A small one goes with each part, and a film that has no room waits for the next picture.
        for (moving, with_changes) in [(100..104, true), (100..160, false)] {
            blocks.sent(contents.clone(), 50, true, 0);
            let mut sharp = Vec::new();
            for picture in 1..200 {
                let now = picture * 33;
                moving.clone().for_each(|block| contents[block] = now as u64);
                let changed = blocks.changed(&contents);
                match blocks.part(24, 10_000, &changed, now) {
                    Some(part) if picture % 6 == 0 => {
                        assert_eq!(part.is_behind, !with_changes);
                        assert!(part.blocks.len() <= 40, "{}", part.blocks.len());
                        blocks.sent_part(&part, &contents, 24, 500 * part.blocks.len(), now);
                        sharp.extend(part.blocks.into_iter().filter(|block| !moving.contains(block)));
                    }
                    _ => blocks.sent(contents.clone(), 50, false, now),
                }
            }
            sharp.sort();
            assert_eq!(sharp, (0..260).filter(|block| !moving.contains(block)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_part_is_as_large_as_the_line_allows() {
        let mut blocks = Blocks::new(1920, 1080);
        let contents = vec![1; 510];
        blocks.sent(contents.clone(), 50, true, 0);
        let mut part = |bytes, each: usize| {
            let part = blocks.part(24, bytes, &[], 300).unwrap();
            blocks.sent_part(&part, &contents, 24, each * part.blocks.len(), 300);
            part.blocks.len()
        };
        assert_eq!(part(0, 500), 1, "it goes on, however slow the line is");
        assert_eq!([part(10_000, 500), part(10_000, 500)], [20, 20]);
        // An empty area is no reason to send very much at once.
        assert_eq!([part(10_000, 5), part(10_000, 5), part(10_000, 5)], [20, 40, 40]);
        // A photo.
        assert_eq!([part(10_000, 5_000), part(10_000, 5_000)], [40, 2]);
        assert_eq!(part(10_000_000, 500), 510 - 183);
    }

    #[test]
    fn a_map_ends_with_the_picture() {
        let part = Part { columns: 22, blocks: vec![0, 21, 22 * 12 - 1], next: 0, is_behind: false };
        let (map, rows, columns) = part.map(1366, 768);
        assert_eq!((rows, columns, map.len()), (48, 86, 48 * 86));
        let active: Vec<_> = (0..map.len()).filter(|at| map[*at] == 1).map(|at| (at / 86 / 4, at % 86 / 4)).collect();
        assert_eq!(active.len(), 16 + 8 + 8);
        assert!(active.iter().all(|block| [(0, 0), (0, 21), (11, 21)].contains(block)));
    }
}
