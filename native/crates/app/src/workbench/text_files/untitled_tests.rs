//! untitledTextEditor.test.ts 'Untitled text editors' on the workbench's untitled models; the extension host's
//! messages stand in for the service and model events.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use exthost::scan::scan_extension;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

struct Untitled<'a> {
    dir: PathBuf,
    workbench: gpui::Entity<Workbench>,
    cx: &'a mut VisualTestContext,
    host: Receiver<HostMessage>,
}

/// A workbench knowing TypeScript and JavaScript over a temp folder whose user settings are `user_settings`.
fn untitled<'a>(name: &str, user_settings: &str, cx: &'a mut TestAppContext) -> Untitled<'a> {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let languages = ["typescript-basics", "javascript"].map(|name| scan_extension(&app_root.join("extensions").join(name), true).unwrap());
    let dir = std::env::temp_dir().join(format!("rscode-untitled-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("User")).unwrap();
    std::fs::write(dir.join("User/settings.json"), user_settings).unwrap();
    let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
    let (sender, host) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&languages), Arc::new(Mutex::new(settings)), HostSync::new(sender), cx);
        workbench.skip_dialogs = true;
        workbench
    });
    Untitled { dir, workbench, cx, host }
}

impl Untitled<'_> {
    fn run(&mut self, id: &str, args: Vec<Value>) {
        self.workbench.update_in(self.cx, |workbench, window, cx| drop(workbench.execute_command(id, args, window, cx)));
        self.cx.run_until_parked();
    }

    fn new_untitled_file(&mut self, language: Option<&str>) {
        let args = language.map(|language| vec![json!({ "languageId": language })]).unwrap_or_default();
        self.run("workbench.action.files.newUntitledFile", args);
    }

    fn host_request(&mut self, proxy: &'static str, method: &str, args: &[Value]) -> Value {
        self.workbench.update_in(self.cx, |workbench, window, cx| workbench.answer_host_request(proxy, method, args, window, cx)).unwrap()
    }

    /// `untitledTextEditorService.create({ initialValue })` as `$tryCreateDocument` asks for it.
    fn create(&mut self, options: Value) -> PathBuf {
        let uri = self.host_request("MainThreadDocuments", "$tryCreateDocument", &[options]);
        PathBuf::from(uri["path"].as_str().unwrap())
    }

    /// `create({ associatedResource })`: an untitled model for a file path.
    fn create_associated(&mut self, file: &str) -> PathBuf {
        let path = self.dir.join(file);
        self.host_request("MainThreadDocuments", "$tryOpenDocument", &[json!({ "scheme": "untitled", "path": path.to_string_lossy() })]);
        path
    }

    /// `textEditorModel.setValue`, as `modelService.updateModel` applies it.
    fn set_value(&mut self, path: &str, text: &str) {
        self.workbench.update(self.cx, |workbench, cx| workbench.update_model("untitled", Path::new(path), text, false, cx));
    }

    fn read<T>(&mut self, read: impl FnOnce(&Workbench) -> T) -> T {
        self.workbench.read_with(self.cx, |workbench, _| read(workbench))
    }

    fn exists(&mut self, path: &str) -> bool {
        self.read(|workbench| workbench.editors.model("untitled", Path::new(path)).is_some())
    }

    fn is_dirty(&mut self, path: impl AsRef<Path>) -> bool {
        self.read(|workbench| workbench.editors.model("untitled", path.as_ref()).unwrap().is_dirty())
    }

    fn dirty_count(&mut self) -> usize {
        self.read(|workbench| workbench.editors.all_editors().filter(|model| model.is_dirty()).count())
    }

    fn language(&mut self, path: &str) -> String {
        self.read(|workbench| workbench.editors.model("untitled", Path::new(path)).unwrap().document().language_id.clone())
    }

    fn name(&mut self, path: impl AsRef<Path>) -> String {
        self.read(|workbench| workbench.editor_name(workbench.editors.model("untitled", path.as_ref()).unwrap()))
    }

    fn explicit_language(&mut self, path: &str) -> bool {
        self.read(|workbench| workbench.text_files.preferred_languages.contains(&("untitled".to_string(), PathBuf::from(path))))
    }

    fn set_encoding(&mut self, path: &str, encoding: &str) {
        let uri = json!({ "scheme": "untitled", "path": path });
        self.workbench.update(self.cx, |workbench, cx| workbench.set_model_encoding(&uri, "untitled", Path::new(path), encoding, None, cx)).unwrap();
    }

    /// The methods of the host messages since the last call.
    fn host_messages(&mut self) -> Vec<&'static str> {
        self.host.try_iter().map(|message| message.method).collect()
    }

    fn count(&mut self, method: &str) -> usize {
        self.host_messages().iter().filter(|sent| **sent == method).count()
    }

    /// The tab labels the host got since the last call, each new one once (`onDidChangeLabel`).
    fn new_tab_labels(&mut self) -> Vec<String> {
        let mut labels: Vec<String> = Vec::new();
        for message in self.host.try_iter().filter(|message| message.method == "$acceptTabOperation" && message.args[0]["kind"] == 2) {
            let label = message.args[0]["tabDto"]["label"].as_str().unwrap().to_string();
            if labels.last() != Some(&label) {
                labels.push(label);
            }
        }
        labels
    }
}

impl Drop for Untitled<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// editorGroupView.ts doHandleCloseConfirmation: a cancelled or failed Save As vetoes the close.
#[gpui::test]
fn a_close_waits_for_save_as_to_succeed(cx: &mut TestAppContext) {
    let mut s = untitled("close-waits-for-save-as", r#"{ "window.dialogStyle": "custom" }"#, cx);
    s.workbench.update(s.cx, |w, _| w.skip_dialogs = false);
    s.new_untitled_file(None);
    s.new_untitled_file(None);
    s.set_value("Untitled-2", "draft");
    let target = s.dir.join("saved.txt");
    let directory = s.dir.join("User");
    for destination in [None, Some(directory)] {
        close_save_as(&mut s, destination);
        assert!(s.read(|w| w.editors.active().is_some_and(|e| e.is_dirty() && e.document().lines[0] == "draft")));
        assert!(!target.exists());
    }
    close_save_as(&mut s, Some(target.clone()));
    assert_eq!(std::fs::read(target).unwrap(), b"draft");
    assert!(s.read(|w| w.editors.editors.len() == 1 && w.editors.editors[0].document().path == Path::new("Untitled-1")));

    let associated = s.dir.join("appeared.txt");
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.api_open_editor(&[json!({ "scheme": "untitled", "path": associated.to_string_lossy() })], window, cx).unwrap();
        w.readonly_overrides.insert(("file".into(), associated.clone()), true);
    });
    s.run("workbench.action.closeActiveEditor", vec![]);
    s.workbench.update(s.cx, |w, cx| w.close_custom_dialog(0, cx)); // Save
    s.cx.run_until_parked();
    assert!(s.read(|w| w.dialogs.iter().any(|dialog| dialog.dialog.message.contains("marked as read-only"))));
    std::fs::write(&associated, "appeared while confirming").unwrap();
    s.workbench.update(s.cx, |w, cx| w.close_custom_dialog(0, cx)); // Save Anyway cannot approve replacing this new file.
    s.cx.run_until_parked();
    assert_eq!(std::fs::read(&associated).unwrap(), b"appeared while confirming");
    assert!(s.is_dirty(&associated));
}

