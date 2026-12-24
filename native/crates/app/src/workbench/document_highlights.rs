//! wordHighlighter.ts with extension `DocumentHighlightProvider`s: where a provider serves the model, its occurrences
//! (Text, Read, Write) replace the textual word highlights the editor computes on an explicit cursor move. The
//! textual provider (textualHighlightProvider.ts) is the editor's own `refresh_highlights`, the last in score order.

use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Weak;

use futures::channel::oneshot;
use gpui::{Context, Rgba, Task, Window};
use serde_json::{Value, json};

use super::Workbench;
use crate::commands::Outcome;
use crate::editor::{OpenEditor, Position, Reveal, Selection, SharedModel, TextModel, VerticalReveal, char_column, utf16_column};
use crate::language_features::Candidate;
use crate::workbench::editor_options::{OCCURRENCES_HIGHLIGHT, OCCURRENCES_HIGHLIGHT_FROM_ALL_PROVIDERS};
use crate::workbench::model_events::Cursor;

const REGISTER: &str = "$registerDocumentHighlightProvider";
const TEXT: u64 = 0;
const WRITE: u64 = 2;

type Answer = Result<Result<Value, Value>, oneshot::Canceled>;

#[derive(Default)]
pub(super) struct DocumentHighlights {
    /// The model `key` and `ranges` belong to, by identity: an editor id alone does not name it, a peek
    /// editor keeps its id across files, so a model switch under the same id, version and cursor is
    /// still a switch and the stored ranges are another file's positions. Weak, so a closed model
    /// is not retained by the query state.
    model: Option<Weak<RefCell<TextModel>>>,
    /// The query the providers were asked for: the editor, its version and the cursor.
    key: Option<(u32, u32, Position)>,
    /// The providers' occurrences of the model: line, char columns and `DocumentHighlightKind`.
    ranges: Vec<(usize, Range<usize>, u64)>,
    /// Whether the last refresh left a query running or highlights shown (`WordHighlighter.query`); a blur of the
    /// editor clears them (`editor_widget_blurred`).
    has_query: bool,
    /// `editor.occurrencesHighlight` is `off` for the editor named by model, path and language, cached: render
    /// reads it every frame and a settings-derived value is kept until the settings change
    /// (docs/performance.md rule 3), which `configuration_changed` signals by dropping it.
    off: Option<(u32, PathBuf, String, bool)>,
    /// What `share_highlights_with_model_editors` last shared: the active editor and its model version, the
    /// `off` flag, the highlights generation and the editors they went to, each with the generation the
    /// share left it at. Render runs it every frame; an unchanged share is skipped by comparing the
    /// generations, not every occurrence (docs/performance.md). A recipient that changed its own
    /// highlights since (a selection in the same file's peek editor) no longer matches and is shared again.
    shared: Option<(u32, u32, bool, u64, Vec<(u32, u64)>)>,
    /// The setting changed since the last render: every editor, inactive groups and other files among them,
    /// is checked against its own value once, so none keeps highlights the new value turns `off`.
    off_sweep: bool,
    /// The focus return already handled, by model identity and query key: closing a quick input reports
    /// it twice, once from the focus listener and once from the delayed callback, and the second report
    /// must not repeat the query even when the first one's answer already settled (a null answer restores
    /// the textual highlights the repeat would take away again). A blur clears it, so a later genuine
    /// focus return runs the query again; a model switch, a setting change and the trigger action clear
    /// it with the query state they retire.
    returned: Option<(Weak<RefCell<TextModel>>, (u32, u32, Position))>,
    /// How many focus returns were handled: the delayed callback of a quick input close captures it when
    /// scheduled and does nothing when the focus listener handled the return meanwhile, whatever the
    /// cursor did in between.
    return_generation: u64,
    _request: Option<Task<()>>,
}

