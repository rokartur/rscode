//! cursorMoveCommand.test.ts, with 1-based (line, column) positions as there.

use serde_json::{Value, json};

use super::*;
use crate::editor::edit::tests::editor;
use crate::editor::{LINE_HEIGHT, Selection};

const TEXT: &str = "    \tMy First Line\t \n\tMy Second Line\n    Third Line🐶\n\n1";
const BLANK_LINES: &str = "    \tMy First Line\t \n\tMy Second Line\n    Third Line🐶\n\n1\n2\n3\n\n         \na\nb";
const FOLDED: &str = "line1\nline2\nline3\nline4\nline5";

fn move_to(editor: &mut OpenEditor, (line, column): (usize, usize)) {
    let column = char_column(&editor.document().lines[line - 1], column - 1);
    editor.move_to(Position::new(line - 1, column), false);
}

fn position(editor: &OpenEditor, position: Position) -> (usize, usize) {
    (position.line + 1, utf16_column(&editor.document().lines[position.line], position.column) + 1)
}

fn head(editor: &OpenEditor) -> (usize, usize) {
    position(editor, editor.selection().head)
}

/// Shows `count` whole lines from the 0-based view line `first`.
fn viewport_of(editor: &mut OpenEditor, first: usize, count: usize) -> Viewport {
    editor.scroll.top = first as f32 * LINE_HEIGHT;
    Viewport { width: 500., height: count as f32 * LINE_HEIGHT, char_width: 7., ..Viewport::default() }
}

fn run(editor: &mut OpenEditor, args: Value) {
    editor.cursor_move(CursorMove::parse(&args).unwrap(), Viewport::default());
}

fn check(text: &str, cases: &[((usize, usize), Value, (usize, usize))]) {
    for (from, args, expected) in cases {
        let mut editor = editor(text, "\n");
        move_to(&mut editor, *from);
        run(&mut editor, args.clone());
        assert_eq!(head(&editor), *expected, "{args} from {from:?}");
        assert!(editor.selection().is_empty());
    }
}

#[test]
fn moves_by_characters_and_half_lines() {
    check(
        TEXT,
        &[
            ((1, 8), json!({ "to": "left" }), (1, 7)),
            ((1, 8), json!({ "to": "left", "value": 3 }), (1, 5)),
            ((1, 8), json!({ "to": "left", "by": "halfLine" }), (1, 1)),
            ((2, 3), json!({ "to": "left", "value": 10 }), (1, 21)),
            ((1, 5), json!({ "to": "right" }), (1, 6)),
            ((1, 2), json!({ "to": "right", "value": 6 }), (1, 8)),
            ((1, 4), json!({ "to": "right", "by": "halfLine" }), (1, 14)),
            ((1, 8), json!({ "to": "right", "value": 100 }), (2, 1)),
            // 🐶 is two UTF-16 columns, and a move ends on either side of it.
            ((3, 13), json!({ "to": "right", "value": 4 }), (3, 17)),
            ((3, 17), json!({ "to": "left", "value": 2 }), (3, 15)),
        ],
    );
}

#[test]
fn moves_within_the_view_line() {
    let first = "wrappedLineFirstNonWhitespaceCharacter";
    let last = "wrappedLineLastNonWhitespaceCharacter";
    let mut cases = Vec::new();
    for (to, columns, expected) in [("wrappedLineStart", [8, 6, 1], 1), (first, [8, 6, 1], 6), ("wrappedLineEnd", [8, 19, 21], 21), (last, [8, 19, 21], 19), ("wrappedLineColumnCenter", [8, 11, 21], 11)] {
        cases.extend(columns.map(|column| ((1, column), json!({ "to": to }), (1, expected))));
    }
    check(TEXT, &cases);
    check("  \n", &[((1, 2), json!({ "to": first }), (1, 1)), ((1, 2), json!({ "to": last }), (1, 1))]);
}

