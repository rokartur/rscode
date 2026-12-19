//! Session-local review. Never use Git reset/checkout: unrelated edits must survive.
use super::*;
use rscode_agent::checkpoint::{Checkpoint, MAX_BYTES, MAX_ENTRIES};
use std::{sync::Arc, time::Instant};
mod hunks;
pub(super) use hunks::Preview;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Reviews(Vec<Batch>);
struct Batch {
    id: String,
    root: PathBuf,
    turn: Instant,
    edits: Vec<Checkpoint>,
    index: usize,
    truncated: bool,
}
impl Reviews {
    pub(super) fn record(&mut self, id: &str, root: &PathBuf, turn: Instant, edit: Checkpoint) {
        self.0
            .retain(|b| b.id != id || (b.root == *root && b.turn == turn));
        let mut batch = self
            .0
            .iter()
            .position(|b| b.id == id)
            .map(|i| self.0.remove(i))
            .unwrap_or_else(|| Batch {
                id: id.into(),
                root: root.clone(),
                turn,
                edits: Vec::new(),
                index: 0,
                truncated: false,
            });
        batch.edits.push(edit);
        self.0.push(batch);
        while self.0.iter().map(|b| b.edits.len()).sum::<usize>() > MAX_ENTRIES
            || self
                .0
                .iter()
                .flat_map(|b| &b.edits)
                .map(Checkpoint::bytes)
                .sum::<usize>()
                > MAX_BYTES
        {
            let first = &mut self.0[0];
            first.edits.remove(0);
            first.truncated = true;
            first.index = 0;
            if first.edits.is_empty() {
                self.0.remove(0);
            }
        }
    }
}

impl AgentsWindow {
    pub(super) fn review_decision(
        &mut self,
        preview: &Arc<Preview>,
        index: usize,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        if self.undo_busy
            || !self.jobs.is_empty()
            || !self
                .changes
                .review
                .as_ref()
                .is_some_and(|(p, n)| Arc::ptr_eq(p, preview) && *n == index)
        {
            return;
        }
        let Some(owner) = self.workbench.upgrade() else {
            return;
        };
        let w = owner.read(cx);
        if w.agents.active_id() != Some(preview.id.as_str())
            || interaction::trusted_root(w).as_ref() != Some(&preview.root)
        {
            return;
        }
        let Some(i) =
            self.undo.0.iter().position(|b| {
                b.id == preview.id && b.turn == preview.turn && b.root == preview.root
            })
        else {
            return;
        };
        let used: usize = self
            .undo
            .0
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .flat_map(|(_, b)| &b.edits)
            .map(Checkpoint::bytes)
            .sum();
        let batch = &mut self.undo.0[i];
        if !preview.matches_batch(batch) {
            self.refresh_changes(cx);
            return;
        }
        match preview.decide(batch, index, keep, MAX_BYTES.saturating_sub(used)) {
            Err(err) => {
                self.errors.insert(preview.id.clone(), err);
            }
            Ok(()) => {
                self.errors.remove(&preview.id);
                if batch.edits.is_empty() {
                    self.undo.0.remove(i);
                    self.refresh_changes(cx);
                } else {
                    let next = Arc::new(Preview::new(batch, batch.index));
                    let n = index.min(next.count().saturating_sub(1));
                    batch.index = next.next(batch);
                    self.changes.show_hunk(next, n);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn review_bar(
        &self,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !self.jobs.is_empty() {
            return None;
        }
        let id = w.agents.active_id()?;
        let root = interaction::trusted_root(w)?;
        let batch = self.undo.0.iter().find(|b| b.id == id && b.root == root)?;
        let turn = batch.turn;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(c.description)
            .child(format!(
                "{} {}",
                batch.edits.len(),
                if batch.truncated {
                    "recent edits"
                } else {
                    "edits"
                }
            ));
        for action in ["Review next", "Keep all", "Undo last", "Reject all"] {
            if (action == "Review next" && self.workspace_owner.is_none())
                || (action == "Reject all" && (batch.truncated || batch.edits.len() == 1))
            {
                continue;
            }
            let id = id.to_owned();
            bar = bar.child(
                div()
                    .id(action)
                    .role(Role::Button)
                    .aria_label(action)
                    .cursor_pointer()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(c.stroke())
                    .bg(c.new_session_bg)
                    .px(px(8.))
                    .py(px(3.))
                    .text_color(c.new_session_fg)
                    .hover(move |d| d.bg(c.new_session_hover).text_color(c.foreground))
                    .child(action)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.undo_busy || !this.jobs.is_empty() {
                            return;
                        }
                        let Some(owner) = this.workbench.upgrade() else {
                            return;
                        };
                        let w = owner.read(cx);
                        if w.agents.active_id() != Some(&id) {
                            return;
                        }
                        let Some(i) = this.undo.0.iter().position(|b| {
                            b.id == id
                                && b.turn == turn
                                && Some(&b.root) == interaction::trusted_root(w).as_ref()
                        }) else {
                            return;
                        };
                        let batch = &mut this.undo.0[i];
                        match action {
                            "Review next" => {
                                let preview = Arc::new(Preview::new(batch, batch.index));
                                batch.index = preview.next(batch);
                                this.changes.show_hunk(preview, 0);
                                this.dock.active = Some(dock::Pane::Changes);
                            }
                            "Keep all" => {
                                this.undo.0.remove(i);
                            }
                            _ => {
                                let mut batch = this.undo.0.remove(i);
                                this.undo_busy = true;
                                let task = cx.background_executor().spawn(async move {
                                    let mut error = None;
                                    while let Some(edit) = batch.edits.last() {
                                        if let Err(e) =
                                            rscode_agent::tools::undo_edit(&batch.root, edit)
                                        {
                                            error = Some(format!(
                                                "Stopped at {}: {e}. {} edits remain.",
                                                edit.path(),
                                                batch.edits.len()
                                            ));
                                            break;
                                        }
                                        batch.edits.pop();
                                        if action == "Undo last" {
                                            break;
                                        }
                                    }
                                    batch.index = 0;
                                    (batch, error)
                                });
                                cx.spawn(async move |weak, cx| {
                                    let (batch, error) = task.await;
                                    let _ = weak.update(cx, |this, cx| {
                                        this.undo_busy = false;
                                        if let Some(e) = error {
                                            this.errors.insert(batch.id.clone(), e);
                                        } else {
                                            this.errors.remove(&batch.id);
                                        }
                                        if !batch.edits.is_empty() {
                                            this.undo.0.push(batch);
                                        }
                                        if this.dock.active == Some(dock::Pane::Changes) {
                                            this.refresh_changes(cx);
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        Some(bar)
    }
}
