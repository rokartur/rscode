use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use config::registry::Registry;
use config::service::Settings;
use config::workspace::{Workspace, WorkspaceFolder};
use exthost::extension_management::Job;
use exthost::scan::{ScannedExtension, scan_extension};
use gpui::TestAppContext;
use serde_json::{Value, json};

use crate::commands::Outcome;
use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::uri::Uri;
use crate::workbench::Workbench;
use crate::workspace_trust::{STORAGE_KEY, Startup, UNRESOLVED_SOURCE, WorkspaceTrust};

/// The window's trust, with trust enabled and the workbench's own workspace storage.
fn trust_on(workbench: &Workbench, shared: Arc<Mutex<storage::Storage>>, workspace: Option<&Workspace>) -> WorkspaceTrust {
    let startup = Startup { enabled: true, workspace, empty_window_trusted: false, workspace_storage: &mut workbench.workspace_storage.lock().unwrap(), user_data: Path::new("") };
    WorkspaceTrust::new(shared, startup)
}

#[gpui::test]
fn trusting_the_window_starts_the_extensions_it_enables_without_a_reload(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-change-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), None)));
    let (sender, messages) = std::sync::mpsc::channel();
    let untrusting = ScannedExtension { id: "port.untrusting".into(), location: PathBuf::from("/extensions/untrusting"), description: json!({ "main": "./extension.js" }).into() };
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(sender), cx);
        workbench.extensions_viewlet.builtins = vec![untrusting.clone()];
        let shared = Arc::new(Mutex::new(storage::Storage::in_memory()));
        workbench.workspace_trust = trust_on(&workbench, shared, None);
        workbench
    });
    assert!(!workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted()));
    while messages.try_recv().is_ok() {}

    workbench.update_in(cx, |workbench, window, cx| workbench.set_workspace_trust(true, window, cx));
    cx.run_until_parked();
    let sent: Vec<_> = messages.try_iter().collect();
    let delta = sent.iter().find_map(|message| match &message.extensions {
        Some((Job::Delta(to_add, to_remove), _)) => Some((to_add.iter().map(|extension| extension.id.clone()).collect::<Vec<_>>(), to_remove.clone())),
        _ => None,
    });
    assert_eq!(delta, Some((vec!["port.untrusting".to_owned()], Vec::new())), "`$deltaExtensions` adds what trust enables");
    let methods: Vec<&str> = sent.iter().map(|message| message.method).collect();
    assert!(methods.contains(&"$onDidGrantWorkspaceTrust"), "{methods:?}");
    // The workbench's configuration does not hold the added extensions' defaults yet: sent after the delta it would
    // replace the host's, and `git` would read `git.enabled` as unset. `$onDidGrantWorkspaceTrust` must also precede
    // the delta so `workspace.isTrusted` is already true when added extensions (such as `vscode.git`) activate.
    let delta_at = sent.iter().position(|message| message.extensions.is_some()).expect("the delta");
    let grant_at = methods.iter().position(|method| *method == "$onDidGrantWorkspaceTrust").expect("trust granted");
    assert!(grant_at < delta_at, "expected $onDidGrantWorkspaceTrust before $deltaExtensions: {methods:?}");
    assert!(methods[..delta_at].contains(&"$acceptConfigurationChanged") && !methods[delta_at..].contains(&"$acceptConfigurationChanged"), "{methods:?}");
    assert!(workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// rscode#434, rscode#520: granting workspace trust sends `$onDidGrantWorkspaceTrust` before `$deltaExtensions` adds
/// untrusted-disabled extensions like `vscode.git`, so `workspace.isTrusted` is already `true` during activation.
#[gpui::test]
fn granting_workspace_trust_notifies_the_host_before_delta_extensions_adds_untrusted_extensions(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-git-order-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), None)));
    let (sender, messages) = std::sync::mpsc::channel();
    let git = ScannedExtension {
        id: "vscode.git".into(),
        location: PathBuf::from("/extensions/git"),
        description: json!({
            "main": "./dist/main",
            "capabilities": { "untrustedWorkspaces": { "supported": false } }
        })
        .into(),
    };
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(sender), cx);
        workbench.extensions_viewlet.builtins = vec![git.clone()];
        let shared = Arc::new(Mutex::new(storage::Storage::in_memory()));
        workbench.workspace_trust = trust_on(&workbench, shared, None);
        workbench
    });
    assert!(!workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted()));
    while messages.try_recv().is_ok() {}

    workbench.update_in(cx, |workbench, window, cx| workbench.set_workspace_trust(true, window, cx));
    cx.run_until_parked();
    let sent: Vec<_> = messages.try_iter().collect();
    let grant_at = sent.iter().position(|message| message.proxy == "ExtHostWorkspace" && message.method == "$onDidGrantWorkspaceTrust").expect("$onDidGrantWorkspaceTrust");
    let delta_at = sent.iter().position(|message| matches!(&message.extensions, Some((Job::Delta(to_add, to_remove), _)) if to_add.iter().any(|ext| ext.id == "vscode.git") && to_remove.is_empty())).expect("$deltaExtensions adding vscode.git");
    assert!(grant_at < delta_at, "$onDidGrantWorkspaceTrust ({grant_at}) must precede $deltaExtensions ({delta_at})");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A window on `folder` with workspace trust on and one stored entry, the shared storage and what the host is sent.
