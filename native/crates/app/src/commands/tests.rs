use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::{Commands, Handler, Outcome, error_value, runnable_commands};
use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

#[test]
fn malformed_arguments_are_rejected() {
    assert_eq!(runnable_commands(None), None);
    assert_eq!(runnable_commands(Some(&json!("a"))), None);
    assert_eq!(runnable_commands(Some(&json!({ "commands": "a" }))), None);
    assert_eq!(runnable_commands(Some(&json!({ "commands": ["a", 1] }))), None);
    assert_eq!(runnable_commands(Some(&json!({ "commands": [{ "args": [] }] }))), None);
    assert_eq!(runnable_commands(Some(&json!({ "commands": [] }))), Some(Vec::new()));
}

#[test]
fn array_args_spread_and_other_args_pass_as_one() {
    let commands = runnable_commands(Some(&json!({ "commands": ["a", { "command": "b", "args": [1, 2] }, { "command": "c", "args": { "x": 1 } }, { "command": "d", "args": null }] })));
    let expected = [("a", vec![]), ("b", vec![json!(1), json!(2)]), ("c", vec![json!({ "x": 1 })]), ("d", vec![Value::Null])];
    assert_eq!(commands, Some(expected.map(|(id, args)| (id.to_string(), args)).to_vec()));
}

#[gpui::test]
fn run_commands_runs_in_order_and_stops_at_a_failure(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx));
    let log = Rc::new(RefCell::new(Vec::new()));
    let run = |args: Value, cx: &mut VisualTestContext| {
        log.borrow_mut().clear();
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("runCommands", vec![args], window, cx)));
        cx.run_until_parked();
        Value::Array(log.borrow().clone())
    };
    let append_log = log.clone();
    workbench.update(cx, |workbench, _| {
        workbench.commands.register("test.append", move |_, args, _, _| {
            append_log.borrow_mut().push(Value::Array(args));
            Outcome::done()
        });
        workbench.commands.register("test.fail", |_, _, _, _| Outcome::error("failed"));
    });

    let calls = run(json!({ "commands": ["test.append", { "command": "test.append", "args": [1, 2] }, { "command": "test.append", "args": "x" }] }), cx);
    assert_eq!(calls, json!([[], [1, 2], ["x"]]));
    assert_eq!(run(json!({ "commands": ["test.append", "test.fail", "test.append"] }), cx), json!([[]]));
    assert_eq!(run(json!({ "commands": ["test.append", "test.missing", "test.append"] }), cx), json!([[]]));
    assert_eq!(run(json!({ "commands": ["test.append", 3] }), cx), json!([]));
}

fn workbench_with_host(cx: &mut TestAppContext) -> (gpui::Entity<Workbench>, &mut VisualTestContext, std::sync::mpsc::Receiver<HostMessage>) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let (sender, host) = std::sync::mpsc::channel();
    let mut host_sync = HostSync::new(sender);
    host_sync.installed_extensions_registered = true;
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), host_sync, cx));
    (workbench, cx, host)
}

/// The `$activateByEvent` requests the host received since the last call, with their reply channels.
fn activations(host: &std::sync::mpsc::Receiver<HostMessage>) -> Vec<(String, oneshot::Sender<Result<Value, Value>>)> {
    host.try_iter().filter(|message| message.method == "$activateByEvent").map(|message| (message.args[0].as_str().unwrap().to_owned(), message.reply.unwrap())).collect()
}

/// Runs `id` and fills the returned cell once its outcome is ready.
fn run(workbench: &gpui::Entity<Workbench>, id: &str, cx: &mut VisualTestContext) -> Rc<RefCell<Option<Result<Value, Value>>>> {
    let result = Rc::new(RefCell::new(None));
    let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.execute_command(id, Vec::new(), window, cx));
    match outcome {
        Outcome::Ready(ready) => *result.borrow_mut() = Some(ready),
        Outcome::Pending(pending) => {
            let result = result.clone();
            cx.spawn(async move |_| *result.borrow_mut() = Some(pending.await.unwrap_or(Ok(Value::Null)))).detach();
        }
    }
    result
}

// commands.test.ts 'register/dispose' and 'register/register/dispose'; 'register command - no handler' cannot be
// written in Rust, and no port command declares the argument constraints 'command with description' checks.
#[test]
fn a_disposed_registration_brings_back_the_one_under_it() {
    let mut commands = Commands::default();
    let same = |a: Option<Handler>, b: &Option<Handler>| match (a, b) {
        (Some(a), Some(b)) => Rc::ptr_eq(&a, b),
        (a, b) => a.is_none() && b.is_none(),
    };

    let reg = commands.register("foo", |_, _, _, _| Outcome::done());
    assert!(commands.get("foo").is_some());
    commands.dispose("foo", reg);
    assert!(commands.get("foo").is_none());

    let reg1 = commands.register("foo", |_, _, _, _| Outcome::done());
    let command1 = commands.get("foo");
    let reg2 = commands.register("foo", |_, _, _, _| Outcome::done());
    assert!(!same(commands.get("foo"), &command1));
    commands.dispose("foo", reg2);
    assert!(same(commands.get("foo"), &command1));
    commands.dispose("foo", reg1);
    assert!(commands.get("foo").is_none());

    // dispose override command first
    let reg1 = commands.register("foo", |_, _, _, _| Outcome::done());
    let reg2 = commands.register("foo", |_, _, _, _| Outcome::done());
    let command2 = commands.get("foo");
    commands.dispose("foo", reg1);
    assert!(same(commands.get("foo"), &command2));
    commands.dispose("foo", reg2);
    assert!(commands.get("foo").is_none());
    assert_eq!(commands.ids().count(), 0);
}

