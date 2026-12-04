use std::path::Path;
use std::sync::{Arc, Mutex};

use config::registry::Registry;
use config::service::Settings;
use config::workspace::Workspace;
use exthost::scan::scan_extension;
use gpui::TestAppContext;
use serde_json::json;

use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

#[gpui::test]
fn folders_added_and_removed_in_a_workspace_reach_its_file_the_explorer_settings_and_host(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-workspace-editing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["User", "a", "b/.vscode", "c"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("b/.vscode/settings.json"), r#"{ "files.trimFinalNewlines": true }"#).unwrap();
    let file = dir.join("w.code-workspace");
    std::fs::write(&file, "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \"a\"\n\t\t}\n\t]\n}").unwrap();
    let workspace = Workspace::open(file.clone());
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), Some(workspace.clone()))));
    let (sender, messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), Some(workspace), Languages::new(&[]), settings.clone(), HostSync::new(sender), cx));
    cx.run_until_parked();
    _ = messages.try_iter().count();
    let folder_names = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.workspace().unwrap().folders.iter().map(|folder| folder.name.clone()).collect::<Vec<_>>());

    let added = workbench.update_in(cx, |workbench, window, cx| workbench.update_workspace_folders(1, 0, vec![(dir.join("b/"), Some("B".into())), (dir.join("a"), None)], window, cx));
    assert_eq!(added, Ok(()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \"a\"\n\t\t},\n\t\t{\n\t\t\t\"name\": \"B\",\n\t\t\t\"path\": \"b\"\n\t\t}\n\t]\n}");
    assert_eq!(folder_names(cx), ["a", "B"]);
    let overrides = config::configuration::Overrides { resource: Some(&dir.join("b/x.txt")), ..Default::default() };
    assert_eq!(settings.lock().unwrap().get_value(Some("files.trimFinalNewlines"), &overrides), Some(json!(true)), "the added folder's settings apply");
    let sent: Vec<_> = messages.try_iter().filter(|message| message.method == "$acceptWorkspaceData").collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].args[0]["folders"][1]["name"], "B");

    let removed = workbench.update_in(cx, |workbench, window, cx| workbench.update_workspace_folders(1, 1, Vec::new(), window, cx));
    assert_eq!(removed, Ok(()));
    assert_eq!(folder_names(cx), ["a"]);
    assert_eq!(settings.lock().unwrap().get_value(Some("files.trimFinalNewlines"), &overrides), Some(json!(false)));

    std::fs::write(&file, r#"{ "folders": [{ "path": "a" }, { "path": "c" }] }"#).unwrap();
    workbench.update(cx, |workbench, cx| workbench.reload_changed_settings_files(cx));
    assert_eq!(folder_names(cx), ["a", "c"], "an edit of the workspace file on disk changes the folders");

    // workspaceCommands.ts PICK_WORKSPACE_FOLDER_COMMAND_ID: each folder shows the theme's ROOT_FOLDER icon.
    let icons = workbench.update_in(cx, |workbench, window, cx| {
        workbench.execute_command("workbench.action.removeRootFolder", Vec::new(), window, cx);
        let picker = workbench.quick_inputs.current().expect("the folder picker shows");
        assert_eq!(picker.placeholder.as_deref(), Some("Select workspace folder"));
        let mut icons = Vec::new();
        for entry in picker.items() {
            if let crate::quick_input::Entry::Item(item) = entry {
                icons.push((item.file_icon.clone(), item.root_folder_icon));
            }
        }
        icons
    });
    assert_eq!(icons, [(Some(dir.join("a")), true), (Some(dir.join("c")), true)]);
}

