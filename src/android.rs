//! Bridge from Kotlin callbacks to the Freya renderer thread.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use freya::prelude::{
    Code, GlobalContexts, Key, Modifiers, NamedKey, Platform, RendererContext, use_side_effect,
};
use freya_core::integration::{ImeEventName, KeyboardEventName, PlatformEvent};
use freya_winit::renderer::{
    LaunchHandle, RendererMessage, RendererWindowMessage, RendererWindowPayload,
};
use jni::{
    EnvUnowned, JavaVM, jni_sig, jni_str,
    objects::{JObject, JString},
    strings::JNIStr,
    sys::jint,
};
use winit::{platform::android::activity::AndroidApp, window::WindowId};

static HANDLE: Mutex<Option<LaunchHandle>> = Mutex::new(None);
/// Android has a single window; remembered here so events from JNI callbacks, which run without a
/// Freya window context, can be addressed to it.
static WINDOW_ID: AtomicUsize = AtomicUsize::new(0);

pub fn install_handle(handle: LaunchHandle) {
    *HANDLE.lock().unwrap() = Some(handle);
}

/// Runs `callback` on the renderer thread, where Freya state can be mutated.
pub fn post_to_ui(callback: impl FnOnce(&mut RendererContext) + 'static) {
    if let Some(handle) = HANDLE.lock().unwrap().as_ref() {
        let _ = handle.post_callback(callback);
    }
}

/// Calls the `()V` method `method` of `MainActivity`.
pub fn call_activity(method: &'static JNIStr) {
    let Some(app) = GlobalContexts::get().try_get_context::<AndroidApp>() else {
        return;
    };
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr() as *mut _) };
        env.call_method(&activity, method, jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Hands `events` to the focused node, the way winit hands over what an IME types.
fn send_platform_events(events: impl IntoIterator<Item = PlatformEvent>) {
    let Some(handle) = HANDLE.lock().unwrap().as_ref().cloned() else {
        return;
    };
    let window_id = WindowId::from_raw(WINDOW_ID.load(Ordering::Relaxed));
    for event in events {
        let _ = handle
            .0
            .send_message(RendererMessage::Window(RendererWindowMessage {
                window_id,
                payload: RendererWindowPayload::PlatformEvent(event),
            }));
    }
}

fn preedit(text: String) -> PlatformEvent {
    PlatformEvent::ImePreedit {
        name: ImeEventName::Preedit,
        text,
        cursor: None,
    }
}

fn key_down(key: Key) -> PlatformEvent {
    PlatformEvent::Keyboard {
        name: KeyboardEventName::KeyDown,
        key,
        code: Code::Unidentified,
        modifiers: Modifiers::empty(),
    }
}

/// Gives the soft keyboard an empty text whenever another node takes the focus, so it does not
/// suggest from, or delete, what was typed in another input.
pub fn use_text_input() {
    use_side_effect(|| {
        let window = Platform::get().current_window();
        WINDOW_ID.store(window.id as usize, Ordering::Relaxed);
        let _ = window.focused_accessibility_id.read();
        call_activity(jni_str!("restartTextInput"));
    });
}

/// Called by `TextInputView` with the text the keyboard is composing, shown in the input until it
/// is committed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_praline_wallet_TextInputView_nativeOnPreedit(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    text: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        send_platform_events([preedit(text.try_to_string(env)?)]);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `TextInputView` with the text the keyboard commits, in place of what it composed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_praline_wallet_TextInputView_nativeOnCommit(
    mut unowned_env: EnvUnowned<'_>,
    _this: JObject<'_>,
    text: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let text = text.try_to_string(env)?;
        send_platform_events([preedit(String::new()), key_down(Key::Character(text))]);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by `TextInputView` when the keyboard deletes `count` characters before the cursor.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_praline_wallet_TextInputView_nativeOnDelete(
    _env: EnvUnowned<'_>,
    _this: JObject<'_>,
    count: jint,
) {
    send_platform_events((0..count).map(|_| key_down(Key::Named(NamedKey::Backspace))));
}