/// A code action provider whose reply the test holds, so a save participant stays pending.
fn hold_code_actions(s: &mut Untitled<'_>) {
    s.workbench.update(s.cx, |w, _| w.language_features.register("$registerCodeActionSupport", vec![json!(7), json!("*"), json!({ "providedKinds": ["source.organizeImports"] }), json!("test"), json!("test.ext"), json!(true)]));
}

fn answer_code_actions(s: &mut Untitled<'_>) {
    let request = s.host.try_iter().find(|m| m.method == "$provideCodeActions").expect("the save participant asks");
    request.reply.unwrap().send(Ok(json!({ "actions": [] }))).unwrap();
    s.cx.run_until_parked();
}

/// A second Save As to a destination whose first Save As still waits on a participant stages
/// nothing and answers false: the first writes its own draft, the second source stays dirty
/// and can save once the first lands.
#[gpui::test]
fn a_second_save_as_to_a_pending_destination_does_not_stage(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-pending-destination", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    hold_code_actions(&mut s);
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "first");
    s.new_untitled_file(None);
    s.set_value("Untitled-2", "second");
    let target = s.dir.join("saved.txt");
    let mut first = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(!target.exists(), "the participant still waits");
    let mut second = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-2"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(second.try_recv(), Ok(Some(false))));
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines[0].clone()), "first", "the second draft did not stage over the first");
    assert!(s.is_dirty("Untitled-2"));
    answer_code_actions(&mut s);
    assert!(matches!(first.try_recv(), Ok(Some(true))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "first");
    assert!(!s.exists("Untitled-1") && s.is_dirty("Untitled-2"));
    let mut second = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-2"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    answer_code_actions(&mut s);
    assert!(matches!(second.try_recv(), Ok(Some(true))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "second");
}

/// The source draft is replaced by a successor at the same name and version while the Save As
/// participant waits: the save answers false, writes nothing and leaves the successor dirty.
#[gpui::test]
fn save_as_does_not_clear_a_successor_draft(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-successor", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    hold_code_actions(&mut s);
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let version = s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).unwrap().text_model().version_id);
    let target = s.dir.join("saved.txt");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    s.workbench.update(s.cx, |w, cx| {
        let index = w.editors.editors.iter().position(|editor| editor.document().is("untitled", Path::new("Untitled-1"))).expect("the draft tab");
        w.editors.close(index);
        w.editors.models.retain(|model| !model.document().is("untitled", Path::new("Untitled-1")));
        let document = crate::editor::TextDocument::untitled(Path::new("Untitled-1"), "", None, &w.languages, &w.settings.lock().unwrap());
        w.editors.open_model(document);
        w.update_model("untitled", Path::new("Untitled-1"), "draft", false, cx);
        assert_eq!(w.editors.model("untitled", Path::new("Untitled-1")).unwrap().text_model().version_id, version, "same name, same version");
    });
    answer_code_actions(&mut s);
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert!(!target.exists());
    assert!(s.exists("Untitled-1") && s.is_dirty("Untitled-1"));
    assert_eq!(s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().lines[0].clone()), "draft");
}

/// The source indentation changes while the Save As participant waits:
/// indentation does not advance the version, but it is not in the staged
/// write, so the save answers false and keeps the source and its setting.
#[gpui::test]
fn save_as_keeps_a_source_whose_indentation_changed_while_it_waited(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-source-indentation", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    hold_code_actions(&mut s);
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let target = s.dir.join("saved.txt");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    let staged_tab_size = s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().indentation.tab_size);
    s.workbench.update(s.cx, |w, _| {
        let model = w.editors.model_mut("untitled", Path::new("Untitled-1")).unwrap();
        let indentation = model.document().indentation;
        model.set_indentation(crate::editor::Indentation { tab_size: indentation.tab_size + 1, ..indentation });
    });
    answer_code_actions(&mut s);
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert!(!target.exists(), "nothing was written");
    assert!(s.exists("Untitled-1") && s.is_dirty("Untitled-1"), "the source draft stays");
    let tab_size = s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().indentation.tab_size);
    assert_eq!(tab_size, staged_tab_size + 1, "the newer indentation stays on the source");
}

/// The source cannot be read back after the destination was written: the
/// save answers false, the user is notified, and the dirty source keeps
/// its tab instead of being replaced away unnoticed.
#[gpui::test]
fn save_as_keeps_the_source_tab_when_it_cannot_be_read_back(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-source-unreadable", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    hold_code_actions(&mut s);
    let (source, target) = (s.dir.join("a.txt"), s.dir.join("b.txt"));
    std::fs::write(&source, "old\n").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.open_file(source.clone(), true, window, cx);
        w.update_model("file", &source, "draft\n", false, cx);
    });
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("file", &source, target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    std::fs::remove_file(&source).unwrap();
    std::fs::create_dir(&source).unwrap();
    answer_code_actions(&mut s);
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft\n", "the destination was written");
    s.read(|w| {
        let model = w.editors.model("file", &source).unwrap();
        assert!(model.is_dirty(), "the source copy stays dirty");
        assert_eq!(model.document().lines[0], "draft");
        assert!(w.editors.editors.iter().any(|editor| editor.document().is("file", &source)), "the source tab stays");
        assert!(!w.notifications.model.items.is_empty(), "the user is notified");
    });
}

/// The destination buffer is edited independently while the Save As participant waits: the
/// save answers false and writes nothing, instead of adopting the independent edit as the
/// participant's own, writing it and clearing the source draft.
#[gpui::test]
fn save_as_does_not_adopt_an_independent_destination_edit(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-destination-edit", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    hold_code_actions(&mut s);
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let target = s.dir.join("saved.txt");
    std::fs::write(&target, "old\n").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines[0].clone()), "draft", "the draft is staged");
    s.workbench.update(s.cx, |w, cx| w.update_model("file", &target, "independent", false, cx));
    answer_code_actions(&mut s);
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old\n", "nothing was written");
    assert!(s.exists("Untitled-1") && s.is_dirty("Untitled-1"), "the source draft stays");
    s.read(|w| {
        let destination = w.editors.model("file", &target).unwrap();
        assert!(destination.is_dirty());
        assert_eq!(destination.document().lines[0], "independent", "the independent edit stays in its buffer");
    });
}

