//! notebookKernelQuickPickStrategy.ts `KernelPickerMRUStrategy` and notebookKernelHistoryServiceImpl.ts: the kernel
//! picker of the notebook toolbar (`_notebook.selectKernel`), the recent kernels per notebook type in workspace
//! storage, and the kernel sources picker with its extension recommendations when no kernel matches.

use std::time::Duration;

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use gpui::{Context, Task, Window};
use serde_json::{Value, json};

use super::Workbench;
use super::opener::{OpenOptions, Target};
use crate::commands::Outcome;
use crate::contextkey::Context as ContextKeys;
use crate::extension_enablement::EnablementState;
use crate::menus::{MenuAction, MenuId, MenuItem, menu_actions};
use crate::notebook::kernels::{Choice, Kernel, association_args};
use crate::quick_input::{Button, Entry, Item, Kind, QuickInput};
use crate::uri::Uri;

const KERNEL_HISTORY_KEY: &str = "notebook.kernelHistory";
const MAX_KERNELS_IN_HISTORY: usize = 5;
const JUPYTER_EXTENSION_ID: &str = "ms-toolsai.jupyter";
/// The title bar back button's handle (`quickInputService.backButton`).
const BACK: i64 = -1;
const KERNEL_PICKER_UPDATE_DEBOUNCE: Duration = Duration::from_millis(200);

/// An item of the kernel sources picker.
#[derive(Clone, PartialEq)]
enum SourcePick {
    Kernel(String),
    /// Kernels of one extension, picked from a third picker titled by `source`.
    Group { source: String, kernels: Vec<String> },
    /// `installSuggested`: the recommended extensions.
    Install(Vec<String>),
    /// `install`: Browse marketplace for kernel extensions.
    Marketplace,
    /// `isSourcePick`: a `notebook/kernelSource` command, run with the notebook (`SourceAction.runAction`).
    Action { id: String, title: String },
    /// `isKernelSourceQuickPickItem`: an `INotebookKernelSourceAction` of a provider.
    Provided { command: Value, documentation: Value },
}

/// The open kernel sources picker (`displaySelectAnotherQuickPick`).
pub(super) struct SourcePicker {
    /// Its quick input.
    input: i64,
    notebook: String,
    view_type: String,
    /// What each item does, by handle.
    picks: Vec<SourcePick>,
    /// The last actions of each provider, by its handle.
    provided: Vec<(u64, Vec<Value>)>,
    /// `requestId`: only the newest update may set the items.
    request: u64,
    /// The newest update while it waits for the providers; dropping it cancels their requests.
    pending: Option<Task<()>>,
    /// The changes since it opened, for the debounce.
    changes: u64,
}

/// notebookKernelServiceImpl.ts `getSourceActions`: the commands of `MenuId.NotebookKernelSource` whose `when` holds.
pub(super) fn kernel_source_actions(menus: &[MenuItem], context: &dyn ContextKeys) -> Vec<(String, String)> {
    let mut actions = Vec::new();
    for action in menu_actions(menus, MenuId::NotebookKernelSource, context) {
        if let MenuAction::Command { id, title, .. } = action {
            actions.push((id, title));
        }
    }
    actions
}

impl Workbench {
    pub(super) fn register_kernel_picker_commands(&mut self) {
        self.commands.register("notebook.clearNotebookKernelsMRUCache", |workbench, _, _, _| {
            workbench.workspace_storage.lock().unwrap().delete(KERNEL_HISTORY_KEY);
            Outcome::done()
        });
    }

    /// `getKernels(..).all`: the recent kernel ids of a notebook type, newest first.
    fn kernel_history(&self, view_type: &str) -> Vec<String> {
        let stored = self.workspace_storage.lock().unwrap().get(KERNEL_HISTORY_KEY).and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let entries = stored.map(|stored| stored[view_type]["entries"].clone()).unwrap_or_default();
        entries.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    }