impl Workbench {
    pub(super) fn register_document_highlight_commands(&mut self) {
        // `WordHighlightNavigationAction` (F7 and Shift+F7), whose precondition `hasWordHighlights` holds while the
        // editor shows highlights.
        for (id, next) in [("editor.action.wordHighlight.next", true), ("editor.action.wordHighlight.prev", false)] {
            self.commands.register(id, move |workbench, _, _, cx| {
                workbench.move_to_word_highlight(next, cx);
                Outcome::done()
            });
        }
        // `_executeDocumentHighlights` (registerModelAndPositionCommand): the occurrences at a position of a model.
        self.commands.register("_executeDocumentHighlights", |workbench, args, _, cx| {
            let (Some(uri), Some(position)) = (args.first(), args.get(1)) else { return Outcome::error("Illegal argument") };
            let Ok((scheme, path)) = super::host_requests::uri_parts(uri) else { return Outcome::error("Illegal argument") };
            let Some(editor) = workbench.editors.model(scheme, &path) else {
                return Outcome::error("Illegal argument");
            };
            let request = workbench.occurrences_at_position(editor, position.clone());
            let textual = textual_highlights(editor, &workbench.languages, position);
            let (sender, receiver) = oneshot::channel();
            cx.spawn(async move |_, _| {
                let answer = match request {
                    Some(request) => request.await,
                    None => None,
                };
                let _ = sender.send(Ok(Value::Array(answer.unwrap_or(textual))));
            })
            .detach();
            Outcome::Pending(receiver)
        });
        // `TriggerWordHighlightAction` (wordHighlighter.ts): trigger a fresh word highlight query at the active cursor.
        self.commands.register("editor.action.wordHighlight.trigger", |workbench, _, _, cx| {
            // No highlighter to trigger when `editor.occurrencesHighlight` is `off`.
            if workbench.editors.active().is_some_and(|editor| workbench.editor_option(editor, &OCCURRENCES_HIGHLIGHT) == "off") {
                return Outcome::done();
            }
            workbench.document_highlights.key = None;
            workbench.document_highlights.ranges.clear();
            workbench.document_highlights.returned = None;
            workbench.document_highlights.has_query = true;
            if let Some(editor) = workbench.editors.active_mut() {
                editor.refresh_highlights();
            }
            cx.notify();
            Outcome::done()
        });
    }

    /// wordHighlighter.ts `moveNext` and `moveBack`: the cursor to the start of the highlight after (before) the one
    /// holding it, wrapping, revealed in the center when outside the viewport; the screen reader hears the line and
    /// which highlight of how many it is. JavaScript's `%` keeps `moveBack` from a cursor in no highlight at the last
    /// but one, as upstream.
    fn move_to_word_highlight(&mut self, next: bool, cx: &mut Context<Self>) {
        let viewport = self.editors.viewport;
        let Some(editor) = self.editors.active() else { return };
        // `Range.compareRangesUsingStarts`.
        let mut highlights = editor.highlights.clone();
        if highlights.is_empty() {
            return;
        }
        highlights.sort_by_key(|(line, columns)| (*line, columns.start, columns.end));
        let head = editor.selection().head;
        let index = highlights.iter().position(|(line, columns)| *line == head.line && columns.start <= head.column && head.column <= columns.end).map_or(-1, |index| index as isize);
        let count = highlights.len() as isize;
        let target = if next { (index + 1) % count } else { (index - 1 + count) % count };
        let (line, columns) = highlights[target.max(0) as usize].clone();
        let (start, end) = (Position::new(line, columns.start), Position::new(line, columns.end));
        let document = editor.document();
        let line_content = document.lines[line].clone();
        let word = document.word_at(&self.languages, line, columns.start).map(|word| line_content.chars().skip(word.start).take(word.len()).collect::<String>());
        drop(document);
        let editor = self.editors.active_mut().expect("checked above");
        editor.set_selections(vec![Selection { anchor: start, head: start }]);
        editor.reveal_range(start, end, VerticalReveal::CenterIfOutsideViewport, viewport);
        self.editor_cursor_changed(Cursor { moved: true, source: "api", reveal: Reveal::Nothing }, cx);
        self.editor_scrolled(cx);
        if let Some(word) = word {
            self.aria_alert(&format!("{line_content}, {} of {count} for '{word}'", target + 1));
        }
    }