// commands.test.ts 'command with description': an argument its constraint rejects fails before the handler runs.
#[gpui::test]
fn an_argument_that_fails_its_constraint_fails_the_command(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx));
    let run = |id: &str, args: Vec<Value>, cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| match workbench.execute_command(id, args, window, cx) {
            Outcome::Ready(result) => result.map_err(|error| error["message"].clone()),
            Outcome::Pending(_) => panic!("{id} answers at once"),
        })
    };
    workbench.update(cx, |workbench, _| {
        workbench.commands.register_with_constraints("test3", &[Value::is_number], |_, _, _, _| Outcome::Ready(Ok(json!(true))));
    });
    let rejected = json!("argument does not match one of these constraints: arg instanceof constraint, arg.constructor === constraint, nor constraint(arg) === true");
    assert_eq!(run("test3", vec![json!("string")], cx), Err(rejected.clone()));
    assert_eq!(run("test3", vec![json!(1)], cx), Ok(json!(true)));
    assert_eq!(run("test3", vec![], cx), Ok(json!(true)), "only the arguments given are checked");

    let uri = json!({ "scheme": "file", "path": "/a.txt" });
    assert_eq!(run("editor.action.goToLocations", vec![uri.clone(), json!({ "lineNumber": 1 }), json!([])], cx), Err(rejected.clone()));
    assert_eq!(run("editor.action.peekLocations", vec![uri, json!({ "lineNumber": 1, "column": 1 }), json!({})], cx), Err(rejected.clone()));
    assert_eq!(run("editor.unfold", vec![json!({ "levels": "2" })], cx), Err(rejected.clone()));
    assert_eq!(run("editor.unfold", vec![json!({ "levels": 2, "direction": "up", "selectionLines": [0] })], cx), Ok(Value::Null));
    assert_eq!(run("workbench.action.editor.changeLanguageMode", vec![json!(1)], cx), Err(rejected.clone()));
    assert_eq!(run("workbench.extensions.installExtension", vec![json!(1)], cx), Err(rejected));
}

#[gpui::test]
fn refused_copy_stops_nested_and_outer_clipboard_consumers(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        let cut = "editor.action.clipboardCutAction";
        let copy = "editor.action.clipboardCopyAction";
        let paste = "editor.action.clipboardPasteAction";
        for id in ["first", "middle", "last", cut, paste] {
            let recorded = calls.clone();
            workbench.commands.register(id, move |_, _, _, _| {
                recorded.borrow_mut().push(id);
                Outcome::done()
            });
        }
        let tagged_copy = json!({ "command": copy, "args": { "webview": "preview" } });
        let nested = json!({ "command": "runCommands", "args": { "commands": [tagged_copy, "middle", paste] } });
        let batch = json!({ "webview": "preview", "commands": ["first", nested, "last"] });
        workbench.execute_forwarded_command("runCommands", vec![batch], None, window, cx)
    });
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Err(super::missing_webview_error("copy"))));
    assert_eq!(*calls.borrow(), ["first"]);
}

#[gpui::test]
fn a_contributed_command_refusing_its_clipboard_edit_stops_every_enclosing_batch(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        for id in ["first", "middle", "last"] {
            let recorded = calls.clone();
            workbench.commands.register(id, move |_, _, _, _| {
                recorded.borrow_mut().push(id);
                Outcome::done()
            });
        }
        // An extension command whose nested Copy expired during menu recovery rethrows the refusal.
        workbench.commands.register("ext.copyFromMenu", |_, _, _, _| Outcome::Ready(Err(super::missing_webview_error("copy"))));
        let nested = json!({ "command": "runCommands", "args": { "commands": ["ext.copyFromMenu", "middle"] } });
        let batch = json!({ "commands": ["first", nested, "last"] });
        workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
    });
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Err(super::missing_webview_error("copy"))));
    assert_eq!(*calls.borrow(), ["first"]);
}

#[gpui::test]
fn forwarded_envelope_tags_leave_untagged_clipboard_children_on_the_focused_target(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        let copy = "editor.action.clipboardCopyAction";
        for id in [copy, "after"] {
            let recorded = calls.clone();
            workbench.commands.register(id, move |workbench, _, _, _| {
                assert!(workbench.webview_panels.context_menu_panel.is_none());
                recorded.borrow_mut().push(id);
                Outcome::done()
            });
        }
        let nested = json!({ "command": "runCommands", "args": { "webview": "inner", "commands": [copy] } });
        let batch = json!({ "webview": "outer", "commands": [copy, nested, "after"] });
        workbench.execute_forwarded_command("runCommands", vec![batch], None, window, cx)
    });
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(*calls.borrow(), ["editor.action.clipboardCopyAction", "editor.action.clipboardCopyAction", "after"]);
}

