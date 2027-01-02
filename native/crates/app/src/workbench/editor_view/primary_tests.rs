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
fn primary_paste_cancels_when_the_caret_moves_away_and_back(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-return", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "ab").unwrap();
    workbench.update_in(cx, |w, window, cx| {
        w.open_file(path, true, window, cx);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        // The reply cannot run until this update yields.
        drop(w.execute_command(PASTE, vec![], window, cx));
        drop(w.execute_command("cursorRight", vec![], window, cx));
        assert_eq!(w.editors.active().unwrap().selection().head, Position::new(0, 1));
        drop(w.execute_command("cursorLeft", vec![], window, cx));
        assert_eq!(w.editors.active().unwrap().selection().head, Position::new(0, 0));
    });
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["ab"]));
    workbench.update_in(cx, |w, window, cx| drop(w.execute_command(PASTE, vec![], window, cx)));
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["Xab"]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_paste_cancels_when_the_peek_changes_files(cx: &mut TestAppContext) {
    use crate::editor::PeekOwner;

    let (dir, workbench, cx) = workbench_in("primary-peek", cx);
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "first").unwrap();
    std::fs::write(&b, "second").unwrap();
    workbench.update_in(cx, |w, window, cx| {
        w.open_file(b.clone(), true, window, cx);
        w.open_file(a.clone(), true, window, cx);
        let id = w.editors.show_in_peek_editor(PeekOwner::References, "file", &a, || unreachable!()).editor.model_id;
        w.focus_code_editor(id, window, cx);
        assert_eq!(w.editors.active().unwrap().model_id, id);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        drop(w.execute_command(PASTE, vec![], window, cx));
        // Same focused editor, version and initial caret, but a different preview before the reply.
        w.editors.show_in_peek_editor(PeekOwner::References, "file", &b, || unreachable!());
        assert_eq!(w.editors.active().unwrap().model_id, id);
    });
    cx.run_until_parked();
    workbench.update_in(cx, |w, window, cx| {
        assert_eq!(w.editors.pane_editor().unwrap().document().lines, ["first"]);
        assert_eq!(w.editors.active().unwrap().document().lines, ["second"]);
        drop(w.execute_command(PASTE, vec![], window, cx));
    });
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["Xsecond"]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_paste_survives_an_unchanged_caret_and_moves_in_another_split(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-other-caret", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "ab").unwrap();
    workbench.update_in(cx, |w, window, cx| {
        w.open_file(path, true, window, cx);
        let other = w.editors.id;
        drop(w.execute_command("workbench.action.splitEditor", vec![], window, cx));
        assert_ne!(w.editors.id, other);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        drop(w.execute_command(PASTE, vec![], window, cx));
        w.editors.active_mut().unwrap().set_selections(vec![Selection::caret(Position::new(0, 0))]);
        w.with_group(other, |w| {
            w.editors.active_mut().unwrap().set_selections(vec![Selection::caret(Position::new(0, 1))]);
            w.primary_selection_changed("api", cx);
        });
    });
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["Xab"]));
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