    /// `addMostRecentKernel`: the kernel goes first, the list keeps five.
    pub(super) fn add_most_recent_kernel(&mut self, view_type: &str, kernel_id: &str) {
        let mut storage = self.workspace_storage.lock().unwrap();
        let mut stored = storage.get(KERNEL_HISTORY_KEY).and_then(|raw| serde_json::from_str::<Value>(raw).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        let mut entries: Vec<Value> = stored[view_type]["entries"].as_array().cloned().unwrap_or_default();
        entries.retain(|entry| entry != kernel_id);
        entries.insert(0, json!(kernel_id));
        entries.truncate(MAX_KERNELS_IN_HISTORY);
        stored[view_type] = json!({ "entries": entries });
        storage.set(KERNEL_HISTORY_KEY, stored.to_string());
    }

    /// `showQuickPick` without a wanted kernel: the selected kernel (the bound one, else the only one) and the recent
    /// ones, then Select Another Kernel..., which runs at once when it is the only item unless `skip_auto_run`.
    pub(super) fn show_kernel_picker(&mut self, key: &str, skip_auto_run: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let key = key.to_owned();
        let Some(model) = self.host.notebooks.model(&key) else { return Outcome::Ready(Ok(json!(false))) };
        let (view_type, uri) = (model.view_type.clone(), model.uri.clone());
        let history = self.kernel_history(&view_type);
        let kernels = &self.host.notebooks.kernels;
        let (all, _) = kernels.matching(&view_type, &key);
        let selected = kernels.resolve(&view_type, &key);
        let mut picked: Vec<&Kernel> = selected.into_iter().collect();
        for id in &history {
            if let Some(kernel) = all.iter().find(|kernel| kernel.id == *id && Some(kernel.id.as_str()) != selected.map(|selected| selected.id.as_str())) {
                picked.push(kernel);
            }
        }
        if picked.is_empty() && !skip_auto_run {
            return self.show_kernel_source_picker(&key, true, window, cx);
        }
        let mut entries: Vec<Entry> = picked.iter().enumerate().map(|(index, kernel)| Entry::Item(kernel_item(index as i64, kernel, selected))).collect();
        if !entries.is_empty() {
            entries.push(Entry::Separator(None));
        }
        let select_another = picked.len() as i64;
        entries.push(Entry::Item(Item { handle: select_another, label: crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectAnotherKernel.more"), "Select Another Kernel...").into_owned(), ..Default::default() }));
        let ids: Vec<String> = picked.iter().map(|kernel| kernel.id.clone()).collect();
        let label = self.notebook_uri_label(&uri);
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.placeholder = Some(match selected {
            Some(_) => crate::nls::localize_args("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#prompt.placeholder.change", "Change kernel for '{0}'", &[&label]),
            None => crate::nls::localize_args("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#prompt.placeholder.select", "Select kernel for '{0}'", &[&label]),
        });
        input.set_items(entries);
        let choice = self.choose(input, window, cx);
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let Ok(Ok(handle)) = choice.await else { return drop(sender.send(Ok(json!(false)))) };
            let Some(handle) = handle.as_i64() else { return drop(sender.send(Ok(json!(false)))) };
            let outcome = workbench.update_in(cx, |workbench, window, cx| match ids.get(handle as usize) {
                Some(id) => {
                    workbench.select_picked_kernel(&view_type, &uri, id, cx);
                    Outcome::Ready(Ok(json!(true)))
                }
                None => workbench.show_kernel_source_picker(&key, false, window, cx),
            });
            let _ = sender.send(match outcome {
                Ok(Outcome::Ready(result)) => result,
                Ok(Outcome::Pending(pending)) => pending.await.unwrap_or(Ok(json!(false))),
                Err(_) => Ok(json!(false)),
            });
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// `KernelPickerMRUStrategy._selecteKernel`: the kernel bound before and the picked one become the most recent.
    pub(super) fn select_picked_kernel(&mut self, view_type: &str, uri: &Value, kernel_id: &str, cx: &mut Context<Self>) {
        let key = crate::notebook::uri_string(uri);
        self.host.notebooks.kernels.choose(view_type, &key, Choice::Kernel(kernel_id.to_owned()));
        if let Some(bound) = self.host.notebooks.kernels.matching(view_type, &key).1.map(|kernel| kernel.id.clone()) {
            self.add_most_recent_kernel(view_type, &bound);
        }
        for association in self.host.notebooks.kernels.select(Some(kernel_id), view_type, uri) {
            self.host.send("ExtHostNotebookKernels", "$acceptNotebookAssociation", association_args(&association));
        }
        self.add_most_recent_kernel(view_type, kernel_id);
        cx.notify();
    }

    /// `displaySelectAnotherQuickPick`: the matching kernels grouped by extension (Jupyter's left out), or with none
    /// the extension recommendations; the back button returns to the first picker.
    fn show_kernel_source_picker(&mut self, key: &str, kernel_list_empty: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let key = key.to_owned();
        // The notebook can close while a source action runs.
        let Some(model) = self.host.notebooks.model(&key) else { return Outcome::Ready(Ok(json!(false))) };
        let (view_type, uri) = (model.view_type.clone(), model.uri.clone());
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.title = Some(if kernel_list_empty { crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#select"), "Select Kernel") } else { crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectAnotherKernel"), "Select Another Kernel") }.into_owned());
        input.placeholder = Some(crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectKernel.placeholder"), "Type to choose a kernel source").into_owned());
        input.buttons = vec![Button { handle: BACK, codicon: Some("quick-input-back".into()), tooltip: Some(crate::nls::localize_key(Some("vs/platform/quickinput/browser/quickInput#quickInput.back"), "Back").into_owned()), ..Button::default() }];
        input.busy = true;
        let choice = self.choose(input, window, cx);
        let Some(input) = self.quick_inputs.current().map(|input| input.id) else { return Outcome::Ready(Ok(json!(false))) };
        self.notebook_views.source_picker = Some(SourcePicker { input, notebook: key.clone(), view_type: view_type.clone(), picks: Vec::new(), provided: Vec::new(), request: 0, pending: None, changes: 0 });
        self.update_kernel_sources(true, window, cx);
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let choice = choice.await;
            let outcome = workbench.update_in(cx, |workbench, window, cx| {
                let picks = workbench.notebook_views.source_picker.take_if(|picker| picker.input == input).map(|picker| picker.picks).unwrap_or_default();
                let Ok(Ok(handle)) = choice else { return Outcome::Ready(Ok(json!(false))) };
                if handle == json!("back") {
                    return workbench.show_kernel_picker(&key, true, window, cx);
                }
                let Some(pick) = handle.as_i64().and_then(|handle| picks.get(handle as usize)) else { return Outcome::Ready(Ok(json!(false))) };
                match pick.clone() {
                    SourcePick::Kernel(id) => {
                        workbench.select_picked_kernel(&view_type, &uri, &id, cx);
                        Outcome::Ready(Ok(json!(true)))
                    }
                    SourcePick::Group { source, kernels } => workbench.show_extension_kernel_picker(&source, &kernels, &view_type, &uri, window, cx),
                    SourcePick::Marketplace => workbench.show_kernel_extensions(&key, &view_type, &[], window, cx),
                    SourcePick::Install(ids) => workbench.show_kernel_extensions(&key, &view_type, &ids, window, cx),
                    SourcePick::Action { id, title } => workbench.run_kernel_source_action(&key, &uri, &id, &title, window, cx),
                    SourcePick::Provided { command, .. } => workbench.run_provided_kernel_source(&view_type, &uri, &command, window, cx),
                }
            });
            let _ = sender.send(match outcome {
                Ok(Outcome::Ready(result)) => result,
                Ok(Outcome::Pending(pending)) => pending.await.unwrap_or(Ok(json!(false))),
                Err(_) => Ok(json!(false)),
            });
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// `updateItems`: asks the notebook type's providers (`getKernelSourceActions2`) and sets the items. Unlike
    /// upstream the kernels and each answer show at once, so a provider that never answers holds up only its own.
    fn update_kernel_sources(&mut self, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.notebook_views.source_picker.as_mut() else { return };
        picker.request += 1;
        picker.pending = None;
        let (id, request) = (picker.input, picker.request);
        let mut last = std::mem::take(&mut picker.provided);
        let mut calls = FuturesUnordered::new();
        for (handle, _) in self.host.notebooks.kernels.source_providers.iter().filter(|(_, view_type)| *view_type == picker.view_type) {
            let handle = *handle;
            // Its last actions stay until it answers.
            let actions = last.iter_mut().find(|(provider, _)| *provider == handle).map(|(_, actions)| std::mem::take(actions));
            picker.provided.push((handle, actions.unwrap_or_default()));
            let call = self.host.call_cancellable("ExtHostNotebookKernels", "$provideKernelSourceActions", vec![json!(handle)]);
            calls.push(async move { (handle, call.await) });
        }
        if !calls.is_empty() {
            picker.pending = Some(cx.spawn_in(window, async move |workbench, cx| {
                while let Some((handle, answer)) = calls.next().await {
                    let actions = match answer {
                        Ok(Ok(Value::Array(actions))) => actions,
                        // One failing provider does not hide the kernels of the others.
                        Ok(Err(error)) => {
                            eprintln!("Kernel source provider failed: {error}");
                            Vec::new()
                        }
                        _ => Vec::new(),
                    };
                    let waits = !calls.is_empty();
                    let _ = workbench.update_in(cx, |workbench, window, cx| {
                        let picker = workbench.notebook_views.source_picker.as_mut().filter(|picker| picker.input == id && picker.request == request);
                        if let Some((_, provided)) = picker.and_then(|picker| picker.provided.iter_mut().find(|(provider, _)| *provider == handle)) {
                            *provided = actions;
                        }
                        workbench.set_kernel_sources(id, request, waits, initial, window, cx);
                    });
                }
            }));
        }
        let waits = picker.pending.is_some();
        self.set_kernel_sources(id, request, waits, initial, window, cx);
    }

    /// Sets the items from the actions there are; `waits` while providers have not answered.
    fn set_kernel_sources(&mut self, id: i64, request: u64, waits: bool, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.notebook_views.source_picker.as_ref().filter(|picker| picker.input == id && picker.request == request) else { return };
        if self.quick_inputs.get(id).is_none() || self.host.notebooks.model(&picker.notebook).is_none() {
            return;
        }
        let (items, picks): (Vec<Item>, Vec<SourcePick>) = self.kernel_sources(picker, waits, window).into_iter().unzip();
        if let Some(input) = self.quick_inputs.get_mut(id) {
            // An empty first list keeps the progress bar.
            input.busy = waits || initial && items.is_empty();
            let active = input.active_handles().first().copied().filter(|_| input.navigated);
            let active = active.and_then(|handle| Some((picker.picks.get(handle as usize)?, &input.rows.iter().find(|row| row.item.handle == handle)?.item.label)));
            let active = active.and_then(|(active, label)| picks.iter().zip(&items).position(|(pick, item)| pick == active && item.label == *label));
            input.set_items(items.into_iter().enumerate().map(|(index, item)| Entry::Item(Item { handle: index as i64, ..item })).collect());
            // Rows an answer adds do not move the user's choice to another one.
            if let Some(active) = active {
                input.set_active_items(&[active as i64]);
                input.navigated = true;
            }
        }
        if let Some(picker) = self.notebook_views.source_picker.as_mut() {
            picker.picks = picks;
        }
        // `quickPick.busy = true` starts the progress bar's delay now, not at the next input event.
        self.flush_quick_input_events(window, cx);
        cx.notify();
    }

    /// `onDidChangeSourceActions`, `onDidAddKernel` and `onDidRemoveKernel`: the open sources picker updates, debounced.
    pub(super) fn kernel_sources_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.notebook_views.source_picker.as_mut() else { return };
        picker.changes += 1;
        let (input, changes) = (picker.input, picker.changes);
        cx.spawn_in(window, async move |workbench, cx| {
            cx.background_executor().timer(KERNEL_PICKER_UPDATE_DEBOUNCE).await;
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                if workbench.notebook_views.source_picker.as_ref().is_some_and(|picker| picker.input == input && picker.changes == changes) {
                    workbench.update_kernel_sources(false, window, cx);
                }
            });
        })
        .detach();
    }

    /// MainThreadNotebookKernels `dispose` of a stopped host: its providers go, and an open sources picker offers none of
    /// their actions, whose commands are gone too. A new host numbers its providers from 0 again.
    pub(super) fn dispose_kernel_source_providers(&mut self, cx: &mut Context<Self>) {
        self.host.notebooks.kernels.source_providers.clear();
        let Some(picker) = self.notebook_views.source_picker.as_mut() else { return };
        picker.request += 1;
        picker.changes += 1;
        picker.pending = None;
        picker.picks.clear();
        picker.provided.clear();
        let id = picker.input;
        if let Some(input) = self.quick_inputs.get_mut(id) {
            input.set_items(Vec::new());
        }
        self.quick_inputs.end_progress(id);
        cx.notify();
    }

    /// `onDidTriggerItemButton`: Learn More opens the action's documentation, a URI or a command that returns one.
    pub(crate) fn open_kernel_source_documentation(&mut self, input: i64, handle: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.notebook_views.source_picker.as_ref().filter(|picker| picker.input == input) else { return };
        let Some(SourcePick::Provided { documentation, .. }) = picker.picks.get(handle as usize) else { return };
        let documentation = match documentation.as_str().map(str::to_owned) {
            Some(command) => self.execute_command(&command, Vec::new(), window, cx),
            None => Outcome::Ready(Ok(documentation.clone())),
        };
        cx.spawn_in(window, async move |workbench, cx| {
            let uri = match documentation {
                Outcome::Ready(result) => result,
                Outcome::Pending(pending) => pending.await.unwrap_or(Ok(Value::Null)),
            };
            let Some(uri) = uri.ok().and_then(|uri| Uri::from_json(&uri).ok()) else { return };
            let options = OpenOptions { open_external: true, ..OpenOptions::default() };
            let _ = workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_link(Target::Uri(uri), options, window, cx)));
        })
        .detach();
    }

    /// `_executeCommand`, then the Jupyter kernel whose id the command returned is selected; with none the sources show
    /// again. Unlike upstream only the newest choice counts, and a notebook reopened since is left alone.
    fn run_provided_kernel_source(&mut self, view_type: &str, uri: &Value, command: &Value, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let key = crate::notebook::uri_string(uri);
        let Some(instance) = self.host.notebooks.model(&key).map(|model| model.instance) else { return Outcome::Ready(Ok(json!(false))) };
        let before = self.host.notebooks.kernels.choose(view_type, &key, Choice::Pending);
        let choices = self.host.notebooks.kernels.choices(view_type, &key);
        let run = match command.as_str() {
            Some(id) => self.execute_command(id, Vec::new(), window, cx),
            None => {
                let args = command["arguments"].as_array().filter(|args| !args.is_empty()).cloned().unwrap_or_else(|| vec![json!({ "uri": uri, "$mid": 14 })]);
                self.execute_command(command["id"].as_str().unwrap_or_default(), args, window, cx)
            }
        };
        let (view_type, uri) = (view_type.to_owned(), uri.clone());
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let result = match run {
                Outcome::Ready(result) => result,
                Outcome::Pending(pending) => pending.await.unwrap_or_else(|_| Err(json!("canceled"))),
            };
            let outcome = workbench.update_in(cx, |workbench, window, cx| {
                let notebooks = &mut workbench.host.notebooks;
                let newest = notebooks.kernels.choices(&view_type, &key) == choices;
                if newest {
                    notebooks.kernels.withdraw_choice(&view_type, &key, before);
                }
                match result {
                    Ok(_) if notebooks.model(&key).is_none_or(|model| model.instance != instance) => Outcome::Ready(Ok(json!(false))),
                    Ok(_) if !newest => Outcome::Ready(Ok(json!(true))),
                    Ok(Value::String(id)) if !id.is_empty() => {
                        let id = format!("{JUPYTER_EXTENSION_ID}/{id}");
                        if notebooks.kernels.matching(&view_type, &key).0.iter().any(|kernel| kernel.id == id) {
                            workbench.select_picked_kernel(&view_type, &uri, &id, cx);
                        } else {
                            // A run that waits for the choice must not take another kernel.
                            notebooks.kernels.choose(&view_type, &key, Choice::Kernel(id));
                        }
                        Outcome::Ready(Ok(json!(true)))
                    }
                    Ok(_) => workbench.show_kernel_source_picker(&key, false, window, cx),
                    Err(error) => {
                        eprintln!("Kernel source command failed: {error}");
                        Outcome::Ready(Ok(json!(false)))
                    }
                }
            });
            let _ = sender.send(match outcome {
                Ok(Outcome::Ready(result)) => result,
                Ok(Outcome::Pending(pending)) => pending.await.unwrap_or(Ok(json!(false))),
                Err(_) => Ok(json!(false)),
            });
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// `_calculdateKernelSources`: the kernels by extension, then the actions of the providers and the
    /// `notebook/kernelSource` actions. With none of them the recommendations, but not while a provider `waits`.
    fn kernel_sources(&self, picker: &SourcePicker, waits: bool, window: &Window) -> Vec<(Item, SourcePick)> {
        let (key, view_type) = (picker.notebook.as_str(), picker.view_type.as_str());
        let provided: Vec<&Value> = picker.provided.iter().flat_map(|(_, actions)| actions).collect();
        let (all, _) = self.host.notebooks.kernels.matching(view_type, key);
        // The editor's scoped context keys: the notebook's own, also when another editor is active.
        let mut context = self.key_context(window);
        if let Some(model) = self.host.notebooks.model(key).filter(|_| self.active_notebook_editor().is_none_or(|editor| editor.notebook != key)) {
            if let Ok((scheme, path)) = super::host_requests::uri_parts(&model.uri) {
                self.notebook_resource_context(scheme, &path, &mut context);
            }
            context.insert("notebookType".into(), json!(model.view_type));
            self.notebook_kernel_context(model, &mut context);
        }
        let actions = kernel_source_actions(&self.menus, &context);
        if !waits && all.is_empty() && actions.is_empty() && provided.is_empty() {
            return self.kernel_recommendations(key);
        }
        let mut groups: Vec<(String, Vec<&Kernel>)> = Vec::new();
        for kernel in all.into_iter().filter(|kernel| !kernel.extension.eq_ignore_ascii_case(JUPYTER_EXTENSION_ID)) {
            match groups.iter_mut().find(|(extension, _)| *extension == kernel.extension) {
                Some((_, kernels)) => kernels.push(kernel),
                None => groups.push((kernel.extension.clone(), vec![kernel])),
            }
        }
        let mut picks = Vec::new();
        for (extension, kernels) in groups {
            if let [kernel] = kernels[..] {
                picks.push((Item { label: kernel.label.clone(), ..Default::default() }, SourcePick::Kernel(kernel.id.clone())));
                continue;
            }
            let manifest = self.extensions.iter().find(|scanned| scanned.id.eq_ignore_ascii_case(&extension)).map(|scanned| &scanned.description);
            let source = manifest.and_then(|manifest| manifest["displayName"].as_str().or(manifest["description"].as_str())).unwrap_or(&extension).to_owned();
            let ids = kernels.iter().map(|kernel| kernel.id.clone()).collect();
            picks.push((Item { label: source.clone(), ..Default::default() }, SourcePick::Group { source, kernels: ids }));
        }
        for action in provided.into_iter().filter(|action| action["command"].is_object() || action["command"].as_str().is_some_and(|id| !id.is_empty())) {
            let documentation = action["documentation"].clone();
            let learn_more = || Button { handle: 0, codicon: Some("info".into()), tooltip: Some(crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#learnMoreTooltip"), "Learn More").into_owned()), ..Button::default() };
            let item = Item {
                label: action["label"].as_str().unwrap_or_default().to_owned(),
                description: action["description"].as_str().map(str::to_owned),
                buttons: if documentation.is_null() { Vec::new() } else { vec![learn_more()] },
                ..Default::default()
            };
            picks.push((item, SourcePick::Provided { command: action["command"].clone(), documentation }));
        }
        for (id, title) in actions {
            picks.push((Item { label: title.clone(), ..Default::default() }, SourcePick::Action { id, title }));
        }
        picks
    }

    /// `SourceAction.runAction`: the command with the notebook (`MarshalledId.NotebookActionContext`); while it runs
    /// the kernel status shows its label, and a second pick waits for the same run.
    fn run_kernel_source_action(&mut self, key: &str, uri: &Value, id: &str, title: &str, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.notebook_views.running_sources.contains_key(key) {
            return Outcome::Ready(Ok(json!(true)));
        }
        self.notebook_views.running_sources.insert(key.to_owned(), title.to_owned());
        cx.notify();
        let run = self.execute_command(id, vec![json!({ "uri": uri, "$mid": 14 })], window, cx);
        let key = key.to_owned();
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn(async move |workbench, cx| {
            if let Outcome::Pending(pending) = run {
                // `_runAction` only warns when the command fails.
                if let Ok(Err(error)) = pending.await {
                    eprintln!("Kernel source command failed: {error}");
                }
            }
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.notebook_views.running_sources.remove(&key);
                cx.notify();
            });
            let _ = sender.send(Ok(json!(true)));
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// `_getKernelRecommendationsQuickPickItems`: Install/Enable suggested extensions for a Python notebook (none
    /// when they are installed and enabled: they may still be detecting kernels), then Browse marketplace.
    fn kernel_recommendations(&self, key: &str) -> Vec<(Item, SourcePick)> {
        let model = self.host.notebooks.model(key).expect("an open notebook");
        let mut picks = Vec::new();
        if let Some((extension_ids, display_name)) = suggested_language(model).and_then(|language| kernel_recommendation(&model.view_type, &language)) {
            let local = self.local_extensions();
            let enabled = extension_ids.iter().filter(|id| local.iter().any(|extension| extension.enablement.is_enabled() && extension.identifier().id.eq_ignore_ascii_case(id))).count();
            if enabled == extension_ids.len() {
                return Vec::new();
            }
            let item = Item { label: format!("$(lightbulb) {}", crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#installSuggestedKernel"), "Install/Enable suggested extensions")), description: Some(display_name.into()), ..Default::default() };
            picks.push((item, SourcePick::Install(extension_ids.iter().map(|id| (*id).to_owned()).collect())));
        }
        picks.push((Item { label: crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#searchForKernels"), "Browse marketplace for kernel extensions").into_owned(), ..Default::default() }, SourcePick::Marketplace));
        picks
    }

    /// `_selectOneKernel`: the kernels of one extension, titled "Select Kernel from <source>".
    fn show_extension_kernel_picker(&mut self, source: &str, kernel_ids: &[String], view_type: &str, uri: &Value, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let key = crate::notebook::uri_string(uri);
        let (all, _) = self.host.notebooks.kernels.matching(view_type, &key);
        let kernels: Vec<&Kernel> = kernel_ids.iter().filter_map(|id| all.iter().find(|kernel| kernel.id == *id).copied()).collect();
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.title = Some(crate::nls::localize_args("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectKernelFromExtension", "Select Kernel from {0}", &[source]));
        input.set_items(kernels.iter().enumerate().map(|(index, kernel)| Entry::Item(kernel_item(index as i64, kernel, None))).collect());
        let ids: Vec<String> = kernels.iter().map(|kernel| kernel.id.clone()).collect();
        let choice = self.choose(input, window, cx);
        let (view_type, uri) = (view_type.to_owned(), uri.clone());
        cx.spawn(async move |workbench, cx| {
            let Ok(Ok(handle)) = choice.await else { return };
            let Some(id) = handle.as_i64().and_then(|handle| ids.get(handle as usize)) else { return };
            let _ = workbench.update(cx, |workbench, cx| workbench.select_picked_kernel(&view_type, &uri, id, cx));
        })
        .detach();
        Outcome::Ready(Ok(json!(true)))
    }

    /// `_showKernelExtension`: disabled ones are enabled and missing ones installed, then `onNotebook:<type>` activates
    /// and the sources picker shows again; with nothing to do, the Extensions view searches `@tag:notebookKernel<Type>`.
    fn show_kernel_extensions(&mut self, key: &str, view_type: &str, extension_ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let local = self.local_extensions();
        let mut pending = Vec::new();
        for id in extension_ids {
            match local.iter().find(|extension| extension.identifier().id.eq_ignore_ascii_case(id)) {
                Some(extension) => {
                    let enabled = match extension.enablement {
                        EnablementState::DisabledWorkspace => EnablementState::EnabledWorkspace,
                        EnablementState::DisabledGlobally => EnablementState::EnabledGlobally,
                        EnablementState::DisabledByEnvironment => EnablementState::EnabledByEnvironment,
                        _ => continue,
                    };
                    pending.push(self.set_extension_enablement(std::slice::from_ref(id), enabled, cx));
                }
                None => pending.push(self.install_from_gallery(id.clone(), None, false, None, cx)),
            }
        }
        if pending.is_empty() {
            let pascal_cased: String = view_type.split(|c: char| !c.is_ascii_alphanumeric()).map(uppercase_first_letter).collect();
            return self.execute_command("workbench.extensions.search", vec![json!(format!("@tag:notebookKernel{pascal_cased}"))], window, cx);
        }
        let (key, view_type) = (key.to_owned(), view_type.to_owned());
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            for outcome in pending {
                if let Outcome::Pending(outcome) = outcome {
                    let _ = outcome.await;
                }
            }
            let Ok(activation) = workbench.update(cx, |workbench, _| workbench.host.activate_by_event(&format!("onNotebook:{view_type}"))) else { return };
            let _ = activation.await;
            let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.show_kernel_source_picker(&key, false, window, cx));
            let _ = sender.send(match outcome {
                Ok(Outcome::Pending(pending)) => pending.await.unwrap_or(Ok(json!(false))),
                Ok(Outcome::Ready(result)) => result,
                Err(_) => Ok(json!(false)),
            });
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// `labelService.getUriLabel(uri, { relative: true })`: a file inside a workspace folder relative to it, else
    /// its path.
    fn notebook_uri_label(&self, uri: &Value) -> String {
        if uri["scheme"] != "file" {
            return uri["path"].as_str().unwrap_or_default().to_owned();
        }
        let path = crate::uri::json_fs_path(uri);
        for folder in self.workspace_folders() {
            if let Ok(relative) = std::path::Path::new(&path).strip_prefix(&folder) {
                return relative.to_string_lossy().into_owned();
            }
        }
        path
    }
}

/// `toKernelQuickPick`: the selected kernel described as such.
fn kernel_item(handle: i64, kernel: &Kernel, selected: Option<&Kernel>) -> Item {
    let current = selected.is_some_and(|selected| selected.id == kernel.id);
    let description = match (current, &kernel.description) {
        (false, description) => description.clone(),
        (true, None) => Some(crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#current1"), "Currently Selected").into_owned()),
        (true, Some(description)) => Some(crate::nls::localize_args("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#current2", "{0} - Currently Selected", &[description])),
    };
    Item { handle, label: kernel.label.clone(), description, detail: kernel.detail.clone(), picked: current, ..Default::default() }
}

/// `getSuggestedLanguage`: the metadata's `language_info.name`, else the language of every non-markdown cell when
/// there are more than one and they agree.
fn suggested_language(model: &crate::notebook::NotebookModel) -> Option<String> {
    if let Some(name) = model.metadata["metadata"]["language_info"]["name"].as_str() {
        return Some(name.to_owned());
    }
    let languages: Vec<&str> = model.cells.iter().map(|cell| cell.language.as_str()).filter(|language| *language != "markdown").collect();
    match languages[..] {
        [first, _, ..] if languages.iter().all(|language| *language == first) => Some(first.to_owned()),
        _ => None,
    }
}

/// notebookBrowser.ts `KERNEL_RECOMMENDATIONS`.
fn kernel_recommendation(view_type: &str, language: &str) -> Option<(&'static [&'static str], &'static str)> {
    match (view_type, language) {
        ("jupyter-notebook", "python") => Some((&["ms-python.python", JUPYTER_EXTENSION_ID], "Python + Jupyter")),
        _ => None,
    }
}

fn uppercase_first_letter(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}