#[gpui::test]
fn nested_forwarded_clipboard_commands_reach_registered_overrides(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let recorded = calls.clone();
    let forwarded = workbench.update_in(cx, |workbench, window, cx| {
        let copy = "editor.action.clipboardCopyAction";
        workbench.commands.register(copy, move |_, args, _, _| {
            recorded.borrow_mut().push(args[0]["webview"].clone());
            Outcome::done()
        });
        let batch = |tag: &str| vec![json!({ "commands": [{ "command": "runCommands", "args": {
            "commands": [{ "command": copy, "args": { "webview": tag } }]
        }}] })];
        drop(workbench.execute_command("runCommands", batch("native"), window, cx));
        workbench.execute_forwarded_command("runCommands", batch("forwarded"), None, window, cx)
    });
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = forwarded else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
    let calls = calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls.contains(&json!("native")) && calls.contains(&json!("forwarded")));
}

#[gpui::test]
fn delegated_clipboard_actions_never_substitute_the_current_selection(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let id = "editor.action.clipboardCutAction";
    let calls = Rc::new(RefCell::new(Vec::new()));
    let recorded = calls.clone();
    workbench.update_in(cx, |workbench, window, cx| {
        let args = vec![json!({ "webview": "preview" })];
        assert!(matches!(workbench.execute_forwarded_command(id, args.clone(), None, window, cx), Outcome::Ready(Err(error)) if error["code"] == "NoWebviewMenuTarget"));
        workbench.commands.register(id, move |workbench, _, _, _| {
            recorded.borrow_mut().push(workbench.webview_panels.context_menu_panel.is_some());
            Outcome::done()
        });
        assert!(matches!(workbench.execute_forwarded_command(id, args.clone(), None, window, cx), Outcome::Ready(Ok(_))));
        let forwarded = vec![json!({ "webview": "preview", "commands": [id] })];
        drop(workbench.execute_forwarded_command("runCommands", forwarded, None, window, cx));
        assert_eq!(*calls.borrow(), [true]);
        drop(workbench.execute_command(id, args, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(*calls.borrow(), [true, false, false]);
    workbench.update_in(cx, |workbench, window, cx| {
        let children = vec![json!({ "commands": [id, { "command": id, "args": { "webview": "preview" } }] })];
        drop(workbench.execute_command_with_owner("runCommands", children, Some(Default::default()), window, cx));
    });
    cx.run_until_parked();
    assert_eq!(*calls.borrow(), [true, false, false, true, true]);
}

#[test]
fn missing_webview_warning_uses_the_language_pack_and_keeps_its_code() {
    let _pack = crate::nls::test_pack::set(json!({
        "vs/workbench/contrib/webview/browser/webview.contribution": { "copy": "Copier" },
        "vs/platform/quickinput/browser/commandsQuickAccess": { "canNotRun": "Échec de {0}" }
    }));
    let error = super::missing_webview_error("copy");
    assert_eq!(error["message"], "Échec de Copier");
    assert_eq!(error["code"], "NoWebviewMenuTarget");
}

#[test]
fn clipboard_targets_respect_focus_after_dismissal() {
    use super::WebviewCommandTarget::{Batch, DeferredPage, Page, Unavailable};
    // Every live menu route must participate in Windows clip recovery.
    assert!(Page(Default::default()).menu_owner().is_some());
    assert!(Batch(Default::default()).menu_owner().is_some());
    assert!(Unavailable.menu_owner().is_none());
    let deferred = DeferredPage(Default::default());
    assert!(deferred.menu_owner().is_some());
    assert!(deferred.permits_clipboard(false, true, false));
    assert!(!deferred.permits_clipboard(false, true, true));
    assert!(!deferred.permits_clipboard(true, true, true));
    assert!(!deferred.permits_clipboard(true, false, false));
    let batch = Batch(Default::default()).deferred();
    assert!(matches!(batch, Batch(_)), "a contributed callback must retain the batch focus policy");
    assert!(batch.permits_clipboard(true, true, false));
    assert_eq!(batch.permits_clipboard(false, true, false), cfg!(target_os = "linux"));
    assert!(!batch.permits_clipboard(false, true, true));
    assert!(!batch.permits_clipboard(true, false, false));
    assert!(!batch.permits_clipboard(true, true, true));
    assert!(Page(Default::default()).permits_clipboard(false, true, false));
    assert!(!Unavailable.permits_clipboard(true, true, false));
}

#[cfg(target_os = "windows")]
#[test]
fn sidebar_handoff_precedes_a_later_native_click() {
    let batch = super::WebviewCommandTarget::Batch(Default::default());
    assert!(super::needs_batch_handoff("workbench.action.focusSideBar", true));
    assert!(super::needs_batch_handoff("workbench.action.focusSideBar", false), "repeat after a native click");
    assert!(!super::needs_batch_handoff("editor.action.clipboardCopyAction", false));
    // WebView2 still reports keyboard ownership in both cases.
    assert!(!batch.permits_keyboard_clipboard(true, true, true, false), "new sidebar focus must block Cut");
    assert!(batch.permits_keyboard_clipboard(true, true, true, true), "a later native click must allow Copy");
    assert!(!batch.permits_keyboard_clipboard(false, true, true, true));
    assert!(!batch.permits_keyboard_clipboard(true, false, true, true));
}

#[cfg(target_os = "windows")]
#[gpui::test]
fn sidebar_focus_without_a_page_leaves_untagged_menu_clipboard_children_to_the_workbench(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // Without a folder the Explorer's focus target is not its tree: learn it first.
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.view.explorer", vec![], window, cx)));
    cx.run_until_parked();
    let side_bar = cx.update(|window, cx| window.focused(cx)).expect("the Explorer takes the focus");
    // No WebView has the keyboard and the menu's page is gone: untagged children route by focus,
    // so the Workbench serves them (its Copy takes the selected GPUI text) and the batch goes on.
    for command in ["editor.action.clipboardCopyAction", "editor.action.clipboardCutAction"] {
        let outcome = workbench.update_in(cx, |workbench, window, cx| {
            window.blur(cx);
            // The side bar takes the focus inside the batch, so the GPUI handoff runs before the edit.
            let batch = json!({ "commands": ["workbench.view.explorer", command] });
            workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
        });
        cx.run_until_parked();
        let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
        assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)), "{command}");
        cx.update(|window, _| assert!(side_bar.is_focused(window), "{command} must leave the side bar focused"));
    }
}

#[gpui::test]
fn forwarded_batches_stop_before_consuming_a_swallowed_refusal(cx: &mut TestAppContext) {
    check_forwarded_refusal(cx, Ok(Value::Null));
}

#[gpui::test]
fn forwarded_batches_propagate_a_rethrown_refusal(cx: &mut TestAppContext) {
    check_forwarded_refusal(cx, Err(super::error_value("Command 'Copy' resulted in an error")));
}

#[test]
fn same_text_fallback_requires_a_completed_windows_write() {
    assert!(!super::clipboard_write_completed(18, 18));
    assert!(!super::clipboard_write_completed(0, 19));
    assert!(!super::clipboard_write_completed(18, 0));
    assert!(super::clipboard_write_completed(18, 19));
}

#[gpui::test]
fn forwarded_refusal_preserves_the_child_failure(cx: &mut TestAppContext) {
    check_forwarded_refusal(cx, Err(json!({"message": "Failed to save 'notes.txt'", "stack": "save at notes:42"})));
}

fn check_forwarded_refusal(cx: &mut TestAppContext, response: Result<Value, Value>) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let outer = workbench.update_in(cx, |workbench, window, cx| {
        for id in ["test.outer", "test.inner"] {
            workbench.answer_host_request("MainThreadCommands", "$registerCommand", &[json!(id)], window, cx).unwrap();
        }
        workbench.commands.register("after", |_, _, _, _| panic!("stale clipboard consumed"));
        workbench.execute_command_with_owner("test.outer", vec![json!({"webview": "preview"})], Some(Default::default()), window, cx)
    });
    cx.run_until_parked();
    let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").unwrap();
    let context = message.args[1].clone();
    let key = context[super::MENU_INVOCATION].as_str().unwrap().to_owned();
    let sibling = workbench.update_in(cx, |workbench, window, cx| {
        let batch = json!({"commands": [{"command": "test.inner", "args": context}]});
        workbench.execute_callback_command("runCommands", vec![batch], None, Some(key.clone()), window, cx)
    });
    cx.run_until_parked();
    let other = host.try_iter().find(|call| call.method == "$executeContributedCommand").unwrap();
    let forwarded = workbench.update_in(cx, |workbench, window, cx| {
        let child = json!({"command": "test.inner", "args": context});
        let nested = json!({"command": "runCommands", "args": {"commands": [child, "after"]}});
        let batch = json!({"commands": [nested, "after"]});
        workbench.execute_callback_command("runCommands", vec![batch], None, Some(key), window, cx)
    });
    cx.run_until_parked();
    let child = host.try_iter().find(|call| call.method == "$executeContributedCommand").unwrap();
    let copy = workbench.update_in(cx, |workbench, window, cx| {
        workbench.execute_forwarded_command("editor.action.clipboardCopyAction", vec![child.args[1].clone()], None, window, cx)
    });
    cx.run_until_parked();
    let result = match copy {
        Outcome::Ready(result) => result,
        Outcome::Pending(mut reply) => reply.try_recv().unwrap().unwrap(),
    };
    assert_eq!(result, Err(super::missing_webview_error("copy")));
    assert_ne!(other.args[1][super::MENU_INVOCATION], child.args[1][super::MENU_INVOCATION]);
    other.reply.unwrap().send(Ok(Value::Null)).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut sibling) = sibling else { panic!("expected sibling batch") };
    assert_eq!(sibling.try_recv().unwrap(), Some(Ok(Value::Null)));
    let mut expected = super::missing_webview_error("copy");
    if let Err(error) = &response {
        expected["message"] = error["message"].clone();
        expected["stack"] = error["stack"].clone();
    }
    child.reply.unwrap().send(response).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = forwarded else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Err(expected)));
    message.reply.unwrap().send(Ok(Value::Null)).unwrap();
    cx.run_until_parked();
    drop(outer);
}