    /// `getOccurrencesAtPosition` over the extension providers: `None` when none serves the model; the future gives
    /// `None` when every provider declined (null), which leaves the textual provider to answer. With
    /// `editor.occurrencesHighlightFromAllProviders` every provider is asked and the answers merged without
    /// duplicate ranges; else the first provider in score order whose answer is an array wins, even an empty one.
    fn occurrences_at_position(&self, editor: &OpenEditor, position: Value) -> Option<impl Future<Output = Option<Vec<Value>>> + use<>> {
        let uri = editor.document().uri();
        let candidate = Candidate { uri: &uri, language: &editor.document().language_id };
        let handles: Vec<u64> = self.language_features.ordered(REGISTER, &candidate).iter().map(|registration| registration.handle).collect();
        if handles.is_empty() {
            return None;
        }
        let merge = self.editor_option(editor, &OCCURRENCES_HIGHLIGHT_FROM_ALL_PROVIDERS);
        let calls: Vec<_> = handles.iter().map(|handle| self.host.call_cancellable("ExtHostLanguageFeatures", "$provideDocumentHighlights", vec![json!(handle), uri.clone(), position.clone()])).collect();
        Some(async move {
            match merge {
                true => Some(merge_highlights(futures::future::join_all(calls).await)),
                false => {
                    for call in calls {
                        if let Ok(Ok(Value::Array(highlights))) = call.await {
                            return Some(highlights);
                        }
                    }
                    None
                }
            }
        })
    }

    /// Run on every render after the editor's textual highlights: a new word query asks the providers; a cursor
    /// inside the shown occurrences keeps them (`_run`).
    pub(super) fn refresh_document_highlights(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.document_highlights.off_sweep {
            self.document_highlights.off_sweep = false;
            self.sweep_occurrences_highlight_off();
        }
        // wordHighlighter.ts `createWordHighlighterIfPossible`: `editor.occurrencesHighlight: "off"` makes no
        // highlighter, so no provider is queried and the shared state is dropped; the textual scan has its
        // own gate in `refresh_highlights`, which editor paths reach without this refresh. Turning it back
        // on queries the word at the cursor again.
        if self.editors.active().is_some() {
            let off = self.occurrences_highlight_off();
            if off && self.document_highlights._request.is_some() {
                // A pending query of another model is abandoned by this switch, and the share below only
                // reaches the active model: reconcile the abandoned model's editors before the request
                // is cancelled, or its inactive split keeps the previous cursor's published marks while
                // this editor stays `off`. The same model's split is left to the share, which clears it.
                let active = self.editors.active().expect("checked above").model.clone();
                if let Some(previous) = self.document_highlights.model.as_ref().and_then(Weak::upgrade)
                    && !std::rc::Rc::ptr_eq(&previous, &active)
                {
                    self.reconcile_abandoned_highlights(&previous);
                }
            }
            let editor = self.editors.active_mut().expect("checked above");
            let was_off = std::mem::replace(&mut editor.occurrences_highlight_off, off);
            if off {
                editor.clear_highlights();
                self.document_highlights.key = None;
                self.document_highlights.ranges.clear();
                self.document_highlights._request = None;
                self.share_highlights_with_model_editors();
                self.document_highlights.has_query = false;
                return;
            }
            if was_off {
                editor.refresh_highlights();
            }
        }
        self.run_document_highlights(window, cx);
        self.share_highlights_with_model_editors();
        let shown = self.editors.active().is_some_and(|editor| !editor.highlights.is_empty());
        self.document_highlights.has_query = shown || self.document_highlights._request.is_some();
    }

    /// The cached `editor.occurrencesHighlight: "off"` of the active editor, read from the settings only when
    /// the cache holds another editor (model, path or language) or `configuration_changed` dropped it.
    fn occurrences_highlight_off(&mut self) -> bool {
        let editor = self.editors.active().expect("checked by the caller");
        let document = editor.document();
        if let Some((model_id, path, language, off)) = &self.document_highlights.off
            && *model_id == editor.model_id
            && path == &document.path
            && language == &document.language_id
        {
            return *off;
        }
        let off = self.editor_option(editor, &OCCURRENCES_HIGHLIGHT) == "off";
        let key = (editor.model_id, document.path.clone(), document.language_id.clone(), off);
        drop(document);
        self.document_highlights.off = Some(key);
        off
    }

