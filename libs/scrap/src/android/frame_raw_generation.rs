use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Why a phone gives no picture, or an old one. The numbers are those of `CaptureTrouble` in Kotlin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureTrouble {
    ScreenOff = 1,
    /// Nobody has allowed the screen capture, or Android has ended it, and Input Control is off.
    NotAllowed = 2,
    /// Android refuses the pictures of Input Control.
    Refused = 3,
}

impl CaptureTrouble {
    /// `None` for a number that has no meaning.
    pub(crate) fn from_kotlin(number: i32) -> Option<Option<Self>> {
        match number {
            0 => Some(None),
            1 => Some(Some(Self::ScreenOff)),
            2 => Some(Some(Self::NotAllowed)),
            3 => Some(Some(Self::Refused)),
            _ => None,
        }
    }
}

/// A capture that starts anew, for example because the phone was turned, or that wakes the screen for a viewer who has just come,
/// is over it sooner.
const TROUBLE_LASTS: Duration = Duration::from_secs(1);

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
    /// How often capture was started. It tells one capture from the next.
    captures: u64,
    size: (u16, u16),
    /// Shared only with a reader that is comparing or copying it.
    pixels: Arc<Vec<u8>>,
    sequence: u64,
    trouble: Option<(CaptureTrouble, Instant)>,
}

enum UnreadFrame {
    CaptureOff,
    Nothing,
    Frame(Arc<Vec<u8>>, u64),
}

