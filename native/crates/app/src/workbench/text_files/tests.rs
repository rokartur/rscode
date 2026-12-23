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
    assert_eq!(active_text(&workbench, cx), ("two\nlines".to_string(), false));

    // textFileEditorModelManager.ts: never reload dirty models.
    run(&workbench, "cursorTop", Vec::new(), cx);
    type_text(&workbench, "x", cx);
    std::fs::write(&file, "three").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(changed(ChangeType::Updated), cx));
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

#[gpui::test]
fn rescan_refreshes_open_descendants_and_notifies_explorer(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = crate::workbench::goto_symbol::tests::open(cx, "rescan-root", "initial\n");
    let nested = dir.join("sub/nested.txt");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    std::fs::write(&nested, "before").unwrap();
    open(&workbench, &nested, cx);
    assert_eq!(active_text(&workbench, cx), ("before".to_string(), false));

    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observer = {
        let notified = notified.clone();
        cx.update(|_, cx| cx.observe(&workbench, move |_, _| notified.set(notified.get() + 1)))
    };

    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&nested, "after rescan").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workbench, cx), ("after rescan".to_string(), false));

    // Isolate the Explorer notification and cache refresh from any open-model reload.
    let created = dir.join("sub/created_before_rescan.txt");
    workbench.update(cx, |workbench, _| {
        let tree = workbench.folder.as_mut().expect("workspace explorer");
        tree.expand(&dir.join("sub"));
        let before_rows = tree.rows();
        assert!(!before_rows.iter().any(|row| row.path == created));
        // Seed a cached listing entry: `invalidate_rows()` keeps it, only `tree.refresh()` drops it.
        tree.set_provider_children(dir.clone(), Ok(Vec::new()));
        assert!(tree.has_cached_listings());
    });
    std::fs::write(&created, "new file").unwrap();
    notified.set(0);
    workbench.update(cx, |workbench, cx| {
        workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx);
        let tree = workbench.folder.as_ref().expect("workspace explorer");
        assert!(!tree.has_cached_listings(), "rescan must call tree.refresh() to drop cached folder listings");
    });
    assert!(notified.get() > 0, "rescan must notify Explorer even when no open model changes");
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        let tree = workbench.folder.as_ref().expect("workspace explorer");
        assert!(tree.rows().iter().any(|row| row.path == created), "Explorer listing must reflect files added before rescan");
    });

    std::fs::remove_file(&nested).unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| workbench.text_files.orphaned.contains(&nested)));
    remove_workspace_from_disk(&workbench, &dir, cx);
}

#[gpui::test]
fn rescan_reopens_missing_placeholders_in_inactive_group_without_changing_focus(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("rescan-inactive-group", "{}", cx);
    let missing_file = dir.join("restored.txt");
    open(&workbench, &missing_file, cx);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.active().unwrap().document().open_error, Some(crate::editor::OpenError::NotFound));
    });
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&workbench, cx);
    let (active_group, active_tab) = workbench.read_with(cx, |workbench, _| (workbench.editors.id, workbench.editors.active_tab_id()));

    std::fs::write(&missing_file, "back on disk").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    cx.run_until_parked();

    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.id, active_group, "active group must stay unchanged");
        assert_eq!(workbench.editors.active_tab_id(), active_tab, "active tab must stay unchanged");
        assert_eq!(workbench.editors.active().unwrap().document().scheme, "untitled");
        let model = workbench.editors.model("file", &missing_file).expect("model still open in inactive group");
        assert_eq!(model.document().open_error, None);
        assert_eq!(model.document().lines.join("\n"), "back on disk");
    });

    // Also verify missing `.code-search` search editor placeholder in an inactive group reopens without changing focus.
    let (search_dir, search_wb, search_cx) = workbench_in("rescan-inactive-search-editor", "{}", cx);
    let missing_search = search_dir.join("query.code-search");
    search_wb.update_in(search_cx, |workbench, window, cx| workbench.open_search_editor_file(missing_search.clone(), true, window, cx));
    let search_model_path = search_wb.read_with(search_cx, |workbench, _| {
        let doc = workbench.editors.active().unwrap().document();
        assert_eq!(doc.open_error, Some(crate::editor::OpenError::NotFound));
        doc.path.clone()
    });
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&search_wb, search_cx);
    let (search_group, search_tab) = search_wb.read_with(search_cx, |workbench, _| (workbench.editors.id, workbench.editors.active_tab_id()));

    std::fs::write(&missing_search, "# Query: needle\n\nresults line").unwrap();
    search_wb.update(search_cx, |workbench, cx| workbench.files_changed(vec![Change { path: search_dir.clone(), kind: ChangeType::Rescan }], cx));
    search_cx.run_until_parked();

    search_wb.read_with(search_cx, |workbench, _| {
        assert_eq!(workbench.editors.id, search_group);
        assert_eq!(workbench.editors.active_tab_id(), search_tab);
        assert_eq!(workbench.editors.active().unwrap().document().scheme, "untitled");
        let model = workbench.editors.model(crate::workbench::search_editor_view::SEARCH_EDITOR_SCHEME, &search_model_path).expect("search editor still open");
        assert_eq!(model.document().open_error, None);
        assert_eq!(model.document().lines.join("\n"), "results line");
        assert_eq!(workbench.search_editors[&search_model_path].config.query, "needle");
    });

    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(search_dir).unwrap();
}