fn trust_window<'a>(folder: &str, stored: Value, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext, Arc<Mutex<storage::Storage>>, std::sync::mpsc::Receiver<crate::host_sync::HostMessage>) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let mut shared = storage::Storage::in_memory();
    shared.set(STORAGE_KEY, json!({ "uriTrustInfo": [{ "uri": stored, "trusted": true }] }).to_string());
    let shared = Arc::new(Mutex::new(shared));
    let workspace = Workspace { file: None, folders: vec![WorkspaceFolder::new(Uri::parse(folder).unwrap(), "project".into())], transient: false };
    let trust_storage = shared.clone();
    let (sender, messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(sender), cx);
        workbench.workspace_trust = trust_on(&workbench, trust_storage, Some(&workspace));
        workbench
    });
    (workbench, cx, shared, messages)
}

#[gpui::test]
fn trusting_a_window_whose_source_is_unresolved_cancels_the_request(cx: &mut TestAppContext) {
    // workspaceTrust.test.ts 'does not inherit base trust before the source provider is available'.
    let base = json!({ "$mid": 1, "path": "/microsoft/project", "scheme": "vscode-vfs", "authority": "github" });
    let mut answers = Vec::new();
    for folder in ["vscode-vfs://github+7b2276223a317d/microsoft/project", "vscode-vfs://github/microsoft/other"] {
        let (workbench, cx, shared, _) = trust_window(folder, base.clone(), cx);
        let before = shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned);
        let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.request_workspace_trust(&json!({}), window, cx));
        let Outcome::Pending(mut answer) = outcome else { panic!("the request asks") };
        cx.run_until_parked();
        workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(0, cx));
        cx.run_until_parked();
        let errors = workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().filter(|item| item.message.raw == UNRESOLVED_SOURCE).count());
        let trusted = workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted());
        let stored_changed = shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned) != before;
        // 'an unresolved workspace trust request completes and can be requested again': a second request opens a dialog.
        drop(workbench.update_in(cx, |workbench, window, cx| workbench.request_workspace_trust(&json!({}), window, cx)));
        cx.run_until_parked();
        let asks_again = workbench.read_with(cx, |workbench, _| workbench.dialogs.len()) == 1;
        answers.push((answer.try_recv().unwrap(), errors, trusted, stored_changed, asks_again));
    }
    assert_eq!(answers, [(Some(Ok(Value::Null)), 1, false, false, true), (Some(Ok(json!(true))), 0, true, true, false)]);
}

