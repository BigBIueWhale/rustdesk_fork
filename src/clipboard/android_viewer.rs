//! Sends what the user copies on this phone to the viewer session that it belongs to.
//!
//! Kotlin reports the clips it sees, `ViewerClip` decides whose they are, and the viewer's clipboard
//! worker sends them through the command channel of that exact connection round.

use super::{android_clip_message, get_msg_if_not_support_multi_clip, viewer_clip::ViewerClip};
use crate::client::{Data, ViewerCommandSender};
use hbb_common::{
    log,
    message_proto::{message, MultiClipboards},
};
use jni::{
    objects::{JByteBuffer, JClass},
    sys::jlong,
    JNIEnv,
};
use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

static VIEWER_CLIP: Mutex<ViewerClip<ClipboardSession, MultiClipboards>> =
    Mutex::new(ViewerClip::new());

/// A logged-in connection round whose permissions let the user's clips through.
pub(crate) struct ClipboardSession {
    /// The command channel of the round, which is its identity.
    pub sender: ViewerCommandSender,
    /// View-only mode may turn the clipboard off and on again between two looks at the permissions.
    pub view_mode_revision: u64,
    pub peer_version: String,
    pub peer_platform: String,
}

impl PartialEq for ClipboardSession {
    fn eq(&self, other: &Self) -> bool {
        self.sender.same_round(&other.sender) && self.view_mode_revision == other.view_mode_revision
    }
}

/// Remembers the clip that is on the phone when the user starts a connection.
pub(crate) fn round_started() {
    if let Some(copied_at) = clip_on_phone() {
        VIEWER_CLIP.lock().unwrap().note(copied_at);
    }
}

/// Follows the sessions after one has logged in or a permission has changed.
pub(crate) fn sessions_changed() {
    // The sessions are listed before the phone is asked, so that no clip copied before a login can
    // be missing from the answer. The lock is taken later, because another process answers.
    let logged_in = crate::flutter::clipboard_sessions();
    let clip_on_phone = clip_on_phone();
    let mut clip = VIEWER_CLIP.lock().unwrap();
    let allowed = crate::flutter::clipboard_sessions();
    clip.keep_only(&allowed);
    let now = clock_millis();
    for session in logged_in {
        if allowed.contains(&session) {
            clip.open(session, clip_on_phone, now);
        }
    }
}

/// Forgets the clip of a connection round that has ended.
pub(crate) fn round_ended() {
    let mut clip = VIEWER_CLIP.lock().unwrap();
    clip.keep_only(&crate::flutter::clipboard_sessions());
}

/// One turn of the viewer's clipboard worker: notices a change that nobody reported, and sends the
/// clip that waits, if its session may still get it.
pub(crate) fn poll() {
    let follows = VIEWER_CLIP
        .lock()
        .unwrap()
        .follows(&crate::flutter::clipboard_sessions());
    if !follows {
        sessions_changed();
    }
    let mut clip = VIEWER_CLIP.lock().unwrap();
    clip.keep_only(&crate::flutter::clipboard_sessions());
    let Some((session, clipboards)) = clip.take() else {
        return;
    };
    let Some(message) = android_clip_message(clipboards) else {
        return;
    };
    let text_only = match &message.union {
        Some(message::Union::MultiClipboards(clipboards)) => get_msg_if_not_support_multi_clip(
            &session.peer_version,
            &session.peer_platform,
            clipboards,
        ),
        _ => None,
    };
    if let Err(error) = session
        .sender
        .send(Data::Message(text_only.unwrap_or(message)))
    {
        log::debug!("a clip outlived its viewer round: {error}");
    }
}

/// When the clip that is visible now was copied.
fn clip_on_phone() -> Option<i64> {
    scrap::android::call_clipboard_manager_clip_time().unwrap_or_else(|error| {
        log::error!("could not ask for the clip on the phone: {error}");
        None
    })
}

/// The clock by which Android records when a clip was copied.
fn clock_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or(0)
}

/// Kotlin sees a clip that was copied at `copied_at` and asks for whom to read it. 0 means nobody.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_admitViewerClip(
    _env: JNIEnv,
    _class: JClass,
    copied_at: jlong,
) -> jlong {
    let mut clip = VIEWER_CLIP.lock().unwrap();
    clip.keep_only(&crate::flutter::clipboard_sessions());
    clip.admit(copied_at, clock_millis())
        .and_then(|id| jlong::try_from(id).ok())
        .unwrap_or(0)
}

/// Kotlin has read the clip that was copied at `copied_at` for `session`.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onViewerClip(
    env: JNIEnv,
    _class: JClass,
    session: jlong,
    copied_at: jlong,
    buffer: JByteBuffer,
) {
    let Some(clipboards) = scrap::android::parse_clipboards(&env, &buffer) else {
        return;
    };
    let stored = u64::try_from(session).is_ok_and(|session| {
        VIEWER_CLIP
            .lock()
            .unwrap()
            .store(session, copied_at, clipboards)
    });
    if !stored {
        log::debug!("a clip outlived the viewer session it was read for");
    }
}
