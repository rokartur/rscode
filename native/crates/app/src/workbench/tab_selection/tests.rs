use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

use crate::workbench::Workbench;
use crate::workbench::editor_groups::tests::{run, workbench_with};

fn names(workbench: &gpui::Entity<Workbench>, ids: Vec<u32>, cx: &mut VisualTestContext) -> Vec<String> {
    workbench.read_with(cx, |workbench, _| ids.iter().map(|id| workbench.editor_name(workbench.editors.editors.iter().find(|editor| editor.model_id == *id).unwrap())).collect())
}

fn selected(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> Vec<String> {
    let ids = workbench.read_with(cx, |workbench, _| workbench.selected_tabs(workbench.editors.id));
    names(workbench, ids, cx)
}

fn open(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> Vec<String> {
    let ids = workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().map(|editor| editor.model_id).collect());
    names(workbench, ids, cx)
}

fn active(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> String {
    let ids = workbench.read_with(cx, |workbench, _| vec![workbench.editors.active_tab().unwrap().model_id]);
    names(workbench, ids, cx).remove(0)
}

fn click(index: usize, modifiers: Modifiers, cx: &mut VisualTestContext) {
    cx.update(|window, cx| drop(window.draw(cx)));
    let selector: &'static str = ["editor-tab-0", "editor-tab-1", "editor-tab-2", "editor-tab-3", "editor-tab-4"][index];
    let tab = cx.debug_bounds(selector).expect("the tab is drawn");
    cx.simulate_click(point(tab.left() + px(12.), tab.center().y), modifiers);
    cx.run_until_parked();
}

/// Ctrl, or Cmd on macOS.
fn secondary() -> Modifiers {
    if cfg!(target_os = "macos") { Modifiers::command() } else { Modifiers::control() }
}

const FILES: [&str; 5] = ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"];

/// multiEditorTabsControl.ts `handleClickOrTouch`: Ctrl+click adds and removes a tab, Shift+click selects from the last
/// tab added, and a plain click leaves one (rscode#2064).
#[gpui::test]
fn modified_clicks_select_several_tabs(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection", &FILES, cx);
    click(0, Modifiers::none(), cx);
    assert_eq!(selected(&workbench, cx), ["a.txt"]);
    click(0, secondary(), cx);
    assert_eq!(selected(&workbench, cx), ["a.txt"], "the only selected tab stays selected");
    click(2, secondary(), cx);
    assert_eq!((selected(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()));
    click(4, Modifiers::shift(), cx);
    assert_eq!(selected(&workbench, cx), ["a.txt", "c.txt", "d.txt", "e.txt"]);
    click(1, Modifiers::shift(), cx);
    assert_eq!((selected(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "b.txt".into(), "c.txt".into()], "b.txt".into()), "the range turns around its anchor");
    click(1, secondary(), cx);
    assert_eq!((selected(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()), "the most recent selected tab is active");
    click(3, Modifiers::none(), cx);
    assert_eq!(selected(&workbench, cx), ["d.txt"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// editorCommandsContext.ts `getMultiSelectContext`: a command on a selected tab acts on all of them, one on another tab
/// on that tab alone; opening an editor another way ends the selection.
#[gpui::test]
fn commands_act_on_the_selected_tabs(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-commands", &FILES, cx);
    let on_tab = |command: &str, index: usize, cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(command, vec![json!({ "groupId": 0, "editorIndex": index })], window, cx)));
        cx.run_until_parked();
    };
    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    on_tab("workbench.action.pinEditor", 2, cx);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.sticky_count()), 2);
    on_tab("workbench.action.unpinEditor", 0, cx);
    assert_eq!(open(&workbench, cx), ["a.txt", "c.txt", "b.txt", "d.txt", "e.txt"]);
    on_tab("workbench.action.closeActiveEditor", 2, cx);
    assert_eq!(open(&workbench, cx), ["a.txt", "c.txt", "d.txt", "e.txt"], "b is not selected");
    run(&workbench, "workbench.action.closeActiveEditor", cx);
    assert_eq!(open(&workbench, cx), ["d.txt", "e.txt"]);

    click(0, Modifiers::none(), cx);
    click(1, secondary(), cx);
    run(&workbench, "workbench.action.nextEditor", cx);
    assert_eq!(selected(&workbench, cx).len(), 1);
    run(&workbench, "workbench.action.previousEditor", cx);
    assert_eq!(selected(&workbench, cx).len(), 1, "coming back does not select them again");
    std::fs::remove_dir_all(dir).unwrap();
}

/// fileActions.contribution.ts: Compare Selected shows for two selected files and opens their diff, the clicked tab on
/// the left.
#[gpui::test]
fn two_selected_tabs_compare(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-compare", &FILES, cx);
    click(0, Modifiers::none(), cx);
    click(1, secondary(), cx);
    let compares = |cx: &mut VisualTestContext| {
        let index = workbench.read_with(cx, |workbench, _| workbench.editors.active_index().unwrap());
        workbench.update_in(cx, |workbench, window, cx| workbench.show_tab_context_menu(index, gpui::Bounds::default(), window, cx));
        let shown = workbench.read_with(cx, |workbench, _| workbench.context_menu.as_ref().unwrap().levels[0].actions.iter().any(|action| matches!(action, crate::menus::MenuAction::Command { id, .. } if id == "compareSelected")));
        cx.simulate_keystrokes("escape");
        shown
    };
    assert!(compares(cx));
    click(2, secondary(), cx);
    assert!(!compares(cx), "three tabs");
    click(2, secondary(), cx);
    let args = vec![crate::editor::uri_value("file", &dir.join("b.txt"))];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("compareSelected", args, window, cx)));
    cx.run_until_parked();
    let sides = workbench.read_with(cx, |workbench, _| workbench.editors.active_diff().map(|diff| (diff.original.path.clone(), diff.modified.path.clone())));
    assert_eq!(sides, Some((dir.join("b.txt"), dir.join("a.txt"))));
    std::fs::remove_dir_all(dir).unwrap();
}

