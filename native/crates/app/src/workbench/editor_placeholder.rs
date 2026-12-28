//! editorPlaceholder.ts: a file editor whose model did not resolve (textFileEditor.ts `handleSetInputError`) shows an
//! icon, a label and buttons where the text would be: binaryEditor.ts for a binary file, `createTooLargeFileError`
//! for a file over `workbench.editorLargeFileConfirmation`, `ErrorPlaceholderEditor` for a missing or unreadable one.

use std::path::Path;

use gpui::{ClickEvent, Context, Div, Stateful, FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px};
use serde_json::json;

use super::Workbench;
use crate::editor::OpenError;

impl Workbench {
    /// `.monaco-editor-pane-placeholder` for the active editor's open error.
    pub(super) fn editor_placeholder(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let editor = self.editors.active().expect("drawn for the active editor");
        let error = editor.document().open_error.clone().expect("drawn for an editor with an open error");
        // A search editor's read error is no EditorOpenError: the generic actions, not Create File.
        let search_editor = editor.document().scheme == super::search_editor_view::SEARCH_EDITOR_SCHEME;
        let retry_buttons = &[("Try Again", "vs/workbench/browser/parts/editor/editorPlaceholder#retry"), ("Show Logs", "vs/workbench/browser/parts/editor/editorPlaceholder#showLogs")];
        let (icon, color, label, buttons): (&str, &str, String, &[(&'static str, &'static str)]) = match error {
            OpenError::NotFound if search_editor => ("error", "editorError.foreground", crate::nls::localize_key(Some("vs/workbench/browser/parts/editor/editorPlaceholder#unavailableResourceErrorEditorText"), "The editor could not be opened because the file was not found.").into_owned(), retry_buttons),
            OpenError::Binary(_) => ("warning", "editorWarning.foreground", crate::nls::localize_key(Some("vs/workbench/browser/parts/editor/binaryEditor#binaryError"), "The file is not displayed in the text editor because it is either binary or uses an unsupported text encoding.").into_owned(), &[("Open Anyway", "vs/workbench/browser/parts/editor/binaryEditor#openAnyway")]),
            OpenError::TooLarge(size) => (
                "warning",
                "editorWarning.foreground",
                crate::nls::localize_args("vs/workbench/contrib/files/browser/editors/textFileEditor#fileTooLargeForHeapErrorWithSize", "The file is not displayed in the text editor because it is very large ({0}).", &[&super::media_preview::format_size(size)]),
                &[("Open Anyway", "vs/workbench/common/editor#openLargeFile"), ("Configure Limit", "vs/workbench/common/editor#configureEditorLargeFileConfirmation")],
            ),
            OpenError::NotFound => ("error", "editorError.foreground", crate::nls::localize_key(Some("vs/workbench/contrib/files/browser/editors/textFileEditor#unavailableResourceErrorEditorText"), "The editor could not be opened because the file was not found.").into_owned(), &[("Create File", "vs/workbench/contrib/files/browser/editors/textFileEditor#createFile")]),
            OpenError::Failed => ("error", "editorError.foreground", crate::nls::localize_key(Some("vs/workbench/browser/parts/editor/editorPlaceholder#unknownErrorEditorTextWithError"), "The editor could not be opened due to an unexpected error. Please consult the log for more details.").into_owned(), retry_buttons),
            OpenError::Info(message) => ("info", "editorInfo.foreground", message, retry_buttons),
        };
        let mut bar = div().flex();
        for (index, (label, key)) in buttons.iter().copied().enumerate() {
            bar = bar.child(self.placeholder_button(index, label, key, cx));
        }
        div()
            .id("editor-placeholder")
            // editorPlaceholder.ts: the container takes the editor's focus (tabIndex 0), with no text input behind it.
            .track_focus(&self.editor_focus)
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .bg(self.color("editor.background"))
            .text_color(self.color("foreground"))
            // The codicon's 48px font line box is 4px taller than the glyph (measured against the reference).
            .child(div().h(px(52.)).child(self.icon(icon, 48., 48., self.color(color))))
            // Accepted platform difference: max-width 450px plus a 14px space: GPUI's wrapper counts the space before a break, Chrome hangs it
            // ("binary or" fits the reference's first line); a line of 450 to 454px without a space there stays unwrapped.
            .child(div().max_w(px(454.)).text_size(px(14.)).line_height(px(18.)).text_center().child(label))
            .child(bar)
    }

