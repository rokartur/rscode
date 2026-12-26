//! native-keymap's `keyboard_x.cc` over x11rb and xkbcommon: the XKB rules names and group of the X server, and
//! the character each key gives in the active group. From the first key down on, GPUI's keymap and group replace the
//! X server's: under Wayland, Xwayland learns of a layout switch only while one of its windows has the focus.

use std::cell::RefCell;
use std::sync::OnceLock;

use serde_json::{json, Value};
use x11rb::connection::Connection;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::xcb_ffi::XCBConnection;
use xkbcommon::xkb as xkbc;

use super::KeyEvent;

/// The key down GPUI is dispatching, which its `Keystroke` reports without the key code; none for a synthesized one.
pub fn current_key_event() -> Option<KeyEvent> {
    let (key_code, modifiers) = gpui_platform_linux::current_key_down()?;
    let code = XKB_KEY_CODES.iter().find(|(_, code)| *code == key_code)?.0;
    Some(KeyEvent { code, ctrl: modifiers.control, shift: modifiers.shift, alt: modifiers.alt, meta: modifiers.platform })
}

/// `getModifierState('AltGraph')` of the key down GPUI is dispatching.
pub fn alt_graph_down() -> bool {
    gpui_platform_linux::current_key_down().is_some() && gpui_platform_linux::alt_graph_down()
}

pub fn xkb_key_code(dom_code: &str) -> Option<u32> {
    XKB_KEY_CODES.iter().find(|(code, _)| code.eq_ignore_ascii_case(dom_code)).map(|(_, key_code)| *key_code)
}

/// Tells two keymaps apart that the X server names the same; 0 before the first key down. `current_layout_info` keeps
/// the keymap it read, so no later one takes its address.
pub fn keymap_id() -> usize {
    gpui_platform_linux::active_keyboard().map_or(0, |(keymap, _)| keymap.get_raw_ptr() as usize)
}

/// The X server's layout info, with GPUI's group once a key went down. Every key down asks, so the X server is read
/// again only for another keymap: a switch between the groups of one keeps its names.
pub fn current_layout_info() -> Value {
    thread_local! {
        static READ: RefCell<Option<(xkbc::Keymap, u32, Value)>> = const { RefCell::new(None) };
    }
    let Some((keymap, group)) = gpui_platform_linux::active_keyboard() else { return x_layout_info() };
    READ.with_borrow_mut(|read| {
        if let Some((read_keymap, read_group, info)) = read.as_mut()
            && read_keymap.get_raw_ptr() == keymap.get_raw_ptr()
        {
            if *read_group != group {
                *read_group = group;
                info["group"] = group.into();
            }
            return info.clone();
        }
        let mut info = x_layout_info();
        info["group"] = group.into();
        *read = Some((keymap, group, info.clone()));
        info
    })
}

/// `GetCurrentKeyboardLayoutImpl`: `XkbRF_GetNamesProp` and `XkbGetState`, null without an X display.
fn x_layout_info() -> Value {
    let Some((connection, screen)) = x_connection() else {
        return Value::Null;
    };
    let root = connection.setup().roots[*screen].root;
    let (Some(group), Some(names)) = (xkb_group(connection), rules_names(connection, root)) else {
        return Value::Null;
    };
    let name = |index: usize| names.get(index).cloned().unwrap_or_default();
    json!({
        "model": name(1),
        "group": group,
        "layout": name(2),
        "variant": name(3),
        "options": name(4),
        "rules": name(0),
    })
}

/// `GetKeyMapImpl`: each key with an XKB keycode looked up with no modifiers, Shift, Level3 (AltGr), Shift Level3,
/// Level5 and Level3 Level5, in the active group; `{}` before the first key down without an X display.
pub fn current_raw_mapping() -> Value {
    let keyboard = gpui_platform_linux::active_keyboard().or_else(|| {
        let (connection, _) = x_connection()?;
        let group = xkb_group(connection)?;
        let context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
        let device = xkbc::x11::get_core_keyboard_device_id(connection);
        Some((xkbc::x11::keymap_new_from_device(&context, connection, device, xkbc::KEYMAP_COMPILE_NO_FLAGS), group))
    });
    let Some((keymap, group)) = keyboard else { return json!({}) };
    let (level3, level5) = level_modifiers(&keymap);
    let mut result = serde_json::Map::new();
    let mut state = xkbc::State::new(&keymap);
    let shift = 1 << 0;
    for (code, keycode) in XKB_KEY_CODES {
        let mut character = |mods: u32| {
            state.update_mask(mods, 0, 0, 0, 0, group);
            let utf32 = xkbc::keysym_to_utf32(state.key_get_one_sym(keycode.into()));
            // Chromium's `GetUnicodeCharacterFromXKeySym` returns one UTF-16 unit.
            char::from_u32(utf32).filter(|_| utf32 != 0 && utf32 <= 0xFFFF).map(String::from).unwrap_or_default()
        };
        result.insert(
            code.to_string(),
            json!({
                "value": character(0),
                "withShift": character(shift),
                "withAltGr": character(level3),
                "withShiftAltGr": character(shift | level3),
                "withLevel5": character(level5),
                "withLevel3Level5": character(level3 | level5),
            }),
        );
    }
    Value::Object(result)
}