/// A configured on-save action with a command is refused on the staged path: the
/// destination buffer goes back to what it held before staging, not the source text.
#[gpui::test]
fn a_refused_save_as_action_restores_the_destination_buffer(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-refused-action", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" }, "editor.detectIndentation": false, "[typescript]": { "editor.tabSize": 2 }, "[plaintext]": { "editor.tabSize": 4 } }"#, cx);
    hold_code_actions(&mut s);
    let (source, target) = (s.dir.join("a.ts"), s.dir.join("b.txt"));
    std::fs::write(&source, "source\n").unwrap();
    std::fs::write(&target, "old\n").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.open_file(target.clone(), true, window, cx);
        w.update_model("file", &target, "prior edit\n", false, cx);
        w.open_file(source.clone(), true, window, cx);
        w.update_model("file", &source, "changed source\n", false, cx);
    });
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("file", &source, target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines[0].clone()), "changed source", "the source is staged");
    let staged_tab_size = s.read(|w| w.editors.model("file", &target).unwrap().document().indentation.tab_size);
    s.workbench.update(s.cx, |w, _| {
        let model = w.editors.model_mut("file", &target).unwrap();
        let indentation = model.document().indentation;
        model.set_indentation(crate::editor::Indentation { tab_size: indentation.tab_size + 1, ..indentation });
    });
    let request = s.host.try_iter().find(|m| m.method == "$provideCodeActions").expect("the save participant asks");
    request.reply.unwrap().send(Ok(json!({ "actions": [{ "title": "Organize", "kind": "source.organizeImports", "command": { "id": "test.organize", "title": "Organize" } }] }))).unwrap();
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old\n", "nothing was written");
    s.read(|w| {
        let destination = w.editors.model("file", &target).unwrap();
        assert!(destination.is_dirty(), "the prior destination edit stays dirty");
        assert_eq!(destination.document().lines[0], "prior edit");
        assert_eq!(destination.document().indentation.tab_size, staged_tab_size + 1, "the indentation changed during the wait stays");
        assert!(w.editors.model("file", &source).unwrap().is_dirty(), "the source stays dirty");
    });
}

/// The Save As write fails after the clean destination was staged: rollback
/// restores the prior text dirty, since the failed write may have truncated
/// the file and the restored text may no longer match disk.
#[gpui::test]
fn a_failed_save_as_write_restores_the_destination_dirty(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-failed-write", "{}", cx);
    let target = s.dir.join("b.txt");
    std::fs::write(&target, "old\n").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    s.cx.run_until_parked();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft\n");
    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))), "the write to a directory fails");
    s.read(|w| {
        let destination = w.editors.model("file", &target).unwrap();
        assert_eq!(destination.document().lines[0], "old", "the prior text is restored");
        assert!(destination.is_dirty(), "the restored destination stays dirty after the failed write");
    });
    assert!(s.exists("Untitled-1") && s.is_dirty("Untitled-1"), "the source draft stays");
}

/// A window-change save owed by a Save As destination survives a later focus change
/// away from it, and the refused Save As release saves the restored destination edit.
#[gpui::test]
fn a_refused_save_as_release_saves_the_owed_window_change(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-refused-window-change", r#"{ "editor.codeActionsOnSave": { "source.organizeImports": "explicit" }, "files.autoSave": "onWindowChange" }"#, cx);
    hold_code_actions(&mut s);
    let (target, other) = (s.dir.join("b.txt"), s.dir.join("c.txt"));
    std::fs::write(&target, "old\n").unwrap();
    std::fs::write(&other, "other\n").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.open_file(target.clone(), true, window, cx);
        w.update_model("file", &target, "prior edit\n", false, cx);
    });
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft\n");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    s.workbench.update(s.cx, |w, cx| w.window_lost_focus_auto_save(cx));
    // Separate updates with a render between: the destination becomes the
    // active editor first, so switching away really queues the focus change
    // that must not overwrite the owed window change.
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    s.cx.run_until_parked();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(other.clone(), true, window, cx));
    s.cx.run_until_parked();
    let request = s.host.try_iter().find(|m| m.method == "$provideCodeActions").expect("the save participant asks");
    request.reply.unwrap().send(Ok(json!({ "actions": [{ "title": "Organize", "kind": "source.organizeImports", "command": { "id": "test.organize", "title": "Organize" } }] }))).unwrap();
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "prior edit\n", "the owed window-change save lands on release");
    assert!(!s.read(|w| w.editors.model("file", &target).unwrap().is_dirty()), "the restored destination edit is saved");
}

/// The source draft changes while the formatter waits: the Save As is rejected before the
/// AfterFormat participants edit the destination, so the staged buffer is left as staged.
#[gpui::test]
fn save_as_rejects_a_stale_source_before_after_format_participants(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-stale-source-format", r#"{ "editor.formatOnSave": true, "files.insertFinalNewline": true }"#, cx);
    s.workbench.update(s.cx, |w, _| w.language_features.register("$registerDocumentFormattingSupport", vec![json!(9), json!("*"), json!({ "value": "test.ext" }), json!("Formatter")]));
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let target = s.dir.join("saved.txt");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    let formatter = s.host.try_iter().find(|m| m.method == "$provideDocumentFormattingEdits").expect("the write waits for formatting");
    s.set_value("Untitled-1", "changed");
    formatter.reply.unwrap().send(Ok(json!([]))).unwrap();
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert!(!target.exists(), "nothing was written");
    assert!(s.exists("Untitled-1") && s.is_dirty("Untitled-1"), "the source draft stays");
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines.clone()), vec![String::new()], "the refused staging restores the empty prior buffer");
}

/// Save As of a draft whose tab is in another group replaces that tab in its own group; the
/// active group keeps its tabs.
#[gpui::test]
fn save_as_replaces_the_source_tab_in_its_own_group(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-other-group", r#"{ "workbench.editor.closeEmptyGroups": false }"#, cx);
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    s.run("workbench.action.moveEditorToNextGroup", vec![]);
    s.run("workbench.action.focusPreviousGroup", vec![]);
    let (active, other) = s.read(|w| (w.editors.id, w.groups_in_grid_order().into_iter().find(|&group| group != w.editors.id).expect("the draft's group")));
    assert!(s.read(|w| w.editors.group_tabs(other).0.iter().any(|editor| editor.document().is("untitled", Path::new("Untitled-1")))));
    let target = s.dir.join("saved.txt");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(true))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft");
    s.read(|w| {
        assert_eq!(w.editors.id, active);
        assert!(w.editors.group_tabs(active).0.is_empty(), "the active group gained no tab");
        let tabs = w.editors.group_tabs(other).0;
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].document().is("file", &target), "the target took the draft's place in its group");
    });
    assert!(!s.exists("Untitled-1"));
}

fn close_save_as(s: &mut Untitled<'_>, destination: Option<PathBuf>) {
    s.run("workbench.action.closeActiveEditor", vec![]);
    s.workbench.update(s.cx, |w, cx| w.close_custom_dialog(0, cx)); // Save
    s.cx.run_until_parked();
    s.cx.simulate_new_path_selection(|_| destination.clone());
    s.cx.run_until_parked();
}

#[gpui::test]
fn close_save_as_preserves_a_dirty_hard_link_destination(cx: &mut TestAppContext) {
    let mut s = untitled("close-save-hard-link", r#"{ "window.dialogStyle": "custom" }"#, cx);
    let target = s.dir.join("original.txt");
    let alias = s.dir.join("alias.txt");
    std::fs::write(&target, "original").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.skip_dialogs = false;
        w.open_file(target.clone(), true, window, cx);
        w.update_model("file", &target, "unsaved changes", false, cx);
    });
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    close_save_as(&mut s, Some(alias));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
    assert!(s.is_dirty("Untitled-1"));
}

