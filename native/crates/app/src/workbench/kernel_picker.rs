//! notebookKernelQuickPickStrategy.ts `KernelPickerMRUStrategy` and notebookKernelHistoryServiceImpl.ts: the kernel
//! picker of the notebook toolbar (`_notebook.selectKernel`), the recent kernels per notebook type in workspace
//! storage, and the kernel sources picker with its extension recommendations when no kernel matches.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures::future::join_all;
use gpui::{Context, Task, Window};
use serde_json::{Value, json};

use super::Workbench;
use crate::commands::Outcome;
use crate::contextkey::Context as ContextKeys;
use crate::extension_enablement::EnablementState;
use crate::menus::{MenuAction, MenuId, MenuItem, menu_actions};
use crate::notebook::kernels::{Kernel, association_args};
use crate::quick_input::{Button, Entry, Item, Kind, QuickInput};

const KERNEL_HISTORY_KEY: &str = "notebook.kernelHistory";
const MAX_KERNELS_IN_HISTORY: usize = 5;
const JUPYTER_EXTENSION_ID: &str = "ms-toolsai.jupyter";
/// The title bar back button's handle (`quickInputService.backButton`).
const BACK: i64 = -1;

/// An item of the kernel sources picker.
#[derive(Clone)]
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
    /// `isKernelSourceQuickPickItem`: an action of a `registerKernelSourceActionProvider` provider.
    Provided(Value),
}

/// `displaySelectAnotherQuickPick`'s picker, whose items follow the kernels and the providers.
pub(super) struct SourcePicker {
    input: i64,
    notebook: String,
    view_type: String,
    picks: Rc<RefCell<Vec<(Item, SourcePick)>>>,
    /// `requestId`: an answer to an older update is dropped.
    request: u32,
    /// `Event.debounce` of the changes.
    pending_update: Option<Task<()>>,
}