/// One connection for the process: connects racing each other fail with `UnknownError` under Xvfb.
fn x_connection() -> Option<&'static (XCBConnection, usize)> {
    static CONNECTION: OnceLock<Option<(XCBConnection, usize)>> = OnceLock::new();
    CONNECTION.get_or_init(|| XCBConnection::connect(None).ok()).as_ref()
}

fn xkb_group(connection: &XCBConnection) -> Option<u32> {
    connection.xkb_use_extension(1, 0).ok()?.reply().ok()?;
    let state = connection.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).ok()?.reply().ok()?;
    Some(u8::from(state.group).into())
}

/// `XkbRF_GetNamesProp`: the `_XKB_RULES_NAMES` root property, rules, model, layout, variant and options.
fn rules_names(connection: &XCBConnection, root: u32) -> Option<Vec<String>> {
    let atom = connection.intern_atom(true, b"_XKB_RULES_NAMES").ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let property = connection.get_property(false, root, atom, AtomEnum::STRING, 0, 1024).ok()?.reply().ok()?;
    if property.format != 8 {
        return None;
    }
    Some(property.value.split(|byte| *byte == 0).map(|name| String::from_utf8_lossy(name).into_owned()).collect())
}

/// `KeyModifierMaskToXModifierMask::Initialize`: the real modifiers that the keys giving `ISO_Level3_Shift` and
/// `ISO_Level5_Shift` hold down, read from the keymap itself: under Wayland the X server's belong to another keymap.
fn level_modifiers(keymap: &xkbc::Keymap) -> (u32, u32) {
    let (mut level3, mut level5) = (0, 0);
    for keycode in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let level = match keymap.key_get_syms_by_level(keycode.into(), 0, 0).first().map(|keysym| keysym.raw()) {
            Some(xkbc::keysyms::KEY_ISO_Level3_Shift) => &mut level3,
            Some(xkbc::keysyms::KEY_ISO_Level5_Shift) => &mut level5,
            _ => continue,
        };
        let mut state = xkbc::State::new(keymap);
        state.update_key(keycode.into(), xkbc::KeyDirection::Down);
        // The eight real modifiers come first; the virtual ones (`LevelThree`) stand for one of them.
        let held = state.serialize_mods(xkbc::STATE_MODS_DEPRESSED) & 0xff;
        if held != 0 {
            *level = held;
        }
    }
    (level3, level5)
}