#[gpui::test]
fn close_save_as_checks_target_and_waits_for_the_standard_participants(cx: &mut TestAppContext) {
    let mut s = untitled("close-save-participants", r#"{ "window.dialogStyle": "custom", "workbench.editor.closeEmptyGroups": false, "editor.formatOnSave": true, "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
    let target = s.dir.join("existing.txt");
    std::fs::write(&target, "old").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.open_file(target.clone(), true, window, cx);
        w.skip_dialogs = false;
        w.language_features.register("$registerCodeActionSupport", vec![json!(7), json!("*"), json!({ "providedKinds": ["source.organizeImports"] }), json!("test"), json!("test.ext"), json!(true)]);
        let register = exthost::session::ForwardedRequest { req: 1, proxy: "MainThreadCommands", method: "$registerCommand".into(), args: vec![json!("test.unrelatedCommand")] };
        drop(w.handle_host_request(register, window, cx));
    });
    crate::workbench::editor_groups::tests::move_active_editor_to_another_group(&s.workbench, s.cx);
    s.set_value("Untitled-1", "draft");
    s.new_untitled_file(None);
    s.workbench.update(s.cx, |w, cx| { w.editors.activate(0); w.editors_changed(cx); });
    let (origin, tab, other) = s.read(|w| {
        let active = w.editors.active().expect("draft tab");
        assert!(active.is_dirty() && active.document().is("untitled", Path::new("Untitled-1")));
        (w.editors.id, active.model_id, w.groups_in_grid_order().into_iter().find(|&group| group != w.editors.id).unwrap())
    });
    let mut pending = s.workbench.update(s.cx, |w, cx| w.save_model_with("file".into(), target.clone(), crate::workbench::auto_save::SaveReason::Explicit, super::SaveOptions { force: true, ..Default::default() }, cx));
    s.cx.run_until_parked();
    let provider = |s: &Untitled<'_>| s.host.try_iter().find(|m| m.method == "$provideCodeActions" && m.args[3]["only"] == "source.organizeImports").expect("save should request the standard source action");
    let ordinary = provider(&s);
    s.workbench.update_in(s.cx, |w, window, cx| w.focus_group(other, window, cx));
    s.run("workbench.action.closeActiveEditor", vec![]);
    assert!(s.read(|w| w.editors.model("file", &target).is_none()), "only the in-flight save reserves the file");
    s.workbench.update_in(s.cx, |w, window, cx| w.focus_group(origin, window, cx));
    close_save_as(&mut s, Some(target.clone()));
    assert!(s.is_dirty("Untitled-1"), "a pending target save must not consume the draft");
    assert!(!s.host.try_iter().any(|m| m.method == "$provideCodeActions" && m.args[3]["only"] == "source.organizeImports"));
    ordinary.reply.unwrap().send(Ok(json!({ "actions": [] }))).unwrap();
    s.cx.run_until_parked();
    assert!(matches!(pending.try_recv(), Ok(Some(false))));
    s.workbench.update_in(s.cx, |w, window, cx| {
        w.focus_group(other, window, cx);
        w.open_file(target.clone(), true, window, cx);
        w.focus_group(origin, window, cx);
    });
    close_save_as(&mut s, Some(target.clone()));
    assert!(s.is_dirty("Untitled-1"), "a clean but open target is not overwritten by closing");

    s.workbench.update(s.cx, |w, cx| w.update_model("file", &target, "unsaved target", false, cx));
    close_save_as(&mut s, Some(target.clone()));
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert!(s.is_dirty("Untitled-1"));
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines[0].clone()), "unsaved target");

    let saved = s.dir.join("saved.txt");
    let edit = |uri: &Value, text, column| json!({ "edits": [{ "resource": uri, "textEdit": { "range": { "startLineNumber": 1, "startColumn": column, "endLineNumber": 1, "endColumn": column }, "text": text } }] });
    close_save_as(&mut s, Some(saved.clone()));
    let action = provider(&s);
    action.reply.unwrap().send(Ok(json!({ "cacheId": 1, "actions": [
        { "title": "First", "kind": "source.organizeImports", "edit": edit(&action.args[1], "!", 6) },
        { "title": "Second", "kind": "source.organizeImports", "cacheId": [1, 1] }
    ] }))).unwrap();
    s.cx.run_until_parked();
    let resolve = s.host.try_iter().find(|m| m.method == "$resolveCodeAction").expect("resolve second action");
    resolve.reply.unwrap().send(Ok(json!({ "command": { "id": "test.unrelatedCommand" } }))).unwrap();
    s.cx.run_until_parked();
    assert!(!s.host.try_iter().any(|m| m.method == "$executeContributedCommand"));
    assert!(!saved.exists() && s.is_dirty("Untitled-1"));

    close_save_as(&mut s, Some(saved.clone()));
    let late = provider(&s);
    s.set_value("Untitled-1", "new draft");
    late.reply.unwrap().send(Ok(json!({ "actions": [{ "title": "Late", "kind": "source.organizeImports", "edit": edit(&late.args[1], "late ", 1) }] }))).unwrap();
    s.cx.run_until_parked();
    assert!(!saved.exists());
    assert_eq!(s.read(|w| w.editors.active().unwrap().document().lines[0].clone()), "new draft");

    let opened = s.dir.join("opened-while-saving.txt");
    std::fs::write(&opened, "old").unwrap();
    close_save_as(&mut s, Some(opened.clone()));
    let waiting = provider(&s);
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(opened.clone(), true, window, cx));
    waiting.reply.unwrap().send(Ok(json!({ "actions": [] }))).unwrap();
    s.cx.run_until_parked();
    assert_eq!(std::fs::read(opened).unwrap(), b"old");
    assert!(s.is_dirty("Untitled-1"));
    s.workbench.update(s.cx, |w, cx| { w.editors.activate(0); w.editors_changed(cx); });

    s.workbench.update(s.cx, |w, _| w.language_features.register("$registerDocumentFormattingSupport", vec![json!(9), json!("*"), json!({ "value": "test.ext" }), json!("Formatter")]));
    close_save_as(&mut s, Some(saved.clone()));
    let action = provider(&s);
    assert_eq!(action.args[1]["scheme"], "untitled", "close prepares the draft, not a staged destination");
    assert!(!saved.exists());
    assert!(s.is_dirty("Untitled-1"), "close must await the participant");
    action.reply.unwrap().send(Ok(json!({ "actions": [
        { "title": "First", "kind": "source.organizeImports", "edit": edit(&action.args[1], "!", 10) },
        { "title": "Second", "kind": "source.organizeImports", "edit": edit(&action.args[1], "ordered ", 1) }
    ] }))).unwrap();
    s.cx.run_until_parked();
    assert!(!saved.exists());
    let formatter = s.host.try_iter().find(|m| m.method == "$provideDocumentFormattingEdits").expect("the write waits for formatting");
    s.workbench.update_in(s.cx, |w, window, cx| w.focus_group(other, window, cx));
    s.host_messages();
    formatter.reply.unwrap().send(Ok(json!([edit(&formatter.args[1], "formatted ", 1)["edits"][0]["textEdit"]]))).unwrap();
    s.cx.run_until_parked();
    assert_eq!(std::fs::read(saved).unwrap(), b"formatted ordered new draft!");
    assert!(s.read(|w| w.editors.id == other && w.editors.active().unwrap().document().is("file", &target) && w.close_tab_index(origin, tab).is_none() && w.editors.group_tabs(origin).0.len() == 2));
    let actual = s.read(|w| crate::host_sync::snapshot_id(w.editors.active().unwrap()));
    assert!(!s.host.try_iter().any(|m| (m.method == "$acceptDocumentsAndEditorsDelta" && m.args[0].get("newActiveEditor").is_some_and(|id| id.as_str() != Some(actual.as_str())))
        || (m.method == "$acceptEditorTabModel" && m.args[0].as_array().into_iter().flatten().any(|group| group["groupId"] == origin && group["isActive"] == true))),
        "removing the draft may resend the real active editor, never the temporary group");
}

