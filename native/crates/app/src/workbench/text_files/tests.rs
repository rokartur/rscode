use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use exthost::scan::scan_extension;
use files::watcher::{Change, ChangeType};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;

use crate::editor::Position;
use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

/// A workbench over a temp folder whose user settings are `user_settings`.
fn workbench_in<'a>(name: &str, user_settings: &str, cx: &'a mut TestAppContext) -> (PathBuf, gpui::Entity<Workbench>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("rscode-text-files-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("User")).unwrap();
    std::fs::write(dir.join("User/settings.json"), user_settings).unwrap();
    let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
    let settings = Arc::new(Mutex::new(settings));
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(std::sync::mpsc::channel().0), cx);
        workbench.skip_dialogs = true;
        workbench
    });
    (dir, workbench, cx)
}

/// Removes `dir`, which holds the workspace's folders, and tells the workbench what its file watcher would: each folder
/// inside `dir` deleted (`coalesce` drops the deletes below a deleted folder). A test that cleans up while the window
/// still draws leaves no explorer showing files the disk no longer has.
pub(in crate::workbench) fn remove_workspace_from_disk(workbench: &gpui::Entity<Workbench>, dir: &Path, cx: &mut VisualTestContext) {
    std::fs::remove_dir_all(dir).unwrap();
    workbench.update(cx, |workbench, cx| {
        let folders = workbench.workspace().map(|workspace| workspace.folders.iter().map(|folder| folder.fs_path().to_path_buf()).collect::<Vec<_>>()).unwrap_or_default();
        let changes = folders.into_iter().filter(|folder| folder.starts_with(dir)).map(|path| Change { path, kind: ChangeType::Deleted }).collect();
        workbench.files_changed(changes, cx);
    });
}

fn run(workbench: &gpui::Entity<Workbench>, id: &str, args: Vec<serde_json::Value>, cx: &mut VisualTestContext) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(id, args, window, cx)));
    cx.run_until_parked();
}

fn open(workbench: &gpui::Entity<Workbench>, path: &Path, cx: &mut VisualTestContext) {
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(path.to_path_buf(), true, window, cx));
}

fn type_text(workbench: &gpui::Entity<Workbench>, text: &str, cx: &mut VisualTestContext) {
    run(workbench, "type", vec![json!({ "text": text })], cx);
}

fn active_text(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> (String, bool) {
    workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        (editor.document().lines.join("\n"), editor.is_dirty())
    })
}