/// A release outside a row has no paste target, but still finishes the selection.
#[gpui::test]
fn primary_middle_drag_publishes_on_release_outside_the_row(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-drag-release", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta").unwrap();
    workbench.update_in(cx, |w, window, cx| w.open_file(path, true, window, cx));
    cx.run_until_parked();
    let (origin, metrics) = workbench.update_in(cx, |w, window, _| {
        (w.text_area_bounds.get().origin.map(px), w.editor_metrics(w.editors.active().unwrap(), window))
    });
    let row = origin + point(px(0.), px(metrics.line_height / 2.));
    let at = |column: f32| row + point(px(metrics.content_left() + column * metrics.char_width), px(0.));
    for release in [row + point(px(3.), px(0.)), row - point(px(10.), px(0.))] {
        cx.update(|_, cx| cx.write_to_primary(ClipboardItem::new_string("old".into())));
        cx.simulate_mouse_down(at(1.), Middle, Modifiers::none());
        cx.simulate_mouse_move(at(5.), Middle, Modifiers::none());
        cx.simulate_mouse_up(release, Middle, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text())).as_deref(), Some("lpha"));
        workbench.read_with(cx, |w, _| {
            assert!(w.selecting_text.is_none());
            assert_eq!(w.editors.active().unwrap().document().lines, ["alpha beta"]);
        });
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_side_after_group_switch(cx: &mut TestAppContext, command: &str) {
    let (dir, workbench, cx) = workbench_in(command, cx);
    for (name, text) in [("plain", "other"), ("left", "first"), ("right", "second"), ("base", "base"), ("result", "result")] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let uri = |name| crate::editor::uri_value("file", &dir.join(name));
    let args = match command {
        "_workbench.diff" => vec![uri("left"), uri("right"), json!("Diff")],
        "_workbench.openMultiDiffEditor" => vec![json!({
            "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo/1..2" },
            "resources": [{ "originalUri": uri("left"), "modifiedUri": uri("right") }],
        })],
        "_open.mergeEditor" => vec![json!({
            "base": uri("base"), "input1": { "uri": uri("left") }, "input2": { "uri": uri("right") }, "output": uri("result"),
        })],
        _ => unreachable!(),
    };
    let other = workbench.update_in(cx, |w, window, cx| {
        w.open_file(dir.join("plain"), true, window, cx);
        let other = w.editors.id;
        drop(w.execute_command("workbench.action.splitEditor", vec![], window, cx));
        drop(w.execute_command(command, args, window, cx));
        other
    });
    cx.run_until_parked();
    workbench.update_in(cx, |w, window, cx| {
        assert_ne!(w.editors.id, other);
        let side = w.editors.active_diff().and_then(|diff| diff.original_editor.as_ref())
            .or_else(|| w.editors.active_multi_diff().and_then(|input| input.editors().next()))
            .or_else(|| w.editors.active_merge().and_then(|merge| merge.input_editors[0].as_ref())).unwrap().model_id;
        w.focus_code_editor(side, window, cx);
        let editor = w.editors.active_mut().unwrap();
        assert_eq!(editor.model_id, side);
        editor.set_selections(vec![Selection::caret(Position::new(0, 0))]);
        cx.write_to_primary(ClipboardItem::new_string("old".into()));
        drop(w.execute_command("cursorEndSelect", vec![], window, cx));
        assert_eq!(w.editors.active().unwrap().primary_selection_text().as_deref(), Some("first"));
        w.focus_group(other, window, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(110));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text())).as_deref(), Some("first"));
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.id, other));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_diff_side_survives_group_switch(cx: &mut TestAppContext) {
    check_side_after_group_switch(cx, "_workbench.diff");
}

#[gpui::test]
fn primary_multi_diff_side_survives_group_switch(cx: &mut TestAppContext) {
    check_side_after_group_switch(cx, "_workbench.openMultiDiffEditor");
}

#[gpui::test]
fn primary_merge_input_survives_group_switch(cx: &mut TestAppContext) {
    check_side_after_group_switch(cx, "_open.mergeEditor");
}

#[gpui::test]
fn primary_click_tolerates_jitter_across_a_character_midpoint(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-jitter", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta").unwrap();
    let metrics = workbench.update_in(cx, |w, window, cx| {
        w.open_file(path, true, window, cx);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        w.editor_metrics(w.editors.active().unwrap(), window)
    });
    cx.run_until_parked();
    let origin = workbench.read_with(cx, |w, _| w.text_area_bounds.get().origin.map(px));
    let midpoint = origin + point(px(metrics.content_left() + 2.5 * metrics.char_width), px(metrics.line_height / 2.));
    let delta = point(px(1.), px(0.));
    cx.simulate_mouse_down(midpoint - delta, Middle, Modifiers::none());
    cx.simulate_mouse_move(midpoint + delta, Middle, Modifiers::none());
    cx.simulate_mouse_up(midpoint + delta, Middle, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text())).as_deref(), Some("X"));
    workbench.read_with(cx, |w, _| assert_eq!(w.editors.active().unwrap().document().lines, ["alXpha beta"]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn primary_click_on_the_first_visible_row_survives_caret_reveal(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("primary-edge", cx);
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta\n".repeat(200)).unwrap();
    let metrics = workbench.update_in(cx, |w, window, cx| {
        w.open_file(path, true, window, cx);
        cx.write_to_primary(ClipboardItem::new_string("X".into()));
        w.editor_metrics(w.editors.active().unwrap(), window)
    });
    cx.run_until_parked();
    let top = 12. * metrics.line_height;
    workbench.update_in(cx, |w, window, _| {
        let viewport = w.editors.viewport;
        assert!(w.editors.active_mut().unwrap().set_scroll(top, 0., viewport));
        window.refresh();
    });
    cx.run_until_parked();
    let origin = workbench.read_with(cx, |w, _| w.text_area_bounds.get().origin.map(px));
    let at = origin + point(px(metrics.content_left() + 2. * metrics.char_width), px(metrics.line_height / 2.));
    cx.simulate_mouse_down(at, Middle, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| {
        let editor = w.editors.active().unwrap();
        assert_eq!(editor.selection().head, Position::new(12, 2));
        assert!(editor.scroll.top < top);
    });
    cx.simulate_mouse_up(at, Middle, Modifiers::none());
    cx.run_until_parked();
    workbench.read_with(cx, |w, _| {
        let editor = w.editors.active().unwrap();
        assert_eq!(editor.document().lines[12], "alXpha beta");
        assert_eq!(editor.document().lines[11], "alpha beta");
    });
    std::fs::remove_dir_all(dir).unwrap();
}
