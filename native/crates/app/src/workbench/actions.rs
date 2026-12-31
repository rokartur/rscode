//! Workbench actions in the command registry under their upstream ids: close, save and revert of the
//! editor group (editorActions.ts, fileActions.ts, fileCommands.ts).

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use futures::channel::oneshot;
use gpui::{Context, Window};
use serde_json::{Value, json};

use super::Workbench;
use super::lifecycle::ConfirmResult;
use super::host_requests::uri_parts;
use super::search_editor_view::SEARCH_EDITOR_SCHEME;
use super::text_files::SaveOptions;
use crate::commands::Outcome;

/// `MAX_CONFIRM_FILES` of platform/dialogs/common/dialogs.ts.
const MAX_CONFIRM_FILES: usize = 10;
/// editorService.ts `ACTIVE_GROUP`, as a `viewColumn` of `$moveTab`.
const ACTIVE_GROUP_COLUMN: i64 = -1;

impl Workbench {
    pub(super) fn register_workbench_actions(&mut self) {
        // fileCommands.ts: the editor an Open Editors row or a tab passes, else the active one.
        self.commands.register("workbench.action.files.save", |workbench, args, _, cx| {
            let saves = workbench.context_editor(&args).map(|index| workbench.save_editor(index, cx));
            when_saved(saves.into_iter().collect(), |_| Value::Null, cx)
        });
        // `saveAll` in fileCommands.ts (Alt+Cmd+S), the next in openEditorsView.ts, `saveFiles` in fileCommands.ts.
        for id in ["saveAll", "workbench.action.files.saveAll", "workbench.action.files.saveFiles"] {
            self.commands.register(id, |workbench, _, _, cx| {
                let saves = workbench.save_all_editors(true, cx);
                when_saved(saves, |_| Value::Null, cx)
            });
        }
        self.commands.register("workbench.action.toggleAutoSave", |workbench, _, _, cx| {
            workbench.toggle_auto_save();
            cx.notify();
            Outcome::done()
        });
        self.commands.register("workbench.action.files.revert", |workbench, args, _, cx| {
            if let Some(index) = workbench.context_editor(&args) {
                workbench.revert_and_close_untitled(vec![index], cx);
            }
            Outcome::done()
        });
        self.commands.register("_workbench.open", |workbench, args, window, cx| match &args[..] {
            [resource @ Value::Object(_), rest @ ..] => {
                let column_and_options = rest.first().cloned().unwrap_or_default();
                // editorCommands.ts: without options or a numeric column the opener service opens it, whose
                // EditorOpener reads a `#L<line>,<column>` fragment as the selection.
                if !column_and_options[0].is_number() && column_and_options[1].is_null() && resource["fragment"].as_str().is_some_and(|fragment| !fragment.is_empty()) {
                    if let Ok(uri) = crate::uri::Uri::from_json(resource) {
                        let (selection, uri) = super::opener::extract_selection(uri);
                        return workbench.open_with_resolver(&uri.to_json(), None, json!({ "selection": selection }), window, cx);
                    }
                }
                let mut options = mixin_open_context(rest.get(2), column_and_options[1].clone());
                if !column_and_options[0].is_null() {
                    options["position"] = column_and_options[0].clone();
                }
                let override_id = options["override"].as_str().map(str::to_owned);
                workbench.open_with_resolver(resource, override_id.as_deref(), options, window, cx)
            }
            _ => workbench.api_open_editor_resolving(args, window, cx),
        });
        self.commands.register("_workbench.openWith", |workbench, args, window, cx| {
            // `{ pinned: true, ...optionsArg }`
            let mut options = json!({ "pinned": true });
            if let Some(Value::Object(given)) = args.get(2).map(|column_and_options| &column_and_options[1]) {
                options.as_object_mut().expect("an object").extend(given.clone());
            }
            if let Some(column) = args.get(2).map(|column_and_options| &column_and_options[0]).filter(|column| !column.is_null()) {
                options["position"] = column.clone();
            }
            let resource = args.first().cloned().unwrap_or(Value::Null);
            let view_type = args.get(1).and_then(Value::as_str).unwrap_or("default").to_owned();
            workbench.open_with_resolver(&resource, Some(&view_type), options, window, cx)
        });
        self.commands.register("reopenActiveEditorWith", |workbench, args, window, cx| {
            workbench.reopen_active_editor_with(args.first().and_then(Value::as_str).map(str::to_owned), window, cx)
        });
        self.commands.register("workbench.action.reopenWithEditor", |workbench, _, window, cx| workbench.reopen_active_editor_with(None, window, cx));
        self.commands.register("workbench.action.reopenTextEditor", |workbench, _, window, cx| workbench.reopen_active_editor_with(Some(super::custom_editors::TEXT_EDITOR_ID.to_owned()), window, cx));
        self.commands.register("explorer.openWith", |workbench, args, window, cx| {
            if let Some(resource) = workbench.resource_for_command(&args, window) {
                workbench.show_open_with_picker_for(&resource, window, cx);
            }
            Outcome::done()
        });
        self.commands.register("vscode.open", |workbench, args, window, cx| workbench.execute_command("_workbench.open", args.into_iter().take(1).collect(), window, cx));
        self.commands.register("_workbench.revertAllDirty", |workbench, _, _, cx| {
            for group in workbench.editors.group_ids_mru() {
                workbench.with_group(group, |workbench| {
                    let dirty = workbench.dirty_editors();
                    workbench.revert_and_close_untitled(dirty, cx);
                });
            }
            workbench.revert_dirty_notebooks(cx);
            Outcome::done()
        });
        // editorActions.ts RevertAndCloseEditorAction: discard even when another group shows the
        // same model. A failed revert still closes the active tab without a save prompt.
        self.commands.register("workbench.action.revertAndCloseActiveEditor", |workbench, _, _, cx| {
            if let Some(index) = workbench.editors.active_index() {
                let active = [index];
                let dirty: &[usize] = if workbench.tab_is_dirty(index) { &active } else { &[] };
                workbench.discard_and_close(dirty, &active, cx);
            }
            Outcome::done()
        });
        self.commands.register("workbench.action.closeAllEditors", |workbench, _, window, cx| workbench.close_all_editors(window, cx));
        // editorCommands.ts: the group's mass closes leave its sticky editors (`excludeSticky: true`).
        self.commands.register("workbench.action.closeEditorsInGroup", |workbench, _, window, cx| workbench.close_editors(workbench.non_sticky_editors(), window, cx));
        // editorCommands.ts: these act on the editor a tab's context menu passes, else the active one.
        self.commands.register("workbench.action.closeActiveEditor", |workbench, args, window, cx| workbench.close_editor_handler(false, args, window, cx));
        self.commands.register("workbench.action.closeActivePinnedEditor", |workbench, args, window, cx| workbench.close_editor_handler(true, args, window, cx));
        self.commands.register("workbench.action.closeOtherEditors", |workbench, args, window, cx| {
            let Some(index) = workbench.context_editor(&args) else { return Outcome::done() };
            workbench.editors.pin(index);
            let others = workbench.non_sticky_editors().into_iter().filter(|other| *other != index).collect();
            workbench.close_editors(others, window, cx)
        });
        self.commands.register("workbench.action.closeEditorsToTheRight", |workbench, args, window, cx| {
            let Some(index) = workbench.context_editor(&args) else { return Outcome::done() };
            if let Some(active) = workbench.editors.active_index() {
                workbench.editors.pin(active);
            }
            let right = workbench.non_sticky_editors().into_iter().filter(|other| *other > index).collect();
            workbench.close_editors(right, window, cx)
        });
        // `closeEditors({ savedOnly: true })`: dirty editors stay, so nothing asks.
        self.commands.register("workbench.action.closeUnmodifiedEditors", |workbench, _, window, cx| {
            let saved = workbench.non_sticky_editors().into_iter().filter(|index| !workbench.tab_is_dirty(*index)).collect();
            workbench.close_editors(saved, window, cx)
        });
        // breadcrumbsControl.ts `CopyBreadcrumbPath`: the active editor's symbol path, `breadcrumbs.symbolPathSeparator` between.
        self.commands.register("breadcrumbs.copyPath", |workbench, _, _, cx| {
            let Some(editor) = workbench.editors.active() else { return Outcome::done() };
            let labels: Vec<String> = workbench.breadcrumb_symbols(editor).into_iter().filter(|(kind, _)| kind.is_some()).map(|(_, name)| name).collect();
            if !labels.is_empty() {
                let separator = workbench.setting("breadcrumbs.symbolPathSeparator");
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(labels.join(separator.as_str().unwrap_or("."))));
            }
            Outcome::done()
        });
        self.commands.register("workbench.action.pinEditor", |workbench, args, _, cx| {
            if let Some(index) = workbench.context_editor(&args) {
                workbench.editors.stick(index);
                workbench.editors_changed(cx);
            }
            Outcome::done()
        });
        self.commands.register("workbench.action.unpinEditor", |workbench, args, _, cx| {
            if let Some(index) = workbench.context_editor(&args) {
                workbench.editors.unstick(index);
                workbench.editors_changed(cx);
            }
            Outcome::done()
        });
        self.commands.register("workbench.action.keepEditor", |workbench, args, _, cx| {
            if let Some(index) = workbench.context_editor(&args) {
                workbench.editors.pin(index);
                workbench.editors_changed(cx);
            }
            Outcome::done()
        });
    }

    /// mainThreadWorkspace.ts `$save`: the editors of `uri` saved even when clean (`force`); the URI once saved.
    pub(crate) fn save_resource(&mut self, uri: &Value, cx: &mut Context<Self>) -> Outcome {
        let Ok((scheme, path)) = uri_parts(uri) else { return Outcome::done() };
        let indexes: Vec<usize> = (0..self.editors.editors.len()).filter(|index| self.editors.editors[*index].document().is(scheme, &path)).collect();
        let saves: Vec<_> = indexes.into_iter().map(|index| self.save_editor(index, cx)).collect();
        let uri = uri.clone();
        let saved_any = !saves.is_empty();
        when_saved(saves, move |all_saved| if all_saved && saved_any { uri } else { Value::Null }, cx)
    }

    /// mainThreadWorkspace.ts `$saveAll`: the dirty editors, untitled ones only with `include_untitled`; true once
    /// every one is saved.
    pub(crate) fn save_all(&mut self, include_untitled: bool, cx: &mut Context<Self>) -> Outcome {
        let saves = self.save_all_editors(include_untitled, cx);
        when_saved(saves, Value::Bool, cx)
    }

    /// editorService.ts `saveAll`: the dirty editors of every group, untitled ones only with `include_untitled`.
    pub(super) fn save_all_editors(&mut self, include_untitled: bool, cx: &mut Context<Self>) -> Vec<oneshot::Receiver<bool>> {
        let dirty: Vec<(u32, usize)> = self.dirty_editors_in_groups().into_iter().filter(|&(group, index)| include_untitled || self.editors.editor_model(&self.group_editors(group)[index]).document().scheme != "untitled").collect();
        let mut saves: Vec<_> = dirty.into_iter().map(|(group, index)| self.with_group(group, |workbench| workbench.save_editor(index, cx))).collect();
        saves.extend(self.save_dirty_notebooks(cx));
        saves
    }

    pub(super) fn dirty_editors(&self) -> Vec<usize> {
        (0..self.editors.editors.len()).filter(|index| self.editors.editor_model(&self.editors.editors[*index]).is_dirty()).collect()
    }

    /// The dirty editors of every group as (group, index in the group), each working copy once: a file open in two
    /// groups is one model.
    pub(super) fn dirty_editors_in_groups(&self) -> Vec<(u32, usize)> {
        let mut seen = Vec::new();
        let mut dirty = Vec::new();
        for group in self.editors.group_ids_mru() {
            for (index, editor) in self.group_editors(group).iter().enumerate().filter(|(_, editor)| self.editors.editor_model(editor).is_dirty()) {
                let document = self.editors.editor_model(editor).document();
                let key = (document.scheme.clone(), document.path.clone());
                if !seen.contains(&key) {
                    seen.push(key);
                    dirty.push((group, index));
                }
            }
        }
        dirty
    }

    /// The editors of `group` in tab order, the active group's included.
    pub(super) fn group_editors(&self, group: u32) -> &[crate::editor::OpenEditor] {
        self.editors.group(group).map_or(&self.editors.editors, |group| &group.editors)
    }

    /// dirtyFilesIndicator.ts: the explorer's badge counts the dirty working copies, each resource once (a split
    /// editor's copy in another group is the same working copy), notebooks included.
    pub(super) fn dirty_working_copy_count(&self) -> u64 {
        let text_editors = self.editors.all_editors().filter(|editor| editor.document().scheme != crate::notebook::NOTEBOOK_EDITOR_SCHEME);
        let mut resources: Vec<_> = text_editors.filter(|editor| editor.is_dirty()).map(|editor| (editor.document().scheme.clone(), editor.document().path.clone())).collect();
        resources.sort_unstable();
        resources.dedup();
        let notebooks = self.host.notebooks.models.iter().filter(|model| model.dirty).count();
        (resources.len() + notebooks) as u64
    }

    /// The active group's editors after its sticky ones (`getEditors(SEQUENTIAL, { excludeSticky: true })`).
    fn non_sticky_editors(&self) -> Vec<usize> {
        (self.editors.sticky_count()..self.editors.editors.len()).collect()
    }

    /// editorCommands.ts `closeEditorHandler`: from a keybinding or a menu without context, a sticky active editor
    /// stays (`workbench.editor.preventPinnedEditorClose` `keyboard` or `keyboardAndMouse`) and the most recent
    /// non-sticky editor of its group, else of any group, opens instead.
    fn close_editor_handler(&mut self, force_close_sticky: bool, args: Vec<Value>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let prevent = self.setting("workbench.editor.preventPinnedEditorClose");
        let keep_sticky = !force_close_sticky && args.is_empty() && matches!(prevent.as_str(), Some("keyboard" | "keyboardAndMouse"));
        if keep_sticky && self.editors.active_tab().is_some_and(|editor| editor.sticky) {
            for group in self.editors.group_ids_mru() {
                let next = self.editors.group_editors_by_recency(group).into_iter().find(|editor| !editor.sticky).map(|editor| editor.model_id);
                let Some(model_id) = next else { continue };
                self.focus_group(group, window, cx);
                let index = self.editors.editors.iter().position(|editor| editor.model_id == model_id).expect("the group's editor");
                self.editors.activate(index);
                self.editors_changed(cx);
                return Outcome::done();
            }
        }
        let Some(index) = self.context_editor(&args) else { return Outcome::done() };
        if keep_sticky && self.editors.editors[index].sticky {
            return Outcome::done();
        }
        self.close_editors(vec![index], window, cx)
    }

    /// editorActions.ts `CloseAllEditorsAction`: every group closes its editors, the active one last.
    pub(super) fn close_all_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.leave_panel_group();
        // `pop` takes the least recent group first.
        let groups = self.editors.group_ids_mru();
        let keep = self.editors.id;
        self.close_editors_in_groups(groups, keep, window, cx)
    }

    /// mainThreadEditorTabs.ts `$moveTab`: the tab moves inside its group and is pinned; `index` past the tabs
    /// moves it last.
    pub(crate) fn move_tab(&mut self, id: &str, index: i64, view_column: i64, cx: &mut Context<Self>) -> Outcome {
        let Some((group, from)) = self.find_tab(id, &[]) else {
            return Outcome::error(format!("Attempted to close tab with id {id} which does not exist"));
        };
        let columns = self.groups_in_grid_order();
        // editorGroupColumn.ts `columnToEditorGroup`: a column past the last adds a group beside it.
        let target = match view_column {
            ACTIVE_GROUP_COLUMN => self.editors.id,
            column if (column as usize) < columns.len() => columns[column as usize],
            _ => self.add_group_beside(self.side_by_side_direction()),
        };
        if target == group {
            self.with_group(group, |workbench| {
                let len = workbench.editors.editors.len() as i64;
                let index = if index < 0 || index > len { len } else { index };
                workbench.editors.move_editor(from, index as usize);
            });
        } else {
            let editor = self.with_group(group, |workbench| workbench.editors.take_editor(from));
            let model = editor.model_id;
            self.with_group(target, |workbench| {
                let len = workbench.editors.editors.len() as i64;
                let index = if index < 0 || index > len { len } else { index };
                workbench.insert_moved_editor(editor);
                // `moveEditor(..., { index })`: the moved tab lands at the host's index, not after the active one.
                // A sticky editor stays sticky (`sticky: isSticky` of the move), at most last among the sticky ones.
                if let Some(at) = workbench.editors.editors.iter().position(|open| open.model_id == model) {
                    let last = if workbench.editors.editors[at].sticky { workbench.editors.sticky_count() - 1 } else { workbench.editors.editors.len() - 1 };
                    workbench.editors.move_editor(at, (index as usize).min(last));
                }
            });
            self.close_group_if_empty(group);
        }
        self.editors_changed(cx);
        Outcome::done()
    }

    /// The group and index of the tab the host names `id`: the id the tab's dto was sent with, which for a diff,
    /// multi-diff, merge, webview, notebook, terminal or search tab is not the file editor id (mainThreadEditorTabs.ts
    /// looks a tab up in the same `_tabInfoLookup` it sent).
    /// `taken` holds the (group, index) pairs one request already matched, so a repeated id in one `$closeTab`
    /// consumes each matching tab once instead of resolving every entry to the first tab.
    fn find_tab(&self, id: &str, taken: &[(u32, usize)]) -> Option<(u32, usize)> {
        self.groups_in_grid_order().into_iter().find_map(|group| self.host.group_tab_dtos(&self.editors, group).iter().enumerate().find(|(index, tab)| tab["id"].as_str() == Some(id) && !taken.contains(&(group, *index))).map(|(index, _)| (group, index)))
    }

    /// mainThreadEditorTabs.ts `$closeTab`: the tabs named by `tab_ids` close group by group as `closeEditors` closes
    /// them, dirty ones after the save prompt; true when every group closed all of its.
    pub(crate) fn close_tabs(&mut self, tab_ids: &[Value], window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let mut closes: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut taken: Vec<(u32, usize)> = Vec::new();
        let mut all_found = true;
        for id in tab_ids {
            let Some((group, index)) = id.as_str().and_then(|id| self.find_tab(id, &taken)) else {
                all_found = false;
                continue;
            };
            taken.push((group, index));
            let tab = self.editors.group_tabs(group).0[index].model_id;
            match closes.iter_mut().find(|(found, _)| *found == group) {
                Some((_, tabs)) => tabs.push(tab),
                None => closes.push((group, vec![tab])),
            }
        }
        self.close_in_each_group(closes.into(), all_found, window, cx)
    }

    /// mainThreadEditorTabs.ts `$closeGroup`: each group closes all its editors, then closes as an empty group does.
    pub(crate) fn close_groups(&mut self, group_ids: &[Value], window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let groups = self.groups_in_grid_order();
        let closes = group_ids.iter().filter_map(Value::as_u64).map(|id| id as u32).filter(|id| groups.contains(id)).map(|group| (group, self.editors.group_tabs(group).0.iter().map(|tab| tab.model_id).collect()));
        self.close_in_each_group(closes.collect(), true, window, cx)
    }

    /// The groups in `closes` one after another, each waiting for the previous one's save prompt.
    fn close_in_each_group(&mut self, mut closes: VecDeque<(u32, Vec<u32>)>, all_closed: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let Some((group, tabs)) = closes.pop_front() else { return Outcome::Ready(Ok(Value::Bool(all_closed))) };
        // A tab can move to another group while an earlier group's save prompt waits: close it where it is
        // now instead of treating its absence from the original group as already closed. A tab in no group
        // is already closed.
        let mut indices = Vec::new();
        for tab in tabs {
            if let Some(index) = self.close_tab_index(group, tab) {
                indices.push(index);
            } else if let Some(now) = self.groups_in_grid_order().into_iter().find(|&other| other != group && self.close_tab_index(other, tab).is_some()) {
                match closes.iter_mut().find(|(found, _)| *found == now) {
                    Some((_, queued)) => queued.push(tab),
                    None => closes.push_back((now, vec![tab])),
                }
            }
        }
        if indices.is_empty() {
            return self.close_in_each_group(closes, all_closed, window, cx);
        }
        self.focus_group(group, window, cx);
        match self.close_and_report(indices, window, cx) {
            Outcome::Ready(closed) => self.close_in_each_group(closes, all_closed && closed == Ok(Value::Bool(true)), window, cx),
            Outcome::Pending(closing) => {
                let (sender, receiver) = oneshot::channel();
                cx.spawn_in(window, async move |workbench, cx| {
                    let closed = closing.await == Ok(Ok(Value::Bool(true)));
                    let rest = workbench.update_in(cx, |workbench, window, cx| workbench.close_in_each_group(closes, all_closed && closed, window, cx));
                    let result = match rest {
                        Ok(Outcome::Ready(result)) => result,
                        Ok(Outcome::Pending(rest)) => rest.await.unwrap_or(Ok(Value::Bool(false))),
                        Err(_) => Ok(Value::Bool(false)),
                    };
                    let _ = sender.send(result);
                })
                .detach();
                Outcome::Pending(receiver)
            }
        }
    }

    pub(super) fn close_tab_index(&self, group: u32, tab: u32) -> Option<usize> {
        let editors = if group == self.editors.id { &self.editors.editors } else { &self.editors.group(group)?.editors };
        editors.iter().position(|editor| editor.model_id == tab)
    }

    /// The group and index a tab is in now, wherever a save prompt found it moved to.
    fn find_tab_group(&self, tab: u32) -> Option<(u32, usize)> {
        self.groups_including_modal().find_map(|group| self.close_tab_index(group, tab).map(|index| (group, index)))
    }

    /// `close_editors`, answering whether every editor at `indices` closed (a Cancel keeps them).
    fn close_and_report(&mut self, indices: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let models: Vec<u32> = indices.iter().filter_map(|&index| self.editors.editors.get(index).map(|editor| editor.model_id)).collect();
        // A tab moved to another group while its own save prompt waited is still open there:
        // Cancel answers false, acceptance closes it where it is (close_editors).
        let all_closed = move |workbench: &Workbench| models.iter().all(|tab| workbench.find_tab_group(*tab).is_none());
        match self.close_editors(indices, window, cx) {
            Outcome::Ready(_) => Outcome::Ready(Ok(Value::Bool(all_closed(self)))),
            Outcome::Pending(closing) => {
                let (sender, receiver) = oneshot::channel();
                cx.spawn(async move |workbench, cx| {
                    let _ = closing.await;
                    let closed = workbench.read_with(cx, |workbench, _| all_closed(workbench)).unwrap_or(false);
                    let _ = sender.send(Ok(Value::Bool(closed)));
                })
                .detach();
                Outcome::Pending(receiver)
            }
        }
    }

    /// `AbstractCloseAllAction.run` and `handleDirtyClosing`: dirty editors among `indices` ask to save first,
    /// except one still open in another group (`isOpenedInOtherGroup`); Cancel keeps every editor open.
    pub(super) fn close_editors(&mut self, mut indices: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        retain_close_targets(&mut indices, self.editors.editors.len());
        if indices.is_empty() {
            return Outcome::done();
        }
        let dirty: Vec<usize> = indices.iter().copied().filter(|index| self.tab_is_dirty(*index) && !self.tab_is_opened_in_other_group(*index)).collect();
        // showSaveConfirm answers Don't Save without a dialog while extension tests run.
        if dirty.is_empty() || self.skip_dialogs {
            indices.sort_unstable();
            self.discard_and_close(&dirty, &indices, cx);
            return Outcome::done();
        }
        // A multi diff tab names its dirty files; any other tab names itself.
        let mut named: Vec<Weak<std::cell::RefCell<crate::editor::TextModel>>> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for index in &dirty {
            let editor = &self.editors.editors[*index];
            if self.editors.multi_diffs.contains_key(&editor.model_id) {
                for model in self.dirty_tab_models(*index) {
                    let weak = Rc::downgrade(&model.model);
                    if !named.iter().any(|known| known.ptr_eq(&weak)) {
                        named.push(weak);
                        names.push(self.editor_name(model));
                    }
                }
            } else {
                names.push(self.editor_name(editor));
            }
        }
        // editorGroupView.ts keeps the inputs across handleCloseConfirmation. A tab's
        // position can belong to another editor by the time the answer arrives.
        let targets: Vec<_> = indices.iter().map(|&index| self.editors.editors[index].model_id).collect();
        // Tabs editing one working copy share its revision guard: a save participant's edit
        // advances every origin of that copy, not only the tab whose save ran it.
        let mut revisions: Vec<(Weak<std::cell::RefCell<crate::editor::TextModel>>, Rc<Cell<u32>>)> = Vec::new();
        // One origin per dirty working copy: a multi diff tab can hold several, and each
        // is saved, reverted and checked on its own.
        let mut prompted: Vec<Rc<CloseOrigin>> = Vec::new();
        for &index in &dirty {
            let editor = &self.editors.editors[index];
            for model in self.prompted_tab_models(index) {
                let weak = Rc::downgrade(&model.model);
                let revision = match revisions.iter().find(|(known, _)| known.ptr_eq(&weak)) {
                    Some((_, revision)) => revision.clone(),
                    None => {
                        let revision = Rc::new(Cell::new(model.text_model().version_id));
                        revisions.push((weak.clone(), revision.clone()));
                        revision
                    }
                };
                let document = model.document();
                prompted.push(Rc::new(CloseOrigin { tab: editor.model_id, model: weak, revision, scheme: document.scheme.clone(), path: document.path.clone(), rejected: Cell::new(false), command_pending: Cell::new(false), close_vetoed: Cell::new(false) }));
            }
        }
        let answer = self.show_save_confirm(&names, window, cx);
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let answer = answer.await.unwrap_or(ConfirmResult::Cancel);
            let mut accepted = answer != ConfirmResult::Cancel;
            if answer == ConfirmResult::Save {
                // Two requested tabs can edit one working copy (the same untitled diff twice): save it
                // once, or the first save's draft reservation blocks the second tab's close.
                let mut saved_models: Vec<Weak<std::cell::RefCell<crate::editor::TextModel>>> = Vec::new();
                for origin in &prompted {
                    if saved_models.iter().any(|model| model.ptr_eq(&origin.model)) {
                        continue;
                    }
                    let save = workbench.update(cx, |w, cx| {
                        let Some((group, index)) = w.find_tab_group(origin.tab) else { return Ok(None) };
                        // The prompt named one working copy: a diff side swapped in while it waited is a
                        // different copy, and saving it would answer for edits never named.
                        if !origin.same_model(w) {
                            return Err(());
                        }
                        let untitled = origin.scheme == "untitled";
                        if !origin.is_current(w) || (untitled && !w.reserve_draft_close(origin)) {
                            return Err(());
                        }
                        // Every named copy saves under its origin: a participant that waits
                        // must not write a replacement model at the same path.
                        let options = SaveOptions { force: true, close: Some(origin.clone()), ..Default::default() };
                        Ok(Some(match origin.scheme == crate::notebook::NOTEBOOK_EDITOR_SCHEME {
                            true => w.save_group_editor(group, index, options, cx),
                            false => w.save_model_with(origin.scheme.clone(), origin.path.clone(), super::auto_save::SaveReason::Explicit, options, cx),
                        }))
                    });
                    match save {
                        // Only a save actually issued marks the copy saved: a first tab replaced
                        // while the prompt waited issued none, so the second origin still saves.
                        Ok(Ok(Some(saved))) => {
                            saved_models.push(origin.model.clone());
                            if saved.await != Ok(true) { accepted = false; break }
                        }
                        Ok(Ok(None)) => {}
                        _ => { accepted = false; break }
                    }
                }
            }
            // An edit that landed while an on-save command waited is saved, but
            // it was never named by the prompt: the tab stays open showing it.
            if prompted.iter().any(|origin| origin.close_vetoed.get()) {
                accepted = false;
            }
            if accepted {
                let _ = workbench.update_in(cx, |w, window, cx| {
                    // A target can move to another group while its own save prompt waits: locate
                    // each one where it is now and close it there, not in the prompt's group.
                    let mut by_group: Vec<(u32, Vec<u32>)> = Vec::new();
                    for tab in &targets {
                        if let Some((group, _)) = w.find_tab_group(*tab) {
                            match by_group.iter_mut().find(|(found, _)| *found == group) {
                                Some((_, tabs)) => tabs.push(*tab),
                                None => by_group.push((group, vec![*tab])),
                            }
                        }
                    }
                    // Validate every group before closing any: a target dirtied since the prompt
                    // keeps every editor open, as in one group.
                    let mut plans = Vec::new();
                    for (group, tabs) in by_group {
                        let plan = |w: &mut Workbench| {
                            let (mut close, mut discard, mut drafts) = (Vec::new(), Vec::new(), Vec::new());
                            for (index, editor) in w.editors.editors.iter().enumerate() {
                                if !tabs.contains(&editor.model_id) { continue }
                                if w.tab_is_dirty(index) && !w.tab_is_opened_in_other_group(index) {
                                    for model in w.prompted_tab_models(index) {
                                        let Some(origin) = prompted.iter().find(|o| o.tab == editor.model_id && o.model.upgrade().is_some_and(|known| Rc::ptr_eq(&known, &model.model))) else { return None };
                                        let document = model.document();
                                        if (answer == ConfirmResult::Save && document.scheme != "untitled") || !origin.is_current(w) {
                                            return None;
                                        }
                                        if document.scheme == "untitled" {
                                            if !drafts.contains(&document.path) {
                                                drafts.push(document.path.clone());
                                            }
                                        } else if !discard.contains(&index) {
                                            discard.push(index);
                                        }
                                    }
                                }
                                close.push(index);
                            }
                            Some((close, discard, drafts))
                        };
                        let Some(plan) = (if group == w.editors.id { plan(w) } else { w.with_group(group, plan) }) else { return };
                        plans.push((group, plan));
                    }
                    for (group, (close, discard, drafts)) in plans {
                        for path in drafts { w.revert_untitled(&path, cx); }
                        // Reverting synchronizes the extension host, so the group a discard
                        // belongs to is focused first instead of only temporarily active.
                        if !discard.is_empty() && w.editors.id != group {
                            w.focus_group(group, window, cx);
                        }
                        let mut finish = |w: &mut Workbench| {
                            w.close_confirmed(&discard, &close, cx);
                            std::mem::take(&mut w.editors.closed_last_editor)
                        };
                        let last = if group == w.editors.id { finish(w) } else { w.with_group(group, finish) };
                        if last { w.close_group_if_empty(group); }
                    }
                    w.editors_changed(cx);
                });
            }
            let _ = sender.send(Ok(Value::Null));
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// Reverts the editors at `indices` and closes the untitled ones, whose inputs a revert disposes (untitledTextEditorInput.ts).
    fn revert_and_close_untitled(&mut self, mut indices: Vec<usize>, cx: &mut Context<Self>) {
        indices.sort_unstable();
        let mut closed = false;
        for index in indices.into_iter().rev() {
            if self.revert_editor(index, cx) {
                self.editors.close(index);
                closed = true;
            }
        }
        if closed {
            self.editors_changed(cx);
        }
    }

    /// editorGroupView.ts `isOpenedInOtherGroup`: another group has a tab of the same document, a diff or merge
    /// editor only matching itself.
    fn tab_is_opened_in_other_group(&self, index: usize) -> bool {
        let compound = |editor: &crate::editor::OpenEditor| self.editors.diffs.contains_key(&editor.model_id) || self.editors.merges.contains_key(&editor.model_id) || self.editors.multi_diffs.contains_key(&editor.model_id);
        let editor = &self.editors.editors[index];
        let document = editor.document();
        !compound(editor) && self.editors.other_groups.iter().flat_map(|group| &group.editors).any(|other| !compound(other) && other.document().is(&document.scheme, &document.path))
    }

    /// The working copies a tab edits: a multi diff tab's file sides, each once, else the
    /// model it edits (a diff tab's modified side, a merge tab's result, not the tab's own
    /// text-less entry).
    pub(super) fn tab_models<'a>(&'a self, tab: &'a crate::editor::OpenEditor) -> Vec<&'a crate::editor::OpenEditor> {
        match self.editors.multi_diffs.get(&tab.model_id) {
            Some(input) => {
                let mut models: Vec<&crate::editor::OpenEditor> = Vec::new();
                for side in input.files.iter().flat_map(|file| [(true, &file.original), (false, &file.modified)]).filter_map(|(original, side)| side.as_ref().filter(|side| !(original && side.scheme == "untitled")))  {
                    if let Some(model) = self.editors.model(&side.scheme, &side.path)
                        && !models.iter().any(|known| Rc::ptr_eq(&known.model, &model.model))
                    {
                        models.push(model);
                    }
                }
                models
            }
            None => vec![self.editors.editor_model(tab)],
        }
    }

    /// The tab's dirty working copies, each once.
    fn dirty_tab_models(&self, index: usize) -> Vec<&crate::editor::OpenEditor> {
        self.tab_models(&self.editors.editors[index]).into_iter().filter(|model| model.is_dirty()).collect()
    }

    /// The copies a save prompt for the tab names: its dirty ones, or a notebook tab's own
    /// entry while its notebook is dirty.
    fn prompted_tab_models(&self, index: usize) -> Vec<&crate::editor::OpenEditor> {
        let editor = &self.editors.editors[index];
        match editor.document().scheme == crate::notebook::NOTEBOOK_EDITOR_SCHEME && self.tab_is_dirty(index) {
            true => vec![self.editors.editor_model(editor)],
            false => self.dirty_tab_models(index),
        }
    }

    /// The tab's working copy is dirty: any model it edits (a diff tab's modified side, a
    /// merge tab's result, a multi diff tab's file sides, not the tab's own text-less
    /// entry), or a notebook tab's notebook.
    pub(super) fn tab_is_dirty(&self, index: usize) -> bool {
        let editor = &self.editors.editors[index];
        match editor.document().scheme == crate::notebook::NOTEBOOK_EDITOR_SCHEME {
            true => {
                let key = editor.document().path.to_string_lossy().into_owned();
                self.host.notebooks.model(&key).is_some_and(|model| model.dirty) && !self.is_scratchpad_repl(&key)
            }
            false => !self.dirty_tab_models(index).is_empty(),
        }
    }

    /// Reverts `dirty` (ConfirmResult.DONT_SAVE), then closes the sorted `indices` from last to first.
    fn discard_and_close(&mut self, dirty: &[usize], indices: &[usize], cx: &mut Context<Self>) {
        self.close_confirmed(dirty, indices, cx);
        self.editors_changed(cx);
    }

    fn close_confirmed(&mut self, dirty: &[usize], indices: &[usize], cx: &mut Context<Self>) {
        for index in dirty {
            self.revert_editor(*index, cx);
        }
        for &index in indices.iter().rev() {
            self.editors.close(index);
        }
    }

    /// `editorService.revert` of one editor: a file's model reads its file again and is clean; an untitled model
    /// is emptied and answers true: its input is disposed (untitledTextEditorInput.ts), so the caller closes it.
    pub(super) fn revert_editor(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        // The models the tab edits: discarding a diff tab reverts its modified side, a multi
        // diff tab every dirty file side, not the tab's text-less entry.
        let multi = self.editors.multi_diffs.contains_key(&self.editors.editors[index].model_id);
        let models: Vec<(String, PathBuf)> = self.tab_models(&self.editors.editors[index]).iter().filter(|model| !multi || model.is_dirty()).map(|model| (model.document().scheme.clone(), model.document().path.clone())).collect();
        let mut untitled = false;
        for (scheme, path) in models {
            match scheme.as_str() {
                SEARCH_EDITOR_SCHEME => self.revert_search_editor(&path, cx),
                "untitled" => {
                    self.revert_untitled(&path, cx);
                    untitled = true;
                }
                super::webview_panels::WEBVIEW_PANEL_SCHEME => self.revert_custom_document(&path, cx),
                crate::notebook::NOTEBOOK_EDITOR_SCHEME => self.revert_notebook(&path.to_string_lossy(), cx),
                _ => {
                    if let Err(error) = self.revert_text_file(&scheme, &path, cx) {
                        self.notify_error(error);
                    }
                }
            }
        }
        untitled
    }
}

