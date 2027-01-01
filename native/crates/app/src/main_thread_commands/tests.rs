use std::path::Path;

use exthost::scan::scan_extension;
use exthost::session::ForwardedRequest;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::editor::{Position, Selection};
use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

fn request(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, method: &str, args: Value) {
    let request = ForwardedRequest { req: 1, proxy: "MainThreadLanguageFeatures", method: method.into(), args: args.as_array().unwrap().clone() };
    drop(workbench.update_in(cx, |workbench, window, cx| workbench.handle_host_request(request, window, cx)));
}

/// typescript-language-features' JSDoc continuation as `languages.setLanguageConfiguration` sends it: an
/// `IOnEnterRuleDto` with `indentAction` `IndentAction.None` and the regexes as `{ pattern, flags }`.
fn jsdoc_configuration() -> Value {
    json!({
        "comments": { "lineComment": "//", "blockComment": ["/*", "*/"] },
        "wordPattern": { "pattern": "[a-z]+", "flags": "" },
        "onEnterRules": [{ "beforeText": { "pattern": "^\\s*/\\*\\*(?!/)([^\\*]|\\*(?!/))*$", "flags": "" }, "action": { "indentAction": 0, "appendText": " * " } }],
    })
}

/// mainThreadLanguageFeatures.ts `$setLanguageConfiguration`: the configuration applies to the language's open models
/// and the typing rules until the registration's `$unregister`.
#[gpui::test]
fn an_extension_language_configuration_applies_until_unregistered(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("rscode-language-configuration-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, "/**").unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|window, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(sender), cx);
        workbench.open_file(file, true, window, cx);
        workbench
    });
    let block_comment = |workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().block_comment.clone());
    let word_definitions = || receiver.try_iter().filter(|message| message.method == "$setWordDefinitions").map(|message| message.args[0].clone()).collect::<Vec<_>>();
    let enter = |workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext| {
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.editors.active_mut().unwrap().set_selections(vec![Selection::caret(Position::new(0, 3))]);
            workbench.execute_command("type", vec![json!({ "text": "\n" })], window, cx);
            let lines = workbench.editors.active().unwrap().document().lines.clone();
            workbench.execute_command("undo", Vec::new(), window, cx);
            lines
        })
    };

    request(&workbench, cx, "$setLanguageConfiguration", json!([7, "no-such-language", jsdoc_configuration()]));
    assert_eq!(block_comment(&workbench, cx), None, "an unregistered language takes no configuration");

    request(&workbench, cx, "$setLanguageConfiguration", json!([7, "plaintext", jsdoc_configuration()]));
    assert_eq!(block_comment(&workbench, cx), Some(("/*".into(), "*/".into())));
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().word_pattern.is_some()));
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.languages.comments("plaintext").line.map(str::to_owned)), Some("//".into()));
    assert_eq!(enter(&workbench, cx), ["/**", " * "]);
    assert_eq!(word_definitions(), [json!([{ "languageId": "plaintext", "regexSource": "[a-z]+", "regexFlags": "g" }])], "the host's getWordRangeAtPosition uses it too");

    request(&workbench, cx, "$unregister", json!([7]));
    assert_eq!(block_comment(&workbench, cx), None);
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().word_pattern.is_none()));
    assert_eq!(enter(&workbench, cx), ["/**", ""]);
    let default = crate::editor::in_place_replace::DEFAULT_WORD_REGEXP_SOURCE;
    assert_eq!(word_definitions(), [json!([{ "languageId": "plaintext", "regexSource": default, "regexFlags": "g" }])]);
    let _ = std::fs::remove_dir_all(dir);
}

/// rpcProtocol.ts `_doInvokeHandler`: a method the actor does not have is an error, not `undefined`.
#[gpui::test]
fn an_unknown_method_of_a_routed_proxy_answers_an_error(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let (sender, _receiver) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root, None, Languages::new(&[]), crate::default_settings(), HostSync::new(sender), cx));
    let answer = workbench.update_in(cx, |workbench, window, cx| workbench.answer_host_request("MainThreadStatusBar", "$bar", &[], window, cx));
    assert_eq!(answer, Err(exthost::main_thread::serialized_error("Unknown method $bar on actor MainThreadStatusBar")));
}