/// editorService.ts `handleVisibleEditorsChange`: a visible diff watches both resources, and a notebook tab
/// watches its notebook file rather than its focused cell.
#[gpui::test]
fn a_visible_diff_and_notebook_watch_their_disk_resources(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("visible-resources", "{}", cx);
    let original = dir.join("original.txt");
    let modified = dir.join("modified.txt");
    let notebook = dir.join("note book.ipynb");
    std::fs::write(&original, "one").unwrap();
    std::fs::write(&modified, "two").unwrap();
    std::fs::write(&notebook, "{}").unwrap();
    let uri = |path: &Path| crate::editor::uri_value("file", path);
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.execute_command("_workbench.diff", vec![uri(&original), uri(&modified)], window, cx));
    });
    cx.run_until_parked();
    let diff_paths = workbench.read_with(cx, |workbench, _| workbench.visible_disk_resources());
    assert!(diff_paths.contains(&original), "the diff's original side is watched: {diff_paths:?}");
    assert!(diff_paths.contains(&modified), "the diff's modified side is watched: {diff_paths:?}");
    let notebook_uri = crate::editor::uri_value("file", &notebook);
    let key = crate::notebook::uri_string(&notebook_uri);
    workbench.update(cx, |workbench, _| {
        let (model, _) = crate::notebook::NotebookModel::new(notebook_uri, "plaintext", &json!({"cells": [], "metadata": {}}), json!({}));
        workbench.host.notebooks.models.push(model);
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text(crate::notebook::NOTEBOOK_EDITOR_SCHEME, Path::new(&key), "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
    });
    cx.run_until_parked();
    let paths = workbench.read_with(cx, |workbench, _| workbench.visible_disk_resources());
    assert!(paths.contains(&notebook), "the notebook file is watched instead of its focused cell: {paths:?}");
    // A multi diff tab's own document has a non-file scheme; every file's sides are watched instead.
    let extra_a = dir.join("extra-a.txt");
    let extra_b = dir.join("extra-b.txt");
    std::fs::write(&extra_a, "a").unwrap();
    std::fs::write(&extra_b, "b").unwrap();
    let resources = json!([
        { "originalUri": uri(&original), "modifiedUri": uri(&modified) },
        { "originalUri": uri(&extra_a), "modifiedUri": uri(&extra_b) },
        { "originalUri": uri(&original), "modifiedUri": uri(&modified) },
    ]);
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![json!({ "title": "Changes", "resources": resources })], window, cx));
    });
    cx.run_until_parked();
    let paths = workbench.read_with(cx, |workbench, _| workbench.visible_disk_resources());
    assert!(paths.contains(&original) && paths.contains(&modified), "the multi diff's sides are watched: {paths:?}");
    assert!(paths.contains(&extra_a) && paths.contains(&extra_b), "every multi diff file's sides are watched: {paths:?}");
    assert_eq!(paths.iter().filter(|path| *path == &original).count(), 1, "a repeated multi diff file is collected once: {paths:?}");
    // A merge editor tab likewise watches its base, both inputs and its result.
    let merge_files: Vec<PathBuf> = ["base", "input1", "input2", "result"].iter().map(|name| dir.join(format!("{name}.txt"))).collect();
    for file in &merge_files {
        std::fs::write(file, "text").unwrap();
    }
    workbench.update(cx, |workbench, _| {
        let side = |path: &Path| crate::diff_editor::Side { scheme: "file".into(), path: path.to_path_buf() };
        let input = |path: &Path| crate::merge_editor::InputData { side: side(path), title: None, description: None, detail: None };
        let settings = workbench.settings.lock().unwrap();
        let entry = crate::editor::TextDocument::from_text(crate::merge_editor::MERGE_EDITOR_SCHEME, Path::new("/merge-test"), "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        let input = crate::merge_editor::MergeInput::new(side(&merge_files[0]), input(&merge_files[1]), input(&merge_files[2]), side(&merge_files[3]), Vec::new());
        workbench.editors.open_merge(entry, input, false);
    });
    cx.run_until_parked();
    let paths = workbench.read_with(cx, |workbench, _| workbench.visible_disk_resources());
    assert!(merge_files.iter().all(|file| paths.contains(file)), "the merge editor's four inputs are watched: {paths:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A visible editor whose file the UNC policy refuses (its open failed into a placeholder) must not hand the
/// denied path to the watcher, which would canonicalize it before any authorization check.
#[gpui::test]
fn a_visible_unc_path_the_policy_refuses_is_not_watched(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("unc-watch", "{}", cx);
    workbench.update(cx, |workbench, cx| workbench.start_file_watcher(cx));
    let denied = PathBuf::from(r"\\host\share\denied.txt");
    files::unc::restrict_unc_access_on_this_thread(Some(&[]));
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &denied, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.text_files_editors_changed();
    });
    files::unc::restrict_unc_access_on_this_thread(None);
    let watched = workbench.read_with(cx, |workbench, _| workbench.text_files.watched_files.keys().cloned().collect::<Vec<_>>());
    assert!(!watched.contains(&denied), "the refused UNC path is not watched: {watched:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A workspace folder with a link into it, its watcher started after `setup` wrote the files: tests then
/// simulate the folder watch's events through `files_changed`, so the real watcher thread stays quiet.
#[cfg(unix)]
fn alias_workbench<'a>(name: &str, setup: impl Fn(&Path), cx: &'a mut TestAppContext) -> (PathBuf, PathBuf, gpui::Entity<Workbench>, &'a mut VisualTestContext) {
    let (dir, workbench, cx) = workbench_in(name, "{}", cx);
    let workspace_dir = dir.join("ws");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    setup(&workspace_dir);
    std::os::unix::fs::symlink(&workspace_dir, dir.join("alias")).unwrap();
    // A watcher with a silent callback, not `start_file_watcher`: its receiver loop would wake the test
    // scheduler from the watcher thread whenever a registration reports an event. The tests simulate events
    // through `files_changed` instead.
    workbench.update(cx, |workbench, _| {
        workbench.text_files.watcher = files::watcher::Watcher::new(|_| {}).ok();
        workbench.folder = Some(crate::explorer::FileTree::new(config::workspace::Workspace::folder(workspace_dir.clone()), workbench.settings.clone()));
    });
    (dir, workspace_dir, workbench, cx)
}

/// A visible file addressed through a link into a workspace folder: its flat watch is queued like any outside
/// file (the watcher registrar dedups it against the recursive folder watch on its own thread), and when the
/// folder watch reports the file by its folder path, the alias model reloads too.
#[cfg(unix)]
#[gpui::test]
fn a_visible_alias_into_the_workspace_reloads_from_the_folder_watch_event(cx: &mut TestAppContext) {
    let (dir, workspace_dir, workbench, cx) = alias_workbench("alias-watch", |ws| std::fs::write(ws.join("real.txt"), "new").unwrap(), cx);
    let alias_file = dir.join("alias").join("real.txt");
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &alias_file, "old", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.text_files_editors_changed();
    });
    // Asserted while the alias editor is still the visible one: its flat watch is queued.
    let watched = workbench.read_with(cx, |workbench, _| workbench.text_files.watched_files.keys().cloned().collect::<Vec<_>>());
    assert!(watched.contains(&alias_file), "the visible alias file's watch is queued: {watched:?}");
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: workspace_dir.join("real.txt"), kind: ChangeType::Updated }], cx);
    });
    cx.run_until_parked();
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &alias_file).unwrap().document().lines.clone());
    assert_eq!(lines, ["new"], "the alias model reloads from the folder watch's event");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn a_deleted_target_orphans_the_alias_model(cx: &mut TestAppContext) {
    let (dir, workspace_dir, workbench, cx) = alias_workbench("alias-deleted", |ws| {
        std::fs::write(ws.join("real.txt"), "old").unwrap();
        std::fs::remove_file(ws.join("real.txt")).unwrap();
    }, cx);
    let alias_file = dir.join("alias").join("real.txt");
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &alias_file, "old", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
    });
    // The target is gone, so resolution goes through the folder path's parent.
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: workspace_dir.join("real.txt"), kind: ChangeType::Deleted }], cx);
    });
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| workbench.text_files.orphaned.contains(&alias_file)), "the deleted target orphans the alias model");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn a_missing_alias_placeholder_reopens_when_the_target_appears(cx: &mut TestAppContext) {
    let (dir, workspace_dir, workbench, cx) = alias_workbench("alias-missing", |ws| std::fs::write(ws.join("missing.txt"), "created").unwrap(), cx);
    let missing_alias = dir.join("alias").join("missing.txt");
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &missing_alias, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        // Another editor hides the placeholder tab.
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &outside, "outside", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
    });
    let placeholder_active = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &missing_alias).unwrap().last_active);
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: workspace_dir.join("missing.txt"), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &missing_alias).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["created".to_string()]), "the hidden alias placeholder reopens when the target appears");
    let recovered_active = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &missing_alias).unwrap().last_active);
    assert_eq!(recovered_active, placeholder_active, "recovery preserves the tab's activation order for the editor limit");
    let active_path = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().path.clone());
    assert_eq!(active_path, outside, "automatic recovery does not switch the user's tab");
    let watched = workbench.read_with(cx, |workbench, _| workbench.text_files.watched_files.keys().cloned().collect::<Vec<_>>());
    assert!(watched.contains(&outside), "the restored active file stays watched: {watched:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The direct folder-path recovery preserves the selection too: a hidden NotFound placeholder reopened by an
/// `Added` event does not become the active editor.
#[cfg(unix)]
#[gpui::test]
fn a_hidden_direct_placeholder_reopens_without_switching_tabs(cx: &mut TestAppContext) {
    let (dir, workspace_dir, workbench, cx) = alias_workbench("direct-placeholder", |ws| std::fs::write(ws.join("direct.txt"), "direct").unwrap(), cx);
    let direct = workspace_dir.join("direct.txt");
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &direct, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &outside, "outside", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: direct.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &direct).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["direct".to_string()]), "the hidden placeholder reopened with its text");
    let active_path = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().path.clone());
    assert_eq!(active_path, outside, "automatic recovery does not switch the user's tab");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A placeholder in another group reopens by searching every group, without switching the active group.
