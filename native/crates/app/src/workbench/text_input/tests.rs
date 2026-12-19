use gpui::{EntityInputHandler, TestAppContext};

use super::*;
use crate::workbench::goto_symbol::tests::{open, run};

/// nativeEditContext.ts `_getNewEditContextState`: the IME sees the selection's whole lines, joined by the EOL.
#[gpui::test]
fn the_input_handler_sees_the_lines_of_the_selection(cx: &mut TestAppContext) {
    let (workbench, cx, _, _) = open(cx, "input-lines", "ab
cd
ef");
    run(&workbench, cx, "cursorDown");
    run(&workbench, cx, "cursorRight");
    run(&workbench, cx, "cursorDownSelect");
    let (text, selected) = workbench.update_in(cx, |workbench, window, cx| {
        let mut adjusted = None;
        let text = workbench.text_for_range(0..100, &mut adjusted, window, cx);
        (text, workbench.selected_text_range(false, window, cx).map(|selection| (selection.range, selection.reversed)))
    });
    assert_eq!(text.as_deref(), Some("cd
ef"));
    assert_eq!(selected, Some((1..4, false)));
    // Reconversion replaces the selected text across the line break.
    workbench.update_in(cx, |workbench, window, cx| workbench.replace_text_in_range(Some(1..4), "X", window, cx));
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().lines.clone());
    assert_eq!(lines, ["ab", "cXf"]);
}

/// `compositionType` with `positionDelta`: the IME's caret inside the marked text places the cursor.
#[gpui::test]
fn the_ime_caret_inside_the_marked_text_places_the_cursor(cx: &mut TestAppContext) {
    let (workbench, cx, _, _) = open(cx, "input-caret", "ab");
    run(&workbench, cx, "cursorEnd");
    workbench.update_in(cx, |workbench, window, cx| workbench.replace_and_mark_text_in_range(None, "\u{304b}\u{306a}", Some(1..1), window, cx));
    let (lines, head) = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        (editor.document().lines.clone(), editor.selection().head)
    });
    assert_eq!(lines, ["ab\u{304b}\u{306a}"]);
    assert_eq!(head, Position::new(0, 3));
    let marked = workbench.update_in(cx, |workbench, window, cx| workbench.marked_text_range(window, cx));
    assert_eq!(marked, Some(2..4));
}

/// `_updateCharacterBounds`: the IME's candidate window opens at the chars it asks for.
#[gpui::test]
fn character_bounds_follow_the_text(cx: &mut TestAppContext) {
    let (workbench, cx, _, _) = open(cx, "input-bounds", "abc");
    let bounds = |range: std::ops::Range<usize>, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| workbench.bounds_for_range(range, Bounds::default(), window, cx)).expect("bounds");
    let (first, second, both) = (bounds(0..1, cx), bounds(1..2, cx), bounds(0..2, cx));
    assert!(first.size.width > px(0.) && first.size.height > px(0.));
    let close = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() < 0.01;
    assert!(close(second.origin.x - first.origin.x, first.size.width));
    assert!(both.origin == first.origin && close(both.size.width, first.size.width * 2.));
}

#[test]
fn utf16_offsets_cross_lines() {
    let lines = ["a\u{1F600}".to_owned(), "bc".to_owned()];
    assert_eq!(utf16_offset(&lines, 2, Position::new(1, 1)), 6);
    assert_eq!(position_at_utf16(&lines, 2, 6), Position::new(1, 1));
    assert_eq!(position_at_utf16(&lines, 2, 4), Position::new(0, 2), "inside the EOL");
    assert_eq!(position_at_utf16(&lines, 2, 99), Position::new(1, 2));
}

/// A fallback or a combining sequence can have an advance unrelated to either sample in fontMeasurements.ts.
#[cfg(target_os = "macos")]
#[test]
fn editor_geometry_follows_native_shaping() {
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, gpui_platform::current_text_system());
    let text = "e\u{301}中ｍ文👩‍💻x";
    let (workbench, cx, _, _) = open(&mut app, "input-shaped", text);
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.update_setting("editor.fontFamily", serde_json::json!("'JetBrains Maple Mono', Menlo"));
        workbench.update_setting("editor.fontSize", serde_json::json!(13));
        window.refresh();
        cx.notify();
    });
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| {
        let editor = workbench.editors.active().unwrap();
        let metrics = workbench.editor_metrics(editor, window);
        let run = gpui::TextStyle { font_family: metrics.font_family.into(), font_weight: metrics.font_weight, ..Default::default() }.to_run(text.len());
        let shaped = window.text_system().shape_line(text.into(), px(metrics.font_size), &[run], None);
        let layout = editor.line_layout(0);
        for column in [2, 3, 4, 5, 8, 9] {
            let byte = text.char_indices().nth(column).map_or(text.len(), |(byte, _)| byte);
            let expected = f32::from(shaped.x_for_index(byte));
            let x = layout.x(column) * metrics.char_width;
            assert!((expected - x).abs() < 0.01, "column {column}, native {expected}, editor {x}");
            assert_eq!(layout.column_at(x / metrics.char_width), column);
        }
        assert_eq!(layout.range(0, 1), layout.range(0, 2), "a highlight of the base covers the combined letter");
        assert_eq!(layout.column_at(layout.width() - 0.01), 9);
        assert_eq!(layout.hover_column(layout.width() + 1.), None);
        let bounds = workbench.bounds_for_range(0..text.encode_utf16().count(), Bounds::default(), window, cx).unwrap();
        assert!((f32::from(bounds.size.width - shaped.width())).abs() < 0.01);
    });
}

/// An ASCII font can be proportional, and a logical selection can be disjoint in the same editor.
#[cfg(target_os = "macos")]
#[test]
fn mixed_direction_and_proportional_rows_share_their_painted_geometry() {
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, gpui_platform::current_text_system());
    let (workbench, cx, _, _) = open(&mut app, "input-proportional", "Wi\naאבb\n中文");
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.update_setting("editor.fontFamily", serde_json::json!("Helvetica"));
        window.refresh();
        cx.notify();
    });
    cx.run_until_parked();
    let previous = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        let first = editor.line_layout(0);
        assert!(first.x(1) > first.width() * 0.7);
        let bidi = editor.line_layout(1);
        let spans = bidi.ranges(0, 2);
        assert_eq!(spans.len(), 2);
        assert!(spans[0].1 < spans[1].0);
        assert_eq!(bidi.hover_column((spans[1].0 + spans[1].1) / 2.), Some(1));
        assert!(bidi.caret(1, 0, false) > bidi.caret(1, 0, true));
        editor.line_layout(2)
    });
    cx.simulate_input("i");
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        assert_eq!(editor.document().lines[0], "iWi");
        assert!(std::rc::Rc::ptr_eq(&previous, &editor.line_layout(2)), "editing a neighbor keeps the shaped row");
    });
}
