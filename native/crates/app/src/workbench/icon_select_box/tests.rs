use super::{GLYPH_SIZE, ICONS, IconSelectBox, IconTarget, KeyAction};

fn key(picker: &IconSelectBox, key: &str) -> Option<KeyAction> {
    picker.key_action(&crate::parse_keystroke(key).unwrap())
}

#[test]
fn the_search_keeps_icons_whose_id_contains_it_and_the_focused_icon() {
    let mut picker = IconSelectBox::new(IconTarget::NewProfile);
    assert_eq!(picker.rendered.len(), ICONS.len());
    picker.focus_icon(16);
    assert_eq!(picker.rendered[16], "terminal-debian");
    picker.search = crate::input_box::InputBox::new("TERMINAL".into());
    picker.filter();
    assert_eq!(picker.rendered, ["terminal", "terminal-debian", "terminal-linux", "terminal-ubuntu"]);
    assert_eq!(picker.focused, Some(1));
    picker.search = crate::input_box::InputBox::new("nothing".into());
    picker.filter();
    assert!(picker.rendered.is_empty());
    assert_eq!(picker.focused, None);
}

#[test]
fn rows_move_twelve_icons_and_leave_the_grid_for_the_input_from_the_first_row() {
    let mut picker = IconSelectBox::new(IconTarget::NewProfile);
    picker.focus_next_row(12);
    assert!(picker.grid_focused);
    assert_eq!(picker.focused, Some(0));
    picker.focus_next_row(12);
    assert_eq!(picker.focused, Some(12));
    picker.focus_last();
    picker.focus_next_row(12);
    assert_eq!(picker.focused, Some(82));
    picker.focus_previous_row(12);
    assert_eq!(picker.focused, Some(70));
    picker.focus_first();
    picker.focus_previous();
    assert_eq!(picker.focused, Some(0));
    picker.focus_previous_row(12);
    assert!(!picker.grid_focused);
}

#[test]
fn the_input_keeps_its_caret_keys_and_the_grid_takes_the_arrows() {
    let mut picker = IconSelectBox::new(IconTarget::NewProfile);
    assert_eq!(key(&picker, "left"), None);
    assert_eq!(key(&picker, "a"), None);
    assert_eq!(key(&picker, "down"), Some(KeyAction::NextRow));
    assert_eq!(key(&picker, "enter"), Some(KeyAction::Select));
    assert_eq!(key(&picker, "space"), None);
    assert_eq!(key(&picker, "escape"), Some(KeyAction::Close));
    picker.grid_focused = true;
    assert_eq!(key(&picker, "left"), Some(KeyAction::Previous));
    assert_eq!(key(&picker, "space"), Some(KeyAction::Select));
    assert_eq!(key(&picker, "shift-down"), None);
}

/// The icon-picker ui-pair drew 15px X glyphs where the reference draws 12px: the codicon span's font wins.
#[test]
fn the_grid_draws_glyphs_at_the_codicon_font_size() {
    let css = std::fs::read_to_string(std::path::Path::new(env!("VSCODE_SRC")).join("src/vs/base/browser/ui/codicons/codicon/codicon.css")).unwrap();
    assert!(css.contains(&format!("font: normal normal normal {GLYPH_SIZE}px/1 codicon;")));
}
