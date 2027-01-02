//! Linux's editor selection (codeEditor/electron-browser/selectionClipboard.ts).
//! GPUI owns the seat. The regular clipboard and its paste metadata stay separate.

use std::{collections::HashMap, time::Duration};

use futures::channel::oneshot;
use gpui::{ClipboardItem, Context, MouseDownEvent, MouseUpEvent, Pixels, Point, Task, Window, px};
use serde_json::Value;

use super::editor_options::SELECTION_CLIPBOARD;
use super::editor_view::MouseDown;
use super::Workbench;
use crate::commands::Outcome;
use crate::editor::{OpenEditor, Position};

#[derive(Default)]
pub(super) struct SelectionClipboard {
    pending: HashMap<(u32, u32), Task<()>>,
    press: Option<Press>,
}

struct Press {
    group: u32,
    model: u32,
    caret: Position,
    origin: Point<Pixels>,
    dragged: bool,
    plain_click: bool,
}

impl Press {
    fn moved(&mut self, position: Point<Pixels>) {
        let delta = position - self.origin;
        self.dragged |= delta.x.abs() > px(4.) || delta.y.abs() > px(4.);
    }
}

impl Workbench {
    /// Each code editor has its own scheduler. In particular with_host_editor
    /// restores the active group before the timer for another split runs.
    pub(super) fn primary_selection_changed(&mut self, source: &str, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.active() else { return };
        let key = (self.editors.id, editor.model_id);
        if !self.selection_clipboard.pending.is_empty() {
            self.selection_clipboard.pending.remove(&key);
        }
        if editor.selection().is_empty() || source == "restoreState" || (source == "mouse" && self.selecting_text.is_some()) {
            return;
        }
        let task = cx.spawn(async move |workbench, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.selection_clipboard.pending.remove(&key);
                let (group, model) = key;
                let editor = if workbench.editors.id == group {
                    workbench.editors.editor_by_id(model)
                } else {
                    workbench.editors.group(group).and_then(|group| {
                        group.editors.iter().chain(workbench.editors.side_editors()).find(|editor| editor.model_id == model)
                    })
                };
                if let Some(editor) = editor {
                    workbench.publish_primary_selection(editor, cx);
                }
            });
        });
        self.selection_clipboard.pending.insert(key, task);
    }

    pub(super) fn publish_primary_selection(&self, editor: &OpenEditor, cx: &mut Context<Self>) {
        if !editor.selection().is_empty() && self.editor_option(editor, &SELECTION_CLIPBOARD) && let Some(text) = editor.primary_selection_text() {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
    }

    /// The enabled middle button follows the same selection and multi-cursor
    /// rules as a left press. Only an unmodified single click may paste.
    pub(super) fn begin_primary_paste(&mut self, position: Position, visible: f32, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.selecting_text = Some(MouseDown { count: event.click_count, on_gutter: false });
        self.dispatch_mouse(position, visible, event.modifiers, event.modifiers.shift, event.click_count, true, cx);
        let Some(editor) = self.editors.active() else { return };
        self.selection_clipboard.press = Some(Press {
            group: self.editors.id, model: editor.model_id, caret: editor.selection().head,
            origin: event.position, dragged: false, plain_click: event.click_count == 1 && event.modifiers == gpui::Modifiers::default(),
        });
    }

    /// Small movements belong to this press, even before it becomes a drag.
    pub(super) fn primary_pressed(&self) -> bool {
        self.selection_clipboard.press.is_some()
    }

    /// Stay in selection mode even when the pointer returns to the press location.
    pub(super) fn primary_drag(&mut self, position: Point<Pixels>) -> bool {
        let Some(press) = self.selection_clipboard.press.as_mut() else { return false };
        press.moved(position);
        press.dragged
    }

    pub(super) fn cancel_primary_paste(&mut self, group: u32, model: u32) {
        if self.selection_clipboard.press.as_ref().is_some_and(|press| press.group == group && press.model == model) {
            self.selection_clipboard.press = None;
        }
    }

    pub(super) fn finish_primary_paste(&mut self, line: usize, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut press) = self.selection_clipboard.press.take() else { return };
        press.moved(event.position);
        if press.group != self.editors.id || !self.row_line_active(press.model, line) || !self.editor_focus.is_focused(window) {
            return;
        }
        self.end_text_selection(cx);
        // Revealing the caret can scroll a different row under a stationary pointer.
        // The original caret must still be active, even if the release row changed.
        if press.plain_click && !press.dragged && self.active_editor_option(&SELECTION_CLIPBOARD)
            && self.editors.active().is_some_and(|editor| editor.selection().is_empty() && editor.selection().head == press.caret)
        {
            drop(self.paste_primary_selection(window, cx));
        }
    }

    /// An explicit command may target a writable active editor with focus in
    /// the Explorer. A mouse paste additionally checks text focus on release.
    pub(super) fn paste_primary_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.editors.active().is_none() || self.edit_blocked(true, cx) {
            return Outcome::done();
        }
        let editor = self.editors.active().unwrap();
        // A peek keeps its editor id across files. Each model it shows gets a fresh peek_preview.
        let target = (self.editors.id, editor.model_id, editor.peek_preview, editor.text_model().version_id, editor.selection_generation);
        let selections = editor.selections.clone();
        let focus = window.focused(cx);
        let read = cx.read_primary_text_async();
        let (done, pending) = oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let Some(text) = read.await else {
                let _ = done.send(Ok(Value::Null));
                return;
            };
            let outcome = workbench.update_in(cx, |workbench, window, cx| {
                let Some(editor) = workbench.editors.active() else { return Outcome::done() };
                let current = (workbench.editors.id, editor.model_id, editor.peek_preview, editor.text_model().version_id, editor.selection_generation);
                if current != target || editor.selections != selections
                    || !window.is_window_active() || window.focused(cx) != focus || workbench.edit_blocked(true, cx)
                {
                    return Outcome::done();
                }
                workbench.default_paste(&text, &Value::Null, cx)
            });
            let result = match outcome {
                Ok(Outcome::Ready(result)) => result,
                Ok(Outcome::Pending(reply)) => reply.await.unwrap_or(Ok(Value::Null)),
                Err(_) => Ok(Value::Null),
            };
            let _ = done.send(result);
        }).detach();
        Outcome::Pending(pending)
    }
}
