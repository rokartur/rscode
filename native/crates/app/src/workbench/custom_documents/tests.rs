use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use config::registry::Registry;
use config::service::{Settings, UserFiles};
use exthost::scan::scan_extension;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;

use super::*;
use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::theme::load_theme;

const VIEW_TYPE: &str = "test.edit";

fn scratch() -> PathBuf {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("rscode-custom-documents-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    std::fs::create_dir_all(dir.join("user/User")).unwrap();
    std::fs::write(dir.join("folder/a.bin"), "a").unwrap();
    dir
}

/// A window on `<dir>/folder` with its backups in `<dir>/user` and the `test.edit` provider registered.
fn open<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (gpui::Entity<Workbench>, Receiver<HostMessage>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let workspace = config::workspace::Workspace::folder(dir.join("folder"));
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("user/User"), Some(workspace.clone()))));
    let (sender, receiver) = std::sync::mpsc::channel();
    let user_data = dir.join("user");
    let (workbench, cx) = cx.add_window_view(|window, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), Some(workspace), Languages::new(&[]), settings, HostSync::new(sender), cx);
        workbench.start_backups(&user_data, None, window, cx);
        workbench
    });
    cx.run_until_parked();
    (workbench, receiver, cx)
}

fn register_provider(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) {
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!(VIEW_TYPE), json!({}), json!({}), json!(false), json!(false)];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_custom_editors_request("$registerCustomEditorProvider", &args, window, cx)));
    cx.run_until_parked();
}

fn resource(dir: &Path) -> Value {
    Uri::file(&dir.join("folder/a.bin").to_string_lossy()).to_json()
}

/// The next message to `method`, the ones before it dropped (their calls cancelled).
fn next(receiver: &Receiver<HostMessage>, method: &str) -> HostMessage {
    loop {
        let message = receiver.try_recv().unwrap_or_else(|_| panic!("no {method}"));
        if message.method == method {
            return message;
        }
    }
}

fn answer(message: HostMessage, value: Value, cx: &mut VisualTestContext) {
    let _ = message.reply.expect("a call").send(Ok(value));
    cx.run_until_parked();
}

fn run(workbench: &gpui::Entity<Workbench>, command: &str, cx: &mut VisualTestContext) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(command, Vec::new(), window, cx)));
    cx.run_until_parked();
}

fn host_event(workbench: &gpui::Entity<Workbench>, method: &str, args: Vec<Value>, cx: &mut VisualTestContext) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_custom_editors_request(method, &args, window, cx)));
    cx.run_until_parked();
}

fn active_dirty(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> bool {
    workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().is_dirty())
}

/// Opens a.bin in the editable `test.edit` editor: the host creates the document and resolves the webview.
fn open_document(workbench: &gpui::Entity<Workbench>, receiver: &Receiver<HostMessage>, dir: &Path, cx: &mut VisualTestContext) {
    let resource = resource(dir);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&resource, Some(VIEW_TYPE), json!({ "pinned": true }), window, cx)));
    cx.run_until_parked();
    let create = next(receiver, "$createCustomDocument");
    assert!(create.cancellable, "openCustomDocument receives a CancellationToken");
    answer(create, json!({ "editable": true }), cx);
    let resolve = next(receiver, "$resolveCustomEditor");
    assert!(resolve.cancellable, "resolveCustomEditor receives a CancellationToken");
    answer(resolve, Value::Null, cx);
}

