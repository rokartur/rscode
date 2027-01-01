//! workspace.contribution.ts `WorkspaceTrustUXHandler`: the Restricted Mode status entry and banner of an untrusted
//! window, and the Workspaces trust commands.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use exthost::extension_management::Job;
use exthost::main_thread::serialized_error;
use exthost::scan::ScannedExtension;
use futures::channel::oneshot;
use gpui::{Context, Div, ParentElement, Rgba, Stateful, Window};
use serde_json::{Value, json};

use super::Workbench;
use super::banner::BannerItem;
use super::dialog_view::{CustomDialog, DialogButton, DialogResult};
use super::host_requests::uri_parts;
use super::hover::{HoverContent, HoverOptions};
use crate::commands::Outcome;
use crate::main_thread_status_bar::StatusEntry;
use crate::quick_input::path_label;
use crate::uri::Uri;
use crate::workspace_trust::{BANNER_DISMISSED_KEY, ResourceTrustRequest, STARTUP_PROMPT_SHOWN_KEY, TrustUri};

#[cfg(test)]
mod tests;

pub(super) const MANAGE_TRUST_COMMAND_ID: &str = "workbench.trust.manage";
const CONFIGURE_TRUST_COMMAND_ID: &str = "workbench.trust.configure";
const LIST_UNSUPPORTED_EXTENSIONS_COMMAND_ID: &str = "workbench.extensions.action.listWorkspaceUnsupportedExtensions";
const LEARN_MORE_URL: &str = "https://aka.ms/vscode-workspace-trust";

impl Workbench {
    pub(super) fn register_workspace_trust_commands(&mut self) {
        self.commands.register(CONFIGURE_TRUST_COMMAND_ID, |workbench, _, window, cx| {
            workbench.execute_command("workbench.action.openSettings", vec![json!({ "query": "@tag:workspaceTrust" })], window, cx)
        });
    }

