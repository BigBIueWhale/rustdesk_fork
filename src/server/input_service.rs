use super::*;
use crate::input::*;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::whiteboard;
#[cfg(target_os = "macos")]
use dispatch::Queue;
use enigo::{Enigo, Key, KeyboardState, ModifierKey, NumLockState,
            KeyboardControllable, MouseButton, MouseControllable};
use hbb_common::{
    message_proto::{pointer_device_event::Union::TouchEvent, touch_event::Union::ScaleUpdate},
    protobuf::EnumOrUnknown,
};
use rdev::{self, EventType, Key as RdevKey, KeyCode, RawKey};
use sha2::{Digest, Sha256};
#[cfg(target_os = "macos")]
use rdev::{CGEventSourceStateID, CGEventTapLocation, VirtualInput};
#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;
use std::{
    convert::TryFrom,
    hash::Hash,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{self, Duration, Instant},
};

#[cfg(windows)]
use winapi::um::winuser::{
    GetForegroundWindow, GetKeyboardLayout, GetWindowThreadProcessId, MapVirtualKeyExW,
    VkKeyScanExW, MAPVK_VK_TO_VSC_EX, WHEEL_DELTA,
};

const INVALID_CURSOR_POS: i32 = i32::MIN;
const INVALID_DISPLAY_IDX: i32 = -1;
const INPUT_SCROLL_MAX_DELTA: i32 = 64;
const CURSOR_CACHE_MAX_ENTRIES: usize = 64;
const CURSOR_CACHE_MAX_RGBA_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct BoundedCursorCacheEntry<V> {
    value: V,
    rgba_bytes: usize,
    last_used: u64,
}

#[derive(Clone)]
struct BoundedCursorCache<K, V> {
    entries: HashMap<K, BoundedCursorCacheEntry<V>>,
    rgba_bytes: usize,
    use_counter: u64,
    max_entries: usize,
    max_rgba_bytes: usize,
}

impl<K, V> Default for BoundedCursorCache<K, V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            rgba_bytes: 0,
            use_counter: 0,
            max_entries: CURSOR_CACHE_MAX_ENTRIES,
            max_rgba_bytes: CURSOR_CACHE_MAX_RGBA_BYTES,
        }
    }
}

impl<K, V> BoundedCursorCache<K, V>
where
    K: Clone + Eq + Hash,
    V: Clone,
{
    #[cfg(test)]
    fn with_limits(max_entries: usize, max_rgba_bytes: usize) -> Self {
        Self {
            max_entries,
            max_rgba_bytes,
            ..Default::default()
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.rgba_bytes = 0;
        self.use_counter = 0;
    }

    fn next_use(&mut self) -> u64 {
        let Some(next) = self.use_counter.checked_add(1) else {
            self.clear();
            self.use_counter = 1;
            return 1;
        };
        self.use_counter = next;
        next
    }

    fn get_cloned(&mut self, key: &K) -> Option<V> {
        if !self.entries.contains_key(key) {
            return None;
        }
        let last_used = self.next_use();
        let entry = self.entries.get_mut(key)?;
        entry.last_used = last_used;
        Some(entry.value.clone())
    }

    fn insert(&mut self, key: K, value: V, rgba_bytes: usize) -> bool {
        if rgba_bytes == 0
            || rgba_bytes > self.max_rgba_bytes
            || self.max_entries == 0
            || self.max_rgba_bytes == 0
        {
            return false;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.rgba_bytes = self.rgba_bytes.saturating_sub(previous.rgba_bytes);
        }
        let last_used = self.next_use();
        while self.entries.len() >= self.max_entries
            || self
                .rgba_bytes
                .checked_add(rgba_bytes)
                .map_or(true, |total| total > self.max_rgba_bytes)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                return false;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.rgba_bytes = self.rgba_bytes.saturating_sub(removed.rgba_bytes);
            }
        }
        self.rgba_bytes = match self.rgba_bytes.checked_add(rgba_bytes) {
            Some(total) => total,
            None => return false,
        };
        self.entries.insert(
            key,
            BoundedCursorCacheEntry {
                value,
                rgba_bytes,
                last_used,
            },
        );
        true
    }
}

fn cursor_rgba_bytes(width: i32, height: i32) -> Option<usize> {
    crate::platform::cursor_rgba_len(width, height)
}

fn cursor_data_digest(data: &CursorData) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(data.hotx.to_le_bytes());
    digest.update(data.hoty.to_le_bytes());
    digest.update(data.width.to_le_bytes());
    digest.update(data.height.to_le_bytes());
    digest.update(&data.colors);
    digest.finalize().into()
}