#[gpui::test]
fn the_editor_limit_keeps_a_dirty_custom_document_with_short_auto_save(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.editor.limit.enabled": true, "workbench.editor.limit.value": 1, "files.autoSave": "afterDelay" }"#).unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    open_document(&workbench, &receiver, &dir, cx);
    host_event(&workbench, "$onDidEdit", vec![resource(&dir), json!(VIEW_TYPE), json!(1), json!("Edit")], cx);
    assert!(active_dirty(&workbench, cx));
    let path = dir.join("folder/b.txt");
    std::fs::write(&path, "text").unwrap();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(path, true, window, cx);
        assert_eq!(workbench.editors.editors.len(), 2);
        assert!(workbench.editors.editors[0].is_dirty());
        assert_eq!(workbench.editors.active().unwrap().document().name(), "b.txt");
    });
    assert!(!receiver.try_iter().any(|message| message.method == "$disposeCustomDocument"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn edits_undo_redo_save_and_revert_through_the_host(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    open_document(&workbench, &receiver, &dir, cx);
    let resource = resource(&dir);
    assert!(!active_dirty(&workbench, cx));

    // As the host revives and sends it: `$mid` and `external` besides the parts the workbench sent.
    let mut host_resource = resource.clone();
    host_resource["$mid"] = json!(1);
    host_resource["external"] = json!(format!("file://{}", dir.join("folder/a.bin").display()));
    host_event(&workbench, "$onDidEdit", vec![host_resource, json!(VIEW_TYPE), json!(1), json!("Edit")], cx);
    assert!(active_dirty(&workbench, cx));

    run(&workbench, "undo", cx);
    let undo = next(&receiver, "$undo");
    assert_eq!(undo.args[2..], [json!(1), json!(false)]);
    assert!(!active_dirty(&workbench, cx));
    // The element runs until the extension answers; a redo before that cannot take its lock.
    answer(undo, Value::Null, cx);

    run(&workbench, "redo", cx);
    let redo = next(&receiver, "$redo");
    assert_eq!(redo.args[2..], [json!(1), json!(true)]);
    answer(redo, Value::Null, cx);
    assert!(active_dirty(&workbench, cx));

    run(&workbench, "workbench.action.files.save", cx);
    answer(next(&receiver, "$onSave"), Value::Null, cx);
    assert!(!active_dirty(&workbench, cx));

    host_event(&workbench, "$onDidEdit", vec![resource.clone(), json!(VIEW_TYPE), json!(2), json!("Edit")], cx);
    run(&workbench, "undo", cx);
    answer(next(&receiver, "$undo"), Value::Null, cx);
    // A new edit drops the undone one.
    host_event(&workbench, "$onDidEdit", vec![resource.clone(), json!(VIEW_TYPE), json!(3), json!("Edit")], cx);
    assert_eq!(next(&receiver, "$disposeEdits").args[2], json!([2]));
    assert!(active_dirty(&workbench, cx));

    run(&workbench, "workbench.action.files.revert", cx);
    next(&receiver, "$revert");
    assert_eq!(next(&receiver, "$disposeEdits").args[2], json!([3]));
    assert!(!active_dirty(&workbench, cx));

    host_event(&workbench, "$onContentChange", vec![resource, json!(VIEW_TYPE)], cx);
    assert!(active_dirty(&workbench, cx));
    let _ = std::fs::remove_dir_all(dir);
}

/// mainThreadCustomEditors.ts `MainThreadCustomEditorModel.dispose`: `removeElements(this.resource)`.
#[gpui::test]
fn a_disposed_document_drops_its_undo_stack(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    open_document(&workbench, &receiver, &dir, cx);
    let resource = resource(&dir);
    host_event(&workbench, "$onDidEdit", vec![resource.clone(), json!(VIEW_TYPE), json!(1), json!("Edit")], cx);
    run(&workbench, "workbench.action.files.save", cx);
    answer(next(&receiver, "$onSave"), Value::Null, cx);
    let key = crate::notebook::uri_string(&resource);
    let has_elements = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.undo_redo.borrow().has_elements(&key));
    assert!(has_elements(cx));

    run(&workbench, "workbench.action.closeActiveEditor", cx);
    next(&receiver, "$disposeCustomDocument");
    assert!(!has_elements(cx));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_dirty_document_backs_up_and_opens_from_its_backup(cx: &mut TestAppContext) {
    let dir = scratch();
    let resource = resource(&dir);
    {
        let (workbench, receiver, cx) = open(cx, &dir);
        register_provider(&workbench, cx);
        open_document(&workbench, &receiver, &dir, cx);
        host_event(&workbench, "$onDidEdit", vec![resource.clone(), json!(VIEW_TYPE), json!(1), json!("Edit")], cx);
        cx.executor().advance_clock(std::time::Duration::from_millis(1000));
        cx.run_until_parked();
        let backup = next(&receiver, "$backup");
        assert_eq!(backup.args[..2], [resource.clone(), json!(VIEW_TYPE)]);
        answer(backup, json!("backup-7"), cx);
        cx.run_until_parked();
    }
    let home = std::fs::read_dir(dir.join("user/Backups")).unwrap().filter_map(Result::ok).find(|entry| entry.path().is_dir()).unwrap().path();
    let backups = backups::list(&home);
    assert_eq!(backups.len(), 1);
    let backup = backups::resolve(&backups[0]).unwrap();
    assert_eq!(backup.resource, working_copy_uri(&resource, VIEW_TYPE).unwrap());
    assert_eq!((backup.meta.as_ref().unwrap()["backupId"].clone(), backup.content), (json!("backup-7"), Vec::new()));

    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    let create = next(&receiver, "$createCustomDocument");
    assert_eq!(create.args[..3], [resource.clone(), json!(VIEW_TYPE), json!("backup-7")]);
    answer(create, json!({ "editable": true }), cx);
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().any(|editor| editor.is_dirty())));

    // A provider can reopen the document from backup but fail to restore its view.
    {
        let _pack = crate::nls::test_pack::set(json!({ "vs/workbench/api/browser/mainThreadWebviews": { "errorMessage": "Nie udało się wczytać {0}." } }));
        next(&receiver, "$resolveCustomEditor").reply.unwrap().send(Err(json!({ "message": "failed" }))).unwrap();
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels.iter().any(|panel| panel.html.contains("<body>Nie udało się wczytać test.edit.</body>"))));
    }

    // Reverting the restored document drops its backup.
    workbench.update_in(cx, |workbench, _, cx| {
        let index = workbench.editors.editors.iter().position(|editor| editor.is_dirty()).unwrap();
        workbench.editors.activate(index);
        workbench.editors_changed(cx);
    });
    run(&workbench, "workbench.action.files.revert", cx);
    assert!(backups::list(&home).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn working_copy_uri_is_the_view_type_and_the_utf16_base64_of_the_resource() {
    let resource = json!({ "scheme": "file", "path": "/a b.bin" });
    let uri = working_copy_uri(&resource, "my.view type").unwrap();
    assert_eq!((uri.scheme.as_str(), uri.authority.as_str()), (CUSTOM_EDITOR_SCHEME, "my-view-type"));
    // btoa(toBinary('file:///a b.bin')): UTF-16LE bytes of each code unit.
    assert_eq!(uri.path, "/ZgBpAGwAZQA6AC8ALwAvAGEAIABiAC4AYgBpAG4A");
    assert_eq!(uri.query, r#"{"$mid":1,"path":"/a b.bin","scheme":"file"}"#);
}

/// editorResolverService.ts `mergeEditorAssociationSettings`: of two globs of one length that match, the
/// workspace's comes before the user's.
#[gpui::test]
fn a_workspace_association_wins_over_a_user_one_of_the_same_length(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.editorAssociations": { "a.bi?": "test.other" } }"#).unwrap();
    std::fs::create_dir_all(dir.join("folder/.vscode")).unwrap();
    std::fs::write(dir.join("folder/.vscode/settings.json"), r#"{ "workbench.editorAssociations": { "*.bin": "test.edit" } }"#).unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editor = workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder/a.bin")));
    assert_eq!(editor.as_deref(), Some(VIEW_TYPE));
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: the all-files (`*`) association is the default where its editor can open the resource, a
/// per-extension association (a longer glob) overrides it, and where the global editor cannot open the resource
/// the natural default stands instead of forcing it.
#[gpui::test]
fn an_all_files_association_applies_is_overridden_per_extension_and_falls_back(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editor = |id: &str, patterns: Value, priority: &str| json!({ "id": id, "displayName": id, "providerDisplayName": "Test", "selector": patterns, "priority": { "editor": priority, "diff": "explicit" } });
    let editors = |priority: &str| {
        json!({ "editors": [
            editor("test.markdownEditor", json!([{ "filenamePattern": "*.md" }, { "filenamePattern": "*.bin" }]), priority),
            editor(VIEW_TYPE, json!([{ "filenamePattern": "*.bin" }]), priority),
        ] })
    };
    // Option priority: neither editor is a natural default, so a `.md` file opens in the markdown editor only
    // through the `*` association.
    workbench.update(cx, |workbench, _| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors("option").to_string());
        workbench.restore_custom_editors_memento();
        workbench.update_setting("workbench.editorAssociations", json!({ "*": "test.markdownEditor", "*.bin": VIEW_TYPE }));
    });
    let editor_for = |cx: &mut VisualTestContext, name: &str| workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder").join(name)));
    assert_eq!(editor_for(cx, "readme.md").as_deref(), Some("test.markdownEditor"), "the all-files association applies");
    assert_eq!(editor_for(cx, "a.bin").as_deref(), Some(VIEW_TYPE), "the per-extension association overrides it");
    assert_eq!(editor_for(cx, "main.rs"), None, "the global editor cannot open a .rs file, so the text editor stands");
    // Default priority: the markdown editor is the natural default for `.md`, so only the `*` association naming
    // the text editor keeps a `.md` file in text.
    workbench.update(cx, |workbench, _| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors("default").to_string());
        workbench.restore_custom_editors_memento();
        workbench.update_setting("workbench.editorAssociations", json!({ "*": "default", "*.bin": VIEW_TYPE }));
    });
    assert_eq!(editor_for(cx, "readme.md"), None, "the text editor for all files beats the natural markdown default");
    assert_eq!(editor_for(cx, "a.bin").as_deref(), Some(VIEW_TYPE), "the per-extension association still overrides it");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: configuring the all-files default writes the `*` association and keeps the others, and picking
/// the text editor writes it too, so a file with a natural custom default still opens as text.
#[gpui::test]
fn configuring_the_all_files_default_writes_the_star_association(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let associations = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    workbench.update(cx, |workbench, cx| {
        workbench.update_setting("workbench.editorAssociations", json!({ "*.md": "test.markdownEditor" }));
        workbench.set_default_editor_for_all_files(VIEW_TYPE, None, cx);
    });
    assert_eq!(associations(cx), json!({ "*.md": "test.markdownEditor", "*": VIEW_TYPE }));
    workbench.update(cx, |workbench, cx| workbench.set_default_editor_for_all_files("default", None, cx));
    assert_eq!(associations(cx), json!({ "*.md": "test.markdownEditor", "*": "default" }), "the text editor for all files is written, not removed");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: an association saved to settings.json before the watcher reloads it survives configuring the
/// all-files default, whose whole-map write reads the changed file first.
#[gpui::test]
fn configuring_the_all_files_default_keeps_an_unreloaded_external_association(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.editorAssociations": { "*.md": "test.markdownEditor" } }"#).unwrap();
    workbench.update(cx, |workbench, cx| workbench.set_default_editor_for_all_files(VIEW_TYPE, None, cx));
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    assert_eq!(associations, json!({ "*.md": "test.markdownEditor", "*": VIEW_TYPE }), "the external association is kept");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: configuring the all-files default reloads the changed settings files with the window, so a
/// workspace file whose first folder changed outside the app restarts the extension host on that reload, as the
/// watcher's reload does, instead of the folder change being consumed without the restart.
#[gpui::test]
fn configuring_the_all_files_default_keeps_the_extension_host_restart_on_a_folder_change(cx: &mut TestAppContext) {
    let dir = scratch();
    for folder in ["a", "bb"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let file = dir.join("w.code-workspace");
    std::fs::write(&file, r#"{ "folders": [{ "path": "a" }] }"#).unwrap();
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let workspace = config::workspace::Workspace::open(file.clone());
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("user/User"), Some(workspace.clone()))));
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), Some(workspace), Languages::new(&[]), settings, HostSync::new(std::sync::mpsc::channel().0), cx));
    cx.run_until_parked();
    cx.executor().allow_parking();
    let starts = workbench.read_with(cx, |workbench, _| workbench.extension_host_starts);
    // A model whose language the workspace file's files.associations will name, once that change reaches its
    // listener. Folder settings do not count here: filesConfigurationService.ts reads the associations without
    // a resource, so only the workspace layer and above apply.
    let note = dir.join("a/note.foo");
    std::fs::write(&note, "note").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(note.clone(), true, window, cx));
    cx.run_until_parked();
    // The first folder changes on disk before the watcher reloads the workspace file.
    std::fs::write(&file, r#"{ "folders": [{ "path": "bb" }], "settings": { "files.associations": { "*.foo": "markdown" } } }"#).unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.set_default_editor_for_all_files(VIEW_TYPE, Some(window), cx));
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.extension_host_starts), starts + 1, "the first folder changed, so the extension host restarted");
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    assert_eq!(associations, json!({ "*": VIEW_TYPE }), "the all-files default is still written");
    let language = workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &note).unwrap().document().language_id.clone());
    assert_eq!(language, "markdown", "the workspace file's files.associations reached its listener, not an empty change");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: a failed all-files default write is shown as an error notification, not only logged, or the