    /// `showModalOnStart`: the startup prompt of an untrusted folder or workspace, per
    /// `security.workspace.trust.startupPrompt`.
    pub(crate) fn show_trust_modal_on_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace() else { return };
        if !self.workspace_trust.enabled || self.workspace_trust.is_trusted() {
            return;
        }
        // "Don't show modal prompt for virtual workspaces by default": virtualWorkspace.ts `isVirtualWorkspace` (every
        // folder virtual; the workspace file is a `file` path here, so a window without folders is not), unless a folder
        // is `http` or `https` (`matchesSomeScheme`, ignoring case).
        let network = workspace.folders.iter().any(|folder| crate::trusted_domains::is_http(folder.uri()));
        if workspace.is_virtual() && !network {
            return;
        }
        let prompt = self.setting("security.workspace.trust.startupPrompt");
        let shown = self.workspace_storage.lock().unwrap().get(STARTUP_PROMPT_SHOWN_KEY) == Some("true");
        if prompt == "never" || (prompt == "once" && shown) {
            return;
        }
        let folder = workspace.file.is_none();
        let label = match &workspace.file {
            None => path_label(workspace.folders[0].fs_path(), None),
            Some(file) => crate::nls::localize_args("vs/workbench/services/label/common/labelService#workspaceNameVerbose", "{0} (Workspace)", &[&path_label(&file.with_extension(""), None)]),
        };
        // No productService.nameShort " Dev" suffix: the port names itself as a release build (port/notes.md Branding).
        let details = vec![
            if folder { crate::nls::localize_args("vs/workbench/contrib/workspace/browser/workspace.contribution#folderStartupTrustDetails", "{0} provides features that may automatically execute files in this folder.", &[crate::product::name_short()]) } else { crate::nls::localize_args("vs/workbench/contrib/workspace/browser/workspace.contribution#workspaceStartupTrustDetails", "{0} provides features that may automatically execute files in this workspace.", &[crate::product::name_short()]) },
            crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#startupTrustRequestLearnMore"), "If you don't trust the authors of these files, we recommend to continue in restricted mode as the files may be malicious. See [our docs](https://aka.ms/vscode-workspace-trust) to learn more.").into(),
            format!("`{label}`"),
        ];
        let checkbox = self.workspace_trust.parent_folder().and_then(|parent| parent.file_name()).map(|name| {
            crate::nls::localize_args(
                "vs/workbench/contrib/workspace/browser/workspace.contribution#checkboxString",
                "Trust the authors of all files in the parent folder '{0}'",
                &[&name.to_string_lossy()],
            )
        });
        let dialog = CustomDialog {
            icon: "shield",
            message: if folder {
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#folderTrust"), "Do you trust the authors of the files in this folder?")
            } else {
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#workspaceTrust"), "Do you trust the authors of the files in this workspace?")
            }
            .into_owned(),
            detail: None,
            details,
            inputs: Vec::new(),
            checkbox,
            checkbox_checked: false,
            buttons: vec![
                DialogButton {
                    label: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#trustOption"), "&&Yes, I trust the authors").into(),
                    detail: Some(
                        if folder {
                            crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#trustFolderOptionDescription"), "Trust folder and enable all features")
                        } else {
                            crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#trustWorkspaceOptionDescription"), "Trust workspace and enable all features")
                        }
                        .into_owned(),
                    ),
                },
                DialogButton {
                    label: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#dontTrustOption"), "&&No, I don't trust the authors").into(),
                    detail: Some(
                        if folder {
                            crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#dontTrustFolderOptionDescription"), "Open folder in restricted mode")
                        } else {
                            crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#dontTrustWorkspaceOptionDescription"), "Open workspace in restricted mode")
                        }
                        .into_owned(),
                    ),
                },
            ],
            cancel: None,
        };
        self.workspace_trust.startup_prompt_open = true;
        let answer = self.show_custom_dialog(dialog, cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let Ok(DialogResult { button, checkbox_checked, .. }) = answer.await else { return };
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                workbench.workspace_trust.startup_prompt_open = false;
                workbench.workspace_storage.lock().unwrap().set(STARTUP_PROMPT_SHOWN_KEY, "true".into());
                match (button, checkbox_checked) {
                    (0, true) => workbench.set_parent_folder_trust(window, cx),
                    (0, false) => workbench.complete_workspace_trust_request(window, cx),
                    _ => workbench.resolve_workspace_trust_requests(Value::Null),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// mainThreadWorkspace.ts `$requestWorkspaceTrust`: WorkspaceTrustRequestHandler's modal dialog. Callers
    /// arriving while a request is open share its answer.
    pub(crate) fn request_workspace_trust(&mut self, options: &Value, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.workspace_trust.is_trusted() {
            return Outcome::Ready(Ok(json!(true)));
        }
        let (sender, receiver) = oneshot::channel();
        self.workspace_trust.requests.push(sender);
        if self.workspace_trust.requests.len() > 1 || self.workspace_trust.startup_prompt_open {
            return Outcome::Pending(receiver);
        }
        let workspace_language = self.workspace().is_none_or(|workspace| workspace.file.is_some());
        let (message, trust_label) = match workspace_language {
            true => (
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#workspaceTrust"), "Do you trust the authors of the files in this workspace?"),
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#grantWorkspaceTrustButton"), "&&Trust Workspace & Continue"),
            ),
            false => (
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#folderTrust"), "Do you trust the authors of the files in this folder?"),
                crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#grantFolderTrustButton"), "&&Trust Folder & Continue"),
            ),
        };
        let details = options["message"].as_str().map_or_else(
            || {
                crate::nls::localize_key(
                    Some("vs/workbench/contrib/workspace/browser/workspace.contribution#immediateTrustRequestMessage"),
                    "A feature you are trying to use may be a security risk if you do not trust the source of the files or folders you currently have open.",
                )
                .into_owned()
            },
            str::to_owned,
        );
        let dialog = CustomDialog {
            icon: "shield",
            message: message.into(),
            detail: None,
            details: vec![
                details,
                crate::nls::localize_key(
                    Some("vs/workbench/contrib/workspace/browser/workspace.contribution#immediateTrustRequestLearnMore"),
                    "If you don't trust the authors of these files, we do not recommend continuing as the files may be malicious. See [our docs](https://aka.ms/vscode-workspace-trust) to learn more.",
                )
                .into(),
            ],
            inputs: Vec::new(),
            checkbox: None,
            checkbox_checked: false,
            buttons: vec![
                DialogButton { label: trust_label.into(), detail: None },
                DialogButton { label: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#manageWorkspaceTrustButton"), "&&Manage").into(), detail: None },
                DialogButton { label: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#cancelWorkspaceTrustButton"), "Cancel").into(), detail: None },
            ],
            cancel: Some(2),
        };
        let answer = self.show_custom_dialog(dialog, cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let Ok(DialogResult { button, .. }) = answer.await else { return };
            let _ = workbench.update_in(cx, |workbench, window, cx| match button {
                0 => workbench.complete_workspace_trust_request(window, cx),
                1 => {
                    workbench.resolve_workspace_trust_requests(Value::Null);
                    workbench.execute_command(MANAGE_TRUST_COMMAND_ID, Vec::new(), window, cx);
                }
                _ => workbench.resolve_workspace_trust_requests(Value::Null),
            });
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// mainThreadWorkspace.ts `$isResourceTrusted`: `getUriTrustInfo` of the revived URI, any scheme.
    pub(crate) fn is_resource_trusted(&self, uri: &Value) -> Outcome {
        if !self.workspace_trust.enabled {
            return Outcome::Ready(Ok(json!(true)));
        }
        Outcome::Ready(revive_uri(uri).map(|uri| json!(self.workspace_trust.is_uri_trusted(&TrustUri::of(&uri)))))
    }

    /// mainThreadWorkspace.ts `$requestResourceTrust` + workspaceTrust.ts `requestResourcesTrust` +
    /// workspace.contribution.ts `onDidInitiateResourcesTrustRequest`: returns `true` at once when trust is off or
    /// every requested resource is already trusted; otherwise prompts with the resource trust modal dialog,
    /// coalescing identical and overlapping concurrent requests as upstream does.
    pub(crate) fn request_resource_trust(&mut self, options: &Value, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if !self.workspace_trust.enabled {
            return Outcome::Ready(Ok(json!(true)));
        }
        let parsed = match ResourceTrustOptions::parse(options) {
            Ok(parsed) => parsed,
            Err(error) => return Outcome::Ready(Err(error)),
        };
        let host_gen = (self.extension_host_starts, self.extension_host_stopped);
        let first = self.step_resource_trust(&parsed, window, cx);
        let mut step = match first {
            ResourceTrustStep::Done(value) => return Outcome::Ready(Ok(value)),
            step => step,
        };
        let (sender, receiver) = oneshot::channel();
        cx.spawn_in(window, async move |workbench, cx| {
            let answer = loop {
                match step {
                    ResourceTrustStep::Done(value) => break value,
                    ResourceTrustStep::WaitSame(rx) => match rx.await.ok().flatten() {
                        Some(true) => {}
                        Some(false) => break json!(false),
                        None => break Value::Null,
                    },
                    ResourceTrustStep::WaitOverlapping(rxs) => {
                        let mut declined = false;
                        let mut unresolved = false;
                        for rx in rxs {
                            match rx.await.ok().flatten() {
                                Some(false) => declined = true,
                                None => unresolved = true,
                                Some(true) => {}
                            }
                        }
                        if declined {
                            break json!(false);
                        }
                        if unresolved {
                            break Value::Null;
                        }
                    }
                }
                if sender.is_canceled() {
                    break Value::Null;
                }
                let Ok(Some(next)) = workbench.update_in(cx, |workbench, window, cx| {
                    if (workbench.extension_host_starts, workbench.extension_host_stopped) != host_gen {
                        return None;
                    }
                    Some(workbench.step_resource_trust(&parsed, window, cx))
                }) else {
                    break Value::Null;
                };
                step = next;
            };
            let _ = sender.send(Ok(answer));
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// One iteration of `WorkspaceTrustRequestService.requestResourcesTrust`.
    fn step_resource_trust(&mut self, options: &ResourceTrustOptions, window: &mut Window, cx: &mut Context<Self>) -> ResourceTrustStep {
        if !self.workspace_trust.enabled {
            return ResourceTrustStep::Done(json!(true));
        }
        let untrusted: Vec<(Uri, bool)> = options.resources.iter().filter(|(uri, _)| !self.workspace_trust.is_uri_trusted(&TrustUri::of(uri))).cloned().collect();
        if untrusted.is_empty() {
            return ResourceTrustStep::Done(json!(true));
        }
        let untrusted_set: HashSet<String> = untrusted.iter().map(|(uri, _)| uri.to_string(false)).collect();
        let overlapping: Vec<usize> = self
            .workspace_trust
            .resource_requests
            .iter()
            .enumerate()
            .filter(|(_, request)| request.keys.iter().any(|key| untrusted_set.contains(key)))
            .map(|(index, _)| index)
            .collect();
        if let Some(same) = overlapping.iter().copied().find(|&index| self.workspace_trust.resource_requests[index].keys == untrusted_set) {
            let (tx, rx) = oneshot::channel();
            self.workspace_trust.resource_requests[same].waiters.push(tx);
            return ResourceTrustStep::WaitSame(rx);
        }
        if !overlapping.is_empty() {
            let mut receivers = Vec::with_capacity(overlapping.len());
            for index in overlapping {
                let (tx, rx) = oneshot::channel();
                self.workspace_trust.resource_requests[index].waiters.push(tx);
                receivers.push(rx);
            }
            return ResourceTrustStep::WaitOverlapping(receivers);
        }
        let id = self.workspace_trust.next_resource_request_id();
        let uris: Vec<TrustUri> = untrusted.iter().map(|(uri, _)| TrustUri::of(uri)).collect();
        let (tx, rx) = oneshot::channel();
        self.workspace_trust.resource_requests.push(ResourceTrustRequest { id, keys: untrusted_set, uris, waiters: vec![tx] });
        let dialog = resource_trust_dialog(&untrusted, options);
        let answer = self.show_custom_dialog(dialog, cx);
        self.dialogs.last_mut().expect("just pushed").resource_trust_request_id = Some(id);
        cx.spawn_in(window, async move |workbench, cx| {
            let Ok(DialogResult { button, .. }) = answer.await else {
                let _ = workbench.update(cx, |workbench, _| workbench.cancel_resource_trust_request(id));
                return;
            };
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.complete_resource_trust_request(id, button == 0, window, cx));
        })
        .detach();
        ResourceTrustStep::WaitSame(rx)
    }

    /// `completeResourcesTrustRequest`: persists trust (or refusal) for the dialog's URIs and wakes every waiter.
    fn complete_resource_trust_request(&mut self, id: u64, trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.workspace_trust.resource_requests.iter().position(|request| request.id == id) else { return };
        let request = self.workspace_trust.resource_requests.remove(index);
        let empty_window_trusted = self.setting("security.workspace.trust.emptyWindow") == true;
        let result = self.workspace_trust.set_uris_trust(&request.uris, trusted, &mut self.workspace_storage.lock().unwrap(), empty_window_trusted);
        let answer = match result {
            Ok(changed) => {
                if changed {
                    self.workspace_trust_changed(window, cx);
                }
                if trusted && request.uris.iter().any(|uri| !self.workspace_trust.is_uri_trusted(uri)) { None } else { Some(trusted) }
            }
            Err(error) => {
                self.notify_error(crate::nls::localize_key(Some("vs/workbench/services/workspaces/common/workspaceTrust#unresolvedWorkspaceTrustSource"), error));
                None
            }
        };
        for waiter in request.waiters {
            let _ = waiter.send(answer);
        }
        cx.notify();
    }

    fn cancel_resource_trust_request(&mut self, id: u64) {
        let Some(index) = self.workspace_trust.resource_requests.iter().position(|request| request.id == id) else { return };
        let request = self.workspace_trust.resource_requests.remove(index);
        for waiter in request.waiters {
            let _ = waiter.send(None);
        }
    }

    pub(super) fn cancel_all_resource_trust_requests(&mut self, cx: &mut Context<Self>) {
        let mut canceled = HashSet::new();
        for request in self.workspace_trust.resource_requests.drain(..) {
            canceled.insert(request.id);
            for waiter in request.waiters {
                let _ = waiter.send(None);
            }
        }
        if !canceled.is_empty() {
            let before = self.dialogs.len();
            self.dialogs.retain(|shown| !shown.resource_trust_request_id.is_some_and(|id| canceled.contains(&id)));
            if self.dialogs.len() != before {
                cx.notify();
            }
        }
    }

    /// `completeWorkspaceTrustRequest(true)`; a refused trust cancels the request (`undefined`) and shows the error.
    fn complete_workspace_trust_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty_window_trusted = self.setting("security.workspace.trust.emptyWindow") == true;
        let changed = self.workspace_trust.set_workspace_trust(true, &mut self.workspace_storage.lock().unwrap(), empty_window_trusted);
        match changed {
            Ok(changed) => {
                self.resolve_workspace_trust_requests(json!(true));
                if changed {
                    self.workspace_trust_changed(window, cx);
                }
            }
            Err(error) => {
                self.resolve_workspace_trust_requests(Value::Null);
                self.notify_error(crate::nls::localize_key(Some("vs/workbench/services/workspaces/common/workspaceTrust#unresolvedWorkspaceTrustSource"), error));
            }
        }
    }

    fn set_parent_folder_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty_window_trusted = self.setting("security.workspace.trust.emptyWindow") == true;
        let changed = self.workspace_trust.set_parent_folder_trust(true, &mut self.workspace_storage.lock().unwrap(), empty_window_trusted);
        self.resolve_workspace_trust_requests(json!(self.workspace_trust.is_trusted()));
        if changed {
            self.workspace_trust_changed(window, cx);
        }
    }

    /// `setWorkspaceTrust` from the Workspace Trust editor's Trust and Don't Trust buttons.
    pub(super) fn set_workspace_trust(&mut self, trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let empty_window_trusted = self.setting("security.workspace.trust.emptyWindow") == true;
        let changed = self.workspace_trust.set_workspace_trust(trusted, &mut self.workspace_storage.lock().unwrap(), empty_window_trusted);
        match changed {
            Ok(true) => self.workspace_trust_changed(window, cx),
            Ok(false) => {}
            Err(error) => self.notify_error(crate::nls::localize_key(Some("vs/workbench/services/workspaces/common/workspaceTrust#unresolvedWorkspaceTrustSource"), error)),
        }
    }

    /// `setUrisTrust` from the Workspace Trust editor's trusted folders table.
    pub(super) fn set_trusted_folders(&mut self, paths: &[PathBuf], trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let empty_window_trusted = self.setting("security.workspace.trust.emptyWindow") == true;
        let uris: Vec<TrustUri> = paths.iter().cloned().map(TrustUri::File).collect();
        if self.workspace_trust.set_uris_trust(&uris, trusted, &mut self.workspace_storage.lock().unwrap(), empty_window_trusted) == Ok(true) {
            self.workspace_trust_changed(window, cx);
        }
        cx.notify();
    }

    fn resolve_workspace_trust_requests(&mut self, answer: Value) {
        for request in self.workspace_trust.requests.drain(..) {
            let _ = request.send(Ok(answer.clone()));
        }
    }

    /// extensionEnablementWorkspaceTrustTransitionParticipant.ts, then `onDidChangeTrust`: granting trust notifies the
    /// host (`$onDidGrantWorkspaceTrust`) before starting the extensions it enables (`$deltaExtensions`) so
    /// `workspace.isTrusted` is already `true` when their `activate()` runs; losing it restarts the host without them.
    fn workspace_trust_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trusted = self.workspace_trust.is_trusted();
        let before = self.model_creation_options();
        let change = self.settings.lock().unwrap().update_workspace_trust(trusted);
        if trusted {
            // Before the extensions trust enables: this configuration lacks their defaults, so sent after the delta it
            // would replace the one the host sends with them, and `git` would read `git.enabled` as unset.
            self.configuration_changed(&change, before, cx);
            // Before `$deltaExtensions` activates newly-enabled extensions (e.g. `vscode.git`), so `workspace.isTrusted`
            // is already `true` when their `activate()` runs.
            self.host.send("ExtHostWorkspace", "$onDidGrantWorkspaceTrust", Vec::new());
            let running: Vec<String> = self.extensions.iter().map(|extension| extension.id.to_lowercase()).collect();
            let to_add: Vec<ScannedExtension> = self.extensions_to_run().into_iter().filter(|extension| !running.contains(&extension.id.to_lowercase())).collect();
            if !to_add.is_empty() {
                drop(self.run_extension_jobs(vec![Job::Delta(to_add, Vec::new())], None, cx, |error| error));
            }
        } else {
            self.stop_rscode_components();
            self.restart_extension_host(
                &crate::nls::localize_key(
                    Some("vs/workbench/contrib/extensions/browser/extensionEnablementWorkspaceTrustTransitionParticipant#restartExtensionHost.reason"),
                    "Changing workspace trust",
                ),
                window,
                cx,
            );
            self.configuration_changed(&change, before, cx);
        }
        self.schedule_unsupported_settings_markers(cx);
        cx.notify();
    }

    /// `WorkbenchState`'s word in the Restricted Mode texts: window, folder or workspace.
    pub(super) fn trust_target(&self) -> &'static str {
        match self.workspace() {
            None => "window",
            Some(workspace) if workspace.file.is_some() => "workspace",
            Some(_) => "folder",
        }
    }

    /// `getRestrictedModeStatusbarEntry`, added at `status.host` with priority Infinity: the first left item, as the
    /// remote indicator is removed.
    pub(super) fn restricted_mode_status_item(&self, foreground: Rgba, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.workspace_trust.is_trusted() {
            return None;
        }
        let target = self.trust_target();
        let entry = StatusEntry {
            entry_id: "status.workspaceTrust".into(),
            extension_id: None,
            id: "status.workspaceTrust".into(),
            name: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#status.WorkspaceTrust"), "Workspace Trust").into(),
            text: format!("$(shield) {}", crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#untrusted"), "Restricted Mode")),
            tooltip: None,
            command: Some(json!(MANAGE_TRUST_COMMAND_ID)),
            color: None,
            background_color: None,
            kind: Some("prominent"),
            align_left: true,
            priority: f64::INFINITY,
            secondary: 0,
            show_progress: false,
        };
        let links: [&str; 2] = [&format!("command:{LIST_UNSUPPORTED_EXTENSIONS_COMMAND_ID}"), &format!("command:{MANAGE_TRUST_COMMAND_ID}")];
        let tooltip = match target {
            "window" => crate::nls::localize_args(
                "vs/workbench/contrib/workspace/browser/workspace.contribution#status.tooltipUntrustedWindow2",
                "Running in Restricted Mode\n\nSome [features are disabled]({0}) because this [window is not trusted]({1}).",
                &links,
            ),
            "folder" => crate::nls::localize_args(
                "vs/workbench/contrib/workspace/browser/workspace.contribution#status.tooltipUntrustedFolder2",
                "Running in Restricted Mode\n\nSome [features are disabled]({0}) because this [folder is not trusted]({1}).",
                &links,
            ),
            _ => crate::nls::localize_args(
                "vs/workbench/contrib/workspace/browser/workspace.contribution#status.tooltipUntrustedWorkspace2",
                "Running in Restricted Mode\n\nSome [features are disabled]({0}) because this [workspace is not trusted]({1}).",
                &links,
            ),
        };
        // Drawn first on the left: `first-visible-item`.
        let item = self.extension_status_item(&entry, true, foreground, cx);
        Some(item.child(self.hover_target("status.workspaceTrust", HoverContent::Markdown(json!({ "value": tooltip, "isTrusted": true, "supportThemeIcons": true })), HoverOptions::status_bar())))
    }

    /// `getBannerItem`: while the window is untrusted, unless `security.workspace.trust.banner` hides it or it was
    /// closed with `untilDismissed`.
    pub(super) fn restricted_mode_banner(&self) -> Option<BannerItem> {
        if self.workspace_trust.is_trusted() || self.workspace_trust.startup_prompt_open {
            return None;
        }
        let setting = self.setting("security.workspace.trust.banner");
        let dismissed = self.workspace_storage.lock().unwrap().get(BANNER_DISMISSED_KEY) == Some("true");
        if setting == "never" || (setting == "untilDismissed" && dismissed) {
            return None;
        }
        Some(BannerItem {
            id: "workbench.banner.restrictedMode",
            icon: "shield",
            message: match self.trust_target() {
                "window" => crate::nls::localize_key(
                    Some("vs/workbench/contrib/workspace/browser/workspace.contribution#restrictedModeBannerMessageWindow"),
                    "Restricted Mode is intended for safe code browsing. Trust this window to enable all features.",
                ),
                "folder" => crate::nls::localize_key(
                    Some("vs/workbench/contrib/workspace/browser/workspace.contribution#restrictedModeBannerMessageFolder"),
                    "Restricted Mode is intended for safe code browsing. Trust this folder to enable all features.",
                ),
                _ => crate::nls::localize_key(
                    Some("vs/workbench/contrib/workspace/browser/workspace.contribution#restrictedModeBannerMessageWorkspace"),
                    "Restricted Mode is intended for safe code browsing. Trust this workspace to enable all features.",
                ),
            }
            .into_owned(),
            actions: vec![
                (crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#restrictedModeBannerManage"), "Manage"), "command:workbench.trust.manage"),
                (crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#restrictedModeBannerLearnMore"), "Learn More"), LEARN_MORE_URL),
            ],
            on_close: Some(Workbench::close_restricted_mode_banner),
            priority: 0,
        })
    }

    /// The banner's `onClose`: dismissed for this workspace in Restricted Mode.
    fn close_restricted_mode_banner(&mut self, cx: &mut Context<Self>) {
        self.workspace_storage.lock().unwrap().set(BANNER_DISMISSED_KEY, "true".into());
        cx.notify();
    }
}

struct ResourceTrustOptions {
    /// Requested resources in order: `(uri, is_workspace_file)`.
    resources: Vec<(Uri, bool)>,
    message: Option<String>,
    plural_message: Option<String>,
}

impl ResourceTrustOptions {
    fn parse(options: &Value) -> Result<Self, Value> {
        let mut resources = Vec::new();
        match options.get("uris").and_then(Value::as_array) {
            Some(uris) => {
                for uri in uris {
                    resources.push((revive_uri(uri)?, false));
                }
            }
            None => resources.push((revive_uri(&options["uri"])?, false)),
        }
        if let Some(workspace_file) = options.get("workspaceFile").filter(|value| !value.is_null()) {
            resources.push((revive_uri(workspace_file)?, true));
        }
        Ok(ResourceTrustOptions {
            resources,
            message: options["message"].as_str().map(str::to_owned),
            plural_message: options["pluralMessage"].as_str().map(str::to_owned),
        })
    }
}

enum ResourceTrustStep {
    Done(Value),
    WaitSame(oneshot::Receiver<Option<bool>>),
    WaitOverlapping(Vec<oneshot::Receiver<Option<bool>>>),
}

/// `URI.revive`: a `file` URI's authority is part of its `fsPath` (`//host/..`).
fn revive_uri(uri: &Value) -> Result<Uri, Value> {
    uri_parts(uri).and_then(|_| Uri::from_json(uri).map_err(|error| serialized_error(&error)))
}

/// `ILabelService.getUriLabel(uri)` for the resource trust dialog's path list.
fn resource_label(uri: &Uri) -> String {
    match uri.scheme.as_str() {
        "file" => path_label(Path::new(&uri.fs_path()), None),
        _ => uri.to_string(true),
    }
}

/// workspace.contribution.ts `onDidInitiateResourcesTrustRequest`: the resource trust modal dialog.
fn resource_trust_dialog(untrusted: &[(Uri, bool)], options: &ResourceTrustOptions) -> CustomDialog {
    // The untrusted folders are asked for together; the saved workspace file they belong to is trusted with them,
    // and listed only when it is all that is left to trust.
    let folders: Vec<&Uri> = untrusted.iter().filter(|(_, workspace_file)| !*workspace_file).map(|(uri, _)| uri).collect();
    let workspace_file = untrusted.iter().find(|(_, workspace_file)| *workspace_file).map(|(uri, _)| uri);
    let is_workspace = folders.is_empty() && workspace_file.is_some();
    let shown: Vec<&Uri> = if is_workspace { workspace_file.into_iter().collect() } else { folders };
    let is_folders = !is_workspace && shown.len() > 1;
    let choose = |folder, several, workspace| {
        if is_workspace {
            workspace
        } else if is_folders {
            several
        } else {
            folder
        }
    };
    let primary_detail = if is_workspace {
        crate::nls::localize_key(
            Some("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustWorkspaceDetails"),
            "You are trying to open an untrusted workspace. Do you trust the authors of this content?",
        )
        .into_owned()
    } else if let Some(message) = (if is_folders { options.plural_message.as_deref() } else { None }).or(options.message.as_deref()) {
        message.to_owned()
    } else if is_folders {
        crate::nls::localize_key(
            Some("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustFoldersDetails"),
            "You are trying to open untrusted folders. Do you trust the authors of this content?",
        )
        .into_owned()
    } else {
        crate::nls::localize_key(
            Some("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustDetails"),
            "You are trying to open an untrusted folder. Do you trust the authors of this content?",
        )
        .into_owned()
    };
    let mut details = vec![
        primary_detail,
        crate::nls::localize_key(
            Some("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustLearnMore"),
            "If you don't trust the authors of these files, we recommend not continuing as the files may be malicious. See [our docs](https://aka.ms/vscode-workspace-trust) to learn more.",
        )
        .into_owned(),
    ];
    details.extend(shown.iter().map(|uri| format!("`{}`", resource_label(uri))));
    let (message_key, message_default) = choose(
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustMessage", "Do you trust the authors of the files in this folder?"),
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustFoldersMessage", "Do you trust the authors of the files in these folders?"),
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#resourcesTrustWorkspaceMessage", "Do you trust the authors of the files in this workspace?"),
    );
    let (trust_key, trust_default) = choose(
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#trustResources", "&&Trust Folder & Continue"),
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#trustFoldersResources", "&&Trust Folders & Continue"),
        ("vs/workbench/contrib/workspace/browser/workspace.contribution#trustWorkspaceResources", "&&Trust Workspace & Continue"),
    );
    CustomDialog {
        icon: "shield",
        message: crate::nls::localize_key(Some(message_key), message_default).into_owned(),
        detail: None,
        details,
        inputs: Vec::new(),
        checkbox: None,
        checkbox_checked: false,
        buttons: vec![
            DialogButton { label: crate::nls::localize_key(Some(trust_key), trust_default).into_owned(), detail: None },
            DialogButton { label: crate::nls::localize_key(Some("vs/workbench/contrib/workspace/browser/workspace.contribution#cancelWorkspaceTrustButton"), "Cancel").into_owned(), detail: None },
        ],
        cancel: Some(1),
    }
}
