use jni::objects::JValue;
use jni::objects::{JByteArray, JByteBuffer, JString};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;
use jni::{
    objects::{GlobalRef, JClass, JObject},
    JavaVM,
};

use hbb_common::{
    anyhow::anyhow, config::ANDROID_OWN_DIR, message_proto::MultiClipboards, protobuf::Message,
    ResultType,
};
use jni::errors::{Error as JniError, Result as JniResult};
use lazy_static::lazy_static;
use serde::Deserialize;
use std::convert::TryFrom;
use std::io;
use std::os::raw::c_void;
use std::sync::{Arc, Mutex, RwLock};

pub use super::frame_raw_generation::CaptureTrouble;
use super::frame_raw_generation::{
    read_video_frame, GenerationOwnedScreenSize, GenerationOwnedVideoFrame,
};
use super::main_service_generation::MainServiceGenerationState;
use super::pointer_input::{kind_and_mask, PeerPointer};

lazy_static! {
    static ref JVM: RwLock<Option<JavaVM>> = RwLock::new(None);
    static ref MAIN_SERVICE_CTX: RwLock<Option<MainServiceContext>> = RwLock::new(None); // MainService -> video service / audio service / info
    static ref APPLICATION_CONTEXT: RwLock<Option<GlobalRef>> = RwLock::new(None);
    static ref VIDEO_RAW: Mutex<GenerationOwnedVideoFrame> = Default::default();
    static ref SCREEN_SIZE: Mutex<GenerationOwnedScreenSize> =
        Mutex::new(GenerationOwnedScreenSize::default());
    static ref AUDIO_COORDINATOR: Mutex<Option<Arc<AudioCoordinator>>> = Mutex::new(None);
    static ref NDK_CONTEXT_INITED: Mutex<bool> = Default::default();
    static ref CLIPBOARD_MANAGER: RwLock<Option<GlobalRef>> = RwLock::new(None);
}

const MAX_ANDROID_VIDEO_RAW_BYTES: usize = 64 * 1024 * 1024;
const MAX_ANDROID_CLIPBOARD_PROTO_BYTES: usize = 64 * 1024 * 1024;
/// Local references that the frame of one Java call reserves. A call may create more.
const JAVA_CALL_LOCAL_REFERENCES: i32 = 16;

struct MainServiceContext {
    generation: MainServiceGenerationState,
    owner: GlobalRef,
}

/// Copies the current screen into `dst`, the caller's previously received frame, if it is `size`
/// pixels large and differs from that frame. `seen` is the caller's position and starts at zero.
///
/// `WouldBlock` means there is nothing new. Any other error means the caller has to be rebuilt.
pub fn get_video_raw(
    generation: u64,
    size: (u16, u16),
    seen: &mut u64,
    dst: &mut Vec<u8>,
) -> io::Result<()> {
    // The caller's `Display` took `size` from this same state, so a difference means that the
    // screen has changed since, and a rebuilt caller starts with the new size.
    if matches!(screen_size_for_generation(generation), Some((w, h, _)) if (w, h) != size) {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "the Android screen size changed",
        ));
    }
    read_video_frame(&VIDEO_RAW, generation, size, seen, dst)
}

/// The screen capture that is running, if one is. Each start of the capture has another number.
pub fn video_capture_for_generation(generation: u64) -> Option<u64> {
    VIDEO_RAW.lock().ok()?.current_capture(generation)
}

/// Why there is no picture, or an old one, if the phone knows it.
pub fn capture_trouble_for_generation(generation: u64) -> Option<CaptureTrouble> {
    VIDEO_RAW.lock().ok()?.lasting_trouble(generation, std::time::Instant::now())
}

pub fn screen_size_for_generation(generation: u64) -> Option<(u16, u16, u16)> {
    SCREEN_SIZE.lock().ok()?.get(generation)
}

pub fn current_screen_size() -> Option<(u16, u16, u16)> {
    SCREEN_SIZE.lock().ok()?.current()
}

/// What an audio recorder of Android records, and for whom.
#[derive(Clone, Copy, Debug)]
pub enum AudioSource {
    /// What the phone plays, while its screen is shared.
    SystemSound,
    /// The microphone, for the peers whose call this phone accepted.
    AcceptedCalls,
    /// The microphone, for the peers that this phone called.
    OwnCalls,
}

impl AudioSource {
    fn opener(self) -> &'static str {
        match self {
            Self::SystemSound => "rustOpenSystemSound",
            Self::AcceptedCalls => "rustOpenMicrophoneForAcceptedCalls",
            Self::OwnCalls => "rustOpenMicrophoneForOwnCalls",
        }
    }
}

/// The Kotlin object that opens the audio recorders. Java may hold its monitor while it calls Rust, so
/// no lock of this file is held during a call to it or to a recorder.
struct AudioCoordinator {
    jvm: JavaVM,
    object: GlobalRef,
}

/// An audio recorder of Android, which records from its creation until it is dropped. Only its owner
/// reads it, so its sound reaches no other recording.
pub struct AudioRecording {
    coordinator: Arc<AudioCoordinator>,
    recorder: GlobalRef,
}