/// pick would silently not apply.
#[gpui::test]
fn configuring_the_all_files_default_surfaces_a_failed_write(cx: &mut TestAppContext) {
    let dir = scratch();
    // A directory where the user settings file belongs: reading it for the write fails.
    std::fs::create_dir(dir.join("user/User/settings.json")).unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observer = {
        let notified = notified.clone();
        cx.update(|_, cx| cx.observe(&workbench, move |_, _| notified.set(notified.get() + 1)))
    };
    workbench.update(cx, |workbench, cx| workbench.set_default_editor_for_all_files(VIEW_TYPE, None, cx));
    cx.run_until_parked();
    assert!(notified.get() > 0, "the failed write requests a redraw, or the notification stays undrawn");
    let errors = workbench.read_with(cx, |workbench, _| {
        workbench.notifications.model.items.iter().filter(|item| item.severity == crate::notifications::Severity::Error).map(|item| item.message.raw.clone()).collect::<Vec<_>>()
    });
    assert_eq!(errors.len(), 1, "the failed write is surfaced: {errors:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: configuring one extension while the all-files rule wins writes that extension's glob and leaves
/// the all-files rule for the other files; the picker entry names the extension, not `*`.
#[gpui::test]
fn configuring_one_extension_over_the_all_files_default_keeps_the_all_files_rule(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let resource = json!({ "scheme": "file", "path": dir.join("folder/readme.md").to_string_lossy() });
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.update_setting("workbench.editorAssociations", json!({ "*": "default" }));
        workbench.show_open_with_picker(resource.clone(), "default".into(), false, true, window, cx);
    });
    let labels = workbench.read_with(cx, |workbench, _| {
        workbench.quick_inputs.current().unwrap().items().iter().filter_map(|entry| match entry {
            crate::quick_input::Entry::Item(item) => Some(item.label.clone()),
            _ => None,
        }).collect::<Vec<_>>()
    });
    assert!(labels.iter().any(|label| label == "Configure default editor for '*.md'..."), "{labels:?}");
    workbench.update(cx, |workbench, cx| workbench.set_default_editor(&resource, VIEW_TYPE, false, None, cx));
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    assert_eq!(associations, json!({ "*": "default", "*.md": VIEW_TYPE }));
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: picking the natural editor for an extension that has an explicit association keeps that
/// association while an all-files rule is set, or the `*` rule would win the next open.
#[gpui::test]
fn picking_the_natural_editor_keeps_its_glob_over_the_all_files_default(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editors = json!({ "editors": [
        { "id": "test.markdownEditor", "displayName": "test.markdownEditor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.md" }], "priority": { "editor": "default", "diff": "explicit" } },
    ] });
    let resource = json!({ "scheme": "file", "path": dir.join("folder/readme.md").to_string_lossy() });
    workbench.update(cx, |workbench, cx| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors.to_string());
        workbench.restore_custom_editors_memento();
        workbench.update_setting("workbench.editorAssociations", json!({ "*.md": "test.markdownEditor", "*": "default" }));
        workbench.set_default_editor(&resource, "test.markdownEditor", false, None, cx);
    });
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    assert_eq!(associations, json!({ "*.md": "test.markdownEditor", "*": "default" }), "the explicit glob is kept, not removed");
    let editor = workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder/readme.md")));
    assert_eq!(editor.as_deref(), Some("test.markdownEditor"), "the picked editor still wins the next open");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: configuring the text editor for one `.md` file keeps the `*.md` association while the all-files
/// editor can open another `.md` file, even when it cannot open the configured one.
#[gpui::test]
fn configuring_one_file_keeps_its_extension_glob_over_an_all_files_editor_for_other_files(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editors = json!({ "editors": [
        { "id": "test.readmeEditor", "displayName": "test.readmeEditor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "README.md" }], "priority": { "editor": "option", "diff": "option" } },
    ] });
    let resource = json!({ "scheme": "file", "path": dir.join("folder/notes.md").to_string_lossy() });
    workbench.update(cx, |workbench, cx| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors.to_string());
        workbench.restore_custom_editors_memento();
        workbench.update_setting("workbench.editorAssociations", json!({ "*.md": "default", "*": "test.readmeEditor" }));
        workbench.set_default_editor(&resource, "default", false, None, cx);
    });
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.editorAssociations"));
    assert_eq!(associations, json!({ "*.md": "default", "*": "test.readmeEditor" }), "the explicit glob is kept, not removed");
    let editor = workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder/README.md")));
    assert_eq!(editor, None, "README.md still opens in the text editor picked for Markdown files");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: picking the natural diff editor keeps its diff association while the normal all-files rule
/// names the text editor, or the next diff would fall back to that rule instead of the picked editor.
#[gpui::test]
fn picking_the_natural_diff_editor_keeps_its_glob_over_the_all_files_default(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editors = json!({ "editors": [
        { "id": "test.markdownEditor", "displayName": "test.markdownEditor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.md" }], "priority": { "editor": "option", "diff": "default" } },
    ] });
    let resource = json!({ "scheme": "file", "path": dir.join("folder/readme.md").to_string_lossy() });
    workbench.update(cx, |workbench, cx| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors.to_string());
        workbench.restore_custom_editors_memento();
        workbench.update_setting("workbench.editorAssociations", json!({ "*": "default" }));
        workbench.update_setting("workbench.diffEditorAssociations", json!({ "*.md": "test.markdownEditor" }));
        workbench.set_default_editor(&resource, "test.markdownEditor", true, None, cx);
    });
    let associations = workbench.read_with(cx, |workbench, _| workbench.setting("workbench.diffEditorAssociations"));
    assert_eq!(associations, json!({ "*.md": "test.markdownEditor" }), "the explicit diff glob is kept, not removed");
    let editor = workbench.read_with(cx, |workbench, _| workbench.default_editor("file", &dir.join("folder/readme.md"), true, true).0);
    assert_eq!(editor, "test.markdownEditor", "the picked editor still wins the next diff");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: picking the natural editor keeps its glob in the written layer while a lower layer defines
