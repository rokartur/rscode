//! The selected tabs of an editor group (editorGroupModel.ts `selection`, multiEditorTabsControl.ts
//! `handleClickOrTouch`): Ctrl+click (Cmd on macOS) toggles a tab, Shift+click selects a range, and the tab commands act
//! on every selected tab when theirs is one (editorCommandsContext.ts `getMultiSelectContext`).

use std::path::PathBuf;

use serde_json::Value;

use super::Workbench;
use crate::diff_editor::Side;

/// The selection of one group by model ids. It ends when another editor than `active` turns the group's active one:
/// editorGroupModel.ts `openEditor` selects that editor alone (`end_tab_selections`).
pub(super) struct TabSelection {
    active: u32,
    inactive: Vec<u32>,
    /// `lastSingleSelectSelectedEditor`: the tab a Shift+click selects from.
    anchor: Option<u32>,
}

impl Workbench {
    /// `selectedEditors` of `group`: the model ids in tab order, the active editor alone without a multiple selection.
    pub(super) fn selected_tabs(&self, group: u32) -> Vec<u32> {
        let (tabs, active) = self.editors.group_tabs(group);
        let Some(active) = active.map(|active| tabs[active].model_id) else { return Vec::new() };
        let Some(inactive) = self.editor_groups.tab_selections.get(&group).filter(|selection| selection.active == active && !selection.inactive.is_empty()).map(|selection| &selection.inactive) else { return vec![active] };
        tabs.iter().map(|editor| editor.model_id).filter(|id| *id == active || inactive.contains(id)).collect()
    }

    /// Drops the selections of the groups where another editor is active now, so coming back does not bring them back,
    /// and the closed tabs of the others.
    pub(super) fn end_tab_selections(&mut self) {
        let editors = &self.editors;
        self.editor_groups.tab_selections.retain(|group, selection| {
            let (tabs, active) = editors.group_tabs(*group);
            selection.inactive.retain(|id| tabs.iter().any(|tab| tab.model_id == *id));
            active.is_some_and(|active| tabs[active].model_id == selection.active)
        });
    }

    /// How many other tabs of `group` are selected with the tab `model_id`. Each drawn tab asks for it, so it reads no tab.
    pub(super) fn selected_beside(&self, group: u32, model_id: u32) -> usize {
        let selection = self.editor_groups.tab_selections.get(&group);
        selection.filter(|selection| selection.active == model_id || selection.inactive.contains(&model_id)).map_or(0, |selection| selection.inactive.len())
    }

    /// The selected tabs of `group` when the tab `model_id` is one of several, it first (`moveCurrentEditorContextToFront`),
    /// else that tab alone.
    pub(super) fn tabs_with(&self, group: u32, model_id: u32) -> Vec<u32> {
        let mut tabs = self.selected_tabs(group);
        match tabs.iter().position(|id| *id == model_id) {
            Some(index) => tabs[..=index].rotate_right(1),
            None => tabs = vec![model_id],
        }
        tabs
    }

    /// `resolveCommandsContext`: `context_editor`, and with it the other selected tabs when it is selected.
    pub(super) fn context_tabs(&self, args: &[Value]) -> Vec<u32> {
        self.context_editor(args).map_or_else(Vec::new, |index| self.tabs_with(self.editors.id, self.editors.editors[index].model_id))
    }

    /// `context_tabs` as indices, in tab order.
    pub(super) fn context_editors(&self, args: &[Value]) -> Vec<usize> {
        self.tab_indices(&self.context_tabs(args))
    }

    /// Where `tabs` are in the active group, in tab order.
    pub(super) fn tab_indices(&self, tabs: &[u32]) -> Vec<usize> {
        self.editors.editors.iter().enumerate().filter(|(_, editor)| tabs.contains(&editor.model_id)).map(|(index, _)| index).collect()
    }

    /// files.ts `getMultiSelectedResources`: the resources of the selected tabs when `resource` is the one of several.
    pub(super) fn selected_tab_resources(&self, resource: &Value) -> Option<Vec<Side>> {
        let path = PathBuf::from(crate::uri::json_fs_path(resource));
        let scheme = resource["scheme"].as_str().unwrap_or("file");
        let group = self.editors.id;
        let tabs = self.selected_tabs(group);
        let editor = |id: &u32| self.editors.editors.iter().find(|editor| editor.model_id == *id).expect("a selected tab");
        let main = tabs.iter().find(|id| editor(id).document().scheme == scheme && editor(id).document().path == path).filter(|_| tabs.len() > 1)?;
        Some(self.tabs_with(group, *main).iter().map(|id| editor(id).document()).map(|document| Side { scheme: document.scheme.clone(), path: document.path.clone() }).collect())
    }

    /// A click on the active group's tab at `index`, with Shift (`range`) or Ctrl/Cmd (`toggle`). A plain one leaves it the only selected tab (the `MOUSE_UP` part).
    pub(super) fn select_tab(&mut self, index: usize, range: bool, toggle: bool) {
        let group = self.editors.id;
        let Some(active) = self.editors.active_index() else { return };
        let ids: Vec<u32> = self.editors.editors.iter().map(|editor| editor.model_id).collect();
        let (clicked, active) = (ids[index], ids[active]);
        let mut selected = self.selected_tabs(group);
        let anchor = self.editor_groups.tab_selections.get(&group).and_then(|selection| selection.anchor);
        if range {
            let anchor = anchor.filter(|anchor| selected.contains(anchor)).unwrap_or(active);
            let from = ids.iter().position(|id| *id == anchor).expect("a selected tab");
            // The run of selected tabs on the anchor's other side goes.
            let run: Vec<u32> = match from < index {
                true => ids[..from].iter().rev().take_while(|id| selected.contains(id)).copied().collect(),
                false => ids[from + 1..].iter().take_while(|id| selected.contains(id)).copied().collect(),
            };
            selected.retain(|id| !run.contains(id));
            selected.extend(&ids[from.min(index)..=from.max(index)]);
            self.set_selected_tabs(clicked, selected, Some(anchor));
        } else if toggle {
            if !selected.contains(&clicked) {
                return self.set_selected_tabs(clicked, selected, Some(clicked));
            }
            if selected.len() == 1 {
                return;
            }
            // The active tab leaves the selection: the most recent of the other selected ones is active then.
            let next = match clicked == active {
                true => self.editors.group_editors_by_recency(group).into_iter().map(|editor| editor.model_id).find(|id| *id != clicked && selected.contains(id)).expect("several tabs are selected"),
                false => active,
            };
            selected.retain(|id| *id != clicked);
            self.set_selected_tabs(next, selected, anchor);
        } else {
            self.set_selected_tabs(clicked, Vec::new(), anchor);
        }
    }

    /// `setSelection`.
    fn set_selected_tabs(&mut self, active: u32, mut inactive: Vec<u32>, anchor: Option<u32>) {
        let index = self.editors.editors.iter().position(|editor| editor.model_id == active).expect("a tab of the group");
        self.editors.activate(index);
        inactive.retain(|id| *id != active);
        let groups = self.editors.group_ids_mru();
        self.editor_groups.tab_selections.retain(|group, _| groups.contains(group));
        self.editor_groups.tab_selections.insert(self.editors.id, TabSelection { active, inactive, anchor });
    }
}

#[cfg(test)]
mod tests;
