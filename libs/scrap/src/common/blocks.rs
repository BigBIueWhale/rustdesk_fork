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

pub(super) struct Blocks {
    columns: usize,
    /// A number for the content of each block when it was sent the last time.
    content: Vec<u64>,
    /// And the quantizer that it had.
    quantizer: Vec<u8>,
    /// How many bytes a block has taken lately to become sharp.
    bytes: f32,
}

impl Blocks {
    pub(super) fn new(width: usize, height: usize) -> Self {
        let (columns, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
        Self { columns, content: vec![0; columns * rows], quantizer: vec![u8::MAX; columns * rows], bytes: FIRST_BYTES }
    }

    /// The whole picture was encoded with this quantizer. What has not changed is mostly left as it was.
    pub(super) fn sent(&mut self, picture: &[u8], format: &EncodeYuvFormat, quantizer: u8) {
        for (block, content) in self.contents(picture, format).into_iter().enumerate() {
            if self.content[block] != content {
                self.content[block] = content;
                self.quantizer[block] = quantizer;
            }
        }
    }

    pub(super) fn is_coarse(&self, best: u8) -> bool {
        self.quantizer.iter().any(|quantizer| *quantizer > best + NEARLY)
    }

    /// The next blocks that are coarser than they could be, from the top, about so many bytes of them. They count as sharp from now on.
    /// `None` if there are none.
    pub(super) fn next(&mut self, best: u8, bytes: usize) -> Option<Part> {
        let most = ((bytes as f32 / self.bytes) as usize).clamp(1, MOST_BLOCKS);
        let blocks: Vec<_> = (0..self.quantizer.len()).filter(|block| self.quantizer[*block] > best + NEARLY).take(most).collect();
        blocks.iter().for_each(|block| self.quantizer[*block] = best);
        (!blocks.is_empty()).then(|| Part { columns: self.columns, blocks })
    }

    /// The part has taken so many bytes.
    pub(super) fn learn(&mut self, part: &Part, bytes: usize) {
        self.bytes = (bytes as f32 / part.blocks.len() as f32).max(self.bytes / 2.0).max(LEAST_BYTES);
    }

    fn contents(&self, picture: &[u8], format: &EncodeYuvFormat) -> Vec<u64> {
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

    #[test]
    fn only_what_has_changed_is_sent_again() {
        for (width, height, pixfmt) in [(1280, 800, Pixfmt::I420), (1366, 768, Pixfmt::I444), (33, 641, Pixfmt::I420), (1, 1, Pixfmt::I420)] {
            let (mut pixels, format) = picture(width, height, pixfmt);
            let mut blocks = Blocks::new(width, height);
            let all = blocks.content.len();
            assert!(blocks.is_coarse(24), "nothing was sent yet");
            blocks.sent(&pixels, &format, 40);
            // A good quality setting has more to do than a bad one.
            assert!(blocks.is_coarse(24) && !blocks.is_coarse(36));
            let mut parts = Vec::new();
            while let Some(part) = blocks.next(24, 10_000) {
                blocks.learn(&part, 1_000 * part.blocks.len());
                parts.extend(part.blocks);
            }
            assert_eq!(parts, (0..all).collect::<Vec<_>>());
            // One pixel in each plane, at the far end. Encoded well enough, it needs nothing more.
            let (x, y) = if pixfmt == Pixfmt::I444 { (width - 1, height - 1) } else { ((width - 1) / 2, (height - 1) / 2) };
            for at in [(height - 1) * format.stride[0] + width - 1, format.u + y * format.stride[1] + x, format.v + y * format.stride[2] + x] {
                pixels[at] ^= 1;
                blocks.sent(&pixels, &format, 28);
                assert!(!blocks.is_coarse(24));
                pixels[at] ^= 1;
                blocks.sent(&pixels, &format, 29);
                assert_eq!(blocks.next(24, 1_000_000).unwrap().blocks, [all - 1]);
            }
            // What lies beside the picture does not count.
            if width % 64 != 0 {
                pixels[width] ^= 1;
                blocks.sent(&pixels, &format, 50);
                assert!(!blocks.is_coarse(24));
            }
        }
    }

    #[test]
    fn a_part_is_as_large_as_the_line_allows() {
        let (pixels, format) = picture(1920, 1080, Pixfmt::I420);
        let mut blocks = Blocks::new(1920, 1080);
        blocks.sent(&pixels, &format, 50);
        let mut part = |blocks: &mut Blocks, bytes, each: usize| {
            let part = blocks.next(24, bytes).unwrap();
            blocks.learn(&part, each * part.blocks.len());
            part.blocks.len()
        };
        assert_eq!(part(&mut blocks, 0, 500), 1, "it goes on, however slow the line is");
        assert_eq!([part(&mut blocks, 10_000, 500), part(&mut blocks, 10_000, 500)], [20, 20]);
        // An empty area is no reason to send very much at once.
        assert_eq!([part(&mut blocks, 10_000, 5), part(&mut blocks, 10_000, 5), part(&mut blocks, 10_000, 5)], [20, 40, 40]);
        // A photo.
        assert_eq!([part(&mut blocks, 10_000, 5_000), part(&mut blocks, 10_000, 5_000)], [40, 2]);
        assert_eq!(part(&mut blocks, 10_000_000, 500), 510 - 183);
    }

    #[test]
    fn a_map_ends_with_the_picture() {
        let part = Part { columns: 22, blocks: vec![0, 21, 22 * 12 - 1] };
        let (map, rows, columns) = part.map(1366, 768);
        assert_eq!((rows, columns, map.len()), (48, 86, 48 * 86));
        let active: Vec<_> = (0..map.len()).filter(|at| map[*at] == 1).map(|at| (at / 86 / 4, at % 86 / 4)).collect();
        assert_eq!(active.len(), 16 + 8 + 8);
        assert!(active.iter().all(|block| [(0, 0), (0, 21), (11, 21)].contains(block)));
    }
}