/// the same glob for another editor, or removing it would let the lower layer's entry resurface.
#[gpui::test]
fn picking_the_natural_editor_keeps_its_glob_over_a_lower_layer(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.editorAssociations": { "*.md": "test.other" } }"#).unwrap();
    std::fs::create_dir_all(dir.join("folder/.vscode")).unwrap();
    std::fs::write(dir.join("folder/.vscode/settings.json"), r#"{ "workbench.editorAssociations": { "*.md": "test.markdownEditor" } }"#).unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editors = json!({ "editors": [
        { "id": "test.markdownEditor", "displayName": "test.markdownEditor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.md" }], "priority": { "editor": "default", "diff": "explicit" } },
    ] });
    let resource = json!({ "scheme": "file", "path": dir.join("folder/readme.md").to_string_lossy() });
    workbench.update(cx, |workbench, cx| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors.to_string());
        workbench.restore_custom_editors_memento();
        workbench.set_default_editor(&resource, "test.markdownEditor", false, None, cx);
    });
    let workspace = serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join("folder/.vscode/settings.json")).unwrap()).unwrap();
    assert_eq!(workspace["workbench.editorAssociations"], json!({ "*.md": "test.markdownEditor" }), "the workspace glob is kept, not removed");
    let editor = workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder/readme.md")));
    assert_eq!(editor.as_deref(), Some("test.markdownEditor"), "the picked editor still wins the next open");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: configuring the all-files default writes the layer the setting is written to and does not copy
/// another layer's associations into it.
#[gpui::test]
fn configuring_the_all_files_default_keeps_each_settings_layer(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.editorAssociations": { "*.md": "test.markdownEditor" } }"#).unwrap();
    std::fs::create_dir_all(dir.join("folder/.vscode")).unwrap();
    std::fs::write(dir.join("folder/.vscode/settings.json"), r#"{ "workbench.editorAssociations": { "*.bin": "test.edit" } }"#).unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    workbench.update(cx, |workbench, cx| workbench.set_default_editor_for_all_files(VIEW_TYPE, None, cx));
    let read = |path: PathBuf| serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(read(dir.join("folder/.vscode/settings.json"))["workbench.editorAssociations"], json!({ "*.bin": "test.edit", "*": VIEW_TYPE }));
    assert_eq!(read(dir.join("user/User/settings.json"))["workbench.editorAssociations"], json!({ "*.md": "test.markdownEditor" }), "the user layer is not copied into the workspace");
    let _ = std::fs::remove_dir_all(dir);
}

/// Not upstream: in a non-default profile with the associations applied to all profiles, the all-files choice
/// writes the application layer, and the associations read back include that layer below the workspace's.
#[gpui::test]
fn configuring_the_all_files_default_in_a_profile_reads_the_application_layer(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("user/User/settings.json"), r#"{ "workbench.settings.applyToAllProfiles": ["workbench.editorAssociations"], "workbench.editorAssociations": { "*.md": "test.markdownEditor" } }"#).unwrap();
    let profile = dir.join("user/User/profiles/temp");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("settings.json"), "{}").unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editors = json!({ "editors": [
        { "id": "test.markdownEditor", "displayName": "test.markdownEditor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.md" }], "priority": { "editor": "option", "diff": "explicit" } },
        { "id": VIEW_TYPE, "displayName": VIEW_TYPE, "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.bin" }], "priority": { "editor": "option", "diff": "explicit" } },
    ] });
    workbench.update(cx, |workbench, cx| {
        let files = UserFiles { settings: profile.join("settings.json"), tasks: profile.join("tasks.json"), mcp: profile.join("mcp.json"), default_settings: Some(dir.join("user/User/settings.json")) };
        workbench.settings.lock().unwrap().set_profile(files);
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", editors.to_string());
        workbench.restore_custom_editors_memento();
        workbench.set_default_editor_for_all_files(VIEW_TYPE, None, cx);
    });
    let editor_for = |cx: &mut VisualTestContext, name: &str| workbench.read_with(cx, |workbench, _| workbench.custom_editor_for("file", &dir.join("folder").join(name)));
    assert_eq!(editor_for(cx, "a.bin").as_deref(), Some(VIEW_TYPE), "the all-files association written to the application layer applies");
    assert_eq!(editor_for(cx, "readme.md").as_deref(), Some("test.markdownEditor"), "the per-extension exception in the same layer still overrides it");
    let _ = std::fs::remove_dir_all(dir);
}

/// A named untitled file keeps its per-extension configure entry; the all-files entry is for real files only.
#[gpui::test]
fn a_named_untitled_file_keeps_its_extension_configure_entry(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let resource = json!({ "scheme": "untitled", "path": "/draft.md" });
    workbench.update_in(cx, |workbench, window, cx| workbench.show_open_with_picker(resource, "default".into(), false, true, window, cx));
    let labels = workbench.read_with(cx, |workbench, _| {
        workbench.quick_inputs.current().unwrap().items().iter().filter_map(|entry| match entry {
            crate::quick_input::Entry::Item(item) => Some(item.label.clone()),
            _ => None,
        }).collect::<Vec<_>>()
    });
    assert!(labels.iter().any(|label| label == "Configure default editor for '*.md'..."), "{labels:?}");
    assert!(!labels.iter().any(|label| label == "Configure default editor for all files..."), "{labels:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// editorResolverService.ts `moveExistingEditorForResource` and customEditors.ts `singlePerResource`: opening a
/// custom document open in another group moves its editor here, or with `supportsMultipleEditorsPerDocument` opens
/// a second one; as tab schemes of the first group, then of the active second.
fn tabs_after_opening_in_a_second_group(multiple: bool, cx: &mut TestAppContext) -> (Vec<String>, Vec<String>) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!(VIEW_TYPE), json!({}), json!({}), json!(multiple), json!(false)];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_custom_editors_request("$registerCustomEditorProvider", &args, window, cx)));
    let open_a = |cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&resource(&dir), Some(VIEW_TYPE), json!({ "pinned": true }), window, cx)));
        cx.run_until_parked();
    };
    open_a(cx);
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(dir.join("folder/b.txt"), true, window, cx);
        workbench.execute_command("workbench.action.splitEditorRight", Vec::new(), window, cx);
    });
    cx.run_until_parked();
    open_a(cx);
    let tabs = workbench.read_with(cx, |workbench, _| {
        let groups = workbench.groups_in_grid_order();
        assert_eq!(workbench.editors.id, groups[1], "the second group stays active");
        let schemes = |group| workbench.editors.group_tabs(group).0.iter().map(|editor| editor.document().scheme.clone()).collect::<Vec<_>>();
        (schemes(groups[0]), schemes(groups[1]))
    });
    let _ = std::fs::remove_dir_all(dir);
    tabs
}

#[gpui::test]
fn a_custom_document_open_in_another_group_moves_to_the_active_one(cx: &mut TestAppContext) {
    let (first, second) = tabs_after_opening_in_a_second_group(false, cx);
    assert_eq!((first, second), (vec!["file".to_owned()], vec!["file".to_owned(), WEBVIEW_PANEL_SCHEME.to_owned()]));
}

#[gpui::test]
fn a_custom_document_with_multiple_editors_opens_one_more_in_the_active_group(cx: &mut TestAppContext) {
    let (first, second) = tabs_after_opening_in_a_second_group(true, cx);
    assert_eq!((first, second), (vec![WEBVIEW_PANEL_SCHEME.to_owned(), "file".to_owned()], vec!["file".to_owned(), WEBVIEW_PANEL_SCHEME.to_owned()]));
}

/// customEditorInput.ts: each editor of a custom text editor's resource has a webview of its own, the one opened in
/// another group and the copy a split makes.
#[gpui::test]
fn each_group_s_custom_text_editor_has_its_own_webview(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({ "supportsMove": false }), json!(false)];
    let first = workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        workbench.open_file(dir.join("folder/b.txt"), true, window, cx);
        let first = workbench.editors.id;
        workbench.execute_command("workbench.action.splitEditorRight", Vec::new(), window, cx);
        first
    });
    cx.run_until_parked();
    let open_a = |cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&resource(&dir), Some("test.text"), json!({ "pinned": true }), window, cx)));
        cx.run_until_parked();
    };
    let mut resolved = Vec::new();
    let mut resolve = |cx: &mut VisualTestContext| {
        let message = next(&receiver, "$resolveCustomEditor");
        assert!(message.cancellable, "resolveCustomTextEditor receives a CancellationToken");
        resolved.push(message.args[1].clone());
        answer(message, Value::Null, cx);
    };
    open_a(cx);
    resolve(cx);
    run(&workbench, "workbench.action.splitEditorRight", cx);
    resolve(cx);
    workbench.update_in(cx, |workbench, window, cx| workbench.focus_group(first, window, cx));
    open_a(cx);
    resolve(cx);
    let shown = workbench.read_with(cx, |workbench, _| {
        let groups = workbench.groups_in_grid_order();
        let active = |group| {
            let (editors, active) = workbench.editors.group_tabs(group);
            workbench.custom_editor_over(&editors[active.unwrap()]).map(|panel| json!(panel.handle))
        };
        groups.into_iter().map(active).collect::<Vec<_>>()
    });
    assert_eq!(resolved, [json!("custom-editor-1"), json!("custom-editor-2"), json!("custom-editor-3")]);
    assert_eq!(shown, [Some(json!("custom-editor-3")), Some(json!("custom-editor-1")), Some(json!("custom-editor-2"))]);
    let _ = std::fs::remove_dir_all(dir);
}