#[gpui::test]
fn a_placeholder_in_another_group_reopens_without_switching_groups(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("other-group-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    let outside = dir.join("outside.txt");
    std::fs::write(&target, "created").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        let group = workbench.editors.add_group(false);
        workbench.editors.activate_group(group);
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &outside, "outside", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &target).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["created".to_string()]), "the other group's placeholder reopened");
    let active_path = workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().document().path.clone());
    assert_eq!(active_path, outside, "the active group did not switch");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Recovery keeps a diff tab active: the saved selection is the group's tab, not the focused side editor.
#[gpui::test]
fn a_hidden_placeholder_recovery_keeps_the_active_diff_tab(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("diff-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    let original = dir.join("original.txt");
    let modified = dir.join("modified.txt");
    std::fs::write(&target, "created").unwrap();
    std::fs::write(&original, "one").unwrap();
    std::fs::write(&modified, "two").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
    });
    let uri = |path: &Path| crate::editor::uri_value("file", path);
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.execute_command("_workbench.diff", vec![uri(&original), uri(&modified)], window, cx));
    });
    cx.run_until_parked();
    let diff_tab = workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().model_id);
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let active_tab = workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().model_id);
    assert_eq!(active_tab, diff_tab, "the diff tab stays active");
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &target).unwrap().document().lines.clone());
    assert_eq!(lines, ["created"], "the hidden placeholder reopened");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The same missing file open as a placeholder in two groups recovers in both when it is created.
#[gpui::test]
fn a_placeholder_open_in_two_groups_recovers_in_both(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("two-group-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    std::fs::write(&target, "created").unwrap();
    let placeholder = |workbench: &mut Workbench| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
    };
    workbench.update(cx, |workbench, _| placeholder(workbench));
    workbench.update(cx, |workbench, _| {
        let group = workbench.editors.add_group(false);
        workbench.editors.activate_group(group);
        placeholder(workbench);
    });
    let order_before: Vec<u64> = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().filter(|editor| editor.document().path == target).map(|editor| editor.last_active).collect());
    assert_eq!(order_before.len(), 2, "the placeholder is open in both groups");
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let recovered: Vec<(Option<crate::editor::OpenError>, Vec<String>, u64)> = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().filter(|editor| editor.document().path == target).map(|editor| (editor.document().open_error.clone(), editor.document().lines.clone(), editor.last_active)).collect());
    assert_eq!(recovered.iter().map(|(error, _, _)| error.clone()).collect::<Vec<_>>(), [None, None], "both placeholders reopened");
    assert!(recovered.iter().all(|(_, lines, _)| lines == &["created".to_string()]), "both tabs show the created text: {recovered:?}");
    // The hidden group's placeholder keeps its activation order exactly; the active group's tab may be
    // re-marked by `record_active_tab` during `editors_changed`, which only moves it newer.
    assert_eq!(recovered[1].2, order_before[1], "the hidden placeholder keeps its activation order");
    assert!(recovered[0].2 >= order_before[0], "the active placeholder is not made older: {recovered:?}");
    let models: Vec<_> = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().filter(|editor| editor.document().path == target).map(|editor| editor.model.clone()).collect());
    assert!(models.len() == 2 && std::rc::Rc::ptr_eq(&models[0], &models[1]), "both recovered tabs share one text model");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Recovery reaches every group even when replacing the active group's side-by-side primary removes its
