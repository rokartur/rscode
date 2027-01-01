//! Linux's editor selection (codeEditor/electron-browser/selectionClipboard.ts).
//! The native editor has no browser to paste PRIMARY on release. Use GPUI's seat
//! for both directions and keep the ordinary clipboard and its metadata separate.

use std::time::Duration;

use gpui::{ClipboardItem, Context, MouseUpEvent, Pixels, Point, Task, Window, px};
use serde_json::Value;

use super::Workbench;
use crate::editor::Position;
use super::editor_options::SELECTION_CLIPBOARD;

#[derive(Default)]
pub(super) struct SelectionClipboard {
    pending: Option<Task<()>>,
    press: Option<Press>,
}

struct Press {
    group: u32,
    model: u32,
    caret: Position,
    origin: Point<Pixels>,
}

impl Workbench {
    /// Coalesce keyboard changes as SelectionClipboard does. For mouse selections
    /// the release publishes immediately, without copying on every drag event.
    pub(super) fn primary_selection_changed(&mut self, source: &str, cx: &mut Context<Self>) {
        self.selection_clipboard.pending = None;
        if source == "restoreState" || (source == "mouse" && self.selecting_text.is_some()) {
            return;
        }
        let Some(editor) = self.editors.active() else { return };
        if editor.selection().is_empty() {
            return;
        }
        let (group, model) = (self.editors.id, editor.model_id);
        self.selection_clipboard.pending = Some(cx.spawn(async move |workbench, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let _ = workbench.update(cx, |workbench, cx| {
                if workbench.editors.id == group && workbench.editors.active().is_some_and(|editor| editor.model_id == model) {
                    workbench.publish_primary_selection(cx);
                }
            });
        }));
    }

    pub(super) fn publish_primary_selection(&self, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.active() else { return };
        if !editor.selection().is_empty() && self.editor_option(editor, &SELECTION_CLIPBOARD) && let Some(text) = editor.primary_selection_text() {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
    }

    /// viewController.ts dispatchMouse: on Linux a middle press places the caret
    /// instead of starting column selection when selectionClipboard is enabled.
    pub(super) fn begin_primary_paste(&mut self, line: usize, visible: f32, origin: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if !self.active_editor_option(&SELECTION_CLIPBOARD) {
            return false;
        }
        self.click_text(line, visible, gpui::Modifiers::default(), false, 1, cx);
        let Some(editor) = self.editors.active() else { return false };
        self.selection_clipboard.press = Some(Press { group: self.editors.id, model: editor.model_id, caret: editor.selection().head, origin });
        true
    }

    pub(super) fn cancel_primary_paste(&mut self, group: u32, model: u32) {
        if self.selection_clipboard.press.as_ref().is_some_and(|press| press.group == group && press.model == model) {
            self.selection_clipboard.press = None;
        }
    }

    pub(super) fn finish_primary_paste(&mut self, line: usize, event: &MouseUpEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(press) = self.selection_clipboard.press.take() else { return };
        let delta = event.position - press.origin;
        if press.group != self.editors.id || press.caret.line != line || !self.row_line_active(press.model, line)
            || !self.editors.active().is_some_and(|editor| editor.selection().is_empty() && editor.selection().head == press.caret)
            || delta.x.abs() > px(4.) || delta.y.abs() > px(4.) || !self.editor_focus.is_focused(window)
            || !self.active_editor_option(&SELECTION_CLIPBOARD)
        {
            return;
        }
        self.paste_primary_selection(cx);
    }

    /// PasteSelectionClipboardAction sends plain text to Handler.Paste. In particular,
    /// an Explorer file list or line-copy metadata on CLIPBOARD must not affect it.
    pub(super) fn paste_primary_selection(&mut self, cx: &mut Context<Self>) {
        if self.editors.active().is_none() || self.edit_blocked(true, cx) {
            return;
        }
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()).filter(|text| !text.is_empty()) {
            drop(self.default_paste(&text, &Value::Null, cx));
        }
    }
}
