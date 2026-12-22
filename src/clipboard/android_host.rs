//! Finds out what was copied on this phone while it is controlled.
//!
//! Android tells that only to the app that has the focus. So nobody hears of a copy, and this phone
//! looks when a viewer asks: its user leaves the picture, perhaps to paste somewhere else.

use super::{clock_millis, phone_clip::PhoneClip};
use hbb_common::{log, message_proto::{ClipAge, MultiClipboards}};
use jni::{
    objects::{JByteBuffer, JClass},
    sys::{jboolean, jlong},
    JNIEnv,
};
use std::sync::{
    mpsc::{channel, Receiver, Sender},
    Mutex,
};

static LISTENER: Mutex<Option<(PhoneClip, Sender<MultiClipboards>)>> = Mutex::new(None);

/// The clips that are copied on this phone from now on.
pub(crate) fn listen() -> Receiver<MultiClipboards> {
    let (sender, receiver) = channel();
    *LISTENER.lock().unwrap() = Some((PhoneClip::new(clock_millis()), sender));
    receiver
}

/// A viewer has copied something, or brings it.
pub(crate) fn viewer_copied() {
    if let Some((phone, _)) = LISTENER.lock().unwrap().as_mut() {
        phone.viewer_copied(clock_millis());
    }
}

/// A viewer asks for what was copied. `age` is that of its own clip.
pub(crate) fn look(age: Option<&ClipAge>) {
    if let Some((phone, _)) = LISTENER.lock().unwrap().as_mut() {
        phone.viewer_asks(clock_millis(), age.map(|age| age.at_least));
    }
    if let Err(error) = scrap::android::call_clipboard_manager_look_for_peers() {
        log::error!("could not look at the clipboard of the phone: {error}");
    }
}

/// Kotlin sees a clip and asks whether to read it.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_admitPhoneClip(
    _env: JNIEnv,
    _class: JClass,
    copied_at: jlong,
    peer_clip: jlong,
) -> jboolean {
    let listener = LISTENER.lock().unwrap();
    jboolean::from(
        listener
            .as_ref()
            .is_some_and(|(phone, _)| phone.is_news(copied_at, peer_clip)),
    )
}

/// Kotlin has read the clip that was copied at `copied_at`. `clips` is null if it has no text.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onPhoneClip(
    env: JNIEnv,
    _class: JClass,
    copied_at: jlong,
    clips: JByteBuffer,
) {
    let clips = if clips.is_null() {
        None
    } else {
        scrap::android::parse_clipboards(&env, &clips)
    };
    if let Some((phone, sender)) = LISTENER.lock().unwrap().as_mut() {
        phone.sent(copied_at);
        if clips.is_some_and(|clips| sender.send(clips).is_err()) {
            log::debug!("a clip of this phone outlived its last viewer");
        }
    }
}