/// secondary group from `other_groups` first, shifting the positions of the groups behind it.
#[gpui::test]
fn a_placeholder_behind_a_side_group_recovers_after_the_primary_is_replaced(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("side-shift-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    std::fs::write(&target, "created").unwrap();
    let placeholder = |workbench: &mut Workbench| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
    };
    // Active group: the placeholder, as a side-by-side primary whose secondary group shows an editor.
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    let first_group = workbench.update(cx, |workbench, _| {
        placeholder(workbench);
        let primary = workbench.editors.active_tab().unwrap().model_id;
        let first = workbench.editors.id;
        let side = workbench.editors.add_side_group(primary);
        workbench.editors.activate_group(side);
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &outside, "outside", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.editors.activate_group(first);
        first
    });
    // A second group after the secondary, holding the same placeholder; then back to the first group.
    workbench.update(cx, |workbench, _| {
        let group = workbench.editors.add_group(false);
        workbench.editors.activate_group(group);
        placeholder(workbench);
        workbench.editors.activate_group(first_group);
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let recovered: Vec<(Option<crate::editor::OpenError>, Vec<String>)> = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().filter(|editor| editor.document().path == target).map(|editor| (editor.document().open_error.clone(), editor.document().lines.clone())).collect());
    assert_eq!(recovered.len(), 2, "both placeholders are still there");
    assert!(recovered.iter().all(|(error, lines)| error.is_none() && lines == &["created".to_string()]), "both placeholders reopened, in their own groups: {recovered:?}");
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.id), first_group, "the active group did not switch");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Switching groups while the recovery read is pending does not lose the recovery: the placeholder is found
/// by identity in its (now other) group, and the user's new active group is unchanged.
#[gpui::test]
fn a_placeholder_recovers_after_switching_groups_during_the_read(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("group-switch-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    let outside = dir.join("outside.txt");
    std::fs::write(&target, "created").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    let first_group = workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.editors.id
    });
    let second_group = workbench.update(cx, |workbench, _| {
        let group = workbench.editors.add_group(false);
        workbench.editors.activate_group(group);
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &outside, "outside", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
        group
    });
    workbench.update(cx, |workbench, _| workbench.editors.activate_group(first_group));
    // The create event starts the background read; the user switches groups before it completes.
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    workbench.update(cx, |workbench, _| workbench.editors.activate_group(second_group));
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &target).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["created".to_string()]), "the placeholder recovered in its group");
    let (active_group, active_path) = workbench.read_with(cx, |workbench, _| (workbench.editors.id, workbench.editors.active_tab().unwrap().document().path.clone()));
    assert_eq!((active_group, active_path), (second_group, outside), "the user's group and tab did not switch");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Moving the placeholder tab to another group while its recovery read is pending does not strand it: the
/// tab is found by identity in its new group, and the user's active group is unchanged.
#[gpui::test]
fn a_placeholder_moved_to_another_group_during_the_read_still_recovers(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("moved-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    std::fs::write(&target, "created").unwrap();
    let first_group = workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.editors.id
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    let second_group = workbench.update(cx, |workbench, _| {
        let group = workbench.editors.add_group(false);
        let editor = workbench.editors.take_editor(0);
        workbench.with_group(group, |workbench| workbench.insert_moved_editor(editor));
        group
    });
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &target).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["created".to_string()]), "the moved placeholder recovered in its new group");
    let (active_group, in_second) = workbench.read_with(cx, |workbench, _| {
        (workbench.editors.id, workbench.editors.group(second_group).is_some_and(|state| state.editors.iter().any(|editor| editor.document().path == target)))
    });
    assert_eq!(active_group, first_group, "the active group did not switch");
    assert!(in_second, "the recovered tab lives in the second group");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A split copy made while the recovery read is pending recovers too, even after the original tab closes:
/// the copy shares the captured model under a new tab id, so the completion matches by model, not by tab.
#[gpui::test]
fn a_split_placeholder_copy_recovers_after_the_original_closes(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("split-placeholder", "{}", cx);
    let target = dir.join("target.txt");
    std::fs::write(&target, "created").unwrap();
    let first_group = workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
        workbench.editors.id
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    // Split a copy into a new group (same model, new tab id), close the original, then let the read land.
    let second_group = workbench.update(cx, |workbench, _| {
        let group = workbench.editors.add_group(false);
        let copy = workbench.editors.copy_active().expect("the placeholder is active");
        workbench.with_group(group, |workbench| workbench.insert_moved_editor(copy));
        workbench.editors.close(0);
        group
    });
    cx.run_until_parked();
    let (open_error, lines) = workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.model("file", &target).unwrap().document();
        (document.open_error.clone(), document.lines.clone())
    });
    assert_eq!((open_error, lines), (None, vec!["created".to_string()]), "the split copy recovered after the original closed");
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.id), first_group, "the active group did not switch");
    let _ = second_group;
    std::fs::remove_dir_all(dir).unwrap();
}

/// On a case-sensitive filesystem `A.txt` and `a.txt` are different files: recovering the `A.txt`
/// placeholder must not replace the healthy `a.txt` tab beside it. (On a case-insensitive filesystem
/// the two names are the same file, so there is nothing distinct to protect.)
#[cfg(target_os = "linux")]
#[gpui::test]
fn recovering_a_placeholder_leaves_a_case_variant_tab_alone(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("case-variant", "{}", cx);
    let upper = dir.join("A.txt");
    let lower = dir.join("a.txt");
    std::fs::write(&upper, "created").unwrap();
    std::fs::write(&lower, "lower").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let document = crate::editor::TextDocument::from_text("file", &lower, "lower", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        drop(settings);
        workbench.editors.open(document, false);
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &upper, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
    });
    let lower_model = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &lower).unwrap().model.clone());
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: upper.clone(), kind: ChangeType::Added }], cx);
    });
    cx.run_until_parked();
    let upper_lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &upper).unwrap().document().lines.clone());
    assert_eq!(upper_lines, ["created"], "the A.txt placeholder recovered");
    let (lower_lines, lower_same) = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.model("file", &lower).unwrap();
        (editor.document().lines.clone(), std::rc::Rc::ptr_eq(&editor.model, &lower_model))
    });
    assert_eq!(lower_lines, ["lower"], "the a.txt tab keeps its own text");
    assert!(lower_same, "the a.txt tab's model was not replaced");
    std::fs::remove_dir_all(dir).unwrap();
}