/// A close confirmation is for one tab, working copy and revision, not the current group, slot or URI:
/// swapping a diff's sides under the same tab replaces the edited copy and invalidates the answer.
pub(super) struct CloseOrigin {
    tab: u32,
    model: Weak<std::cell::RefCell<crate::editor::TextModel>>,
    revision: Rc<Cell<u32>>,
    pub(super) scheme: String,
    pub(super) path: PathBuf,
    pub(super) rejected: Cell<bool>,
    command_pending: Cell<bool>,
    /// An edit landed while an on-save command waited: saved, never closed over.
    pub(super) close_vetoed: Cell<bool>,
}

impl CloseOrigin {
    /// Whether the tab still edits the working copy the prompt named.
    fn same_model(&self, w: &Workbench) -> bool {
        self.revision_in(w).is_some()
    }

    fn revision_in(&self, w: &Workbench) -> Option<u32> {
        let (group, index) = w.find_tab_group(self.tab)?;
        let model = self.model.upgrade()?;
        w.tab_models(&w.editors.group_tabs(group).0[index]).into_iter().find(|known| Rc::ptr_eq(&known.model, &model)).map(|known| known.text_model().version_id)
    }

    pub(super) fn is_current(&self, w: &Workbench) -> bool {
        !self.rejected.get() && self.revision_in(w) == Some(self.revision.get())
    }