#[gpui::test]
fn an_extension_asks_for_the_trust_of_a_resource_of_any_scheme(cx: &mut TestAppContext) {
    let base = json!({ "$mid": 1, "path": "/microsoft/project", "scheme": "vscode-vfs", "authority": "github" });
    let (workbench, cx, _, _) = trust_window("vscode-vfs://github/microsoft/project", base, cx);
    let asked = |uri: Value, cx: &mut gpui::VisualTestContext| match workbench.read_with(cx, |workbench, _| workbench.is_resource_trusted(&uri)) {
        Outcome::Ready(answer) => answer,
        Outcome::Pending(_) => panic!("answered at once"),
    };
    let virtual_file = json!({ "$mid": 1, "scheme": "vscode-vfs", "authority": "github", "path": "/microsoft/project/a.ts", "query": "ref=main" });
    let local_file = json!({ "$mid": 1, "scheme": "file", "path": "/microsoft/project/a.ts" });
    let untitled = json!({ "$mid": 1, "scheme": "untitled", "path": "Untitled-1" });
    let answers: Vec<_> = [virtual_file, local_file, untitled].into_iter().map(|uri| asked(uri, cx)).collect();
    assert_eq!(answers, [Ok(json!(true)), Ok(json!(false)), Ok(json!(true))]);
    // `getUriTrustInfo` answers trusted while trust is disabled, before the URI is read (`uri_parts` refuses this one).
    workbench.update(cx, |workbench, _| workbench.workspace_trust.enabled = false);
    assert_eq!(asked(json!({ "scheme": "" }), cx), Ok(json!(true)));
}

#[gpui::test]
fn a_file_resource_on_another_host_is_not_a_local_trusted_folder(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-host-{}", std::process::id()));
    let path = Uri::file(&dir.to_string_lossy()).path;
    let (workbench, cx, _, _) = trust_window("vscode-vfs://github/microsoft/project", json!({ "$mid": 1, "scheme": "file", "path": path }), cx);
    let file = Uri::file(&dir.join("a.ts").to_string_lossy());
    let on_host = Uri { authority: "evil".into(), ..file.clone() };
    let answers: Vec<_> = [file, on_host].iter().map(|uri| match workbench.read_with(cx, |workbench, _| workbench.is_resource_trusted(&uri.to_json())) {
        Outcome::Ready(answer) => answer,
        Outcome::Pending(_) => panic!("answered at once"),
    }).collect();
    assert_eq!(answers, [Ok(json!(true)), Ok(json!(false))]);
}

#[gpui::test]
fn trusting_the_window_s_folder_in_the_trust_editor_grants_trust(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-editor-grant-{}", std::process::id()));
    let unrelated = json!({ "$mid": 1, "path": "/microsoft/project", "scheme": "vscode-vfs", "authority": "github" });
    let (workbench, cx, _, messages) = trust_window(&Uri::file(&dir.to_string_lossy()).to_string(false), unrelated, cx);
    cx.run_until_parked();
    while messages.try_recv().is_ok() {}
    workbench.update_in(cx, |workbench, window, cx| workbench.set_trusted_folders(std::slice::from_ref(&dir), true, window, cx));
    cx.run_until_parked();
    let methods: Vec<&str> = messages.try_iter().map(|message| message.method).collect();
    assert_eq!(methods, ["$acceptConfigurationChanged", "$onDidGrantWorkspaceTrust"]);
    assert!(workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted()));
}