/// An edit landing while the recovery read is pending is not overwritten by the disk text when it lands.
#[gpui::test]
fn an_edit_during_the_recovery_read_is_not_overwritten(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("edit-during-recovery", "{}", cx);
    let target = dir.join("target.txt");
    std::fs::write(&target, "created").unwrap();
    workbench.update(cx, |workbench, _| {
        let settings = workbench.settings.lock().unwrap();
        let mut document = crate::editor::TextDocument::from_text("file", &target, "", "utf8".into(), Some("plaintext"), &workbench.languages, &settings);
        document.open_error = Some(crate::editor::OpenError::NotFound);
        drop(settings);
        workbench.editors.open(document, false);
    });
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: target.clone(), kind: ChangeType::Added }], cx);
    });
    // A user edit lands on the placeholder before the queued read completes, saved clean again: typing
    // moves the model version without advancing the reload generation, so only the version guard rejects
    // the recovery (removing it lets the disk text overwrite this edit and fails below).
    workbench.update(cx, |workbench, _| {
        let model = workbench.editors.model_mut("file", &target).unwrap();
        let end = crate::editor::Position::new(0, model.document().lines[0].len());
        model.execute_edits(vec![(crate::editor::Position::new(0, 0), end, "edited".to_string(), false)], None, crate::editor::EditReason::ApplyEdits);
        model.mark_saved();
    });
    cx.run_until_parked();
    let lines = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &target).unwrap().document().lines.clone());
    assert_eq!(lines, ["edited"], "the recovery did not replace the intervening edit with disk text");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn new_untitled_files_are_named_by_their_first_line(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("untitled", "{}", cx);
    run(&workbench, "workbench.action.files.newUntitledFile", Vec::new(), cx);
    run(&workbench, "workbench.action.files.newUntitledFile", Vec::new(), cx);
    let names = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().map(|editor| workbench.editor_name(editor)).collect::<Vec<_>>());
    assert_eq!(names(cx), ["Untitled-1", "Untitled-2"]);
    type_text(&workbench, "  hello   world", cx);
    assert_eq!(names(cx), ["Untitled-1", "hello world"]);
    std::fs::write(dir.join("User/settings.json"), r#"{ "workbench.editor.untitled.labelFormat": "name" }"#).unwrap();
    workbench.update(cx, |workbench, cx| workbench.reload_changed_settings_files(cx));
    assert_eq!(names(cx), ["Untitled-1", "Untitled-2"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_untitled_file_with_a_path_saves_as_that_file_in_its_editor(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("save-as", "{}", cx);
    let target = dir.join("new.txt");
    let uri = json!({ "scheme": "untitled", "path": target.to_string_lossy() });
    workbench.update_in(cx, |workbench, window, cx| workbench.api_open_editor(&[uri], window, cx)).unwrap();
    type_text(&workbench, "abc", cx);
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "abc");
    let (schemes, cursor, dirty) = workbench.read_with(cx, |workbench, _| {
        let schemes: Vec<String> = workbench.editors.editors.iter().chain(&workbench.editors.models).map(|editor| editor.document().scheme.clone()).collect();
        let editor = workbench.editors.active().unwrap();
        (schemes, editor.selection().head, editor.is_dirty())
    });
    assert_eq!(schemes, ["file"], "the untitled model is gone, the file's shows in its place");
    assert_eq!(cursor, Position::new(0, 3), "the cursor stays where it was");
    assert!(!dirty);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn revert_reads_the_file_again_without_writing_it(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("revert", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one\ntwo").unwrap();
    open(&workbench, &file, cx);
    type_text(&workbench, "x", cx);
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    run(&workbench, "workbench.action.files.revert", Vec::new(), cx);
    assert_eq!(active_text(&workbench, cx), ("one\ntwo".to_string(), false));
    assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), modified, "a revert does not write the file");
    run(&workbench, "undo", Vec::new(), cx);
    assert_eq!(active_text(&workbench, cx), ("xone\ntwo".to_string(), true), "updateModel is one undoable edit");
    std::fs::remove_dir_all(dir).unwrap();
}

fn write_initial_version(path: &Path) {
    std::fs::write(path, "one").unwrap();
    // Make the external write strictly newer even on a file system with coarse timestamps.
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000)).unwrap();
}

fn assert_save_conflict(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) {
    let actions = workbench.read_with(cx, |workbench, _| {
        workbench.notifications.model.items.iter().flat_map(|item| &item.primary).map(|action| action.label.clone()).collect::<Vec<_>>()
    });
    assert_eq!(actions, ["Compare", "Overwrite"]);
}

