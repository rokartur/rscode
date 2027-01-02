//! The physical key behind a key down, which GPUI's `Keystroke` drops: VS Code dispatches keybindings by it.

use std::cell::{Cell, RefCell};

use gpui::Modifiers;
use xkbcommon::xkb::{Keymap, STATE_LAYOUT_EFFECTIVE, STATE_MODS_EFFECTIVE, State};

thread_local! {
    static KEY_DOWN: Cell<Option<(u32, Modifiers)>> = const { Cell::new(None) };
    static ALT_GRAPH: Cell<bool> = const { Cell::new(false) };
    static KEYBOARD: RefCell<Option<(Keymap, u32)>> = const { RefCell::new(None) };
}

/// The XKB keycode and the modifiers held of the key down or up being dispatched on this thread.
pub fn current_key() -> Option<(u32, Modifiers)> {
    KEY_DOWN.get()
}

/// The keymap and the active layout in it as of this thread's last key event.
pub fn active_keyboard() -> Option<(Keymap, u32)> {
    KEYBOARD.with_borrow(Clone::clone)
}

/// Whether AltGr was held at this thread's last key event: `Modifiers` has no field for it. Chromium reads Mod5 too.
pub fn alt_graph_down() -> bool {
    ALT_GRAPH.get()
}

/// Keeps the keymap and layout that `state` types with, and its AltGr.
pub fn set_active_keyboard(state: &State) {
    let layout = state.serialize_layout(STATE_LAYOUT_EFFECTIVE);
    ALT_GRAPH.set(state.mod_name_is_active("Mod5", STATE_MODS_EFFECTIVE));
    KEYBOARD.set(Some((state.get_keymap(), layout)));
}

/// Runs `dispatch` with `keycode` as the key going down or up: the terminal resolves both to send a release only for a
/// press it sent.
pub fn with_key_event<R>(keycode: u32, modifiers: Modifiers, dispatch: impl FnOnce() -> R) -> R {
    let previous = KEY_DOWN.replace(Some((keycode, modifiers)));
    let result = dispatch();
    KEY_DOWN.set(previous);
    result
}

/// `with_key_event` of a repeat made from the press's event: with its AltGr too, which another key can have changed.
pub fn with_key_repeat<R>(keycode: u32, modifiers: Modifiers, alt_graph: bool, dispatch: impl FnOnce() -> R) -> R {
    let previous = ALT_GRAPH.replace(alt_graph);
    let result = with_key_event(keycode, modifiers, dispatch);
    ALT_GRAPH.set(previous);
    result
}
