//! The command registry of platform/commands/common/commands.ts (`CommandsRegistry`) and the
//! `executeCommand` of workbench/services/commands/common/commandService.ts. Workbench actions, editor
//! commands, keybindings and `vscode.commands` all run through it.

use std::collections::BTreeMap;
use std::rc::Rc;

use futures::FutureExt;
use futures::channel::oneshot;
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::workbench::Workbench;
use crate::workbench::webview_panels::WebviewMenuOwner;

#[derive(Clone)]
pub(crate) enum WebviewCommandTarget {
    Page(WebviewMenuOwner),
    /// Extension activation outlived the menu. Dismissal may have left no keyboard owner.
    DeferredPage(WebviewMenuOwner),
    Batch(WebviewMenuOwner),
    /// Each extension-host batch child is classified from its own arguments.
    ForwardedBatch,
    Unavailable,
}

impl WebviewCommandTarget {
    fn deferred(self) -> Self {
        match self {
            Self::Page(page) => Self::DeferredPage(page),
            other => other,
        }
    }

    pub(crate) fn menu_owner(&self) -> Option<&WebviewMenuOwner> {
        match self {
            Self::Page(owner) | Self::DeferredPage(owner) | Self::Batch(owner) => Some(owner),
            Self::ForwardedBatch | Self::Unavailable => None,
        }
    }

    // A native click leaves the last GPUI handle in place until the page's focus poll.
    pub(crate) fn permits_keyboard_clipboard(&self, keyboard: bool, active: bool, non_text_focus: bool, unchanged: bool) -> bool {
        let competing = cfg!(target_os = "windows") && non_text_focus && !unchanged;
        self.permits_clipboard(keyboard, active, competing)
    }

    pub(crate) fn permits_clipboard(&self, page_focused: bool, active_window: bool, competing_focus: bool) -> bool {
        match self {
            Self::Page(_) => true,
            Self::DeferredPage(_) => active_window && !competing_focus,
            // Linux releases the page keyboard for the menu without restoring it on dismissal.
            Self::Batch(_) => active_window && !competing_focus && (page_focused || cfg!(target_os = "linux")),
            Self::ForwardedBatch | Self::Unavailable => false,
        }
    }
}

#[cfg(target_os = "windows")]
fn needs_batch_handoff(id: &str, changed: bool) -> bool {
    // GPUI can still report the sidebar after a native click. A repeated
    // sidebar command explicitly requests the keyboard again.
    changed || id == "workbench.action.focusSideBar"
}

fn clipboard_command(id: &str) -> Option<&'static str> {
    match id {
        "editor.action.clipboardCutAction" => Some("cut"),
        "editor.action.clipboardCopyAction" => Some("copy"),
        "editor.action.clipboardPasteAction" => Some("paste"),
        _ => None,
    }
}

pub(crate) fn missing_webview_error(command: &str) -> Value {
    let label = match command {
        "cut" => crate::nls::localize_key(Some("vs/workbench/contrib/webview/browser/webview.contribution#cut"), "Cut"),
        "copy" => crate::nls::localize_key(Some("vs/workbench/contrib/webview/browser/webview.contribution#copy"), "Copy"),
        "paste" => crate::nls::localize_key(Some("vs/workbench/contrib/webview/browser/webview.contribution#paste"), "Paste"),
        _ => command.into(),
    };
    let message = crate::nls::localize_args("vs/platform/quickinput/browser/commandsQuickAccess#canNotRun", "Command '{0}' resulted in an error", &[&label]);
    let mut error = error_value(&message);
    error["code"] = json!("NoWebviewMenuTarget");
    error
}

/// What a command returns: a value now, or one an extension host sends later. Errors are `SerializedError`s.
pub enum Outcome {
    Ready(Result<Value, Value>),
    Pending(oneshot::Receiver<Result<Value, Value>>),
}

impl Outcome {
    pub fn done() -> Outcome {
        Outcome::Ready(Ok(Value::Null))
    }

    pub fn error(message: impl Into<String>) -> Outcome {
        Outcome::Ready(Err(error_value(&message.into())))
    }
}