    /// Called in the same update as a participant's own edit, never after waiting for a reply.
    pub(super) fn changed(&self, w: &Workbench) {
        if let Some(version) = self.revision_in(w) { self.revision.set(version); }
    }

    pub(super) fn begin_command(&self) {
        self.command_pending.set(true);
    }

    /// While an on-save command waits, an edit of the named copy has no
    /// command-scoped provenance: the extension host protocol carries no
    /// extension identity, so the command's own `TextEditor.edit` or workspace
    /// edit cannot be told from another extension's, or from typing. The edit
    /// is adopted for the save the user asked for, and closure is vetoed: the
    /// tab stays open, clean, showing text the prompt never named, and a
    /// second close needs no prompt. Adopting it for closure would save and
    /// close over an unseen edit; rejecting the save would leave the copy
    /// dirty for a command that edits on every run to block every retry.
    pub(super) fn model_changed(&self, change: &crate::editor::ContentChanged, _origin: Option<super::text_files::HostEditOrigin>) {
        if !self.command_pending.get() || !self.model.upgrade().is_some_and(|model| Rc::ptr_eq(&model, &change.model)) {
            return;
        }
        self.revision.set(change.version_id);
        self.close_vetoed.set(true);
    }

    pub(super) fn finish_command(&self, w: &Workbench) {
        self.command_pending.set(false);
        match self.revision_in(w) {
            // A version the guard did not advance is an edit it never saw:
            // adopt it for the save, veto the closure, as in `model_changed`.
            Some(version) if version != self.revision.get() => {
                self.revision.set(version);
                self.close_vetoed.set(true);
            }
            Some(_) => {}
            None => self.rejected.set(true),
        }
    }
}