#[gpui::test]
fn rescan_does_not_overwrite_intervening_dirty_edit(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("rescan-intervening-edit", "{}", cx);
    let file = dir.join("note.txt");
    std::fs::write(&file, "original").unwrap();
    open(&workbench, &file, cx);

    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "disk change").unwrap();
    // Enqueue background rescan, then edit the model on the UI thread before the background task completes.
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    type_text(&workbench, "local ", cx);
    cx.run_until_parked();

    assert_eq!(active_text(&workbench, cx), ("local original".to_string(), true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn inaccessible_file_is_not_treated_as_deleted_on_rescan_or_delete(cx: &mut TestAppContext) {
    use super::{PathPresence, classify_try_exists, is_confirmed_not_found, path_presence};

    assert_eq!(classify_try_exists(Ok(true)), PathPresence::Present);
    assert_eq!(classify_try_exists(Ok(false)), PathPresence::NotFound);
    assert_eq!(classify_try_exists(Err(std::io::Error::from(std::io::ErrorKind::NotFound))), PathPresence::NotFound);
    assert_eq!(classify_try_exists(Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))), PathPresence::Inaccessible);
    assert_eq!(classify_try_exists(Err(std::io::Error::other("io error"))), PathPresence::Inaccessible);

    let (dir, workbench, cx) = workbench_in("inaccessible-vs-deleted", r#"{ "workbench.editor.closeOnFileDelete": true }"#, cx);
    let subdir = dir.join("locked");
    std::fs::create_dir_all(&subdir).unwrap();
    let file = subdir.join("a.txt");
    std::fs::write(&file, "keep me").unwrap();
    open(&workbench, &file, cx);
    assert_eq!(path_presence(&file), PathPresence::Present);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&subdir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let inaccessible = file.try_exists().is_err();
        if inaccessible {
            assert_eq!(path_presence(&file), PathPresence::Inaccessible);
            assert!(!is_confirmed_not_found(&file));
            workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: file.clone(), kind: ChangeType::Deleted }], cx));
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            workbench.read_with(cx, |workbench, _| {
                assert!(workbench.editors.model("file", &file).is_some(), "inaccessible file must not close");
                assert!(!workbench.text_files.orphaned.contains(&file), "inaccessible file must not become orphaned");
            });
        }
        std::fs::set_permissions(&subdir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(windows)]
    {
        // A blocked UNC host fails access checks without returning NotFound and must be treated as inaccessible.
        let blocked_unc = PathBuf::from(r"\\untrusted-host-rscode-test\share\a.txt");
        assert_eq!(path_presence(&blocked_unc), PathPresence::Inaccessible);
        assert!(!is_confirmed_not_found(&blocked_unc));
    }

    // Confirmed deletion still closes the clean editor when closeOnFileDelete is enabled.
    std::fs::remove_file(&file).unwrap();
    assert!(is_confirmed_not_found(&file));
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        assert!(workbench.editors.model("file", &file).is_none(), "confirmed deleted file must close when closeOnFileDelete is true");
    });

    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn restoring_missing_file_on_linux_does_not_merge_case_distinct_tab_in_other_group(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("linux-case-distinct-reopen", "{}", cx);
    let lower = dir.join("a");
    let upper = dir.join("A");
    std::fs::write(&lower, "lower original").unwrap();
    open(&workbench, &lower, cx);
    type_text(&workbench, "dirty ", cx);
    assert_eq!(active_text(&workbench, cx), ("dirty lower original".to_string(), true));

    // Move dirty `a` to another group and open missing `A` in the active group.
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&workbench, cx);
    let other_group_id = workbench.read_with(cx, |workbench, _| {
        workbench.editors.other_groups.iter().find(|g| g.editors.iter().any(|e| e.document().is("file", &lower))).unwrap().id
    });
    open(&workbench, &upper, cx);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.active().unwrap().document().open_error, Some(crate::editor::OpenError::NotFound));
    });

    // Restore `A` on disk and reopen via rescan.
    std::fs::write(&upper, "upper restored").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: dir.clone(), kind: ChangeType::Rescan }], cx));
    cx.run_until_parked();

    workbench.read_with(cx, |workbench, _| {
        let active = workbench.editors.active().unwrap();
        assert_eq!(active.document().path, upper);
        assert_eq!(active.document().open_error, None);
        assert_eq!(active.document().lines.join("\n"), "upper restored");
        assert!(!active.is_dirty());

        let other = workbench.editors.group(other_group_id).expect("other group kept");
        let lower_tab = other.editors.iter().find(|e| e.document().path == lower).expect("lowercase tab kept its path");
        assert_eq!(lower_tab.document().lines.join("\n"), "dirty lower original");
        assert!(lower_tab.is_dirty(), "lowercase tab must retain dirty state");
        assert!(!std::rc::Rc::ptr_eq(&active.model, &lower_tab.model));
    });

    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn delayed_rescan_present_does_not_clear_newer_confirmed_deletion(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("rescan-stale-present", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);

    // Start rescan while file is still present on disk.
    let (guards, jobs) = workbench.read_with(cx, |workbench, _| {
        workbench.prepare_rescan(&[Change { path: dir.clone(), kind: ChangeType::Rescan }])
    });
    let outcomes: Vec<_> = jobs.into_iter().map(super::run_rescan_job).collect();

    // Before the rescan applies, the file is deleted and confirmed orphaned.
    std::fs::remove_file(&file).unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: file.clone(), kind: ChangeType::Deleted }], cx));
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| workbench.text_files.orphaned.contains(&file)));

    // Applying the stale Present outcome must not clear the confirmed orphan state.
    workbench.update(cx, |workbench, cx| {
        let _ = workbench.apply_rescan_outcomes(guards, outcomes, cx);
    });
    assert!(workbench.read_with(cx, |workbench, _| workbench.text_files.orphaned.contains(&file)));

    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn delayed_rescan_reload_is_rejected_after_newer_save(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("rescan-stale-reload-after-save", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);

    // External change on disk before rescan runs.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "stale disk content").unwrap();
    let (guards, jobs) = workbench.read_with(cx, |workbench, _| {
        workbench.prepare_rescan(&[Change { path: dir.clone(), kind: ChangeType::Rescan }])
    });
    let outcomes: Vec<_> = jobs.into_iter().map(super::run_rescan_job).collect();

    // Save the clean model (updating disk stat without changing alternative_version_id) before the rescan applies.
    let version_before = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().alternative_version_id());
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    std::thread::sleep(Duration::from_millis(20));
    run(&workbench, "workbench.files.action.saveIgnoreModifiedSince", vec![uri], cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one");
    let version_after = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().alternative_version_id());
    assert_eq!(version_before, version_after, "force save keeps alternative_version_id unchanged");

    // Applying the older rescan read must not overwrite the saved model.
    workbench.update(cx, |workbench, cx| {
        let _ = workbench.apply_rescan_outcomes(guards, outcomes, cx);
    });
    assert_eq!(active_text(&workbench, cx), ("one".to_string(), false));

    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn delayed_rescan_conflict_bytes_do_not_clobber_newer_updated_refresh(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("rescan-stale-conflict", "{}", cx);
    let file = dir.join("a.txt");
    std::fs::write(&file, "one").unwrap();
    open(&workbench, &file, cx);
    type_text(&workbench, "x", cx);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "disk initial").unwrap();
    run(&workbench, "workbench.action.files.save", Vec::new(), cx);
    let uri = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().uri());
    run(&workbench, "workbench.files.action.resolveConflict", vec![uri], cx);

    // Rescan captures older disk text A while the conflict model is open.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "disk text A").unwrap();
    let (guards, jobs) = workbench.read_with(cx, |workbench, _| {
        workbench.prepare_rescan(&[Change { path: dir.clone(), kind: ChangeType::Rescan }])
    });
    let outcomes: Vec<_> = jobs.into_iter().map(super::run_rescan_job).collect();

    // Before the rescan applies, disk changes to text B and an ordinary Updated event refreshes the conflict model.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "disk text B").unwrap();
    workbench.update(cx, |workbench, cx| workbench.files_changed(vec![Change { path: file.clone(), kind: ChangeType::Updated }], cx));
    workbench.read_with(cx, |workbench, _| {
        let conflict = workbench.editors.model(super::super::save_conflict::CONFLICT_RESOLUTION_SCHEME, &file).unwrap();
        assert_eq!(conflict.document().lines.join("\n"), "disk text B");
    });

    // Applying the delayed rescan must not clobber text B with stale text A.
    workbench.update(cx, |workbench, cx| {
        let _ = workbench.apply_rescan_outcomes(guards, outcomes, cx);
    });
    workbench.read_with(cx, |workbench, _| {
        let conflict = workbench.editors.model(super::super::save_conflict::CONFLICT_RESOLUTION_SCHEME, &file).unwrap();
        assert_eq!(conflict.document().lines.join("\n"), "disk text B");
    });

    std::fs::remove_dir_all(dir).unwrap();
}