impl AudioRecording {
    /// Returns `None` while the Android side does not allow this recording: it does not share the
    /// screen, does not know the call or may not use the microphone.
    pub fn open(source: AudioSource) -> JniResult<Option<Self>> {
        let coordinator = AUDIO_COORDINATOR.lock().unwrap().clone();
        let Some(coordinator) = coordinator else {
            return Ok(None);
        };
        let recorder = call_java(
            &mut coordinator.jvm.attach_current_thread_as_daemon()?,
            source.opener(),
            |env| -> JniResult<Option<GlobalRef>> {
                let recorder = env
                    .call_method(
                        &coordinator.object,
                        source.opener(),
                        "()Lcom/carriez/flutter_hbb/AudioRecordHandle;",
                        &[],
                    )?
                    .l()?;
                if recorder.is_null() {
                    return Ok(None);
                }
                env.new_global_ref(recorder).map(Some)
            },
        )?;
        Ok(recorder.map(|recorder| Self {
            coordinator,
            recorder,
        }))
    }

    /// Waits until `buffer` is full. Returns false when the Android side has stopped the recorder.
    pub fn read(&mut self, buffer: &mut [u8]) -> JniResult<bool> {
        let (data, len) = (buffer.as_mut_ptr(), buffer.len());
        let read = call_java(
            &mut self.coordinator.jvm.attach_current_thread_as_daemon()?,
            "rustRead",
            |env| -> JniResult<jint> {
                // Java writes to this memory during the call only, and `buffer` is borrowed that long.
                let buffer = unsafe { env.new_direct_byte_buffer(data, len) }?;
                env.call_method(
                    &self.recorder,
                    "rustRead",
                    "(Ljava/nio/ByteBuffer;)I",
                    &[JValue::Object(&JObject::from(buffer))],
                )?
                .i()
            },
        )?;
        Ok(usize::try_from(read).ok() == Some(len))
    }
}

impl Drop for AudioRecording {
    fn drop(&mut self) {
        let closed = self
            .coordinator
            .jvm
            .attach_current_thread_as_daemon()
            .and_then(|mut env| {
                call_java(&mut env, "rustClose", |env| -> JniResult<()> {
                    env.call_method(&self.recorder, "rustClose", "()V", &[])?
                        .v()
                })
            });
        if let Err(error) = closed {
            log::error!("could not close an Android audio recorder: {error}");
        }
    }
}

/// The only way in which this crate calls Java.
///
/// A thread that Rust attached has no Java caller that would free its local references or handle an
/// exception. References would pile up until the process dies, and a pending exception would make
/// every later call on the thread fail and end the process when the thread detaches. Here the frame
/// frees the references, and an exception becomes an error for the caller.
fn call_java<T, E: From<JniError>>(
    env: &mut JNIEnv,
    name: &str,
    call: impl FnOnce(&mut JNIEnv) -> Result<T, E>,
) -> Result<T, E> {
    if clear_java_exception(env) {
        log::error!("cleared a Java exception that was pending before {name}");
    }
    let result = env.with_local_frame(JAVA_CALL_LOCAL_REFERENCES, call);
    if clear_java_exception(env) {
        log::error!("Java threw an exception in {name}");
        return Err(JniError::JavaException.into());
    }
    result
}