#[gpui::test]
fn saving_a_file_first_opened_in_a_diff_detects_an_external_change(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("diff-save-conflict", "{}", cx);
    let original = dir.join("original.txt");
    let file = dir.join("working.txt");
    std::fs::write(&original, "base").unwrap();
    write_initial_version(&file);
    let uri = crate::editor::uri_value("file", &file);
    run(&workbench, "_workbench.diff", vec![crate::editor::uri_value("file", &original), uri.clone()], cx);
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.active_diff().is_some()));
    type_text(&workbench, "local-", cx);
    assert_eq!(active_text(&workbench, cx), ("local-one".into(), true));

    std::fs::write(&file, "changed elsewhere").unwrap();
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed elsewhere");
    assert_save_conflict(&workbench, cx);
    assert_eq!(active_text(&workbench, cx), ("local-one".into(), true));
    run(&workbench, "workbench.files.action.saveIgnoreModifiedSince", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local-one");
    assert_eq!(std::fs::read_to_string(&original).unwrap(), "base");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The host sends the bytes of a `vscode-userdata` file along; its stat must still be kept (`try_open_document`: not on Windows).
#[cfg(not(windows))]
#[gpui::test]
fn saving_a_user_data_file_opened_by_the_host_detects_an_external_change(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("user-data-save-conflict", "{}", cx);
    let file = dir.join("User/snippets.json");
    write_initial_version(&file);
    let uri = crate::editor::uri_value("vscode-userdata", &file);
    workbench.update(cx, |workbench, cx| {
        workbench.try_open_document(&uri, &json!({}), &json!(b"one"), false, cx).unwrap();
        let edits = json!([{ "resource": uri, "textEdit": { "text": "local-one" } }]);
        workbench.apply_workspace_text_edits(&edits, &json!([]), files::operations::new_undo_group(), None, cx).unwrap();
    });
    std::fs::write(&file, "changed elsewhere").unwrap();
    run(&workbench, "workbench.files.action.saveModel", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed elsewhere");
    assert_save_conflict(&workbench, cx);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(windows))]
#[gpui::test]
fn saving_after_a_provider_save_compares_with_the_version_it_wrote(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("user-data-provider-save", "{}", cx);
    let file = dir.join("User/snippets.json");
    write_initial_version(&file);
    let uri = crate::editor::uri_value("vscode-userdata", &file);
    let edit = |text: &str, workbench: &mut Workbench, cx: &mut gpui::Context<Workbench>| {
        let edits = json!([{ "resource": uri, "textEdit": { "text": text } }]);
        workbench.apply_workspace_text_edits(&edits, &json!([]), files::operations::new_undo_group(), None, cx).unwrap();
    };
    workbench.update(cx, |workbench, cx| {
        workbench.try_open_document(&uri, &json!({}), &json!(b"one"), false, cx).unwrap();
        edit("saved by the provider", workbench, cx);
        std::fs::write(&file, "saved by the provider").unwrap();
        workbench.provider_saved(&uri, cx).unwrap();
        edit("local", workbench, cx);
    });
    run(&workbench, "workbench.files.action.saveModel", vec![uri.clone()], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The provider ignores a `vscode-userdata` query, which the model's path keeps.
#[gpui::test]
fn a_user_data_file_with_a_query_opens_with_the_providers_bytes(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("user-data-query", "{}", cx);
    let mut uri = crate::editor::uri_value("vscode-userdata", &dir.join("User/snippets.json"));
    uri["query"] = json!("v=1");
    let lines = workbench.update(cx, |workbench, cx| {
        workbench.try_open_document(&uri, &json!({}), &json!(b"one"), false, cx).unwrap();
        let (scheme, path) = crate::workbench::host_requests::uri_parts(&uri).unwrap();
        workbench.editors.model(scheme, &path).unwrap().document().lines.join("\n")
    });
    assert_eq!(lines, "one");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_after_reopening_with_an_encoding_compares_with_the_file_read_then(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("encoding-save-stat", "{}", cx);
    let file = dir.join("a.txt");
    write_initial_version(&file);
    let uri = crate::editor::uri_value("file", &file);
    workbench.update(cx, |workbench, cx| workbench.try_open_document(&uri, &json!({}), &json!(null), false, cx).unwrap());
    std::fs::write(&file, "changed elsewhere").unwrap();
    workbench.update(cx, |workbench, cx| {
        workbench.try_open_document(&uri, &json!({ "encoding": "iso88591" }), &json!(null), false, cx).unwrap();
        let edits = json!([{ "resource": uri, "textEdit": { "text": "local" } }]);
        workbench.apply_workspace_text_edits(&edits, &json!([]), files::operations::new_undo_group(), None, cx).unwrap();
    });
    run(&workbench, "workbench.files.action.saveModel", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_a_workspace_edit_to_a_closed_file_detects_an_external_change(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("workspace-edit-save-conflict", "{}", cx);
    let file = dir.join("closed.txt");
    write_initial_version(&file);
    let uri = crate::editor::uri_value("file", &file);
    let edits = json!([{ "resource": uri, "textEdit": { "text": "local-one" } }]);
    workbench.update(cx, |workbench, cx| {
        workbench.apply_workspace_text_edits(&edits, &json!([]), files::operations::new_undo_group(), None, cx).unwrap();
    });
    std::fs::write(&file, "changed elsewhere").unwrap();
    run(&workbench, "workbench.files.action.saveModel", vec![uri.clone()], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed elsewhere");
    assert_save_conflict(&workbench, cx);
    run(&workbench, "workbench.files.action.saveIgnoreModifiedSince", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local-one");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_file_changed_on_disk_fails_the_save_until_overwrite(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("conflict", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    type_text(&workbench, "x", cx);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "changed elsewhere").unwrap();
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed elsewhere");
    let message = workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.first().map(|item| (item.message.text(), item.primary.iter().map(|action| action.label.clone()).collect::<Vec<_>>())));
    let expected = "Failed to save 'a.txt': The content of the file is newer. Please compare your version with the file contents or overwrite the content of the file with your changes.";
    assert_eq!(message, Some((expected.to_string(), vec!["Compare".to_string(), "Overwrite".to_string()])));
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    run(&workbench, "workbench.files.action.saveIgnoreModifiedSince", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "xone");
    assert!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.is_empty()), "the message closes once the model saves");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Compare opens the file on disk against the model with the help message; Save again from there shows the help,
/// the title's accept action overwrites the file, reopens the file's editor and closes the conflict editor.
#[gpui::test]
fn compare_opens_the_save_conflict_editor(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("conflict-compare", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    type_text(&workbench, "x", cx);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "changed elsewhere").unwrap();
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    run(&workbench, "workbench.files.action.resolveConflict", vec![uri.clone()], cx);
    let messages = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().map(|item| item.message.text()).collect::<Vec<_>>());
    let help = super::super::save_conflict::CONFLICT_EDITOR_HELP.to_string();
    assert_eq!(messages(cx), [help.clone()], "the help replaces the save error of the same model");
    workbench.update_in(cx, |workbench, window, cx| {
        let diff = workbench.editors.active_diff().expect("the conflict editor");
        assert_eq!(diff.label.as_deref(), Some("a.txt (in file) \u{2194} a.txt (in RSCode) - Resolve save conflict"));
        assert_eq!((diff.original.scheme.as_str(), diff.modified.scheme.as_str()), ("conflictResolution", "file"));
        let original = workbench.editors.model("conflictResolution", &file).unwrap();
        assert_eq!(original.document().lines.join("\n"), "changed elsewhere");
        assert_eq!(workbench.key_context(window).get("saveConflictResolutionContext"), Some(&json!(true)));
        let _ = cx;
    });
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed elsewhere");
    assert!(messages(cx).iter().all(|message| *message == help), "a save from the conflict editor shows the help again");
    run(&workbench, "workbench.files.action.acceptLocalChanges", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "xone");
    assert!(messages(cx).is_empty());
    workbench.read_with(cx, |workbench, _| {
        assert!(workbench.editors.active_diff().is_none(), "the conflict editor closed");
        assert_eq!(workbench.editors.active().unwrap().document().scheme, "file");
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn reverting_a_user_data_conflict_reopens_the_user_data_editor(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("conflict-user-data", "{}", cx);
    let file = dir.join("User/settings.json");
    workbench.update_in(cx, |workbench, window, cx| workbench.open_disk_resource("vscode-userdata", file.clone(), true, window, cx));
    type_text(&workbench, "x", cx);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "{ \"a\": 1 }").unwrap();
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    run(&workbench, "workbench.files.action.resolveConflict", vec![uri.clone()], cx);
    run(&workbench, "workbench.files.action.revertLocalChanges", vec![uri], cx);
    workbench.read_with(cx, |workbench, _| {
        assert!(workbench.editors.active_diff().is_none(), "the conflict editor closed");
        let document = workbench.editors.active().unwrap().document();
        assert_eq!((document.scheme.as_str(), document.lines.join("\n")), ("vscode-userdata", "{ \"a\": 1 }".to_string()));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn save_without_formatting_skips_the_save_participants(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("without-formatting", r#"{ "files.trimTrailingWhitespace": true }"#, cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    run(&workbench, "cursorEnd", Vec::new(), cx);
    type_text(&workbench, "  ", cx);
    run(&workbench, "workbench.action.files.saveWithoutFormatting", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one  ");
    type_text(&workbench, " ", cx);
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Two overlapping background reloads cannot land out of order: a save landing while the first reload is still
/// reading invalidates it, so the older text never replaces the newer one marked clean.
#[gpui::test]
fn a_stale_background_reload_does_not_replace_a_newer_model(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("stale-reload", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    std::thread::sleep(Duration::from_millis(20));
    // A different size than "one", so the stat differs even within one mtime tick.
    std::fs::write(&file, "two!").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: file.clone(), kind: ChangeType::Updated }], cx));
    // A save lands before the queued reload reads (update_model stands in for finish_save's generation bump):
    // its text is newer, the disk is back at the reload's version.
    workbench.update(cx, |workbench, cx| {
        workbench.update_model("file", &file, "three", true, cx);
    });
    std::fs::write(&file, "two!").unwrap();
    cx.run_until_parked();
    assert_eq!(active_text(&workbench, cx), ("three".to_string(), false), "the stale reload is rejected");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn clean_models_follow_their_file_and_deleted_files_orphan_them(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("on-disk", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "two\nlines").unwrap();
    let changed = |kind| vec![Change { path: file.clone(), kind }];
    workbench.update(cx, |workbench, cx| workbench.files_changed(changed(ChangeType::Updated), cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workbench, cx), ("two\nlines".to_string(), false));

    // textFileEditorModelManager.ts: never reload dirty models.
    run(&workbench, "cursorTop", Vec::new(), cx);
    type_text(&workbench, "x", cx);
    std::fs::write(&file, "three").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(changed(ChangeType::Updated), cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workbench, cx), ("xtwo\nlines".to_string(), true));

    std::fs::remove_file(&file).unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(changed(ChangeType::Deleted), cx));
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| workbench.text_files.orphaned.contains(&file)));
    std::fs::write(&file, "back").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(changed(ChangeType::Added), cx));
    assert!(workbench.read_with(cx, |workbench, _| !workbench.text_files.orphaned.contains(&file)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn files_associations_change_the_language_of_models_without_a_picked_one(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("associations", "{}", cx);
    let (a, b) = (dir.join("a.foo"), dir.join("b.foo"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    open(&workbench, &a, cx);
    open(&workbench, &b, cx);
    workbench.update(cx, |workbench, cx| workbench.set_active_language("plaintext", cx));
    std::fs::write(dir.join("User/settings.json"), r#"{ "files.associations": { "*.foo": "markdown" } }"#).unwrap();
    workbench.update(cx, |workbench, cx| workbench.reload_changed_settings_files(cx));
    let languages = workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().map(|editor| editor.document().language_id.clone()).collect::<Vec<_>>());
    assert_eq!(languages, ["markdown", "plaintext"], "b's language was picked");
    std::fs::remove_dir_all(dir).unwrap();
}

/// textFileEditorModel.ts `onDidChangeFilesAssociation` fires for every model of the manager, whichever group shows it.
#[gpui::test]
fn files_associations_change_the_language_of_a_model_in_another_group(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("associations-other-group", "{}", cx);
    let a = dir.join("a.foo");
    std::fs::write(&a, "a").unwrap();
    open(&workbench, &a, cx);
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&workbench, cx);
    std::fs::write(dir.join("User/settings.json"), r#"{ "files.associations": { "*.foo": "markdown" } }"#).unwrap();
    workbench.update(cx, |workbench, cx| workbench.reload_changed_settings_files(cx));
    let language = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &a).unwrap().document().language_id.clone());
    assert_eq!(language, "markdown");
    std::fs::remove_dir_all(dir).unwrap();
}

/// textFileEditorModelManager.ts keeps a model while an editor of any group holds it: its picked language and orphan
/// mark stay when its only editor is in another group.
#[gpui::test]
fn a_model_in_another_group_keeps_its_picked_language_and_orphan_mark(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("model-state-other-group", "{}", cx);
    let a = dir.join("a.txt");
    std::fs::write(&a, "a").unwrap();
    open(&workbench, &a, cx);
    workbench.update(cx, |workbench, _| {
        workbench.text_files.preferred_languages.insert(("file".into(), a.clone()));
        workbench.text_files.orphaned.insert(a.clone());
    });
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&workbench, cx);
    let kept = workbench.read_with(cx, |workbench, _| (workbench.text_files.preferred_languages.contains(&("file".into(), a.clone())), workbench.text_files.orphaned.contains(&a)));
    assert_eq!(kept, (true, true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_write_locked_file_saves_after_overwrite(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("locked", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions).unwrap();
    open(&workbench, &file, cx);
    type_text(&workbench, "x", cx);
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    let message = workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.first().map(|item| (item.message.text(), item.primary.iter().map(|action| action.label.clone()).collect::<Vec<_>>())));
    let expected = "Failed to save 'a.txt': File is read-only. Select 'Overwrite' to attempt to make it writeable.";
    assert_eq!(message, Some((expected.to_string(), vec!["Overwrite".to_string(), "Save As...".to_string(), "Revert".to_string()])));
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    run(&workbench, "workbench.files.action.unlock", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "xone");
    assert!(!files::disk::write_locked(&std::fs::metadata(&file).unwrap()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A `vscode-userdata` model reads, saves and follows its file on disk through FileUserDataProvider, as `file` ones do.
#[gpui::test]
fn user_data_models_save_and_follow_their_file(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("user-data", "{}", cx);
    let file = dir.join("User/settings.json");
    workbench.update_in(cx, |workbench, window, cx| workbench.open_disk_resource(files::user_data::SCHEME, file.clone(), true, window, cx));
    let scheme = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().scheme.clone());
    assert_eq!(scheme, files::user_data::SCHEME);
    assert_eq!(active_text(&workbench, cx), ("{}".to_string(), false));
    type_text(&workbench, "x", cx);
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x{}");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "{ \"a\": 1 }").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: file.clone(), kind: ChangeType::Updated }], cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workbench, cx), ("{ \"a\": 1 }".to_string(), false));
    std::fs::remove_dir_all(dir).unwrap();
}

/// explorerService.ts `onDidChangeFiles`: the watcher reports a workspace folder deleted from outside as the folder
/// alone (`coalesce` drops the deletes below it), and the explorer, which read the folder's children as it drew,
/// draws again without them.
#[gpui::test]
fn a_workspace_folder_deleted_from_outside_draws_the_explorer_again(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = crate::workbench::goto_symbol::tests::open(cx, "deleted-root", "text\n");
    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observer = {
        let notified = notified.clone();
        cx.update(|_, cx| cx.observe(&workbench, move |_, _| notified.set(notified.get() + 1)))
    };
    std::fs::remove_dir_all(&dir).unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Deleted }], cx));
    assert!(notified.get() > 0, "the explorer still shows the folder's children");
}

/// A gate for a release build: a branch switch that changes 30,000 files, the most upstream's watcher buffers
/// (parcelWatcher.ts `maxBufferedWork`), with 50 tabs open stays inside one 60 Hz frame.
#[gpui::test]
#[ignore]
fn a_branch_switch_with_many_tabs_takes_less_than_a_frame(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("branch-switch", "{}", cx);
    for tab in 0..50 {
        let file = dir.join(format!("tab-{tab}.txt"));
        std::fs::write(&file, "one").unwrap();
        open(&workbench, &file, cx);
    }
    let edited = dir.join("tab-7.txt");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&edited, "two").unwrap();
    let mut changes: Vec<Change> = (0..30_000).map(|file| Change { path: dir.join(format!("src/folder-{}/file-{file}.ts", file % 300)), kind: ChangeType::Updated }).collect();
    changes.push(Change { path: edited.clone(), kind: ChangeType::Updated });
    let mut times: Vec<f64> = (0..20)
        .map(|_| {
            let changes = changes.clone();
            let start = std::time::Instant::now();
            workbench.update(cx, |workbench, cx| workbench.files_changed(changes, cx));
            start.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    eprintln!("branch switch: median {:.2} ms, max {:.2} ms", times[10], times[19]);
    let text = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &edited).unwrap().document().lines.join("\n"));
    assert_eq!(text, "two", "the open file still follows the disk");
    assert!(times[10] < 16., "median {:.2} ms, the gate is 16 ms", times[10]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A Save As over a file whose only editor is in another group shows it in the source's place too, one model in both.
#[gpui::test]
fn save_as_over_a_file_open_in_another_group(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("save-as-other-group", "{}", cx);
    let (source, target) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&source, "one").unwrap();
    std::fs::write(&target, "two").unwrap();
    open(&workbench, &target, cx);
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&workbench, cx);
    open(&workbench, &source, cx);
    assert!(workbench.update(cx, |workbench, cx| workbench.do_save_as("file", &source, target.clone(), Default::default(), cx)));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "one");
    type_text(&workbench, "new ", cx);
    let tabs = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().filter(|tab| tab.document().scheme == "file").map(|tab| (tab.document().path.clone(), tab.document().lines.concat(), tab.preview)).collect::<Vec<_>>());
    assert_eq!(tabs, vec![(target.clone(), "new one".to_owned(), false); 2]);
    std::fs::remove_dir_all(dir).unwrap();
}
