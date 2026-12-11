use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use exthost::scan::scan_extension;
use gpui::{TestAppContext, VisualTestContext, px};
use serde_json::{Value, json};

use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::multi_diff_editor::{FileListRow, Row};
use crate::theme::load_theme;
use crate::workbench::Workbench;

fn workbench_in<'a>(name: &str, cx: &'a mut TestAppContext) -> (PathBuf, gpui::Entity<Workbench>, Receiver<HostMessage>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour").unwrap();
    std::fs::write(dir.join("b.txt"), "one\nTWO\nthree\ninserted\nfour").unwrap();
    std::fs::write(dir.join("c.txt"), "alpha\nbeta").unwrap();
    let (sender, receiver) = channel();
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None)));
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(sender), cx));
    (dir, workbench, receiver, cx)
}

fn file_uri(path: &Path) -> Value {
    crate::editor::uri_value("file", path)
}

#[gpui::test]
fn open_multi_diff_editor_shows_every_file_and_collapses_them(cx: &mut TestAppContext) {
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-open", cx);
    let (a, b, c) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")), file_uri(&dir.join("c.txt")));
    let options = json!({
        "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo/1..2" },
        "title": "Changes",
        "resources": [{ "originalUri": a, "modifiedUri": b }, { "modifiedUri": c }],
    });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options.clone()], window, cx)));
    cx.run_until_parked();

    let (names, rows, added) = workbench.read_with(cx, |workbench, _| {
        let names: Vec<String> = workbench.editors.editors.iter().map(|editor| workbench.editor_name(editor)).collect();
        let input = workbench.editors.active_multi_diff().unwrap();
        let rows = input.files[0].rows(&workbench.editors.model("file", &dir.join("a.txt")).unwrap().document().lines, 5, true, &[], &[]);
        (names, rows, input.files[1].status())
    });
    assert_eq!(names, ["Changes (2 files)"]);
    let line = |original, modified| Row::Line { original, modified };
    assert_eq!(rows, [line(Some(0), Some(0)), line(Some(1), Some(1)), line(Some(2), Some(2)), line(None, Some(3)), line(Some(3), Some(4))]);
    assert_eq!(added, Some("A"));

    // mainThreadEditorTabs.ts: a MultiDiffEditorInput tab lists the files with both sides.
    let opened = receiver.try_iter().filter(|message| message.method == "$acceptTabOperation").map(|message| message.args[0].clone()).filter(|operation| operation["kind"] == 0).last().unwrap();
    assert_eq!(opened["tabDto"]["input"]["kind"], 11);
    assert_eq!(opened["tabDto"]["input"]["diffEditors"].as_array().unwrap().len(), 1);
    assert_eq!(opened["tabDto"]["input"]["diffEditors"][0]["modified"]["path"], b["path"]);

    // The same source activates the open editor.
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.len()), 1);

    let collapsed = |workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files.iter().map(|file| file.collapsed).collect::<Vec<_>>());
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.collapseAll", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(collapsed(&workbench, cx), [true, true]);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.expandAll", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(collapsed(&workbench, cx), [false, false]);

    // actions.ts: the editor title's items read these keys.
    let context = workbench.update_in(cx, |workbench, window, _| workbench.key_context(window));
    assert_eq!((&context["activeEditor"], &context["multiDiffEditorAllCollapsed"]), (&json!("multiDiffEditor"), &json!(false)));

    // Opening selected the first change ("Initialize first change"); Next Change walks on to b.txt's second change,
    // then the added file's, and wraps.
    let mut cursors = vec![workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().cursor)];
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().scroll_top), 0.);
    assert!(workbench.update_in(cx, |workbench, window, _| workbench.editor_focus.is_focused(window)));
    for _ in 0..3 {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.goToNextChange", Vec::new(), window, cx)));
        cursors.push(workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().cursor));
    }
    assert_eq!(cursors, [Some((0, 2)), Some((0, 4)), Some((1, 1)), Some((0, 2))]);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.goToPreviousChange", Vec::new(), window, cx)));
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().cursor), Some((1, 1)));

    // The models stay open while the editor shows them.
    workbench.update(cx, |workbench, _| workbench.editors.release_models(std::time::Instant::now() + std::time::Duration::from_secs(3600)));
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &dir.join("c.txt")).is_some()));

    // Open File opens the modified file.
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.goToFile", vec![c], window, cx)));
    cx.run_until_parked();
    let active = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().name());
    assert_eq!(active, "c.txt");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_file_that_does_not_load_shows_the_binary_placeholder_and_reveal_scrolls_to_its_line(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-reveal", cx);
    let lines: Vec<String> = (1..=200).map(|line| format!("line {line}")).collect();
    std::fs::write(dir.join("long-a.txt"), lines.join("\n")).unwrap();
    let mut changed = lines.clone();
    changed[149] = "changed".into();
    std::fs::write(dir.join("long-b.txt"), changed.join("\n")).unwrap();
    // Named to sort before long-b.txt: the diffs follow the file list's path order.
    let missing = file_uri(&dir.join("a-missing.bin"));
    let long_b = file_uri(&dir.join("long-b.txt"));
    let options = json!({
        "title": "Commit",
        "resources": [{ "originalUri": missing, "modifiedUri": missing }, { "originalUri": file_uri(&dir.join("long-a.txt")), "modifiedUri": long_b }],
        "reveal": { "modifiedUri": long_b, "range": { "startLineNumber": 150, "startColumn": 1, "endLineNumber": 150, "endColumn": 1 } },
    });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let (unloadable, cursor, scroll_top) = workbench.read_with(cx, |workbench, _| {
        let input = workbench.editors.active_multi_diff().unwrap();
        (input.files.iter().map(|file| file.unloadable).collect::<Vec<_>>(), input.cursor, input.scroll_top)
    });
    assert_eq!(unloadable, [true, false]);
    assert_eq!(cursor, Some((1, 150)));
    // Line 150 sits below the binary file (header 32, placeholder 100, padding 8), so the list scrolls past it.
    assert!(scroll_top > 140., "scrolled to {scroll_top}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_history_item_source_lists_its_changes_and_the_file_list_toggles(cx: &mut TestAppContext) {
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-history", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    let query = json!({ "repositoryId": "scm3", "historyItemId": "abc", "historyItemParentId": "def" }).to_string();
    let options = json!({ "title": "abc - subject", "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo", "query": query } });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    // ScmHistoryItemResolver: the repository's history provider answers with the item's changes.
    let call = receiver.try_iter().find(|message| message.method == "$provideHistoryItemChanges").unwrap();
    assert_eq!(call.args, [json!(3), json!("abc"), json!("def")]);
    drop(call.reply.unwrap().send(Ok(json!([{ "uri": b, "originalUri": a, "modifiedUri": b }]))));
    cx.run_until_parked();
    let name = workbench.read_with(cx, |workbench, _| workbench.editor_name(&workbench.editors.editors[0]));
    assert_eq!(name, "abc - subject (1 file)");

    // The file list shows until Toggle Files hides it.
    let visible = |workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext| workbench.update_in(cx, |workbench, window, _| workbench.key_context(window)["multiDiffEditorFileListEnabled"].clone());
    assert_eq!(visible(&workbench, cx), json!(true));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.toggleFileList", Vec::new(), window, cx)));
    assert_eq!(visible(&workbench, cx), json!(false));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.focusFileList", Vec::new(), window, cx)));
    assert_eq!(visible(&workbench, cx), json!(true));
    cx.run_until_parked();

    // Files View & Position moves the list to the left of the diffs and back.
    let positions = workbench.update_in(cx, |workbench, window, _| {
        let context = workbench.key_context(window);
        crate::menus::menu_actions(&workbench.menus, crate::menus::MenuId::MultiDiffEditorFilesViewAndPosition, &context)
    });
    assert!(format!("{positions:?}").contains("\"Left\"") && format!("{positions:?}").contains("\"Right\""), "{positions:?}");
    let list_left = |cx: &mut VisualTestContext| cx.debug_bounds("multi-diff-file-list").expect("the file list draws").left();
    let right = list_left(cx);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.positionFileListLeft", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(workbench.update_in(cx, |workbench, window, _| workbench.key_context(window)["multiDiffEditorFileListPosition"].clone()), json!("left"));
    let left = list_left(cx);
    assert!(left < right, "the list moved from x {right:?} to {left:?}");
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.positionFileListRight", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(list_left(cx), right);

    // The sash drags the list wider and stores the width; a double click gives back the default 260px.
    let list_width = |cx: &mut VisualTestContext| f32::from(cx.debug_bounds("multi-diff-file-list").unwrap().size.width);
    assert_eq!(list_width(cx), 260.);
    let sash = cx.debug_bounds("multi-diff-file-list-sash").expect("the sash draws").center();
    cx.simulate_mouse_down(sash, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(sash - gpui::point(px(40.), px(0.)), Some(gpui::MouseButton::Left), gpui::Modifiers::none());
    cx.simulate_mouse_up(sash - gpui::point(px(40.), px(0.)), gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(list_width(cx), 300.);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.profile_storage.lock().unwrap().get("multiDiffEditor.fileListWidth").map(str::to_string)), Some("300".into()));
    let sash = cx.debug_bounds("multi-diff-file-list-sash").unwrap().center();
    cx.simulate_event(gpui::MouseDownEvent { button: gpui::MouseButton::Left, position: sash, modifiers: gpui::Modifiers::none(), click_count: 2, first_mouse: false });
    cx.simulate_mouse_up(sash, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(list_width(cx), 260.);

    // multiDiffEditorWithFileListWidget.ts 1.148.0: a window too narrow for 400px of diffs and 160px of list keeps the
    // list at its minimum width; the diffs give up theirs.
    let size = cx.update(|window, _| window.bounds().size);
    cx.simulate_resize(gpui::size(px(500.), size.height));
    // The frame after the resize measures the width; the next one lays the list out with it.
    cx.run_until_parked();
    cx.update(|window, cx| drop(window.draw(cx)));
    assert_eq!(list_width(cx), 160., "the list keeps its minimum width in a narrow editor");
    assert_eq!(visible(&workbench, cx), json!(true));
    cx.simulate_resize(size);
    cx.run_until_parked();
    cx.update(|window, cx| drop(window.draw(cx)));
    assert_eq!(list_width(cx), 260.);

    // actions.ts 1.148.0: Toggle Files is a split button, on `actionBar.toggledBackground` while the list shows, whose
    // dropdown lists the view modes and the sides but not Toggle Files.
    assert!(cx.debug_bounds("split-button-primary-multiDiffEditor.toggleFileList").is_some(), "Toggle Files is the primary");
    let (split, toggle) = (cx.debug_bounds("split-editor").unwrap(), cx.debug_bounds("split-button-MultiDiffEditorFileListToggle").unwrap());
    assert!(split.right() <= toggle.left(), "Split Editor (order 100000) comes before Toggle Files (100001): {split:?} {toggle:?}");
    let chevron = cx.debug_bounds("split-button-dropdown-MultiDiffEditorFileListToggle").unwrap().center();
    cx.simulate_click(chevron, gpui::Modifiers::none());
    cx.run_until_parked();
    let dropdown = workbench.read_with(cx, |workbench, _| {
        let menu = workbench.context_menu.as_ref().expect("the chevron opens the dropdown");
        menu.levels[0].actions.iter().map(|action| match action {
            crate::menus::MenuAction::Command { title, checked, .. } => format!("{title}{}", if *checked { " *" } else { "" }),
            _ => "-".into(),
        }).collect::<Vec<_>>()
    });
    assert_eq!(dropdown, ["View as List *", "View as Tree", "-", "Left", "Right *"]);
    cx.simulate_keystrokes("escape");
    let checked = workbench.update_in(cx, |workbench, window, _| {
        let context = workbench.key_context(window);
        crate::menus::menu_actions(&workbench.menus, crate::menus::MenuId::MultiDiffEditorFileListToggle, &context)[0].clone()
    });
    assert!(matches!(checked, crate::menus::MenuAction::Command { checked: true, .. }), "the primary is checked while the list shows: {checked:?}");

    // The layout debug state opens as a jsonl model in the side group, which then logs each change as a JSON patch.
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.openLayoutDebug", Vec::new(), window, cx)));
    let lines = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().lines.clone());
    let first: Value = serde_json::from_str(&lines(cx)[0]).unwrap();
    assert_eq!(first["set"]["items"][0]["collapsed"], false);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.groups_in_grid_order().len()), 2);
    workbench.update(cx, |workbench, _| {
        workbench.editors.multi_diffs.values_mut().next().unwrap().files[0].collapsed = true;
        workbench.append_multi_diff_layout_logs();
    });
    let written = lines(cx);
    let last: Value = serde_json::from_str(&written[written.len() - 2]).unwrap();
    assert!(last["patch"].as_array().unwrap().contains(&json!({ "op": "replace", "path": "/items/0/collapsed", "value": true })), "{written:?}");
    workbench.update(cx, |workbench, _| workbench.append_multi_diff_layout_logs());
    assert_eq!(lines(cx).len(), written.len(), "an unchanged state appends nothing");
    std::fs::remove_dir_all(dir).unwrap();
}