/// workspace.contribution.ts `showModalOnStart`: no startup prompt for a virtual workspace unless a folder is `http` or
/// `https`; a `file` folder, or a workspace file without folders, gets it.
#[gpui::test]
fn the_startup_prompt_skips_a_virtual_workspace_but_not_a_network_one(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-startup-virtual-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("User")).unwrap();
    std::fs::write(dir.join("User").join("settings.json"), json!({ "security.workspace.trust.startupPrompt": "always" }).to_string()).unwrap();
    let folder = |uri: &str| WorkspaceFolder::new(Uri::parse(uri).unwrap(), "project".into());
    let vfs = "vscode-vfs://github/microsoft/vscode";
    let workspaces = [vec![folder(vfs)], vec![folder(vfs), folder("HTTPS://example.com/folder")], vec![folder(vfs), WorkspaceFolder::file(dir.clone(), "local".into())], Vec::new()];
    let _pack = crate::nls::test_pack::set(json!({
        "vs/workbench/contrib/workspace/browser/workspace.contribution": {
            "workspaceTrust": "Czy ufasz autorom plików?",
            "trustOption": "&&Tak",
            "dontTrustOption": "&&Nie",
            "workspaceStartupTrustDetails": "Program {0} może uruchamiać pliki."
        }
    }));
    let mut shown = Vec::new();
    for folders in workspaces {
        let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let workspace = Workspace { file: Some(dir.join("project.code-workspace")), folders, transient: false };
        let (workbench, cx) = cx.add_window_view(|_, cx| {
            let mut workbench = Workbench::new(theme, app_root.clone(), Some(workspace.clone()), Languages::new(&[]), Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), None))), HostSync::new(std::sync::mpsc::channel().0), cx);
            workbench.workspace_trust = trust_on(&workbench, Arc::new(Mutex::new(storage::Storage::in_memory())), Some(&workspace));
            workbench
        });
        workbench.update_in(cx, |workbench, window, cx| workbench.show_trust_modal_on_start(window, cx));
        shown.push(workbench.read_with(cx, |workbench, _| {
            if let Some(shown) = workbench.dialogs.first() {
                let dialog = &shown.dialog;
                assert_eq!(dialog.message, "Czy ufasz autorom plików?");
                assert_eq!(dialog.details[0], format!("Program {} może uruchamiać pliki.", crate::product::name_short()));
                assert_eq!(dialog.buttons.iter().map(|b| b.shown_label()).collect::<Vec<_>>(), ["Tak", "Nie"]);
            }
            workbench.dialogs.len()
        }));
    }
    assert_eq!(shown, [0, 1, 1, 1]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Trusting a folder from the trust editor of an empty window recalculates its trust from the stored memento, never
/// from `security.workspace.trust.emptyWindow` (on by default): workspaceTrust.ts `calculateWorkspaceTrust` returns a
/// stored `null` as is (`!== undefined`), which is untrusted, and `initializeWorkspaceTrust` does not overwrite it.
#[gpui::test]
fn trusting_a_folder_from_an_empty_window_keeps_its_stored_answer(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-trust-empty-window-{}", std::process::id()));
    let memento = r#"{"isEmptyWorkspaceTrusted":null}"#;
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), crate::default_settings(), HostSync::new(std::sync::mpsc::channel().0), cx);
        let workspace_storage = workbench.workspace_storage.clone();
        workspace_storage.lock().unwrap().set("memento/workspaceTrust", memento.into());
        let startup = Startup { enabled: true, workspace: None, empty_window_trusted: true, workspace_storage: &mut workspace_storage.lock().unwrap(), user_data: Path::new("") };
        workbench.workspace_trust = WorkspaceTrust::new(Arc::new(Mutex::new(storage::Storage::in_memory())), startup);
        workbench
    });
    workbench.update_in(cx, |workbench, window, cx| workbench.set_trusted_folders(std::slice::from_ref(&dir), true, window, cx));
    let (trusted, stored) = workbench.read_with(cx, |workbench, _| (workbench.workspace_trust.is_trusted(), workbench.workspace_storage.lock().unwrap().get("memento/workspaceTrust").map(str::to_owned)));
    assert_eq!((trusted, stored.as_deref()), (false, Some(memento)));
}

#[gpui::test]
fn request_resource_trust_returns_true_when_disabled_or_already_trusted(cx: &mut TestAppContext) {
    let trusted_dir = PathBuf::from("/trusted-root");
    let trusted_json = Uri::file(&trusted_dir.to_string_lossy()).to_json();
    let child_json = Uri::file(&trusted_dir.join("sub/repo").to_string_lossy()).to_json();
    let (workbench, cx, _, _) = trust_window(&Uri::file(&trusted_dir.to_string_lossy()).to_string(false), trusted_json.clone(), cx);

    for uri in [trusted_json, child_json] {
        let outcome = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": uri }), window, cx));
        let Outcome::Ready(answer) = outcome else { panic!("trusted resource must answer at once") };
        assert_eq!(answer, Ok(json!(true)));
    }
    assert_eq!(workbench.read_with(cx, |wb, _| wb.dialogs.len()), 0);

    // Invalid URI fails with a serialized error while trust is enabled, and answers `true` once trust is disabled.
    let invalid = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": { "scheme": "" } }), window, cx));
    assert!(matches!(invalid, Outcome::Ready(Err(_))));
    workbench.update(cx, |wb, _| wb.workspace_trust.enabled = false);
    let disabled = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": { "scheme": "" } }), window, cx));
    let Outcome::Ready(answer) = disabled else { panic!("disabled trust must answer at once") };
    assert_eq!(answer, Ok(json!(true)));
}

