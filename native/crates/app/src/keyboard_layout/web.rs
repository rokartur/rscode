//! The keyboard layout in the browser: without native-keymap there is no layout name and no key map, the answers
//! Linux gives without an X display.

use serde_json::Value;

use super::KeyEvent;

pub fn current_key_event() -> Option<KeyEvent> {
    None
}

pub fn current_layout_info() -> Value {
    Value::Null
}

pub fn current_raw_mapping() -> Value {
    Value::Object(serde_json::Map::new())
}