/// multiEditorTabsControl.ts `onDragStart` and `onDrop`: dragging a selected tab takes the others along, in tab order.
#[gpui::test]
fn selected_tabs_move_together(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-drag", &FILES, cx);
    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    workbench.update_in(cx, |workbench, window, cx| {
        let group = workbench.editors.id;
        let dragged = workbench.dragged_tab(group, 2, cx);
        workbench.move_dragged_tab(&dragged, group, Some(4), window, cx);
    });
    assert_eq!(open(&workbench, cx), ["b.txt", "d.txt", "a.txt", "c.txt", "e.txt"]);
    assert_eq!(selected(&workbench, cx), ["a.txt", "c.txt"]);
    run(&workbench, "workbench.action.moveEditorToRightGroup", cx);
    assert_eq!((open(&workbench, cx).len(), active(&workbench, cx)), (2, "c.txt".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// editorCommands.ts `moveCopySelectedEditors`: the move commands take every selected tab, in tab order, in their group and
/// to another one.
#[gpui::test]
fn move_commands_take_the_selected_tabs(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-move", &FILES, cx);
    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    run(&workbench, "workbench.action.moveEditorRightInGroup", cx);
    assert_eq!(open(&workbench, cx), ["b.txt", "a.txt", "d.txt", "c.txt", "e.txt"]);
    run(&workbench, "workbench.action.moveEditorToEnd", cx);
    assert_eq!(open(&workbench, cx), ["b.txt", "d.txt", "e.txt", "a.txt", "c.txt"]);
    run(&workbench, "workbench.action.moveEditorToStart", cx);
    assert_eq!(open(&workbench, cx), ["a.txt", "c.txt", "b.txt", "d.txt", "e.txt"]);
    assert_eq!(selected(&workbench, cx), ["a.txt", "c.txt"]);
    run(&workbench, "workbench.action.splitEditorToRightGroup", cx);
    assert_eq!((open(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()));
    run(&workbench, "workbench.action.closeGroup", cx);
    assert_eq!(open(&workbench, cx).len(), 5);
    click(0, Modifiers::none(), cx);
    click(1, secondary(), cx);
    run(&workbench, "workbench.action.moveEditorToNextGroup", cx);
    assert_eq!((open(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// multiRowEditorTabsControl.ts: pinned tabs dropped in the unpinned tabs' bar keep their order.
#[gpui::test]
fn pinned_tabs_dropped_in_the_unpinned_bar_keep_their_order(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-unpin", &FILES, cx);
    workbench.update(cx, |workbench, _| {
        workbench.editors.stick(0);
        workbench.editors.stick(1);
    });
    click(0, Modifiers::none(), cx);
    click(1, secondary(), cx);
    workbench.update_in(cx, |workbench, window, cx| {
        let group = workbench.editors.id;
        let dragged = workbench.dragged_tab(group, 1, cx);
        workbench.drop_tab_in_bar(&dragged, group, crate::workbench::editor_groups::TabBar::Unpinned, 2, window, cx);
        assert_eq!(workbench.editors.sticky_count(), 0);
    });
    assert_eq!(open(&workbench, cx), FILES);
    std::fs::remove_dir_all(dir).unwrap();
}

/// editorActions.ts `splitEditor` copies every selected editor into the new group, and `BaseMoveCopyEditorToNewWindowAction`
/// takes every one to the new window.
#[gpui::test]
fn splits_and_new_windows_take_the_selected_tabs(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_with("tab-selection-split", &FILES, cx);
    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    run(&workbench, "workbench.action.splitEditorRight", cx);
    assert_eq!(open(&workbench, cx), ["c.txt", "a.txt"]);
    run(&workbench, "workbench.action.closeGroup", cx);
    assert_eq!(open(&workbench, cx), FILES);

    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    run(&workbench, "workbench.action.copyEditorToNewWindow", cx);
    assert_eq!((open(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()));
    run(&workbench, "workbench.action.closeGroup", cx);
    run(&workbench, "workbench.action.focusFirstEditorGroup", cx);
    click(0, Modifiers::none(), cx);
    click(2, secondary(), cx);
    run(&workbench, "workbench.action.moveEditorToNewWindow", cx);
    assert_eq!((open(&workbench, cx), active(&workbench, cx)), (vec!["a.txt".into(), "c.txt".into()], "c.txt".into()));
    std::fs::remove_dir_all(dir).unwrap();
}