/// Clears the pending exception, if there is one, and prints its stack trace to the system log.
fn clear_java_exception(env: &JNIEnv) -> bool {
    match env.exception_check() {
        Ok(false) => return false,
        Ok(true) => {}
        Err(error) => {
            log::error!("could not check for a Java exception: {error}");
            return false;
        }
    }
    for result in [env.exception_describe(), env.exception_clear()] {
        if let Err(error) = result {
            log::error!("could not clear a Java exception: {error}");
        }
    }
    true
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onVideoFrameUpdate(
    env: JNIEnv,
    _class: JClass,
    generation: jni::sys::jlong,
    buffer: JObject,
) {
    let Ok(generation) = u64::try_from(generation) else {
        return;
    };
    let jb = JByteBuffer::from(buffer);
    let (Ok(data), Ok(len)) = (
        env.get_direct_buffer_address(&jb),
        env.get_direct_buffer_capacity(&jb),
    ) else {
        log::warn!("dropping an Android video frame without a direct buffer");
        return;
    };
    // The caller keeps the image that owns this buffer open until this function returns.
    publish_picture(generation, unsafe { std::slice::from_raw_parts(data, len) });
}

fn publish_picture(generation: u64, pixels: &[u8]) {
    // MainService publishes this size before it creates an ImageReader of that size, and its
    // monitor keeps both from changing during this call.
    let Some((width, height, _)) = screen_size_for_generation(generation) else {
        log::warn!("dropping an Android video frame without a current screen size");
        return;
    };
    let published = VIDEO_RAW.lock().unwrap().publish(
        generation,
        (width, height),
        pixels,
        MAX_ANDROID_VIDEO_RAW_BYTES,
    );
    if let Err(refusal) = published {
        log::warn!("dropping a {}-byte Android video frame for {width}x{height}: {refusal:?}", pixels.len());
    }
}

/// `AHardwareBuffer_Desc`.
#[repr(C)]
#[derive(Default)]
struct HardwareBufferDescription {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    /// In pixels.
    stride: u32,
    reserved: u32,
    reserved_too: u64,
}

/// What Android has for a picture in the memory of the graphics driver. Each Android that runs this app has it, but the libraries of
/// API level 21, for which this is compiled, do not.
struct HardwareBuffers {
    of_java: unsafe extern "C" fn(*mut jni::sys::JNIEnv, jni::sys::jobject) -> *mut c_void,
    describe: unsafe extern "C" fn(*const c_void, *mut HardwareBufferDescription),
    lock: unsafe extern "C" fn(*mut c_void, u64, i32, *const c_void, *mut *mut c_void) -> i32,
    unlock: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
}

impl HardwareBuffers {
    const RGBA: u32 = 1;
    const READ_OFTEN: u64 = 3;

    fn load() -> Option<Self> {
        let find = |library: &std::ffi::CStr, name: &std::ffi::CStr| unsafe {
            let library = hbb_common::libc::dlopen(library.as_ptr(), hbb_common::libc::RTLD_NOW);
            let function = if library.is_null() { library } else { hbb_common::libc::dlsym(library, name.as_ptr()) };
            (!function.is_null()).then_some(function)
        };
        let name = |name: &'static [u8]| std::ffi::CStr::from_bytes_with_nul(name).ok();
        let window = name(b"libnativewindow.so\0")?;
        let of_java = find(name(b"libandroid.so\0")?, name(b"AHardwareBuffer_fromHardwareBuffer\0")?)?;
        let describe = find(window, name(b"AHardwareBuffer_describe\0")?)?;
        let lock = find(window, name(b"AHardwareBuffer_lock\0")?)?;
        let unlock = find(window, name(b"AHardwareBuffer_unlock\0")?)?;
        // These are their types in android/hardware_buffer.h and android/hardware_buffer_jni.h.
        unsafe {
            Some(Self {
                of_java: std::mem::transmute(of_java),
                describe: std::mem::transmute(describe),
                lock: std::mem::transmute(lock),
                unlock: std::mem::transmute(unlock),
            })
        }
    }

    /// Calls `with` with the pixels, whose rows may end in padding. Returns false if they cannot be read this way. Nobody may still
    /// be drawing the picture.
    fn read(&self, env: &JNIEnv, buffer: &JObject, with: impl FnOnce(&[u8])) -> bool {
        let mut description = HardwareBufferDescription::default();
        let mut pixels = std::ptr::null_mut();
        // Kotlin holds the buffer until this returns.
        let buffer = unsafe { (self.of_java)(env.get_raw(), buffer.as_raw()) };
        if buffer.is_null() {
            return false;
        }
        unsafe { (self.describe)(buffer, &mut description) };
        let length = (description.stride as usize).checked_mul(4).and_then(|row| row.checked_mul(description.height as usize));
        let Some(length) = length.filter(|length| (1..=MAX_ANDROID_VIDEO_RAW_BYTES).contains(length)) else {
            return false;
        };
        if description.format != Self::RGBA || description.stride < description.width {
            return false;
        }
        let locked = unsafe { (self.lock)(buffer, Self::READ_OFTEN, -1, std::ptr::null(), &mut pixels) };
        if locked != 0 {
            return false;
        }
        if !pixels.is_null() {
            with(unsafe { std::slice::from_raw_parts(pixels as *const u8, length) });
        }
        // Without a place for a fence it returns when everything is done.
        let unlocked = unsafe { (self.unlock)(buffer, std::ptr::null_mut()) };
        !pixels.is_null() && unlocked == 0
    }
}

/// The same for a picture that Kotlin has waited for. Returns false if it has to go the other way.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onHardwarePicture(
    env: JNIEnv,
    _class: JClass,
    generation: jlong,
    buffer: JObject,
) -> jboolean {
    lazy_static! {
        static ref HARDWARE_BUFFERS: Option<HardwareBuffers> = HardwareBuffers::load();
    }
    let (Ok(generation), Some(buffers)) = (u64::try_from(generation), HARDWARE_BUFFERS.as_ref()) else {
        return jboolean::from(false);
    };
    jboolean::from(buffers.read(&env, &buffer, |pixels| publish_picture(generation, pixels)))
}