#[gpui::test]
fn request_resource_trust_prompts_and_persists_or_declines(cx: &mut TestAppContext) {
    let repo_dir = PathBuf::from("/untrusted-git-repo");
    let repo_uri = Uri::file(&repo_dir.to_string_lossy());
    let unrelated = json!({ "$mid": 1, "path": "/microsoft/project", "scheme": "vscode-vfs", "authority": "github" });
    let (workbench, cx, shared, messages) = trust_window(&repo_uri.to_string(false), unrelated, cx);
    cx.run_until_parked();
    while messages.try_recv().is_ok() {}
    let before = shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned);

    // Prompt opens with upstream title, custom message, learn-more paragraph, path code span, and Trust/Cancel buttons.
    let custom_message = "You are opening a repository from a location that is not trusted.";
    let outcome = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": repo_uri.to_json(), "message": custom_message }), window, cx));
    let Outcome::Pending(mut declined) = outcome else { panic!("untrusted resource must prompt") };
    workbench.read_with(cx, |wb, _| {
        assert_eq!(wb.dialogs.len(), 1);
        let dialog = &wb.dialogs[0].dialog;
        assert_eq!(dialog.message, "Do you trust the authors of the files in this folder?");
        assert_eq!(dialog.details[0], custom_message);
        assert!(dialog.details[1].contains("https://aka.ms/vscode-workspace-trust"));
        assert!(dialog.details[2].contains("untrusted-git-repo"));
        let labels: Vec<&str> = dialog.buttons.iter().map(|button| button.label.as_str()).collect();
        assert_eq!(labels, ["&&Trust Folder & Continue", "Cancel"]);
        assert_eq!(dialog.cancel, Some(1));
    });

    // Declining answers `false` and persists nothing.
    workbench.update(cx, |wb, cx| wb.close_custom_dialog(1, cx));
    cx.run_until_parked();
    assert_eq!(declined.try_recv().unwrap(), Some(Ok(json!(false))));
    assert_eq!(shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned), before);
    assert!(!workbench.read_with(cx, |wb, _| wb.workspace_trust.is_trusted()));

    // Accepting answers `true`, persists the URI, and grants window trust when it covers the workspace folder.
    let outcome = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": repo_uri.to_json(), "message": custom_message }), window, cx));
    let Outcome::Pending(mut accepted) = outcome else { panic!("still untrusted, must prompt again") };
    workbench.update(cx, |wb, cx| wb.close_custom_dialog(0, cx));
    cx.run_until_parked();
    assert_eq!(accepted.try_recv().unwrap(), Some(Ok(json!(true))));
    assert!(workbench.read_with(cx, |wb, _| wb.workspace_trust.is_trusted()));
    assert_ne!(shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned), before);
    let methods: Vec<&str> = messages.try_iter().map(|message| message.method).collect();
    assert!(methods.contains(&"$onDidGrantWorkspaceTrust"), "{methods:?}");

    // A subsequent request for the trusted folder answers `true` at once without prompting.
    let after = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": repo_uri.to_json() }), window, cx));
    let Outcome::Ready(answer) = after else { panic!("trusted resource must answer at once") };
    assert_eq!(answer, Ok(json!(true)));
    assert_eq!(workbench.read_with(cx, |wb, _| wb.dialogs.len()), 0);
}