    /// `onDidChangeConfiguration` for `editor.occurrencesHighlight`, in a language block too: the cached value
    /// is read again on the next render. Every editor whose own value is `off` is suppressed at once, inactive
    /// groups among them, so a host selection before that render does not run a textual scan the new value
    /// turns `off`. An editor the value turns back on keeps its flag until the render, whose `was_off`
    /// transition refreshes it and queries the providers again.
    pub(super) fn occurrences_highlight_setting_changed(&mut self) {
        self.document_highlights.off = None;
        self.document_highlights.off_sweep = true;
        self.document_highlights.shared = None;
        self.document_highlights.returned = None;
        let values: Vec<u32> = self
            .editors
            .code_editors()
            .chain(self.editors.other_groups.iter().flat_map(|group| &group.editors))
            .filter(|editor| self.editor_option(editor, &OCCURRENCES_HIGHLIGHT) == "off")
            .map(|editor| editor.model_id)
            .collect();
        for id in values {
            let editor = match self.editors.code_editor_mut(id) {
                Some(editor) => Some(editor),
                None => self.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).find(|editor| editor.model_id == id),
            };
            if let Some(editor) = editor {
                editor.occurrences_highlight_off = true;
                editor.clear_highlights();
            }
        }
    }

    /// wordHighlighter.ts `onDidBlurEditorWidget`: the display is cleared by the caller, and the query is
    /// retired with it. A delayed provider reply must not publish into the inactive same-model splits
    /// after the blur, which neither a model switch nor a takeover would prevent: the editor, its version
    /// and the cursor are unchanged, so the reply would still match and the next share would write it.
    pub(super) fn occurrences_highlight_blurred(&mut self) {
        self.document_highlights.key = None;
        self.document_highlights.ranges.clear();
        self.document_highlights._request = None;
        self.document_highlights.has_query = false;
        self.document_highlights.shared = None;
        self.document_highlights.returned = None;
    }

    /// How many focus returns were handled, captured by the delayed callback of a quick input close.
    pub(super) fn occurrences_highlight_return_generation(&self) -> u64 {
        self.document_highlights.return_generation
    }

    /// The delayed half of a quick input close (`editor_text_focus_returned`): when the focus listener
    /// already handled this return, the generation moved and there is nothing to repeat, even when the
    /// query it started settled meanwhile and the cursor moved. Otherwise this is the only report of the
    /// return and it runs as the listener's would.
    pub(super) fn occurrences_highlight_delayed_focus_returned(&mut self, generation: u64) -> bool {
        if generation != self.document_highlights.return_generation {
            return false;
        }
        self.occurrences_highlight_focus_returned()
    }

    /// wordHighlighter.ts `onDidFocusEditorText`: the query runs from the selection again. An unfocused render
    /// after the blur stored the query key before its focus guard returned, so the key is dropped here or the
    /// unchanged-key guard would suppress the replacement provider request and leave textual highlights only.
    /// The one query still pending for the unchanged editor, version and cursor is kept, as upstream checks
    /// `!this.workerRequest` before scheduling: closing a quick input reports the focus return twice, once
    /// from the focus listener, which starts the query, and once from the delayed callback, which must not
    /// drop its key and ask the providers again. The handled return is remembered by model and key, so the
    /// second report repeats nothing even when the first query already settled: a null answer within the
    /// delay restores the textual highlights, and repeating the query would take them away again. A query
    /// the blur retired is gone by then and the blur clears the remembered return, so the focus returning
    /// after a blur still runs it again. Returns whether the caller refreshes the textual highlights: not
    /// for a repeat, and not while that pending query runs, whose taken highlights are the temporary
    /// empty state.
    pub(super) fn occurrences_highlight_focus_returned(&mut self) -> bool {
        let Some(editor) = self.editors.active() else {
            self.document_highlights.key = None;
            return true;
        };
        let current = (editor.model_id, editor.text_model().version_id, editor.selection().head);
        let model = editor.model.clone();
        if self.document_highlights.returned.as_ref().is_some_and(|(returned, key)| *key == current && returned.upgrade().is_some_and(|returned| std::rc::Rc::ptr_eq(&returned, &model))) {
            return false;
        }
        self.document_highlights.returned = Some((std::rc::Rc::downgrade(&model), current));
        self.document_highlights.return_generation += 1;
        let pending = self.document_highlights._request.is_some() && self.document_highlights.key == Some(current);
        if pending {
            return false;
        }
        self.document_highlights.key = None;
        true
    }

    /// `onDidChangeLanguage` for one model: a language block can turn the setting off or on (the sweep
    /// above), and a completed result of the old language is retired even when both languages keep
    /// highlighting enabled. The editor, its version and the cursor are unchanged, so without this the
    /// sweep neither clears the active list nor starts a new query, and the old ranges stay eligible for
    /// same-model splits. Each editor of the model reevaluates its cursor against the new language, and
    /// the active query runs again on the next render.
    pub(super) fn occurrences_highlight_language_changed(&mut self, scheme: &str, path: &Path) {
        self.occurrences_highlight_setting_changed();
        let values: Vec<(u32, bool)> = self
            .editors
            .code_editors()
            .chain(self.editors.other_groups.iter().flat_map(|group| &group.editors))
            .filter(|editor| editor.document().is(scheme, path))
            .map(|editor| (editor.model_id, self.editor_option(editor, &OCCURRENCES_HIGHLIGHT) == "off"))
            .collect();
        let active = self.editors.active().filter(|editor| editor.document().is(scheme, path)).map(|editor| editor.model_id);
        if active.is_some() {
            self.document_highlights.key = None;
            self.document_highlights.ranges.clear();
            self.document_highlights._request = None;
        }
        for (id, off) in values {
            let editor = match self.editors.code_editor_mut(id) {
                Some(editor) => Some(editor),
                None => self.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).find(|editor| editor.model_id == id),
            };
            if let Some(editor) = editor.filter(|editor| editor.document().is(scheme, path)) {
                editor.occurrences_highlight_off = off;
                if off {
                    editor.clear_highlights();
                } else {
                    editor.refresh_highlights();
                }
            }
        }
    }

    /// After a settings change, each editor takes its own `editor.occurrencesHighlight` value, language
    /// overrides included: one the value turns `off` loses its highlights even in an inactive group showing
    /// another file, which the same-model share below never reaches, and whatever order blur events ran in.
    /// One the value turns back on refreshes at once: an inactive group can become active without a cursor
    /// move or a text focus event (`activate_group` alone does not focus), so nothing else would query it.
    /// Once per change, not per frame: the settings are read for every editor here and nowhere else.
    fn sweep_occurrences_highlight_off(&mut self) {
        // The active editor is left to `refresh_document_highlights` below, which also refreshes it when the
        // setting turns back on.
        let active = self.editors.active().map(|editor| editor.model_id);
        let values: Vec<(u32, bool)> = self
            .editors
            .code_editors()
            .chain(self.editors.other_groups.iter().flat_map(|group| &group.editors))
            .filter(|editor| Some(editor.model_id) != active)
            .map(|editor| (editor.model_id, self.editor_option(editor, &OCCURRENCES_HIGHLIGHT) == "off"))
            .collect();
        for (id, off) in values {
            let editor = match self.editors.code_editor_mut(id) {
                Some(editor) => Some(editor),
                None => self.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).find(|editor| editor.model_id == id),
            };
            if let Some(editor) = editor {
                let was_off = std::mem::replace(&mut editor.occurrences_highlight_off, off);
                if off {
                    editor.clear_highlights();
                } else if was_off {
                    editor.refresh_highlights();
                }
            }
        }
    }

    /// A host edit of an editor (a selection above all) can change that editor's own highlights while it is a
    /// recipient of the share below, which the cache cannot see: the next render shares again.
    pub(super) fn invalidate_shared_highlights(&mut self) {
        self.document_highlights.shared = None;
    }

    /// `renderDecorations`: every code editor of the queried model draws its occurrences, the quick diff peek's
    /// embedded editor of the file among them, and so does the same file's editor in an inactive group, which
    /// would otherwise keep stale highlights when the setting turns `off`.
    fn share_highlights_with_model_editors(&mut self) {
        // While a provider query runs the active editor's highlights are taken, a temporary empty state:
        // sharing it would strip an enabled split of its own textual fallback, which nothing restores if the
        // active editor switches away before the answer. The answer changes the generation and shares then.
        if self.document_highlights._request.is_some() {
            return;
        }
        let Some(active) = self.editors.active() else { return };
        let off = active.occurrences_highlight_off;
        let model = active.model.clone();
        let key = (active.model_id, active.text_model().version_id, off, active.highlights_generation);
        // The recipients, in the order they are written below: the active group's other editors of the model,
        // then the inactive groups' editors of it. Compared against the cache as an iterator, so an unchanged
        // frame allocates nothing and compares no occurrence.
        if let Some((model_id, version, shared_off, generation, targets)) = &self.document_highlights.shared
            && (*model_id, *version, *shared_off, *generation) == key
            && targets.iter().copied().eq(self.editors.code_editors().filter(|editor| editor.model_id != key.0 && std::rc::Rc::ptr_eq(&editor.model, &model)).map(|editor| (editor.model_id, editor.highlights_generation)).chain(self.editors.other_groups.iter().flat_map(|group| &group.editors).filter(|editor| std::rc::Rc::ptr_eq(&editor.model, &model)).map(|editor| (editor.model_id, editor.highlights_generation))))
        {
            return;
        }
        let targets: Vec<u32> = self.editors.code_editors().filter(|editor| editor.model_id != key.0 && std::rc::Rc::ptr_eq(&editor.model, &model)).map(|editor| editor.model_id).chain(self.editors.other_groups.iter().flat_map(|group| &group.editors).filter(|editor| std::rc::Rc::ptr_eq(&editor.model, &model)).map(|editor| editor.model_id)).collect();
        let highlights = self.editors.active().expect("checked above").highlights.clone();
        let mut shared = Vec::with_capacity(targets.len());
        for id in &targets {
            let editor = match self.editors.code_editor_mut(*id) {
                Some(editor) => Some(editor),
                None => self.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).find(|editor| editor.model_id == *id),
            };
            // The lookup is by id, and an id can outlive the model it was collected for (a peek editor keeps
            // its id across files): only an editor still showing the active model receives its positions,
            // never an editor of another file the active model switched away from or to. Its generation is
            // recorded either way, so the cache stays stable until that editor changes its own highlights.
            let generation = match editor {
                Some(editor) => {
                    if std::rc::Rc::ptr_eq(&editor.model, &model) {
                        editor.set_highlights(highlights.clone());
                        editor.occurrences_highlight_off = off;
                    }
                    editor.highlights_generation
                }
                None => 0,
            };
            shared.push((*id, generation));
        }
        self.document_highlights.shared = Some((key.0, key.1, key.2, key.3, shared));
    }

    /// A pending query abandoned by a model switch never answers into its recipients: the share below
    /// only reaches the new model's editors, so every editor of the old model takes its own textual
    /// occurrences again instead of keeping the previous cursor's published marks (the former active
    /// editor, whose highlights the query took, among them). An editor the share never reached has no
    /// marks to lose: its flag is still the suppressed start, and the refresh only clears the empty list.
    fn reconcile_abandoned_highlights(&mut self, model: &SharedModel) {
        let mut ids: Vec<u32> = Vec::new();
        for editor in self.editors.code_editors().chain(self.editors.other_groups.iter().flat_map(|group| &group.editors)) {
            if std::rc::Rc::ptr_eq(&editor.model, model) && !ids.contains(&editor.model_id) {
                ids.push(editor.model_id);
            }
        }
        for id in ids {
            let editor = match self.editors.code_editor_mut(id) {
                Some(editor) => Some(editor),
                None => self.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).find(|editor| editor.model_id == id),
            };
            // The lookup is by id, which can outlive the model it was collected for.
            if let Some(editor) = editor.filter(|editor| std::rc::Rc::ptr_eq(&editor.model, model)) {
                editor.refresh_highlights();
            }
        }
    }

    fn run_document_highlights(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.active() else { return };
        let head = editor.selection().head;
        let key = Some((editor.model_id, editor.text_model().version_id, head));
        let model_changed = self.document_highlights.model.as_ref().is_some_and(|previous| previous.strong_count() == 0 || previous.as_ptr() != std::rc::Rc::as_ptr(&editor.model));
        let model = (self.document_highlights.model.is_none() || model_changed).then(|| std::rc::Rc::downgrade(&editor.model));
        if model_changed {
            // Another model is active: the stored ranges are the old file's positions and the pending
            // query is abandoned, both dropped before the inside check below could write the old
            // ranges into the new file at a cursor they happen to contain. The same model's ranges
            // stay reusable, a split of it taking over included.
            let previous = self.document_highlights.model.take().expect("checked above");
            self.document_highlights.ranges.clear();
            self.document_highlights.key = None;
            self.document_highlights.returned = None;
            if self.document_highlights._request.take().is_some()
                && let Some(previous) = previous.upgrade()
            {
                self.reconcile_abandoned_highlights(&previous);
            }
        }
        if let Some(model) = model {
            self.document_highlights.model = Some(model);
        }
        if self.document_highlights.key == key {
            return;
        }
        self.document_highlights.key = key;
        let focused = self.editor_focus.is_focused(window);
        // `_run` without text focus and without a query (the cursor moved from the Outline): nothing highlighted.
        if !focused && !self.document_highlights.has_query {
            self.editors.active_mut().expect("checked above").clear_highlights();
            self.document_highlights.ranges.clear();
            self.document_highlights._request = None;
            return;
        }
        let editor = self.editors.active().expect("checked above");
        // No textual word at the cursor: the query is cleared (`_stopAll`).
        if editor.highlights.is_empty() {
            self.document_highlights.ranges.clear();
            self.document_highlights._request = None;
            return;
        }
        let inside = self.document_highlights.ranges.iter().any(|(line, columns, _)| *line == head.line && columns.start <= head.column && head.column <= columns.end);
        if inside {
            let ranges = self.document_highlights.ranges.iter().map(|(line, columns, _)| (*line, columns.clone())).collect();
            self.editors.active_mut().expect("checked above").set_highlights(ranges);
            return;
        }
        let position = json!({ "lineNumber": head.line + 1, "column": utf16_column(&editor.document().lines[head.line], head.column) + 1 });
        let Some(request) = self.occurrences_at_position(editor, position) else {
            // No provider serves the model: the query state resets, the settings cache and the model stay.
            let off = self.document_highlights.off.take();
            let shared = self.document_highlights.shared.take();
            let model = self.document_highlights.model.take();
            self.document_highlights = DocumentHighlights { off, shared, model, ..DocumentHighlights::default() };
            return;
        };
        let editor = self.editors.active_mut().expect("checked above");
        let textual = editor.take_highlights();
        // The model the query was asked for, by identity: the key alone does not name it, a peek editor
        // keeps its id across files, so the answer is checked against this model, not the stored one a
        // render may already have moved to the next file.
        let model = std::rc::Rc::downgrade(&editor.model);
        self.document_highlights.ranges.clear();
        self.document_highlights._request = Some(cx.spawn(async move |workbench, cx| {
            let answer = request.await;
            let _ = workbench.update(cx, |workbench, cx| workbench.document_highlights_answered(key, model, answer, textual, cx));
        }));
    }

    fn document_highlights_answered(&mut self, key: Option<(u32, u32, Position)>, model: Weak<RefCell<TextModel>>, highlights: Option<Vec<Value>>, textual: Vec<(usize, Range<usize>)>, cx: &mut Context<Self>) {
        // The answer belongs to the model the query was asked for: a peek editor that switched files
        // before this reply keeps its id, and the new file can share the version and cursor, so the key
        // alone would accept the old file's ranges into it on either answer path. The render-time model
        // check runs too late to prevent that write, and when the new file has no provider the wrong
        // highlights would stay. Nothing is retired here either: the pending state is the render's to
        // reconcile the abandoned model's editors with, and a newer query's request is left running.
        let Some(editor) = self.editors.active_mut().filter(|editor| Some((editor.model_id, editor.text_model().version_id, editor.selection().head)) == key && model.upgrade().is_some_and(|model| std::rc::Rc::ptr_eq(&model, &editor.model))) else { return };
        // The matching request settled, on either answer path: sharing is suppressed only while it runs, so
        // the pending state clears here or same-model splits keep their previous occurrences for good. A
        // newer query's request (another key) is left running.
        if self.document_highlights.key == key {
            self.document_highlights._request = None;
        }
        if editor.occurrences_highlight_off {
            // `editor.occurrencesHighlight` turned `off` while the query ran: the setting handler already
            // suppressed every editor, and neither answer path writes marks the next render would only
            // clear again, which word highlight navigation could reach first. The query is retired, so
            // turning it back on asks again instead of reusing this answer's key.
            self.document_highlights.key = None;
            self.document_highlights.ranges.clear();
            self.document_highlights.has_query = false;
            return;
        }
        let Some(highlights) = highlights else {
            editor.set_highlights(textual);
            return cx.notify();
        };
        let document = editor.document();
        let lines = &document.lines;
        let mut ranges = Vec::new();
        for highlight in &highlights {
            let range = &highlight["range"];
            let number = |key: &str| range[key].as_u64().map(|value| value as usize - 1);
            let (Some(start_line), Some(start), Some(end_line), Some(end)) = (number("startLineNumber"), number("startColumn"), number("endLineNumber"), number("endColumn")) else { continue };
            let kind = highlight["kind"].as_u64().unwrap_or(1);
            for line in start_line..=end_line.min(lines.len() - 1) {
                let from = if line == start_line { char_column(&lines[line], start) } else { 0 };
                let to = if line == end_line { char_column(&lines[line], end) } else { lines[line].chars().count() };
                ranges.push((line, from..to, kind));
            }
        }
        drop(document);
        editor.set_highlights(ranges.iter().map(|(line, columns, _)| (*line, columns.clone())).collect());
        self.document_highlights.ranges = ranges;
        cx.notify();
    }

    /// The overview ruler lines of the word highlights by kind: Text, Read (and no kind), Write, with their colors.
    pub(super) fn word_highlight_ruler_lines(&self, editor: &OpenEditor) -> [(Vec<(usize, usize)>, Rgba); 3] {
        let mut lines = [Vec::new(), Vec::new(), Vec::new()];
        let ranges = &self.document_highlights.ranges;
        // The editor's highlights are usually the provider's ranges in their order: read the kinds off them.
        let same = editor.highlights.len() == ranges.len() && editor.highlights.iter().zip(ranges).all(|((line, columns), (other, range, _))| line == other && columns == range);
        if same {
            for (line, _, kind) in ranges {
                lines[(*kind).min(2) as usize].push((*line, *line));
            }
        } else {
            // A word on every line of a long file gives thousands of highlights: one map, not a scan per highlight.
            let mut kinds = std::collections::HashMap::new();
            for (line, range, kind) in ranges {
                kinds.entry((*line, range)).or_insert(*kind);
            }
            for (line, columns) in &editor.highlights {
                let kind = kinds.get(&(*line, columns)).copied().unwrap_or(TEXT);
                lines[kind.min(2) as usize].push((*line, *line));
            }
        }
        let [text, read, write] = lines;
        [
            (text, self.color("editorOverviewRuler.wordHighlightTextForeground")),
            (read, self.color("editorOverviewRuler.wordHighlightForeground")),
            (write, self.color("editorOverviewRuler.wordHighlightStrongForeground")),
        ]
    }

    /// highlightDecorations.ts: `wordHighlightStrong` for Write, `wordHighlightText` for Text and the textual
    /// provider, `wordHighlight` for Read and no kind; background and border.
    pub(super) fn word_highlight_colors(&self, line: usize, columns: &Range<usize>) -> (Option<Rgba>, Option<Rgba>) {
        let (background, border) = match self.word_highlight_kind(line, columns) {
            TEXT => ("editor.wordHighlightTextBackground", "editor.wordHighlightTextBorder"),
            WRITE => ("editor.wordHighlightStrongBackground", "editor.wordHighlightStrongBorder"),
            _ => ("editor.wordHighlightBackground", "editor.wordHighlightBorder"),
        };
        (self.theme.color(background), self.theme.color(border))
    }

    fn word_highlight_kind(&self, line: usize, columns: &Range<usize>) -> u64 {
        self.document_highlights.ranges.iter().find(|(other, range, _)| *other == line && range == columns).map_or(TEXT, |(_, _, kind)| *kind)
    }
}

