//! Exercise the real editor mouse handlers, including the space below the last row.
use std::time::Duration;

use gpui::{ClipboardItem, Modifiers, MouseButton::Middle, MouseDownEvent, TestAppContext, point, px};
use serde_json::json;

use crate::workbench::Workbench;
use crate::editor::{Position, Selection};

const PASTE: &str = "editor.action.selectionClipboardPaste";

fn workbench_in<'a>(name: &str, cx: &'a mut TestAppContext) -> (std::path::PathBuf, gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext) {
    let (dir, workbench, cx) = super::tests::workbench_in(name, "{}", cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (dir, workbench, cx)
}

#[test]
fn primary_action_is_listed_only_for_writable_editors() {
    let mut keys = crate::contextkey::KeyContext::default();
    let listed = |keys: &crate::contextkey::KeyContext| crate::command_palette::editor_action_picks(keys).iter().any(|pick| pick.id == PASTE);
    assert!(listed(&keys));
    keys.insert("editorReadonly".into(), json!(true));
    assert!(!listed(&keys));
}

#[gpui::test]
fn primary_action_uses_the_active_editor_and_discards_a_late_result(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-command", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "ab").unwrap();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        window.focus(&workbench.status_bar_focus, cx);
        assert!(!workbench.editor_focus.is_focused(window));
        cx.write_to_primary(ClipboardItem::new_string("ok".into()));
        drop(workbench.execute_command(PASTE, vec![], window, cx));
    });
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| {
        assert_eq!(workbench.editors.active().unwrap().document().lines, ["okab"]);
        drop(workbench.execute_command(PASTE, vec![], window, cx));
        workbench.editors.active_mut().unwrap().set_selections(vec![Selection::caret(Position::new(0, 0))]);
    });
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| assert_eq!(workbench.editors.active().unwrap().document().lines, ["okab"]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_keyboard_publication_waits_for_the_last_change_and_survives_collapse(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-keyboard", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "one two").unwrap();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        cx.write_to_primary(ClipboardItem::new_string("old".into()));
        drop(workbench.execute_command("cursorRightSelect", vec![], window, cx));
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(60));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("cursorEndSelect", vec![], window, cx)));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    let primary = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text()));
    assert_eq!(primary(cx).as_deref(), Some("old"));
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(primary(cx).as_deref(), Some("one two"));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("cursorLeft", vec![], window, cx)));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(110));
    cx.run_until_parked();
    assert_eq!(primary(cx).as_deref(), Some("one two"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_selection_survives_restoring_the_other_split(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-split", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "one two").unwrap();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        let left = workbench.editors.id;
        drop(workbench.execute_command("workbench.action.splitEditor", vec![], window, cx));
        assert_ne!(workbench.editors.id, left);
        workbench.with_group(left, |workbench| {
            workbench.editors.active_mut().unwrap().set_selections(vec![Selection { anchor: Position::new(0, 0), head: Position::new(0, 3) }]);
            workbench.primary_selection_changed("api", cx);
        });
        workbench.primary_selection_changed("keyboard", cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(110));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text())).as_deref(), Some("one"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_click_drag_and_modified_press(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-gesture", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta").unwrap();
    let metrics = workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        let editor = workbench.editors.active().unwrap();
        workbench.editor_metrics(editor, window)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let origin = workbench.read_with(cx, |w, _| w.text_area_bounds.get().origin.map(px));
    let at = |column: f32| origin + point(px(metrics.content_left() + column * metrics.char_width), px(metrics.line_height / 2.));
    let plain = Modifiers::none();
    cx.simulate_mouse_down(at(2.), Middle, plain);
    cx.simulate_mouse_move(at(6.), Middle, plain);
    workbench.read_with(cx, |w, _| assert!(!w.editors.active().unwrap().selection().is_empty()));
    cx.simulate_mouse_move(at(2.), Middle, plain);
    cx.simulate_mouse_up(at(2.), Middle, plain);
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["alpha beta"]));
    cx.simulate_mouse_down(at(2.), Middle, plain);
    cx.simulate_mouse_up(at(2.), Middle, plain);
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["alXpha beta"]));
    let alt = Modifiers { alt: true, ..plain };
    cx.simulate_mouse_down(at(7.), Middle, alt);
    cx.simulate_mouse_up(at(7.), Middle, alt);
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().selections.len(), 2));
    cx.simulate_event(MouseDownEvent { position: at(8.), button: Middle, click_count: 2, modifiers: plain, first_mouse: false });
    cx.simulate_mouse_up(at(8.), Middle, plain);
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text())).as_deref(), Some("beta"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn paste_below_document(cx: &mut TestAppContext, name: &str, text: &str, fold: bool, column: usize) {
    let (dir, workbench, cx) = workbench_in(name, cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, text).unwrap();
    let metrics = workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        if fold {
            let editor = workbench.editors.active_mut().unwrap();
            editor.refresh_folding_ranges();
            editor.run_folding_command("editor.foldAll");
            assert_eq!(editor.last_shown_position(), Position::new(0, column));
        }
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        let editor = workbench.editors.active().unwrap();
        workbench.editor_metrics(editor, window)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let origin = workbench.read_with(cx, |w, _| w.text_area_bounds.get().origin.map(px));
    let below = origin + point(px(metrics.content_left() + 10.), px(metrics.line_height * 4.5));
    cx.simulate_mouse_down(below, Middle, Modifiers::none());
    cx.simulate_mouse_up(below, Middle, Modifiers::none());
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| {
        let editor = w.editors.active().unwrap();
        assert_eq!(editor.selection().head, Position::new(0, column + 1));
        assert!(editor.document().lines[0].ends_with('X'));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_below_fold_pastes_on_visible_line(cx: &mut TestAppContext) {
    paste_below_document(cx, "primary-fold", "start\n  hidden\n  tail", true, 5);
}

#[gpui::test]
fn primary_below_truncated_line_pastes_after_its_last_character(cx: &mut TestAppContext) {
    paste_below_document(cx, "primary-long", &"x".repeat(10_001), false, 10_001);
}