/// Reads the clip that Kotlin serialized into `buffer`.
pub fn parse_clipboards(env: &JNIEnv, buffer: &JByteBuffer) -> Option<MultiClipboards> {
    let (Ok(data), Ok(len)) = (
        env.get_direct_buffer_address(buffer),
        env.get_direct_buffer_capacity(buffer),
    ) else {
        log::warn!("dropping an Android clip without a direct buffer");
        return None;
    };
    if data.is_null() || len > MAX_ANDROID_CLIPBOARD_PROTO_BYTES {
        log::warn!("dropping an Android clip with an invalid buffer of {len} bytes");
        return None;
    }
    // The Java caller holds the buffer until its call into Rust returns.
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    match MultiClipboards::parse_from_bytes(data) {
        Ok(clipboards) => Some(clipboards),
        Err(error) => {
            log::warn!("dropping a malformed Android clip: {error}");
            None
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_setVideoFrameRawEnable(
    _env: JNIEnv,
    _class: JClass,
    generation: jni::sys::jlong,
    value: jboolean,
) -> jboolean {
    let Ok(generation) = u64::try_from(generation) else {
        return jboolean::from(false);
    };
    jboolean::from(
        VIDEO_RAW
            .lock()
            .unwrap()
            .set_enable(generation, value.eq(&1)),
    )
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_setCaptureTrouble(
    _env: JNIEnv,
    _class: JClass,
    generation: jlong,
    trouble: jint,
) -> jboolean {
    let (Ok(generation), Some(trouble)) = (u64::try_from(generation), CaptureTrouble::from_kotlin(trouble)) else {
        return jboolean::from(false);
    };
    jboolean::from(VIDEO_RAW.lock().unwrap().set_trouble(generation, trouble, std::time::Instant::now()))
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_updateScreenInfo(
    _env: JNIEnv,
    _class: JClass,
    generation: jlong,
    width: jint,
    height: jint,
    scale: jint,
) -> jboolean {
    let (Ok(generation), Ok(width), Ok(height), Ok(scale)) = (
        u64::try_from(generation),
        u16::try_from(width),
        u16::try_from(height),
        u16::try_from(scale),
    ) else {
        return jboolean::from(false);
    };
    jboolean::from(
        SCREEN_SIZE
            .lock()
            .unwrap()
            .update(generation, (width, height, scale)),
    )
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_setAudioCoordinator(
    env: JNIEnv,
    _class: JClass,
    coordinator: JObject,
) -> jboolean {
    let retained = env.get_java_vm().and_then(|jvm| {
        let object = env.new_global_ref(coordinator)?;
        Ok(AudioCoordinator { jvm, object })
    });
    match retained {
        Ok(coordinator) => {
            *AUDIO_COORDINATOR.lock().unwrap() = Some(Arc::new(coordinator));
            jboolean::from(true)
        }
        Err(error) => {
            log::error!("failed to retain the Android audio coordinator: {error}");
            jboolean::from(false)
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_init(
    env: JNIEnv,
    _class: JClass,
    service: JObject,
    application_context: JObject,
) -> jboolean {
    log::debug!("MainService init from java");
    if service.is_null() || application_context.is_null() {
        log::error!("MainService or application context is null");
        return jboolean::from(false);
    }
    let jvm = match env.get_java_vm() {
        Ok(jvm) => jvm,
        Err(error) => {
            log::error!("failed to obtain JVM while initializing MainService: {error}");
            return jboolean::from(false);
        }
    };
    let retained_service = match env.new_global_ref(&service) {
        Ok(service) => service,
        Err(error) => {
            log::error!("failed to retain MainService callback owner: {error}");
            return jboolean::from(false);
        }
    };
    let application_context = match env.new_global_ref(application_context) {
        Ok(application_context) => application_context,
        Err(error) => {
            log::error!("failed to retain process application context: {error}");
            return jboolean::from(false);
        }
    };
    let java_vm = jvm.get_java_vm_pointer() as *mut c_void;
    let mut jvm_lock = JVM.write().unwrap();
    if jvm_lock.is_none() {
        *jvm_lock = Some(jvm);
    }
    drop(jvm_lock);
    install_application_context_once(java_vm, application_context);
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    if let Some(context) = current.as_ref() {
        match env.is_same_object(context.owner.as_obj(), &service) {
            Ok(true) => return jboolean::from(true),
            Ok(false) if context.generation.has_generation() => {
                log::error!(
                    "refusing to replace an active MainService callback owner without exact retirement"
                );
                return jboolean::from(false);
            }
            Ok(false) => {}
            Err(error) => {
                log::error!("failed to compare MainService callback owner during init: {error}");
                return jboolean::from(false);
            }
        }
    }
    *current = Some(MainServiceContext {
        generation: MainServiceGenerationState::default(),
        owner: retained_service,
    });
    jboolean::from(true)
}

fn android_app_dir_from_context(env: &mut JNIEnv, context: &JObject) -> ResultType<String> {
    let directory_name = env
        .new_string("flutter")
        .map_err(|error| anyhow!("failed to create Android app-directory name: {error}"))?;
    let directory_name = JObject::from(directory_name);
    let directory = env
        .call_method(
            context,
            "getDir",
            "(Ljava/lang/String;I)Ljava/io/File;",
            &[JValue::Object(&directory_name), JValue::Int(0)],
        )
        .map_err(|error| anyhow!("failed to obtain Android app directory: {error}"))?
        .l()
        .map_err(|error| anyhow!("Android app directory was not an object: {error}"))?;
    path_of_java_file(env, &directory)
}

fn path_of_java_file(env: &mut JNIEnv, file: &JObject) -> ResultType<String> {
    if file.is_null() {
        return Err(anyhow!("Android named no directory"));
    }
    let path = env
        .call_method(file, "getPath", "()Ljava/lang/String;", &[])
        .map_err(|error| anyhow!("failed to obtain the path of a directory: {error}"))?
        .l()
        .map_err(|error| anyhow!("the path of a directory was not a string: {error}"))?;
    if path.is_null() {
        return Err(anyhow!("the path of a directory is null"));
    }
    let path = JString::from(path);
    let path = env
        .get_string(&path)
        .map_err(|error| anyhow!("failed to decode the path of a directory: {error}"))?;
    Ok(path.into())
}

/// The app's own directory on the shared storage, or "" while Android cannot name it. A service that
/// starts at boot can come before the storage, so this asks again until there is an answer.
pub fn own_storage_dir() -> String {
    let known = ANDROID_OWN_DIR.read().unwrap().clone();
    if !known.is_empty() {
        return known;
    }
    match ask_own_storage_dir() {
        Ok(path) => {
            *ANDROID_OWN_DIR.write().unwrap() = path.clone();
            path
        }
        Err(error) => {
            log::error!("the app has no storage directory of its own yet: {error}");
            String::new()
        }
    }
}

fn ask_own_storage_dir() -> ResultType<String> {
    let context = APPLICATION_CONTEXT.read().unwrap().clone();
    let jvm = JVM.read().unwrap();
    let (Some(context), Some(jvm)) = (context, jvm.as_ref()) else {
        return Err(anyhow!("the application context is missing"));
    };
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, "Context.getExternalFilesDir", |env| {
        let directory = env
            .call_method(
                context.as_obj(),
                "getExternalFilesDir",
                "(Ljava/lang/String;)Ljava/io/File;",
                &[JValue::Object(&JObject::null())],
            )
            .map_err(|error| anyhow!("failed to ask for the directory: {error}"))?
            .l()
            .map_err(|error| anyhow!("the directory was not an object: {error}"))?;
        path_of_java_file(env, &directory)
    })
}

pub fn bind_main_service_generation<Begin, Rollback>(
    env: &JNIEnv,
    service: &JObject,
    begin_generation: Begin,
    rollback_generation: Rollback,
) -> Option<u64>
where
    Begin: FnOnce() -> u64,
    Rollback: FnOnce(u64),
{
    if service.is_null() {
        return None;
    }
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    let Some(current) = current.as_mut() else {
        return None;
    };
    match env.is_same_object(current.owner.as_obj(), service) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(error) => {
            log::error!("failed to compare MainService generation owner: {error}");
            return None;
        }
    }
    if !current.generation.may_release_callback_owner() {
        return None;
    }
    // The direct-listener reservation is allocated only after the retained Service object has
    // been proved under the same lock that excludes callback-owner replacement. A stale Service
    // therefore cannot advance/supersede the listener lifecycle merely by calling startServer.
    let generation = begin_generation();
    if generation == 0 {
        return None;
    }
    if !VIDEO_RAW.lock().unwrap().begin_generation(generation) {
        log::error!("failed to begin Android raw-video generation {generation}");
        rollback_generation(generation);
        return None;
    }
    if !SCREEN_SIZE.lock().unwrap().begin_generation(generation) {
        log::error!("failed to begin Android screen-size generation {generation}");
        if !VIDEO_RAW.lock().unwrap().retire_generation(generation) {
            log::error!(
                "failed to roll back Android raw-video generation {generation} after screen-size admission failure"
            );
        }
        rollback_generation(generation);
        return None;
    }
    if !current.generation.begin(generation) {
        log::error!("failed to record Android MainService generation {generation}");
        if !VIDEO_RAW.lock().unwrap().retire_generation(generation) {
            log::error!(
                "failed to roll back Android raw-video generation {generation} after MainService ownership failure"
            );
        }
        if !SCREEN_SIZE.lock().unwrap().retire_generation(generation) {
            log::error!(
                "failed to roll back Android screen-size generation {generation} after MainService ownership failure"
            );
        }
        rollback_generation(generation);
        return None;
    }
    Some(generation)
}

pub fn claim_main_service_listener_start(env: &JNIEnv, service: &JObject, generation: u64) -> bool {
    if generation == 0 || service.is_null() {
        return false;
    }
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    let Some(current) = current.as_mut() else {
        return false;
    };
    if !current.generation.is_current(generation) {
        return false;
    }
    match env.is_same_object(current.owner.as_obj(), service) {
        Ok(true) => current.generation.claim_activation(generation),
        Ok(false) => false,
        Err(error) => {
            log::error!("failed to compare MainService listener owner: {error}");
            false
        }
    }
}

pub fn owns_main_service_generation(env: &JNIEnv, service: &JObject, generation: u64) -> bool {
    if generation == 0 || service.is_null() {
        return false;
    }
    let current = MAIN_SERVICE_CTX.read().unwrap();
    let Some(current) = current.as_ref() else {
        return false;
    };
    if !current.generation.is_activation_claimed(generation) {
        return false;
    }
    match env.is_same_object(current.owner.as_obj(), service) {
        Ok(is_owner) => is_owner,
        Err(error) => {
            log::error!("failed to compare MainService health owner: {error}");
            false
        }
    }
}

pub fn deactivate_main_service_generation<Stop>(
    env: &JNIEnv,
    service: &JObject,
    generation: u64,
    stop_listener: Stop,
) -> bool
where
    Stop: FnOnce(u64) -> bool,
{
    if generation == 0 || service.is_null() {
        return false;
    }
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    let Some(current) = current.as_mut() else {
        return false;
    };
    match env.is_same_object(current.owner.as_obj(), service) {
        Ok(true) => {}
        Ok(false) => return false,
        Err(error) => {
            log::error!("failed to compare MainService generation owner: {error}");
            return false;
        }
    }
    if current.generation.is_retired(generation) {
        return true;
    }
    if !current.generation.is_current(generation) || !stop_listener(generation) {
        return false;
    }
    current.generation.confirm_deactivated(generation)
}

pub fn retire_main_service_generation<ConfirmInactive>(
    env: &JNIEnv,
    service: &JObject,
    generation: u64,
    confirm_listener_inactive: ConfirmInactive,
) -> bool
where
    ConfirmInactive: FnOnce(u64) -> bool,
{
    if generation == 0 || service.is_null() {
        return false;
    }
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    let Some(current) = current.as_mut() else {
        return false;
    };
    match env.is_same_object(current.owner.as_obj(), service) {
        Ok(true) => {}
        Ok(false) => return false,
        Err(error) => {
            log::error!("failed to compare MainService generation owner: {error}");
            return false;
        }
    }
    if current.generation.is_retired(generation) {
        return true;
    }
    if !current.generation.can_finalize(generation) || !confirm_listener_inactive(generation) {
        return false;
    }

    let video_retired = VIDEO_RAW.lock().unwrap().retire_generation(generation);
    if !video_retired {
        log::warn!(
            "failed to retire Android raw-video generation {generation} during exact generation retirement"
        );
    }
    let screen_retired = SCREEN_SIZE.lock().unwrap().retire_generation(generation);
    if !screen_retired {
        log::warn!(
            "failed to retire Android screen-size generation {generation} during exact generation retirement"
        );
    }
    if video_retired && screen_retired {
        current.generation.complete_retirement(generation)
    } else {
        false
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_releaseService(
    env: JNIEnv,
    _class: JClass,
    service: JObject,
) -> jboolean {
    if service.is_null() {
        log::error!("cannot release a null MainService callback owner");
        return jboolean::from(false);
    }
    let mut current = MAIN_SERVICE_CTX.write().unwrap();
    let Some(owner) = current.as_ref() else {
        return jboolean::from(false);
    };
    let is_current = match env.is_same_object(owner.owner.as_obj(), &service) {
        Ok(is_current) => is_current,
        Err(error) => {
            log::error!("failed to compare MainService callback owner: {error}");
            return jboolean::from(false);
        }
    };
    if !is_current {
        return jboolean::from(false);
    }
    if !owner.generation.may_release_callback_owner() {
        log::error!(
            "refusing to release MainService callback authority before exact generation retirement"
        );
        return jboolean::from(false);
    }
    current.take();
    jboolean::from(true)
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_setClipboardManager(
    env: JNIEnv,
    _class: JClass,
    clipboard_manager: JObject,
) {
    log::debug!("ClipboardManager init from java");
    if let Ok(jvm) = env.get_java_vm() {
        let java_vm = jvm.get_java_vm_pointer() as *mut c_void;
        let mut jvm_lock = JVM.write().unwrap();
        if jvm_lock.is_none() {
            *jvm_lock = Some(jvm);
        }
        drop(jvm_lock);
        if let Ok(manager) = env.new_global_ref(clipboard_manager) {
            *CLIPBOARD_MANAGER.write().unwrap() = Some(manager);
        }
    }
}

pub fn call_main_service_pointer_input_for_generation(
    generation: u64,
    connection_id: i32,
    pointer: &mut PeerPointer,
    kind: &str,
    mask: i32,
    x: i32,
    y: i32,
) -> JniResult<bool> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0
        || connection_id <= 0
        || !context.generation.is_activation_claimed(generation)
    {
        return Err(JniError::ThrowFailed(-1));
    }
    let is_touch = kind == "touch";
    let screen = screen_size_for_generation(generation).map(|(width, height, _)| (width, height));
    let (kind, admitted_mask) = kind_and_mask(is_touch, mask, (x, y));
    let (x, y) = pointer.admit(is_touch, mask, (x, y), screen);
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, "rustPointerInput", |env| -> JniResult<bool> {
        env.call_method(
            &context.owner,
            "rustPointerInput",
            "(IIIII)Z",
            &[
                JValue::Int(connection_id),
                JValue::Int(kind),
                JValue::Int(admitted_mask),
                JValue::Int(x),
                JValue::Int(y),
            ],
        )?
        .z()
    })
}

pub fn call_main_service_key_event_for_generation(
    generation: u64,
    connection_id: i32,
    data: &[u8],
) -> JniResult<bool> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0
        || connection_id <= 0
        || !context.generation.is_activation_claimed(generation)
    {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, "rustKeyEventInput", |env| -> JniResult<bool> {
        let data = env.byte_array_from_slice(data)?;
        env.call_method(
            &context.owner,
            "rustKeyEventInput",
            "(I[B)Z",
            &[
                JValue::Int(connection_id),
                JValue::Object(&JObject::from(data)),
            ],
        )?
        .z()
    })
}

fn call_clipboard_manager<T>(
    name: &str,
    call: impl FnOnce(&mut JNIEnv, &GlobalRef) -> JniResult<T>,
) -> JniResult<T> {
    let jvm = JVM.read().unwrap();
    let manager = CLIPBOARD_MANAGER.read().unwrap();
    let (Some(jvm), Some(manager)) = (jvm.as_ref(), manager.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, name, |env| call(env, manager))
}

/// A new password is about to be stored. Returns whether the value of the present one is gone, which is kept
/// for the time before the first unlocking.
pub fn call_application_password_changes() -> JniResult<bool> {
    call_application("rustPasswordChanges", |env, application| {
        env.call_method(application, "rustPasswordChanges", "()Z", &[])?.z()
    })
}

/// The new password was stored, or not.
pub fn call_application_password_changed() -> JniResult<()> {
    call_application("rustPasswordChanged", |env, application| {
        env.call_method(application, "rustPasswordChanged", "()V", &[])?.v()
    })
}

fn call_application<T>(
    name: &str,
    call: impl FnOnce(&mut JNIEnv, &GlobalRef) -> JniResult<T>,
) -> JniResult<T> {
    let jvm = JVM.read().unwrap();
    let application = APPLICATION_CONTEXT.read().unwrap().clone();
    let (Some(jvm), Some(application)) = (jvm.as_ref(), application) else {
        return Err(JniError::ThrowFailed(-1));
    };
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, name, |env| call(env, &application))
}

/// A viewer session has opened. Asks for the clip that is on the phone, if the app can see it now.
/// The answer comes on the main thread.
pub fn call_clipboard_manager_offer_clip() -> JniResult<()> {
    call_clipboard_manager("rustOfferClip", |env, manager| {
        env.call_method(manager, "rustOfferClip", "()V", &[])?.v()
    })
}

/// Asks for the clip that is on the phone, whichever app is on the screen. The answer comes on the main
/// thread.
pub fn call_clipboard_manager_look_for_peers() -> JniResult<()> {
    call_clipboard_manager("rustLookForPeers", |env, manager| {
        env.call_method(manager, "rustLookForPeers", "()V", &[])?.v()
    })
}

/// Puts a peer's text on the phone's clipboard. `number` identifies the clip, and `sensitive` says
/// that the app which made it wants it to be hidden.
pub fn call_clipboard_manager_set_peer_clip(
    text: &str,
    html: Option<&str>,
    number: i64,
    sensitive: bool,
) -> JniResult<()> {
    call_clipboard_manager("rustSetPeerClip", |env, manager| {
        let text = JObject::from(env.new_string(text)?);
        let html = match html {
            Some(html) => JObject::from(env.new_string(html)?),
            None => JObject::null(),
        };
        env.call_method(
            manager,
            "rustSetPeerClip",
            "(Ljava/lang/String;Ljava/lang/String;JZ)V",
            &[
                JValue::Object(&text),
                JValue::Object(&html),
                JValue::Long(number),
                JValue::Bool(jboolean::from(sensitive)),
            ],
        )?
        .v()
    })
}

/// Shows `text`, translated, in a short system message, whichever app is on the screen.
pub fn call_clipboard_manager_show_notice(text: &str) -> JniResult<()> {
    let context = APPLICATION_CONTEXT.read().unwrap().clone();
    let context = context.ok_or(JniError::ThrowFailed(-1))?;
    call_clipboard_manager("rustShowNotice", |env, manager| {
        let text = JObject::from(env.new_string(text)?);
        env.call_method(
            manager,
            "rustShowNotice",
            "(Landroid/content/Context;Ljava/lang/String;)V",
            &[JValue::Object(context.as_obj()), JValue::Object(&text)],
        )?
        .v()
    })
}

pub fn call_main_service_admit_controlled_connection_for_generation(
    generation: u64,
    client_json: &str,
) -> JniResult<bool> {
    let generation = jlong::try_from(generation).map_err(|_| JniError::ThrowFailed(-1))?;
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation <= 0 || !context.generation.is_activation_claimed(generation as u64) {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(
        &mut env,
        "rustAdmitControlledConnection",
        |env| -> JniResult<bool> {
            let client_json = env.new_string(client_json)?;
            env.call_method(
                &context.owner,
                "rustAdmitControlledConnection",
                "(JLjava/lang/String;)Z",
                &[
                    JValue::Long(generation),
                    JValue::Object(&JObject::from(client_json)),
                ],
            )?
            .z()
        },
    )
}

/// Whether this phone lets the app see all files. If not, the service also tells a person there.
pub fn call_main_service_has_file_access_for_generation(generation: u64) -> JniResult<bool> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0 || !context.generation.is_activation_claimed(generation) {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, "rustHasFileAccess", |env| -> JniResult<bool> {
        env.call_method(&context.owner, "rustHasFileAccess", "()Z", &[])?
            .z()
    })
}

pub fn call_main_service_set_by_name_for_generation(
    generation: u64,
    name: &str,
    arg1: Option<&str>,
    arg2: Option<&str>,
) -> JniResult<()> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0 || !context.generation.is_activation_claimed(generation) {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, "rustSetByName", |env| -> JniResult<()> {
        let name = env.new_string(name)?;
        let arg1 = env.new_string(arg1.unwrap_or(""))?;
        let arg2 = env.new_string(arg2.unwrap_or(""))?;

        env.call_method(
            &context.owner,
            "rustSetByName",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&JObject::from(name)),
                JValue::Object(&JObject::from(arg1)),
                JValue::Object(&JObject::from(arg2)),
            ],
        )?;
        Ok(())
    })
}

/// Publish terminal listener-runtime convergence to the exact retained MainService generation.
/// Unlike ordinary controlled callbacks, this remains admissible after listener activation has
/// been closed: its sole purpose is to let that same generation finish retirement. The Java side
/// posts the actual cleanup onto the main looper, so the native worker never re-enters retirement
/// while holding this read lease.
pub fn call_main_service_listener_worker_stopped_for_generation(generation: u64) -> JniResult<()> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0 || !context.generation.is_current(generation) {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(
        &mut env,
        "rustListenerWorkerStopped",
        |env| -> JniResult<()> {
            env.call_method(
                &context.owner,
                "rustListenerWorkerStopped",
                "(J)V",
                &[JValue::Long(generation as jlong)],
            )?
            .v()
        },
    )
}

pub fn call_main_service_set_half_scale_for_generation(
    generation: u64,
    half_scale: bool,
) -> JniResult<()> {
    call_capture_of_service(generation, "rustSetHalfScale", "(Z)V", &[JValue::Bool(jboolean::from(half_scale))])
}

/// Android gives a picture of the whole screen soon after this, also if nothing on it changes.
pub fn call_main_service_renew_picture_for_generation(generation: u64) -> JniResult<()> {
    call_capture_of_service(generation, "rustRenewPicture", "()V", &[])
}

fn call_capture_of_service(generation: u64, method: &str, signature: &str, arguments: &[JValue]) -> JniResult<()> {
    let jvm = JVM.read().unwrap();
    let context = MAIN_SERVICE_CTX.read().unwrap();
    let (Some(jvm), Some(context)) = (jvm.as_ref(), context.as_ref()) else {
        return Err(JniError::ThrowFailed(-1));
    };
    if generation == 0 || !context.generation.is_activation_claimed(generation) {
        return Err(JniError::ThrowFailed(-1));
    }
    let mut env = jvm.attach_current_thread_as_daemon()?;
    call_java(&mut env, method, |env| -> JniResult<()> {
        env.call_method(&context.owner, method, signature, arguments)?.v()
    })
}

// Difference between MainService, MainActivity, JNI_OnLoad:
//  jvm is the same, ctx is differen and ctx of JNI_OnLoad is null.
//  cpal: all three works
//  Service callbacks: only ctx from MainService works, so use 2 init context functions
// On app start: retain the process application context for NDK consumers
// On service start: replace only the exact MainService callback owner

fn init_ndk_context(java_vm: *mut c_void, context_jobject: *mut c_void) {
    let mut lock = NDK_CONTEXT_INITED.lock().unwrap();
    if *lock {
        unsafe {
            ndk_context::release_android_context();
        }
        *lock = false;
    }
    unsafe {
        ndk_context::initialize_android_context(java_vm, context_jobject);
    }
    *lock = true;
}

fn install_application_context_once(java_vm: *mut c_void, context: GlobalRef) -> bool {
    let mut current = APPLICATION_CONTEXT.write().unwrap();
    if current.is_some() {
        return false;
    }
    let context_jobject = context.as_obj().as_raw() as *mut c_void;
    init_ndk_context(java_vm, context_jobject);
    *current = Some(context);
    true
}

// https://cjycode.com/flutter_rust_bridge/guides/how-to/ndk-init
#[no_mangle]
pub extern "C" fn JNI_OnLoad(vm: jni::JavaVM, res: *mut std::os::raw::c_void) -> jni::sys::jint {
    if let Ok(env) = vm.get_env() {
        let vm = vm.get_java_vm_pointer() as *mut std::os::raw::c_void;
        init_ndk_context(vm, res);
    }
    jni::JNIVersion::V6.into()
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onAppStart(
    mut env: JNIEnv,
    _class: JClass,
    ctx: JObject,
) -> jboolean {
    if ctx.is_null() {
        log::error!("application context is null");
        return jboolean::from(false);
    }
    let app_dir = call_java(&mut env, "Context.getDir", |env| {
        android_app_dir_from_context(env, &ctx)
    });
    let app_dir = match app_dir {
        Ok(app_dir) => app_dir,
        Err(error) => {
            log::error!("failed to derive Android app directory: {error}");
            return jboolean::from(false);
        }
    };
    if let Err(error) = hbb_common::config::initialize_android_app_dir(app_dir) {
        log::error!("failed to initialize Android app directory: {error}");
        return jboolean::from(false);
    }
    if APPLICATION_CONTEXT.read().unwrap().is_some() {
        log::info!("application context already initialized");
        return jboolean::from(true);
    }
    if let Ok(jvm) = env.get_java_vm() {
        if let Ok(context) = env.new_global_ref(ctx) {
            let java_vm = jvm.get_java_vm_pointer() as *mut c_void;
            if !install_application_context_once(java_vm, context) {
                log::info!("application context already initialized");
            }
            return jboolean::from(true);
        }
    }
    log::error!("failed to retain Android application context");
    jboolean::from(false)
}