#[gpui::test]
fn a_rethrown_nested_refusal_stops_enclosing_batches_through_the_host(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "test.copyFromMenu";
    let copy = "editor.action.clipboardCopyAction";
    let calls = Rc::new(RefCell::new(Vec::new()));
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.answer_host_request("MainThreadCommands", "$registerCommand", &[json!(id)], window, cx).unwrap();
        let recorded = calls.clone();
        workbench.commands.register("after", move |_, _, _, _| {
            recorded.borrow_mut().push("after");
            Outcome::done()
        });
        let nested = json!({ "command": "runCommands", "args": { "commands": [{ "command": id, "args": { "webview": "preview" } }] } });
        let batch = json!({ "commands": [nested, "after"] });
        workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
    });
    cx.run_until_parked();
    let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").expect("the contributed callback runs");
    // The callback awaits executeCommand(copy, context). No live page owns the menu, so Copy is refused.
    let nested = workbench.update_in(cx, |workbench, window, cx| workbench.execute_forwarded_command(copy, vec![message.args[1].clone()], None, window, cx));
    cx.run_until_parked();
    let refusal = match nested {
        Outcome::Ready(result) => result,
        Outcome::Pending(mut pending) => pending.try_recv().unwrap().expect("Copy settles"),
    };
    assert_eq!(refusal, Err(super::missing_webview_error("copy")));
    // It rethrows: extHostCommands.ts wraps that in a CommandError with only a message.
    message.reply.unwrap().send(Err(super::error_value("Command 'Copy' resulted in an error"))).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Err(super::missing_webview_error("copy"))));
    assert!(calls.borrow().is_empty(), "a later step must not consume the old clipboard");
}