#[gpui::test]
fn request_resource_trust_for_unresolved_source_returns_undefined_and_notifies(cx: &mut TestAppContext) {
    // workspaceTrust.test.ts: trusting an unresolved `vscode-vfs` source fails with UNRESOLVED_SOURCE, answers undefined,
    // and leaves the request cleared so a subsequent call prompts again.
    let base = json!({ "$mid": 1, "path": "/microsoft/project", "scheme": "vscode-vfs", "authority": "github" });
    let pull_request = Uri::parse("vscode-vfs://github+7b2276223a317d/microsoft/project").unwrap();
    let (workbench, cx, shared, _) = trust_window("vscode-vfs://github/microsoft/project", base, cx);
    let before = shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned);

    let outcome = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": pull_request.to_json() }), window, cx));
    let Outcome::Pending(mut answer) = outcome else { panic!("unresolved source must prompt") };
    workbench.update(cx, |wb, cx| wb.close_custom_dialog(0, cx));
    cx.run_until_parked();
    assert_eq!(answer.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(shared.lock().unwrap().get(STORAGE_KEY).map(str::to_owned), before);
    let errors = workbench.read_with(cx, |wb, _| wb.notifications.model.items.iter().filter(|item| item.message.raw == UNRESOLVED_SOURCE).count());
    assert_eq!(errors, 1);

    // Second request opens a fresh dialog and declining resolves `false`.
    let second = workbench.update_in(cx, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": pull_request.to_json() }), window, cx));
    let Outcome::Pending(mut second_answer) = second else { panic!("must prompt again") };
    assert_eq!(workbench.read_with(cx, |wb, _| wb.dialogs.len()), 1);
    workbench.update(cx, |wb, cx| wb.close_custom_dialog(1, cx));
    cx.run_until_parked();
    assert_eq!(second_answer.try_recv().unwrap(), Some(Ok(json!(false))));
}

/// workspaceTrust.test.ts 'Resources trust requests at the same time' & workspace file handling:
/// identical requests share one dialog; overlapping requests wait on the active dialog and only ask for what remains
/// (or resolve `false` immediately if an overlapped dialog was declined); a workspaceFile is shown only when all folders
/// are already trusted.
#[gpui::test]
fn request_resource_trust_coalesces_concurrent_requests_and_handles_workspace_file(cx: &mut TestAppContext) {
    let unrelated = json!({ "$mid": 1, "path": "/trusted-unrelated", "scheme": "file" });
    let alpha = Uri::file("/alpha").to_json();
    let beta = Uri::file("/beta").to_json();
    let gamma = Uri::file("/gamma").to_json();
    let workspace_file = Uri::file("/ws/project.code-workspace").to_json();

    // 1. Same URI twice -> 1 dialog, both get `true`.
    let (wb, cx1, _, _) = trust_window("file:///trusted-unrelated", unrelated.clone(), cx);
    let Outcome::Pending(mut a1) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha }), window, cx)) else { panic!("prompt") };
    let Outcome::Pending(mut a2) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha }), window, cx)) else { panic!("wait same") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!((a1.try_recv().unwrap(), a2.try_recv().unwrap()), (Some(Ok(json!(true))), Some(Ok(json!(true)))));

    // 2. Overlapping `[beta]` then `[beta, gamma]`: trusting `beta` opens a second dialog for only `gamma`.
    let Outcome::Pending(mut single) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": beta, "uris": [beta] }), window, cx)) else { panic!("prompt") };
    let Outcome::Pending(mut both) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": beta, "uris": [beta, gamma] }), window, cx)) else { panic!("wait overlap") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(single.try_recv().unwrap(), Some(Ok(json!(true))));
    assert_eq!(both.try_recv().unwrap(), None, "waiting for gamma dialog");
    wb.read_with(cx1, |wb, _| {
        assert_eq!(wb.dialogs.len(), 1);
        assert_eq!(wb.dialogs[0].dialog.message, "Do you trust the authors of the files in this folder?");
        assert!(wb.dialogs[0].dialog.details[2].contains("gamma"));
    });
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(both.try_recv().unwrap(), Some(Ok(json!(true))));

    // 3. Overlapping `[delta]` declined -> `[delta, epsilon]` also resolves `false` without a second dialog.
    let delta = Uri::file("/delta").to_json();
    let epsilon = Uri::file("/epsilon").to_json();
    let Outcome::Pending(mut d1) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": delta }), window, cx)) else { panic!("prompt") };
    let Outcome::Pending(mut d2) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": delta, "uris": [delta, epsilon] }), window, cx)) else { panic!("wait overlap") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(1, cx));
    cx1.run_until_parked();
    assert_eq!((d1.try_recv().unwrap(), d2.try_recv().unwrap()), (Some(Ok(json!(false))), Some(Ok(json!(false)))));
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0);

    // 4. `workspaceFile` with already-trusted folders shows the workspace wording and trusts the workspace file.
    let Outcome::Pending(mut ws_req) = wb.update_in(cx1, |wb, window, cx| {
        wb.request_resource_trust(&json!({ "uri": alpha, "uris": [alpha, beta], "workspaceFile": workspace_file }), window, cx)
    }) else {
        panic!("workspace file untrusted")
    };
    wb.read_with(cx1, |wb, _| {
        assert_eq!(wb.dialogs.len(), 1);
        let dialog = &wb.dialogs[0].dialog;
        assert_eq!(dialog.message, "Do you trust the authors of the files in this workspace?");
        assert_eq!(dialog.buttons[0].label, "&&Trust Workspace & Continue");
        assert!(dialog.details[2].contains("project.code-workspace"));
    });
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(ws_req.try_recv().unwrap(), Some(Ok(json!(true))));
    assert!(matches!(wb.read_with(cx1, |wb, _| wb.is_resource_trusted(&workspace_file)), Outcome::Ready(Ok(val)) if val == json!(true)));
}