    /// A `ButtonBar` button: the first one primary, the others secondary.
    fn placeholder_button(&self, index: usize, label: &'static str, key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let (background, foreground, hover) = match index {
            0 => ("button.background", "button.foreground", "button.hoverBackground"),
            _ => ("button.secondaryBackground", "button.secondaryForeground", "button.secondaryHoverBackground"),
        };
        let hover = self.color(hover);
        let border = self.theme.color(if index == 0 { "button.border" } else { "button.secondaryBorder" }).or(self.theme.color("button.border"));
        div()
            .id(("editor-placeholder-button", index))
            .mx(px(5.))
            .my(px(4.))
            .h(px(26.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(border.unwrap_or(gpui::transparent_black().into()))
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::NORMAL)
            .bg(self.color(background))
            .text_color(self.color(foreground))
            .hover(move |button| button.bg(hover))
            .child(crate::nls::localize_key(Some(key), label).into_owned())
            .on_click(cx.listener(move |workbench, _: &ClickEvent, window, cx| workbench.run_placeholder_action(label, window, cx)))
    }

    pub(super) fn run_placeholder_action(&mut self, label: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.active() else { return };
        let (error, scheme, path, uri) = (editor.document().open_error.clone(), editor.document().scheme.clone(), editor.document().path.clone(), editor.document().uri());
        if scheme == super::search_editor_view::SEARCH_EDITOR_SCHEME {
            return match label {
                "Try Again" => self.reopen_search_editor_file(&path, cx),
                _ => drop(self.execute_command("workbench.action.showWindowLog", Vec::new(), window, cx)),
            };
        }
        match (error, label) {
            // binaryFileEditor.ts `openInternal`: the Open With picker; its text editor reopens the file as text.
            (Some(OpenError::Binary(_)), _) => self.show_open_with_picker(uri, super::custom_editors::TEXT_EDITOR_ID.into(), false, true, window, cx),
            (Some(OpenError::TooLarge(_)), "Open Anyway") => self.reopen_file_editor(&scheme, &path, true, false, cx),
            (Some(OpenError::TooLarge(_)), _) => drop(self.execute_command("workbench.action.openSettings", vec![json!({ "query": "workbench.editorLargeFileConfirmation" })], window, cx)),
            (Some(OpenError::NotFound), _) => {
                // textFileService.create, then the editor pinned.
                if std::fs::OpenOptions::new().write(true).create_new(true).open(&path).is_ok() {
                    self.reopen_file_editor(&scheme, &path, false, false, cx);
                }
            }
            (Some(OpenError::Failed), "Try Again") => self.reopen_file_editor(&scheme, &path, false, false, cx),
            (Some(OpenError::Failed | OpenError::Info(_)), "Show Logs") => drop(self.execute_command("workbench.action.showWindowLog", Vec::new(), window, cx)),
            (Some(OpenError::Failed), _) => drop(self.execute_command("workbench.action.showWindowLog", Vec::new(), window, cx)),
            // `group.openEditor(input)`: a restored webview is resolved again (webview_panels.rs).
            (Some(OpenError::Info(_)), _) => self.retry_webview_restore(&scheme, &path, cx),
            (None, _) => {}
        }
    }