/// editorGroupView.ts `closeEditors` and editorGroupModel.ts `doCloseEditor`: ignore tabs
/// already gone and preserve the caller's order for the save prompt.
fn retain_close_targets(indices: &mut Vec<usize>, count: usize) {
    indices.retain(|&index| index < count);
    if indices.is_sorted() {
        indices.dedup();
    } else {
        let mut seen = HashSet::new();
        indices.retain(|&index| seen.insert(index));
    }
}

/// editorCommands.ts `mixinContext`: a list's open event (`{ editorOptions }`) passed after the command's arguments
/// gives the options the arguments leave out.
pub(super) fn mixin_open_context(context: Option<&Value>, options: Value) -> Value {
    let Some(Value::Object(context_options)) = context.map(|context| &context["editorOptions"]) else { return options };
    let mut merged = context_options.clone();
    if let Value::Object(options) = options {
        merged.extend(options);
    }
    Value::Object(merged)
}
/// The command's answer once every save is done; `answer` gets whether all of them succeeded.
pub(super) fn when_saved(saves: Vec<oneshot::Receiver<bool>>, answer: impl FnOnce(bool) -> Value + Send + 'static, cx: &mut Context<Workbench>) -> Outcome {
    let (sender, receiver) = oneshot::channel();
    cx.background_executor()
        .spawn(async move {
            let results = futures::future::join_all(saves).await;
            let _ = sender.send(Ok(answer(results.into_iter().all(|saved| saved == Ok(true)))));
        })
        .detach();
    Outcome::Pending(receiver)
}

