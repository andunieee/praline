//! Android NFC: the tag of a payment terminal, read and written back to.
//!
//! While [`use_nfc`] is on screen, `MainActivity` keeps reader mode on and hands the NDEF message
//! of each tag tapped to `nativeOnNfcRead`; its text goes to the UI. Once [`write`] is called, the
//! next tag tapped is written instead (the terminal, tapped again), and how that went goes to the
//! UI through `nativeOnNfcWritten`.

use std::cell::Cell;

use freya::prelude::{GlobalContexts, State, WritableUtils, use_drop, use_hook, use_state};
use jni::{
    EnvUnowned, JValue, JavaVM, jni_sig, jni_str,
    objects::{JByteArray, JObject, JString},
};
use winit::platform::android::activity::AndroidApp;

use crate::android::{call_activity, post_to_ui};

thread_local! {
    static READ: Cell<Option<State<Option<String>>>> = const { Cell::new(None) };
    static WRITTEN: Cell<Option<State<Option<Result<(), String>>>>> = const { Cell::new(None) };
}

/// Listens for tags while the calling component is on screen. Returns the state that receives the
/// text of each tag read.
pub fn use_nfc() -> State<Option<String>> {
    let read = use_state(|| None);
    use_hook(move || {
        READ.with(|cell| cell.set(Some(read)));
        call_activity(jni_str!("startNfc"));
    });
    use_drop(move || {
        if READ.with(Cell::get) == Some(read) {
            READ.with(|cell| cell.set(None));
            cancel_write();
            call_activity(jni_str!("stopNfc"));
        }
    });
    read
}

/// Writes `text` to the next tag tapped, as one Text record. `outcome` is told how it went; a
/// failed write stays armed, for another tap.
pub fn write(text: &str, outcome: State<Option<Result<(), String>>>) {
    WRITTEN.with(|cell| cell.set(Some(outcome)));
    let file = crate::ndef::text_file(text);
    let Some(app) = GlobalContexts::get().try_get_context::<AndroidApp>() else {
        return;
    };
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr() as *mut _) };
        let bytes = env.byte_array_from_slice(&file)?;
        env.call_method(
            &activity,
            jni_str!("writeNfc"),
            jni_sig!("([B)V"),
            &[JValue::Object(&bytes)],
        )?;
        Ok(())
    });
}

/// Reads tags again instead of writing the next one.
pub fn cancel_write() {
    WRITTEN.with(|cell| cell.set(None));
    call_activity(jni_str!("cancelNfcWrite"));
}

/// Called by `MainActivity` with the NDEF message of a tag tapped, on a binder thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_praline_wallet_MainActivity_nativeOnNfcRead(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    message: JByteArray<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let message = env.convert_byte_array(&message)?;
        let Some(text) = crate::ndef::read_text(&message) else {
            tracing::info!("a tag without text was tapped");
            return Ok(());
        };
        post_to_ui(move |_| {
            if let Some(mut read) = READ.with(Cell::get) {
                read.set(Some(text));
            }
        });
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `MainActivity` once a write is done: with an empty `error` if it went through.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_praline_wallet_MainActivity_nativeOnNfcWritten(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    error: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let error = error.try_to_string(env)?;
        post_to_ui(move |_| {
            let Some(mut written) = WRITTEN.with(Cell::get) else {
                return;
            };
            if error.is_empty() {
                WRITTEN.with(|cell| cell.set(None));
                written.set(Some(Ok(())));
            } else {
                written.set(Some(Err(error)));
            }
        });
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}