#[gpui::test]
fn revert_and_close_discards_only_the_active_editor_without_a_prompt(cx: &mut TestAppContext) {
    let mut untitled = untitled("revert-and-close", "{}", cx);
    untitled.workbench.update(untitled.cx, |workbench, _| workbench.skip_dialogs = false);
    untitled.new_untitled_file(None);
    untitled.set_value("Untitled-1", "keep");
    untitled.new_untitled_file(None);
    untitled.set_value("Untitled-2", "discard");
    untitled.run("workbench.action.revertAndCloseActiveEditor", Vec::new());
    assert!(!untitled.exists("Untitled-2"));
    assert!(untitled.is_dirty("Untitled-1"));
    untitled.run("workbench.action.revertAndCloseActiveEditor", Vec::new());
    assert_eq!(untitled.dirty_count(), 0);
    untitled.run("workbench.action.revertAndCloseActiveEditor", Vec::new());
    assert!(untitled.read(|workbench| workbench.editors.active_index().is_none()));
}

#[gpui::test]
fn new_untitled_models_are_clean_until_edited_and_a_revert_disposes_them(cx: &mut TestAppContext) {
    let mut untitled = untitled("basics", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.new_untitled_file(None);
    assert!(untitled.exists("Untitled-1") && untitled.exists("Untitled-2"));
    assert!(untitled.read(|workbench| workbench.editors.model("file", Path::new("testing")).is_none()));
    assert!(untitled.read(|workbench| !workbench.editors.model("untitled", Path::new("Untitled-1")).unwrap().text_model().associated_file));
    assert!(!untitled.is_dirty("Untitled-2"));
    untitled.host_messages();
    untitled.set_value("Untitled-2", "foo bar");
    assert!(untitled.is_dirty("Untitled-2"));
    assert!(untitled.host_messages().contains(&"$acceptDirtyStateChanged"));
    assert_eq!(untitled.dirty_count(), 1);
    untitled.run("workbench.action.files.revert", Vec::new());
    assert!(!untitled.exists("Untitled-2"), "the revert disposed the dirty model");
    assert_eq!(untitled.dirty_count(), 0);
    untitled.run("workbench.action.files.revert", Vec::new());
    assert!(!untitled.exists("Untitled-1"), "the revert disposed the clean model");
}

#[gpui::test]
fn an_untitled_model_with_an_associated_file_is_dirty_from_the_start(cx: &mut TestAppContext) {
    let mut untitled = untitled("associated-dirty", "{}", cx);
    let path = untitled.create_associated("file.txt");
    assert!(untitled.read(|workbench| workbench.editors.model("untitled", &path).unwrap().text_model().associated_file));
    assert!(untitled.is_dirty(&path));
    assert!(untitled.host_messages().contains(&"$acceptDirtyStateChanged"));
}

#[gpui::test]
fn create_options_set_the_initial_value_resource_and_associated_file(cx: &mut TestAppContext) {
    let mut untitled = untitled("create-options", "{}", cx);
    let first = untitled.create(json!({}));
    let first = first.to_str().unwrap().to_string();
    untitled.set_value(&first, "foo bar");
    assert!(untitled.is_dirty(&first));
    untitled.set_value(&first, "");
    assert!(!untitled.is_dirty(&first));
    let second = untitled.create(json!({ "content": "Hello World" }));
    assert_eq!(untitled.read(|workbench| workbench.editors.model("untitled", &second).unwrap().document().lines.clone()), ["Hello World"]);
    let models = untitled.read(|workbench| workbench.editors.models.len());
    let uri = untitled.host_request("MainThreadDocuments", "$tryOpenDocument", &[json!({ "scheme": "untitled", "path": first })]);
    assert_eq!((uri["path"].as_str(), untitled.read(|workbench| workbench.editors.models.len())), (Some(first.as_str()), models), "an existing untitled resource gives its model");
    let associated = untitled.create_associated("file44.txt");
    assert!(untitled.read(|workbench| workbench.editors.model("untitled", &associated).unwrap().text_model().associated_file));
    assert!(untitled.is_dirty(&associated));
}

#[gpui::test]
fn an_untitled_model_with_an_associated_file_stays_dirty_when_emptied(cx: &mut TestAppContext) {
    let mut untitled = untitled("associated-emptied", "{}", cx);
    let path = untitled.create_associated("file.txt");
    let path = path.to_str().unwrap().to_string();
    untitled.set_value(&path, "foo bar");
    assert!(untitled.is_dirty(&path));
    untitled.set_value(&path, "");
    assert!(untitled.is_dirty(&path));
}

#[gpui::test]
fn an_untitled_model_with_an_initial_value_is_dirty(cx: &mut TestAppContext) {
    let mut untitled = untitled("initial-value", "{}", cx);
    let path = untitled.create(json!({ "content": "Hello World" }));
    assert!(untitled.is_dirty(&path));
}

#[gpui::test]
fn new_untitled_models_take_the_files_default_language(cx: &mut TestAppContext) {
    let mut untitled = untitled("default-language", r#"{ "files.defaultLanguage": "javascript" }"#, cx);
    untitled.new_untitled_file(None);
    assert_eq!(untitled.language("Untitled-1"), "javascript");
    let created = untitled.create(json!({}));
    assert_eq!(untitled.language(created.to_str().unwrap()), "javascript", "$tryCreateDocument goes through the same service");
    let associated = untitled.create_associated("file.foo");
    assert_eq!(untitled.language(associated.to_str().unwrap()), "plaintext", "an associated file keeps the language of its path");
}

#[gpui::test]
fn the_files_default_language_active_editor_language_takes_the_active_editors_language(cx: &mut TestAppContext) {
    let mut untitled = untitled("active-editor-language", r#"{ "files.defaultLanguage": "${activeEditorLanguage}" }"#, cx);
    untitled.new_untitled_file(Some("typescript"));
    untitled.new_untitled_file(None);
    assert_eq!(untitled.language("Untitled-2"), "typescript");
}

#[gpui::test]
fn a_language_given_on_create_wins_over_the_files_default_language(cx: &mut TestAppContext) {
    let mut untitled = untitled("language-over-default", r#"{ "files.defaultLanguage": "javascript" }"#, cx);
    untitled.new_untitled_file(Some("typescript"));
    assert_eq!(untitled.language("Untitled-1"), "typescript");
}

#[gpui::test]
fn a_picked_language_is_remembered_as_set_explicitly(cx: &mut TestAppContext) {
    let mut untitled = untitled("explicit-language", "{}", cx);
    untitled.new_untitled_file(None);
    assert!(!untitled.explicit_language("Untitled-1"));
    untitled.workbench.update(untitled.cx, |workbench, cx| workbench.set_active_language("plaintext", cx));
    assert!(untitled.explicit_language("Untitled-1"));
    assert_eq!(untitled.language("Untitled-1"), "plaintext");
}

#[gpui::test]
fn a_language_set_by_an_extension_is_remembered_as_set_explicitly(cx: &mut TestAppContext) {
    // #159202: a language set on the model, not through the input, counts as explicit too.
    let mut untitled = untitled("extension-language", "{}", cx);
    untitled.new_untitled_file(None);
    assert!(!untitled.explicit_language("Untitled-1"));
    untitled.host_request("MainThreadLanguages", "$changeLanguage", &[json!({ "scheme": "untitled", "path": "Untitled-1" }), json!("typescript")]);
    assert!(untitled.explicit_language("Untitled-1"));
    assert_eq!(untitled.language("Untitled-1"), "typescript");
}

#[gpui::test]
fn closing_a_clean_untitled_editor_disposes_its_model(cx: &mut TestAppContext) {
    let mut untitled = untitled("will-dispose", "{}", cx);
    untitled.new_untitled_file(None);
    assert!(untitled.exists("Untitled-1"));
    untitled.run("workbench.action.closeActiveEditor", Vec::new());
    assert!(!untitled.exists("Untitled-1"));
}

#[gpui::test]
fn every_set_value_of_an_untitled_model_is_a_content_change(cx: &mut TestAppContext) {
    let mut untitled = untitled("content", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.host_messages();
    for value in ["foo", "bar", "", "foo"] {
        untitled.set_value("Untitled-1", value);
    }
    assert_eq!(untitled.count("$acceptModelChanged"), 4);
}

#[gpui::test]
fn the_name_of_an_untitled_model_follows_its_first_line(cx: &mut TestAppContext) {
    let mut untitled = untitled("name", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.host_messages();
    let mut renames = Vec::new();
    let cases = [
        ("foo", "foo"),
        ("bar", "bar"),
        ("", "Untitled-1"),
        ("        ", "Untitled-1"),
        ("([]}", "Untitled-1"),
        ("([]}hello   ", "([]}hello"),
        ("12345678901234567890123456789012345678901234567890", "1234567890123456789012345678901234567890"),
        ("123456789012345678901234567890123456789\u{1F31E}", "123456789012345678901234567890123456789"),
        ("hello\u{202E}world", "helloworld"),
    ];
    for (value, name) in cases {
        untitled.set_value("Untitled-1", value);
        assert_eq!(untitled.name("Untitled-1"), name, "{value:?}");
        for label in untitled.new_tab_labels() {
            if renames.last() != Some(&label) {
                renames.push(label);
            }
        }
    }
    assert_eq!(renames.len(), 7, "{renames:?}");
    untitled.set_value("Untitled-1", "Hello\nWorld");
    assert_eq!(untitled.new_tab_labels(), ["Hello"]);
    untitled.set_value("Untitled-1", "Hello\nWhelloorld");
    assert!(untitled.new_tab_labels().is_empty(), "the change was not on the first line");
    let with_contents = untitled.create(json!({ "content": "Foo" }));
    assert_eq!(untitled.name(&with_contents), "Foo");
}

#[gpui::test]
fn an_untitled_model_tells_the_host_its_dirty_state_once(cx: &mut TestAppContext) {
    let mut untitled = untitled("dirty", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.host_messages();
    untitled.set_value("Untitled-1", "foo");
    assert_eq!(untitled.count("$acceptDirtyStateChanged"), 1);
    untitled.set_value("Untitled-1", "bar");
    assert_eq!(untitled.count("$acceptDirtyStateChanged"), 0, "another change does not fire");
}

#[gpui::test]
fn setting_the_same_encoding_again_changes_nothing(cx: &mut TestAppContext) {
    let mut untitled = untitled("model-encoding", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.host_messages();
    untitled.set_encoding("Untitled-1", "utf16le");
    assert_eq!(untitled.count("$acceptEncodingChanged"), 1);
    untitled.set_encoding("Untitled-1", "utf16le");
    assert_eq!(untitled.count("$acceptEncodingChanged"), 0);
}

#[gpui::test]
fn a_dirty_untitled_model_is_kept_until_it_is_clean(cx: &mut TestAppContext) {
    let mut untitled = untitled("can-dispose", "{}", cx);
    untitled.new_untitled_file(None);
    untitled.set_value("Untitled-1", "foo");
    untitled.workbench.update(untitled.cx, |workbench, _| {
        workbench.editors.close(0);
        workbench.editors.release_models(Instant::now());
    });
    assert!(untitled.exists("Untitled-1"), "canDispose waits while the model is dirty");
    untitled.set_value("Untitled-1", "");
    untitled.workbench.update(untitled.cx, |workbench, _| workbench.editors.release_models(Instant::now()));
    assert!(!untitled.exists("Untitled-1"));
}

/// textFileService.ts `saveAs`: an untitled model's associated file that is read-only and exists asks
/// `confirmMakeWriteable`, then `confirmOverwrite`, through `dialogService.confirm`, which `window.dialogStyle: custom`
/// shows as the workbench's custom dialog with the warning codicon.
#[gpui::test]
fn save_as_confirmations_follow_the_dialog_style(cx: &mut TestAppContext) {
    let mut untitled = untitled("save-as-dialog-style", r#"{ "window.dialogStyle": "custom" }"#, cx);
    let path = untitled.create_associated("file.txt");
    std::fs::write(&path, "old").unwrap();
    untitled.workbench.update(untitled.cx, |workbench, _| {
        workbench.skip_dialogs = false;
        workbench.readonly_overrides.insert(("file".into(), path.clone()), true);
    });
    let mut saved = untitled.workbench.update(untitled.cx, |workbench, cx| workbench.save_as_to("untitled".into(), path.clone(), path.clone(), super::SaveOptions::default(), cx));
    untitled.cx.run_until_parked();
    let shown = |untitled: &mut Untitled| untitled.read(|workbench| workbench.dialogs.iter().map(|shown| (shown.dialog.icon, shown.dialog.message.clone())).collect::<Vec<_>>());
    assert_eq!(shown(&mut untitled), [("warning", "'file.txt' is marked as read-only. Do you want to save anyway?".to_owned())]);
    untitled.workbench.update(untitled.cx, |workbench, cx| workbench.close_custom_dialog(0, cx));
    untitled.cx.run_until_parked();
    assert_eq!(shown(&mut untitled), [("warning", "'file.txt' already exists. Do you want to replace it?".to_owned())]);
    untitled.workbench.update(untitled.cx, |workbench, cx| workbench.close_custom_dialog(1, cx));
    untitled.cx.run_until_parked();
    assert_eq!(saved.try_recv(), Ok(Some(false)), "Cancel keeps the file");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
}

/// A Save As that fails with ModifiedSince: Compare shows the source draft against the
/// target on disk (not the restored destination buffer), Keep writes that draft, and a
/// source edited after the failure is not retried under the old recovery.
#[gpui::test]
fn save_as_conflict_compare_and_keep_use_the_source_draft(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-conflict-recovery", "{}", cx);
    let target = s.dir.join("target.txt");
    std::fs::write(&target, "one").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&target, "changed elsewhere").unwrap();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "changed elsewhere");
    let actions = s.read(|w| w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).collect::<Vec<_>>());
    assert_eq!(actions.iter().map(|action| action.label.as_str()).collect::<Vec<_>>(), ["Compare", "Overwrite"]);
    let run_action = |s: &mut Untitled<'_>, action: &crate::notifications::Action| {
        let crate::notifications::Run::Command(id, args) = &action.run else { panic!("command action") };
        s.run(id, args.clone());
    };
    run_action(&mut s, &actions[0]);
    s.read(|w| {
        let diff = w.editors.active_diff().expect("the conflict editor");
        assert_eq!((diff.original.scheme.as_str(), diff.modified.scheme.as_str()), ("conflictResolution", "untitled"));
        assert_eq!(w.editors.model("conflictResolution", &target).unwrap().document().lines.join("\n"), "changed elsewhere");
        assert_eq!(w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().lines.join("\n"), "draft");
    });
    // Split Editor copies the conflict tab: Keep in the copy still writes the
    // recorded draft to the target, not the source over itself.
    s.run("workbench.action.splitEditor", vec![]);
    s.run("workbench.files.action.acceptLocalChanges", vec![]);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft", "Keep writes the displayed draft");
}


/// Revert in a failed Save As message acts on the recorded copy: a source
/// edited since the failure keeps its newer text, and a current untitled
/// draft is emptied with its error message closed.
#[gpui::test]
fn revert_in_a_failed_save_as_message_acts_on_the_recorded_copy(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-revert-recovery", "{}", cx);
    // A destination under a missing parent stages, then its write fails:
    // that failure is what creates the recovery with its Revert action. A
    // read-only destination is refused before staging and creates none.
    let target = s.dir.join("missing").join("target.txt");
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let revert_action = |s: &mut Untitled<'_>| s.read(|w| w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).filter(|action| action.label == "Revert").last().expect("Revert"));
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    let revert = revert_action(&mut s);
    s.set_value("Untitled-1", "newer draft");
    let crate::notifications::Run::Command(id, args) = &revert.run else { panic!("command action") };
    s.run(id, args.clone());
    assert_eq!(s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().lines.join("\n")), "newer draft", "a stale Revert keeps the newer text");
    assert!(s.is_dirty("Untitled-1"));

    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    let revert = revert_action(&mut s);
    let crate::notifications::Run::Command(id, args) = &revert.run else { panic!("command action") };
    s.run(id, args.clone());
    s.cx.run_until_parked();
    assert!(!s.is_dirty("Untitled-1"), "Revert empties the untitled draft");
    assert_eq!(s.read(|w| w.editors.model("untitled", Path::new("Untitled-1")).map(|model| model.document().lines.join("\n"))), Some(String::new()));
    assert!(s.read(|w| !w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).any(|action| action.label == "Revert")), "the save error message closes");
}

/// A destination with a save already in flight refuses Save As: the
/// pending write captured older text and would land after the Save As,
/// overwriting it while Save As reports success. Once it finishes, the
/// same Save As goes through.
#[gpui::test]
fn save_as_refuses_a_destination_with_a_save_in_flight(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-refuses-pending-destination", "{}", cx);
    let target = s.dir.join("target.txt");
    std::fs::write(&target, "old").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    s.cx.run_until_parked();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    // The reservation an elevated destination save holds while it writes.
    let pending = s.workbench.update(s.cx, |w, _| w.track_file_save(&target));
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))), "Save As refuses while the destination save is in flight");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    assert!(s.is_dirty("Untitled-1"), "the draft stays dirty");
    assert_eq!(s.read(|w| w.editors.model("file", &target).unwrap().document().lines.join("\n")), "old", "nothing is staged into the destination");
    drop(pending);
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(true))), "Save As goes through once the destination save finishes");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft");
}