/// mainThreadCustomEditors.ts `resolveWebview` passes `editorGroupToColumn` of the editor's group; a copy into a new
/// window (`copyEditorToNewWindow`) gets a webview of its own, like a split.
#[gpui::test]
fn custom_text_editors_resolve_in_their_group_s_column(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({ "supportsMove": false }), json!(false)];
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        drop(workbench.open_with_resolver(&resource(&dir), Some("test.text"), json!({ "pinned": true }), window, cx));
    });
    cx.run_until_parked();
    let mut resolved = Vec::new();
    let mut resolve = |cx: &mut VisualTestContext| {
        let message = next(&receiver, "$resolveCustomEditor");
        resolved.push((message.args[1].clone(), message.args[4].clone()));
        answer(message, Value::Null, cx);
    };
    resolve(cx);
    run(&workbench, "workbench.action.splitEditorRight", cx);
    resolve(cx);
    run(&workbench, "workbench.action.copyEditorToNewWindow", cx);
    resolve(cx);
    let expected = [(json!("custom-editor-1"), json!(0)), (json!("custom-editor-2"), json!(1)), (json!("custom-editor-3"), json!(2))];
    assert_eq!(resolved, expected);
    let _ = std::fs::remove_dir_all(dir);
}

/// editorResolverService.ts `doHandleConflictingDefaults`: two default editors for a.bin and no association warn once;
/// closing the warning keeps the first and stores the editors for `*.bin`, so the next open does not ask.
#[gpui::test]
fn two_default_editors_for_a_resource_ask_once_which_to_keep(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    let editors = json!({ "displayName": "Test", "contributes": { "customEditors": [
        { "viewType": VIEW_TYPE, "displayName": "Test Edit", "selector": [{ "filenamePattern": "*.bin" }] },
        { "viewType": "test.other", "displayName": "Test Other", "selector": [{ "filenamePattern": "*.bin" }] },
    ] } });
    workbench.update(cx, |workbench, _| workbench.extensions.push(exthost::scan::ScannedExtension { id: "port.test".into(), location: PathBuf::new(), description: editors.into() }));
    let warnings = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let items = workbench.notifications.model.items.iter().filter(|item| item.message.raw == "There are multiple default editors available for the resource.");
            items.map(|item| (item.key, item.primary.iter().map(|action| action.label.clone()).collect::<Vec<_>>())).collect::<Vec<_>>()
        })
    };
    let open_a = |cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&resource(&dir), None, json!({}), window, cx)));
        cx.run_until_parked();
    };

    open_a(cx);
    let shown = warnings(cx);
    assert_eq!(shown.iter().map(|(_, labels)| labels.clone()).collect::<Vec<_>>(), [["Configure Default", "Keep Test Edit"]]);
    workbench.update_in(cx, |workbench, window, cx| workbench.close_notification(shown[0].0, window, cx));
    cx.run_until_parked();
    let stored = workbench.read_with(cx, |workbench, _| workbench.profile_storage.lock().unwrap().get("editorOverrideService.conflictingDefaults").map(str::to_owned));
    assert_eq!(stored.as_deref(), Some(r#"{"*.bin":["test.edit","test.other","default"]}"#));
    open_a(cx);
    assert!(warnings(cx).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// An extension contributing `test.edit` for `*.bin` as an option, which has not registered its provider yet.
fn contribute_editor(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) {
    let editors = json!({ "displayName": "Test", "contributes": { "customEditors": [
        { "viewType": VIEW_TYPE, "displayName": "Test Edit", "priority": "option", "selector": [{ "filenamePattern": "*.bin" }] },
    ] } });
    workbench.update(cx, |workbench, _| workbench.extensions.push(exthost::scan::ScannedExtension { id: "port.test".into(), location: PathBuf::new(), description: editors.into() }));
}

fn custom_editor_activation(receiver: &Receiver<HostMessage>) -> HostMessage {
    std::iter::from_fn(|| receiver.try_recv().ok())
        .find(|message| message.method == "$activateByEvent" && message.args[0] == "onCustomEditor:test.edit")
        .expect("reopen activates the extension")
}

/// editorCommands.ts `reopenEditorWith` resolves the editor from `contributes.customEditors` and replaces the text
/// editor (`replaceEditors`) whether its extension is active or not: the custom document takes the text editor's tab
/// once `onCustomEditor` has registered the provider.
#[gpui::test]
fn reopening_a_text_editor_with_an_inactive_extension_s_editor_replaces_it(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    std::fs::write(dir.join("folder/c.txt"), "c").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    workbench.update_in(cx, |workbench, window, cx| {
        for name in ["b.txt", "a.bin", "c.txt", "a.bin"] {
            workbench.open_file(dir.join("folder").join(name), true, window, cx);
        }
    });
    cx.run_until_parked();
    let tabs = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            let name = |editor: &crate::editor::OpenEditor| match editor.document().scheme.as_str() {
                WEBVIEW_PANEL_SCHEME => VIEW_TYPE.to_owned(),
                _ => editor.document().path.file_name().unwrap().to_string_lossy().into_owned(),
            };
            workbench.editors.editors.iter().map(|editor| (name(editor), editor.preview)).collect::<Vec<_>>()
        })
    };
    let tab = |name: &str| (name.to_owned(), false);
    assert_eq!(tabs(cx), [tab("b.txt"), tab("a.bin"), tab("c.txt")]);

    workbench.update_in(cx, |workbench, window, cx| drop(workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx)));
    cx.run_until_parked();
    let activation = custom_editor_activation(&receiver);
    assert_eq!(tabs(cx), [tab("b.txt"), tab("a.bin"), tab("c.txt")]);
    register_provider(&workbench, cx);
    answer(activation, Value::Null, cx);
    assert_eq!(tabs(cx), [tab("b.txt"), tab(VIEW_TYPE), tab("c.txt")]);
    let _ = std::fs::remove_dir_all(dir);
}