/// scmMultiDiffSourceResolver.ts `ScmResolvedMultiDiffSource` follows its group: a splice adds the new file, and a file
/// that stays keeps its state (multiDiffEditorInput.ts keys items by their URIs).
#[gpui::test]
fn an_scm_group_editor_follows_the_group_and_keeps_each_file_state(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-scm-group", cx);
    std::fs::write(dir.join("c.txt"), "c").unwrap();
    let root = dir.to_string_lossy().to_string();
    let raw = |handle: u64, name: &str| {
        let uri = file_uri(&dir.join(name));
        json!([handle, uri, [null, null], "Modified", false, false, "", null, null, uri])
    };
    let input = json!({ "scheme": "vscode-scm", "path": "git/scm0/input" });
    let request = |cx: &mut VisualTestContext, method: &str, args: Vec<Value>| workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_scm_request(method, &args, window, cx)));
    request(cx, "$registerSourceControl", vec![json!(0), Value::Null, json!("git"), json!("Git"), json!({ "scheme": "file", "path": root }), Value::Null, json!(false), input]);
    request(cx, "$registerGroups", vec![json!(0), json!([[2, "workingTree", "Changes", {}, false]]), json!([[2, [[0, 0, [raw(1, "a.txt")]]]]])]);
    let options = json!({ "title": "Changes", "repositoryUri": { "scheme": "file", "path": root }, "resourceGroupId": "workingTree" });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openScmMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    workbench.update(cx, |workbench, _| workbench.active_multi_diff_mut().unwrap().files[0].collapsed = true);
    request(cx, "$spliceResourceStates", vec![json!(0), json!([[2, [[1, 0, [raw(2, "c.txt")]]]]])]);
    cx.run_until_parked();
    let files = workbench.read_with(cx, |workbench, _| {
        let input = workbench.editors.active_multi_diff().unwrap();
        input.files.iter().map(|file| (file.modified.as_ref().unwrap().path.file_name().unwrap().to_string_lossy().to_string(), file.collapsed)).collect::<Vec<_>>()
    });
    assert_eq!(files, [("a.txt".to_string(), true), ("c.txt".to_string(), false)]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// scmMultiDiffSourceResolver.ts `goToFileEditorTitle`: Open File names the editor of a history item's file
/// "{name} ({display id})" (fileEditorInput.ts `preferredName`), and its title puts the name before the path.
#[gpui::test]
fn open_file_of_a_history_item_names_the_editor_after_the_item(cx: &mut TestAppContext) {
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-history-title", cx);
    let path = dir.join("b.txt").to_string_lossy().to_string();
    let (original, modified) = (json!({ "scheme": "git", "path": path, "query": "def" }), json!({ "scheme": "git", "path": path, "query": "abc" }));
    let query = json!({ "repositoryId": "scm3", "historyItemId": "abc", "historyItemParentId": "def", "historyItemDisplayId": "abc1" }).to_string();
    let options = json!({ "title": "abc - subject", "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo", "query": query } });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let call = receiver.try_iter().find(|message| message.method == "$provideHistoryItemChanges").unwrap();
    drop(call.reply.unwrap().send(Ok(json!([{ "uri": modified, "originalUri": original, "modifiedUri": modified }]))));
    cx.run_until_parked();
    for call in receiver.try_iter().filter(|message| message.method == "resolveTextContent") {
        drop(call.reply.unwrap().send(Ok(json!("one"))));
    }
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.goToFile", vec![modified.clone()], window, cx)));
    cx.run_until_parked();
    let (name, scheme) = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        (workbench.editor_name(editor), editor.document().scheme.clone())
    });
    assert_eq!((name.as_str(), scheme.as_str()), ("b.txt (abc1)", "git"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// actions.ts `FocusFileListAction` moves the keyboard focus into the list; its keys move the list's focus and Enter
/// opens the focused file, which takes the focus (multiDiffEditorFileList.ts `_open`).
#[gpui::test]
fn focus_file_list_takes_the_keys_and_enter_opens_the_file(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-file-list-focus", cx);
    let (a, b, c) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")), file_uri(&dir.join("c.txt")));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }, { "modifiedUri": c }] });
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), dir.join("keybindings.json"));
        drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx));
    });
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.focusFileList", Vec::new(), window, cx)));
    cx.run_until_parked();
    let state = |cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, _| {
            let input = workbench.editors.active_multi_diff().unwrap();
            let context = workbench.key_context(window);
            (input.cursor.map(|cursor| cursor.0), input.file_list_focus.clone(), context.get("multiDiffEditorFileListFocus") == Some(&json!(true)), workbench.editor_focus.is_focused(window))
        })
    };
    assert_eq!(state(cx), (Some(0), None, true, false));
    cx.simulate_keystrokes("down");
    assert_eq!(state(cx), (Some(0), Some(FileListRow::File(1)), true, false), "the list's focus moves, the selection stays");
    cx.simulate_keystrokes("enter");
    assert_eq!(state(cx), (Some(1), None, false, true));
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each side of each file is a code editor with its own comments controller: every side's commenting ranges are
/// asked for, so the original side reserves its comment lane too.
#[gpui::test]
fn every_file_side_asks_for_its_commenting_ranges(cx: &mut TestAppContext) {
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-commenting", cx);
    let (a, b, c) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")), file_uri(&dir.join("c.txt")));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }, { "modifiedUri": c }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.handle_comments_request("$registerCommentController", &[json!(1), json!("review"), json!("Review"), json!("test.ext")], window, cx);
        workbench.handle_comments_request("$updateCommentingRanges", &[json!(1)], window, cx);
    });
    cx.run_until_parked();
    // fsPath: a model keyed by its URI string comes back with a lowercase drive letter on Windows.
    let asked: Vec<String> = receiver.try_iter().filter(|message| message.method == "$provideCommentingRanges").map(|message| crate::uri::json_fs_path(&message.args[1])).collect();
    for side in [a, b, c] {
        assert!(asked.contains(&crate::uri::json_fs_path(&side)), "{asked:?} has {side}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// diffEditorItemTemplate.ts gives each file a diff editor with its 35px gutter: Revert Block shows where the modified
/// side is writable and reverts that file's change in its model, with no editor open on it.
#[gpui::test]
fn revert_block_in_a_file_reverts_its_change(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-revert", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let (width, context) = workbench.read_with(cx, |workbench, _| {
        let file = &workbench.editors.active_multi_diff().unwrap().files[0];
        let width = workbench.multi_diff_split(file, true).1;
        let change = &file.diff.as_ref().unwrap().diff.changes[0];
        (width, super::super::diff_gutter::hunk_context(workbench, file.original.as_ref(), file.modified.as_ref().unwrap(), change))
    });
    assert_eq!(width, 35.);
    // Extensions pass the arguments: ranges past the model and resources no diff editor shows change nothing.
    let mut past_end = context.clone();
    past_end["mapping"]["modified"]["endLineNumberExclusive"] = json!(40);
    let mut not_shown = context.clone();
    not_shown["originalUri"] = file_uri(&dir.join("c.txt"));
    for args in [past_end, not_shown] {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("diffEditor.revert", vec![args], window, cx)));
    }
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &dir.join("b.txt")).unwrap().document().lines.clone());
    assert_eq!(lines, ["one", "TWO", "three", "inserted", "four"]);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("diffEditor.revert", vec![context], window, cx)));
    cx.run_until_parked();
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &dir.join("b.txt")).unwrap().document().lines.clone());
    assert_eq!(lines, ["one", "two", "three", "inserted", "four"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// multiDiffEditor.ts `MultiDiffEditorContentMenuOverlay`: the `multiDiffEditor/content` toolbar floats over the diffs
/// while the menu has actions.
#[gpui::test]
fn the_content_menu_floats_over_the_diffs(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-content-menu", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    draw(cx);
    assert!(cx.debug_bounds("multi-diff-floating-menu").is_none(), "no actions, no toolbar");
    workbench.update(cx, |workbench, _| {
        let entry = crate::menus::Entry::Command { id: "port.keep".into(), precondition: None, toggled: None, alt: None };
        workbench.menus.push(crate::menus::MenuItem { menu: crate::menus::MenuId::MultiDiffEditorContent, entry, title: "Keep".into(), group: "navigation".into(), order: 0., when: None });
    });
    draw(cx);
    let menu = cx.debug_bounds("multi-diff-floating-menu").expect("the content menu floats over the diffs");
    let window = cx.update(|window, _| window.viewport_size());
    assert_eq!(f32::from(menu.size.height), 28.);
    assert!(f32::from(window.width - menu.right()) >= 28., "28px from the diffs' right edge");
    let bottom = menu.bottom();
    workbench.update(cx, |workbench, _| {
        let entry = crate::menus::Entry::Command { id: "port.undo".into(), precondition: None, toggled: None, alt: None };
        workbench.menus.push(crate::menus::MenuItem { menu: crate::menus::MenuId::MultiDiffEditorContent, entry, title: "Undo".into(), group: "navigation".into(), order: 1., when: None });
    });
    draw(cx);
    let menu = cx.debug_bounds("multi-diff-floating-menu").unwrap();
    // The reference's toolbar of two actions: 30px high, as far from the bottom as the single button.
    assert_eq!((f32::from(menu.size.height), menu.bottom()), (30., bottom));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A read-only modified side has no Revert Block, so no gutter, and the original keeps half the width.
#[gpui::test]
fn a_read_only_file_has_no_gutter(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-readonly-gutter", cx);
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": file_uri(&dir.join("a.txt")) }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let width = workbench.read_with(cx, |workbench, _| workbench.multi_diff_split(&workbench.editors.active_multi_diff().unwrap().files[0], true).1);
    assert_eq!(width, 0.);
    std::fs::remove_dir_all(dir).unwrap();
}

/// diffEditorItemTemplate.ts: each file side is a code editor drawn where the list shows it. A press focuses that
/// side; the modified side takes typing and undo and its diff follows, the original stays read-only, and find opens
/// over the focused side.
#[gpui::test]
fn a_file_side_is_a_code_editor_that_takes_the_press_typing_and_find(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-editing", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value_derived("diffEditor.useInlineViewWhenSpaceIsLimited", Some(&json!(false))).unwrap());
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (original, modified, line_height) = workbench.read_with(cx, |workbench, _| {
        let file = &workbench.editors.active_multi_diff().unwrap().files[0];
        (file.original_editor.as_ref().unwrap().model_id, file.modified_editor.as_ref().unwrap().model_id, workbench.multi_diff_line_height())
    });
    let selector = |id: u32| -> &'static str { format!("text-area-{id}").leak() };
    let line = |path: &str, cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &dir.join(path)).unwrap().document().lines[1].clone());
    let changes = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files[0].diff.as_ref().unwrap().diff.changes.len());
    assert_eq!(changes(cx), 2);

    let tab = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let index = workbench.editors.active_index().unwrap();
            (workbench.tab_shows_dirty(index), workbench.editors.editors[index].preview)
        })
    };
    assert_eq!(tab(cx), (false, true), "the multi diff editor opens as a preview");

    let area = cx.debug_bounds(selector(modified)).expect("the modified side draws as a code editor");
    let ruler = cx.debug_bounds(format!("overview-ruler-{modified}").leak()).expect("a file side keeps its decorations overview ruler");
    assert_eq!((ruler.right(), ruler.size.height), (area.right(), area.size.height), "the ruler runs along the side's right edge");
    cx.simulate_click(point(area.right() - px(40.), area.top() + px(line_height * 1.5)), Modifiers::none());
    cx.run_until_parked();
    let hidden = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.cursor_blink.borrow().hidden);
    assert!(!hidden(cx));
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert!(hidden(cx), "the focused file side's cursor blinks");
    assert!(cx.debug_bounds("editor-status-workbench.action.editor.changeLanguageMode").is_some(), "the focused side's status entries show");
    assert!(cx.debug_bounds("editor-status-workbench.action.editor.changeEncoding").is_none(), "`toEditorWithEncodingSupport` of a multi diff editor is null");
    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!(line("b.txt", cx), "TWOx");
    let changed: Vec<String> = receiver.try_iter().filter(|message| message.method == "$acceptModelChanged").map(|message| crate::uri::json_fs_path(&message.args[0])).collect();
    assert_eq!(changed, [crate::uri::json_fs_path(&file_uri(&dir.join("b.txt")))], "the host sees the edit of the file, not of the multi diff tab");
    assert_eq!(tab(cx), (true, false), "the edit makes the tab dirty and pins it");
    let tabs = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().map(|tab| (tab.document().path.clone(), tab.preview)).collect::<Vec<_>>());
    assert_eq!(tabs(cx).len(), 1);
    cx.executor().advance_clock(std::time::Duration::from_millis(800));
    cx.run_until_parked();
    assert_eq!(tabs(cx)[1], (dir.join("b.txt"), false), "textFileEditorTracker opens the dirty file pinned");
    let opened: Vec<Value> = receiver.try_iter().filter(|message| message.method == "$acceptTabOperation" && message.args[0]["kind"] == 0).map(|message| message.args[0]["tabDto"]["input"]["uri"]["path"].clone()).collect();
    assert_eq!(opened, [file_uri(&dir.join("b.txt"))["path"].clone()], "the host sees the opened tab, so TypeScript validates the file");
    let active = workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().is_some());
    assert!(active, "the dirty file's editor opens inactive");
    let run = |command: &str, cx: &mut VisualTestContext| drop(workbench.update_in(cx, |workbench, window, cx| workbench.execute_command(command, vec![], window, cx)));
    run("undo", cx);
    cx.run_until_parked();
    assert_eq!(line("b.txt", cx), "TWO");
    assert_eq!(tab(cx), (false, false));
    run("cursorHomeSelect", cx);
    cx.simulate_input("two");
    cx.run_until_parked();
    assert_eq!((line("b.txt", cx), changes(cx)), ("two".to_string(), 1), "the edit recomputes the file's diff");
    // The frame after an undo that drops a line lays out the floating widgets with the diff of the new line count.
    cx.simulate_keystrokes("enter");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    run("undo", cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(line("b.txt", cx), "two");

    let area = cx.debug_bounds(selector(original)).expect("the original side draws as a code editor");
    cx.simulate_click(point(area.right() - px(40.), area.top() + px(line_height * 0.5)), Modifiers::none());
    let active = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().model_id);
    assert_eq!(active, original, "the press focused the original side");
    cx.simulate_input("y");
    cx.run_until_parked();
    assert_eq!(line("a.txt", cx), "two", "the original side is read-only");
    drop(workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("actions.find", vec![], window, cx)));
    cx.run_until_parked();
    let area = cx.debug_bounds(selector(original)).unwrap();
    let find = cx.debug_bounds("find-widget").expect("the find widget shows");
    assert!(find.left() >= area.left() && find.right() <= area.right(), "the find widget {find:?} is over the focused original side {area:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn every_drawn_file_side_shows_its_color_decorators(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-colors", cx);
    std::fs::write(dir.join("a.txt"), "one #ff0000\ntwo").unwrap();
    std::fs::write(dir.join("b.txt"), "one #ff0000\nTWO #00ff00").unwrap();
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value_derived("diffEditor.useInlineViewWhenSpaceIsLimited", Some(&json!(false))).unwrap());
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    cx.run_until_parked();
    let colored_lines = |side: crate::diff_editor::ZoneSide, cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let editor = workbench.editors.active_multi_diff().unwrap().files[0].editor(side).unwrap();
            let lines = editor.document().lines.len();
            (0..lines).filter(|line| editor.injected_text_on(*line).iter().any(|injection| injection.owner == crate::editor::injected_text::InjectionOwner::Color)).count()
        })
    };
    assert_eq!(colored_lines(crate::diff_editor::ZoneSide::Modified, cx), 2, "the focused modified side");
    assert_eq!(colored_lines(crate::diff_editor::ZoneSide::Original, cx), 1, "the original side drawn without the focus");
    std::fs::remove_dir_all(dir).unwrap();
}