impl GenerationOwnedVideoFrame {
    pub(crate) fn begin_generation(&mut self, generation: u64) -> bool {
        match self.owner.begin(generation) {
            BeginGeneration::New => {
                self.restart(false);
                self.trouble = None;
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
        self.trouble = None;
        true
    }

    /// The service says this whenever it may have changed, also if it has not.
    pub(crate) fn set_trouble(&mut self, generation: u64, trouble: Option<CaptureTrouble>, now: Instant) -> bool {
        if !self.owner.admits(generation) {
            return false;
        }
        if self.trouble.map(|(trouble, _)| trouble) != trouble {
            self.trouble = trouble.map(|trouble| (trouble, now));
        }
        true
    }

    /// What has kept the capture from giving pictures for some time now.
    pub(crate) fn lasting_trouble(&self, generation: u64, now: Instant) -> Option<CaptureTrouble> {
        let (trouble, since) = self.trouble.filter(|_| self.owner.admits(generation))?;
        (now.saturating_duration_since(since) >= TROUBLE_LASTS).then_some(trouble)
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

    /// The number of the capture that is running, if one is.
    pub(crate) fn current_capture(&self, generation: u64) -> Option<u64> {
        self.is_enabled(generation).then_some(self.captures)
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
        if let Some(storage) = Arc::get_mut(&mut self.pixels) {
            storage
                .try_reserve_exact(pixels.len().saturating_sub(storage.len()))
                .map_err(|_| VideoFrameRefusal::OutOfMemory)?;
            storage.clear();
            storage.extend_from_slice(pixels);
        } else {
            // A reader is still copying the previous frame and frees it when it has finished.
            let mut storage = Vec::new();
            storage
                .try_reserve_exact(pixels.len())
                .map_err(|_| VideoFrameRefusal::OutOfMemory)?;
            storage.extend_from_slice(pixels);
            self.pixels = Arc::new(storage);
        }
        self.size = size;
        self.sequence += 1;
        Ok(())
    }

    fn unread(&self, generation: u64, size: (u16, u16), seen: u64) -> UnreadFrame {
        if !self.is_enabled(generation) {
            UnreadFrame::CaptureOff
        } else if self.pixels.is_empty() || self.size != size || self.sequence == seen {
            UnreadFrame::Nothing
        } else {
            UnreadFrame::Frame(Arc::clone(&self.pixels), self.sequence)
        }
    }

    /// Starts or stops capture without any earlier frame. `sequence` keeps counting, so a reader
    /// that outlives the restart cannot mistake the first new frame for one it has seen.
    fn restart(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.captures += u64::from(enabled);
        self.pixels = Arc::default();
    }
}

/// Copies the current screen into `dst`, which must hold what this reader last received.
///
/// `WouldBlock` means there is nothing new for this reader: capture is off, no frame of `size` has
/// arrived, or the pixels equal the ones it already has. A reader that finds capture off also
/// releases its own copy.
///
/// The slot is locked only to take a reference. `ImageReader`'s callback publishes while it holds
/// an open image and the service monitor, so it must not wait for a reader's comparison and copy.
pub(crate) fn read_video_frame(
    slot: &Mutex<GenerationOwnedVideoFrame>,
    generation: u64,
    size: (u16, u16),
    seen: &mut u64,
    dst: &mut Vec<u8>,
) -> io::Result<()> {
    let unread = slot.lock().unwrap().unread(generation, size, *seen);
    let (pixels, sequence) = match unread {
        UnreadFrame::Frame(pixels, sequence) => (pixels, sequence),
        UnreadFrame::Nothing => return Err(io::ErrorKind::WouldBlock.into()),
        UnreadFrame::CaptureOff => {
            *dst = Vec::new();
            return Err(io::ErrorKind::WouldBlock.into());
        }
    };
    let result = crate::would_block_if_equal(dst, &pixels);
    let copy_failed = matches!(&result, Err(error) if error.kind() != io::ErrorKind::WouldBlock);
    if !copy_failed {
        *seen = sequence;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{
        read_video_frame, BeginGeneration, CaptureTrouble, FrameRawGenerationOwner, GenerationOwnedScreenSize,
        GenerationOwnedVideoFrame, UnreadFrame, VideoFrameRefusal,
    };
    use std::io::ErrorKind::WouldBlock;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    #[test]
    fn trouble_counts_once_it_lasts_and_ends_with_its_service() {
        use CaptureTrouble::{NotAllowed, ScreenOff};
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        let mut slot = GenerationOwnedVideoFrame::default();
        assert!(!slot.set_trouble(7, Some(ScreenOff), at(0.0)));
        assert!(slot.begin_generation(7));

        // The phone is turned: its capture ends and starts at once.
        assert!(slot.set_trouble(7, Some(NotAllowed), at(0.0)));
        assert_eq!(slot.lasting_trouble(7, at(0.5)), None);
        assert!(slot.set_trouble(7, None, at(0.5)));
        assert_eq!(slot.lasting_trouble(7, at(9.0)), None);

        // The screen goes off, and what is said again does not begin anew.
        assert!(slot.set_trouble(7, Some(ScreenOff), at(10.0)));
        assert!(slot.set_trouble(7, Some(ScreenOff), at(10.9)));
        assert_eq!(slot.lasting_trouble(7, at(10.9)), None);
        assert_eq!(slot.lasting_trouble(7, at(11.0)), Some(ScreenOff));
        // Neither an old service nor the next one has it.
        assert!(!slot.set_trouble(6, None, at(12.0)));
        assert_eq!(slot.lasting_trouble(6, at(12.0)), None);
        assert!(slot.retire_generation(7) && slot.begin_generation(8));
        assert_eq!(slot.lasting_trouble(8, at(20.0)), None);

        let known = [None, Some(ScreenOff), Some(NotAllowed), Some(CaptureTrouble::Refused)];
        for (number, trouble) in (0..).zip(known) {
            assert_eq!(CaptureTrouble::from_kotlin(number), Some(trouble));
            assert!(trouble.map_or(true, |trouble| trouble as i32 == number));
        }
        assert_eq!((CaptureTrouble::from_kotlin(4), CaptureTrouble::from_kotlin(-1)), (None, None));
    }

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

    type Slot = Mutex<GenerationOwnedVideoFrame>;

    #[derive(Default)]
    struct Reader {
        seen: u64,
        pixels: Vec<u8>,
    }

    impl Reader {
        /// The first byte of a newly delivered frame, or `None` for `WouldBlock`.
        fn read(&mut self, slot: &Slot, generation: u64, size: (u16, u16)) -> Option<u8> {
            match read_video_frame(slot, generation, size, &mut self.seen, &mut self.pixels) {
                Ok(()) => Some(self.pixels[0]),
                Err(error) => {
                    assert_eq!(error.kind(), WouldBlock);
                    None
                }
            }
        }
    }

    fn enabled_slot(generation: u64) -> Slot {
        let slot = Slot::default();
        assert!(lock(&slot).begin_generation(generation));
        assert!(lock(&slot).set_enable(generation, true));
        slot
    }

    fn lock(slot: &Slot) -> MutexGuard<'_, GenerationOwnedVideoFrame> {
        slot.lock().unwrap()
    }

    fn publish(
        slot: &Slot,
        generation: u64,
        size: (u16, u16),
        pixels: &[u8],
    ) -> Result<(), VideoFrameRefusal> {
        lock(slot).publish(generation, size, pixels, 30)
    }

    #[test]
    fn current_screen_reaches_every_reader_once_per_change() {
        let slot = enabled_slot(7);
        let mut first = Reader::default();
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);

        publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]).unwrap();
        publish(&slot, 7, PORTRAIT, &[2; FRAME_BYTES]).unwrap();
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(2));
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);

        // A refresh or a new viewer creates another reader while the screen stays unchanged.
        let mut second = Reader::default();
        assert_eq!(second.read(&slot, 7, PORTRAIT), Some(2));
        assert_eq!(second.read(&slot, 7, PORTRAIT), None);

        // Recomposing the same pixels is not a change.
        publish(&slot, 7, PORTRAIT, &[2; FRAME_BYTES]).unwrap();
        assert_eq!(first.read(&slot, 7, PORTRAIT), None);
        assert_eq!(first.pixels, [2; FRAME_BYTES]);

        publish(&slot, 7, PORTRAIT, &[3; FRAME_BYTES]).unwrap();
        assert_eq!(second.read(&slot, 7, PORTRAIT), Some(3));
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(3));

        // Row padding is compared too, so different padding delivers an unchanged picture again.
        let mut padded = [4; 30];
        publish(&slot, 7, PORTRAIT, &padded).unwrap();
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(4));
        padded[9] = 5;
        publish(&slot, 7, PORTRAIT, &padded).unwrap();
        assert_eq!(first.read(&slot, 7, PORTRAIT), Some(4));
    }

    #[test]
    fn publication_never_changes_a_frame_that_is_being_read() {
        let slot = enabled_slot(7);
        publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]).unwrap();
        let UnreadFrame::Frame(reading, sequence) = lock(&slot).unread(7, PORTRAIT, 0) else {
            panic!("the published frame is unread");
        };

        publish(&slot, 7, PORTRAIT, &[2; FRAME_BYTES]).unwrap();
        assert_eq!(*reading, [1; FRAME_BYTES]);
        let mut reader = Reader {
            seen: sequence,
            pixels: reading.to_vec(),
        };
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(2));

        // Only the reader still holds the replaced frame, and only it can keep one past a stop.
        assert_eq!(Arc::strong_count(&reading), 1);
        let UnreadFrame::Frame(reading, _) = lock(&slot).unread(7, PORTRAIT, 0) else {
            panic!("the current frame is unread by a new reader");
        };
        assert!(lock(&slot).set_enable(7, false));
        assert_eq!(Arc::strong_count(&reading), 1);
        assert_eq!(*reading, [2; FRAME_BYTES]);
    }

    #[test]
    fn stopping_capture_erases_the_screen() {
        let slot = enabled_slot(7);
        let mut reader = Reader::default();
        publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]).unwrap();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));

        assert!(lock(&slot).set_enable(7, false));
        assert_eq!(lock(&slot).pixels.capacity(), 0);
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        assert_eq!(reader.pixels.capacity(), 0);
        assert_eq!(
            publish(&slot, 7, PORTRAIT, &[2; FRAME_BYTES]),
            Err(VideoFrameRefusal::Inactive)
        );

        // A reader that saw the stop receives the first frame afterwards, even if it is unchanged.
        assert!(lock(&slot).set_enable(7, true));
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]).unwrap();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));

        // One that missed a quick restart keeps its copy until the picture differs from it.
        assert!(lock(&slot).set_enable(7, false));
        assert!(lock(&slot).set_enable(7, true));
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        assert_eq!(reader.pixels, [1; FRAME_BYTES]);
        publish(&slot, 7, PORTRAIT, &[3; FRAME_BYTES]).unwrap();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(3));

        // The capture itself tells such a restart, and it ends with its generation.
        let capture = lock(&slot).current_capture(7);
        assert!(capture.is_some());
        assert_eq!(lock(&slot).current_capture(7), capture);
        assert!(lock(&slot).set_enable(7, false));
        assert_eq!(lock(&slot).current_capture(7), None);
        assert!(lock(&slot).set_enable(7, true));
        assert!(lock(&slot).current_capture(7) > capture);

        assert!(lock(&slot).retire_generation(7));
        assert_eq!(lock(&slot).current_capture(7), None);
        assert_eq!(lock(&slot).pixels.capacity(), 0);
        assert_eq!(Reader::default().read(&slot, 7, PORTRAIT), None);
        assert!(!lock(&slot).set_enable(7, true));

        assert!(lock(&slot).begin_generation(8));
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), None);
        assert!(lock(&slot).set_enable(8, true));
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), None);
        assert_eq!(
            publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]),
            Err(VideoFrameRefusal::Inactive)
        );
        publish(&slot, 8, PORTRAIT, &[4; FRAME_BYTES]).unwrap();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), None);
        assert_eq!(Reader::default().read(&slot, 8, PORTRAIT), Some(4));
    }

    #[test]
    fn rotated_screen_reaches_only_readers_of_its_size() {
        let slot = enabled_slot(7);
        let mut portrait = Reader::default();
        publish(&slot, 7, PORTRAIT, &[1; FRAME_BYTES]).unwrap();
        assert_eq!(portrait.read(&slot, 7, PORTRAIT), Some(1));

        // Equal byte lengths must not let one orientation pass for the other.
        assert!(lock(&slot).set_enable(7, false));
        assert!(lock(&slot).set_enable(7, true));
        publish(&slot, 7, LANDSCAPE, &[2; FRAME_BYTES]).unwrap();
        assert_eq!(portrait.read(&slot, 7, PORTRAIT), None);
        assert_eq!(Reader::default().read(&slot, 7, LANDSCAPE), Some(2));

        // The mismatch did not count as seen.
        assert_eq!(portrait.read(&slot, 7, LANDSCAPE), Some(2));
    }

    #[test]
    fn refused_frames_leave_the_current_screen_unchanged() {
        let slot = enabled_slot(7);
        // Two bytes of padding end each of the three rows.
        publish(&slot, 7, PORTRAIT, &[1; 30]).unwrap();
        let storage = lock(&slot).pixels.as_ptr();

        for (size, len, refusal) in [
            (PORTRAIT, 31, VideoFrameRefusal::TooLarge),
            (PORTRAIT, 0, VideoFrameRefusal::Geometry),
            (PORTRAIT, 21, VideoFrameRefusal::Geometry),
            (PORTRAIT, 25, VideoFrameRefusal::Geometry),
            ((0, 3), 24, VideoFrameRefusal::Geometry),
            ((2, 0), 24, VideoFrameRefusal::Geometry),
        ] {
            assert_eq!(publish(&slot, 7, size, &vec![9; len]), Err(refusal));
        }
        let mut reader = Reader::default();
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(1));
        assert_eq!(reader.pixels, [1; 30]);

        publish(&slot, 7, PORTRAIT, &[2; 30]).unwrap();
        assert_eq!(
            lock(&slot).pixels.as_ptr(),
            storage,
            "a frame nobody is reading is replaced in place"
        );
        assert_eq!(reader.read(&slot, 7, PORTRAIT), Some(2));
    }
}