/// `KERNEL_PICKER_UPDATE_DEBOUNCE`.
const UPDATE_DEBOUNCE: Duration = Duration::from_millis(200);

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
    pub(super) fn show_kernel_picker(&mut self, skip_auto_run: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let Some(key) = self.active_notebook_editor().map(|editor| editor.notebook.clone()) else { return Outcome::Ready(Ok(json!(false))) };
        let model = self.host.notebooks.model(&key).expect("an editor shows an open notebook");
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
            return self.show_kernel_source_picker(None, true, window, cx);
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
                None => workbench.show_kernel_source_picker(None, false, window, cx),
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
    /// the extension recommendations; the back button returns to the first picker. It is for `notebook`, else the active one.
    fn show_kernel_source_picker(&mut self, notebook: Option<String>, kernel_list_empty: bool, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let notebook = notebook.or_else(|| self.active_notebook_editor().map(|editor| editor.notebook.clone()));
        // A provider's command can close the notebook it ran for.
        let Some((key, model)) = notebook.and_then(|key| Some((key.clone(), self.host.notebooks.model(&key)?))) else { return Outcome::Ready(Ok(json!(false))) };
        let (view_type, uri) = (model.view_type.clone(), model.uri.clone());
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.title = Some(if kernel_list_empty { crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#select"), "Select Kernel") } else { crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectAnotherKernel"), "Select Another Kernel") }.into_owned());
        input.placeholder = Some(crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#selectKernel.placeholder"), "Type to choose a kernel source").into_owned());
        input.buttons = vec![Button { handle: BACK, codicon: Some("quick-input-back".into()), tooltip: Some(crate::nls::localize_key(Some("vs/platform/quickinput/browser/quickInput#quickInput.back"), "Back").into_owned()), ..Button::default() }];
        input.busy = true;
        let choice = self.choose(input, window, cx);
        let picks = Rc::<RefCell<Vec<(Item, SourcePick)>>>::default();
        if let Some(input) = self.quick_inputs.current() {
            self.notebook_views.source_picker = Some(SourcePicker { input: input.id, notebook: key.clone(), view_type: view_type.clone(), picks: picks.clone(), request: 0, pending_update: None });
        }
        self.update_kernel_sources(true, window, cx);
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let Ok(Ok(handle)) = choice.await else { return drop(sender.send(Ok(json!(false)))) };
            let outcome = workbench.update_in(cx, |workbench, window, cx| {
                if handle == json!("back") {
                    return workbench.show_kernel_picker(true, window, cx);
                }
                let Some((_, pick)) = handle.as_i64().and_then(|handle| picks.borrow().get(handle as usize).cloned()) else { return Outcome::Ready(Ok(json!(false))) };
                match pick {
                    SourcePick::Kernel(id) => {
                        workbench.select_picked_kernel(&view_type, &uri, &id, cx);
                        Outcome::Ready(Ok(json!(true)))
                    }
                    SourcePick::Group { source, kernels } => workbench.show_extension_kernel_picker(&source, &kernels, &view_type, &uri, window, cx),
                    SourcePick::Marketplace => workbench.show_kernel_extensions(&view_type, &[], window, cx),
                    SourcePick::Install(ids) => workbench.show_kernel_extensions(&view_type, &ids, window, cx),
                    SourcePick::Action { id, title } => workbench.run_kernel_source_action(&key, &uri, &id, &title, window, cx),
                    SourcePick::Provided(action) => workbench.run_provided_source_action(&view_type, &uri, &action["command"], window, cx),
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

    /// `updateItems`: the providers' actions (`getKernelSourceActions2`), then the items; an empty first list keeps the
    /// progress bar, as the extension may still be registering its sources.
    fn update_kernel_sources(&mut self, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.open_source_picker() else { return };
        picker.request += 1;
        // A picker opened meanwhile counts its own requests from the start.
        let (request, view_type) = ((picker.input, picker.request), picker.view_type.clone());
        let handles: Vec<u64> = self.host.notebooks.kernels.source_providers.iter().filter(|(_, provider)| *provider == view_type).map(|(handle, _)| *handle).collect();
        if handles.is_empty() {
            return self.set_kernel_sources(request, Vec::new(), initial, window, cx);
        }
        self.with_current_quick_input(window, cx, |input| input.busy = true);
        let replies: Vec<_> = handles.into_iter().map(|handle| self.host.call_cancellable("ExtHostNotebookKernels", "$provideKernelSourceActions", vec![json!(handle)])).collect();
        cx.spawn_in(window, async move |workbench, cx| {
            let answers = join_all(replies).await;
            let actions = answers.into_iter().filter_map(|answer| answer.ok()?.ok()).flat_map(|actions| actions.as_array().cloned().unwrap_or_default()).collect();
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.set_kernel_sources(request, actions, initial, window, cx));
        })
        .detach();
    }

    fn set_kernel_sources(&mut self, request: (i64, u32), actions: Vec<Value>, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.open_source_picker().filter(|picker| (picker.input, picker.request) == request) else { return };
        let (notebook, view_type, shown) = (picker.notebook.clone(), picker.view_type.clone(), picker.picks.clone());
        if self.host.notebooks.model(&notebook).is_none() {
            return;
        }
        let picks = self.kernel_sources(&notebook, &view_type, actions, window);
        let busy = initial && picks.is_empty();
        let items = picks.iter().enumerate().map(|(index, (item, _))| Entry::Item(Item { handle: index as i64, ..item.clone() })).collect();
        shown.replace(picks);
        self.with_current_quick_input(window, cx, |input| {
            input.set_items(items);
            input.busy = busy;
        });
    }

    /// The sources picker, when it is the quick input that shows.
    fn open_source_picker(&mut self) -> Option<&mut SourcePicker> {
        let current = self.quick_inputs.current()?.id;
        self.notebook_views.source_picker.as_mut().filter(|picker| picker.input == current)
    }

    /// `onDidChangeSourceActions`, `onDidAddKernel` and `onDidRemoveKernel`: the open picker updates 200ms after the last.
    pub(super) fn kernel_sources_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let update = cx.spawn_in(window, async move |workbench, cx| {
            cx.background_executor().timer(UPDATE_DEBOUNCE).await;
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.update_kernel_sources(false, window, cx));
        });
        if let Some(picker) = self.open_source_picker() {
            picker.pending_update = Some(update);
        }
    }

    /// `onDidTriggerItemButton`: Learn More opens the action's documentation, a URI or the command that gives it.
    pub(crate) fn kernel_source_button(&mut self, input: i64, handle: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.open_source_picker().filter(|picker| picker.input == input) else { return };
        let Some((_, SourcePick::Provided(action))) = picker.picks.borrow().get(handle as usize).cloned() else { return };
        let open = |uri: &Value, cx: &mut Context<Self>| {
            if uri.is_object() {
                cx.open_url(&crate::debug::uri_string(uri));
            }
        };
        let Some(command) = action["documentation"].as_str() else { return open(&action["documentation"], cx) };
        match self.execute_command(command, Vec::new(), window, cx) {
            Outcome::Ready(Ok(uri)) => open(&uri, cx),
            Outcome::Ready(Err(_)) => {}
            Outcome::Pending(pending) => cx
                .spawn(async move |workbench, cx| {
                    if let Ok(Ok(uri)) = pending.await {
                        let _ = workbench.update(cx, |_, cx| open(&uri, cx));
                    }
                })
                .detach(),
        }
    }

    /// A picked provider action: its command answers the id of the Jupyter kernel to select, or nothing to come back to
    /// the picker.
    fn run_provided_source_action(&mut self, view_type: &str, uri: &Value, command: &Value, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // `_executeCommand`: a command without arguments gets the notebook.
        let arguments = command["arguments"].as_array().filter(|arguments| !arguments.is_empty()).cloned().unwrap_or_else(|| vec![json!({ "uri": uri, "$mid": 14 })]);
        let run = self.execute_command(command["id"].as_str().unwrap_or_default(), arguments, window, cx);
        let (view_type, uri) = (view_type.to_owned(), uri.clone());
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let answer = match run {
                Outcome::Ready(answer) => answer,
                Outcome::Pending(pending) => pending.await.unwrap_or(Ok(Value::Null)),
            };
            let Ok(answer) = answer else { return drop(sender.send(Ok(json!(false)))) };
            let outcome = workbench.update_in(cx, |workbench, window, cx| {
                let Some(id) = answer.as_str().filter(|id| !id.is_empty()).map(|id| format!("{JUPYTER_EXTENSION_ID}/{id}")) else { return workbench.show_kernel_source_picker(Some(crate::notebook::uri_string(&uri)), false, window, cx) };
                let key = crate::notebook::uri_string(&uri);
                if workbench.host.notebooks.kernels.matching(&view_type, &key).0.iter().any(|kernel| kernel.id == id) {
                    workbench.select_picked_kernel(&view_type, &uri, &id, cx);
                }
                Outcome::Ready(Ok(json!(true)))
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

    /// `_calculdateKernelSources`: the kernels by extension, the providers' actions, then the `notebook/kernelSource`
    /// ones.
    fn kernel_sources(&self, key: &str, view_type: &str, provided: Vec<Value>, window: &Window) -> Vec<(Item, SourcePick)> {
        let (all, _) = self.host.notebooks.kernels.matching(view_type, key);
        let actions = kernel_source_actions(&self.menus, &self.key_context(window));
        if all.is_empty() && actions.is_empty() && provided.is_empty() {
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
        for action in provided.into_iter().filter(|action| action["command"].is_object()) {
            let text = |key: &str| action[key].as_str().map(str::to_owned);
            let documented = !action["documentation"].is_null();
            let learn_more = documented.then(|| Button { handle: 0, codicon: Some("info".into()), tooltip: Some(crate::nls::localize_key(Some("vs/workbench/contrib/notebook/browser/viewParts/notebookKernelQuickPickStrategy#learnMoreTooltip"), "Learn More").into_owned()), ..Button::default() });
            let item = Item { label: text("label").unwrap_or_default(), description: text("description"), buttons: learn_more.into_iter().collect(), ..Default::default() };
            picks.push((item, SourcePick::Provided(action)));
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
    fn show_kernel_extensions(&mut self, view_type: &str, extension_ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> Outcome {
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
        let view_type = view_type.to_owned();
        let (sender, receiver) = futures::channel::oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            for outcome in pending {
                if let Outcome::Pending(outcome) = outcome {
                    let _ = outcome.await;
                }
            }
            let Ok(activation) = workbench.update(cx, |workbench, _| workbench.host.activate_by_event(&format!("onNotebook:{view_type}"))) else { return };
            let _ = activation.await;
            let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.show_kernel_source_picker(None, false, window, cx));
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
