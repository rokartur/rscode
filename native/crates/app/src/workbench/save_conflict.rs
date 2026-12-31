//! The save conflict editor of textFileSaveErrorHandler.ts: Compare in the "content of the file is newer" message
//! opens the file on disk (`conflictResolution` scheme, TextFileContentProvider) against the model, with the
//! help message and the editor title actions that keep or discard the model's changes.

use std::path::{Path, PathBuf};

use files::encoding;
use gpui::{Context, Window};
use serde_json::{Value, json};

use super::Workbench;
use super::auto_save::SaveReason;
use super::host_requests::uri_parts;
use super::notifications_view::NEVER_SHOW_AGAIN_COMMAND;
use super::text_files::SaveOptions;
use crate::commands::Outcome;
use crate::editor::{TextDocument, uri_string, uri_value};
use crate::notifications::{Action, Notification, Run, Severity};

pub(super) const CONFLICT_RESOLUTION_SCHEME: &str = "conflictResolution";
/// `LEARN_MORE_DIRTY_WRITE_IGNORE_KEY`, the help message's `neverShowAgain` id.
const LEARN_MORE_IGNORE_KEY: &str = "learnMoreDirtyWriteError";
pub(super) const CONFLICT_EDITOR_HELP: &str = "Use the actions in the editor tool bar to either undo your changes or overwrite the content of the file with your changes.";
const LEARN_MORE_URL: &str = "https://go.microsoft.com/fwlink/?linkid=868264";

impl Workbench {
    pub(super) fn register_save_conflict_commands(&mut self) {
        self.commands.register("workbench.files.action.resolveConflict", |workbench, args, window, cx| {
            let Some(Ok((scheme, path))) = args.first().map(uri_parts) else { return Outcome::done() };
            let (scheme, path) = (scheme.to_string(), path);
            workbench.open_save_conflict_editor(&scheme, &path, window, cx)
        });
        self.commands.register("workbench.files.action.resolveSaveAsConflict", |workbench, args, window, cx| {
            let Some(id) = args.first().and_then(Value::as_u64) else { return Outcome::done() };
            workbench.open_save_as_conflict_editor(id, window, cx)
        });
        self.commands.register("workbench.files.action.resolveConflictLearnMore", |_, _, _, cx| {
            cx.open_url(LEARN_MORE_URL);
            Outcome::done()
        });
        self.commands.register("workbench.files.action.acceptLocalChanges", |workbench, args, window, cx| workbench.accept_or_revert_local_changes(args, true, window, cx));
        self.commands.register("workbench.files.action.revertLocalChanges", |workbench, args, window, cx| workbench.accept_or_revert_local_changes(args, false, window, cx));
    }