pub type Handler = Rc<dyn Fn(&mut Workbench, Vec<Value>, &mut Window, &mut Context<Workbench>) -> Outcome>;

// An extension may pass its menu context back through executeCommand. A view
// type alone cannot distinguish multiple pages contributed by the same extension.
const MENU_INVOCATION: &str = "$rscodeWebviewMenuInvocation";

struct MenuInvocation {
    host: u32,
    window: gpui::WindowId,
    view_type: String,
    target: WebviewCommandTarget,
    /// The host serializes a rethrown callback error as a `CommandError` with only a message
    /// (extHostCommands.ts `_executeContributedCommand`), dropping the refusal's code.
    refused: Option<Value>,
    refusals: u64,
    parent: Option<String>,
    /// The first refused Cut or Copy and the last fallback written by this callback since refusal.
    clipboard_refusal: Option<(Value, Option<String>)>,
}

impl MenuInvocation {
    fn unreplaced_output(&self, cx: &gpui::App) -> Option<Value> {
        let (error, written) = self.clipboard_refusal.as_ref()?;
        (written.is_none() || *written != clipboard_text(cx)).then(|| error.clone())
    }
}

fn refusal_with_cause(mut refusal: Value, error: &Value) -> Value {
    for field in ["message", "stack"] {
        if let Some(value) = error.get(field) {
            refusal[field] = value.clone();
        }
    }
    refusal
}

fn is_menu_refusal(error: &Value) -> bool {
    error["code"] == "NoWebviewMenuTarget"
}

#[cfg(any(test, target_os = "windows"))]
fn clipboard_write_completed(before: u32, after: u32) -> bool {
    before != 0 && after != 0 && before != after
}

fn clipboard_output(text: &str) -> String {
    // Match GPUI's CF_UNICODETEXT write and subsequent LF-normalized read.
    #[cfg(target_os = "windows")]
    return text.replace('\0', " ").replace("\r\n", "\n");
    #[cfg(not(target_os = "windows"))]
    text.to_owned()
}

fn clipboard_text(cx: &gpui::App) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

/// Registrations of one id stack: the newest runs, and removing it brings back the one under it.
#[derive(Default)]
pub struct Commands {
    handlers: BTreeMap<String, Vec<(Registration, Handler)>>,
    next_registration: Registration,
    menu_invocations: BTreeMap<String, MenuInvocation>,
    /// Only installed while the handler runs. A batch captures its own copy across awaits.
    callback: Option<String>,
}

/// What `registerCommand` returns: disposing it removes that one registration, wherever it sits in its id's stack.
pub type Registration = u64;

/// `ICommandMetadata.args[].constraint` as a check of the JSON argument.
pub type Constraint = fn(&Value) -> bool;

/// `URI` as a constraint: a revived `UriComponents`.
pub fn is_uri(value: &Value) -> bool {
    value["scheme"].is_string()
}

/// position.ts `isIPosition`.
pub fn is_position(value: &Value) -> bool {
    value["lineNumber"].is_number() && value["column"].is_number()
}

impl Commands {
    fn inherits_menu_context(&self, key: &str, source: &str) -> bool {
        let mut current = self.menu_invocations.get(key);
        while let Some(parent) = current.and_then(|call| call.parent.as_deref()) {
            if source == parent {
                return true;
            }
            current = self.menu_invocations.get(parent);
        }
        false
    }

    /// The first refusal is the one a later clipboard step would have depended on.
    fn record_menu_refusal(&mut self, key: &str, error: &Value, copies: bool) {
        if let Some(call) = self.menu_invocations.get_mut(key) {
            call.refusals += 1;
            call.refused.get_or_insert_with(|| error.clone());
            if copies {
                call.clipboard_refusal.get_or_insert_with(|| (error.clone(), None)).1 = None;
            }
        }
    }

    pub fn register(&mut self, id: impl Into<String>, handler: impl Fn(&mut Workbench, Vec<Value>, &mut Window, &mut Context<Workbench>) -> Outcome + 'static) -> Registration {
        self.next_registration += 1;
        self.handlers.entry(id.into()).or_default().push((self.next_registration, Rc::new(handler)));
        self.next_registration
    }