/// `doShowSaveConfirm` and `getFileNamesMessage`.
pub(super) fn save_confirm_text(names: &[String]) -> (String, String) {
    let detail = crate::nls::localize_key(Some("vs/workbench/services/dialogs/browser/abstractFileDialogService#saveChangesDetail"), "Your changes will be lost if you don't save them.");
    if let [name] = names {
        return (
            crate::nls::localize_args("vs/workbench/services/dialogs/browser/abstractFileDialogService#saveChangesMessage", "Do you want to save the changes you made to {0}?", &[name]),
            detail.into(),
        );
    }
    (
        crate::nls::localize_args(
            "vs/workbench/services/dialogs/browser/abstractFileDialogService#saveChangesMessages",
            "Do you want to save the changes to the following {0} files?",
            &[&names.len().to_string()],
        ),
        format!("{}\n{detail}", file_names_message(names)),
    )
}

/// dialogs.ts `getFileNamesMessage`: up to ten names, then how many are not shown, each on a line.
pub(super) fn file_names_message(names: &[String]) -> String {
    let mut lines: Vec<String> = names.iter().take(MAX_CONFIRM_FILES).cloned().collect();
    match names.len().saturating_sub(MAX_CONFIRM_FILES) {
        0 => {}
        1 => lines.push(crate::nls::localize_key(Some("vs/platform/dialogs/common/dialogs#moreFile"), "...1 additional file not shown").into()),
        more => lines.push(crate::nls::localize_args("vs/platform/dialogs/common/dialogs#moreFiles", "...{0} additional files not shown", &[&more.to_string()])),
    }
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Outcome;
    use crate::diff_editor::{DIFF_EDITOR_SCHEME, DiffInput, Side};
    use crate::editor::TextDocument;
    use crate::host_sync::HostSync;
    use crate::languages::Languages;
    use crate::theme::load_theme;
    use exthost::scan::scan_extension;

    /// mainThreadEditorTabs.ts `$closeTab` names a diff tab by its diff id, not a file editor id: closing it by that
    /// id closes the tab, and an id no tab was sent with answers false instead of true. A dirty modified side makes
    /// the tab dirty (its own entry is text-less), so closing asks, and Don't Save reverts the modified model.
    #[gpui::test]
    fn close_tab_finds_a_diff_tab_by_the_id_it_was_sent_with(cx: &mut gpui::TestAppContext) {
        let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("code-gpui-close-diff-tab-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx));
        let side = |path: &std::path::Path| Side { scheme: "file".into(), path: path.to_path_buf() };
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.open_file(a.clone(), true, window, cx);
            // The normal diff opener loads both models first; show_diff_editor alone does not,
            // and editor_model expects the modified side's model to stay open.
            workbench.try_open_document(&crate::editor::uri_value("file", &b), &Value::Null, &Value::Null, false, cx).unwrap();
            workbench.show_diff_editor(side(&a), side(&b), None, None, &Value::Null, window, cx);
        });
        let id = workbench.read_with(cx, |workbench, _| {
            let tabs = workbench.host.group_tab_dtos(&workbench.editors, workbench.editors.id);
            let diff = tabs.iter().find(|tab| tab["input"]["kind"] == 2).expect("a diff tab");
            assert!(workbench.find_tab(diff["id"].as_str().unwrap(), &[]).is_some());
            diff["id"].clone()
        });
        let close = |ids: Vec<Value>, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| match workbench.close_tabs(&ids, window, cx) {
            Outcome::Ready(result) => result,
            Outcome::Pending(_) => panic!("no save prompt for a clean diff"),
        });
        assert_eq!(close(vec![json!("0~no-such-tab ")], cx), Ok(json!(false)));
        // The same diff open twice shares one sent id: one request naming it twice closes both tabs, each once.
        workbench.update(cx, |workbench, _| {
            let entry = TextDocument::from_text(DIFF_EDITOR_SCHEME, std::path::Path::new("/duplicate"), "", "utf8".into(), Some("plaintext"), &workbench.languages, &workbench.settings.lock().unwrap());
            workbench.editors.open_diff(entry, DiffInput::new(side(&a), side(&b), None), false);
            assert_eq!(workbench.editors.diffs.len(), 2);
        });
        assert_eq!(close(vec![id.clone(), id.clone()], cx), Ok(json!(true)));
        workbench.read_with(cx, |workbench, _| assert!(workbench.editors.diffs.is_empty()));
        workbench.update_in(cx, |workbench, window, cx| workbench.show_diff_editor(side(&a), side(&b), None, None, &Value::Null, window, cx));
        // Dirty the modified side, which has no tab of its own; without dialogs the close answers Don't Save.
        workbench.update(cx, |workbench, cx| {
            workbench.update_model("file", &b, "changed\n", false, cx);
            workbench.skip_dialogs = true;
            let index = workbench.editors.editors.iter().position(|editor| workbench.editors.diffs.contains_key(&editor.model_id)).expect("the diff tab");
            assert!(workbench.tab_is_dirty(index));
        });
        assert_eq!(close(vec![id], cx), Ok(json!(true)));
        workbench.read_with(cx, |workbench, _| {
            assert!(workbench.editors.diffs.is_empty());
            let modified = workbench.editors.model("file", &b).expect("the modified model stays open");
            assert!(!modified.is_dirty());
            assert_eq!(modified.document().lines, vec!["two".to_string(), String::new()]);
        });
        // A tab that moved to another group while an earlier save prompt waited is closed where it is now,
        // not reported closed from its original group: here the batch names a group the tab is no longer in.
        let (group, model) = workbench.read_with(cx, |workbench, _| (workbench.editors.id, workbench.editors.editors[0].model_id));
        let closed = workbench.update_in(cx, |workbench, window, cx| match workbench.close_in_each_group([(group + 100, vec![model])].into(), true, window, cx) {
            Outcome::Ready(result) => result,
            Outcome::Pending(_) => panic!("no save prompt for a clean tab"),
        });
        assert_eq!(closed, Ok(json!(true)));
        workbench.read_with(cx, |workbench, _| assert!(workbench.editors.editors.is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// mainThreadEditorTabs.ts `$closeTab` names a multi diff tab by its multi diff id: a
    /// dirty file side makes the tab dirty (its own entry is text-less), so closing asks,
    /// and Don't Save reverts the side instead of dropping its edits silently.
    #[gpui::test]
    fn close_tab_reverts_a_dirty_multi_diff_side_and_keeps_an_untitled_original(cx: &mut gpui::TestAppContext) {
        let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("code-gpui-close-multi-diff-tab-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx));
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.action.files.newUntitledFile", vec![], window, cx)));
        cx.run_until_parked();
        workbench.update(cx, |workbench, cx| workbench.update_model("untitled", std::path::Path::new("Untitled-1"), "draft\n", false, cx));
        let options = json!({
            "multiDiffSourceUri": { "scheme": "scm-history-item", "path": "/repo/1..2" },
            "title": "Changes",
            "resources": [{ "originalUri": { "scheme": "untitled", "path": "Untitled-1" }, "modifiedUri": crate::editor::uri_value("file", &b) }],
        });
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("_workbench.openMultiDiffEditor", vec![options], window, cx)));
        cx.run_until_parked();
        let id = workbench.read_with(cx, |workbench, _| {
            let tabs = workbench.host.group_tab_dtos(&workbench.editors, workbench.editors.id);
            tabs.iter().find(|tab| tab["input"]["kind"] == 11).expect("a multi diff tab")["id"].clone()
        });
        // Dirty the modified side, which has no tab of its own; without dialogs the close
        // answers Don't Save and reverts it.
        workbench.update(cx, |workbench, cx| {
            workbench.update_model("file", &b, "changed\n", false, cx);
            workbench.skip_dialogs = true;
            let index = workbench.editors.editors.iter().position(|editor| workbench.editors.multi_diffs.contains_key(&editor.model_id)).expect("the multi diff tab");
            assert!(workbench.tab_is_dirty(index), "a dirty file side makes the multi diff tab dirty");
        });
        let closed = workbench.update_in(cx, |workbench, window, cx| match workbench.close_tabs(&[id], window, cx) {
            Outcome::Ready(result) => result,
            Outcome::Pending(_) => panic!("no save prompt without dialogs"),
        });
        assert_eq!(closed, Ok(json!(true)));
        workbench.read_with(cx, |workbench, _| {
            assert!(workbench.editors.multi_diffs.is_empty());
            let modified = workbench.editors.model("file", &b).expect("the modified model stays open");
            assert!(!modified.is_dirty(), "Don't Save reverted the dirty side");
            assert_eq!(modified.document().lines, vec!["two".to_string(), String::new()]);
            let draft = workbench.editors.model("untitled", std::path::Path::new("Untitled-1")).expect("the untitled original stays open");
            assert!(draft.is_dirty(), "discarding the multi diff keeps its untitled original");
            assert_eq!(draft.document().lines, vec!["draft".to_string(), String::new()]);
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn close_targets_keep_the_requested_save_order() {
        let mut indices = vec![2, 0, 3, 2, 1];
        retain_close_targets(&mut indices, 3);
        assert_eq!(indices, [2, 0, 1]);
    }

    #[test]
    fn save_confirm_names_one_file_or_lists_up_to_ten() {
        assert_eq!(save_confirm_text(&["a.txt".into()]).0, "Do you want to save the changes you made to a.txt?");
        let names: Vec<String> = (0..12).map(|index| format!("{index}.txt")).collect();
        let (message, detail) = save_confirm_text(&names);
        assert_eq!(message, "Do you want to save the changes to the following 12 files?");
        assert!(detail.starts_with("0.txt\n1.txt\n"));
        assert!(detail.ends_with("9.txt\n...2 additional files not shown\n\nYour changes will be lost if you don't save them."));
    }
}