    /// `group.openEditor(input)` again: the editor of `path` in whichever group holds it resolves its model
    /// anew, without activating it — a placeholder recovering from a disk event must not switch the user's
    /// tab or group (or reconcile the visible watches against the wrong active tab). The file is read once,
    /// on the background executor, for every matching tab; the recovery applies on the foreground only while
    /// this reopen is still the model's latest generation and each tab is still the one that was found.
    pub(super) fn reopen_file_editor(&mut self, scheme: &str, path: &Path, unlimited: bool, as_text: bool, cx: &mut Context<Self>) {
        // Every group holding the path recovers, not only the first: capture each tab's model weakly,
        // because the read is pending while the user may switch groups, move the tab, close it, or split a
        // copy of it (a copy shares the model under a new tab id) — a tab is found again when the read
        // completes by holding that model, in whichever group holds it then, never by a captured position,
        // group, or id. Weak, so a tab closed mid-read still retains its undo history on dispose. The match
        // is the exact resource (case-insensitive only on Windows), as `resolve_placeholder` applies it: a
        // case-variant tab is a different file whose edits must not cancel this recovery.
        let matches = |editor: &crate::editor::OpenEditor| {
            let document = editor.document();
            document.is(scheme, path) || (cfg!(windows) && document.is_on_disk(scheme, path))
        };
        let mut found: Vec<(std::rc::Weak<std::cell::RefCell<crate::editor::TextModel>>, u32)> = self.editors.editors.iter().filter_map(|editor| matches(editor).then_some((std::rc::Rc::downgrade(&editor.model), editor.model.borrow().version_id))).collect();
        found.extend(self.editors.other_groups.iter().flat_map(|state| state.editors.iter().filter_map(move |editor| matches(editor).then_some((std::rc::Rc::downgrade(&editor.model), editor.model.borrow().version_id)))));
        if found.is_empty() {
            return;
        }
        // The model identity changes under any background reload still in flight for this path.
        let generation = self.bump_reload_generation(scheme, path);
        let limit_mb = super::text_files::file_read_limit(&self.settings.lock().unwrap(), path);
        let scheme = scheme.to_string();
        let path = path.to_path_buf();
        let applied_path = path.clone();
        cx.spawn(async move |workbench, cx| {
            let read = cx.background_executor().spawn(async move { super::text_files::read_editor_file(&path, unlimited, as_text, limit_mb) }).await;
            drop(workbench.update(cx, |workbench, cx| {
                if workbench.text_files.reload_generations.get(&(scheme.clone(), applied_path.clone())) != Some(&generation) {
                    return;
                }
                // One text model per path: `resolve_placeholder` puts every editor of this path, in
                // whichever group it now sits, on the single model read above — recovered tabs cannot
                // diverge into independent edits the path-keyed stat cannot tell apart. It runs only if a
                // found tab is still there (checked by model id, in any group, after moves and switches).
                // A captured model another path edited and saved while the read was pending has moved on:
                // replacing it with the bytes read before that edit would lose the edit, so recovery waits.
                let mut still_there = false;
                for (weak, version) in &found {
                    let Some(model) = weak.upgrade() else { continue };
                    if let Some(tab) = workbench.editors.all_tabs().find(|editor| std::rc::Rc::ptr_eq(&editor.model, &model)) {
                        if tab.model.borrow().version_id != *version {
                            return;
                        }
                        still_there = true;
                    }
                }
                if !still_there {
                    return;
                }
                // A healthy tab already showing this path keeps its text (unsaved edits included): the
                // placeholders resolve onto its model instead of the disk bytes just read.
                let healthy = workbench.editors.all_tabs().find(|editor| {
                    let document = editor.document();
                    !found.iter().any(|(weak, _)| weak.upgrade().is_some_and(|model| std::rc::Rc::ptr_eq(&editor.model, &model)))
                        && (document.is(&scheme, &applied_path) || (cfg!(windows) && document.is_on_disk(&scheme, &applied_path)))
                        && document.open_error.is_none()
                }).map(|editor| {
                    let document = editor.document();
                    (document.lines.join("\n"), document.encoding.clone(), document.language_id.clone())
                });
                let document = {
                    let settings = workbench.settings.clone();
                    let settings = settings.lock().unwrap();
                    match &healthy {
                        Some((text, encoding, language)) => crate::editor::TextDocument::from_text(&scheme, &applied_path, text, encoding.clone(), Some(language), &workbench.languages, &settings),
                        None => workbench.document_from_read(&scheme, &applied_path, as_text, &settings, read),
                    }
                };
                workbench.editors.resolve_placeholder(document);
                let recovered = true;
                if recovered {
                    workbench.editors_changed(cx);
                    cx.notify();
                }
            }));
        }).detach();

    }
}
