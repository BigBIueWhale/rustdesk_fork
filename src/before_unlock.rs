//! A phone that was restarted and that nobody has unlocked yet.
//!
//! Kotlin's `BeforeUnlock` starts this process then without the settings, which Android still keeps
//! closed. It has only the value with which the password is checked, and it only lets the phone be
//! controlled: no files, no clipboard, no sound and no calls.

use hbb_common::{
    bail,
    config::{Config, PermanentPasswordPrsRead},
    log,
    sodiumoxide::utils::memzero,
    ResultType,
};
use jni::{
    objects::{JByteArray, JClass, JObject},
    sys::{jboolean, jbyteArray},
    JNIEnv,
};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const ONLY_CONTROL: &str = "This phone was restarted, and nobody has unlocked it yet. Until \
    then it can only be controlled. Connect with \"Control Remote Desktop\" and unlock it.";
pub(crate) const NO_CALLS: &str = "This phone was restarted, and nobody has unlocked it yet. Until then \
    there are no voice calls and no chat.";

static IS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether this process started before the first unlocking. It ends with that.
pub(crate) fn is_active() -> bool {
    IS_ACTIVE.load(Ordering::Relaxed)
}

/// While this exists, a new password is stored. Until it is dropped, the phone cannot be reached before the
/// first unlocking, so that a restart at any moment never brings the former password back.
pub(crate) struct PasswordChange(());

impl PasswordChange {
    pub(crate) fn begin() -> ResultType<Self> {
        let is_gone = scrap::android::call_application_password_changes()?;
        let change = Self(());
        if !is_gone {
            bail!("the value of the former password could not be deleted");
        }
        Ok(change)
    }
}

impl Drop for PasswordChange {
    fn drop(&mut self) {
        if let Err(error) = scrap::android::call_application_password_changed() {
            log::error!("could not tell the app that the password has changed: {error}");
        }
    }
}

/// `value` is what `passwordValue` gave to Kotlin before the restart, or empty.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_startBeforeUnlock(
    env: JNIEnv,
    _class: JClass,
    value: JByteArray,
) -> jboolean {
    IS_ACTIVE.store(true, Ordering::Relaxed);
    match use_value(&env, &value) {
        Ok(()) => jboolean::from(true),
        Err(error) => {
            log::error!("could not use the value of the password: {error}");
            jboolean::from(false)
        }
    }
}

fn use_value(env: &JNIEnv, value: &JByteArray) -> ResultType<()> {
    let mut value = env.convert_byte_array(value)?;
    let result = std::str::from_utf8(&value)
        .map_err(Into::into)
        .and_then(Config::set_permanent_password_prs_for_runtime);
    memzero(&mut value);
    result.map(drop)
}

/// The value with which this phone checks its password, or nothing without a password, or null if that
/// cannot be read now.
#[no_mangle]
pub extern "system" fn Java_ffi_FFI_passwordValue(env: JNIEnv, _class: JClass) -> jbyteArray {
    let value = match Config::read_permanent_password_prs() {
        PermanentPasswordPrsRead::Available(value) => value,
        PermanentPasswordPrsRead::Empty if Config::stores_no_password() => String::new(),
        _ => return JObject::null().into_raw(),
    };
    let mut value = value.into_bytes();
    let array = env.byte_array_from_slice(&value);
    memzero(&mut value);
    match array {
        Ok(array) => array.into_raw(),
        Err(error) => {
            log::error!("could not hand over the value of the password: {error}");
            JObject::null().into_raw()
        }
    }
}