#[gpui::test]
fn request_resource_trust_rechecks_after_same_wait_when_prior_resource_loses_trust(cx: &mut TestAppContext) {
    let (wb, cx1, _, _rx) = trust_window("/workspace", json!({ "uriTrustInfo": [] }), cx);

    let alpha = Uri::file("/alpha").to_json();
    let alpha_one = Uri::new("file", "", "/alpha", "one", "").unwrap().to_json();
    let alpha_two = Uri::new("file", "", "/alpha", "two", "").unwrap().to_json();
    let beta = Uri::file("/beta").to_json();

    // Two concurrent alias dialogs for `/alpha` with distinct query keys; accepting `?one` trusts `/alpha`.
    let Outcome::Pending(mut first_alias) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha_one }), window, cx)) else { panic!("alias 1") };
    let Outcome::Pending(mut second_alias) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha_two }), window, cx)) else { panic!("alias 2") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 2);

    // `dialogs` is FIFO (`[?one, ?two]`): accept `?one` to trust `/alpha` while leaving `?two` open.
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(first_alias.try_recv().unwrap(), Some(Ok(json!(true))));
    assert!(matches!(wb.read_with(cx1, |wb, _| wb.is_resource_trusted(&alpha)), Outcome::Ready(Ok(val)) if val == json!(true)));

    // Request `[/alpha, /beta]`: `/alpha` is currently trusted, so it queues a dialog for `/beta` only (`WaitSame`).
    let Outcome::Pending(mut both) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha, "uris": [alpha, beta] }), window, cx)) else { panic!("beta prompt") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 2);

    // Decline `?two` (front of `dialogs`), which revokes `/alpha` trust while `/beta` is still pending.
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(1, cx));
    cx1.run_until_parked();
    assert_eq!(second_alias.try_recv().unwrap(), Some(Ok(json!(false))));
    assert!(matches!(wb.read_with(cx1, |wb, _| wb.is_resource_trusted(&alpha)), Outcome::Ready(Ok(val)) if val == json!(false)));

    // Accept the `/beta` dialog: `both` must NOT resolve `true` because `/alpha` lost trust;
    // it must re-check and open a new dialog for `/alpha`.
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(both.try_recv().unwrap(), None, "must re-prompt for /alpha instead of returning true");
    wb.read_with(cx1, |wb, _| {
        assert_eq!(wb.dialogs.len(), 1);
        let dialog = &wb.dialogs[0].dialog;
        assert!(dialog.details[2].contains("alpha"), "re-prompt should name /alpha: {:?}", dialog.details);
    });

    // Accept the new `/alpha` dialog -> now both `/alpha` and `/beta` are trusted and `both` resolves `true`.
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(both.try_recv().unwrap(), Some(Ok(json!(true))));
}