/// commands.ts `SwitchSide` finds the focused file's diff editor (`findFocusedDiffEditor`).
#[gpui::test]
fn switch_side_moves_to_the_active_files_other_side(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-switch-side", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let focused = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active().map(|editor| (editor.document().name(), editor.selection().head)));
    let caret = |line| crate::editor::Selection::caret(crate::editor::Position::new(line, 1));
    workbench.update(cx, |workbench, _| workbench.editors.active_mut().unwrap().set_selections(vec![caret(4)]));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("diffEditor.switchSide", vec![], window, cx)));
    assert_eq!(focused(cx), Some(("a.txt".to_string(), crate::editor::Position::new(3, 1))), "\"four\" on the original side");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn every_drawn_file_side_draws_its_bracket_pair_guides(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-bracket-guides", cx);
    std::fs::write(dir.join("a.ts"), "if (a) {\n    one();\n}\n").unwrap();
    std::fs::write(dir.join("b.ts"), "if (a) {\n    two();\n}\n").unwrap();
    let (a, b) = (file_uri(&dir.join("a.ts")), file_uri(&dir.join("b.ts")));
    let app_root = Path::new(env!("VSCODE_SRC"));
    workbench.update(cx, |workbench, _| {
        workbench.languages = Languages::new(&[scan_extension(&app_root.join("extensions/typescript-basics"), true).unwrap()]);
        let mut settings = workbench.settings.lock().unwrap();
        settings.update_value_derived("diffEditor.useInlineViewWhenSpaceIsLimited", Some(&json!(false))).unwrap();
        settings.update_value_derived("editor.guides.bracketPairs", Some(&json!(true))).unwrap();
    });
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (original, modified) = workbench.read_with(cx, |workbench, _| {
        let file = &workbench.editors.active_multi_diff().unwrap().files[0];
        (file.original_editor.as_ref().unwrap().model_id, file.modified_editor.as_ref().unwrap().model_id)
    });
    for (side, model_id) in [("original", original), ("modified", modified)] {
        let guide = cx.debug_bounds(format!("bracket-pair-guide-{model_id}-1").leak());
        assert!(guide.is_some(), "the {side} side draws the guide of `{{ }}` beside its inside line");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_press_on_the_inline_deleted_lines_leaves_the_cursor(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-zone-press", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value_derived("diffEditor.renderSideBySide", Some(&json!(false))).unwrap());
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (modified, line_height) = workbench.read_with(cx, |workbench, _| {
        (workbench.editors.active_multi_diff().unwrap().files[0].modified_editor.as_ref().unwrap().model_id, workbench.multi_diff_line_height())
    });
    let selection = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files[0].modified_editor.as_ref().unwrap().selection())
    };
    let before = selection(cx);
    let area = cx.debug_bounds(format!("text-area-{modified}").leak()).expect("the modified side draws as a code editor");
    // Inline, the deleted "two" is a view zone between "one" and "TWO".
    cx.simulate_click(point(area.right() - px(40.), area.top() + px(line_height * 1.5)), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(selection(cx), before, "a press on a view zone is not a press below the last line");
    let focused = workbench.update_in(cx, |workbench, window, _| workbench.editor_focus.is_focused(window));
    assert!(!focused, "the press blurs the editor");
    std::fs::remove_dir_all(dir).unwrap();
}

/// diffEditorViewZones.ts fills are `suppressMouseDown` zones: a press in the upper half takes the end of the line
/// above, in the lower half the start of the line below (mouseTarget.ts `_getZoneAtCoord`).
#[gpui::test]
fn a_press_on_a_side_by_side_fill_places_the_cursor_around_it(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-fill-press", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value_derived("diffEditor.useInlineViewWhenSpaceIsLimited", Some(&json!(false))).unwrap());
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (original, line_height) = workbench.read_with(cx, |workbench, _| (workbench.editors.active_multi_diff().unwrap().files[0].original_editor.as_ref().unwrap().model_id, workbench.multi_diff_line_height()));
    let area = cx.debug_bounds(format!("text-area-{original}").leak()).expect("the original side draws as a code editor");
    let mut press = |y: f32| {
        // The original's fill for the inserted line 4 sits below its line 3.
        let position = point(area.right() - px(40.), area.top() + px(line_height * y));
        cx.simulate_click(position, Modifiers::none());
        workbench.update_in(cx, |workbench, window, _| {
            let file = &workbench.editors.active_multi_diff().unwrap().files[0];
            (file.original_editor.as_ref().unwrap().selections[0].end(), workbench.editor_focus.is_focused(window))
        })
    };
    assert_eq!(press(3.25), (crate::editor::Position::new(2, 5), true));
    assert_eq!(press(3.75), (crate::editor::Position::new(3, 0), true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_find_widget_space_of_a_file_side_moves_its_rows_down(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-find-space", cx);
    let (a, b) = (file_uri(&dir.join("a.txt")), file_uri(&dir.join("b.txt")));
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value_derived("diffEditor.renderSideBySide", Some(&json!(false))).unwrap());
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": a, "modifiedUri": b }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (modified, line_height) = workbench.read_with(cx, |workbench, _| {
        (workbench.editors.active_multi_diff().unwrap().files[0].modified_editor.as_ref().unwrap().model_id, workbench.multi_diff_line_height())
    });
    let rows = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let file = &workbench.editors.active_multi_diff().unwrap().files[0];
            (workbench.multi_diff_rows(file, false), workbench.multi_diff_file_height(file, false, line_height))
        })
    };
    let (before, height) = rows(cx);
    let area = cx.debug_bounds(format!("text-area-{modified}").leak()).unwrap();
    cx.simulate_click(point(area.right() - px(40.), area.top() + px(line_height * 0.5)), Modifiers::none());
    drop(workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("actions.find", vec![], window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (after, grown) = rows(cx);
    // findWidget.ts `_showViewZone`: a view zone of the find input's height above line 1.
    assert_eq!(after[0], Row::Top { original: 0., modified: 33. });
    assert_eq!(&after[1..], &before[..]);
    assert_eq!(grown, height + 33.);
    // Inline the original editor never draws: it has no area of its own, and no find space either.
    let find_space = workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files[0].find_space);
    assert_eq!(find_space, (0., 33.));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn view_as_tree_orders_the_diffs_folders_first_and_collapses_a_folder(cx: &mut TestAppContext) {
    let (dir, workbench, _receiver, cx) = workbench_in("multi-diff-tree", cx);
    for path in ["src/deep/d.txt", "lib/e.txt"] {
        std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
        std::fs::write(dir.join(path), "x").unwrap();
    }
    workbench.update(cx, |workbench, _| {
        workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), dir.join("keybindings.json"));
    });
    let resources: Vec<Value> = ["c.txt", "src/deep/d.txt", "a.txt", "lib/e.txt"].iter().map(|path| json!({ "modifiedUri": file_uri(&dir.join(path)) })).collect();
    let options = json!({ "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo/tree" }, "title": "Changes", "resources": resources });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let order = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let input = workbench.editors.active_multi_diff().unwrap();
            input.files.iter().map(|file| file.label_side().unwrap().path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()
        })
    };
    // sortMultiDiffEditorFileListItems: by path as a list, a shallower path first.
    assert_eq!(order(cx), ["a.txt", "c.txt", "e.txt", "d.txt"]);

    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.viewFileListAsTree", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(order(cx), ["e.txt", "d.txt", "a.txt", "c.txt"]);
    assert_eq!(workbench.update_in(cx, |workbench, window, _| workbench.key_context(window)["multiDiffEditorFileListViewMode"].clone()), json!("tree"));
    // The rows: lib, e.txt, src/deep (compressed), d.txt, a.txt, c.txt; collapsing lib hides e.txt.
    let deep: &'static str = format!("multi-diff-file-list-folder-{}", Path::new("src").join("deep").display()).leak();
    let deep_top = |cx: &mut VisualTestContext| cx.debug_bounds(deep).expect("the compressed folder draws").top();
    let lib = cx.debug_bounds("multi-diff-file-list-folder-lib").expect("the folder draws");
    assert_eq!(deep_top(cx) - lib.top(), px(44.));
    cx.simulate_click(lib.center(), gpui::Modifiers::none());
    assert_eq!(deep_top(cx), lib.top() + px(22.));

    // The keys move over the folders too: Right opens lib, then goes to its file; Left back to lib; Enter closes it.
    let focus = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().file_list_focus.clone());
    assert_eq!(focus(cx), Some(FileListRow::Folder("lib".into())));
    cx.simulate_keystrokes("right");
    assert_eq!(deep_top(cx) - lib.top(), px(44.));
    cx.simulate_keystrokes("right");
    assert_eq!(focus(cx), Some(FileListRow::File(0)));
    cx.simulate_keystrokes("down");
    assert_eq!(focus(cx), Some(FileListRow::Folder("src/deep".into())));
    cx.simulate_keystrokes("up left");
    assert_eq!(focus(cx), Some(FileListRow::Folder("lib".into())));
    cx.simulate_keystrokes("enter");
    assert_eq!(deep_top(cx), lib.top() + px(22.));

    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("multiDiffEditor.viewFileListAsList", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(order(cx), ["a.txt", "c.txt", "e.txt", "d.txt"]);
    assert!(cx.debug_bounds("multi-diff-file-list-folder-lib").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

/// hideUnchangedRegionsFeature.ts: a file's bars follow a drag line by line, a press without movement shows
/// `revealLineCount` lines, lines shown at a region's bottom keep the line below it in place in the list, and the
/// breadcrumbs of the hidden range (diffEditorBreadcrumbs contribution) reveal their symbol.
#[gpui::test]
fn unchanged_bars_drag_and_the_breadcrumbs_reveal_their_symbol(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point};
    let (dir, workbench, receiver, cx) = workbench_in("multi-diff-unchanged-drag", cx);
    let lines: Vec<String> = (1..=300).map(|line| format!("line {line}")).collect();
    std::fs::write(dir.join("d.txt"), lines.join("\n")).unwrap();
    let mut changed = lines.clone();
    changed[149] = "changed".into();
    std::fs::write(dir.join("e.txt"), changed.join("\n")).unwrap();
    workbench.update(cx, |workbench, _| workbench.language_features.register(crate::workbench::document_symbols::REGISTER, vec![json!(11), json!("*"), json!("Test")]));
    let options = json!({ "title": "Changes", "resources": [{ "originalUri": file_uri(&dir.join("d.txt")), "modifiedUri": file_uri(&dir.join("e.txt")) }] });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
    cx.run_until_parked();
    let line_height = workbench.read_with(cx, |workbench, _| workbench.multi_diff_line_height());
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    // The first region shows whole and the list scrolls to its end: the second region's placeholder is in view.
    workbench.update(cx, |workbench, _| workbench.active_multi_diff_mut().unwrap().files[0].unchanged[0].show_all());
    draw(cx);
    workbench.update(cx, |workbench, _| {
        let file = &workbench.editors.active_multi_diff().unwrap().files[0];
        let total = workbench.multi_diff_file_height(file, workbench.diff_side_by_side(), line_height);
        let input = workbench.active_multi_diff_mut().unwrap();
        input.scroll_top = total - input.view_height.get();
    });
    draw(cx);
    let state = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let input = workbench.editors.active_multi_diff().unwrap();
            let region = input.files[0].unchanged[1];
            (region.visible_top, region.visible_bottom, input.scroll_top)
        })
    };
    let (_, _, scroll) = state(cx);

    let bottom = cx.debug_bounds("multi-diff-hidden-0-1-bottom").expect("the second region's bottom bar draws").center();
    cx.simulate_mouse_down(bottom, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(bottom.x, bottom.y - px(line_height * 3.)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(bottom.x, bottom.y - px(line_height * 3.)), MouseButton::Left, Modifiers::none());
    assert_eq!(state(cx), (0, 3, scroll + line_height * 3.), "a drag up shows a line per line height above the line below the region, which stays in place");
    draw(cx);
    let bottom = cx.debug_bounds("multi-diff-hidden-0-1-bottom").unwrap().center();
    cx.simulate_mouse_down(bottom, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(bottom, MouseButton::Left, Modifiers::none());
    assert_eq!(state(cx), (0, 23, scroll + line_height * 23.), "a press shows revealLineCount more lines");
    draw(cx);
    let top = cx.debug_bounds("multi-diff-hidden-0-1-top").unwrap().center();
    cx.simulate_mouse_down(top, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(top.x, top.y + px(line_height * 2.)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(top.x, top.y + px(line_height * 2.)), MouseButton::Left, Modifiers::none());
    assert_eq!(state(cx).0, 2, "a drag down of the top bar shows lines below the change");

    let range = |start: usize, end: usize| json!({ "startLineNumber": start, "startColumn": 1, "endLineNumber": end, "endColumn": 5 });
    crate::workbench::goto_symbol::tests::answer(&receiver, "$provideDocumentSymbols", json!([{ "name": "outer", "detail": "", "kind": 11, "range": range(200, 300), "selectionRange": range(200, 200), "children": [
        { "name": "inner", "detail": "", "kind": 11, "range": range(210, 290), "selectionRange": range(210, 210), "children": [] },
    ] }]), cx);
    draw(cx);
    let hidden = workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files[0].unchanged[1].hidden_modified());
    assert!(hidden.contains(200) && !hidden.contains(300), "outer starts hidden and ends after the hidden range: {hidden:?}");
    let crumb = cx.debug_bounds("multi-diff-breadcrumb-0-1-0").expect("outer's breadcrumb draws").center();
    cx.simulate_mouse_down(crumb, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(crumb, MouseButton::Left, Modifiers::none());
    let hidden = workbench.read_with(cx, |workbench, _| workbench.editors.active_multi_diff().unwrap().files[0].unchanged[1].hidden_modified());
    assert!(!hidden.contains(200), "outer's line shows: {hidden:?}");
    std::fs::remove_dir_all(dir).unwrap();
}