    /// `registerCommand` with `metadata.args`: an argument its constraint rejects fails the command before the
    /// handler runs (types.ts `validateConstraints`, over the arguments given).
    pub fn register_with_constraints(
        &mut self,
        id: impl Into<String>,
        constraints: &'static [Constraint],
        handler: impl Fn(&mut Workbench, Vec<Value>, &mut Window, &mut Context<Workbench>) -> Outcome + 'static,
    ) -> Registration {
        self.register(id, move |workbench, args, window, cx| {
            if args.iter().zip(constraints).any(|(arg, constraint)| !constraint(arg)) {
                return Outcome::error("argument does not match one of these constraints: arg instanceof constraint, arg.constructor === constraint, nor constraint(arg) === true");
            }
            handler(workbench, args, window, cx)
        })
    }

    /// Disposes one registration of `id`; the newest of the others runs from then on.
    pub fn dispose(&mut self, id: &str, registration: Registration) {
        let Some(stack) = self.handlers.get_mut(id) else { return };
        stack.retain(|(other, _)| *other != registration);
        if stack.is_empty() {
            self.handlers.remove(id);
        }
    }

    /// Registers a table of upstream ids, such as the editor's command table, in one call.
    #[allow(dead_code, reason = "Milestone 8 registers editor/commands.rs through it")]
    pub fn register_all<F>(&mut self, table: impl IntoIterator<Item = (&'static str, F)>)
    where
        F: Fn(&mut Workbench, Vec<Value>, &mut Window, &mut Context<Workbench>) -> Outcome + 'static,
    {
        for (id, handler) in table {
            self.register(id, handler);
        }
    }

    /// Removes the newest registration of `id`.
    pub fn unregister(&mut self, id: &str) {
        let Some(stack) = self.handlers.get_mut(id) else { return };
        stack.pop();
        if stack.is_empty() {
            self.handlers.remove(id);
        }
    }

    pub fn get(&self, id: &str) -> Option<Handler> {
        self.handlers.get(id).and_then(|stack| stack.last()).map(|(_, handler)| handler.clone())
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.handlers.keys().map(String::as_str)
    }
}

/// `transformErrorForSerialization` of an `Error` thrown on the main thread.
pub fn error_value(message: &str) -> Value {
    json!({ "$isError": true, "name": "Error", "message": message, "stack": format!("Error: {message}") })
}

impl Workbench {
    /// `CommandService.executeCommand`: runs the command at once when `onCommand:<id>` is done or the host is not up yet,
    /// else waits for that activation first, registered or not, as an extension may override the command (issue #71471).
    pub fn execute_command(&mut self, id: &str, args: Vec<Value>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.execute_command_with_owner(id, args, None, window, cx)
    }

    pub(crate) fn write_command_clipboard(&mut self, item: gpui::ClipboardItem, cx: &gpui::App) {
        let key = self.commands.callback.clone();
        self.write_menu_clipboard(key.as_deref(), item, cx);
    }

    pub(crate) fn write_menu_clipboard(&mut self, key: Option<&str>, item: gpui::ClipboardItem, cx: &gpui::App) {
        let pending = key.and_then(|key| self.commands.menu_invocations.get_mut(key))
            .and_then(|call| call.clipboard_refusal.as_mut());
        let Some((_, written)) = pending else {
            cx.write_to_clipboard(item);
            return;
        };
        let text = item.text();
        // GPUI returns no status if OpenClipboard fails. Equal text alone is not proof
        // of a write. The deterministic test platform uses an in-memory clipboard.
        #[cfg(target_os = "windows")]
        let before = (!cx.is_test()).then(crate::webview::clipboard_sequence);
        cx.write_to_clipboard(item);
        #[cfg(target_os = "windows")]
        if before.is_some_and(|seq| !clipboard_write_completed(seq, crate::webview::clipboard_sequence())) {
            *written = None;
            return;
        }
        *written = text.as_deref().map(clipboard_output);
    }

    pub(crate) fn menu_callback_valid(&self, key: &str, window: &Window) -> bool {
        self.commands.menu_invocations.get(key).is_some_and(|call| {
            self.is_current_host(call.host) && call.window == window.window_handle().window_id()
        })
    }

    pub(crate) fn call_contributed_command(&mut self, id: &str, mut args: Vec<Value>, window: &Window, cx: &mut Context<Self>) -> Outcome {
        let in_batch = matches!(self.webview_panels.context_menu_panel, Some(WebviewCommandTarget::Batch(_)));
        let invocation = self.webview_panels.context_menu_panel.as_ref().and_then(|target| {
            target.menu_owner()?;
            let context = args.first_mut()?.as_object_mut()?;
            let view_type = context.get("webview")?.as_str()?.to_owned();
            if context.contains_key(MENU_INVOCATION) {
                return None;
            }
            let key = crate::debug::generate_uuid();
            context.insert(MENU_INVOCATION.into(), json!(key));
            self.commands.menu_invocations.insert(key.clone(), MenuInvocation {
                host: self.extension_host_starts, window: window.window_handle().window_id(), view_type, target: target.clone().deferred(), refused: None, refusals: 0, parent: None, clipboard_refusal: None,
            });
            Some(key)
        });
        let mut call_args = vec![json!(id)];
        call_args.extend(args);
        let reply = self.host.call("ExtHostCommands", "$executeContributedCommand", call_args);
        let Some(key) = invocation else { return Outcome::Pending(reply) };
        let (sender, receiver) = oneshot::channel();
        cx.spawn(async move |workbench, cx| {
            let result = reply.await;
            let (refused, unreplaced) = workbench.update(cx, |workbench, cx| {
                let call = workbench.commands.menu_invocations.remove(&key)?;
                // A write by another command cannot satisfy this refusal. Also check that
                // the callback's output has not been overwritten before the batch resumes.
                let unreplaced = if in_batch { call.unreplaced_output(cx) } else { None };
                Some((call.refused, unreplaced))
            }).ok().flatten().unwrap_or_default();
            if let Ok(result) = result {
                // A callback that rethrows a nested refusal must still stop enclosing batches.
                // The callback may also have failed for its own reason: keep its message.
                // One that caught a refused Cut or Copy and succeeded without writing the
                // clipboard itself leaves later batch steps the old contents: stop them too.
                let result = match (result, refused, unreplaced) {
                    (Err(error), Some(refusal), _) => Err(refusal_with_cause(refusal, &error)),
                    (Ok(_), _, Some(refusal)) => Err(refusal),
                    (result, _, _) => result,
                };
                let _ = sender.send(result);
            }
        }).detach();
        Outcome::Pending(receiver)
    }

    /// JSON can identify a webview command but cannot establish which live page sent it.
    /// Keep that distinction through nested batches without classifying native commands.
    pub(crate) fn execute_forwarded_command(&mut self, id: &str, args: Vec<Value>, target: Option<WebviewCommandTarget>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.execute_callback_command(id, args, target, None, window, cx)
    }

    pub(crate) fn execute_callback_command(&mut self, id: &str, mut args: Vec<Value>, target: Option<WebviewCommandTarget>, callback: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // Attribution is separate from target selection. An untagged Copy still follows focus.
        let callback = callback.filter(|key| self.menu_callback_valid(key, window));
        // Rebind only the context supplied by this batch's parent. An unrelated
        // extension argument must never acquire a menu target.
        if let Some(key) = &callback
            && let Some(context) = args.first_mut().and_then(Value::as_object_mut)
            && let Some(source) = context.get(MENU_INVOCATION).and_then(Value::as_str)
            && self.commands.inherits_menu_context(key, source)
        {
            context.insert(MENU_INVOCATION.into(), json!(key));
        }
        let mut invocation_key = None;
        let target = match target {
            None | Some(WebviewCommandTarget::ForwardedBatch) => {
                // An envelope's JSON tag cannot grant or deny access for its children.
                if id == "runCommands" {
                    Some(WebviewCommandTarget::ForwardedBatch)
                } else if clipboard_command(id).is_some() {
                    let context = args.first_mut().and_then(Value::as_object_mut);
                    context.and_then(|arg| {
                        let tag = arg.get("webview")?;
                        let key = arg.get(MENU_INVOCATION).and_then(Value::as_str).filter(|key| self.commands.menu_invocations.contains_key(*key));
                        invocation_key = key.map(str::to_owned);
                        let invocation = key.and_then(|key| self.commands.menu_invocations.get(key));
                        let target = match invocation {
                            Some(call) if self.is_current_host(call.host) && call.window == window.window_handle().window_id()
                                && tag.as_str() == Some(call.view_type.as_str()) => call.target.clone(),
                            _ => WebviewCommandTarget::Unavailable,
                        };
                        arg.remove(MENU_INVOCATION);
                        Some(target)
                    })
                } else {
                    args.first().and_then(|arg| arg.get("webview")).map(|_| WebviewCommandTarget::Unavailable)
                }
            }
            owner => owner,
        };
        // Only the built-in webview route needs a live owner. Activation may
        // supply an override that does not use the workbench selection at all.
        let copies = matches!(clipboard_command(id), Some("cut" | "copy"));
        let outcome = self.execute_scoped_command(id, args, (target, callback), window, cx);
        let Some(key) = invocation_key else { return outcome };
        match outcome {
            Outcome::Ready(Err(error)) if is_menu_refusal(&error) => {
                self.commands.record_menu_refusal(&key, &error, copies);
                Outcome::Ready(Err(error))
            }
            Outcome::Pending(reply) => {
                let (sender, receiver) = oneshot::channel();
                cx.spawn(async move |workbench, cx| {
                    let Ok(result) = reply.await else { return };
                    if let Err(error) = &result && is_menu_refusal(error) {
                        let _ = workbench.update(cx, |workbench, _| workbench.commands.record_menu_refusal(&key, error, copies));
                    }
                    let _ = sender.send(result);
                }).detach();
                Outcome::Pending(receiver)
            }
            outcome => outcome,
        }
    }

    pub(crate) fn execute_command_with_owner(&mut self, id: &str, args: Vec<Value>, owner: Option<WebviewMenuOwner>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.execute_command_for_target(id, args, owner.map(WebviewCommandTarget::Page), window, cx)
    }

    /// Keep the menu target on this invocation across onCommand activation.
    fn execute_command_for_target(&mut self, id: &str, args: Vec<Value>, owner: Option<WebviewCommandTarget>, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.execute_scoped_command(id, args, (owner, None), window, cx)
    }

    fn execute_scoped_command(&mut self, id: &str, args: Vec<Value>, (owner, callback): (Option<WebviewCommandTarget>, Option<String>), window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.welcome_command_executed(id);
        self.record_terminal_command(id);
        let side = self.leave_side_group_for(id);
        let event = format!("onCommand:{id}");
        let activation = self.host.activate_by_event(&event);
        // `activationEventIsDone` is also true for an event no running extension declares: waiting for the host
        // there would run a key's command after the keys typed behind it.
        let run_now = !self.host.activation_events.contains(&event) || activation.clone().now_or_never().is_some() || !self.host.installed_extensions_registered;
        if let Some(handler) = self.commands.get(id).filter(|_| run_now) {
            let outcome = self.run_handler(id, &handler, args, (owner, callback), window, cx);
            if let Some(side) = side {
                self.return_to_side_group(side);
            }
            return outcome;
        }
        let (sender, receiver) = oneshot::channel();
        let id = id.to_owned();
        let owner = owner.map(WebviewCommandTarget::deferred);
        let start = self.extension_host_starts;
        cx.spawn_in(window, async move |workbench, cx| {
            // A dropped reply must not send this invocation to a replacement host.
            if let Ok(Err(error)) = activation.await {
                let _ = sender.send(Err(error));
                return;
            }
            let outcome = workbench.update_in(cx, |workbench, window, cx| match workbench.commands.get(&id) {
                _ if !workbench.is_current_host(start) => Outcome::error("Canceled"),
                Some(handler) => workbench.run_handler(&id, &handler, args, (owner, callback), window, cx),
                None => Outcome::error(format!("command '{id}' not found")),
            });
            let result = match outcome {
                Ok(Outcome::Ready(result)) => result,
                Ok(Outcome::Pending(pending)) => pending.await.unwrap_or(Ok(Value::Null)),
                Err(_) => return,
            };
            let _ = sender.send(result);
        })
        .detach();
        Outcome::Pending(receiver)
    }

    /// Runs a command's handler; the multi-cursor commands then announce the cursors they added.
    fn run_handler(&mut self, id: &str, handler: &Handler, args: Vec<Value>, (owner, callback): (Option<WebviewCommandTarget>, Option<String>), window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let announced = crate::editor::ANNOUNCES_CURSOR_CHANGE.contains(&id);
        let before = self.editors.active().filter(|_| announced).map(|editor| editor.selections.clone());
        #[cfg(target_os = "windows")]
        let batch_focus = matches!(&owner, Some(WebviewCommandTarget::Batch(_))).then(|| window.focused(cx));
        let previous = std::mem::replace(&mut self.webview_panels.context_menu_panel, owner);
        let previous_callback = std::mem::replace(&mut self.commands.callback, callback);
        let outcome = handler(self, args, window, cx);
        self.commands.callback = previous_callback;
        self.webview_panels.context_menu_panel = previous;
        #[cfg(target_os = "windows")]
        if let Some(before) = batch_focus && needs_batch_handoff(id, before != window.focused(cx)) {
            self.handoff_batch_focus(window, window.focused(cx));
        }
        if let Some(before) = before
            && let Some(message) = self.editors.active().and_then(|editor| editor.cursor_change_announcement(&before))
        {
            self.aria_status(&message);
        }
        outcome
    }

    /// `runCommands` (commands.contribution.ts): runs `{ commands }` in order, each an id or `{ command, args }`
    /// whose array `args` spreads; the first failure stops the rest.
    pub(crate) fn register_run_commands(&mut self) {
        self.commands.register("runCommands", |workbench, args, window, cx| {
            let Some(commands) = runnable_commands(args.first()) else {
                workbench.notify_error(crate::nls::localize_key(Some("vs/workbench/contrib/commands/common/commands.contribution#runCommands.invalidArgs"), "'runCommands' has received an argument with incorrect type. Please, review the argument passed to the command.").into_owned());
                cx.notify();
                return Outcome::done();
            };
            if commands.is_empty() {
                workbench.notify_warning(crate::nls::localize_key(Some("vs/workbench/contrib/commands/common/commands.contribution#runCommands.noCommandsToRun"), "'runCommands' has not received commands to run. Did you forget to pass commands in the 'runCommands' argument?").into_owned());
                cx.notify();
                return Outcome::done();
            }
            let (sender, receiver) = oneshot::channel();
            let owner = workbench.webview_panels.context_menu_panel.clone().map(|target| match target {
                WebviewCommandTarget::Page(page) | WebviewCommandTarget::DeferredPage(page) => WebviewCommandTarget::Batch(page),
                other => other,
            });
            // Concurrent runCommands calls from the same extension callback must not
            // share refusal counters or credit each other with replacement writes.
            let callback = workbench.commands.callback.clone().and_then(|parent| {
                let call = workbench.commands.menu_invocations.get(&parent)?;
                let key = crate::debug::generate_uuid();
                // A batch started after a refusal can itself supply the fallback. Never
                // inherit another batch's write or credit a refusal that happened later.
                let inherited = call.clipboard_refusal.as_ref().map(|(error, _)| (error.clone(), None));
                let version = call.refusals;
                let child = MenuInvocation {
                    host: call.host, window: call.window, view_type: call.view_type.clone(), target: call.target.clone(),
                    refused: None, refusals: 0, parent: Some(parent), clipboard_refusal: inherited,
                };
                workbench.commands.menu_invocations.insert(key.clone(), child);
                Some((key, version))
            });
            let cleanup = callback.clone();
            let callback = callback.map(|(key, _)| key);
            cx.spawn_in(window, async move |workbench, cx| {
                for (id, args) in commands {
                    let Ok((outcome, checkpoint)) = workbench.update_in(cx, |workbench, window, cx| {
                        let checkpoint = callback.as_ref().and_then(|key| workbench.commands.menu_invocations.get(key)).map(|call| call.refusals);
                        let outcome = match &owner {
                            None => workbench.execute_command(&id, args, window, cx),
                            Some(_) => workbench.execute_callback_command(&id, args, owner.clone(), callback.clone(), window, cx),
                        };
                        (outcome, checkpoint)
                    }) else { return };
                    let result = match outcome {
                        Outcome::Ready(result) => result,
                        Outcome::Pending(pending) => pending.await.unwrap_or(Ok(Value::Null)),
                    };
                    // A contributed child can swallow a refusal or rethrow it without its code.
                    // Check before the next consumer, not just when the outer callback returns.
                    if let (Some(key), Some(before)) = (&callback, checkpoint) {
                        let failure = workbench.update(cx, |workbench, cx| {
                            let Some(call) = workbench.commands.menu_invocations.get(key) else { return Some(missing_webview_error(&id)) };
                            if call.refusals == before {
                                return None;
                            }
                            if let Err(error) = &result {
                                return call.refused.clone().map(|refusal| refusal_with_cause(refusal, error));
                            }
                            call.unreplaced_output(cx)
                        });
                        match failure {
                            Ok(Some(error)) => { let _ = sender.send(Err(error)); return; }
                            Err(_) => return,
                            Ok(None) => {}
                        }
                    }
                    if let Err(error) = result {
                        // A later step may consume the previous clipboard contents. Stop
                        // every enclosing batch and report the failure once at the caller,
                        // whichever child refused: a contributed command can rethrow it
                        // after a nested executeCommand, or after recovery expired.
                        if error["code"] == "NoWebviewMenuTarget" {
                            let _ = sender.send(Err(error));
                            return;
                        }
                        let _ = workbench.update(cx, |workbench, cx| {
                            workbench.notify_error(error["message"].as_str().unwrap_or_default());
                            cx.notify();
                        });
                        break;
                    }
                }
                let _ = sender.send(Ok(Value::Null));
            })
            .detach();
            let Some((key, version)) = cleanup else { return Outcome::Pending(receiver) };
            let (done, reply) = oneshot::channel();
            cx.spawn(async move |workbench, cx| {
                let result = receiver.await;
                let _ = workbench.update(cx, |workbench, _| {
                    let Some(call) = workbench.commands.menu_invocations.remove(&key) else { return };
                    let Some(parent) = call.parent else { return };
                    if let Ok(Err(error)) = &result && is_menu_refusal(error) {
                        workbench.commands.record_menu_refusal(&parent, error, call.clipboard_refusal.is_some());
                    } else if matches!(result, Ok(Ok(_)))
                        && let Some((_, Some(text))) = call.clipboard_refusal
                        && let Some(parent) = workbench.commands.menu_invocations.get_mut(&parent)
                        && parent.refusals == version
                        && let Some((_, written)) = &mut parent.clipboard_refusal
                    {
                        *written = Some(text);
                    }
                });
                if let Ok(result) = result {
                    let _ = done.send(result);
                }
            }).detach();
            Outcome::Pending(reply)
        });
    }
}

/// `_isCommandArgs` and `_runCommand`: each command's id and its arguments, or `None` for a malformed argument.
fn runnable_commands(args: Option<&Value>) -> Option<Vec<(String, Vec<Value>)>> {
    let mut commands = Vec::new();
    for command in args?.get("commands")?.as_array()? {
        let entry = match command {
            Value::String(id) => (id.clone(), Vec::new()),
            _ => {
                let id = command.get("command")?.as_str()?.to_string();
                match command.get("args") {
                    None => (id, Vec::new()),
                    Some(Value::Array(args)) => (id, args.clone()),
                    Some(args) => (id, vec![args.clone()]),
                }
            }
        };
        commands.push(entry);
    }
    Some(commands)
}

#[cfg(test)]
mod tests;