#[test]
fn moves_by_lines_and_keeps_the_visible_column() {
    for by in [json!("wrappedLine"), json!("line"), json!("other")] {
        let mut editor = editor(TEXT, "\n");
        move_to(&mut editor, (3, 5));
        for (to, value, expected) in [("up", 2, (1, 5)), ("up", 1, (1, 1)), ("down", 2, (3, 5)), ("down", 9, (5, 2))] {
            run(&mut editor, json!({ "to": to, "by": by, "value": value }));
            assert_eq!(head(&editor), expected, "{to} {value} by {by}");
        }
        move_to(&mut editor, (1, 21));
        for (to, value, expected) in [("down", 2, (3, 17)), ("down", 1, (4, 1)), ("down", 1, (5, 2)), ("up", 4, (1, 21))] {
            run(&mut editor, json!({ "to": to, "by": by, "value": value }));
            assert_eq!(head(&editor), expected, "{to} {value} by {by}");
        }
        move_to(&mut editor, (3, 5));
        for expected in [(2, 2), (1, 5)] {
            run(&mut editor, json!({ "to": "up", "by": by, "select": true }));
            assert_eq!((head(&editor), position(&editor, editor.selection().anchor)), (expected, (3, 5)));
        }
    }
}

#[test]
fn moves_to_blank_lines() {
    let next = json!({ "to": "nextBlankLine", "by": "wrappedLine" });
    let previous = json!({ "to": "prevBlankLine", "by": "wrappedLine" });
    let cases = [((1, 1), &next, (4, 1)), ((7, 1), &previous, (4, 1)), ((8, 1), &next, (11, 1)), ((9, 1), &previous, (4, 1)), ((2, 1), &previous, (1, 1)), ((10, 1), &next, (11, 1))];
    for by_model_lines in [false, true] {
        check(
            BLANK_LINES,
            &cases.clone().map(|(from, args, expected)| {
                let mut args = args.clone();
                if by_model_lines {
                    args.as_object_mut().unwrap().remove("by");
                }
                (from, args, expected)
            }),
        );
    }
}

#[test]
fn moves_to_lines_of_the_viewport() {
    // (0-based first visible line, how many, where to, count, expected)
    for (first, count, to, value, expected) in [
        (0, 5, "viewPortTop", 1, (1, 6)),
        (1, 4, "viewPortTop", 1, (2, 2)),
        (0, 5, "viewPortTop", 3, (3, 5)),
        (0, 3, "viewPortTop", 4, (3, 5)),
        (2, 1, "viewPortCenter", 1, (3, 5)),
        (0, 4, "viewPortCenter", 1, (3, 5)),
        (0, 5, "viewPortBottom", 1, (5, 1)),
        (1, 2, "viewPortBottom", 1, (3, 5)),
        (0, 5, "viewPortBottom", 3, (3, 5)),
        (1, 4, "viewPortBottom", 5, (2, 2)),
        (2, 3, "viewPortIfOutside", 1, (3, 5)),
        (0, 3, "viewPortIfOutside", 1, (2, 1)),
    ] {
        let mut editor = editor(TEXT, "\n");
        let from = if to == "viewPortIfOutside" && first == 0 { (5, 2) } else { (2, 2) };
        move_to(&mut editor, from);
        let viewport = viewport_of(&mut editor, first, count);
        editor.cursor_move(CursorMove::parse(&json!({ "to": to, "value": value })).unwrap(), viewport);
        assert_eq!(head(&editor), expected, "{to} {value} with {count} lines from {first}");
    }
}

