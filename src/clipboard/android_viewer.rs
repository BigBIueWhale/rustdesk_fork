//! Sends the clip that is on this phone to the viewer sessions that should get it.
//!
//! Kotlin reports the clip it sees, `ViewerClip` decides who gets it, and the viewer's clipboard
//! worker sends it through the command channel of each of those connection rounds.

use super::{
    android_clip_message, clipboard_session::ClipboardSession, get_msg_if_not_support_multi_clip,
    viewer_clip::ViewerClip,
};
use crate::client::Data;
use hbb_common::{
    log,
    message_proto::{message, MultiClipboards},
};
use jni::{
    objects::{JByteBuffer, JClass},
    sys::{jboolean, jlong},
    JNIEnv,
};
use std::{
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

static VIEWER_CLIP: Mutex<ViewerClip<ClipboardSession, MultiClipboards>> =
    Mutex::new(ViewerClip::new());

/// Follows the sessions after one has logged in, ended or changed its permissions. A new one is
/// offered the clip that is on the phone.
pub(crate) fn sessions_changed() {
    let opened = VIEWER_CLIP
        .lock()
        .unwrap()
        .follow(crate::flutter::clipboard_sessions(), Instant::now());
    if opened {
        if let Err(error) = scrap::android::call_clipboard_manager_offer_clip() {
            log::error!("could not ask for the clip on the phone: {error}");
        }
    }
}

/// One turn of the viewer's clipboard worker: notices a change that nobody reported, and sends the
/// clip that waits.
pub(crate) fn poll() {
    sessions_changed();
    let mut clip = VIEWER_CLIP.lock().unwrap();
    let Some((sessions, clipboards)) = clip.take(Instant::now()) else {
        return;
    };
    let Some(message) = android_clip_message(clipboards) else {
        return;
    };
    for session in sessions {
        let text_only = match &message.union {
            Some(message::Union::MultiClipboards(clipboards)) => get_msg_if_not_support_multi_clip(
                &session.peer_version,
                &session.peer_platform,
                clipboards,
            ),
            _ => None,
        };
        let message = text_only.unwrap_or_else(|| message.clone());
        if let Err(error) = session.sender.send(Data::Message(message)) {
            log::debug!("a clip outlived its viewer round: {error}");
        }
    }
}

/// The number for a clip that a peer puts on this phone now.
pub(crate) fn number_peer_clip() -> i64 {
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or(0);
    VIEWER_CLIP.lock().unwrap().number_peer_clip(clock)
}

/// Kotlin sees a clip and asks whether to read it, because a session should get it.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_admitViewerClip(
    _env: JNIEnv,
    _class: JClass,
    copied_at: jlong,
    peer_clip: jlong,
    returned: jboolean,
) -> jboolean {
    let mut clip = VIEWER_CLIP.lock().unwrap();
    // A session that has just ended or closed its clipboard gets nothing more.
    clip.follow(crate::flutter::clipboard_sessions(), Instant::now());
    jboolean::from(clip.admit(copied_at, peer_clip, returned != 0))
}

/// Kotlin has read the clip that was copied at `copied_at`. `clips` is null if it has no text.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onViewerClip(
    env: JNIEnv,
    _class: JClass,
    copied_at: jlong,
    clips: JByteBuffer,
) {
    let clipboards = if clips.is_null() {
        None
    } else {
        scrap::android::parse_clipboards(&env, &clips)
    };
    VIEWER_CLIP.lock().unwrap().store(copied_at, clipboards);
}