/// Chromium's `dom_code_data.inc` DOM codes with their XKB keycodes, native-keymap's `usb_keycode_map` on Linux.
const XKB_KEY_CODES: [(&str, u32); 183] = [
    ("PrivacyScreenToggle", 641), ("MicrophoneMuteToggle", 256), ("KeyboardBacklightToggle", 236), ("Sleep", 150), ("WakeUp", 151), ("DisplayToggleIntExt", 235), ("KeyA", 38),
    ("KeyB", 56), ("KeyC", 54), ("KeyD", 40), ("KeyE", 26), ("KeyF", 41), ("KeyG", 42), ("KeyH", 43),
    ("KeyI", 31), ("KeyJ", 44), ("KeyK", 45), ("KeyL", 46), ("KeyM", 58), ("KeyN", 57), ("KeyO", 32),
    ("KeyP", 33), ("KeyQ", 24), ("KeyR", 27), ("KeyS", 39), ("KeyT", 28), ("KeyU", 30), ("KeyV", 55),
    ("KeyW", 25), ("KeyX", 53), ("KeyY", 29), ("KeyZ", 52), ("Digit1", 10), ("Digit2", 11), ("Digit3", 12),
    ("Digit4", 13), ("Digit5", 14), ("Digit6", 15), ("Digit7", 16), ("Digit8", 17), ("Digit9", 18), ("Digit0", 19),
    ("Enter", 36), ("Escape", 9), ("Backspace", 22), ("Tab", 23), ("Space", 65), ("Minus", 20), ("Equal", 21),
    ("BracketLeft", 34), ("BracketRight", 35), ("Backslash", 51), ("Semicolon", 47), ("Quote", 48), ("Backquote", 49), ("Comma", 59),
    ("Period", 60), ("Slash", 61), ("CapsLock", 66), ("F1", 67), ("F2", 68), ("F3", 69), ("F4", 70),
    ("F5", 71), ("F6", 72), ("F7", 73), ("F8", 74), ("F9", 75), ("F10", 76), ("F11", 95),
    ("F12", 96), ("PrintScreen", 107), ("ScrollLock", 78), ("Pause", 127), ("Insert", 118), ("Home", 110), ("PageUp", 112),
    ("Delete", 119), ("End", 115), ("PageDown", 117), ("ArrowRight", 114), ("ArrowLeft", 113), ("ArrowDown", 116), ("ArrowUp", 111),
    ("NumLock", 77), ("NumpadDivide", 106), ("NumpadMultiply", 63), ("NumpadSubtract", 82), ("NumpadAdd", 86), ("NumpadEnter", 104), ("Numpad1", 87),
    ("Numpad2", 88), ("Numpad3", 89), ("Numpad4", 83), ("Numpad5", 84), ("Numpad6", 85), ("Numpad7", 79), ("Numpad8", 80),
    ("Numpad9", 81), ("Numpad0", 90), ("NumpadDecimal", 91), ("IntlBackslash", 94), ("ContextMenu", 135), ("Power", 124), ("NumpadEqual", 125),
    ("F13", 191), ("F14", 192), ("F15", 193), ("F16", 194), ("F17", 195), ("F18", 196), ("F19", 197),
    ("F20", 198), ("F21", 199), ("F22", 200), ("F23", 201), ("F24", 202), ("Open", 142), ("Help", 146),
    ("Select", 140), ("Again", 137), ("Undo", 139), ("Cut", 145), ("Copy", 141), ("Paste", 143), ("Find", 144),
    ("AudioVolumeMute", 121), ("AudioVolumeUp", 123), ("AudioVolumeDown", 122), ("NumpadComma", 129), ("IntlRo", 97), ("KanaMode", 101), ("IntlYen", 132),
    ("Convert", 100), ("NonConvert", 102), ("Lang1", 130), ("Lang2", 131), ("Lang3", 98), ("Lang4", 99), ("Lang5", 93),
    ("NumpadParenLeft", 187), ("NumpadParenRight", 188), ("ControlLeft", 37), ("ShiftLeft", 50), ("AltLeft", 64), ("MetaLeft", 133), ("ControlRight", 105),
    ("ShiftRight", 62), ("AltRight", 108), ("MetaRight", 134), ("BrightnessUp", 233), ("BrightnessDown", 232), ("MediaPlay", 215), ("MediaPause", 209),
    ("MediaRecord", 175), ("MediaFastForward", 216), ("MediaRewind", 176), ("MediaTrackNext", 171), ("MediaTrackPrevious", 173), ("MediaStop", 174), ("Eject", 169),
    ("MediaPlayPause", 172), ("MediaSelect", 179), ("LaunchMail", 163), ("LaunchApp2", 148), ("LaunchApp1", 152), ("LaunchControlPanel", 587), ("SelectTask", 588),
    ("LaunchScreenSaver", 589), ("LaunchAssistant", 591), ("BrowserSearch", 225), ("BrowserHome", 180), ("BrowserBack", 166), ("BrowserForward", 167), ("BrowserStop", 136),
    ("BrowserRefresh", 181), ("BrowserFavorites", 164), ("ZoomToggle", 380), ("MailReply", 240), ("MailForward", 241), ("MailSend", 239), ("KeyboardLayoutSelect", 592),
    ("ShowAllWindows", 128),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybindings::{Chord, parse_keybinding};
    use crate::keyboard_mapper::{KeyboardMapper, for_layout};

    /// The state of group `group` of the XKB layouts `layouts`, as GPUI keeps it.
    fn state(layouts: &str, group: u32) -> xkbc::State {
        let context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
        let keymap = xkbc::Keymap::new_from_names(&context, "", "", layouts, "", None, xkbc::KEYMAP_COMPILE_NO_FLAGS).expect("the system has the XKB layouts");
        let mut state = xkbc::State::new(&keymap);
        state.update_mask(0, 0, 0, 0, 0, group);
        state
    }

    fn active_mapper() -> KeyboardMapper {
        for_layout(&current_layout_info(), &current_raw_mapping(), false, false).expect("the layout has a key map")
    }

    /// The dispatch string of Ctrl and the key `code`, which GPUI names `key`.
    fn ctrl_press(mapper: &KeyboardMapper, code: &str, key: &str) -> Option<String> {
        let modifiers = gpui::Modifiers::control();
        let fallback = Chord::from_keystroke(&gpui::Keystroke { modifiers, key: key.into(), key_char: None });
        let chord = gpui_platform_linux::with_key_down(xkb_key_code(code).unwrap(), modifiers, current_key_event).map_or(fallback, |event| mapper.event_chord(event, false, fallback));
        mapper.dispatch(&mapper.resolve_chord(&chord)[0])
    }

    fn binding(mapper: &KeyboardMapper, keybinding: &str) -> Option<String> {
        mapper.dispatch(&mapper.resolve_keybinding(&parse_keybinding(keybinding))[0][0])
    }

    /// rscode#833: GPUI names the latam Ñ key `;` after its US position, which that layout types with Shift+Comma.
    #[test]
    fn a_key_outside_ascii_dispatches_by_its_physical_key() {
        gpui_platform_linux::set_active_keyboard(&state("latam", 0));
        let mapper = active_mapper();
        assert_eq!(current_raw_mapping()["Semicolon"]["value"], "ñ");
        assert_eq!(ctrl_press(&mapper, "Semicolon", ";").as_deref(), Some("ctrl+[Semicolon]"));
        assert!(current_key_event().is_none(), "no key down outside its dispatch");
    }

    /// The levels come from GPUI's keymap, not from the X server's modifiers.
    #[test]
    fn the_level_modifiers_are_the_keymap_s() {
        let keymap = state("de", 0).get_keymap();
        assert_eq!(level_modifiers(&keymap), (1 << 7, 1 << 5), "Mod5 and Mod3");
        gpui_platform_linux::set_active_keyboard(&state("de", 0));
        assert_eq!(current_raw_mapping()["KeyQ"]["withAltGr"], "@");
    }

    /// macLinuxKeyboardMapper.ts `resolveKeyboardEvent`: AltGr is Ctrl+Alt with `keyboard.mapAltGrToCtrlAlt`, and no
    /// modifier without it, so AltGr+Q (`@` on a German layout) is Q as upstream.
    #[test]
    fn alt_gr_is_ctrl_alt_only_when_mapped() {
        let mut held = state("de", 0);
        held.update_mask(1 << 7, 0, 0, 0, 0, 0);
        gpui_platform_linux::set_active_keyboard(&held);
        let modifiers = gpui::Modifiers::none();
        let fallback = Chord::from_keystroke(&gpui::Keystroke { modifiers, key: "@".into(), key_char: Some("@".into()) });
        let press = |map_alt_gr: bool| {
            let mapper = for_layout(&current_layout_info(), &current_raw_mapping(), false, map_alt_gr).unwrap();
            let chord = gpui_platform_linux::with_key_down(xkb_key_code("KeyQ").unwrap(), modifiers, || mapper.event_chord(current_key_event().unwrap(), alt_graph_down(), fallback));
            mapper.dispatch(&mapper.resolve_chord(&chord)[0])
        };
        assert_eq!(press(true).as_deref(), Some("ctrl+alt+[KeyQ]"));
        assert_eq!(press(false).as_deref(), Some("[KeyQ]"));
        assert!(!alt_graph_down(), "no key down outside its dispatch");
    }

    /// A layout switch while the app runs: the A key of an AZERTY layout sits on the US Q, and Ctrl+A stays Ctrl+A.
    #[test]
    fn the_mapping_follows_the_active_group() {
        gpui_platform_linux::set_active_keyboard(&state("us,fr", 0));
        let us_info = current_layout_info();
        let us = active_mapper();
        assert_eq!(ctrl_press(&us, "KeyA", "a"), binding(&us, "ctrl+a"));
        gpui_platform_linux::set_active_keyboard(&state("us,fr", 1));
        assert_ne!(current_layout_info(), us_info, "the mapper is made again");
        assert!(us_info.get("name").is_none(), "the layout info keeps native-keymap's fields");
        let fr = active_mapper();
        assert_eq!(ctrl_press(&fr, "KeyQ", "a").as_deref(), Some("ctrl+[KeyQ]"));
        assert_eq!(ctrl_press(&fr, "KeyQ", "a"), binding(&fr, "ctrl+a"));
        assert_eq!(ctrl_press(&fr, "KeyA", "q"), binding(&fr, "ctrl+q"));
    }
}
