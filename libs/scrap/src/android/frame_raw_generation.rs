use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BeginGeneration {
    New,
    Current,
    Rejected,
}

#[derive(Default)]
pub(crate) struct FrameRawGenerationOwner {
    greatest_generation: u64,
    active_generation: Option<u64>,
}

impl FrameRawGenerationOwner {
    pub(crate) fn begin(&mut self, generation: u64) -> BeginGeneration {
        if generation == 0 {
            return BeginGeneration::Rejected;
        }
        if self.active_generation == Some(generation) {
            return BeginGeneration::Current;
        }
        if self.active_generation.is_some() || generation <= self.greatest_generation {
            return BeginGeneration::Rejected;
        }
        self.greatest_generation = generation;
        self.active_generation = Some(generation);
        BeginGeneration::New
    }

    pub(crate) fn retire(&mut self, generation: u64) -> bool {
        if generation == 0 || self.active_generation != Some(generation) {
            return false;
        }
        self.active_generation = None;
        true
    }

    pub(crate) fn retire_or_confirm_inactive(&mut self, generation: u64) -> bool {
        if self.retire(generation) {
            return true;
        }
        generation != 0
            && self.active_generation.is_none()
            && self.greatest_generation == generation
    }

    pub(crate) fn admits_cleanup(&self, generation: u64) -> bool {
        self.admits(generation)
            || (generation != 0
                && self.active_generation.is_none()
                && self.greatest_generation == generation)
    }

    pub(crate) fn admits(&self, generation: u64) -> bool {
        generation != 0 && self.active_generation == Some(generation)
    }
}

#[derive(Default)]
pub(crate) struct GenerationOwnedScreenSize {
    owner: FrameRawGenerationOwner,
    size: Option<(u16, u16, u16)>,
}

impl GenerationOwnedScreenSize {
    pub(crate) fn begin_generation(&mut self, generation: u64) -> bool {
        match self.owner.begin(generation) {
            BeginGeneration::New => {
                self.size = None;
                true
            }
            BeginGeneration::Current => true,
            BeginGeneration::Rejected => false,
        }
    }

    pub(crate) fn retire_generation(&mut self, generation: u64) -> bool {
        if !self.owner.retire_or_confirm_inactive(generation) {
            return false;
        }
        self.size = None;
        true
    }

    pub(crate) fn update(&mut self, generation: u64, size: (u16, u16, u16)) -> bool {
        if !self.owner.admits(generation) || size.0 == 0 || size.1 == 0 || !matches!(size.2, 1 | 2)
        {
            return false;
        }
        self.size = Some(size);
        true
    }

    pub(crate) fn get(&self, generation: u64) -> Option<(u16, u16, u16)> {
        self.owner.admits(generation).then_some(self.size).flatten()
    }