/// webviewWorkbenchService.ts `RevivalPool`: activation can finish before the resolver is registered.
#[gpui::test]
fn reopening_two_tabs_waits_for_registration_after_successful_activation(cx: &mut TestAppContext) {
    let dir = scratch();
    let paths = ["a.bin", "b.bin"].map(|name| dir.join("folder").join(name));
    std::fs::write(&paths[1], "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    let resources = paths.each_ref().map(|path| Uri::file(&path.to_string_lossy()).to_json());
    workbench.update_in(cx, |workbench, window, cx| {
        for (path, resource) in paths.iter().zip(&resources) {
            workbench.open_file(path.clone(), true, window, cx);
            drop(workbench.reopen_with(resource, "default", VIEW_TYPE, false, window, cx));
        }
    });
    answer(custom_editor_activation(&receiver), Value::Null, cx);
    workbench.read_with(cx, |workbench, _| {
        let sources: Vec<_> = workbench.editors.editors.iter().map(|editor| editor.document().uri()).collect();
        assert_eq!(sources, resources);
    });
    register_provider(&workbench, cx);
    workbench.read_with(cx, |workbench, _| {
        let replacements: Vec<_> = workbench.editors.editors.iter().map(|editor| {
            assert!(!editor.preview);
            let panel = workbench.webview_panels.panels.iter().find(|panel| panel.view_type == VIEW_TYPE && panel.shows(editor)).expect("replacement tab");
            panel.custom.as_ref().unwrap().resource.clone()
        }).collect();
        assert_eq!(replacements, resources);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn reopening_after_host_replacement_survives_the_old_activation_cancellation(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    let (sender, new_receiver) = std::sync::mpsc::channel();
    let (old, new) = workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(dir.join("folder/a.bin"), true, window, cx);
        let old = workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx);
        workbench.host = HostSync::new(sender);
        let new = workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx);
        (old, new)
    });
    drop(custom_editor_activation(&receiver));
    cx.run_until_parked();
    let (Outcome::Pending(mut old), Outcome::Pending(mut new)) = (old, new) else { panic!("expected deferred reopens") };
    assert!(matches!(old.try_recv().unwrap(), Some(Err(_))));
    assert_eq!(new.try_recv().unwrap(), None);
    answer(custom_editor_activation(&new_receiver), Value::Null, cx);
    register_provider(&workbench, cx);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.editors.len(), 1);
        assert_eq!(workbench.editors.active_tab().unwrap().document().scheme, WEBVIEW_PANEL_SCHEME);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn reopening_after_failed_activation_keeps_the_original_editor(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    let (tab, outcome) = workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(dir.join("folder/a.bin"), true, window, cx);
        let tab = workbench.editors.active_tab().unwrap().model_id;
        (tab, workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx))
    });
    custom_editor_activation(&receiver).reply.unwrap().send(Err(json!("activation failed"))).unwrap();
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| assert_eq!(workbench.editors.active_tab().map(|tab| tab.model_id), Some(tab)));
    let Outcome::Pending(mut result) = outcome else { panic!("expected deferred reopen") };
    assert_eq!(result.try_recv().unwrap(), Some(Err(json!("activation failed"))));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn reopening_with_a_late_text_provider_attaches_to_the_original_tab(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    let tab = workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(dir.join("folder/a.bin"), true, window, cx);
        let tab = workbench.editors.active_tab().unwrap().model_id;
        drop(workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx));
        tab
    });
    host_event(&workbench, "$registerTextEditorProvider", vec![json!({"id": "port.test"}), json!(VIEW_TYPE), json!({}), json!({})], cx);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.editors.len(), 1);
        let editor = workbench.editors.active_tab().unwrap();
        assert_eq!(editor.model_id, tab);
        assert!(workbench.webview_panels.panels.iter().any(|panel| panel.view_type == VIEW_TYPE && panel.shows(editor)));
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// editorGroupView.ts `replaceEditors` keeps the group: the only editor of a split group reopened with a custom
/// document's editor leaves the group open for it, whether the provider is registered or registers once `onCustomEditor`
/// has activated its extension; as whether the split group stays active, and the tab schemes of each group.
fn groups_after_reopening_a_split_group_s_only_editor(registered: bool, switch_away: bool, cx: &mut TestAppContext) -> (bool, Vec<Vec<String>>) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    contribute_editor(&workbench, cx);
    if registered {
        register_provider(&workbench, cx);
    }
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_file(dir.join("folder/a.bin"), true, window, cx);
        drop(workbench.execute_command("workbench.action.splitEditorRight", Vec::new(), window, cx));
    });
    cx.run_until_parked();
    let second = workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.groups_in_grid_order().len(), 2);
        workbench.editors.id
    });
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.reopen_with(&resource(&dir), "default", VIEW_TYPE, false, window, cx)));
    cx.run_until_parked();
    if switch_away {
        workbench.update(cx, |workbench, _| workbench.activate_group(workbench.groups_in_grid_order()[0]));
    }
    if !registered {
        register_provider(&workbench, cx);
    }
    let groups = workbench.read_with(cx, |workbench, _| {
        let schemes = |group| workbench.editors.group_tabs(group).0.iter().map(|editor| editor.document().scheme.clone()).collect::<Vec<_>>();
        (workbench.editors.id == second, workbench.groups_in_grid_order().into_iter().map(schemes).collect::<Vec<_>>())
    });
    let _ = std::fs::remove_dir_all(dir);
    groups
}

#[gpui::test]
fn reopening_the_only_editor_of_a_split_group_keeps_the_group(cx: &mut TestAppContext) {
    let groups = groups_after_reopening_a_split_group_s_only_editor(false, false, cx);
    assert_eq!(groups, (true, vec![vec!["file".to_owned()], vec![WEBVIEW_PANEL_SCHEME.to_owned()]]));
}

#[gpui::test]
fn reopening_after_switching_groups_replaces_only_the_source_tab(cx: &mut TestAppContext) {
    let groups = groups_after_reopening_a_split_group_s_only_editor(false, true, cx);
    assert_eq!(groups, (false, vec![vec!["file".to_owned()], vec![WEBVIEW_PANEL_SCHEME.to_owned()]]));
}

#[gpui::test]
fn reopening_the_only_editor_of_a_split_group_with_a_registered_editor_keeps_the_group(cx: &mut TestAppContext) {
    let groups = groups_after_reopening_a_split_group_s_only_editor(true, false, cx);
    assert_eq!(groups, (true, vec![vec!["file".to_owned()], vec![WEBVIEW_PANEL_SCHEME.to_owned()]]));
}

/// customEditors.ts `createDiffEditorInput`: a text custom editor that supports inline diffs resolves the diff in one
/// webview (`$resolveCustomEditorInlineDiff`); Reopen as Text (`ReOpenInTextEditorAction`) turns it into the text diff.
#[gpui::test]
fn reopen_as_text_turns_an_inline_custom_diff_into_the_text_diff(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/a.txt"), "a").unwrap();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({ "supportsInlineDiff": true }), json!(false)];
    let side = |name: &str| crate::diff_editor::Side { scheme: "file".into(), path: dir.join("folder").join(name) };
    let modified = Uri::file(&dir.join("folder/b.txt").to_string_lossy()).to_json();
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        drop(workbench.open_custom_editor("test.text".into(), modified, Some((side("a.txt"), None)), json!({}), window, cx));
    });
    cx.run_until_parked();
    let message = next(&receiver, "$resolveCustomEditorInlineDiff");
    assert!(message.cancellable, "the inline diff provider receives a CancellationToken");
    answer(message, Value::Null, cx);
    let shown = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| {
        let diff = workbench.editors.active_diff().expect("an active diff");
        (diff.custom.as_ref().map(|custom| (custom.view_type.clone(), custom.inline)), diff.name(), workbench.active_custom_editor_text_diff())
    });
    assert_eq!(shown(cx), (Some(("test.text".to_owned(), true)), "a.txt - b.txt".to_owned(), true));
    run(&workbench, "workbench.action.reopenTextEditor", cx);
    assert_eq!(shown(cx), (None, "a.txt \u{2194} b.txt".to_owned(), false));
    let _ = std::fs::remove_dir_all(dir);
}

