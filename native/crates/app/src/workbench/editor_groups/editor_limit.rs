//! `workbench.editor.limit` (editorsObserver.ts `ensureOpenedEditorsLimit`): when an editor opens past the limit,
//! the least recently active editors close, never a dirty or sticky one or the editor that just opened.

use gpui::Context;

use super::super::Workbench;

/// editorsObserver.ts `IEditorIdentifier`: a group and the model id of one of its editors.
type EditorKey = (u32, u32);

/// The part options `limit` (editor.ts `IEditorPartLimitOptions`), read from the settings.
struct Limit {
    value: usize,
    per_editor_group: bool,
    exclude_dirty: bool,
}

impl Workbench {
    /// editorsObserver.ts `onGroupModelChange` on `EDITOR_OPEN`: each editor opened since the last call checks the
    /// limit in its group, the editor itself excluded. Without the limit on, it only forgets the opened editors.
    /// `editors_changed` calls it first, so the rest of the update sees the editors that stay.
    pub(in super::super) fn ensure_opened_editors_limit(&mut self) {
        let opened = std::mem::take(&mut self.editors.opened);
        let Some(limit) = self.editor_limit() else { return };
        for (group, model) in opened {
            self.enforce_editor_limit(&limit, Some((group, model)), Some(group));
        }
    }

    /// editorsObserver.ts `onDidChangeEditorPartOptions`: a change to `workbench.editor.limit` checks every group,
    /// the active group's active editor excluded.
    pub(in super::super) fn editor_limit_changed(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.editor_limit() else { return };
        let exclude = self.editors.active_tab_id().map(|model| (self.editors.id, model));
        if self.enforce_editor_limit(&limit, exclude, None) {
            self.editors_changed(cx);
        }
    }

    /// `ensureOpenedEditorsLimit`'s early return: the limit applies when it is enabled with a positive value.
    fn editor_limit(&self) -> Option<Limit> {
        if self.setting("workbench.editor.limit.enabled") != true {
            return None;
        }
        let value = self.setting("workbench.editor.limit.value").as_f64().filter(|value| *value > 0.0)? as usize;
        Some(Limit { value, per_editor_group: self.setting("workbench.editor.limit.perEditorGroup") == true, exclude_dirty: self.setting("workbench.editor.limit.excludeDirty") == true })
    }

    /// `ensureOpenedEditorsLimit`: with `perEditorGroup` the editors of `group` (every group in turn without one),
    /// otherwise the editors of all groups. Answers whether an editor closed.
    fn enforce_editor_limit(&mut self, limit: &Limit, exclude: Option<EditorKey>, group: Option<u32>) -> bool {
        let groups = self.editors.group_ids_mru().into_iter().filter(|id| self.part_of_group(*id).is_some()).collect::<Vec<_>>();
        if limit.per_editor_group {
            let groups = match group {
                Some(group) => groups.into_iter().filter(|id| *id == group).collect(),
                None => groups,
            };
            let mut closed = false;
            for group in groups {
                let editors = self.editors_for_limit(&[group]);
                closed |= self.close_editors_past_limit(limit, editors, exclude);
            }
            closed
        } else {
            let editors = self.editors_for_limit(&groups);
            self.close_editors_past_limit(limit, editors, exclude)
        }
    }

    /// The editors of `groups` most recently active first, each with whether it is dirty and whether it is sticky.
    /// shortcut: across groups the order is the groups' MRU, then each group's editors by recency, as
    /// `edt mru` lists them; editorsObserver.ts `mostRecentEditorsMap` interleaves the groups' editors by when each
    /// was last active.
    fn editors_for_limit(&self, groups: &[u32]) -> Vec<(EditorKey, bool, bool)> {
        let mut editors = Vec::new();
        for &group in groups {
            for editor in self.editors.group_editors_by_recency(group) {
                editors.push(((group, editor.model_id), self.editor_shows_dirty(editor), editor.sticky));
            }
        }
        editors
    }

    /// `doEnsureOpenedEditorsLimit`: with `excludeDirty` a dirty editor does not count; the least recently active
    /// editors that are clean, not sticky and not `exclude` close until the count is at the limit. Answers whether
    /// an editor closed.
    fn close_editors_past_limit(&mut self, limit: &Limit, editors: Vec<(EditorKey, bool, bool)>, exclude: Option<EditorKey>) -> bool {
        let counting: Vec<_> = editors.into_iter().filter(|(_, dirty, _)| !(limit.exclude_dirty && *dirty)).collect();
        if counting.len() <= limit.value {
            return false;
        }
        let closable = counting.iter().rev().filter(|(key, dirty, sticky)| !dirty && !sticky && Some(*key) != exclude);
        let mut to_close: Vec<(u32, Vec<u32>)> = Vec::new();
        for ((group, model), _, _) in closable.take(counting.len() - limit.value) {
            match to_close.iter_mut().find(|(found, _)| found == group) {
                Some((_, models)) => models.push(*model),
                None => to_close.push((*group, vec![*model])),
            }
        }
        let closed = !to_close.is_empty();
        for (group, models) in to_close {
            let emptied = self.with_group(group, |workbench| {
                for model in models {
                    if let Some(index) = workbench.editors.editors.iter().position(|editor| editor.model_id == model) {
                        workbench.editors.close(index);
                    }
                }
                std::mem::take(&mut workbench.editors.closed_last_editor)
            });
            if emptied {
                self.close_group_if_empty(group);
            }
        }
        closed
    }
}