/// nativeWorkspaceEditingService.ts `enterWorkspace`: a folder added to a folder window enters an untitled workspace
/// in the same window, its storage carried over and the extension host restarted; Save Workspace As then enters the
/// saved file and deletes the untitled one.
#[gpui::test]
fn adding_a_folder_enters_an_untitled_workspace_in_the_same_window(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("bettercode-enter-workspace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["user-data/User", "a", "b", "extensions"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let user_data = dir.join("user-data");
    let workspace = Workspace::folder(dir.join("a"));
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), user_data.join("User"), Some(workspace.clone()))));
    let (sender, messages) = std::sync::mpsc::channel();
    cx.update(|cx| {
        let shared_storage = Arc::new(Mutex::new(storage::Storage::in_memory()));
        cx.set_global(crate::AppState { args: Vec::new(), runtime: exthost::Runtime::Bun, user_data: user_data.clone(), app_root: dir.clone(), builtins: Vec::new(), user_extensions_folder: dir.join("extensions"), shared_storage });
    });
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), Some(workspace), Languages::new(&[]), settings.clone(), HostSync::new(sender), cx));
    workbench.update(cx, |workbench, _| workbench.workspace_storage.lock().unwrap().set("memento/sample", "kept".into()));
    cx.run_until_parked();
    _ = messages.try_iter().count();

    let added = workbench.update_in(cx, |workbench, window, cx| workbench.add_workspace_folders(vec![(dir.join("b"), None)], None, window, cx));
    assert_eq!(added, Ok(()));
    // The folder change restarts the file watcher, whose thread reports to the test scheduler.
    cx.executor().allow_parking();
    cx.run_until_parked();
    let (file, folders, title) = workbench.read_with(cx, |workbench, _| {
        let workspace = workbench.workspace().unwrap();
        (workspace.file.clone(), workspace.folders.iter().map(|folder| folder.path.clone()).collect::<Vec<_>>(), workbench.window_title())
    });
    let untitled = file.expect("the window entered a workspace");
    assert!(untitled.starts_with(user_data.join("Workspaces")), "{}", untitled.display());
    assert_eq!(folders, [dir.join("a"), dir.join("b")]);
    assert_eq!(title, "Untitled (Workspace)");
    assert_eq!(settings.lock().unwrap().workspace.as_ref().and_then(|workspace| workspace.file.clone()), Some(untitled.clone()));
    assert!(messages.try_iter().any(|message| message.method == "stopExtensionHost"), "the old extension host was stopped");
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.extension_host_starts), 1, "a new extension host started");
    let id = exthost::session::workspace_id(&Workspace::open(untitled.clone()));
    let stored = storage::Storage::open(&user_data.join("User/workspaceStorage").join(&id).join("state.vscdb"));
    assert_eq!(stored.get("memento/sample"), Some("kept"), "the workspace storage moved with its data");

    let target = dir.join("saved.code-workspace");
    workbench.update_in(cx, |workbench, window, cx| workbench.save_workspace_as(target.clone(), window, cx));
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.workspace().unwrap().file.clone()), Some(target.clone()));
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.window_title()), "saved (Workspace)");
    assert!(!untitled.exists(), "entering the saved workspace deletes the untitled one");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
}

/// abstractWorkspaceEditingService.ts `createAndEnterWorkspace` and `saveWorkspaceAs`: a window on a profile other
/// than the default gives it to the untitled workspace it creates and to the file it saves the workspace as.
#[gpui::test]
fn a_new_workspace_keeps_the_window_profile(cx: &mut TestAppContext) {
    use crate::user_data_profile::UserDataProfilesService;
    let user_data = crate::workbench::user_data_profile::tests::profiles_service(&crate::test_name(), cx);
    let dir = user_data.join("folders");
    std::fs::create_dir_all(dir.join("a")).unwrap();
    cx.update(|cx| {
        let shared_storage = Arc::new(Mutex::new(storage::Storage::in_memory()));
        cx.set_global(crate::AppState { args: Vec::new(), runtime: exthost::Runtime::Bun, user_data: user_data.clone(), app_root: dir.clone(), builtins: Vec::new(), user_extensions_folder: dir.join("extensions"), shared_storage });
    });
    let mut request = crate::WindowRequest::default();
    request.profile.name = Some("Work".into());
    let handle = cx.update(|cx| crate::workbench::user_data_profile::tests::open_window(request, cx));
    let profile_of = |file: &Path, cx: &mut TestAppContext| {
        let workspace = storage::profiles::WorkspaceId::Uri(crate::editor_history::file_uri_string(file));
        cx.read(|cx| cx.global::<UserDataProfilesService>().profiles.profile_for_workspace(&workspace).map(|profile| profile.name.clone()))
    };

    handle.update(cx, |workbench, window, cx| workbench.create_and_enter_workspace(vec![(dir.join("a"), None)], None, window, cx)).unwrap();
    // The folder change restarts the file watcher, whose thread reports to the test scheduler.
    cx.executor().allow_parking();
    cx.run_until_parked();
    let untitled = handle.read_with(cx, |workbench, _| workbench.workspace().unwrap().file.clone().unwrap()).unwrap();
    assert_eq!(profile_of(&untitled, cx).as_deref(), Some("Work"));

    let target = dir.join("saved.code-workspace");
    handle.update(cx, |workbench, window, cx| workbench.save_workspace_as(target.clone(), window, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(profile_of(&target, cx).as_deref(), Some("Work"));
}