    /// `ResolveSaveConflictAction.run`: the diff of the file on disk and the model, pinned, then the help message.
    fn open_save_conflict_editor(&mut self, scheme: &str, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.editors.model(scheme, path).is_none() {
            return Outcome::done();
        }
        if let Err(error) = self.read_conflict_resolution_model(scheme, path, cx) {
            return Outcome::Ready(Err(exthost::main_thread::serialized_error(&error)));
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = crate::nls::localize_args(
            "vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler#saveConflictDiffLabel",
            "{0} (in file) ↔ {1} (in {2}) - Resolve save conflict",
            &[&name, &name, crate::product::name_long()],
        );
        let original = uri_value(CONFLICT_RESOLUTION_SCHEME, path);
        let opened = self.execute_command("_workbench.diff", vec![original, uri_value(scheme, path), json!(label), json!([null, { "pinned": true }])], window, cx);
        self.show_conflict_editor_help(&uri_string(scheme, path), false);
        opened
    }

    /// Compare for a failed Save As: the target on disk against the source draft that
    /// failed, not the destination buffer rollback restored.
    fn open_save_as_conflict_editor(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let Some(recovery) = self.text_files.save_as_recoveries.iter().find(|recovery| recovery.id == id).cloned() else { return Outcome::done() };
        if !recovery.source_current(self) {
            self.text_files.save_as_recoveries.retain(|known| known.id != id);
            self.notify_error(crate::nls::localize_args("rscode/workbench/textFiles#saveAsSourceChanged", "The source changed since the Save As failed. Run Save As again to choose the source and destination.", &[]));
            return Outcome::done();
        }
        if let Err(error) = self.read_conflict_resolution_model_for(&recovery.target, &recovery.scheme, &recovery.path, cx) {
            return Outcome::Ready(Err(exthost::main_thread::serialized_error(&error)));
        }
        let target_name = recovery.target.file_name().unwrap_or_default().to_string_lossy();
        let source_name = recovery.path.file_name().unwrap_or_default().to_string_lossy();
        let label = crate::nls::localize_args(
            "vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler#saveConflictDiffLabel",
            "{0} (in file) \u{2194} {1} (in {2}) - Resolve save conflict",
            &[&target_name, &source_name, crate::product::name_long()],
        );
        let original = uri_value(CONFLICT_RESOLUTION_SCHEME, &recovery.target);
        let opened = self.execute_command("_workbench.diff", vec![original, uri_value(&recovery.scheme, &recovery.path), json!(label), json!([null, { "pinned": true }])], window, cx);
        self.show_conflict_editor_help(&uri_string(&recovery.scheme, &recovery.path), false);
        // Bind the recovery to the conflict editor Compare opened, once it has
        // opened: `_workbench.diff` resolves its models first, so the editor
        // is not there yet when the command returns. Keep and Discard in
        // another conflict editor must not act on this draft, and a second
        // Compare does not overwrite the first editor's binding.
        match opened {
            Outcome::Ready(result) => {
                self.bind_conflict_recovery(&recovery);
                Outcome::Ready(result)
            }
            Outcome::Pending(opened) => {
                let (sender, receiver) = futures::channel::oneshot::channel();
                cx.spawn_in(window, async move |workbench, cx| {
                    let result = opened.await.unwrap_or_else(|_| Err(exthost::main_thread::serialized_error("Canceled")));
                    if result.is_ok() {
                        let _ = workbench.update_in(cx, |workbench, _, _| workbench.bind_conflict_recovery(&recovery));
                    }
                    drop(sender.send(result));
                })
                .detach();
                Outcome::Pending(receiver)
            }
        }
    }

    fn bind_conflict_recovery(&mut self, recovery: &std::rc::Rc<super::text_files::SaveAsRecovery>) {
        let matches = |workbench: &Self, tab: u32| workbench.editors.diffs.get(&tab).is_some_and(|diff| diff.original.scheme == CONFLICT_RESOLUTION_SCHEME && diff.original.path == recovery.target && diff.modified.scheme == recovery.scheme && diff.modified.path == recovery.path);
        let tab = self.editors.active_tab().map(|editor| editor.model_id).filter(|tab| matches(self, *tab)).or_else(|| self.editors.all_tabs().map(|editor| editor.model_id).find(|tab| matches(self, *tab)));
        if let Some(tab) = tab {
            self.text_files.conflict_recoveries.retain(|(bound, _)| *bound != tab);
            self.text_files.conflict_recoveries.push((tab, recovery.clone()));
        }
    }

    /// TextFileContentProvider `resolveEditorModel`: the conflict model holds the file's text in the model's
    /// encoding and language, and follows the file while it is open.
    pub(super) fn read_conflict_resolution_model(&mut self, scheme: &str, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        self.read_conflict_resolution_model_for(path, scheme, path, cx)
    }

    fn read_conflict_resolution_model_for(&mut self, target: &Path, scheme: &str, path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        // The layout file branch only when the resource compared is the layout
        // itself: a layout model saved as a disk file compares against that file.
        let bytes = if scheme == config::service::layout::LAYOUT_SETTINGS_SCHEME && target == path {
            self.settings.lock().unwrap().layout_file(&path.to_string_lossy())
                .ok_or_else(|| crate::nls::localize_key(Some("vs/workbench/contrib/namedLayouts/browser/layoutSettingsFileSystemProvider#layoutSettingsNotFound"), "The layout does not exist.").into_owned())?
                .content.as_bytes().to_vec()
        } else {
            std::fs::read(target)
                .map_err(|error| crate::nls::localize_args("vs/platform/files/common/fileService#err.read", "Unable to read file '{0}' ({1})", &[&target.to_string_lossy(), &error.to_string()]))?
        };
        let model = self.editors.model(scheme, path);
        let encoding = model.map_or_else(|| "utf8".to_string(), |model| model.document().encoding.clone());
        let language_id = model.map(|model| model.document().language_id.clone());
        let text = encoding::decode(&bytes, &encoding);
        if self.editors.model(CONFLICT_RESOLUTION_SCHEME, target).is_some() {
            self.update_model(CONFLICT_RESOLUTION_SCHEME, target, &text, true, cx);
            return Ok(());
        }
        let document = TextDocument::from_text(CONFLICT_RESOLUTION_SCHEME, target, &text, encoding, language_id.as_deref(), &self.languages, &self.settings.lock().unwrap());
        self.editors.open_model(document);
        Ok(())
    }

    /// The conflict editor's help (`conflictEditorHelp`): Learn More, and Don't Show Again as `neverShowAgain`;
    /// `in_editor` is the message of a save from the conflict editor that failed again.
    pub(super) fn show_conflict_editor_help(&mut self, uri: &str, in_editor: bool) {
        if self.profile_storage.lock().unwrap().get(LEARN_MORE_IGNORE_KEY) == Some("true") {
            return;
        }
        let mut notification = Notification::new(
            if in_editor { Severity::Error } else { Severity::Info },
            crate::nls::localize_key(Some("vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler#userGuide"), CONFLICT_EDITOR_HELP),
        );
        notification.id = Some(uri.to_string());
        let learn_more = "workbench.files.action.resolveConflictLearnMore";
        notification.primary = vec![Action {
            id: learn_more.into(),
            label: crate::nls::localize_key(Some("vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler#learnMore"), "Learn More").into(),
            run: Run::Command(learn_more.into(), Vec::new()),
        }];
        notification.secondary = vec![Action {
            id: NEVER_SHOW_AGAIN_COMMAND.into(),
            label: crate::nls::localize_key(Some("vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler#dontShowAgain"), "Don't Show Again").into(),
            run: Run::Command(NEVER_SHOW_AGAIN_COMMAND.into(), vec![json!(LEARN_MORE_IGNORE_KEY)]),
        }];
        if let Some(key) = self.notify(notification) {
            self.text_files.conflict_messages.push(key);
        }
    }

    /// `acceptOrRevertLocalChangesCommand`: the help messages close, the model is saved over the file or reverted,
    /// then the file's own editor opens and the conflict editor closes.
    fn accept_or_revert_local_changes(&mut self, args: Vec<Value>, accept: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // Only the recovery bound to the active conflict editor, whose displayed
        // sides still match it: another conflict editor's Keep or Discard acts on
        // its own draft below, never on a stored Save As recovery.
        let bound = self.editors.active_tab().map(|editor| editor.model_id).and_then(|tab| {
            let diff = self.editors.active_diff()?;
            self.text_files.conflict_recoveries.iter().find(|(bound, recovery)| *bound == tab && diff.original.scheme == CONFLICT_RESOLUTION_SCHEME && diff.original.path == recovery.target && diff.modified.scheme == recovery.scheme && diff.modified.path == recovery.path).map(|(_, recovery)| recovery.clone())
        });
        if let Some(recovery) = bound {
            if args.first().map(uri_parts).is_some_and(|arg| !matches!(arg, Ok((scheme, path)) if scheme == recovery.scheme && path == recovery.path)) {
                return Outcome::done();
            }
            let Some(conflict_editor) = self.editors.active_tab().map(|editor| editor.model_id) else { return Outcome::done() };
            for key in std::mem::take(&mut self.text_files.conflict_messages) {
                self.close_notification(key, window, cx);
            }
            if !recovery.source_current(self) {
                self.notify_error(crate::nls::localize_args("rscode/workbench/textFiles#saveAsSourceChanged", "The source changed since the Save As failed. Run Save As again to choose the source and destination.", &[]));
                return Outcome::done();
            }
            self.text_files.conflict_recoveries.retain(|(_, known)| known.id != recovery.id);
            if !accept {
                match recovery.scheme.as_str() {
                    "untitled" => {
                        self.revert_untitled(&recovery.path, cx);
                        self.editors.models.retain(|model| !model.document().is("untitled", &recovery.path));
                    }
                    _ => {
                        if let Err(error) = self.revert_text_file(&recovery.scheme, &recovery.path, cx) {
                            self.notify_error(error);
                        }
                    }
                }
                self.reopen_after_conflict("file", recovery.target.clone(), conflict_editor, window, cx);
                return Outcome::done();
            }
            // Keep writes the displayed source draft to the intended target.
            let saved = self.save_as_to(recovery.scheme.clone(), recovery.path.clone(), recovery.target.clone(), SaveOptions { force: true, ignore_modified_since: true, recovery: Some(recovery.clone()), ..SaveOptions::default() }, cx);
            let target = recovery.target.clone();
            cx.spawn_in(window, async move |workbench, cx| {
                let _ = saved.await;
                let _ = workbench.update_in(cx, |workbench, window, cx| workbench.reopen_after_conflict("file", target, conflict_editor, window, cx));
            })
            .detach();
            return Outcome::done();
        }
        // The displayed conflict editor names its own draft: the toolbar passes no
        // argument, and an argument naming another resource is refused rather
        // than acted on from this editor.
        let displayed = self.editors.active_diff().filter(|diff| diff.original.scheme == CONFLICT_RESOLUTION_SCHEME).map(|diff| (diff.modified.scheme.clone(), diff.modified.path.clone()));
        let (scheme, path) = match (args.first().map(uri_parts), displayed) {
            (Some(Ok((scheme, path))), Some(displayed)) if scheme == displayed.0 && path == displayed.1 => displayed,
            (Some(Ok(_)), Some(_)) => return Outcome::done(),
            (Some(Ok((scheme, path))), None) => (scheme.to_string(), path),
            (None, Some(displayed)) => displayed,
            _ => return Outcome::done(),
        };
        let Some(conflict_editor) = self.editors.active_tab().map(|editor| editor.model_id) else { return Outcome::done() };
        for key in std::mem::take(&mut self.text_files.conflict_messages) {
            self.close_notification(key, window, cx);
        }
        if !accept {
            if let Err(error) = self.revert_text_file(&scheme, &path, cx) {
                self.notify_error(error);
            }
            self.reopen_after_conflict(&scheme, path, conflict_editor, window, cx);
            return Outcome::done();
        }
        let saved = self.save_model_with(scheme.clone(), path.clone(), SaveReason::Explicit, SaveOptions { force: true, ignore_modified_since: true, ..SaveOptions::default() }, cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let _ = saved.await;
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.reopen_after_conflict(&scheme, path, conflict_editor, window, cx));
        })
        .detach();
        Outcome::done()
    }

    /// `activeConflictResolutionResource`: the file of the active conflict editor, which is also the
    /// `saveConflictResolutionContext` context key.
    pub(super) fn active_conflict_resolution_path(&self) -> Option<&Path> {
        let diff = self.editors.active_diff().filter(|diff| diff.original.scheme == CONFLICT_RESOLUTION_SCHEME)?;
        let tab = self.editors.active_tab()?.model_id;
        match self.text_files.conflict_recoveries.iter().find(|(bound, recovery)| *bound == tab && diff.original.path == recovery.target && diff.modified.scheme == recovery.scheme && diff.modified.path == recovery.path) {
            Some((_, recovery)) => Some(recovery.target.as_path()),
            None => Some(diff.modified.path.as_path()),
        }
    }

    fn reopen_after_conflict(&mut self, scheme: &str, path: PathBuf, conflict_editor: u32, window: &mut Window, cx: &mut Context<Self>) {
        if scheme == config::service::layout::LAYOUT_SETTINGS_SCHEME {
            let _ = self.try_show_text_document(&uri_value(scheme, &path), &json!({ "pinned": true }), window, cx);
        } else {
            self.open_disk_resource(scheme, path, true, window, cx);
        }
        if let Some(index) = self.editors.editors.iter().position(|editor| editor.model_id == conflict_editor) {
            drop(self.close_editors(vec![index], window, cx));
        }
    }
}