    pub(crate) fn current(&self) -> Option<(u16, u16, u16)> {
        self.size
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VideoFrameRefusal {
    Inactive,
    TooLarge,
    Geometry,
    OutOfMemory,
}

/// The current screen of the active generation, held while its capture is enabled.
///
/// `ImageReader` delivers a frame only when the screen changes, so the newest frame remains the
/// current screen until another replaces it, however old it is. Reading does not consume it: each
/// reader remembers the sequence number it has already seen.
#[derive(Default)]
pub(crate) struct GenerationOwnedVideoFrame {
    owner: FrameRawGenerationOwner,
    enabled: bool,
    size: (u16, u16),
    pixels: Vec<u8>,
    sequence: u64,
}

impl GenerationOwnedVideoFrame {
    pub(crate) fn begin_generation(&mut self, generation: u64) -> bool {
        match self.owner.begin(generation) {
            BeginGeneration::New => {
                self.restart(false);
                true
            }
            BeginGeneration::Current => true,
            BeginGeneration::Rejected => false,
        }
    }

    pub(crate) fn retire_generation(&mut self, generation: u64) -> bool {
        if !self.owner.retire_or_confirm_inactive(generation) {
            return false;
        }
        self.restart(false);
        true
    }

    pub(crate) fn set_enable(&mut self, generation: u64, value: bool) -> bool {
        if (value && !self.owner.admits(generation))
            || (!value && !self.owner.admits_cleanup(generation))
        {
            return false;
        }
        self.restart(value);
        true
    }

    pub(crate) fn is_enabled(&self, generation: u64) -> bool {
        self.owner.admits(generation) && self.enabled
    }

    /// Replaces the current screen with RGBA `pixels` whose rows may end in padding.
    pub(crate) fn publish(
        &mut self,
        generation: u64,
        size: (u16, u16),
        pixels: &[u8],
        max_len: usize,
    ) -> Result<(), VideoFrameRefusal> {
        if !self.is_enabled(generation) {
            return Err(VideoFrameRefusal::Inactive);
        }
        if pixels.len() > max_len {
            return Err(VideoFrameRefusal::TooLarge);
        }
        let (width, height) = (usize::from(size.0), usize::from(size.1));
        if width == 0
            || height == 0
            || pixels.len() % height != 0
            || pixels.len() / height < width * 4
        {
            return Err(VideoFrameRefusal::Geometry);
        }
        self.pixels
            .try_reserve_exact(pixels.len().saturating_sub(self.pixels.len()))
            .map_err(|_| VideoFrameRefusal::OutOfMemory)?;
        self.pixels.clear();
        self.pixels.extend_from_slice(pixels);
        self.size = size;
        self.sequence += 1;
        Ok(())
    }

    /// Copies the current screen into `dst`, which must hold what this reader last received.
    ///
    /// `WouldBlock` means there is nothing new for this reader: capture is off, no frame of `size`
    /// has arrived, or the pixels equal the ones it already has. When capture is off, the reader's
    /// own copy is released too.
    pub(crate) fn read(
        &self,
        generation: u64,
        size: (u16, u16),
        seen: &mut u64,
        dst: &mut Vec<u8>,
    ) -> io::Result<()> {
        if !self.is_enabled(generation) {
            *dst = Vec::new();
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if self.pixels.is_empty() || self.size != size || self.sequence == *seen {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = crate::would_block_if_equal(dst, &self.pixels);
        let copy_failed =
            matches!(&result, Err(error) if error.kind() != io::ErrorKind::WouldBlock);
        if !copy_failed {
            *seen = self.sequence;
        }
        result
    }

    /// Starts or stops capture without any earlier frame. `sequence` keeps counting, so a reader
    /// that outlives the restart cannot mistake the first new frame for one it has seen.
    fn restart(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.pixels = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BeginGeneration, FrameRawGenerationOwner, GenerationOwnedScreenSize,
        GenerationOwnedVideoFrame, VideoFrameRefusal,
    };
    use std::io::ErrorKind::WouldBlock;

    #[test]
    fn successor_cannot_bypass_exact_generation_retirement() {
        let mut owner = FrameRawGenerationOwner::default();
        assert_eq!(owner.begin(0), BeginGeneration::Rejected);
        assert_eq!(owner.begin(7), BeginGeneration::New);
        assert_eq!(owner.begin(7), BeginGeneration::Current);
        assert!(owner.admits(7));

        assert_eq!(owner.begin(8), BeginGeneration::Rejected);
        assert!(owner.admits(7));
        assert!(owner.retire(7));
        assert_eq!(owner.begin(8), BeginGeneration::New);
        assert!(owner.admits(8));
        assert!(!owner.retire(7));
    }

    #[test]
    fn exact_retirement_prevents_same_generation_reactivation() {
        let mut owner = FrameRawGenerationOwner::default();
        assert_eq!(owner.begin(12), BeginGeneration::New);
        assert!(!owner.retire(11));
        assert!(owner.admits(12));
        assert!(owner.retire(12));
        assert!(!owner.admits(12));
        assert!(owner.retire_or_confirm_inactive(12));
        assert!(owner.admits_cleanup(12));
        assert_eq!(owner.begin(12), BeginGeneration::Rejected);

        assert_eq!(owner.begin(13), BeginGeneration::New);
        assert!(owner.admits(13));
        assert!(!owner.retire_or_confirm_inactive(12));
        assert!(!owner.admits_cleanup(12));
    }

    #[test]
    fn retired_or_superseded_generations_never_regress() {
        let mut owner = FrameRawGenerationOwner::default();
        assert_eq!(owner.begin(3), BeginGeneration::New);
        assert!(owner.retire(3));
        assert_eq!(owner.begin(2), BeginGeneration::Rejected);
        assert_eq!(owner.begin(3), BeginGeneration::Rejected);
        assert_eq!(owner.begin(4), BeginGeneration::New);
        assert_eq!(owner.begin(3), BeginGeneration::Rejected);
        assert!(owner.admits(4));
    }

    #[test]
    fn screen_size_is_visible_only_to_its_exact_active_generation() {
        let mut screen = GenerationOwnedScreenSize::default();
        assert!(!screen.update(0, (1920, 1080, 1)));
        assert!(screen.begin_generation(7));
        assert!(screen.update(7, (1920, 1080, 1)));
        assert_eq!(screen.get(7), Some((1920, 1080, 1)));

        assert!(!screen.begin_generation(8));
        assert_eq!(screen.get(7), Some((1920, 1080, 1)));
        assert!(screen.retire_generation(7));
        assert!(screen.begin_generation(8));
        assert_eq!(screen.get(8), None);
        assert!(!screen.update(7, (1280, 720, 2)));
        assert!(screen.update(8, (1280, 720, 2)));
        assert_eq!(screen.get(8), Some((1280, 720, 2)));
    }

    #[test]
    fn screen_size_retirement_and_reactivation_fail_closed() {
        let mut screen = GenerationOwnedScreenSize::default();
        assert!(screen.begin_generation(12));
        assert!(screen.update(12, (2560, 1440, 1)));
        assert!(!screen.retire_generation(11));
        assert_eq!(screen.get(12), Some((2560, 1440, 1)));
        assert!(screen.retire_generation(12));
        assert!(screen.retire_generation(12));
        assert_eq!(screen.current(), None);
        assert!(!screen.begin_generation(12));
        assert!(!screen.update(12, (2560, 1440, 1)));
    }

    const PORTRAIT: (u16, u16) = (2, 3);
    const LANDSCAPE: (u16, u16) = (3, 2);
    const FRAME_BYTES: usize = 24;

    #[derive(Default)]
    struct Reader {
        seen: u64,
        pixels: Vec<u8>,
    }

    impl Reader {
        /// The first byte of a newly delivered frame, or `None` for `WouldBlock`.
        fn read(
            &mut self,
            slot: &GenerationOwnedVideoFrame,
            generation: u64,
            size: (u16, u16),
        ) -> Option<u8> {
            match slot.read(generation, size, &mut self.seen, &mut self.pixels) {
                Ok(()) => Some(self.pixels[0]),
                Err(error) => {
                    assert_eq!(error.kind(), WouldBlock);
                    None
                }
            }
        }
    }

    fn enabled_slot(generation: u64) -> GenerationOwnedVideoFrame {
        let mut slot = GenerationOwnedVideoFrame::default();
        assert!(slot.begin_generation(generation));
        assert!(slot.set_enable(generation, true));
        slot
    }

    fn publish(slot: &mut GenerationOwnedVideoFrame, generation: u64, size: (u16, u16), fill: u8) {
        assert_eq!(
            slot.publish(generation, size, &[fill; FRAME_BYTES], FRAME_BYTES),
            Ok(())
        );
    }

    #[test]
    fn current_screen_reaches_every_reader_once_per_change() {
        let mut slot = enabled_slot(7);
        let mut first = Reader::default();
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);

        publish(&mut slot, 7, PORTRAIT, 1);
        publish(&mut slot, 7, PORTRAIT, 2);
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(2));
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);

        // A refresh or a new viewer creates another reader while the screen stays unchanged.
        let mut second = Reader::default();
        assert_eq!(second.read(&slot, 7, PORTRAIT), Some(2));
        assert_eq!(second.read(&slot, 7, PORTRAIT), None);

        // Recomposing the same pixels is not a change.
        publish(&mut slot, 7, PORTRAIT, 2);
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);
        assert_eq!(first.pixels, [2; FRAME_BYTES]);

        publish(&mut slot, 7, PORTRAIT, 3);
        assert_eq!(second.read(&slot, 7, PORTRAIT), Some(3));
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(3));
    }

    #[test]
    fn stopping_capture_erases_the_screen_for_every_reader() {
        let mut slot = enabled_slot(7);
        let mut reader = Reader::default();
        publish(&mut slot, 7, PORTRAIT, 1);
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));

        assert!(slot.set_enable(7, false));
        assert_eq!(slot.pixels.capacity(), 0);
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        assert_eq!(reader.pixels.capacity(), 0);
        assert_eq!(
            slot.publish(7, PORTRAIT, &[2; FRAME_BYTES], FRAME_BYTES),
            Err(VideoFrameRefusal::Inactive)
        );

        // The same reader receives the first frame after a restart, even with unchanged pixels.
        assert!(slot.set_enable(7, true));
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        publish(&mut slot, 7, PORTRAIT, 1);
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));

        assert!(slot.retire_generation(7));
        assert_eq!(slot.pixels.capacity(), 0);
        assert_eq!(Reader::default().read(&slot, 7, PORTRAIT), None);
        assert!(!slot.set_enable(7, true));

        assert!(slot.begin_generation(8));
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), None);
        assert!(slot.set_enable(8, true));
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), None);
        assert_eq!(
            slot.publish(7, PORTRAIT, &[1; FRAME_BYTES], FRAME_BYTES),
            Err(VideoFrameRefusal::Inactive)
        );
        publish(&mut slot, 8, PORTRAIT, 4);
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), Some(4));
    }

    #[test]
    fn rotated_screen_reaches_only_readers_of_its_size() {
        let mut slot = enabled_slot(7);
        let mut portrait = Reader::default();
        publish(&mut slot, 7, PORTRAIT, 1);
        assert_eq!(portrait.read(&slot, 7, PORTRAIT), Some(1));

        // Equal byte lengths must not let one orientation pass for the other.
        assert!(slot.set_enable(7, false));
        assert!(slot.set_enable(7, true));
        publish(&mut slot, 7, LANDSCAPE, 2);
        assert_eq!(portrait.read(&slot, 7, PORTRAIT), None);
        assert_eq!(Reader::default().read(&slot, 7, LANDSCAPE), Some(2));

        // The mismatch did not count as seen.
        assert_eq!(portrait.read(&slot, 7, LANDSCAPE), Some(2));
    }

    #[test]
    fn refused_frames_leave_the_current_screen_unchanged() {
        let mut slot = enabled_slot(7);
        // Two bytes of padding end each of the three rows.
        assert_eq!(slot.publish(7, PORTRAIT, &[1; 30], 30), Ok(()));
        let allocation = (slot.pixels.as_ptr(), slot.pixels.capacity());

        for (size, len, max_len, refusal) in [
            (PORTRAIT, 31, 30, VideoFrameRefusal::TooLarge),
            (PORTRAIT, 0, 30, VideoFrameRefusal::Geometry),
            (PORTRAIT, 21, 30, VideoFrameRefusal::Geometry),
            (PORTRAIT, 25, 30, VideoFrameRefusal::Geometry),
            ((0, 3), 24, 30, VideoFrameRefusal::Geometry),
            ((2, 0), 24, 30, VideoFrameRefusal::Geometry),
        ] {
            assert_eq!(slot.publish(7, size, &vec![9; len], max_len), Err(refusal));
        }
        let mut reader = Reader::default();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));
        assert_eq!(reader.pixels, [1; 30]);

        assert_eq!(slot.publish(7, PORTRAIT, &[2; 30], 30), Ok(()));
        assert_eq!(
            (slot.pixels.as_ptr(), slot.pixels.capacity()),
            allocation,
            "frames of one capture reuse one buffer"
        );
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(2));
    }
}