#[test]
fn a_fold_is_one_step_by_folded_lines() {
    // (hidden 0-based lines, from, to, count, expected)
    for (hidden, from, to, value, expected) in [
        (3..4, 2, "down", 1., 3),
        (3..4, 3, "down", 1., 5),
        (2..3, 4, "up", 1., 2),
        (2..3, 2, "up", 1., 1),
        (2..3, 1, "down", 3., 5),
        (1..4, 1, "down", 1., 5),
        (1..4, 1, "down", 2., 5),
        (1..4, 5, "up", 2., 1),
        (3..5, 3, "down", 1., 3),
        (3..4, 3, "down", 0.5, 5),
        (2..3, 4, "up", 1.5, 1),
    ] {
        let mut editor = editor(FOLDED, "\n");
        editor.folding.set_hidden_areas(vec![hidden.clone()]);
        move_to(&mut editor, (from, 3));
        run(&mut editor, json!({ "to": to, "by": "foldedLine", "value": value }));
        assert_eq!(head(&editor), (expected, 3), "{to} {value} from {from} with {hidden:?} hidden");
    }
}

#[test]
fn viewport_moves_leave_one_cursor_and_others_move_all() {
    let mut editor = editor(TEXT, "\n");
    let carets = || vec![Selection::caret(Position::new(0, 2)), Selection::caret(Position::new(1, 2))];
    editor.set_selections(carets());
    run(&mut editor, json!({ "to": "wrappedLineEnd", "select": true }));
    let ends = [(0, 20), (1, 15)].map(|(line, end)| Selection { anchor: Position::new(line, 2), head: Position::new(line, end) });
    assert_eq!(editor.selections, ends);
    editor.set_selections(carets());
    let viewport = viewport_of(&mut editor, 0, 5);
    editor.cursor_move(CursorMove::parse(&json!({ "to": "viewPortTop" })).unwrap(), viewport);
    assert_eq!(editor.selections.len(), 1);
}

#[test]
fn unknown_directions_and_units_that_do_not_fit_are_ignored() {
    for args in [json!({}), json!({ "to": "sideways" }), json!({ "to": "Left" })] {
        assert!(CursorMove::parse(&args).is_none(), "{args}");
    }
    for args in [json!({}), json!({ "to": "left" }), json!({ "to": "up", "by": "column" }), json!({ "to": "right", "by": "page" })] {
        assert!(EditorScroll::parse(&args).is_none(), "{args}");
    }
}

#[test]
fn scrolls_by_each_unit() {
    let text = vec!["line"; 100].join("\n");
    // Ten lines fit, so a page is eight.
    for (args, expected) in [
        (json!({ "to": "down" }), 21.),
        (json!({ "to": "up", "value": 3 }), 17.),
        (json!({ "to": "down", "by": "line", "value": 2 }), 22.),
        (json!({ "to": "up", "by": "line", "value": 50 }), 0.),
        (json!({ "to": "down", "by": "page", "value": 2 }), 36.),
        (json!({ "to": "up", "by": "halfPage" }), 16.),
        (json!({ "to": "up", "by": "editor" }), 0.),
        (json!({ "to": "down", "by": "editor" }), 91.),
    ] {
        let mut editor = editor(&text, "\n");
        let viewport = viewport_of(&mut editor, 20, 10);
        editor.scroll_editor(EditorScroll::parse(&args).unwrap(), viewport);
        assert_eq!(editor.scroll.top, expected * LINE_HEIGHT, "{args}");
        assert_eq!(editor.selection(), Selection::default());
    }
}

#[test]
fn reveal_cursor_brings_the_primary_cursor_along() {
    let text = vec!["line"; 100].join("\n");
    for (from, args, expected) in [(20, json!({ "to": "down", "value": 5 }), 25), (29, json!({ "to": "up", "value": 5 }), 23), (22, json!({ "to": "down" }), 22)] {
        let mut editor = editor(&text, "\n");
        editor.set_selections([from, 60].map(|line| Selection::caret(Position::new(line, 2))).to_vec());
        let viewport = viewport_of(&mut editor, 20, 10);
        let mut args = args;
        args["revealCursor"] = json!(true);
        editor.scroll_editor(EditorScroll::parse(&args).unwrap(), viewport);
        assert_eq!(editor.selections, [Selection::caret(Position::new(expected, 2))], "{args}");
    }
}