/// Revert in a failed Save As message whose source cannot be read back
/// keeps the recovery and its error message; once the source is readable,
/// the same Revert succeeds and closes the message.
#[gpui::test]
fn revert_keeps_the_recovery_when_the_source_cannot_be_read(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-revert-unreadable", "{}", cx);
    let source = s.dir.join("source.txt");
    std::fs::write(&source, "old").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(source.clone(), true, window, cx));
    s.cx.run_until_parked();
    s.workbench.update(s.cx, |w, cx| w.update_model("file", &source, "draft", false, cx));
    let target = s.dir.join("missing").join("target.txt");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("file", &source, target, super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    let revert_action = |s: &mut Untitled<'_>| s.read(|w| w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).filter(|action| action.label == "Revert").last());
    let revert = revert_action(&mut s).expect("Revert");
    std::fs::remove_file(&source).unwrap();
    std::fs::create_dir(&source).unwrap();
    let crate::notifications::Run::Command(id, args) = &revert.run else { panic!("command action") };
    s.run(id, args.clone());
    assert_eq!(s.read(|w| w.editors.model("file", &source).unwrap().document().lines.join("\n")), "draft", "the unreadable source keeps its draft");
    assert!(s.read(|w| w.editors.model("file", &source).unwrap().is_dirty()));
    assert!(revert_action(&mut s).is_some(), "the recovery and its message survive the failed revert");
    std::fs::remove_dir(&source).unwrap();
    std::fs::write(&source, "old").unwrap();
    let revert = revert_action(&mut s).expect("Revert");
    let crate::notifications::Run::Command(id, args) = &revert.run else { panic!("command action") };
    s.run(id, args.clone());
    s.cx.run_until_parked();
    assert_eq!(s.read(|w| w.editors.model("file", &source).unwrap().document().lines.join("\n")), "old");
    assert!(!s.read(|w| w.editors.model("file", &source).unwrap().is_dirty()));
    assert!(revert_action(&mut s).is_none(), "the save error message closes");
}