fn validate_scroll_delta(delta: i32) -> ResultType<()> {
    let magnitude = delta
        .checked_abs()
        .ok_or_else(|| hbb_common::anyhow::anyhow!("scroll delta is not representable"))?;
    if magnitude > INPUT_SCROLL_MAX_DELTA {
        bail!("scroll delta exceeds the injector limit");
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
type OwnedInputTask = Box<dyn FnOnce() + Send + 'static>;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) struct OwnedInputExecutor {
    requests: Option<std::sync::mpsc::SyncSender<OwnedInputTask>>,
    join: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl OwnedInputExecutor {
    pub(crate) fn spawn(name: &str) -> Result<Self, String> {
        Self::spawn_with_initializer(name, || {})
    }

    pub(crate) fn spawn_with_initializer(
        name: &str,
        initializer: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        let (requests, receiver) = std::sync::mpsc::sync_channel::<OwnedInputTask>(1);
        let (ready, initialized) = std::sync::mpsc::sync_channel(1);
        let join = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                initializer();
                if ready.send(()).is_err() {
                    return;
                }
                while let Ok(action) = receiver.recv() {
                    action();
                }
            })
            .map_err(|err| format!("could not start owned-input executor: {err}"))?;
        let mut executor = Self {
            requests: Some(requests),
            join: Some(join),
        };
        if initialized.recv().is_err() {
            executor.retire()?;
            return Err("owned-input executor initializer failed".to_owned());
        }
        Ok(executor)
    }

    pub(crate) fn dispatch<T: Send + 'static>(
        &self,
        action: impl FnOnce() -> ResultType<T> + Send + 'static,
    ) -> ResultType<T> {
        enum DispatchResult<T> {
            Complete(ResultType<T>),
            Panicked(Box<dyn std::any::Any + Send>),
        }

        let (response, receiver) = std::sync::mpsc::sync_channel(1);
        let task = Box::new(move || {
            let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
                Ok(result) => DispatchResult::Complete(result),
                Err(payload) => DispatchResult::Panicked(payload),
            };
            if response.send(result).is_err() {
                log::error!("owned-input executor caller ended before receiving its result");
            }
        });
        self.requests
            .as_ref()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("owned-input executor is retired"))?
            .send(task)
            .map_err(|_| hbb_common::anyhow::anyhow!("owned-input executor is unavailable"))?;
        match receiver.recv() {
            Ok(DispatchResult::Complete(result)) => result,
            Ok(DispatchResult::Panicked(payload)) => std::panic::resume_unwind(payload),
            Err(_) => bail!("owned-input executor ended without a result"),
        }
    }

    fn retire(&mut self) -> Result<(), String> {
        drop(self.requests.take());
        if let Some(join) = self.join.take() {
            join.join()
                .map_err(|_| "owned-input executor panicked".to_owned())?;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for OwnedInputExecutor {
    fn drop(&mut self) {
        if let Err(err) = self.retire() {
            log::error!("Could not retire owned-input executor: {err}");
            std::process::abort();
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn dispatch_windows_owned_input<T: Send + 'static>(
    action: impl FnOnce() -> ResultType<T> + Send + 'static,
) -> ResultType<T> {
    let executor = lock_input_state(&INPUT_DISPATCH_POOL, "Windows input executor ownership")
        .executor
        .as_ref()
        .map(Arc::clone)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("Windows input executor is unavailable"))?;
    executor.dispatch(action)
}

const INPUT_ADMISSION_CLOSED: usize = 1;
const INPUT_ADMISSION_OWNER: usize = 2;
static INPUT_ADMISSION: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct InputWorkAdmission {
    _private: (),
}

impl InputWorkAdmission {
    pub(crate) fn new() -> ResultType<Self> {
        let mut state = INPUT_ADMISSION.load(Ordering::Acquire);
        loop {
            if state & INPUT_ADMISSION_CLOSED != 0 {
                bail!("owned input admission is closed");
            }
            let next = state
                .checked_add(INPUT_ADMISSION_OWNER)
                .ok_or_else(|| hbb_common::anyhow::anyhow!("owned input admission exhausted"))?;
            match INPUT_ADMISSION.compare_exchange_weak(
                state, next, Ordering::AcqRel, Ordering::Acquire,
            ) {
                Ok(_) => return Ok(Self { _private: () }),
                Err(observed) => state = observed,
            }
        }
    }
}

impl Drop for InputWorkAdmission {
    fn drop(&mut self) {
        let previous = INPUT_ADMISSION.fetch_sub(INPUT_ADMISSION_OWNER, Ordering::AcqRel);
        if previous < INPUT_ADMISSION_OWNER {
            log::error!("owned input admission underflow");
            std::process::abort();
        }
    }
}

pub(crate) fn close_owned_input_admission() {
    INPUT_ADMISSION.fetch_or(INPUT_ADMISSION_CLOSED, Ordering::AcqRel);
}

pub(crate) fn owned_input_admission_is_closed() -> bool {
    INPUT_ADMISSION.load(Ordering::Acquire) & INPUT_ADMISSION_CLOSED != 0
}

pub(crate) fn owned_input_is_drained() -> bool {
    INPUT_ADMISSION.load(Ordering::Acquire) < INPUT_ADMISSION_OWNER
}

#[derive(Default)]
struct InputDispatchPool {
    users: usize,
    #[cfg(target_os = "windows")]
    executor: Option<Arc<OwnedInputExecutor>>,
}

pub(crate) struct InputDispatchLease {
    _admission: InputWorkAdmission,
}

impl InputDispatchLease {
    pub(crate) fn new() -> ResultType<Self> {
        let admission = InputWorkAdmission::new()?;
        let mut pool = lock_input_state(&INPUT_DISPATCH_POOL, "native input lifetime");
        let next = pool.users
            .checked_add(1)
            .ok_or_else(|| hbb_common::anyhow::anyhow!("native input ownership exhausted"))?;
        #[cfg(target_os = "linux")]
        if pool.users != 0 {
            let source = lock_input_state(&ENIGO, "native input readiness");
            source.as_ref()
                .ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?
                .ensure_input_ready()
                .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
        }
        if pool.users == 0 {
            let initialization = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(target_os = "windows")]
                {
                    pool.executor = Some(Arc::new(OwnedInputExecutor::spawn_with_initializer(
                        "windows-owned-input", || {
                            rdev::set_mouse_extra_info(enigo::ENIGO_INPUT_EXTRA_VALUE);
                            rdev::set_keyboard_extra_info(enigo::ENIGO_INPUT_EXTRA_VALUE);
                        },
                    ).map_err(|err| hbb_common::anyhow::anyhow!(err))?));
                    let Some(executor) = pool.executor.as_ref() else {
                        bail!("Windows input executor initialization was lost");
                    };
                    executor.dispatch(initialize_native_input)
                }
                #[cfg(target_os = "macos")]
                {
                    QUEUE.exec_sync(initialize_native_input)
                }
                #[cfg(not(any(target_os = "windows", target_os = "macos")))]
                {
                    initialize_native_input()
                }
            }));
            if !matches!(&initialization, Ok(Ok(()))) {
                retire_native_input(&mut pool);
            }
            match initialization {
                Ok(result) => result?,
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        pool.users = next;
        Ok(Self { _admission: admission })
    }
}

impl Drop for InputDispatchLease {
    fn drop(&mut self) {
        let mut pool = lock_input_state(&INPUT_DISPATCH_POOL, "native input retirement");
        if pool.users == 0 {
            log::error!("native input ownership underflow");
            std::process::abort();
        }
        if pool.users == 1 {
            retire_native_input(&mut pool);
        }
        pool.users -= 1;
    }
}

fn initialize_native_input() -> ResultType<()> {
    #[allow(unused_mut)]
    let mut enigo = Enigo::new();
    #[cfg(target_os = "linux")]
    enigo.ensure_input_ready()
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    #[cfg(target_os = "macos")]
    let virtual_input = {
        initialize_macos_rdev_metadata();
        enigo.set_ignore_flags(false);
        LAST_KEY_LEGACY_MODE.store(true, Ordering::SeqCst);
        VirtualInputState::new()?
    };
    *lock_input_state(&ENIGO, "native injector initialization") = Some(enigo);
    #[cfg(target_os = "macos")]
    VIRTUAL_INPUT_STATE.with(|state| {
        *state.try_borrow_mut().map_err(|_| {
            hbb_common::anyhow::anyhow!("macOS virtual input is borrowed during initialization")
        })? = Some(virtual_input);
        Ok::<(), hbb_common::anyhow::Error>(())
    })?;
    Ok(())
}

fn drop_native_input() -> ResultType<()> {
    #[cfg(target_os = "macos")]
    VIRTUAL_INPUT_STATE.with(|state| {
        let mut state = state.try_borrow_mut().map_err(|_| {
            hbb_common::anyhow::anyhow!("macOS virtual input is borrowed during retirement")
        })?;
        if let Some(input) = state.as_mut() {
            input.retire()?;
        }
        drop(state.take());
        Ok::<(), hbb_common::anyhow::Error>(())
    })?;
    drop(lock_input_state(&ENIGO, "native injector retirement").take());
    Ok(())
}

fn retire_native_input(_pool: &mut InputDispatchPool) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(target_os = "windows")]
        {
            if let Some(executor) = _pool.executor.as_ref() {
                executor.dispatch(drop_native_input)?;
            }
            if let Some(executor) = _pool.executor.take() {
                let mut executor = Arc::try_unwrap(executor)
                    .map_err(|_| hbb_common::anyhow::anyhow!("Windows input executor still has a borrower"))?;
                executor.retire().map_err(|err| hbb_common::anyhow::anyhow!(err))?;
            }
        }
        #[cfg(target_os = "macos")]
        {
            QUEUE.exec_sync(drop_native_input)?;
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            drop_native_input()?;
        }
        Ok::<(), hbb_common::anyhow::Error>(())
    }));
    if !matches!(result, Ok(Ok(()))) {
        log::error!("Could not prove native input retirement");
        std::process::abort();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OwnedPhysicalKey {
    Key(RdevKey),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OwnedMouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn owned_mouse_button(event: &MouseEvent) -> Option<(OwnedMouseButton, bool)> {
    let down = match event.mask & MOUSE_TYPE_MASK {
        MOUSE_TYPE_DOWN => true,
        MOUSE_TYPE_UP => false,
        _ => return None,
    };
    let button = match event.mask >> 3 {
        MOUSE_BUTTON_LEFT => OwnedMouseButton::Left,
        MOUSE_BUTTON_WHEEL => OwnedMouseButton::Middle,
        MOUSE_BUTTON_RIGHT => OwnedMouseButton::Right,
        MOUSE_BUTTON_BACK => OwnedMouseButton::Back,
        MOUSE_BUTTON_FORWARD => OwnedMouseButton::Forward,
        _ => return None,
    };
    Some((button, down))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn enigo_mouse_button(button: OwnedMouseButton) -> MouseButton {
    match button {
        OwnedMouseButton::Left => MouseButton::Left,
        OwnedMouseButton::Middle => MouseButton::Middle,
        OwnedMouseButton::Right => MouseButton::Right,
        OwnedMouseButton::Back => MouseButton::Back,
        OwnedMouseButton::Forward => MouseButton::Forward,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn physical_key_from_code(code: KeyCode) -> OwnedPhysicalKey {
    #[cfg(target_os = "linux")]
    let key = RawKey::LinuxXorgKeycode(code);
    #[cfg(target_os = "windows")]
    let key = RawKey::ScanCode(code);
    #[cfg(target_os = "macos")]
    let key = RawKey::MacVirtualKeycode(code);
    OwnedPhysicalKey::Key(RdevKey::RawKey(key))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn physical_control_key(value: i32) -> Option<OwnedPhysicalKey> {
    let key = control_key_to_rdev_key(value)?;
    #[cfg(target_os = "linux")]
    let code = rdev::linux_keycode_from_key(key)?;
    #[cfg(target_os = "macos")]
    let code = rdev::macos_keycode_from_key(key)?;
    #[cfg(target_os = "windows")]
    let code = {
        let (virtual_key, scan) = rdev::get_win_codes(key)?;
        if scan == 0 {
            return Some(OwnedPhysicalKey::Key(RdevKey::RawKey(
                RawKey::WinVirtualKeycode(virtual_key),
            )));
        }
        scan
    };
    Some(physical_key_from_code(code as KeyCode))
}

#[cfg(target_os = "windows")]
pub fn pin_owned_key_event(event: &mut KeyEvent) -> ResultType<()> {
    if event.mode.enum_value_or(KeyboardMode::Legacy) == KeyboardMode::Translate {
        if let Some(key_event::Union::Chr(code)) = &event.union {
            if code >> 16 != 0 {
                let scan = rdev::vk_to_scancode(code >> 16);
                if scan == 0 {
                    bail!("Translate physical key has no Windows scan code");
                }
                event.set_chr(scan);
            }
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn validate_owned_key_event(event: &KeyEvent) -> ResultType<()> {
    let mode = event.mode.enum_value_or(KeyboardMode::Legacy);
    if matches!(mode, KeyboardMode::Map | KeyboardMode::Translate) {
        if let Some(key_event::Union::Chr(code)) = &event.union {
            #[cfg(target_os = "linux")]
            if !(8..=255).contains(code) {
                bail!("physical key exceeds the X11 keycode range");
            }
            #[cfg(target_os = "macos")]
            if *code > u16::MAX as u32 {
                bail!("physical key exceeds the macOS keycode range");
            }
            #[cfg(target_os = "windows")]
            if mode == KeyboardMode::Translate && code >> 16 != 0 {
                if code >> 16 > 254 {
                    bail!("Translate physical key exceeds the Windows virtual-key range");
                }
            } else if *code == 0 || *code > u16::MAX as u32 {
                bail!("physical key exceeds the Windows scan-code range");
            }
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn owned_physical_key(event: &KeyEvent) -> Option<OwnedPhysicalKey> {
    match event.mode.enum_value_or(KeyboardMode::Legacy) {
        KeyboardMode::Map => match &event.union {
            Some(key_event::Union::Chr(code)) => Some(physical_key_from_code(*code as KeyCode)),
            _ => None,
        },
        KeyboardMode::Translate => match &event.union {
            Some(key_event::Union::Chr(code)) => {
                #[cfg(target_os = "windows")]
                if code >> 16 != 0 {
                    return None;
                }
                Some(physical_key_from_code(*code as KeyCode))
            }
            Some(key_event::Union::ControlKey(key)) => {
                physical_control_key(key.value())
            }
            #[cfg(target_os = "windows")]
            Some(key_event::Union::Win2winHotkey(_)) => None,
            _ => None,
        },
        _ => match &event.union {
            Some(key_event::Union::ControlKey(key)) => {
                physical_control_key(key.value())
            }
            _ => None,
        },
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn owned_physical_modifier(key: &OwnedPhysicalKey) -> Option<ControlKey> {
    let OwnedPhysicalKey::Key(key) = *key;
    #[cfg(target_os = "linux")]
    let key = match key {
        RdevKey::RawKey(RawKey::LinuxXorgKeycode(code)) => rdev::linux_key_from_code(code),
        _ => return None,
    };
    #[cfg(target_os = "windows")]
    let key = match key {
        RdevKey::RawKey(RawKey::ScanCode(code)) => rdev::win_key_from_scancode(code),
        RdevKey::RawKey(RawKey::WinVirtualKeycode(code)) => rdev::win_key_from_keycode(code),
        _ => return None,
    };
    #[cfg(target_os = "macos")]
    let key = match key {
        RdevKey::RawKey(RawKey::MacVirtualKeycode(code)) => rdev::macos_key_from_code(code),
        _ => return None,
    };
    match key {
        RdevKey::Alt => Some(ControlKey::Alt),
        RdevKey::AltGr => Some(ControlKey::RAlt),
        RdevKey::ControlLeft => Some(ControlKey::Control),
        RdevKey::ControlRight => Some(ControlKey::RControl),
        RdevKey::MetaLeft => Some(ControlKey::Meta),
        RdevKey::MetaRight => Some(ControlKey::RWin),
        RdevKey::ShiftLeft => Some(ControlKey::Shift),
        RdevKey::ShiftRight => Some(ControlKey::RShift),
        _ => None,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn control_key_to_rdev_key(value: i32) -> Option<RdevKey> {
    let key = KEY_MAP.get(&value)?;
    match key {
        Key::Alt | Key::Option => Some(RdevKey::Alt),
        Key::Backspace => Some(RdevKey::Backspace),
        Key::CapsLock => Some(RdevKey::CapsLock),
        Key::Command | Key::Meta | Key::Super | Key::Windows => Some(RdevKey::MetaLeft),
        Key::Control => Some(RdevKey::ControlLeft),
        Key::Delete => Some(RdevKey::Delete),
        Key::DownArrow => Some(RdevKey::DownArrow),
        Key::End => Some(RdevKey::End),
        Key::Escape => Some(RdevKey::Escape),
        Key::F1 => Some(RdevKey::F1),
        Key::F2 => Some(RdevKey::F2),
        Key::F3 => Some(RdevKey::F3),
        Key::F4 => Some(RdevKey::F4),
        Key::F5 => Some(RdevKey::F5),
        Key::F6 => Some(RdevKey::F6),
        Key::F7 => Some(RdevKey::F7),
        Key::F8 => Some(RdevKey::F8),
        Key::F9 => Some(RdevKey::F9),
        Key::F10 => Some(RdevKey::F10),
        Key::F11 => Some(RdevKey::F11),
        Key::F12 => Some(RdevKey::F12),
        Key::Home => Some(RdevKey::Home),
        Key::LeftArrow => Some(RdevKey::LeftArrow),
        Key::PageDown => Some(RdevKey::PageDown),
        Key::PageUp => Some(RdevKey::PageUp),
        Key::Return => Some(RdevKey::Return),
        Key::RightArrow => Some(RdevKey::RightArrow),
        Key::Shift => Some(RdevKey::ShiftLeft),
        Key::Space => Some(RdevKey::Space),
        Key::Tab => Some(RdevKey::Tab),
        Key::UpArrow => Some(RdevKey::UpArrow),
        Key::Numpad0 => Some(RdevKey::Kp0),
        Key::Numpad1 => Some(RdevKey::Kp1),
        Key::Numpad2 => Some(RdevKey::Kp2),
        Key::Numpad3 => Some(RdevKey::Kp3),
        Key::Numpad4 => Some(RdevKey::Kp4),
        Key::Numpad5 => Some(RdevKey::Kp5),
        Key::Numpad6 => Some(RdevKey::Kp6),
        Key::Numpad7 => Some(RdevKey::Kp7),
        Key::Numpad8 => Some(RdevKey::Kp8),
        Key::Numpad9 => Some(RdevKey::Kp9),
        Key::Cancel => Some(RdevKey::Cancel),
        Key::Clear => Some(RdevKey::Clear),
        Key::Pause => Some(RdevKey::Pause),
        Key::Kana => Some(RdevKey::Kana),
        Key::Hangul => Some(RdevKey::Hangul),
        Key::Junja => Some(RdevKey::Junja),
        Key::Final => Some(RdevKey::Final),
        Key::Hanja | Key::Kanji => Some(RdevKey::Hanja),
        Key::Convert => Some(RdevKey::Lang2),
        Key::Select => Some(RdevKey::Select),
        Key::Print => Some(RdevKey::Print),
        Key::Execute => Some(RdevKey::Execute),
        Key::Snapshot => Some(RdevKey::PrintScreen),
        Key::Insert => Some(RdevKey::Insert),
        Key::Help => Some(RdevKey::Help),
        Key::Sleep => Some(RdevKey::Sleep),
        Key::Separator => Some(RdevKey::Separator),
        Key::VolumeUp => Some(RdevKey::VolumeUp),
        Key::VolumeDown => Some(RdevKey::VolumeDown),
        Key::Mute => Some(RdevKey::VolumeMute),
        Key::Scroll => Some(RdevKey::ScrollLock),
        Key::NumLock => Some(RdevKey::NumLock),
        Key::RWin => Some(RdevKey::MetaRight),
        Key::Apps => Some(RdevKey::Apps),
        Key::Multiply => Some(RdevKey::KpMultiply),
        Key::Add => Some(RdevKey::KpPlus),
        Key::Subtract => Some(RdevKey::KpMinus),
        Key::Decimal => Some(RdevKey::KpDecimal),
        Key::Divide => Some(RdevKey::KpDivide),
        Key::Equals => Some(RdevKey::KpEqual),
        Key::NumpadEnter => Some(RdevKey::KpReturn),
        Key::RightShift => Some(RdevKey::ShiftRight),
        Key::RightControl => Some(RdevKey::ControlRight),
        Key::RightAlt => Some(RdevKey::AltGr),
        Key::Layout(_) | Key::Raw(_) => None,
    }
}

#[derive(Default)]
struct StateCursor {
    hcursor: Option<u64>,
    cursor_digest: Option<[u8; 32]>,
    cursor_data: Arc<Message>,
    next_protocol_cursor_id: u64,
    cached_cursor_data: BoundedCursorCache<[u8; 32], Arc<Message>>,
}

impl StateCursor {
    fn next_protocol_cursor_id(&mut self) -> ResultType<u64> {
        let next = self
            .next_protocol_cursor_id
            .checked_add(1)
            .filter(|next| *next != 0)
            .ok_or_else(|| hbb_common::anyhow::anyhow!("cursor identity space exhausted"))?;
        self.next_protocol_cursor_id = next;
        Ok(next)
    }
}

impl super::service::Reset for StateCursor {
    fn reset(&mut self) {
        *self = Default::default();
        crate::platform::reset_input_cache();
    }
}

struct StatePos {
    cursor_pos: (i32, i32),
}

impl Default for StatePos {
    fn default() -> Self {
        Self {
            cursor_pos: (INVALID_CURSOR_POS, INVALID_CURSOR_POS),
        }
    }
}

impl super::service::Reset for StatePos {
    fn reset(&mut self) {
        self.cursor_pos = (INVALID_CURSOR_POS, INVALID_CURSOR_POS);
    }
}

impl StatePos {
    #[inline]
    fn is_valid(&self) -> bool {
        self.cursor_pos.0 != INVALID_CURSOR_POS
    }

    #[inline]
    fn is_moved(&self, x: i32, y: i32) -> bool {
        self.is_valid() && (self.cursor_pos.0 != x || self.cursor_pos.1 != y)
    }
}

#[derive(Default)]
struct StateWindowFocus {
    display_idx: i32,
}

impl super::service::Reset for StateWindowFocus {
    fn reset(&mut self) {
        self.display_idx = INVALID_DISPLAY_IDX;
    }
}

impl StateWindowFocus {
    #[inline]
    fn is_valid(&self) -> bool {
        self.display_idx != INVALID_DISPLAY_IDX
    }

    #[inline]
    fn is_changed(&self, disp_idx: i32) -> bool {
        self.is_valid() && self.display_idx != disp_idx
    }
}

#[derive(Default, Clone, Copy)]
struct Input {
    conn: i32,
    time: Option<Instant>,
    x: i32,
    y: i32,
}

#[derive(Clone, Default)]
pub struct MouseCursorSub {
    inner: ConnInner,
    cached: BoundedCursorCache<u64, Arc<Message>>,
}

impl From<ConnInner> for MouseCursorSub {
    fn from(inner: ConnInner) -> Self {
        Self {
            inner,
            cached: BoundedCursorCache::default(),
        }
    }
}

impl Subscriber for MouseCursorSub {
    #[inline]
    fn id(&self) -> i32 {
        self.inner.id()
    }

    #[inline]
    fn send(&mut self, msg: Arc<Message>) {
        if let Some(message::Union::CursorData(cd)) = &msg.union {
            if let Some(cached) = self.cached.get_cloned(&cd.id) {
                self.inner.send(cached);
            } else {
                self.inner.send(msg.clone());
                let mut tmp = Message::new();
                // only send id out, require client side cache also
                tmp.set_cursor_id(cd.id);
                if let Some(rgba_bytes) = cursor_rgba_bytes(cd.width, cd.height) {
                    if !self.cached.insert(cd.id, Arc::new(tmp), rgba_bytes) {
                        log::warn!("cursor identity cache refused a bounded entry");
                    }
                }
            }
        } else {
            self.inner.send(msg);
        }
    }
}

/// How Caps Lock has to stand for this key, and whether for this key only.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn caps_lock_for(evt: &KeyEvent) -> Option<(bool, bool)> {
    use crate::keyboard::{is_letter_rdev_key, is_letter_rdev_key_ex, keycode_to_rdev_key};
    let at_viewer = evt.modifiers.contains(&ControlKey::CapsLock.into());
    match &evt.union {
        // Text is final. Caps Lock would change it again.
        Some(key_event::Union::Unicode(..)) | Some(key_event::Union::Seq(..)) => Some((false, true)),
        // On Windows, characters do not pass the keyboard.
        Some(key_event::Union::Chr(..)) if is_legacy_mode(evt) => {
            Some((cfg!(target_os = "windows") && at_viewer, true))
        }
        // A letter says how Caps Lock stands at the viewer. It stays like that here, or every key
        // would have to switch it to and fro.
        Some(key_event::Union::Chr(code)) if evt.mode == KeyboardMode::Map.into() => {
            let key = keycode_to_rdev_key(*code);
            (is_letter_rdev_key(&key) || is_letter_rdev_key_ex(&key)).then_some((at_viewer, false))
        }
        // The others do not depend on it, and Caps Lock itself is one of them.
        _ => None,
    }
}

/// What has to be undone after the key.
#[cfg(any(target_os = "windows", target_os = "linux"))]
struct LockModesHandler {
    caps_lock_changed: bool,
    num_lock_changed: bool,
}

#[cfg(target_os = "macos")]
struct LockModesHandler;

impl LockModesHandler {
    #[inline]
    fn is_modifier_enabled(key_event: &KeyEvent, modifier: ControlKey) -> bool {
        key_event.modifiers.contains(&modifier.into())
    }

    #[inline]
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    fn for_key_press(
        key_event: &KeyEvent,
        _is_numpad_key: bool,
        _state: &KeyboardState,
    ) -> ResultType<Option<Self>> {
        if !key_event.down {
            return Ok(None);
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            Self::new(key_event, _is_numpad_key, _state).map(Some)
        }
        #[cfg(target_os = "macos")]
        {
            Self::new(key_event).map(Some)
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn new(key_event: &KeyEvent, is_numpad_key: bool, state: &KeyboardState) -> ResultType<Self> {
        let caps_lock = caps_lock_for(key_event);
        let caps_lock_changed =
            caps_lock.map_or(false, |(enabled, _)| enabled != state.caps_lock_enabled());
        let local_num_enabled = match state.num_lock() {
            NumLockState::Off => false,
            NumLockState::On => true,
            NumLockState::NotPresent => bail!("required NumLock state is unavailable"),
        };
        let mut num_lock_changed = false;
        #[allow(unused)]
        let mut event_num_enabled = false;
        if is_numpad_key {
            event_num_enabled = Self::is_modifier_enabled(key_event, ControlKey::NumLock);
            num_lock_changed = event_num_enabled != local_num_enabled;
        } else if is_legacy_mode(key_event) {
            #[cfg(target_os = "windows")]
            {
                num_lock_changed =
                    should_disable_numlock(key_event) && local_num_enabled;
            }
        }
        if caps_lock_changed {
            complete_lock_key_click(RdevKey::CapsLock)?;
        }
        if num_lock_changed {
            if let Err(err) = complete_lock_key_click(RdevKey::NumLock) {
                if caps_lock_changed {
                    retry_lock_key_click(RdevKey::CapsLock);
                }
                return Err(err);
            }
        }

        Ok(Self {
            caps_lock_changed: caps_lock_changed
                && caps_lock.map_or(false, |(_, only_for_this_key)| only_for_this_key),
            num_lock_changed,
        })
    }

    #[cfg(target_os = "macos")]
    fn new(key_event: &KeyEvent) -> ResultType<Self> {
        let event_caps_enabled = Self::is_modifier_enabled(key_event, ControlKey::CapsLock);
        // CapsLock synchronization belongs to the retained virtual injector state.
        let local_caps_enabled = with_virtual_input(|input| Ok(input.capslock_down))?;
        if event_caps_enabled && !local_caps_enabled {
            press_capslock()?;
        } else if !event_caps_enabled && local_caps_enabled {
            release_capslock()?;
        }

        Ok(Self {})
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
impl Drop for LockModesHandler {
    fn drop(&mut self) {
        if self.caps_lock_changed {
            retry_lock_key_click(RdevKey::CapsLock);
        }
        if self.num_lock_changed {
            retry_lock_key_click(RdevKey::NumLock);
        }
    }
}

#[inline]
#[cfg(target_os = "windows")]
fn should_disable_numlock(evt: &KeyEvent) -> bool {
    // disable numlock if press home etc when numlock is on,
    // because we will get numpad value (7,8,9 etc) if not
    match (&evt.union, evt.mode.enum_value_or(KeyboardMode::Legacy)) {
        (Some(key_event::Union::ControlKey(ck)), KeyboardMode::Legacy) => {
            return NUMPAD_KEY_MAP.contains_key(&ck.value());
        }
        _ => {}
    }
    false
}

pub const NAME_CURSOR: &'static str = "mouse_cursor";
pub const NAME_POS: &'static str = "mouse_pos";
pub const NAME_WINDOW_FOCUS: &'static str = "window_focus";
#[derive(Clone)]
pub struct MouseCursorService {
    pub sp: ServiceTmpl<MouseCursorSub>,
}

impl Deref for MouseCursorService {
    type Target = ServiceTmpl<MouseCursorSub>;

    fn deref(&self) -> &Self::Target {
        &self.sp
    }
}

impl DerefMut for MouseCursorService {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sp
    }
}

impl MouseCursorService {
    pub fn new(name: String, need_snapshot: bool) -> Self {
        Self {
            sp: ServiceTmpl::<MouseCursorSub>::new(name, need_snapshot),
        }
    }
}

pub fn new_cursor() -> ServiceTmpl<MouseCursorSub> {
    let svc = MouseCursorService::new(NAME_CURSOR.to_owned(), true);
    ServiceTmpl::<MouseCursorSub>::repeat::<StateCursor, _, _>(&svc.clone(), 33, run_cursor);
    svc.sp
}

pub fn new_pos() -> GenericService {
    let svc = EmptyExtraFieldService::new(NAME_POS.to_owned(), false);
    GenericService::repeat::<StatePos, _, _>(&svc.clone(), 33, run_pos);
    svc.sp
}

pub fn new_window_focus() -> GenericService {
    let svc = EmptyExtraFieldService::new(NAME_WINDOW_FOCUS.to_owned(), false);
    GenericService::repeat::<StateWindowFocus, _, _>(&svc.clone(), 33, run_window_focus);
    svc.sp
}

#[inline]
fn update_last_cursor_pos(x: i32, y: i32) {
    let mut lock = LATEST_SYS_CURSOR_POS.lock().unwrap();
    if lock.1 .0 != x || lock.1 .1 != y {
        (lock.0, lock.1) = (Some(Instant::now()), (x, y))
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn recorded_cursor_pos_for_test() -> (i32, i32) {
    LATEST_SYS_CURSOR_POS.lock().unwrap().1
}

fn run_pos(sp: EmptyExtraFieldService, state: &mut StatePos) -> ResultType<()> {
    let (_, (x, y)) = *LATEST_SYS_CURSOR_POS.lock().unwrap();
    if x == INVALID_CURSOR_POS || y == INVALID_CURSOR_POS {
        return Ok(());
    }

    if state.is_moved(x, y) {
        let mut msg_out = Message::new();
        msg_out.set_cursor_position(CursorPosition {
            x,
            y,
            ..Default::default()
        });
        let exclude = {
            let lock = LATEST_PEER_INPUT_CURSOR.lock().unwrap();
            if lock.time
                .map(|time| time.elapsed() < Duration::from_millis(300))
                .unwrap_or(false)
            {
                lock.conn
            } else {
                0
            }
        };
        sp.send_without(msg_out, exclude);
    }
    state.cursor_pos = (x, y);

    sp.snapshot(|sps| {
        let mut msg_out = Message::new();
        msg_out.set_cursor_position(CursorPosition {
            x: state.cursor_pos.0,
            y: state.cursor_pos.1,
            ..Default::default()
        });
        sps.send(msg_out);
        Ok(())
    })?;
    Ok(())
}

fn run_cursor(sp: MouseCursorService, state: &mut StateCursor) -> ResultType<()> {
    if let Some(hcursor) = crate::get_cursor()? {
        // Windows cursor handles are reusable identities and animated cursors may keep one
        // handle while their pixels change, so sample their bounded bitmap every tick.
        // XFixes supplies a cursor serial; macOS supplies the seed of its complete owned
        // snapshot. Only this service's accepted state suppresses their unchanged image.
        if cfg!(target_os = "windows") || state.hcursor != Some(hcursor) {
            let mut data = crate::get_cursor_data(hcursor)?;
            let rgba_bytes = cursor_rgba_bytes(data.width, data.height)
                .filter(|expected| *expected == data.colors.len())
                .ok_or_else(|| hbb_common::anyhow::anyhow!("invalid local cursor dimensions"))?;
            let digest = cursor_data_digest(&data);
            if state.cursor_digest.as_ref() == Some(&digest) {
                state.hcursor = Some(hcursor);
            } else {
                let msg = if let Some(cached) = state.cached_cursor_data.get_cloned(&digest) {
                    super::log::trace!("Cursor data cached, hcursor: {}", hcursor);
                    cached
                } else {
                    data.id = state.next_protocol_cursor_id()?;
                    let compressed = hbb_common::compress::compress(&data.colors)?;
                    data.colors = compressed.into();
                    let mut tmp = Message::new();
                    tmp.set_cursor_data(data);
                    let msg = Arc::new(tmp);
                    if !state
                        .cached_cursor_data
                        .insert(digest, msg.clone(), rgba_bytes)
                    {
                        bail!("cursor content cache refused a bounded entry");
                    }
                    super::log::trace!("Cursor data updated, hcursor: {}", hcursor);
                    msg
                };
                state.hcursor = Some(hcursor);
                state.cursor_digest = Some(digest);
                sp.send_shared(msg.clone());
                state.cursor_data = msg;
            }
        }
    }
    sp.snapshot(|sps| {
        sps.send_shared(state.cursor_data.clone());
        Ok(())
    })?;
    Ok(())
}

fn run_window_focus(sp: EmptyExtraFieldService, state: &mut StateWindowFocus) -> ResultType<()> {
    let displays = super::display_service::get_sync_displays();
    if displays.len() <= 1 {
        return Ok(());
    }
    let disp_idx = crate::get_focused_display(displays);
    if let Some(disp_idx) = disp_idx.map(|id| id as i32) {
        if state.is_changed(disp_idx) {
            let mut misc = Misc::new();
            misc.set_follow_current_display(disp_idx as i32);
            let mut msg_out = Message::new();
            msg_out.set_misc(misc);
            sp.send(msg_out);
        }
        state.display_idx = disp_idx;
    }
    Ok(())
}

lazy_static::lazy_static! {
    static ref ENIGO: Mutex<Option<Enigo>> = Mutex::new(None);
    static ref INPUT_DISPATCH_POOL: Mutex<InputDispatchPool> = Default::default();
    static ref LATEST_PEER_INPUT_CURSOR: Arc<Mutex<Input>> = Default::default();
    static ref LATEST_SYS_CURSOR_POS: Arc<Mutex<(Option<Instant>, (i32, i32))>> = Arc::new(Mutex::new((None, (INVALID_CURSOR_POS, INVALID_CURSOR_POS))));
    // Track connections that are currently using relative mouse movement.
    // Used to disable whiteboard/cursor display for all events while in relative mode.
    static ref RELATIVE_MOUSE_CONNS: Arc<Mutex<std::collections::HashSet<i32>>> = Default::default();
}

#[inline]
fn set_relative_mouse_active(conn: i32, active: bool) {
    let mut lock = RELATIVE_MOUSE_CONNS.lock().unwrap();
    if active {
        lock.insert(conn);
    } else {
        lock.remove(&conn);
    }
}

#[inline]
fn is_relative_mouse_active(conn: i32) -> bool {
    RELATIVE_MOUSE_CONNS.lock().unwrap().contains(&conn)
}

/// Clears the relative mouse mode state for a connection.
///
/// This must be called when an authenticated connection is dropped (during connection teardown)
/// to avoid leaking the connection id in `RELATIVE_MOUSE_CONNS` (a `Mutex<HashSet<i32>>`).
/// Callers are responsible for invoking this on disconnect.
#[inline]
pub(crate) fn clear_relative_mouse_active(conn: i32) {
    set_relative_mouse_active(conn, false);
}

const MOUSE_MOVE_PROTECTION_TIMEOUT: Duration = Duration::from_millis(1_000);
// Actual diff of (x,y) is (1,1) here. But 5 may be tolerant.
const MOUSE_ACTIVE_DISTANCE: i32 = 5;

struct CursorRecorder {
    stop: std::sync::mpsc::SyncSender<()>,
    worker: thread::JoinHandle<()>,
}

static CURSOR_RECORDER: Mutex<Option<CursorRecorder>> = Mutex::new(None);

// https://github.com/rustdesk/rustdesk/issues/9729
// We need to do some special handling for macOS when using the legacy mode.
#[cfg(target_os = "macos")]
static LAST_KEY_LEGACY_MODE: AtomicBool = AtomicBool::new(true);
// We use enigo to
// 1. Simulate mouse events
// 2. Simulate the legacy mode key events
// 3. Simulate the functioin key events, like LockScreen
#[inline]
#[cfg(target_os = "macos")]
fn enigo_ignore_flags() -> bool {
    !LAST_KEY_LEGACY_MODE.load(Ordering::SeqCst)
}
#[inline]
#[cfg(target_os = "macos")]
fn set_last_legacy_mode(en: &mut Enigo, v: bool) {
    LAST_KEY_LEGACY_MODE.store(v, Ordering::SeqCst);
    en.set_ignore_flags(!v);
}

pub(super) fn try_start_record_cursor_pos() -> ResultType<()> {
    // Held for long only while a recorder that hangs is being stopped.
    let Ok(mut recorder) = CURSOR_RECORDER.try_lock() else {
        bail!("another session starts or stops the cursor recorder");
    };
    if let Some(recorder) = recorder.as_ref() {
        if !recorder.worker.is_finished() {
            return Ok(());
        }
        log::error!("The cursor recorder ended by itself; starting it again");
    }

    let (stop, receiver) = std::sync::mpsc::sync_channel::<()>(0);
    let worker = thread::Builder::new()
        .name("cursor-recorder".into())
        .spawn(move || {
            let interval = time::Duration::from_millis(33);
            let mut wait = Duration::ZERO;
            loop {
                match receiver.recv_timeout(wait) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
                let now = time::Instant::now();
                if let Some((x, y)) = crate::get_cursor_pos() {
                    update_last_cursor_pos(x, y);
                }
                wait = interval.saturating_sub(now.elapsed());
            }
        })?;
    *recorder = Some(CursorRecorder { stop, worker });
    Ok(())
}

pub(super) fn try_stop_record_cursor_pos() -> ResultType<()> {
    // Keep replacement excluded until native thread-local destruction has completed.
    let mut recorder = CURSOR_RECORDER.lock().unwrap();
    if let Some(CursorRecorder { stop, worker }) = recorder.take() {
        drop(stop);
        let result = worker.join();
        update_last_cursor_pos(INVALID_CURSOR_POS, INVALID_CURSOR_POS);
        result.map_err(|_| {
            hbb_common::anyhow::anyhow!("cursor recorder panicked during retirement")
        })?;
    }
    Ok(())
}

// mac key input must be run in main thread, otherwise crash on >= osx 10.15
#[cfg(target_os = "macos")]
lazy_static::lazy_static! {
    static ref QUEUE: Queue = Queue::main();
}

#[cfg(target_os = "macos")]
static MACOS_RDEV_METADATA: std::sync::Once = std::sync::Once::new();

#[cfg(target_os = "macos")]
fn initialize_macos_rdev_metadata() {
    MACOS_RDEV_METADATA.call_once(|| {
        rdev::set_mouse_extra_info(enigo::ENIGO_INPUT_EXTRA_VALUE);
        rdev::set_keyboard_extra_info(enigo::ENIGO_INPUT_EXTRA_VALUE);
    });
}

#[cfg(target_os = "macos")]
struct VirtualInputState {
    virtual_input: VirtualInput,
    capslock_down: bool,
}

#[cfg(target_os = "macos")]
impl VirtualInputState {
    fn new() -> ResultType<Self> {
        VirtualInput::new(
            CGEventSourceStateID::CombinedSessionState,
            // Note: `CGEventTapLocation::Session` will be affected by the mouse events.
            // When we're simulating key events, then move the physical mouse, the key events will be affected.
            // It looks like https://github.com/rustdesk/rustdesk/issues/9729#issuecomment-2432306822
            // 1. Press "Command" key in RustDesk
            // 2. Move the physical mouse
            // 3. Press "V" key in RustDesk
            // Then the controlled side just prints "v" instead of pasting.
            //
            // Changing `CGEventTapLocation::Session` to `CGEventTapLocation::HID` fixes it.
            // But we do not consider this as a bug, because it's not a common case,
            // we consider only RustDesk operates the controlled side.
            //
            // https://developer.apple.com/documentation/coregraphics/cgeventtaplocation/
            CGEventTapLocation::Session,
        )
        .map(|virtual_input| Self {
            virtual_input,
            capslock_down: false,
        })
        .map_err(|err| hbb_common::anyhow::anyhow!("could not create macOS virtual input: {err:?}"))
    }

    #[inline]
    fn simulate(&self, event_type: &EventType) -> ResultType<()> {
        Ok(self.virtual_input.simulate(&event_type)?)
    }

    fn release_capslock(&mut self) -> ResultType<()> {
        let caps_key = RdevKey::RawKey(rdev::RawKey::MacVirtualKeycode(rdev::kVK_CapsLock));
        self.simulate(&EventType::KeyRelease(caps_key))?;
        self.capslock_down = false;
        key_sleep();
        Ok(())
    }

    fn retire(&mut self) -> ResultType<()> {
        if self.capslock_down {
            if let Err(first_err) = self.release_capslock() {
                if let Err(retry_err) = self.release_capslock() {
                    bail!("macOS owned CapsLock release failed twice: first={first_err}, retry={retry_err}");
                }
                log::warn!("macOS owned CapsLock release required a retry: {first_err}");
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
std::thread_local! {
    static VIRTUAL_INPUT_STATE: std::cell::RefCell<Option<VirtualInputState>> = std::cell::RefCell::new(None);
}

#[cfg(target_os = "macos")]
fn with_virtual_input<T>(action: impl FnOnce(&mut VirtualInputState) -> ResultType<T>) -> ResultType<T> {
    VIRTUAL_INPUT_STATE.with(|state| {
        let mut state = state.try_borrow_mut()
            .map_err(|_| hbb_common::anyhow::anyhow!("macOS virtual input is already borrowed"))?;
        let input = state.as_mut()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("macOS virtual input is unavailable"))?;
        action(input)
    })
}

pub fn is_left_up(evt: &MouseEvent) -> bool {
    let buttons = evt.mask >> 3;
    let evt_type = evt.mask & MOUSE_TYPE_MASK;
    buttons == MOUSE_BUTTON_LEFT && evt_type == MOUSE_TYPE_UP
}

#[cfg(windows)]
pub(crate) fn activate_owned_screen() -> ResultType<()> {
    dispatch_windows_owned_input(|| {
        crate::platform::windows::try_change_desktop();
        let mut source = lock_input_state(&ENIGO, "Enigo state while activating the screen");
        let enigo = source.as_mut().ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?;
        enigo.mouse_move_relative(-6, -6).map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
        std::thread::sleep(Duration::from_millis(30));
        enigo.mouse_move_relative(6, 6).map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))
    })
}

#[cfg(windows)]
fn modifier_sleep() {
    // sleep for a while, this is only for keying in rdp in peer so far
    std::thread::sleep(std::time::Duration::from_nanos(1));
}

// Sleep for 8ms is enough in my tests, but we sleep 12ms to be safe.
// sleep 12ms In my test, the characters are already output in real time.
#[inline]
#[cfg(target_os = "macos")]
fn key_sleep() {
    // https://www.reddit.com/r/rustdesk/comments/1kn1w5x/typing_lags_when_connecting_to_macos_clients/
    //
    // There's a strange bug when running by `launchctl load -w /Library/LaunchAgents/abc.plist`
    // `std::thread::sleep(Duration::from_millis(20));` may sleep 90ms or more.
    // Though `/Applications/RustDesk.app/Contents/MacOS/rustdesk --server` in terminal is ok.
    let now = Instant::now();
    while now.elapsed() < Duration::from_millis(12) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[inline]
fn collect_keyboard_state(en: &mut Enigo) -> ResultType<KeyboardState> {
    en.keyboard_state()
        .map_err(|err| hbb_common::anyhow::anyhow!("Could not collect controlled keyboard state: {err}"))
}

const CONTROL_MODIFIERS: [(ControlKey, ModifierKey); 8] = [
    (ControlKey::Shift, ModifierKey::Shift),
    (ControlKey::RShift, ModifierKey::RightShift),
    (ControlKey::Alt, ModifierKey::Alt),
    (ControlKey::RAlt, ModifierKey::RightAlt),
    (ControlKey::Control, ModifierKey::Control),
    (ControlKey::RControl, ModifierKey::RightControl),
    (ControlKey::Meta, ModifierKey::Meta),
    (ControlKey::RWin, ModifierKey::RightMeta),
];

fn control_modifier(value: i32) -> Option<ModifierKey> {
    CONTROL_MODIFIERS
        .iter()
        .find_map(|(control, modifier)| (control.value() == value).then_some(*modifier))
}

fn lock_input_state<'a, T>(state: &'a Mutex<T>, context: &str) -> std::sync::MutexGuard<'a, T> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            log::error!("{context} was poisoned");
            poisoned.into_inner()
        }
    }
}

#[cfg(test)]
mod input_state_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn r_s11gv_cursor_cache_bounds_count_bytes_and_touches_lru() {
        let mut cache = BoundedCursorCache::with_limits(2, 8);
        assert!(cache.insert("first", 1, 4));
        assert!(cache.insert("second", 2, 4));
        assert_eq!(cache.get_cloned(&"first"), Some(1));
        assert!(cache.insert("third", 3, 4));
        assert_eq!(cache.get_cloned(&"second"), None);
        assert_eq!(cache.get_cloned(&"first"), Some(1));
        assert_eq!(cache.get_cloned(&"third"), Some(3));
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.rgba_bytes, 8);

        assert!(cache.insert("first", 4, 2));
        assert_eq!(cache.get_cloned(&"first"), Some(4));
        assert_eq!(cache.rgba_bytes, 6);
        assert!(!cache.insert("oversized", 5, 9));
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn r_s11gv_cursor_cache_counter_exhaustion_discards_old_identity_state() {
        let mut cache = BoundedCursorCache::with_limits(2, 8);
        assert!(cache.insert("old", 1, 4));
        cache.use_counter = u64::MAX;
        assert_eq!(cache.get_cloned(&"old"), None);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.rgba_bytes, 0);
        assert!(cache.insert("replacement", 2, 4));
        assert_eq!(cache.get_cloned(&"replacement"), Some(2));
    }

    #[test]
    fn r_s11gv_cursor_content_identity_covers_geometry_hotspot_and_rgba() {
        let mut cursor = CursorData {
            id: 99,
            hotx: 1,
            hoty: 2,
            width: 2,
            height: 2,
            colors: vec![7; 16].into(),
            ..Default::default()
        };
        let original = cursor_data_digest(&cursor);
        cursor.id = 100;
        assert_eq!(cursor_data_digest(&cursor), original);
        cursor.hotx = 0;
        assert_ne!(cursor_data_digest(&cursor), original);
        cursor.hotx = 1;
        cursor.colors = [vec![7; 15], vec![8]].concat().into();
        assert_ne!(cursor_data_digest(&cursor), original);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_lock_screen_uses_owned_meta_l_chord() {
        let expected_code = rdev::linux_keycode_from_key(RdevKey::KeyL).unwrap() as u32;
        let mut events = Vec::new();
        lock_screen_with_key_handler(|event| {
            events.push(event.clone());
            Ok(())
        })
        .unwrap();

        assert_eq!(events.len(), 4);
        assert!(matches!(
            events[0].union.as_ref(),
            Some(key_event::Union::ControlKey(key)) if key.value() == ControlKey::Meta.value()
        ));
        assert!(events[0].down);
        assert!(matches!(
            events[1].union.as_ref(),
            Some(key_event::Union::Chr(code)) if *code == expected_code
        ));
        assert_eq!(
            events[1].mode.enum_value_or(KeyboardMode::Legacy),
            KeyboardMode::Map
        );
        assert!(events[1].down);
        assert!(matches!(
            events[2].union.as_ref(),
            Some(key_event::Union::Chr(code)) if *code == expected_code
        ));
        assert!(!events[2].down);
        assert!(matches!(
            events[3].union.as_ref(),
            Some(key_event::Union::ControlKey(key)) if key.value() == ControlKey::Meta.value()
        ));
        assert!(!events[3].down);
    }

    #[test]
    fn owned_executor_initializes_once_before_actions_on_the_same_thread() {
        let calls = Arc::new(AtomicUsize::new(0));
        let threads = Arc::new(Mutex::new(Vec::new()));
        let init_calls = Arc::clone(&calls);
        let init_threads = Arc::clone(&threads);
        let executor = OwnedInputExecutor::spawn_with_initializer("input-init-test", move || {
            init_calls.fetch_add(1, Ordering::AcqRel);
            init_threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());
        })
        .unwrap();
        for _ in 0..2 {
            let action_threads = Arc::clone(&threads);
            executor
                .dispatch(move || {
                    action_threads
                        .lock()
                        .unwrap()
                        .push(std::thread::current().id());
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(calls.load(Ordering::Acquire), 1);
        let threads = threads.lock().unwrap();
        assert_eq!(threads.len(), 3);
        assert!(threads.iter().all(|thread| *thread == threads[0]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shift_is_up_for_a_character_and_down_again_for_what_follows() {
        // What reaches the keyboard for a text, with these keys down here and those held by viewers.
        let steps = |text: &str, down: &[ModifierKey], held: &[ControlKey]| {
            let mut parts = [false; 8];
            down.iter().for_each(|key| parts[*key as usize] = true);
            let mut state = KeyboardState::from_parts(parts, false, NumLockState::Off);
            let steps = std::cell::RefCell::new(Vec::new());
            // As the registry of held keys passes it on.
            let event = KeyEvent {
                modifiers: held.iter().map(|key| (*key).into()).collect(),
                ..Default::default()
            };
            let set = |key: RdevKey, down: bool| {
                steps.borrow_mut().push(format!("{}{key:?}", if down { "+" } else { "-" }));
                Ok(())
            };
            with_shift_up(&event, text, &mut state, held, set, || {
                steps.borrow_mut().push(text.to_owned());
                Ok(())
            })
            .unwrap();
            steps.into_inner().join(" ")
        };
        use ControlKey::{Control, RShift, Shift};
        assert_eq!(steps("/", &[ModifierKey::Shift], &[Shift]), "-ShiftLeft / +ShiftLeft");
        assert_eq!(steps("/", &[ModifierKey::RightShift], &[RShift]), "-ShiftRight / +ShiftRight");
        // The person at this computer lets go of his own key.
        assert_eq!(steps("/", &[ModifierKey::Shift], &[]), "-ShiftLeft /");
        assert_eq!(steps("A", &[ModifierKey::Shift], &[Shift]), "A");
        assert_eq!(steps("a", &[], &[]), "a");
        assert_eq!(steps("z", &[ModifierKey::Control, ModifierKey::Shift], &[Control, Shift]), "z");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn caps_lock_follows_the_letters_of_the_viewer_and_spares_text() {
        let event = |mode: KeyboardMode, union, at_viewer| {
            let mut event = KeyEvent { mode: mode.into(), union: Some(union), ..Default::default() };
            if at_viewer {
                event.modifiers.push(ControlKey::CapsLock.into());
            }
            event
        };
        let code = |key| key_event::Union::Chr(rdev::linux_keycode_from_key(key).unwrap());
        for at_viewer in [false, true] {
            let letter = event(KeyboardMode::Map, code(RdevKey::KeyA), at_viewer);
            assert_eq!(caps_lock_for(&letter), Some((at_viewer, false)));
            // What was typed as "A" is an "A".
            let character = event(KeyboardMode::Legacy, key_event::Union::Chr('A' as u32), at_viewer);
            assert_eq!(caps_lock_for(&character), Some((false, true)));
            let text = event(KeyboardMode::Translate, key_event::Union::Seq("A".to_owned()), at_viewer);
            assert_eq!(caps_lock_for(&text), Some((false, true)));
        }
        // Its own key switches it, and nothing may switch it back.
        for key in [RdevKey::CapsLock, RdevKey::F1, RdevKey::LeftArrow] {
            assert_eq!(caps_lock_for(&event(KeyboardMode::Map, code(key), false)), None);
        }
        let control = key_event::Union::ControlKey(ControlKey::CapsLock.into());
        assert_eq!(caps_lock_for(&event(KeyboardMode::Legacy, control, false)), None);
    }

    #[test]
    fn the_cursor_does_not_come_back_to_the_viewer_that_moves_it() {
        use crate::server::connection::{control_egress_channel, ControlEgressItem};
        use hbb_common::futures::FutureExt;
        let service = EmptyExtraFieldService::new(NAME_POS.to_owned(), false);
        let mut viewers: Vec<_> = [7, 9]
            .into_iter()
            .map(|id| {
                let (sender, receiver) = control_egress_channel();
                service.sp.on_subscribe(ConnInner::with_audio(id, Some(sender), None, None));
                receiver
            })
            .collect();
        let mut state = StatePos { cursor_pos: (0, 0) };
        // The places that both viewers are told when the cursor has moved there.
        let mut moved_to = |x| {
            *LATEST_SYS_CURSOR_POS.lock().unwrap() = (None, (x, -17));
            run_pos(service.clone(), &mut state).unwrap();
            let told = |viewer: &mut crate::server::connection::ControlEgressReceiver| -> Vec<i32> {
                std::iter::from_fn(|| viewer.recv().now_or_never().flatten())
                    .map(|item| match item {
                        ControlEgressItem::Message(message) => message.cursor_position().x,
                        ControlEgressItem::Failed(_) => panic!("the queue of the viewer has failed"),
                    })
                    .collect()
            };
            viewers.iter_mut().map(told).collect::<Vec<Vec<i32>>>()
        };
        let nobody: Vec<Vec<i32>> = vec![vec![], vec![]];
        *LATEST_PEER_INPUT_CURSOR.lock().unwrap() = Input::default();
        moved_to(1);
        assert_eq!(moved_to(20), [vec![20], vec![20]]);
        assert_eq!(moved_to(20), nobody);
        update_latest_input_cursor_time(7);
        assert_eq!(moved_to(21), [vec![], vec![21]]);
        update_latest_input_cursor_time(9);
        assert_eq!(moved_to(22), [vec![22], vec![]]);
        // What moves later was not moved by that viewer.
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(moved_to(23), [vec![23], vec![23]]);
        assert_eq!(moved_to(INVALID_CURSOR_POS), nobody);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs an X server: runs in the VM with --native-tests x11"]
    fn native_x11_lock_keys_stand_as_the_key_needs_them() {
        use hbb_common::x11::xlib;
        // XkbUseCoreKbd, which the crate does not have.
        const CORE_KEYBOARD: u32 = 0x100;
        const CAPS: u32 = 1 << 1;
        const NUM: u32 = 1 << 4;
        let display = unsafe { xlib::XOpenDisplay(std::ptr::null()) };
        assert!(!display.is_null());
        let mut enigo = Enigo::new();
        let mut locks = || {
            let state = collect_keyboard_state(&mut enigo).unwrap();
            (state, state.caps_lock_enabled(), state.num_lock() == NumLockState::On)
        };
        let event = |mode: KeyboardMode, union, locks: (bool, bool), down| {
            let mut event = KeyEvent { mode: mode.into(), union: Some(union), down, ..Default::default() };
            if locks.0 { event.modifiers.push(ControlKey::CapsLock.into()); }
            if locks.1 { event.modifiers.push(ControlKey::NumLock.into()); }
            event
        };
        let letter = || key_event::Union::Chr(rdev::linux_keycode_from_key(RdevKey::KeyA).unwrap());
        for (caps, num) in [(false, false), (false, true), (true, false), (true, true)] {
            let viewer = (!caps, !num);
            for down in [false, true] {
                // What is typed, and how both keys have to stand for it and after it.
                for (what, event, is_numpad, during, after) in [
                    ("letter", event(KeyboardMode::Map, letter(), viewer, down), false, (!caps, num), (!caps, num)),
                    ("text", event(KeyboardMode::Translate, key_event::Union::Seq("A".to_owned()), viewer, down),
                        false, (false, num), (caps, num)),
                    ("numpad", event(KeyboardMode::Legacy, key_event::Union::ControlKey(ControlKey::Numpad1.into()),
                        viewer, down), true, (caps, !num), (caps, num)),
                ] {
                    let values = if caps { CAPS } else { 0 } | if num { NUM } else { 0 };
                    unsafe {
                        assert_ne!(xlib::XkbLockModifiers(display, CORE_KEYBOARD, CAPS | NUM, values), 0);
                        xlib::XSync(display, 0);
                    }
                    let (state, ..) = locks();
                    let held = LockModesHandler::for_key_press(&event, is_numpad, &state).unwrap();
                    let (_, caps_now, num_now) = locks();
                    let (during, after) = if down { (during, after) } else { ((caps, num), (caps, num)) };
                    assert_eq!((caps_now, num_now), during, "{what} caps={caps} num={num} down={down}");
                    drop(held);
                    let (_, caps_now, num_now) = locks();
                    assert_eq!((caps_now, num_now), after, "after {what} caps={caps} num={num} down={down}");
                }
            }
        }
        unsafe { xlib::XCloseDisplay(display); }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn temporary_modifier_setup_failure_releases_prior_downs() {
        let operations = Arc::new(Mutex::new(Vec::new()));
        let attempts = Arc::new(AtomicUsize::new(0));
        let press_operations = Arc::clone(&operations);
        let press_attempts = Arc::clone(&attempts);
        let release_operations = Arc::clone(&operations);
        let result = press_temporary_keys_with(
            &[RdevKey::ShiftLeft, RdevKey::ControlLeft],
            "test modifier",
            move |key| {
                press_operations.lock().unwrap().push((true, key));
                if press_attempts.fetch_add(1, Ordering::AcqRel) == 1 {
                    bail!("injected second-modifier failure");
                }
                Ok(())
            },
            move |key| {
                release_operations.lock().unwrap().push((false, key));
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(
            *operations.lock().unwrap(),
            vec![
                (true, RdevKey::ShiftLeft),
                (true, RdevKey::ControlLeft),
                (false, RdevKey::ShiftLeft),
            ]
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn temporary_modifier_action_failure_releases_every_down_in_reverse() {
        let operations = Arc::new(Mutex::new(Vec::new()));
        let press_operations = Arc::clone(&operations);
        let release_operations = Arc::clone(&operations);
        let result: ResultType<()> = with_temporary_keys_with(
            &[RdevKey::ShiftLeft, RdevKey::ControlLeft],
            "test modifier",
            move |key| {
                press_operations.lock().unwrap().push((true, key));
                Ok(())
            },
            || bail!("injected semantic action failure"),
            move |key| {
                release_operations.lock().unwrap().push((false, key));
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(
            *operations.lock().unwrap(),
            vec![
                (true, RdevKey::ShiftLeft),
                (true, RdevKey::ControlLeft),
                (false, RdevKey::ControlLeft),
                (false, RdevKey::ShiftLeft),
            ]
        );
    }

    #[test]
    fn poisoned_input_state_is_recovered_without_a_second_panic() {
        let state = Arc::new(Mutex::new(0usize));
        let poison = Arc::clone(&state);
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison input state");
        })
        .join();

        *lock_input_state(&state, "test input state") = 1;
        assert_eq!(*lock_input_state(&state, "test input state"), 1);
    }

}

fn fix_modifiers(
    modifiers: &[EnumOrUnknown<ControlKey>],
    state: &mut KeyboardState,
    ck: i32,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    for (control, modifier) in CONTROL_MODIFIERS {
        if ck == control.value() || !state.modifier_down(modifier)
            || modifiers.contains(&EnumOrUnknown::new(control))
            || preserve_modifiers.contains(&control)
        {
            continue;
        }
        #[cfg(windows)]
        if control == ControlKey::Control && state.modifier_family_down(ModifierKey::Alt) {
            // Keep the synthetic Control associated with a retained AltGr press.
            continue;
        }
        simulate_(&EventType::KeyRelease(modifier.rdev_key()))?;
        state.record_modifier(modifier, false);
        log::debug!("Fixed {:?}", modifier);
    }
    Ok(())
}

// Update time to avoid send cursor position event to the peer.
// See `run_pos` --> `set_cursor_position` --> `exclude`
#[inline]
pub fn update_latest_input_cursor_time(conn: i32) {
    let mut lock = LATEST_PEER_INPUT_CURSOR.lock().unwrap();
    lock.conn = conn;
    lock.time = Some(Instant::now());
}

#[inline]
fn get_last_input_cursor_pos() -> (i32, i32) {
    let lock = LATEST_PEER_INPUT_CURSOR.lock().unwrap();
    (lock.x, lock.y)
}

// check if mouse is moved by the controlled side user to make controlled side has higher mouse priority than remote.
fn active_mouse_(_conn: i32) -> bool {
    true
    /* this method is buggy (not working on macOS, making fast moving mouse event discarded here) and added latency (this is blocking way, must do in async way), so we disable it for now
    // out of time protection
    if LATEST_SYS_CURSOR_POS
        .lock()
        .unwrap()
        .0
        .map(|t| t.elapsed() > MOUSE_MOVE_PROTECTION_TIMEOUT)
        .unwrap_or(true)
    {
        return true;
    }

    // last conn input may be protected
    if LATEST_PEER_INPUT_CURSOR.lock().unwrap().conn != conn {
        return false;
    }

    let in_active_dist = |a: i32, b: i32| -> bool { (a - b).abs() < MOUSE_ACTIVE_DISTANCE };

    // Check if input is in valid range
    match crate::get_cursor_pos() {
        Some((x, y)) => {
            let (last_in_x, last_in_y) = get_last_input_cursor_pos();
            let mut can_active = in_active_dist(last_in_x, x) && in_active_dist(last_in_y, y);
            // The cursor may not have been moved to last input position if system is busy now.
            // While this is not a common case, we check it again after some time later.
            if !can_active {
                // 100 micros may be enough for system to move cursor.
                // Mouse inputs on macOS are asynchronous. 1. Put in a queue to process in main thread. 2. Send event async.
                // More reties are needed on macOS.
                #[cfg(not(target_os = "macos"))]
                let retries = 10;
                #[cfg(target_os = "macos")]
                let retries = 100;
                #[cfg(not(target_os = "macos"))]
                let sleep_interval: u64 = 10;
                #[cfg(target_os = "macos")]
                let sleep_interval: u64 = 30;
                for _retry in 0..retries {
                    std::thread::sleep(std::time::Duration::from_micros(sleep_interval));
                    // Sleep here can also somehow suppress delay accumulation.
                    if let Some((x2, y2)) = crate::get_cursor_pos() {
                        let (last_in_x, last_in_y) = get_last_input_cursor_pos();
                        can_active = in_active_dist(last_in_x, x2) && in_active_dist(last_in_y, y2);
                        if can_active {
                            break;
                        }
                    }
                }
            }
            if !can_active {
                let mut lock = LATEST_PEER_INPUT_CURSOR.lock().unwrap();
                lock.x = INVALID_CURSOR_POS / 2;
                lock.y = INVALID_CURSOR_POS / 2;
            }
            can_active
        }
        None => true,
    }
    */
}

fn handle_pointer_(evt: &PointerDeviceEvent, conn: i32) -> ResultType<()> {
    if !active_mouse_(conn) {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    let preserve_control = evt.modifiers.iter().any(|modifier| {
        modifier.value() == ControlKey::Control.value()
            || modifier.value() == ControlKey::RControl.value()
    });
    match &evt.union {
        Some(TouchEvent(evt)) => match &evt.union {
            Some(ScaleUpdate(_scale_evt)) => {
                #[cfg(target_os = "windows")]
                handle_scale(_scale_evt.scale, preserve_control)?;
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

fn handle_mouse_(
    evt: &MouseEvent,
    conn: i32,
    _username: String,
    _argb: u32,
    simulate: bool,
    _show_cursor: bool,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    if simulate {
        handle_mouse_simulation_(evt, conn, preserve_modifiers)?;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let evt_type = evt.mask & MOUSE_TYPE_MASK;
        // Relative (delta) mouse events do not include absolute coordinates, so
        // whiteboard/cursor rendering must be disabled during relative mode to prevent
        // incorrect cursor/whiteboard updates. We check both is_relative_mouse_active(conn)
        // (connection already in relative mode from prior events) and evt_type (current
        // event is relative) to guard against the first relative event before the flag is set.
        if _show_cursor && !is_relative_mouse_active(conn) && evt_type != MOUSE_TYPE_MOVE_RELATIVE {
            handle_mouse_show_cursor_(evt, conn, _username, _argb);
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn simulate_mouse_button(button: OwnedMouseButton, down: bool) -> ResultType<()> {
    let mut source = lock_input_state(&ENIGO, "Enigo state while handling a mouse button");
    let en = source.as_mut().ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?;
    let result = if down {
        en.mouse_down(enigo_mouse_button(button))
    } else {
        en.mouse_up(enigo_mouse_button(button))
    };
    result.map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))
}

fn handle_mouse_simulation_(
    evt: &MouseEvent,
    conn: i32,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    if !active_mouse_(conn) {
        return Ok(());
    }

    #[cfg(windows)]
    crate::platform::windows::try_change_desktop();
    let evt_type = evt.mask & MOUSE_TYPE_MASK;
    let mut source = lock_input_state(&ENIGO, "Enigo state while handling mouse input");
    let en = source.as_mut().ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?;
    #[cfg(target_os = "linux")]
    en.ensure_input_ready()
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    #[cfg(target_os = "macos")]
    en.set_ignore_flags(enigo_ignore_flags());
    #[cfg(not(target_os = "macos"))]
    let mut to_press = Vec::new();
    if evt_type == MOUSE_TYPE_DOWN {
        let mut state = collect_keyboard_state(en)?;
        fix_modifiers(&evt.modifiers[..], &mut state, 0, preserve_modifiers)?;
        #[cfg(target_os = "macos")]
        en.reset_flag();
        for ref ck in evt.modifiers.iter() {
            if let Some(key) = KEY_MAP.get(&ck.value()) {
                #[cfg(target_os = "macos")]
                en.add_flag(key);
                #[cfg(not(target_os = "macos"))]
                if key != &Key::CapsLock && key != &Key::NumLock {
                    let modifier = ck.enum_value_or(ControlKey::Unknown);
                    if let Some(key) = control_modifier(ck.value()) {
                        if !preserve_modifiers.contains(&modifier) && !state.modifier_down(key)
                            && !to_press.contains(&key.rdev_key())
                        {
                            to_press.push(key.rdev_key());
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let to_release = press_temporary_keys(&to_press, "mouse modifier")?;
    let action_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut action_result = Ok(());
        match evt_type {
            MOUSE_TYPE_MOVE => {
                // Switching back to absolute movement implicitly disables relative mouse mode.
                set_relative_mouse_active(conn, false);
                en.mouse_move_to(evt.x, evt.y)
                    .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                *LATEST_PEER_INPUT_CURSOR.lock().unwrap() = Input {
                    conn,
                    time: Some(Instant::now()),
                    x: evt.x,
                    y: evt.y,
                };
            }
            // MOUSE_TYPE_MOVE_RELATIVE: Relative mouse movement for gaming/3D applications.
            // Each client independently decides whether to use relative mode.
            // Multiple clients can mix absolute and relative movements without conflict,
            // as the server simply applies the delta to the current cursor position.
            MOUSE_TYPE_MOVE_RELATIVE => {
                set_relative_mouse_active(conn, true);
                // Clamp delta to prevent extreme/malicious values from reaching OS APIs.
                // This matches the Flutter client's kMaxRelativeMouseDelta constant.
                const MAX_RELATIVE_MOUSE_DELTA: i32 = 10000;
                let dx = evt
                    .x
                    .clamp(-MAX_RELATIVE_MOUSE_DELTA, MAX_RELATIVE_MOUSE_DELTA);
                let dy = evt
                    .y
                    .clamp(-MAX_RELATIVE_MOUSE_DELTA, MAX_RELATIVE_MOUSE_DELTA);
                en.mouse_move_relative(dx, dy)
                    .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                // Get actual cursor position after relative movement for tracking
                if let Some((x, y)) = crate::get_cursor_pos() {
                    *LATEST_PEER_INPUT_CURSOR.lock().unwrap() = Input {
                        conn,
                        time: Some(Instant::now()),
                        x,
                        y,
                    };
                }
            }
            MOUSE_TYPE_DOWN | MOUSE_TYPE_UP => {
                if let Some((button, down)) = owned_mouse_button(evt) {
                    let result = if down {
                        en.mouse_down(enigo_mouse_button(button))
                    } else {
                        en.mouse_up(enigo_mouse_button(button))
                    };
                    action_result =
                        result.map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()));
                }
            }
            MOUSE_TYPE_WHEEL | MOUSE_TYPE_TRACKPAD => {
                validate_scroll_delta(evt.x)?;
                validate_scroll_delta(evt.y)?;
                #[allow(unused_mut)]
                let mut x = evt
                    .x
                    .checked_neg()
                    .ok_or_else(|| hbb_common::anyhow::anyhow!("horizontal scroll overflow"))?;
                #[allow(unused_mut)]
                let mut y = evt.y;
                #[cfg(not(windows))]
                {
                    y = y
                        .checked_neg()
                        .ok_or_else(|| hbb_common::anyhow::anyhow!("vertical scroll overflow"))?;
                }

                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let is_track_pad = evt_type == MOUSE_TYPE_TRACKPAD;

                #[cfg(target_os = "macos")]
                {
                    // TODO: support track pad on win.

                    // fix shift + scroll(down/up)
                    if !is_track_pad
                        && evt
                            .modifiers
                            .contains(&EnumOrUnknown::new(ControlKey::Shift))
                    {
                        x = y;
                        y = 0;
                    }

                    if x != 0 {
                        en.mouse_scroll_x(x, is_track_pad)
                            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                    }
                    if y != 0 {
                        en.mouse_scroll_y(y, is_track_pad)
                            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                    }
                }

                #[cfg(windows)]
                if !is_track_pad {
                    x = x.checked_mul(WHEEL_DELTA as i32).ok_or_else(|| {
                        hbb_common::anyhow::anyhow!("horizontal wheel scaling overflow")
                    })?;
                    y = y.checked_mul(WHEEL_DELTA as i32).ok_or_else(|| {
                        hbb_common::anyhow::anyhow!("vertical wheel scaling overflow")
                    })?;
                }

                #[cfg(not(target_os = "macos"))]
                {
                    if y != 0 {
                        en.mouse_scroll_y(y)
                            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                    }
                    if x != 0 {
                        en.mouse_scroll_x(x)
                            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
                    }
                }
            }
            _ => {}
        }
        action_result
    }));
    #[cfg(not(target_os = "macos"))]
    release_temporary_keys(&to_release, "mouse modifier")?;
    match action_result {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn handle_mouse_show_cursor_(evt: &MouseEvent, conn: i32, username: String, argb: u32) {
    let buttons = evt.mask >> 3;
    let evt_type = evt.mask & MOUSE_TYPE_MASK;
    match evt_type {
        MOUSE_TYPE_MOVE => {
            whiteboard::update_whiteboard_cursor(
                conn,
                whiteboard::Cursor {
                    x: evt.x as _,
                    y: evt.y as _,
                    argb,
                    btns: 0,
                    text: username,
                },
            );
        }
        MOUSE_TYPE_UP => {
            if buttons == MOUSE_BUTTON_LEFT {
                // Some clients intentionally send button events without coordinates.
                // Fall back to the last known cursor position to avoid jumping to (0, 0).
                // TODO(protocol): (0, 0) is a valid screen coordinate. Consider using a dedicated
                // sentinel value (e.g. INVALID_CURSOR_POS) or a protocol-level flag to distinguish
                // "coordinates not provided" from "coordinates are (0, 0)". Impact is minor since
                // this only affects whiteboard rendering and clicking exactly at (0, 0) is rare.
                let (x, y) = if evt.x == 0 && evt.y == 0 {
                    get_last_input_cursor_pos()
                } else {
                    (evt.x, evt.y)
                };
                whiteboard::update_whiteboard_cursor(
                    conn,
                    whiteboard::Cursor {
                        x: x as _,
                        y: y as _,
                        argb,
                        btns: buttons,
                        text: username,
                    },
                );
            }
        }
        _ => {}
    }
}

#[cfg(target_os = "windows")]
fn handle_scale(scale: i32, preserve_control: bool) -> ResultType<()> {
    let mut source = lock_input_state(&ENIGO, "Enigo state while handling mouse scale input");
    let en = source.as_mut().ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?;
    if scale == 0 {
        return Ok(());
    }
    if preserve_control {
        return en
            .mouse_scroll_y(scale)
            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()));
    }
    simulate_(&EventType::KeyPress(RdevKey::ControlLeft))?;
    let scroll_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        en.mouse_scroll_y(scale)
            .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))
    }));
    if let Err(first_err) = simulate_(&EventType::KeyRelease(RdevKey::ControlLeft)) {
        if let Err(retry_err) = simulate_(&EventType::KeyRelease(RdevKey::ControlLeft)) {
            log::error!(
                "Could not prove gesture Control release: first={first_err}, retry={retry_err}"
            );
            std::process::abort();
        }
        log::warn!("gesture Control release required a retry: {first_err}");
    }
    match scroll_result {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

pub fn is_enter(evt: &KeyEvent) -> bool {
    if let Some(key_event::Union::ControlKey(ck)) = evt.union {
        if ck.value() == ControlKey::Return.value() || ck.value() == ControlKey::NumpadEnter.value()
        {
            return true;
        }
    }
    return false;
}

fn lock_screen_with_key_handler(
    mut key_handler: impl FnMut(&KeyEvent) -> ResultType<()>,
) -> ResultType<()> {
    cfg_if::cfg_if! {
    if #[cfg(target_os = "linux")] {
        let code = rdev::linux_keycode_from_key(RdevKey::KeyL)
            .ok_or_else(|| hbb_common::anyhow::anyhow!("Linux lock key has no keycode"))?;
        dispatch_physical_lock_chord(&mut key_handler, &[ControlKey::Meta], code as u32)?;
    } else if #[cfg(target_os = "macos")] {
        let code = rdev::macos_keycode_from_key(RdevKey::KeyQ)
            .ok_or_else(|| hbb_common::anyhow::anyhow!("macOS lock key has no keycode"))?;
        dispatch_physical_lock_chord(
            &mut key_handler,
            &[ControlKey::Meta, ControlKey::Control],
            code as u32,
        )?;
    } else if #[cfg(target_os = "windows")] {
        crate::platform::lock_workstation()?;
    }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn dispatch_physical_lock_chord(
    key_handler: &mut impl FnMut(&KeyEvent) -> ResultType<()>,
    modifiers: &[ControlKey],
    keycode: u32,
) -> ResultType<()> {
    for modifier in modifiers {
        let mut event = KeyEvent::new();
        event.set_control_key(*modifier);
        event.down = true;
        key_handler(&event)?;
    }
    let mut key = KeyEvent::new();
    key.mode = KeyboardMode::Map.into();
    key.set_chr(keycode);
    key.down = true;
    key_handler(&key)?;
    key.down = false;
    key_handler(&key)?;
    for modifier in modifiers.iter().rev() {
        let mut event = KeyEvent::new();
        event.set_control_key(*modifier);
        event.down = false;
        key_handler(&event)?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn handle_owned_mouse(
    evt: &MouseEvent,
    conn: i32,
    username: String,
    argb: u32,
    simulate: bool,
    show_cursor: bool,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    handle_mouse_(
        evt,
        conn,
        username,
        argb,
        simulate,
        show_cursor,
        preserve_modifiers,
    )
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn release_owned_mouse_button(button: OwnedMouseButton) -> ResultType<()> {
    simulate_mouse_button(button, false)
}

#[cfg(target_os = "windows")]
pub fn release_owned_mouse_button(button: OwnedMouseButton) -> ResultType<()> {
    dispatch_windows_owned_input(move || simulate_mouse_button(button, false))
}

#[cfg(target_os = "macos")]
pub fn release_owned_mouse_button(button: OwnedMouseButton) -> ResultType<()> {
    QUEUE.exec_sync(move || {
        initialize_macos_rdev_metadata();
        simulate_mouse_button(button, false)
    })
}

#[cfg(target_os = "windows")]
pub fn handle_owned_mouse(
    evt: &MouseEvent,
    conn: i32,
    username: String,
    argb: u32,
    simulate: bool,
    show_cursor: bool,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    let evt = evt.clone();
    let preserve_modifiers = preserve_modifiers.to_vec();
    dispatch_windows_owned_input(move || {
        handle_mouse_(
            &evt,
            conn,
            username,
            argb,
            simulate,
            show_cursor,
            &preserve_modifiers,
        )
    })
}

#[cfg(target_os = "macos")]
pub fn handle_owned_mouse(
    evt: &MouseEvent,
    conn: i32,
    username: String,
    argb: u32,
    simulate: bool,
    show_cursor: bool,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    let evt = evt.clone();
    let preserve_modifiers = preserve_modifiers.to_vec();
    QUEUE.exec_sync(move || {
        initialize_macos_rdev_metadata();
        handle_mouse_(
            &evt,
            conn,
            username,
            argb,
            simulate,
            show_cursor,
            &preserve_modifiers,
        )
    })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn handle_owned_pointer(evt: &PointerDeviceEvent, conn: i32) -> ResultType<()> {
    handle_pointer_(evt, conn)
}

#[cfg(target_os = "windows")]
pub fn handle_owned_pointer(evt: &PointerDeviceEvent, conn: i32) -> ResultType<()> {
    let evt = evt.clone();
    dispatch_windows_owned_input(move || handle_pointer_(&evt, conn))
}

#[cfg(target_os = "macos")]
pub fn handle_owned_pointer(evt: &PointerDeviceEvent, conn: i32) -> ResultType<()> {
    let evt = evt.clone();
    QUEUE.exec_sync(move || {
        initialize_macos_rdev_metadata();
        handle_pointer_(&evt, conn)
    })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn release_owned_physical_key(key: &OwnedPhysicalKey) -> ResultType<()> {
    simulate_physical_key(*key, false)
}

#[cfg(target_os = "windows")]
pub fn release_owned_physical_key(key: &OwnedPhysicalKey) -> ResultType<()> {
    let key = *key;
    dispatch_windows_owned_input(move || {
        crate::platform::windows::try_change_desktop();
        simulate_physical_key(key, false)
    })
}

#[cfg(target_os = "macos")]
pub fn release_owned_physical_key(key: &OwnedPhysicalKey) -> ResultType<()> {
    let key = *key;
    let result = QUEUE.exec_sync(move || {
        initialize_macos_rdev_metadata();
        simulate_physical_key(key, false)
    });
    key_sleep();
    result
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn handle_owned_key(evt: &KeyEvent, preserve_modifiers: &[ControlKey]) -> ResultType<()> {
    handle_key_with_preserved_modifiers(evt, preserve_modifiers)
}

#[cfg(target_os = "windows")]
pub fn handle_owned_key(evt: &KeyEvent, preserve_modifiers: &[ControlKey]) -> ResultType<()> {
    let evt = evt.clone();
    let preserve_modifiers = preserve_modifiers.to_vec();
    dispatch_windows_owned_input(move || {
        handle_key_with_preserved_modifiers(&evt, &preserve_modifiers)
    })
}

#[cfg(target_os = "macos")]
pub fn handle_owned_key(evt: &KeyEvent, preserve_modifiers: &[ControlKey]) -> ResultType<()> {
    let evt = evt.clone();
    let preserve_modifiers = preserve_modifiers.to_vec();
    let result = QUEUE.exec_sync(move || {
        initialize_macos_rdev_metadata();
        handle_key_with_preserved_modifiers(&evt, &preserve_modifiers)
    });
    key_sleep();
    result
}

pub fn handle_owned_lock_screen(
    key_handler: impl FnMut(&KeyEvent) -> ResultType<()>,
) -> ResultType<()> {
    lock_screen_with_key_handler(key_handler)
}

fn sim_rdev_rawkey_position(code: KeyCode, keydown: bool) -> ResultType<()> {
    simulate_physical_key(physical_key_from_code(code), keydown)
}

fn simulate_physical_key(key: OwnedPhysicalKey, keydown: bool) -> ResultType<()> {
    let OwnedPhysicalKey::Key(key) = key;
    #[cfg(target_os = "windows")]
    if let RdevKey::RawKey(RawKey::WinVirtualKeycode(code)) = key {
        let code = u16::try_from(code)
            .map_err(|_| hbb_common::anyhow::anyhow!("owned virtual key exceeds Windows range"))?;
        return rdev::simulate_code(Some(code), None, keydown)
            .map_err(|err| hbb_common::anyhow::anyhow!("input dispatch failed: {err:?}"));
    }
    let event_type = if keydown {
        EventType::KeyPress(key)
    } else {
        EventType::KeyRelease(key)
    };
    simulate_(&event_type)
}

#[inline]
#[cfg(target_os = "macos")]
fn simulate_(event_type: &EventType) -> ResultType<()> {
    with_virtual_input(|input| input.simulate(event_type))
}

#[inline]
#[cfg(target_os = "macos")]
fn press_capslock() -> ResultType<()> {
    let caps_key = RdevKey::RawKey(rdev::RawKey::MacVirtualKeycode(rdev::kVK_CapsLock));
    with_virtual_input(|input| {
        input.capslock_down = true;
        if let Err(err) = input.simulate(&EventType::KeyPress(caps_key)) {
            input.capslock_down = false;
            return Err(err);
        }
        key_sleep();
        Ok(())
    })
}

#[cfg(target_os = "macos")]
#[inline]
fn release_capslock() -> ResultType<()> {
    with_virtual_input(VirtualInputState::release_capslock)
}

#[cfg(not(target_os = "macos"))]
#[inline]
fn simulate_(event_type: &EventType) -> ResultType<()> {
    #[cfg(target_os = "linux")]
    if !crate::platform::linux::is_x11() {
        return crate::platform::linux::wayland::simulate_key(event_type);
    }
    rdev::simulate(event_type)
        .map_err(|err| hbb_common::anyhow::anyhow!("input dispatch failed: {err:?}"))
}

#[cfg(target_os = "windows")]
fn complete_lock_key_click(key: RdevKey) -> ResultType<()> {
    let scan = rdev::win_scancode_from_key(key)
        .ok_or_else(|| hbb_common::anyhow::anyhow!("lock key has no Windows scan code"))?;
    windows_complete_scan_click(scan as u32)
}

#[cfg(target_os = "linux")]
fn complete_lock_key_click(key: RdevKey) -> ResultType<()> {
    simulate_(&EventType::KeyPress(key))?;
    if let Err(first_err) = simulate_(&EventType::KeyRelease(key)) {
        if let Err(retry_err) = simulate_(&EventType::KeyRelease(key)) {
            log::error!("Could not prove lock-key release: first={first_err}, retry={retry_err}");
            std::process::abort();
        }
        log::warn!("lock-key release required a retry: {first_err}");
    }
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn retry_lock_key_click(key: RdevKey) {
    if let Err(first_err) = complete_lock_key_click(key) {
        if let Err(retry_err) = complete_lock_key_click(key) {
            log::error!("Could not restore lock-key state: first={first_err}, retry={retry_err}");
            std::process::abort();
        }
        log::warn!("lock-key restoration required a retry: {first_err}");
    }
}

#[inline]
fn char_value_to_key(value: u32) -> Key {
    Key::Layout(std::char::from_u32(value).unwrap_or('\0'))
}

fn map_keyboard_mode(evt: &KeyEvent) -> ResultType<()> {
    sim_rdev_rawkey_position(evt.chr() as _, evt.down)
}

#[cfg(target_os = "macos")]
fn add_flags_to_enigo(en: &mut Enigo, key_event: &KeyEvent) {
    // When long-pressed the command key, then press and release
    // the Tab key, there should be CGEventFlagCommand in the flag.
    en.reset_flag();
    for ck in key_event.modifiers.iter() {
        if let Some(key) = KEY_MAP.get(&ck.value()) {
            en.add_flag(key);
        }
    }
}

fn get_control_key_value(key_event: &KeyEvent) -> i32 {
    if let Some(key_event::Union::ControlKey(ck)) = key_event.union {
        ck.value()
    } else {
        -1
    }
}

#[inline]
fn has_hotkey_modifiers(key_event: &KeyEvent) -> bool {
    key_event.modifiers.iter().any(|ck| {
        let v = ck.value();
        v == ControlKey::Control.value()
            || v == ControlKey::RControl.value()
            || v == ControlKey::Meta.value()
            || v == ControlKey::RWin.value()
            || {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                {
                    v == ControlKey::Alt.value() || v == ControlKey::RAlt.value()
                }
                #[cfg(target_os = "macos")]
                {
                    false
                }
            }
    })
}

#[cfg(not(target_os = "macos"))]
fn temporary_modifiers_to_press(
    state: &KeyboardState,
    key_event: &KeyEvent,
    preserve_modifiers: &[ControlKey],
) -> Vec<ModifierKey> {
    let mut to_press = Vec::new();
    for ref ck in key_event.modifiers.iter() {
        let modifier = ck.enum_value_or(ControlKey::Unknown);
        if preserve_modifiers.contains(&modifier) {
            continue;
        }
        if let Some(key) = control_modifier(ck.value()) {
            if !state.modifier_down(key) && !to_press.contains(&key) {
                #[cfg(target_os = "linux")]
                if key == ModifierKey::Alt && state.modifier_down(ModifierKey::RightAlt) {
                    continue;
                }
                to_press.push(key);
            }
        }
    }
    to_press
}

fn sync_modifiers(
    _en: &mut Enigo,
    state: &mut KeyboardState,
    key_event: &KeyEvent,
    preserve_modifiers: &[ControlKey],
    _to_release: &mut Vec<RdevKey>,
) -> ResultType<()> {
    #[cfg(target_os = "macos")]
    add_flags_to_enigo(_en, key_event);

    if key_event.down {
        fix_modifiers(&key_event.modifiers[..], state, get_control_key_value(key_event), preserve_modifiers)?;
        #[cfg(not(target_os = "macos"))]
        {
            let to_press = temporary_modifiers_to_press(state, key_event, preserve_modifiers);
            let physical: Vec<_> = to_press.iter().map(|key| key.rdev_key()).collect();
            _to_release.extend(press_temporary_keys(&physical, "key modifier")?);
            for key in to_press {
                state.record_modifier(key, true);
            }
        }
    }
    Ok(())
}

fn process_control_key(ck: &EnumOrUnknown<ControlKey>, down: bool) -> ResultType<()> {
    if control_key_to_rdev_key(ck.value()).is_some() {
        let key = physical_control_key(ck.value())
            .ok_or_else(|| hbb_common::anyhow::anyhow!("control key has no native input mapping"))?;
        simulate_physical_key(key, down)?;
    }
    Ok(())
}

fn process_unicode(en: &mut Enigo, chr: u32) -> ResultType<()> {
    let chr = char::try_from(chr)
        .map_err(|_| hbb_common::anyhow::anyhow!("invalid Unicode scalar value"))?;
    #[cfg(target_os = "windows")]
    crate::platform::windows::send_input_unicode_text(&chr.to_string())?;
    #[cfg(target_os = "linux")]
    if !crate::platform::linux::is_x11() {
        return crate::platform::linux::wayland::type_text(&chr.to_string());
    }
    #[cfg(target_os = "linux")]
    en.key_sequence_result(&chr.to_string())
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    #[cfg(target_os = "macos")]
    en.key_sequence_complete(&chr.to_string())
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    Ok(())
}

fn process_seq(en: &mut Enigo, sequence: &str) -> ResultType<()> {
    #[cfg(target_os = "windows")]
    crate::platform::windows::send_input_unicode_text(sequence)?;
    #[cfg(target_os = "linux")]
    if !crate::platform::linux::is_x11() {
        return crate::platform::linux::wayland::type_text(sequence);
    }
    #[cfg(target_os = "linux")]
    en.key_sequence_result(sequence)
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    #[cfg(target_os = "macos")]
    en.key_sequence_complete(sequence)
        .map_err(|err| hbb_common::anyhow::anyhow!(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn release_keys(to_release: &[RdevKey]) -> ResultType<()> {
    release_temporary_keys(to_release, "key modifier")
}

#[cfg(not(target_os = "macos"))]
fn release_temporary_keys(to_release: &[RdevKey], context: &str) -> ResultType<()> {
    release_temporary_keys_with(to_release, context, |key| {
        simulate_(&EventType::KeyRelease(key))
    })
}

#[cfg(not(target_os = "macos"))]
fn release_temporary_keys_with(
    to_release: &[RdevKey],
    context: &str,
    mut release: impl FnMut(RdevKey) -> ResultType<()>,
) -> ResultType<()> {
    let mut panic_to_resume = None;
    for key in to_release.iter().rev() {
        let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| release(*key)));
        match first {
            Ok(Ok(())) => continue,
            Ok(Err(first_err)) => {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| release(*key))) {
                    Ok(Ok(())) => {
                        log::warn!(
                            "temporary {context} release for {key:?} required a retry: {first_err}"
                        );
                    }
                    Ok(Err(retry_err)) => {
                        log::error!(
                            "Could not prove temporary {context} release for {key:?}: first={first_err}, retry={retry_err}"
                        );
                        std::process::abort();
                    }
                    Err(_) => {
                        log::error!(
                            "Temporary {context} release retry panicked for {key:?} after: {first_err}"
                        );
                        std::process::abort();
                    }
                }
            }
            Err(payload) => {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| release(*key))) {
                    Ok(Ok(())) => {
                        if panic_to_resume.is_none() {
                            panic_to_resume = Some(payload);
                        }
                    }
                    Ok(Err(retry_err)) => {
                        log::error!(
                            "Temporary {context} release panicked and retry failed for {key:?}: {retry_err}"
                        );
                        std::process::abort();
                    }
                    Err(_) => {
                        log::error!(
                            "Temporary {context} release and retry both panicked for {key:?}"
                        );
                        std::process::abort();
                    }
                }
            }
        }
    }
    if let Some(payload) = panic_to_resume {
        std::panic::resume_unwind(payload);
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn press_temporary_keys(keys: &[RdevKey], context: &str) -> ResultType<Vec<RdevKey>> {
    press_temporary_keys_with(
        keys,
        context,
        |key| {
            simulate_(&EventType::KeyPress(key))?;
            #[cfg(windows)]
            modifier_sleep();
            Ok(())
        },
        |key| simulate_(&EventType::KeyRelease(key)),
    )
}

#[cfg(not(target_os = "macos"))]
fn press_temporary_keys_with(
    keys: &[RdevKey],
    context: &str,
    mut press: impl FnMut(RdevKey) -> ResultType<()>,
    mut release: impl FnMut(RdevKey) -> ResultType<()>,
) -> ResultType<Vec<RdevKey>> {
    let mut pressed = Vec::with_capacity(keys.len());
    for key in keys {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| press(*key))) {
            Ok(Ok(())) => pressed.push(*key),
            Ok(Err(err)) => {
                release_temporary_keys_with(&pressed, context, &mut release)?;
                return Err(err);
            }
            Err(payload) => {
                if release_temporary_keys_with(&pressed, context, &mut release).is_err() {
                    std::process::abort();
                }
                std::panic::resume_unwind(payload);
            }
        }
    }
    Ok(pressed)
}

#[cfg(not(target_os = "macos"))]
fn with_temporary_keys<T>(
    keys: &[RdevKey],
    context: &str,
    action: impl FnOnce() -> ResultType<T>,
) -> ResultType<T> {
    with_temporary_keys_with(
        keys,
        context,
        |key| {
            simulate_(&EventType::KeyPress(key))?;
            #[cfg(windows)]
            modifier_sleep();
            Ok(())
        },
        action,
        |key| simulate_(&EventType::KeyRelease(key)),
    )
}

#[cfg(not(target_os = "macos"))]
fn with_temporary_keys_with<T>(
    keys: &[RdevKey],
    context: &str,
    press: impl FnMut(RdevKey) -> ResultType<()>,
    action: impl FnOnce() -> ResultType<T>,
    mut release: impl FnMut(RdevKey) -> ResultType<()>,
) -> ResultType<T> {
    let pressed = press_temporary_keys_with(keys, context, press, &mut release)?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    release_temporary_keys_with(&pressed, context, release)?;
    match result {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Check if any hotkey modifier (Ctrl/Alt/Meta) is currently pressed.
/// Used to detect hotkey combinations like Ctrl+C, Alt+Tab, etc.
///
/// Note: Shift is intentionally NOT checked here. Shift+character produces a different
/// character (e.g., Shift+a → 'A'), which is normal text input, not a hotkey.
/// Shift is only relevant as a hotkey modifier when combined with Ctrl/Alt/Meta
/// (e.g., Ctrl+Shift+Z), in which case this function already returns true via Ctrl.
#[cfg(target_os = "linux")]
#[inline]
fn is_hotkey_modifier_pressed(state: &KeyboardState) -> bool {
    state.modifier_family_down(ModifierKey::Control)
        || state.modifier_family_down(ModifierKey::Alt)
        || state.modifier_family_down(ModifierKey::Meta)
}

/// The viewer sends a finished character. With Shift held, "/" would become "?" where the layouts
/// differ, so Shift is up while it is typed. A viewer still holds it, and an arrow or a click can come
/// next, so it goes down again. One that no viewer holds stays up: its key here will not let go twice.
#[cfg(target_os = "linux")]
fn with_shift_up(
    evt: &KeyEvent,
    text: &str,
    state: &mut KeyboardState,
    held_by_viewers: &[ControlKey],
    mut set: impl FnMut(RdevKey, bool) -> ResultType<()>,
    type_text: impl FnOnce() -> ResultType<()>,
) -> ResultType<()> {
    // Ctrl+Shift+Z stays what it is. A capital letter needs Shift wherever there is a key for it, and
    // an input method that Shift alone switches is left in peace.
    if is_hotkey_modifier_pressed(state)
        || has_hotkey_modifiers(evt)
        || text.chars().all(char::is_uppercase)
    {
        return type_text();
    }
    let mut again = Vec::new();
    for (control, modifier) in [
        (ControlKey::Shift, ModifierKey::Shift),
        (ControlKey::RShift, ModifierKey::RightShift),
    ] {
        let by_viewer = held_by_viewers.contains(&control);
        if by_viewer || state.modifier_down(modifier) {
            set(modifier.rdev_key(), false)?;
            if by_viewer {
                again.push(modifier.rdev_key());
            } else {
                state.record_modifier(modifier, false);
            }
        }
    }
    let typed = type_text();
    let pressed = again.into_iter().try_for_each(|key| set(key, true));
    typed.and(pressed)
}

#[cfg(target_os = "linux")]
fn simulate_shift(key: RdevKey, down: bool) -> ResultType<()> {
    simulate_(&if down { EventType::KeyPress(key) } else { EventType::KeyRelease(key) })
}

fn legacy_keyboard_mode(
    en: &mut Enigo,
    state: &mut KeyboardState,
    evt: &KeyEvent,
    preserve_modifiers: &[ControlKey],
    #[cfg(windows)] semantic_keys: &[WindowsSemanticKey],
) -> ResultType<()> {
    let mut to_release: Vec<RdevKey> = Vec::new();
    sync_modifiers(en, state, evt, preserve_modifiers, &mut to_release)?;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match evt.union {
        Some(key_event::Union::ControlKey(ck)) => process_control_key(&ck, evt.down),
        Some(key_event::Union::Chr(chr)) => {
            if !evt.down {
                return Ok(());
            }
            #[cfg(target_os = "windows")]
            if has_hotkey_modifiers(evt) {
                return windows_semantic_keys(semantic_keys, state, preserve_modifiers);
            }
            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            if has_hotkey_modifiers(evt) {
                bail!("Legacy character hotkeys require a physical keyboard mode");
            }
            let chr = char::try_from(chr)
                .map_err(|_| hbb_common::anyhow::anyhow!("invalid Legacy character"))?
                .to_string();
            #[cfg(target_os = "linux")]
            return with_shift_up(evt, &chr, state, preserve_modifiers, simulate_shift, || process_seq(en, &chr));
            #[cfg(not(target_os = "linux"))]
            process_seq(en, &chr)
        }
        Some(key_event::Union::Unicode(chr)) => {
            if evt.down {
                if has_hotkey_modifiers(evt) {
                    bail!("Legacy Unicode hotkeys require a physical keyboard mode");
                }
                #[cfg(target_os = "linux")]
                {
                    let text = char::from_u32(chr).map(String::from).unwrap_or_default();
                    with_shift_up(evt, &text, state, preserve_modifiers, simulate_shift, || process_unicode(en, chr))?;
                }
                #[cfg(not(target_os = "linux"))]
                process_unicode(en, chr)?;
            }
            Ok(())
        }
        Some(key_event::Union::Seq(ref seq)) => {
            if evt.down {
                if has_hotkey_modifiers(evt) {
                    bail!("Legacy sequence hotkeys require a physical keyboard mode");
                }
                process_seq(en, seq)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }));

    #[cfg(not(target_os = "macos"))]
    {
        release_keys(&to_release)?;
    }
    match result {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

#[cfg(target_os = "windows")]
fn windows_complete_scan_click(scan: u32) -> ResultType<()> {
    crate::platform::windows::send_input_scan_click(scan)
}

#[cfg(target_os = "windows")]
struct WindowsSemanticKey {
    scan: u32,
    modifiers: u16,
}

#[cfg(target_os = "windows")]
fn prepare_windows_semantic_keys(evt: &KeyEvent) -> ResultType<Vec<WindowsSemanticKey>> {
    if !evt.down {
        return Ok(Vec::new());
    }
    let characters: Vec<_> = match (evt.mode.enum_value_or(KeyboardMode::Legacy), &evt.union) {
        (KeyboardMode::Legacy, Some(key_event::Union::Chr(chr))) if has_hotkey_modifiers(evt) => vec![*chr],
        (KeyboardMode::Translate, Some(key_event::Union::Seq(seq))) if has_hotkey_modifiers(evt) =>
            seq.chars().map(u32::from).collect(),
        (KeyboardMode::Translate, Some(key_event::Union::Win2winHotkey(code))) => vec![code & 0xffff],
        _ => return Ok(Vec::new()),
    };
    if characters.is_empty() {
        return Ok(Vec::new());
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_null() {
        bail!("Windows semantic input has no foreground window");
    }
    let foreground_thread = unsafe { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
    if foreground_thread == 0 {
        let error = std::io::Error::last_os_error();
        bail!("Could not identify Windows foreground thread: {error}");
    }
    let layout = unsafe { GetKeyboardLayout(foreground_thread) };
    if layout.is_null() {
        bail!("Windows foreground keyboard layout is unavailable");
    }
    characters.into_iter().map(|chr| {
        char::try_from(chr)
            .map_err(|_| hbb_common::anyhow::anyhow!("invalid Windows semantic character"))?;
        let unicode = u16::try_from(chr)
            .map_err(|_| hbb_common::anyhow::anyhow!("Windows semantic character exceeds UTF-16"))?;
        let mapped = unsafe { VkKeyScanExW(unicode, layout) as u16 };
        if mapped == 0xffff {
            bail!("character is not representable in the target Windows layout");
        }
        let scan = unsafe { MapVirtualKeyExW(u32::from(mapped & 0xff), MAPVK_VK_TO_VSC_EX, layout) };
        if scan == 0 {
            bail!("target Windows layout produced no scan code");
        }
        let modifiers = mapped >> 8;
        if modifiers & !0x07 != 0 {
            bail!("target Windows layout requires unsupported semantic modifiers");
        }
        Ok(WindowsSemanticKey { scan, modifiers })
    }).collect()
}

#[cfg(target_os = "windows")]
fn windows_semantic_keys(
    keys: &[WindowsSemanticKey],
    state: &KeyboardState,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    for key in keys {
        let mut to_press = Vec::new();
        for (flag, left, right, modifier) in [
            (0x01, ControlKey::Shift, ControlKey::RShift, ModifierKey::Shift),
            (0x02, ControlKey::Control, ControlKey::RControl, ModifierKey::Control),
            (0x04, ControlKey::Alt, ControlKey::RAlt, ModifierKey::Alt),
        ] {
            if key.modifiers & flag != 0 && !state.modifier_family_down(modifier)
                && !preserve_modifiers.contains(&left) && !preserve_modifiers.contains(&right)
            {
                to_press.push(modifier.rdev_key());
            }
        }
        with_temporary_keys(&to_press, "Windows semantic modifier", || {
            windows_complete_scan_click(key.scan)
        })?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn translate_process_code(code: u32, down: bool) -> ResultType<()> {
    if code >> 16 != 0 {
        bail!("Translate physical key was not resolved before ownership registration");
    }
    sim_rdev_rawkey_position(code as _, down)
}

fn translate_keyboard_mode(
    en: &mut Enigo,
    _state: &mut KeyboardState,
    evt: &KeyEvent,
    preserve_modifiers: &[ControlKey],
    #[cfg(windows)] semantic_keys: &[WindowsSemanticKey],
) -> ResultType<()> {
    match &evt.union {
        Some(key_event::Union::Seq(seq)) => {
            if !evt.down {
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            {
                if has_hotkey_modifiers(evt) {
                    bail!("Translate sequence hotkeys require a physical keyboard mode");
                }
                process_seq(en, seq)?;
            }
            #[cfg(target_os = "linux")]
            with_shift_up(evt, seq, _state, preserve_modifiers, simulate_shift, || process_seq(en, seq))?;
            #[cfg(target_os = "windows")]
            {
                if has_hotkey_modifiers(evt) {
                    windows_semantic_keys(semantic_keys, _state, preserve_modifiers)?;
                } else {
                    process_seq(en, seq)?;
                }
            }
        }
        Some(key_event::Union::Chr(..)) => {
            #[cfg(target_os = "windows")]
            translate_process_code(evt.chr(), evt.down)?;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            sim_rdev_rawkey_position(evt.chr() as _, evt.down)?;
        }
        Some(key_event::Union::ControlKey(key)) => {
            process_control_key(key, evt.down)?;
        }
        #[cfg(target_os = "windows")]
        Some(key_event::Union::Win2winHotkey(_)) => {
            windows_semantic_keys(semantic_keys, _state, preserve_modifiers)?;
        }
        _ => {
            log::debug!(
                "Unreachable. Unexpected key event (mode={:?}, down={:?})",
                &evt.mode,
                &evt.down
            );
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn skip_led_sync_control_key(_key: &ControlKey) -> bool {
    false
}

// Temporary lock-key clicks would interrupt these keys' press sequences.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn skip_led_sync_control_key(key: &ControlKey) -> bool {
    matches!(
        key,
        ControlKey::Control
            | ControlKey::RControl
            | ControlKey::Meta
            | ControlKey::Shift
            | ControlKey::RShift
            | ControlKey::Alt
            | ControlKey::RAlt
            | ControlKey::Tab
            | ControlKey::Return
    )
}

#[inline]
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn is_numpad_control_key(key: &ControlKey) -> bool {
    matches!(
        key,
        ControlKey::Numpad0
            | ControlKey::Numpad1
            | ControlKey::Numpad2
            | ControlKey::Numpad3
            | ControlKey::Numpad4
            | ControlKey::Numpad5
            | ControlKey::Numpad6
            | ControlKey::Numpad7
            | ControlKey::Numpad8
            | ControlKey::Numpad9
            | ControlKey::Decimal
            | ControlKey::NumpadEnter
    )
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn skip_led_sync_rdev_key(_key: &RdevKey) -> bool {
    false
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn skip_led_sync_rdev_key(key: &RdevKey) -> bool {
    matches!(
        key,
        RdevKey::ControlLeft
            | RdevKey::ControlRight
            | RdevKey::MetaLeft
            | RdevKey::MetaRight
            | RdevKey::ShiftLeft
            | RdevKey::ShiftRight
            | RdevKey::Alt
            | RdevKey::AltGr
            | RdevKey::Tab
            | RdevKey::Return
    )
}

#[inline]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn is_legacy_mode(evt: &KeyEvent) -> bool {
    evt.mode.enum_value_or(KeyboardMode::Legacy) == KeyboardMode::Legacy
}

fn handle_key_with_preserved_modifiers(
    evt: &KeyEvent,
    preserve_modifiers: &[ControlKey],
) -> ResultType<()> {
    #[cfg(windows)]
    crate::platform::windows::try_change_desktop();
    let mut source = lock_input_state(&ENIGO, "Enigo state while handling keyboard input");
    let en = source.as_mut().ok_or_else(|| hbb_common::anyhow::anyhow!("owned input dispatch is unavailable"))?;
    let mut state = collect_keyboard_state(en)?;
    #[cfg(windows)]
    let semantic_keys = prepare_windows_semantic_keys(evt)?;

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut _lock_mode_handler = None;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    match &evt.union {
        Some(key_event::Union::Unicode(..)) | Some(key_event::Union::Seq(..)) => {
            _lock_mode_handler = LockModesHandler::for_key_press(evt, false, &state)?;
        }
        Some(key_event::Union::ControlKey(ck)) => {
            let key = ck.enum_value_or(ControlKey::Unknown);
            if !skip_led_sync_control_key(&key) {
                #[cfg(target_os = "macos")]
                let is_numpad_key = false;
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                let is_numpad_key = is_numpad_control_key(&key);
                _lock_mode_handler = LockModesHandler::for_key_press(evt, is_numpad_key, &state)?;
            }
        }
        Some(key_event::Union::Chr(code)) => {
            if is_legacy_mode(&evt) {
                _lock_mode_handler = LockModesHandler::for_key_press(evt, false, &state)?;
            } else {
                let key = crate::keyboard::keycode_to_rdev_key(*code);
                if !skip_led_sync_rdev_key(&key) {
                    #[cfg(target_os = "macos")]
                    let is_numpad_key = false;
                    #[cfg(any(target_os = "windows", target_os = "linux"))]
                    let is_numpad_key = crate::keyboard::is_numpad_rdev_key(&key);
                    _lock_mode_handler = LockModesHandler::for_key_press(evt, is_numpad_key, &state)?;
                }
            }
        }
        _ => {}
    }

    match evt.mode.enum_value() {
        Ok(KeyboardMode::Map) => {
            #[cfg(target_os = "macos")]
            set_last_legacy_mode(en, false);
            map_keyboard_mode(evt)
        }
        Ok(KeyboardMode::Translate) => {
            #[cfg(target_os = "macos")]
            set_last_legacy_mode(en, false);
            translate_keyboard_mode(
                en,
                &mut state,
                evt,
                preserve_modifiers,
                #[cfg(windows)]
                &semantic_keys,
            )
        }
        _ => {
            // All key down events are started from here,
            // so we can reset the flag of last legacy mode here.
            #[cfg(target_os = "macos")]
            set_last_legacy_mode(en, true);
            legacy_keyboard_mode(
                en,
                &mut state,
                evt,
                preserve_modifiers,
                #[cfg(windows)]
                &semantic_keys,
            )
        }
    }
}

lazy_static::lazy_static! {
    static ref MODIFIER_MAP: HashMap<i32, Key> = [
        (ControlKey::Alt, Key::Alt),
        (ControlKey::RAlt, Key::RightAlt),
        (ControlKey::Control, Key::Control),
        (ControlKey::RControl, Key::RightControl),
        (ControlKey::Shift, Key::Shift),
        (ControlKey::RShift, Key::RightShift),
        (ControlKey::Meta, Key::Meta),
        (ControlKey::RWin, Key::RWin),
    ].iter().map(|(a, b)| (a.value(), b.clone())).collect();
    static ref KEY_MAP: HashMap<i32, Key> =
    [
        (ControlKey::Alt, Key::Alt),
        (ControlKey::Backspace, Key::Backspace),
        (ControlKey::CapsLock, Key::CapsLock),
        (ControlKey::Control, Key::Control),
        (ControlKey::Delete, Key::Delete),
        (ControlKey::DownArrow, Key::DownArrow),
        (ControlKey::End, Key::End),
        (ControlKey::Escape, Key::Escape),
        (ControlKey::F1, Key::F1),
        (ControlKey::F10, Key::F10),
        (ControlKey::F11, Key::F11),
        (ControlKey::F12, Key::F12),
        (ControlKey::F2, Key::F2),
        (ControlKey::F3, Key::F3),
        (ControlKey::F4, Key::F4),
        (ControlKey::F5, Key::F5),
        (ControlKey::F6, Key::F6),
        (ControlKey::F7, Key::F7),
        (ControlKey::F8, Key::F8),
        (ControlKey::F9, Key::F9),
        (ControlKey::Home, Key::Home),
        (ControlKey::LeftArrow, Key::LeftArrow),
        (ControlKey::Meta, Key::Meta),
        (ControlKey::Option, Key::Option),
        (ControlKey::PageDown, Key::PageDown),
        (ControlKey::PageUp, Key::PageUp),
        (ControlKey::Return, Key::Return),
        (ControlKey::RightArrow, Key::RightArrow),
        (ControlKey::Shift, Key::Shift),
        (ControlKey::Space, Key::Space),
        (ControlKey::Tab, Key::Tab),
        (ControlKey::UpArrow, Key::UpArrow),
        (ControlKey::Numpad0, Key::Numpad0),
        (ControlKey::Numpad1, Key::Numpad1),
        (ControlKey::Numpad2, Key::Numpad2),
        (ControlKey::Numpad3, Key::Numpad3),
        (ControlKey::Numpad4, Key::Numpad4),
        (ControlKey::Numpad5, Key::Numpad5),
        (ControlKey::Numpad6, Key::Numpad6),
        (ControlKey::Numpad7, Key::Numpad7),
        (ControlKey::Numpad8, Key::Numpad8),
        (ControlKey::Numpad9, Key::Numpad9),
        (ControlKey::Cancel, Key::Cancel),
        (ControlKey::Clear, Key::Clear),
        (ControlKey::Menu, Key::Alt),
        (ControlKey::Pause, Key::Pause),
        (ControlKey::Kana, Key::Kana),
        (ControlKey::Hangul, Key::Hangul),
        (ControlKey::Junja, Key::Junja),
        (ControlKey::Final, Key::Final),
        (ControlKey::Hanja, Key::Hanja),
        (ControlKey::Kanji, Key::Kanji),
        (ControlKey::Convert, Key::Convert),
        (ControlKey::Select, Key::Select),
        (ControlKey::Print, Key::Print),
        (ControlKey::Execute, Key::Execute),
        (ControlKey::Snapshot, Key::Snapshot),
        (ControlKey::Insert, Key::Insert),
        (ControlKey::Help, Key::Help),
        (ControlKey::Sleep, Key::Sleep),
        (ControlKey::Separator, Key::Separator),
        (ControlKey::Scroll, Key::Scroll),
        (ControlKey::NumLock, Key::NumLock),
        (ControlKey::RWin, Key::RWin),
        (ControlKey::Apps, Key::Apps),
        (ControlKey::Multiply, Key::Multiply),
        (ControlKey::Add, Key::Add),
        (ControlKey::Subtract, Key::Subtract),
        (ControlKey::Decimal, Key::Decimal),
        (ControlKey::Divide, Key::Divide),
        (ControlKey::Equals, Key::Equals),
        (ControlKey::NumpadEnter, Key::NumpadEnter),
        (ControlKey::RAlt, Key::RightAlt),
        (ControlKey::RControl, Key::RightControl),
        (ControlKey::RShift, Key::RightShift),
    ].iter().map(|(a, b)| (a.value(), b.clone())).collect();
    static ref NUMPAD_KEY_MAP: HashMap<i32, bool> =
    [
        (ControlKey::Home, true),
        (ControlKey::UpArrow, true),
        (ControlKey::PageUp, true),
        (ControlKey::LeftArrow, true),
        (ControlKey::RightArrow, true),
        (ControlKey::End, true),
        (ControlKey::DownArrow, true),
        (ControlKey::PageDown, true),
        (ControlKey::Insert, true),
        (ControlKey::Delete, true),
    ].iter().map(|(a, b)| (a.value(), b.clone())).collect();
}