/// textualHighlightProvider.ts: the whole-word occurrences of the word at a 1-based UTF-16 position, kind Text.
fn textual_highlights(editor: &OpenEditor, languages: &crate::languages::Languages, position: &Value) -> Vec<Value> {
    let document = editor.document();
    let lines = &document.lines;
    let line = (position["lineNumber"].as_u64().unwrap_or(1) as usize).saturating_sub(1).min(lines.len() - 1);
    let column = char_column(&lines[line], (position["column"].as_u64().unwrap_or(1) as usize).saturating_sub(1));
    let Some(word) = document.word_at(languages, line, column) else { return Vec::new() };
    let word: String = lines[line].chars().skip(word.start).take(word.len()).collect();
    let mut highlights = Vec::new();
    for (line, columns) in crate::editor::word_occurrences(lines, &word) {
        let text = &lines[line];
        let range = json!({ "startLineNumber": line + 1, "startColumn": utf16_column(text, columns.start) + 1, "endLineNumber": line + 1, "endColumn": utf16_column(text, columns.end) + 1 });
        highlights.push(json!({ "range": range, "kind": TEXT }));
    }
    highlights
}

/// `coalesce` and `mergeHighlights`: the arrays answered, without a second highlight of the same range. Upstream
/// leaves the textual provider out of a merge when another provider matches, so no answer is no highlights.
fn merge_highlights(answers: Vec<Answer>) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::new();
    for answer in answers {
        let Ok(Ok(Value::Array(highlights))) = answer else { continue };
        for highlight in highlights {
            if !merged.iter().any(|other| other["range"] == highlight["range"]) {
                merged.push(highlight);
            }
        }
    }
    merged
}

#[cfg(test)]
mod tests;
