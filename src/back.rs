//! The back button: Android's, or a keyboard's.
//!
//! It closes what was opened over a screen first, the last opened first: a sheet, a form opened
//! in place. Only then does the screen go back, the way its own back arrow does.

use std::{cell::RefCell, rc::Rc};

use freya::prelude::*;

type Close = Rc<RefCell<Rc<dyn Fn()>>>;

/// What the back button closes before going back a screen, the last opened at the end.
#[derive(Clone, Default)]
pub struct BackLayers(Rc<RefCell<Vec<Close>>>);

impl BackLayers {
    /// Closes the last thing opened over the screen, if any; whether one was.
    pub fn close_top(&self) -> bool {
        let top = self.0.borrow().last().cloned();
        match top {
            Some(close) => {
                let close = close.borrow().clone();
                close();
                true
            }
            None => false,
        }
    }
}

/// Whether `e` is a press of the back button.
pub fn is_back(e: &KeyboardEventData) -> bool {
    e.key == Key::Named(NamedKey::BrowserBack)
}

/// While shown, the back button runs `close` rather than going back a screen. It takes no room,
/// so it can go anywhere in what it closes.
pub struct OnBack(Rc<dyn Fn()>);

impl OnBack {
    pub fn new(close: impl Fn() + 'static) -> Self {
        Self(Rc::new(close))
    }
}

impl PartialEq for OnBack {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Component for OnBack {
    fn render(&self) -> impl IntoElement {
        let layers = use_consume::<BackLayers>();
        let close = use_hook(|| {
            let close: Close = Rc::new(RefCell::new(self.0.clone()));
            layers.0.borrow_mut().push(close.clone());
            close
        });
        *close.borrow_mut() = self.0.clone();
        use_drop(move || layers.0.borrow_mut().retain(|c| !Rc::ptr_eq(c, &close)));
        rect().position(Position::new_absolute())
    }
}

/// Puts the app in the background, as the back button does on the first screen.
pub fn leave() {
    #[cfg(target_os = "android")]
    crate::android::call_activity(jni::jni_str!("leave"));
}