/// MainThreadWorkspace trust RPCs route through `main_thread_commands` to the window's real `WorkspaceTrust`
/// in both trusted and untrusted windows.
#[gpui::test]
fn workspace_trust_rpcs_route_to_workbench_trust(cx: &mut TestAppContext) {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use config::workspace::Workspace;
    use exthost::main_thread::Path as RoutePath;

    use crate::commands::Outcome;
    use crate::uri::Uri;
    use crate::workspace_trust::{STORAGE_KEY, Startup, WorkspaceTrust};

    for method in ["$requestWorkspaceTrust", "$isResourceTrusted", "$requestResourceTrust"] {
        assert_eq!(super::path("MainThreadWorkspace", method), Some(RoutePath::Forwarded), "{method}");
    }

    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let trusted_dir = PathBuf::from("/trusted-repo");
    let untrusted_dir = PathBuf::from("/untrusted-repo");
    let trusted_uri = Uri::file(&trusted_dir.to_string_lossy()).to_json();
    let untrusted_uri = Uri::file(&untrusted_dir.to_string_lossy()).to_json();

    // Trusted window: `$isResourceTrusted` distinguishes trusted vs untrusted URIs; `$requestWorkspaceTrust` and
    // `$requestResourceTrust` for a trusted resource answer `true` immediately without opening a dialog.
    let mut shared = storage::Storage::in_memory();
    shared.set(STORAGE_KEY, json!({ "uriTrustInfo": [{ "uri": trusted_uri, "trusted": true }] }).to_string());
    let shared = Arc::new(Mutex::new(shared));
    let trusted_workspace = Workspace::folder(trusted_dir.clone());
    let (sender, _receiver) = std::sync::mpsc::channel();
    let (trusted_wb, trusted_cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme.clone(), app_root.clone(), Some(trusted_workspace.clone()), Languages::new(&[]), crate::default_settings(), HostSync::new(sender), cx);
        workbench.workspace_trust = {
            let startup = Startup { enabled: true, workspace: Some(&trusted_workspace), empty_window_trusted: false, workspace_storage: &mut workbench.workspace_storage.lock().unwrap(), user_data: Path::new("") };
            WorkspaceTrust::new(shared.clone(), startup)
        };
        workbench
    });
    assert_eq!(trusted_wb.update_in(trusted_cx, |wb, window, cx| wb.answer_host_request("MainThreadWorkspace", "$isResourceTrusted", std::slice::from_ref(&trusted_uri), window, cx)), Ok(json!(true)));
    assert_eq!(trusted_wb.update_in(trusted_cx, |wb, window, cx| wb.answer_host_request("MainThreadWorkspace", "$isResourceTrusted", std::slice::from_ref(&untrusted_uri), window, cx)), Ok(json!(false)));
    assert_eq!(trusted_wb.update_in(trusted_cx, |wb, window, cx| wb.answer_host_request("MainThreadWorkspace", "$requestWorkspaceTrust", &[json!({})], window, cx)), Ok(json!(true)));
    assert_eq!(trusted_wb.update_in(trusted_cx, |wb, window, cx| wb.answer_host_request("MainThreadWorkspace", "$requestResourceTrust", &[json!({ "uri": trusted_uri })], window, cx)), Ok(json!(true)));

    // Untrusted window: `$isResourceTrusted` is false; `$requestWorkspaceTrust` and `$requestResourceTrust` return
    // `Outcome::Pending` (their modal dialogs and persistence are tested in `workspace_trust_view/tests.rs`).
    let untrusted_workspace = Workspace::folder(untrusted_dir.clone());
    let (sender, _receiver) = std::sync::mpsc::channel();
    let (untrusted_wb, untrusted_cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root, Some(untrusted_workspace.clone()), Languages::new(&[]), crate::default_settings(), HostSync::new(sender), cx);
        workbench.workspace_trust = {
            let startup = Startup { enabled: true, workspace: Some(&untrusted_workspace), empty_window_trusted: false, workspace_storage: &mut workbench.workspace_storage.lock().unwrap(), user_data: Path::new("") };
            WorkspaceTrust::new(Arc::new(Mutex::new(storage::Storage::in_memory())), startup)
        };
        workbench
    });
    assert_eq!(untrusted_wb.update_in(untrusted_cx, |wb, window, cx| wb.answer_host_request("MainThreadWorkspace", "$isResourceTrusted", std::slice::from_ref(&untrusted_uri), window, cx)), Ok(json!(false)));

    let dispatch = |wb: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, method: &str, args: Vec<Value>| {
        wb.update_in(cx, |wb, window, cx| wb.handle_host_request(ForwardedRequest { req: 1, proxy: "MainThreadWorkspace", method: method.into(), args }, window, cx))
    };
    assert!(matches!(dispatch(&untrusted_wb, untrusted_cx, "$requestWorkspaceTrust", vec![json!({})]), Outcome::Pending(_)));
    assert!(matches!(dispatch(&untrusted_wb, untrusted_cx, "$requestResourceTrust", vec![json!({ "uri": untrusted_uri })]), Outcome::Pending(_)));
}