/// editor.contribution.ts Reopen as Text has `enableInModalMode`: a custom diff in the modal part shows it in the header.
#[gpui::test]
fn the_modal_header_of_a_custom_diff_offers_reopen_as_text(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/a.txt"), "a").unwrap();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({ "supportsInlineDiff": true }), json!(false)];
    let side = |name: &str| crate::diff_editor::Side { scheme: "file".into(), path: dir.join("folder").join(name) };
    let modified = Uri::file(&dir.join("folder/b.txt").to_string_lossy()).to_json();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.update_setting("workbench.editor.useModal", json!("all"));
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        drop(workbench.open_custom_editor("test.text".into(), modified, Some((side("a.txt"), None)), json!({}), window, cx));
    });
    cx.run_until_parked();
    answer(next(&receiver, "$resolveCustomEditorInlineDiff"), Value::Null, cx);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.id), crate::editor::MODAL_GROUP);
    assert!(cx.debug_bounds("modal-editor-action-workbench.action.reopenTextEditor").is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// Stores one `CustomEditorInfo` as contributedCustomEditors.ts keeps it, and reads it back as on startup.
fn store_custom_editor_memento(workbench: &gpui::Entity<Workbench>, editor: Value, cx: &mut VisualTestContext) {
    workbench.update(cx, |workbench, _| {
        workbench.profile_storage.lock().unwrap().set("memento/customEditors", json!({ "editors": [editor] }).to_string());
        workbench.restore_custom_editors_memento();
    });
}

/// customEditorResolverContribution.test.ts "Passes the when clause and maxFileSize of contributed custom editors to
/// the editor resolver", with editorResolverService.ts `isUnavailableEditor`: an association with an editor whose
/// `when` does not hold opens the text editor.
#[gpui::test]
fn a_custom_editor_s_when_clause_hides_it_from_the_resolver(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let editor = json!({ "id": "test.markdownEditor", "displayName": "Test Markdown Editor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.md" }], "priority": { "editor": "default", "diff": "explicit" }, "when": "testCondition", "maxFileSize": 1024 });
    store_custom_editor_memento(&workbench, editor, cx);
    let readme = dir.join("folder/readme.md");
    let offered = |cx: &mut VisualTestContext, condition: bool| {
        workbench.update(cx, |workbench, _| {
            workbench.context_keys.insert("testCondition".into(), json!(condition));
            let listed = workbench.resource_editors("file", &readme, false).into_iter().any(|(id, ..)| id == "test.markdownEditor");
            (listed, workbench.custom_editor_for("file", &readme))
        })
    };
    assert_eq!(offered(cx, true), (true, Some("test.markdownEditor".to_owned())));
    assert_eq!(offered(cx, false), (false, None));
    workbench.update(cx, |workbench, _| workbench.update_setting("workbench.editorAssociations", json!({ "*.md": "test.markdownEditor" })));
    assert_eq!(offered(cx, false), (false, None), "the association falls back to the text editor");
    assert_eq!(offered(cx, true), (true, Some("test.markdownEditor".to_owned())));
    let max_file_size = workbench.read_with(cx, |workbench, _| workbench.registered_editor_contributions().into_iter().find(|editor| editor.view_type == "test.markdownEditor").and_then(|editor| editor.max_file_size));
    assert_eq!(max_file_size, Some(1024));
    let _ = std::fs::remove_dir_all(dir);
}

/// The Markdown Editor's `when` is `isEditContextSupported`: WebView2 has EditContext, WebKit gets `edit_context.js`.
#[gpui::test]
fn the_markdown_custom_editor_needs_edit_context(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, _receiver, cx) = open(cx, &dir);
    let markdown = scan_extension(&Path::new(env!("VSCODE_SRC")).join("extensions/markdown-language-features"), true).unwrap();
    let readme = dir.join("folder/readme.md");
    let offered = workbench.update(cx, |workbench, _| {
        workbench.extensions = vec![markdown];
        workbench.resource_editors("file", &readme, false).into_iter().any(|(id, ..)| id == "vscode.markdown.editor")
    });
    assert!(offered, "Markdown Editor is offered for a .md file");
    let _ = std::fs::remove_dir_all(dir);
}

/// editorResolverService.ts `resolveEditor` with `maxFileSize`: a file over it opens in the text editor with a silent
/// notification; one under it, and an explicit pick, open in the custom editor.
#[gpui::test]
fn a_custom_editor_falls_back_to_the_text_editor_over_its_max_file_size(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/big.bin"), "abcdefgh").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    let editor = json!({ "id": VIEW_TYPE, "displayName": "Test Editor", "providerDisplayName": "Test", "selector": [{ "filenamePattern": "*.bin" }], "priority": { "editor": "default", "diff": "explicit" }, "maxFileSize": 4 });
    store_custom_editor_memento(&workbench, editor, cx);
    let open_file = |cx: &mut VisualTestContext, name: &str| {
        workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("folder").join(name), true, window, cx));
        cx.run_until_parked();
        receiver.try_iter().any(|message| message.method == "$createCustomDocument")
    };
    assert!(open_file(cx, "a.bin"), "1 byte opens in the custom editor");
    assert!(!open_file(cx, "big.bin"), "8 bytes open in the text editor");
    let (active, messages) = workbench.read_with(cx, |workbench, _| {
        let active = workbench.editors.active().map(|editor| (editor.document().scheme.clone(), editor.document().path.clone()));
        let messages: Vec<_> = workbench.notifications.model.items.iter().map(|item| (item.message.raw.clone(), item.priority)).collect();
        (active, messages)
    });
    assert_eq!(active, Some(("file".to_owned(), dir.join("folder/big.bin"))));
    let message = "Opened this file in the Text Editor because it is larger than 4B, the limit for the Test Editor. Use Reopen Editor With to open it in the Test Editor anyway.";
    assert_eq!(messages, [(message.to_owned(), crate::notifications::Priority::Silent)]);
    let big = Uri::file(&dir.join("folder/big.bin").to_string_lossy()).to_json();
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&big, Some(VIEW_TYPE), json!({ "pinned": true }), window, cx)));
    cx.run_until_parked();
    assert!(receiver.try_iter().any(|message| message.method == "$createCustomDocument"), "an explicit pick ignores the limit");
    let _ = std::fs::remove_dir_all(dir);
}

/// customEditorService.test.ts "blocks workbench undo and redo when active custom editor is read-only".
#[gpui::test]
fn undo_in_a_read_only_custom_editor_does_nothing(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({}), json!(false)];
    let b = dir.join("folder/b.txt");
    let uri = Uri::file(&b.to_string_lossy()).to_json();
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        drop(workbench.open_with_resolver(&uri, Some("test.text"), json!({ "pinned": true }), window, cx));
    });
    cx.run_until_parked();
    answer(next(&receiver, "$resolveCustomEditor"), Value::Null, cx);
    let text = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &b).unwrap().document().lines.join("\n"));
    workbench.update(cx, |workbench, _| drop(workbench.editors.model_mut("file", &b).unwrap().type_text("x")));
    assert_eq!(text(cx), "xb");
    workbench.update(cx, |workbench, _| workbench.update_setting("files.readonlyInclude", json!({ "**/b.txt": true })));
    run(&workbench, "undo", cx);
    assert_eq!(text(cx), "xb");
    workbench.update(cx, |workbench, _| workbench.update_setting("files.readonlyInclude", json!({})));
    run(&workbench, "undo", cx);
    assert_eq!(text(cx), "b");
    let _ = std::fs::remove_dir_all(dir);
}