#[gpui::test]
fn a_callback_failing_after_a_caught_refusal_keeps_its_message_and_stops_the_batch(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "test.copyThenSave";
    let copy = "editor.action.clipboardCopyAction";
    let calls = Rc::new(RefCell::new(Vec::new()));
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.answer_host_request("MainThreadCommands", "$registerCommand", &[json!(id)], window, cx).unwrap();
        let recorded = calls.clone();
        workbench.commands.register("after", move |_, _, _, _| {
            recorded.borrow_mut().push("after");
            Outcome::done()
        });
        let batch = json!({ "commands": [{ "command": id, "args": { "webview": "preview" } }, "after"] });
        workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
    });
    cx.run_until_parked();
    let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").expect("the contributed callback runs");
    let nested = workbench.update_in(cx, |workbench, window, cx| workbench.execute_forwarded_command(copy, vec![message.args[1].clone()], None, window, cx));
    cx.run_until_parked();
    let refusal = match nested {
        Outcome::Ready(result) => result,
        Outcome::Pending(mut pending) => pending.try_recv().unwrap().expect("Copy settles"),
    };
    assert_eq!(refusal, Err(super::missing_webview_error("copy")));
    // The callback catches the refusal, then fails to save for its own reason.
    message.reply.unwrap().send(Err(super::error_value("Failed to save 'notes.txt'"))).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    let error = reply.try_recv().unwrap().expect("the batch settles").expect_err("the batch fails");
    assert_eq!(error["code"], "NoWebviewMenuTarget");
    assert_eq!(error["message"], "Failed to save 'notes.txt'");
    assert!(calls.borrow().is_empty(), "a later step must not consume the old clipboard");
}

#[gpui::test]
fn a_callback_succeeding_after_a_caught_copy_refusal_stops_the_batch_unless_it_wrote_the_clipboard(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "test.copyOrFallBack";
    let copy = "editor.action.clipboardCopyAction";
    let calls = Rc::new(RefCell::new(Vec::new()));
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.answer_host_request("MainThreadCommands", "$registerCommand", &[json!(id)], window, cx).unwrap();
        let recorded = calls.clone();
        workbench.commands.register("after", move |_, _, _, _| {
            recorded.borrow_mut().push("after");
            Outcome::done()
        });
    });
    for (fallback, external, resume) in [
        (None, false, false), (Some("before"), false, true), (Some("fallback"), false, true),
        (None, true, false), (Some("fallback"), true, false),
        (Some("editor"), false, true), (Some("editor batch"), false, true),
        #[cfg(target_os = "windows")]
        (Some("a\r\nb\0c"), false, true),
    ] {
        calls.borrow_mut().clear();
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into())));
        let outcome = workbench.update_in(cx, |workbench, window, cx| {
            let batch = json!({ "commands": [{ "command": id, "args": { "webview": "preview" } }, "after"] });
            workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
        });
        cx.run_until_parked();
        let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").expect("the contributed callback runs");
        let nested = workbench.update_in(cx, |workbench, window, cx| workbench.execute_forwarded_command(copy, vec![message.args[1].clone()], None, window, cx));
        cx.run_until_parked();
        let refusal = match nested {
            Outcome::Ready(result) => result,
            Outcome::Pending(mut pending) => pending.try_recv().unwrap().expect("Copy settles"),
        };
        assert_eq!(refusal, Err(super::missing_webview_error("copy")));
        // The callback catches the refusal; it may write the clipboard itself (env.clipboard.writeText).
        if let Some(text) = fallback {
            let key = message.args[1][super::MENU_INVOCATION].clone();
            let nested = workbench.update_in(cx, |workbench, window, cx| {
                if matches!(text, "editor" | "editor batch") {
                    let doc = crate::editor::TextDocument::untitled(Path::new("Untitled-1"), "before", None, &workbench.languages, &workbench.settings.lock().unwrap());
                    workbench.editors.open(doc, false);
                    window.focus(&workbench.editor_focus, cx);
                    workbench.editors.active_mut().unwrap().select_all();
                    if text == "editor batch" {
                        let batch = json!({"commands": [copy]});
                        return Some(workbench.execute_callback_command("runCommands", vec![batch], None, key.as_str().map(str::to_owned), window, cx));
                    }
                    workbench.answer_host_request("MainThreadCommands", "$executeCommand", &[json!(copy), json!([]), json!(false), key], window, cx).unwrap();
                } else {
                    workbench.answer_host_request("MainThreadClipboard", "$writeText", &[json!(text), key], window, cx).unwrap();
                    // GPUI's test platform does not perform the Windows clipboard conversion.
                    #[cfg(target_os = "windows")]
                    if text == "a\r\nb\0c" {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\nb c".into()));
                    }
                }
                None
            });
            if let Some(outcome) = nested {
                cx.run_until_parked();
                let Outcome::Pending(mut reply) = outcome else { panic!("expected editor batch") };
                assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
            }
        }
        if external {
            cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("unrelated".into())));
        }
        message.reply.unwrap().send(Ok(Value::Null)).unwrap();
        cx.run_until_parked();
        let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
        let result = reply.try_recv().unwrap().expect("the batch settles");
        if resume {
            assert_eq!(result, Ok(Value::Null));
            assert_eq!(*calls.borrow(), ["after"], "the callback replaced the clipboard output");
        } else {
            assert_eq!(result.expect_err("the batch fails")["code"], "NoWebviewMenuTarget");
            assert!(calls.borrow().is_empty(), "a later step must not consume the old clipboard");
        }
    }
}