/// An edit landing while an on-save command waits has no command-scoped
/// provenance: it is saved, the tab stays open clean showing it, and a
/// second close succeeds. Covers a `TextEditor.edit` end-of-line change, a
/// workspace edit from another extension, and typing.
#[gpui::test]
fn an_edit_while_an_on_save_command_waits_is_saved_but_keeps_the_tab(cx: &mut TestAppContext) {
    for edit in ["eol", "workspace", "typing"] {
        let mut s = untitled(&format!("close-command-{edit}"), r#"{ "window.dialogStyle": "custom", "editor.codeActionsOnSave": { "source.organizeImports": "explicit" } }"#, cx);
        let target = s.dir.join("a.txt");
        std::fs::write(&target, "one\ntwo\n").unwrap();
        s.workbench.update_in(s.cx, |w, window, cx| {
            w.skip_dialogs = false;
            w.open_file(target.clone(), true, window, cx);
            w.language_features.register("$registerCodeActionSupport", vec![json!(7), json!("*"), json!({ "providedKinds": ["source.organizeImports"] }), json!("test"), json!("test.ext"), json!(true)]);
            let register = exthost::session::ForwardedRequest { req: 1, proxy: "MainThreadCommands", method: "$registerCommand".into(), args: vec![json!("test.organize")] };
            drop(w.handle_host_request(register, window, cx));
        });
        s.run("type", vec![json!({ "text": "x" })]);
        s.run("workbench.action.closeActiveEditor", vec![]);
        s.workbench.update(s.cx, |w, cx| w.close_custom_dialog(0, cx)); // Save
        s.cx.run_until_parked();
        let provider = s.host.try_iter().find(|m| m.method == "$provideCodeActions").expect("the save participant asks");
        provider.reply.unwrap().send(Ok(json!({ "actions": [{ "title": "Organize", "kind": "source.organizeImports", "command": { "id": "test.organize", "title": "Organize" } }] }))).unwrap();
        s.cx.run_until_parked();
        let command = s.host.try_iter().find(|m| m.method == "$executeContributedCommand").expect("the on-save command runs");
        match edit {
            "eol" => {
                let version = s.read(|w| w.editors.active().unwrap().text_model().version_id);
                s.workbench.update(s.cx, |w, cx| w.apply_host_edits(&json!(version), &json!([]), &json!({ "setEndOfLine": 1 }), cx)).unwrap();
            }
            "workspace" => {
                let edits = json!([{ "resource": { "scheme": "file", "path": target.to_string_lossy() }, "textEdit": { "range": { "startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 1 }, "text": "y" } }]);
                s.workbench.update(s.cx, |w, cx| w.apply_workspace_text_edits(&edits, &json!([]), files::operations::new_undo_group(), None, cx)).unwrap();
            }
            _ => s.run("type", vec![json!({ "text": "y" })]),
        }
        command.reply.unwrap().send(Ok(Value::Null)).unwrap();
        s.cx.run_until_parked();
        let expected = match edit { "eol" => "xone\r\ntwo\r\n", "workspace" => "yxone\ntwo\n", _ => "xyone\ntwo\n" };
        assert_eq!(std::fs::read_to_string(&target).unwrap(), expected, "{edit}: the edit is saved");
        assert!(s.read(|w| w.editors.active().is_some_and(|e| !e.is_dirty() && e.document().is("file", &target))), "{edit}: the tab stays open, clean");
        s.run("workbench.action.closeActiveEditor", vec![]);
        assert!(s.read(|w| w.editors.editors.is_empty()), "{edit}: a second close succeeds");
    }
}

/// A direct staged Save As to a session read-only destination writes nothing: staging
/// is not the user's override.
#[gpui::test]
fn staged_save_as_does_not_override_readonly(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-readonly", "{}", cx);
    let target = s.dir.join("readonly.txt");
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    s.workbench.update(s.cx, |w, _| {
        w.readonly_overrides.insert(("file".into(), target.clone()), true);
    });
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert!(!target.exists());
    assert!(s.is_dirty("Untitled-1"));
}

/// Discard in an ordinary conflict editor acts on that editor's file, not on a
/// Save As recovery an earlier Compare bound to its own conflict editor.
#[gpui::test]
fn discard_in_an_ordinary_conflict_editor_keeps_the_save_as_draft(cx: &mut TestAppContext) {
    let mut s = untitled("conflict-discard-binding", "{}", cx);
    let target = s.dir.join("target.txt");
    std::fs::write(&target, "one").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&target, "changed elsewhere").unwrap();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    let compare = s.read(|w| w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).next().expect("Compare"));
    let crate::notifications::Run::Command(id, args) = &compare.run else { panic!("command action") };
    s.run(id, args.clone());
    // An ordinary save conflict for another file, opened after the Compare.
    let other = s.dir.join("other.txt");
    std::fs::write(&other, "one").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(other.clone(), true, window, cx));
    s.run("type", vec![json!({ "text": "x" })]);
    std::fs::write(&other, "changed other").unwrap();
    let uri = s.read(|w| w.editors.model("file", &other).unwrap().document().uri());
    s.run("workbench.files.action.resolveConflict", vec![uri]);
    s.read(|w| assert_eq!(w.editors.active_diff().expect("the ordinary conflict editor").modified.path, other));
    s.run("workbench.files.action.revertLocalChanges", vec![]);
    s.read(|w| {
        assert_eq!(w.editors.model("untitled", Path::new("Untitled-1")).unwrap().document().lines.join("\n"), "draft", "the Save As draft is not discarded");
        assert_eq!(w.editors.model("file", &other).unwrap().document().lines.join("\n"), "changed other", "the displayed conflict is discarded");
    });
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "changed elsewhere");
}

/// Overwrite revalidates the recovery at staging: a source edited while the
/// retry waited is not written under the recovery options.
#[gpui::test]
fn overwrite_refuses_a_source_changed_while_it_waited(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-overwrite-wait", "{}", cx);
    let target = s.dir.join("target.txt");
    std::fs::write(&target, "one").unwrap();
    s.workbench.update_in(s.cx, |w, window, cx| w.open_file(target.clone(), true, window, cx));
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&target, "changed elsewhere").unwrap();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    let overwrite = s.read(|w| w.notifications.model.items.iter().flat_map(|item| item.primary.clone()).nth(1).expect("Overwrite"));
    let crate::notifications::Run::Command(id, args) = &overwrite.run else { panic!("command action") };
    let (id, args) = (id.clone(), args.clone());
    s.workbench.update_in(s.cx, |w, window, cx| drop(w.execute_command(&id, args, window, cx)));
    s.set_value("Untitled-1", "draft edited while waiting");
    s.cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "changed elsewhere", "the newer revision is not overwritten in");
    assert!(s.is_dirty("Untitled-1"));
}

/// A staged Save As to a permission-locked destination writes nothing without
/// the user's override, like a configured read-only one.
#[gpui::test]
fn staged_save_as_does_not_override_locked_readonly(cx: &mut TestAppContext) {
    let mut s = untitled("save-as-locked-readonly", r#"{ "files.readonlyFromPermissions": true }"#, cx);
    let target = s.dir.join("locked.txt");
    std::fs::write(&target, "old").unwrap();
    let mut permissions = std::fs::metadata(&target).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&target, permissions.clone()).unwrap();
    s.new_untitled_file(None);
    s.set_value("Untitled-1", "draft");
    let mut saved = s.workbench.update(s.cx, |w, cx| w.do_save_as("untitled", Path::new("Untitled-1"), target.clone(), super::SaveOptions::default(), cx));
    s.cx.run_until_parked();
    assert!(matches!(saved.try_recv(), Ok(Some(false))));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    assert!(s.is_dirty("Untitled-1"));
    #[expect(clippy::permissions_set_readonly_false, reason = "the test's own file")]
    permissions.set_readonly(false);
    std::fs::set_permissions(&target, permissions).unwrap();
}