#[gpui::test]
fn request_resource_trust_does_not_loop_on_prestored_unresolved_virtual_uri(cx: &mut TestAppContext) {
    let vfs = Uri::new("vscode-vfs", "github+abc", "/owner/repo", "", "").unwrap().to_json();
    let other = Uri::file("/other").to_json();
    let (wb, cx1, shared, _rx) = trust_window("/workspace", vfs.clone(), cx);
    assert!(shared.lock().unwrap().get(STORAGE_KEY).is_some_and(|raw| raw.contains("github+abc")), "VFS URI must be pre-stored");

    // Request A asks for pre-stored unresolved `vfs`; overlapping Request B asks for `[vfs, other]`.
    let Outcome::Pending(mut req_a) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": vfs }), window, cx)) else {
        panic!("unresolved vscode-vfs should prompt")
    };
    let Outcome::Pending(mut req_b) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": vfs, "uris": [vfs, other] }), window, cx)) else {
        panic!("overlapping request should wait")
    };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(req_a.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(req_b.try_recv().unwrap(), Some(Ok(Value::Null)), "overlapping waiter must resolve null without reopening");
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0, "must not reopen dialog in a loop");
    wb.read_with(cx1, |wb, _| {
        assert!(wb.notifications.model.items.iter().any(|n| n.message.raw.contains("source of this workspace could not be determined")));
    });

    // Multi-resource approval containing pre-stored unresolved `vfs` + local `other` must fail atomically without
    // granting partial trust to `other`.
    let Outcome::Pending(mut multi) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": vfs, "uris": [vfs, other] }), window, cx)) else {
        panic!("multi-resource request should prompt")
    };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(multi.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0);
    assert!(matches!(wb.read_with(cx1, |wb, _| wb.is_resource_trusted(&other)), Outcome::Ready(Ok(val)) if val == json!(false)), "other must not be partially trusted");
}

#[gpui::test]
fn request_resource_trust_does_not_loop_when_approval_leaves_uri_untrusted(cx: &mut TestAppContext) {
    let stored = Uri::new("vscode-vfs", "github", "/c:/repo", "", "").unwrap().to_json();
    let requested = Uri::new("vscode-vfs", "github", "/C:/repo", "", "").unwrap().to_json();
    let (wb, cx1, _, _rx) = trust_window("/workspace", stored, cx);

    let Outcome::Pending(mut pending) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": requested }), window, cx)) else {
        panic!("case-differing VFS URI should prompt")
    };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(pending.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0, "must not reopen dialog in a loop");
}

#[gpui::test]
fn request_resource_trust_canceled_waiter_and_host_stop_do_not_grant_or_reprompt(cx: &mut TestAppContext) {
    let (wb, cx1, _, _rx) = trust_window("/workspace", json!({ "uriTrustInfo": [] }), cx);
    let alpha = Uri::file("/alpha").to_json();
    let beta = Uri::file("/beta").to_json();
    let gamma = Uri::file("/gamma").to_json();

    // 1. Canceled overlapping waiter: drop `[alpha, beta]` receiver before accepting `[alpha]` -> no `[beta]` prompt.
    let Outcome::Pending(mut req_alpha) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha }), window, cx)) else { panic!("prompt alpha") };
    let Outcome::Pending(req_both) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": alpha, "uris": [alpha, beta] }), window, cx)) else { panic!("wait both") };
    drop(req_both);
    wb.update(cx1, |wb, cx| wb.close_custom_dialog(0, cx));
    cx1.run_until_parked();
    assert_eq!(req_alpha.try_recv().unwrap(), Some(Ok(json!(true))));
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0, "canceled overlapping waiter must not open /beta dialog");

    // 2. Stopping the extension host cancels pending resource trust requests and dismisses their dialogs.
    let Outcome::Pending(mut req_gamma) = wb.update_in(cx1, |wb, window, cx| wb.request_resource_trust(&json!({ "uri": gamma }), window, cx)) else { panic!("prompt gamma") };
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 1);
    wb.update(cx1, |wb, cx| wb.stop_extension_host(cx));
    cx1.run_until_parked();
    assert_eq!(req_gamma.try_recv().unwrap(), Some(Ok(Value::Null)));
    assert_eq!(wb.read_with(cx1, |wb, _| wb.dialogs.len()), 0, "stale resource trust dialog must be dismissed on host stop");
    assert!(matches!(wb.read_with(cx1, |wb, _| wb.is_resource_trusted(&gamma)), Outcome::Ready(Ok(val)) if val == json!(false)), "stopped request must not grant trust");
}