#[gpui::test]
fn contributed_menu_context_is_valid_only_during_its_host_call(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "test.forwardMenu";
    let copy = "editor.action.clipboardCopyAction";
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.answer_host_request("MainThreadCommands", "$registerCommand", &[json!(id)], window, cx).unwrap();
        workbench.commands.register(copy, |workbench, args, _, _| {
            assert!(args[0].get(super::MENU_INVOCATION).is_none());
            Outcome::Ready(Ok(json!(matches!(workbench.webview_panels.context_menu_panel, Some(super::WebviewCommandTarget::DeferredPage(_))))))
        });
        let context = json!({ "webview": "preview", "section": "body" });
        workbench.execute_command_with_owner(id, vec![context], Some(Default::default()), window, cx)
    });
    let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").unwrap();
    let context = message.args[1].clone();
    assert_eq!(context["section"], "body");
    let callback = |arg: Value, cx: &mut VisualTestContext| workbench.update_in(cx, |workbench, window, cx| {
        workbench.answer_host_request("MainThreadCommands", "$executeCommand", &[json!(copy), json!([arg]), json!(false)], window, cx).unwrap()
    });
    assert_eq!(callback(context.clone(), cx), true);
    let mut altered = context.clone();
    altered["webview"] = json!("other");
    assert_eq!(callback(altered, cx), false);
    assert_eq!(callback(json!({ "webview": "preview" }), cx), false);
    message.reply.unwrap().send(Ok(Value::Null)).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected contributed command") };
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(callback(context, cx), false);

    // The same contributed command inside a batch must retain the stricter keyboard rule.
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.commands.register(copy, |workbench, _, _, _| {
            Outcome::Ready(Ok(json!(matches!(workbench.webview_panels.context_menu_panel, Some(super::WebviewCommandTarget::Batch(_))))))
        });
        let batch = super::WebviewCommandTarget::Batch(Default::default());
        workbench.execute_forwarded_command(id, vec![json!({ "webview": "preview" })], Some(batch), window, cx)
    });
    let message = host.try_iter().find(|call| call.method == "$executeContributedCommand").unwrap();
    assert_eq!(callback(message.args[1].clone(), cx), true);
    message.reply.unwrap().send(Ok(Value::Null)).unwrap();
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected contributed command") };
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
}

#[gpui::test]
fn native_menu_batch_can_focus_an_editor_and_copy_its_selection(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        let doc = crate::editor::TextDocument::untitled(Path::new("Untitled-1"), "editor text", None, &workbench.languages, &workbench.settings.lock().unwrap());
        workbench.editors.open(doc, false);
        workbench.commands.register("test.focusEditor", |workbench, _, window, cx| {
            window.focus(&workbench.editor_focus, cx);
            workbench.editors.active_mut().unwrap().select_all();
            Outcome::done()
        });
        window.blur(cx);
        let nested = json!({ "command": "runCommands", "args": { "commands": ["editor.action.clipboardCopyAction"] } });
        let batch = json!({ "webview": "preview", "commands": ["test.focusEditor", nested] });
        workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx)
    });
    cx.run_until_parked();
    let Outcome::Pending(mut reply) = outcome else { panic!("expected batch") };
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("editor text"));
    workbench.update_in(cx, |workbench, window, cx| {
        let target = super::WebviewCommandTarget::Batch(Default::default());
        let args = vec![json!({ "webview": "preview" })];
        let tagged = workbench.execute_command_for_target("editor.action.clipboardCutAction", args, Some(target), window, cx);
        assert!(matches!(tagged, Outcome::Ready(Err(error)) if error["code"] == "NoWebviewMenuTarget"));
    });
}