/// mainThreadCustomEditors.test.ts: a custom text editor's retained webview does not block an unattended restart, a
/// custom document's does.
#[gpui::test]
fn a_custom_editor_of_text_restores_on_restart(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let text_args = [extension.clone(), json!("test.text"), json!({ "retainContextWhenHidden": true }), json!({}), json!(false)];
    let document_args = [extension, json!(VIEW_TYPE), json!({ "retainContextWhenHidden": true }), json!({}), json!(false), json!(false)];
    let b = Uri::file(&dir.join("folder/b.txt").to_string_lossy()).to_json();
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &text_args, window, cx));
        drop(workbench.handle_custom_editors_request("$registerCustomEditorProvider", &document_args, window, cx));
        drop(workbench.open_with_resolver(&b, Some("test.text"), json!({ "pinned": true }), window, cx));
    });
    cx.run_until_parked();
    answer(next(&receiver, "$resolveCustomEditor"), Value::Null, cx);
    let restorable = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels.iter().map(|panel| workbench.can_restore_on_restart(panel)).collect::<Vec<_>>());
    assert_eq!(restorable(cx), [true]);
    open_document(&workbench, &receiver, &dir, cx);
    assert_eq!(restorable(cx), [true, false]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A moved custom text editor reopens in a new webview (`CustomEditorInput.rename`), which keeps the provider's first
/// messages until it loads, as the first webview did (customEditor.test.ts "Should update custom editor on file move").
#[gpui::test]
fn a_moved_custom_text_editor_keeps_the_messages_posted_before_its_new_webview_loads(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let text_args = [extension, json!("test.text"), json!({}), json!({}), json!(false)];
    let (source, target) = (dir.join("folder/b.txt"), dir.join("folder/y.txt"));
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &text_args, window, cx));
        drop(workbench.open_with_resolver(&Uri::file(&source.to_string_lossy()).to_json(), Some("test.text"), json!({ "pinned": true }), window, cx));
    });
    cx.run_until_parked();
    answer(next(&receiver, "$resolveCustomEditor"), Value::Null, cx);
    // The first webview loaded and sent what was posted before.
    workbench.update(cx, |workbench, _| workbench.webview_panels.panels[0].first_load_messages = None);
    std::fs::rename(&source, &target).unwrap();
    let pair = json!([{ "source": Uri::file(&source.to_string_lossy()).to_json(), "target": Uri::file(&target.to_string_lossy()).to_json() }]);
    workbench.update(cx, |workbench, cx| workbench.models_after_file_operation(2, &pair, cx));
    let handle = workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].handle.clone());
    let posted = workbench.update_in(cx, |workbench, window, cx| workbench.handle_webview_request("$postMessage", &[json!(handle), json!("{}")], window, cx));
    assert!(matches!(posted, Outcome::Ready(Ok(Value::Bool(true)))));
    crate::workbench::text_files::tests::remove_workspace_from_disk(&workbench, &dir, cx);
}

/// apiCommands.ts `vscode.openWith` passes its view column to `_workbench.openWith`, and editorResolverService.ts
/// opens the custom document in the group `findGroup` picks for it: a concrete column activates that group even
/// under `preserveFocus` (rscode#371); only Beside leaves the source group active (the next test).
#[gpui::test]
fn open_with_a_column_opens_a_custom_document_in_that_group(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("folder/b.txt"), true, window, cx));
    cx.run_until_parked();
    let args = vec![resource(&dir), json!(VIEW_TYPE), json!([1, { "preserveFocus": true }])];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openWith", args, window, cx)));
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        let groups = workbench.groups_in_grid_order();
        let schemes = |group| workbench.editors.group_tabs(group).0.iter().map(|editor| editor.document().scheme.clone()).collect::<Vec<_>>();
        assert_eq!(groups.len(), 2, "the second column is a new group");
        assert_eq!((schemes(groups[0]), schemes(groups[1])), (vec!["file".to_owned()], vec![WEBVIEW_PANEL_SCHEME.to_owned()]));
        assert_eq!(workbench.editors.id, groups[1], "a concrete column activates its group even under preserveFocus");
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// editorGroupFinder.ts `findGroup`: a Beside (SIDE_GROUP) open under `preserveFocus` leaves the source group
/// active, as LaTeX Workshop's PDF beside its source does (rscode#371).
#[gpui::test]
fn open_beside_with_preserve_focus_leaves_the_source_group_active(cx: &mut TestAppContext) {
    let dir = scratch();
    std::fs::write(dir.join("folder/b.txt"), "b").unwrap();
    let (workbench, _receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("folder/b.txt"), true, window, cx));
    cx.run_until_parked();
    let source = workbench.read_with(cx, |workbench, _| workbench.editors.id);
    let args = vec![resource(&dir), json!(VIEW_TYPE), json!([super::super::webview_panels::SIDE_GROUP, { "preserveFocus": true }])];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openWith", args, window, cx)));
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        let groups = workbench.groups_in_grid_order();
        let schemes = |group| workbench.editors.group_tabs(group).0.iter().map(|editor| editor.document().scheme.clone()).collect::<Vec<_>>();
        assert_eq!(groups.len(), 2, "Beside is a new group");
        assert_eq!((schemes(groups[0]), schemes(groups[1])), (vec!["file".to_owned()], vec![WEBVIEW_PANEL_SCHEME.to_owned()]));
        assert_eq!(workbench.editors.id, source, "preserveFocus beside leaves the source's group active");
    });
    let _ = std::fs::remove_dir_all(dir);
}

fn contribute_bin_editor(workbench: &mut Workbench, view_type: &str) {
    let editors = json!({ "contributes": { "customEditors": [
        { "viewType": view_type, "displayName": "Test Edit", "selector": [{ "filenamePattern": "*.bin" }] }
    ] } });
    workbench.extensions.push(exthost::scan::ScannedExtension { id: "port.test".into(), location: PathBuf::new(), description: editors.into() });
}

/// openDocumentLink.ts sends MODAL_GROUP with no options for a file link without a selection.
/// editorResolverService.ts moves a singleton custom document to the requested group.
#[gpui::test]
fn workbench_open_moves_a_custom_document_to_the_modal_group_unless_disabled(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    register_provider(&workbench, cx);
    workbench.update(cx, |workbench, _| contribute_bin_editor(workbench, VIEW_TYPE));
    let open_link = |mode: &str, cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.update_user_setting("workbench.editor.useModal", json!(mode));
            drop(workbench.execute_command("_workbench.open", vec![resource(&dir), json!([-4, null])], window, cx));
        });
        cx.run_until_parked();
    };
    open_link("off", cx);
    answer(next(&receiver, "$createCustomDocument"), json!({ "editable": true }), cx);
    answer(next(&receiver, "$resolveCustomEditor"), Value::Null, cx);
    let handle = workbench.read_with(cx, |workbench, _| {
        assert!(!workbench.modal_group_open());
        workbench.webview_panels.panels[0].handle.clone()
    });
    open_link("some", cx);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.webview_editor_group(&handle), Some((crate::editor::MODAL_GROUP, 0)));
        assert_eq!(workbench.webview_panels.panels.len(), 1);
        assert!(workbench.modal_group_open());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// mainThreadWindow.ts and externalUriOpenerService.ts forward openInModal to a contributed opener's targetUri.
/// A text-backed custom editor resolves in the modal column before the open completes.
#[gpui::test]
fn open_uri_waits_for_a_custom_text_editor_in_the_modal_group(cx: &mut TestAppContext) {
    let dir = scratch();
    let (workbench, receiver, cx) = open(cx, &dir);
    let extension = json!({ "id": "port.test", "location": { "scheme": "file", "path": "/ext" } });
    let args = [extension, json!("test.text"), json!({}), json!({ "supportsMove": false }), json!(false)];
    let uri = Uri::parse("https://example.com/").unwrap();
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        contribute_bin_editor(workbench, "test.text");
        drop(workbench.handle_custom_editors_request("$registerTextEditorProvider", &args, window, cx));
        drop(workbench.register_uri_opener(&[json!("test.opener"), json!(["https"]), json!({}), json!("Test")]));
        workbench.api_open_uri(&[uri.to_json(), json!("https://example.com/"), json!({ "allowContributedOpeners": "test.opener", "openInModal": true })], window, cx)
    });
    let crate::commands::Outcome::Pending(mut opened) = outcome else { panic!("$openUri waits for the opener") };
    cx.run_until_parked();
    answer(next(&receiver, "$activateByEvent"), Value::Null, cx);
    answer(next(&receiver, "$canOpenUri"), json!({ "priority": 2, "targetUri": resource(&dir) }), cx);
    let resolve = next(&receiver, "$resolveCustomEditor");
    assert_eq!(resolve.args[4], 1, "the modal follows the main group");
    assert_eq!(opened.try_recv(), Ok(None));
    answer(resolve, Value::Null, cx);
    assert_eq!(opened.try_recv(), Ok(Some(Ok(json!(true)))));
    workbench.read_with(cx, |workbench, _| {
        let tab = workbench.modal_active_editor().unwrap();
        assert_eq!(workbench.custom_editor_over(tab).unwrap().view_type, "test.text");
    });
    std::fs::remove_dir_all(dir).unwrap();
}
