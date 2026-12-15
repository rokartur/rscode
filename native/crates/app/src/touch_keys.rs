//! The keys the browser's software keyboard cannot express as an edit of the text mirrored for it (touch_keys.js):
//! Backspace at the mirror's start and Delete at its end, which in the editor join two lines. The editor mirrors
//! only the selection's lines (workbench/text_input.rs), so without this a phone could not delete a line break.

use std::sync::atomic::{AtomicU32, Ordering};

use futures::channel::mpsc::UnboundedReceiver;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/touch_keys.js")]
extern "C" {
    fn watch(on_key: JsValue);
}

/// The keystrokes the app has dispatched, and the count when the browser's current key event started.
static DISPATCHED: AtomicU32 = AtomicU32::new(0);
static AT_KEY_START: AtomicU32 = AtomicU32::new(0);

/// The app dispatched a keystroke, the browser's current key among them.
pub fn dispatched() {
    DISPATCHED.fetch_add(1, Ordering::Relaxed);
}

/// The keys as they are pressed, by GPUI's key name, without those the app dispatched itself. The listener lives as
/// long as the page.
pub fn keys() -> UnboundedReceiver<String> {
    let (sender, receiver) = futures::channel::mpsc::unbounded();
    let on_key = Closure::<dyn FnMut(String)>::new(move |key: String| {
        if key.is_empty() {
            AT_KEY_START.store(DISPATCHED.load(Ordering::Relaxed), Ordering::Relaxed);
        } else if AT_KEY_START.load(Ordering::Relaxed) == DISPATCHED.load(Ordering::Relaxed) {
            drop(sender.unbounded_send(key));
        }
    });
    watch(on_key.into_js_value());
    receiver
}