#[gpui::test]
fn nested_clipboard_children_require_focus_after_an_earlier_command_waits(cx: &mut TestAppContext) {
    let (workbench, cx, _host) = workbench_with_host(cx);
    let (resume, wait) = oneshot::channel();
    let wait = RefCell::new(Some(wait));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let recorded = calls.clone();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.commands.register("test.wait", move |_, _, _, _| Outcome::Pending(wait.borrow_mut().take().unwrap()));
        let cut = "editor.action.clipboardCutAction";
        workbench.commands.register(cut, move |workbench, args, window, _| {
            assert!(args.is_empty());
            assert!(matches!(workbench.webview_panels.context_menu_panel, Some(super::WebviewCommandTarget::Batch(_))));
            recorded.borrow_mut().push(workbench.editor_focus.is_focused(window));
            Outcome::done()
        });
        let nested = json!({ "command": "runCommands", "args": { "commands": [cut] } });
        let batch = json!({ "commands": ["test.wait", cut, nested] });
        window.blur(cx);
        drop(workbench.execute_command_with_owner("runCommands", vec![batch], Some(Default::default()), window, cx));
    });
    cx.run_until_parked();
    assert!(calls.borrow().is_empty());
    workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.editor_focus, cx));
    resume.send(Ok(Value::Null)).unwrap();
    cx.run_until_parked();
    assert_eq!(*calls.borrow(), [true, true]);
}

#[cfg(target_os = "windows")]
#[gpui::test]
fn native_right_click_before_focus_poll_allows_delayed_copy(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "editor.action.clipboardCopyAction";
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.host.activation_events.insert(format!("onCommand:{id}"));
        workbench.commands.register(id, |workbench, _, window, cx| {
            let target = workbench.webview_panels.context_menu_panel.as_ref().unwrap();
            assert!(matches!(target, super::WebviewCommandTarget::DeferredPage(_)));
            assert!(target.permits_clipboard(true, true, window.focused(cx).is_some()));
            assert!(!workbench.editor_focus.is_focused(window));
            Outcome::done()
        });
        window.focus(&workbench.editor_focus, cx);
        crate::workbench::webview_panels::normalize_webview_menu_focus(true, window, cx);
        workbench.execute_command_with_owner(id, vec![], Some(Default::default()), window, cx)
    });
    let Outcome::Pending(mut reply) = outcome else { panic!("expected activation") };
    for (_, activation) in activations(&host) {
        activation.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(reply.try_recv().unwrap(), Some(Ok(Value::Null)));
}

#[gpui::test]
fn deferred_cut_refuses_a_lost_page_without_falling_back_to_the_editor(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "editor.action.clipboardCutAction";
    let outcome = workbench.update_in(cx, |workbench, window, cx| {
        workbench.host.activation_events.insert(format!("onCommand:{id}"));
        window.blur(cx);
        let outcome = workbench.execute_command_with_owner(id, vec![], Some(Default::default()), window, cx);
        window.focus(&workbench.editor_focus, cx);
        outcome
    });
    let Outcome::Pending(mut reply) = outcome else { panic!("expected activation") };
    for (_, activation) in activations(&host) {
        activation.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(reply.try_recv().unwrap(), Some(Err(super::missing_webview_error("cut"))));
    workbench.update_in(cx, |workbench, window, _| assert!(workbench.editor_focus.is_focused(window)));
}

#[gpui::test]
fn deferred_clipboard_command_keeps_its_menu_owner_after_focus_changes(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let id = "editor.action.clipboardCutAction";
    let args = vec![json!({ "webview": "preview" })];
    let calls = Rc::new(RefCell::new(Vec::new()));
    let recorded = calls.clone();
    let pending = workbench.update_in(cx, |workbench, window, cx| {
        workbench.host.activation_events.insert(format!("onCommand:{id}"));
        workbench.commands.register(id, move |workbench, _, window, _| {
            recorded.borrow_mut().push((workbench.editor_focus.is_focused(window), matches!(workbench.webview_panels.context_menu_panel, Some(super::WebviewCommandTarget::DeferredPage(_)))));
            Outcome::done()
        });
        window.blur(cx);
        let outcome = workbench.execute_command_with_owner(id, args.clone(), Some(Default::default()), window, cx);
        assert!(workbench.webview_panels.context_menu_panel.is_none());
        window.focus(&workbench.editor_focus, cx);
        outcome
    });
    assert!(matches!(pending, Outcome::Pending(_)));
    assert!(calls.borrow().is_empty());
    for (_, reply) in activations(&host) {
        reply.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| {
        assert!(workbench.webview_panels.context_menu_panel.is_none());
        drop(workbench.execute_command(id, args, window, cx));
    });
    assert_eq!(*calls.borrow(), [(true, true), (true, false)]);
}

// commandService.test.ts 'activateOnCommand' and 'fwd activation error'.
#[gpui::test]
fn execute_command_activates_on_command_and_forwards_its_error(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let result = run(&workbench, "foo", cx);
    let sent = activations(&host);
    assert_eq!(sent.iter().map(|(event, _)| event.as_str()).collect::<Vec<_>>(), ["onCommand:foo"]);
    for (_, reply) in sent {
        reply.send(Err(error_value("bad_activate"))).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(result.borrow().as_ref().unwrap().as_ref().unwrap_err()["message"], "bad_activate");

    let result = run(&workbench, "unknownCommandId", cx);
    for (_, reply) in activations(&host) {
        reply.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(result.borrow().as_ref().unwrap().as_ref().unwrap_err()["message"], "command 'unknownCommandId' not found");
}

// commandService.test.ts 'issue #71471: wait for onCommand activation even if a command is registered' and
// 'issue #142155: execute commands synchronously if possible'. The port activates '*' before it serves any request,
// so the race against '*' activation of '#62457' does not apply.
#[gpui::test]
fn a_registered_command_waits_for_its_activation_once_then_runs_synchronously(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let order = Rc::new(RefCell::new(Vec::new()));
    let executed = order.clone();
    workbench.update(cx, |workbench, _| {
        workbench.host.activation_events.insert("onCommand:bizBaz".into());
        workbench.commands.register("bizBaz", move |_, _, _, _| {
            executed.borrow_mut().push("executing command");
            Outcome::done()
        });
    });

    let first = run(&workbench, "bizBaz", cx);
    let second = run(&workbench, "bizBaz", cx);
    cx.run_until_parked();
    assert!(order.borrow().is_empty(), "waits for onCommand:bizBaz");
    let sent = activations(&host);
    assert_eq!(sent.len(), 1, "the second call shares the first activation");
    order.borrow_mut().push("resolving activation event");
    for (_, reply) in sent {
        reply.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(*order.borrow(), ["resolving activation event", "executing command", "executing command"]);
    assert!(first.borrow().is_some() && second.borrow().is_some());

    order.borrow_mut().clear();
    order.borrow_mut().push("before call");
    let third = run(&workbench, "bizBaz", cx);
    order.borrow_mut().push("after call");
    assert_eq!(*order.borrow(), ["before call", "executing command", "after call"]);
    assert!(third.borrow().is_some(), "resolved without a tick");
}

// commandService.test.ts '!onReady, but executeCommand' and 'issue #34913: !onReady, unknown command'.
#[gpui::test]
fn before_the_host_is_up_a_registered_command_runs_without_waiting(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    workbench.update(cx, |workbench, _| {
        workbench.host.installed_extensions_registered = false;
        workbench.commands.register("bar", |_, _, _, _| Outcome::Ready(Ok(json!(true))));
    });
    assert_eq!(*run(&workbench, "bar", cx).borrow(), Some(Ok(json!(true))));
    assert_eq!(activations(&host).len(), 1, "the activation is still sent");

    let unknown = run(&workbench, "unknownCommandId", cx);
    cx.run_until_parked();
    assert!(unknown.borrow().is_none(), "an unknown command waits for its activation");
    for (_, reply) in activations(&host) {
        reply.send(Ok(Value::Null)).unwrap();
    }
    cx.run_until_parked();
    assert_eq!(unknown.borrow().as_ref().unwrap().as_ref().unwrap_err()["message"], "command 'unknownCommandId' not found");
}

/// commands.contribution.ts `runCommands.invalidArgs`/`runCommands.noCommandsToRun`.
#[gpui::test]
fn run_commands_argument_errors_follow_the_display_language_pack(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx));
    let _pack = crate::nls::test_pack::set(json!({
        "vs/workbench/contrib/commands/common/commands.contribution": {
            "runCommands.invalidArgs": "'runCommands' hat ein Argument mit falschem Typ erhalten. Bitte überprüfen Sie das übergebene Argument.",
            "runCommands.noCommandsToRun": "'runCommands' hat keine auszuführenden Befehle erhalten. Haben Sie Befehle im Argument 'runCommands' übergeben?",
        },
    }));
    let messages = |args: Value, cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("runCommands", vec![args], window, cx)));
        cx.run_until_parked();
        workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().map(|item| item.message.raw.clone()).collect::<Vec<_>>())
    };
    assert_eq!(messages(json!("x"), cx), ["'runCommands' hat ein Argument mit falschem Typ erhalten. Bitte überprüfen Sie das übergebene Argument."]);
    let messages = messages(json!({ "commands": [] }), cx);
    assert!(messages.contains(&"'runCommands' hat keine auszuführenden Befehle erhalten. Haben Sie Befehle im Argument 'runCommands' übergeben?".to_owned()), "{messages:?}");
}

#[gpui::test]
fn a_pending_command_cannot_run_on_a_replacement_host(cx: &mut TestAppContext) {
    let (workbench, cx, host) = workbench_with_host(cx);
    let result = run(&workbench, "replacement.command", cx);
    let pending = activations(&host);
    assert_eq!(pending.len(), 1);
    workbench.update(cx, |workbench, _| {
        workbench.extension_host_starts += 1;
        workbench.commands.register("replacement.command", |_, _, _, _| panic!("invoked the replacement host"));
    });
    drop(pending);
    cx.run_until_parked();
    assert_eq!(result.borrow().as_ref().unwrap().as_ref().unwrap_err()["message"], "Canceled");
}
