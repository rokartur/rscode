use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use config::registry::Registry;
use config::service::Settings;
use exthost::extension_management::{Job, UserExtensions};
use files::watcher::{Change, ChangeType};
use exthost::stores::test_support::{gallery_entry, serve_gallery};
use exthost::stores::GalleryExtension;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;

use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::workbench::Workbench;

struct Fixture {
    dir: PathBuf,
    messages: Receiver<HostMessage>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A workbench on a fake gallery of `entries` (id, dependencies, pack) with signature checks off; the downloads of
/// `entries` are in the cache already, and the host is a channel the test reads its jobs from.
fn workbench_on_gallery<'a>(name: &str, entries: &[(&str, &[&str], &[&str])], cx: &'a mut TestAppContext) -> (Fixture, gpui::Entity<Workbench>, &'a mut VisualTestContext) {
    let dir = std::env::temp_dir().join(format!("code-gpui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let user = dir.join("data/User");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(user.join("settings.json"), r#"{ "extensions.verifySignature": false }"#).unwrap();
    let served = entries.iter().map(|(id, dependencies, pack)| (id.to_string(), gallery_entry(id, dependencies, pack))).collect();
    let stores = exthost::stores::test_support::product_gallery(&serve_gallery(served), &crate::VERSION);
    let downloads = dir.join("data/CachedExtensionVSIXs");
    std::fs::create_dir_all(&downloads).unwrap();
    for (id, _, _) in entries {
        let extension = stores.installable_extension(id, None, false, None).unwrap();
        std::fs::write(exthost::stores::download_location(&extension, &downloads).unwrap(), b"").unwrap();
    }
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), user, None)));
    let (sender, messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root, None, Languages::new(&[]), settings, HostSync::new(sender), cx);
        workbench.stores = stores;
        workbench.trust_publishers(&[("a".into(), "Red Hat".into())]);
        workbench
    });
    (Fixture { dir, messages }, workbench, cx)
}

/// extensionsActions.ts `InstallAction` on an unsigned extension: the prompt is refused in tests (skipDialogs), and the
/// signed install fails `NotSigned`; "Install Anyway" (`donotVerifySignature`) installs it.
#[gpui::test]
fn install_anyway_installs_an_unsigned_extension(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("install-unsigned", &[("a.yaml", &[], &[])], cx);
    workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value("extensions.verifySignature", Some(&json!(true)), config::service::Target::User, None, &[]).unwrap());
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.extensions.action.installUnsigned", vec![json!("a.yaml")], window, cx)));
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery_verifying("a.yaml".into(), None, false, None, true, Vec::new(), cx)));
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), Vec::<String>::new(), "refused prompt and the signed install send nothing");
    workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery_verifying("a.yaml".into(), None, false, None, false, Vec::new(), cx)));
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), ["a.yaml"]);
}

/// The gallery's id and version are untrusted: one that would leave the picked folder names no file.
#[test]
fn a_vsix_name_rejects_a_path_from_the_gallery() {
    use super::vsix_file_name;
    assert_eq!(vsix_file_name("a.yaml", "2.0.0", exthost::stores::UNDEFINED).unwrap(), "a.yaml-2.0.0.vsix");
    for (id, version) in [("..", "1.0.0"), ("a/../../b", "1.0.0"), ("a.b", "..\\x"), ("", "1.0.0"), ("a.b", "")] {
        assert!(vsix_file_name(id, version, exthost::stores::UNDEFINED).is_err(), "{id} {version}");
    }
}

/// The jobs sent to the host: a gallery install by its id, a VSIX install as `vsix`.
fn sent_jobs(messages: &Receiver<HostMessage>) -> Vec<String> {
    let mut jobs = Vec::new();
    for message in messages.try_iter() {
        match message.extensions {
            Some((Job::InstallGallery { gallery: extension, .. }, _)) => jobs.push(extension.id),
            Some((Job::InstallVsix(_), _)) => jobs.push("vsix".into()),
            _ => {}
        }
    }
    jobs
}

fn write_vsix(dir: &Path, dependencies: &[&str], pack: &[&str]) -> PathBuf {
    let manifest = json!({ "name": "root", "publisher": "a", "version": "1.0.0", "engines": { "vscode": "^1.0.0" }, "extensionDependencies": dependencies, "extensionPack": pack }).to_string();
    let vsix = dir.join("root.vsix");
    std::fs::write(&vsix, exthost::zip::write_stored(&[("extension/package.json", manifest.as_bytes())])).unwrap();
    vsix
}

/// abstractExtensionManagementService.ts `installExtensions`: a VSIX's dependencies and pack members come from the
/// gallery and install before it.
#[gpui::test]
fn the_dependencies_and_pack_of_a_vsix_install_before_it(cx: &mut TestAppContext) {
    let entries: &[(&str, &[&str], &[&str])] = &[("a.dep", &[], &[]), ("a.member", &[], &[])];
    let (fixture, workbench, cx) = workbench_on_gallery("vsix-dependencies", entries, cx);
    let vsix = write_vsix(&fixture.dir, &["a.dep"], &["a.member"]);
    workbench.update(cx, |workbench, cx| drop(workbench.install_vsixs(vec![vsix], false, cx)));
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), ["a.dep", "a.member", "vsix"]);
}

/// A VSIX ignores its dependencies and pack when the gallery cannot resolve them.
#[gpui::test]
fn a_vsix_installs_alone_when_the_gallery_fails(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("vsix-no-gallery", &[], cx);
    let vsix = write_vsix(&fixture.dir, &["a.dep"], &[]);
    workbench.update(cx, |workbench, cx| {
        workbench.stores = exthost::stores::test_support::product_gallery(&exthost::stores::test_support::closed_url(), &crate::VERSION);
        drop(workbench.install_vsixs(vec![vsix], false, cx));
    });
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), ["vsix"]);
}

/// `installFromGallery` then `installExtensions`: dependencies and pack members install before the extension.
#[gpui::test]
fn a_gallery_install_brings_its_dependencies_and_pack_first(cx: &mut TestAppContext) {
    let entries: &[(&str, &[&str], &[&str])] = &[("a.root", &["a.dep"], &["a.member"]), ("a.dep", &["a.leaf"], &[]), ("a.member", &[], &[]), ("a.leaf", &[], &[])];
    let (fixture, workbench, cx) = workbench_on_gallery("gallery-dependencies", entries, cx);
    workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery("a.root".into(), None, false, None, cx)));
    cx.run_until_parked();
    for expected in ["a.dep", "a.leaf", "a.member", "a.root"] {
        let (Job::InstallGallery { gallery: extension, .. }, reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("gallery job") };
        assert_eq!(extension.id, expected);
        assert!(sent_jobs(&fixture.messages).is_empty());
        reply.send(Ok(Vec::new())).unwrap();
        cx.run_until_parked();
    }
}

/// Starts `workbench` with version 1.0.0 of the gallery extension `a.yaml` installed; the gallery has 2.0.0.
fn start_with_an_outdated_extension(fixture: &Fixture, workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) {
    let description = json!({ "name": "yaml", "publisher": "a", "version": "1.0.0", "uuid": "uuid-a.yaml" });
    let installed = exthost::scan::ScannedExtension { id: "a.yaml".into(), location: fixture.dir.clone(), description: description.into() };
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    workbench.update(cx, |workbench, cx| {
        workbench.extensions = vec![installed.clone()];
        workbench.set_installed_extensions(vec![installed], user, Vec::new(), cx);
    });
    cx.run_until_parked();
}

/// extensionsWorkbenchService.ts `eventuallyCheckForUpdates(true)` then `autoUpdateExtensions`: an outdated extension
/// updates after startup with no command from the user.
#[gpui::test]
fn an_outdated_extension_updates_by_itself_at_startup(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("auto-update-startup", &[("a.yaml", &[], &[])], cx);
    start_with_an_outdated_extension(&fixture, &workbench, cx);
    assert_eq!(sent_jobs(&fixture.messages), ["a.yaml"]);
}

/// extensionsWorkbenchService.ts `UpdatesCheckInterval`: a window left open checks again after 12 hours, and reads
/// `extensions.autoCheckUpdates` at that time.
#[gpui::test]
fn an_outdated_extension_updates_by_itself_at_the_next_interval(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("auto-update-interval", &[("a.yaml", &[], &[])], cx);
    let auto_check = |on: bool, cx: &mut VisualTestContext| {
        workbench.update(cx, |workbench, _| workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(on)), config::service::Target::User, None, &[]).unwrap());
    };
    auto_check(false, cx);
    start_with_an_outdated_extension(&fixture, &workbench, cx);
    assert_eq!(sent_jobs(&fixture.messages), Vec::<String>::new(), "the startup check is off");
    auto_check(true, cx);
    cx.executor().advance_clock(Duration::from_secs(12 * 60 * 60));
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), ["a.yaml"]);
}

/// extensionsActions.ts `InstallAnotherVersionAction`: a pre-release install picks from every compatible version, the
/// installed one marked current, and the picked version installs.
#[gpui::test]
fn install_specific_version_installs_the_picked_version(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("another-version", &[("a.yaml", &[], &[])], cx);
    let description = json!({ "name": "yaml", "publisher": "a", "version": "2.1.2026112008", "preRelease": true, "uuid": "uuid-a.yaml" });
    let installed = exthost::scan::ScannedExtension { id: "a.yaml".into(), location: fixture.dir.clone(), description: description.into() };
    workbench.update(cx, |workbench, _| {
        workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), "/nonexistent/User/keybindings.json".into());
        workbench.extensions = vec![installed.clone()];
        workbench.extensions_viewlet.installed = vec![installed];
    });
    let enabled = workbench.update_in(cx, |workbench, window, _| {
        let extension = workbench.find_extension("a.yaml").unwrap();
        let actions = workbench.manage_extension_actions(&extension, false, window);
        actions.into_iter().find_map(|action| match action {
            crate::menus::MenuAction::Command { id, enabled, .. } if id == "workbench.extensions.action.install.anotherVersion" => Some(enabled),
            _ => None,
        })
    });
    assert_eq!(enabled, Some(true));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.extensions.action.install.anotherVersion", vec![json!("a.yaml")], window, cx)));
    cx.run_until_parked();
    let picks = workbench.read_with(cx, |workbench, _| {
        let input = workbench.quick_inputs.current().expect("the version pick");
        let rows = input.order.iter().map(|row| (input.rows[*row].item.label.clone(), input.rows[*row].item.description.clone().unwrap_or_default()));
        (input.placeholder.clone().unwrap_or_default(), rows.collect::<Vec<_>>())
    });
    assert_eq!(picks.0, "Select Version to Install");
    let labels: Vec<&str> = picks.1.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["2.1.2026112008", "2.0.0"]);
    assert!(picks.1[0].1.ends_with(" (pre-release) (current)"), "{}", picks.1[0].1);
    assert!(!picks.1[1].1.contains('('), "{}", picks.1[1].1);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(sent_jobs(&fixture.messages), ["a.yaml"]);
}

/// extensionsWorkbenchService.ts `downloadVSIX` with `any`: every version of the gallery extension is offered, then the
/// folder to save the VSIX in is asked for.
#[gpui::test]
fn download_specific_version_picks_a_version_then_a_folder(cx: &mut TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_gallery("download-version", &[("a.yaml", &[], &[])], cx);
    workbench.update(cx, |workbench, _| workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), "/nonexistent/User/keybindings.json".into()));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.extensions.action.downloadSpecificVersion", vec![json!("a.yaml")], window, cx)));
    cx.run_until_parked();
    let picks = workbench.read_with(cx, |workbench, _| {
        let input = workbench.quick_inputs.current().expect("the version pick");
        let labels = input.order.iter().map(|row| input.rows[*row].item.label.clone());
        (input.placeholder.clone().unwrap_or_default(), labels.collect::<Vec<_>>())
    });
    assert_eq!(picks, ("Select Version to Download".to_string(), vec!["2.1.2026112008".to_string(), "2.0.0".to_string()]));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths(), "the folder dialog opens");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
}

/// The deltas sent to the host: the ids started and the ids stopped.
fn sent_deltas(messages: &Receiver<HostMessage>) -> Vec<(Vec<String>, Vec<String>)> {
    let mut deltas = Vec::new();
    for message in messages.try_iter() {
        if let Some((Job::Delta(to_add, to_remove), _)) = message.extensions {
            deltas.push((to_add.into_iter().map(|extension| extension.id).collect(), to_remove));
        }
    }
    deltas
}

/// extensionsWatcher.ts: an extension the CLI adds to the profile's extensions.json starts in the running window, one
/// it removes stops, and one that already runs makes no delta.
#[gpui::test]
fn extensions_installed_by_another_source_start_and_stop(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("extensions-watcher", &[], cx);
    let cli = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    workbench.update(cx, |workbench, _| workbench.extensions_viewlet.user = Some(cli.clone_for_profile()));
    let vsix = write_vsix(&fixture.dir, &[], &[]);
    let changed = vec![Change { path: cli.extensions_file.clone(), kind: ChangeType::Updated }];

    let installed = cli.install_vsix(&vsix).unwrap();
    workbench.update(cx, |workbench, cx| workbench.profile_extensions_changed(&changed, cx));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), [(vec!["a.root".to_owned()], Vec::new())]);

    workbench.update(cx, |workbench, cx| {
        workbench.extensions = vec![installed];
        drop(workbench.apply_profile_extensions(cx));
    });
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), []);

    cli.uninstall("a.root").unwrap();
    workbench.update(cx, |workbench, cx| workbench.profile_extensions_changed(&changed, cx));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), [(Vec::new(), vec!["a.root".to_owned()])]);
}

/// The stores follow `extensions.stores`: a duplicate entry is left out, an update found in a store that is no longer
/// enabled is dropped, and a store switched to `verify: "none"` says so.
#[gpui::test]
fn the_stores_follow_the_setting(cx: &mut TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_gallery("stores-setting", &[], cx);
    workbench.update(cx, |workbench, cx| {
        let ids = |workbench: &Workbench| workbench.stores.enabled().map(|store| store.id.clone()).collect::<Vec<_>>();
        workbench.stores = workbench.configured_stores();
        assert_eq!(ids(workbench), ["open-vsx", "zed-community"]);
        let update = GalleryExtension { id: "a.yaml".into(), store: "open-vsx".into(), ..GalleryExtension::default() };
        workbench.extensions_viewlet.gallery.insert(update.id.clone(), update);
        let stores = json!([
            { "id": "open-vsx", "enabled": false },
            { "id": "mirror", "type": "vscode", "url": "https://mirror.example" },
            { "id": "mirror", "type": "vscode", "url": "https://other.example" },
        ]);
        let before = workbench.model_creation_options();
        let change = workbench.settings.lock().unwrap().update_value(exthost::stores::SETTING, Some(&stores), config::service::Target::User, None, &[]).unwrap();
        workbench.configuration_changed(&change, before, cx);
        assert_eq!(ids(workbench), ["zed-community", "mirror"]);
        assert_eq!(workbench.stores.all().len(), 3);
        assert!(workbench.extensions_viewlet.gallery.is_empty());

        let before = workbench.model_creation_options();
        let stores = json!([{ "id": "open-vsx", "enabled": false }, { "id": "mirror", "type": "vscode", "url": "https://mirror.example", "verify": "none" }]);
        let change = workbench.settings.lock().unwrap().update_value(exthost::stores::SETTING, Some(&stores), config::service::Target::User, None, &[]).unwrap();
        workbench.configuration_changed(&change, before, cx);
        let messages: Vec<&str> = workbench.notifications.model.items.iter().map(|item| item.message.raw.as_str()).collect();
        assert_eq!(messages, ["The store 'mirror' no longer checks signatures: its extensions install without a signature check."]);
    });
}

#[gpui::test]
fn failed_install_uses_the_gallery_message_and_preserves_the_id(cx: &mut TestAppContext) {
    let _pack = crate::nls::test_pack::set(json!({
        "vs/workbench/contrib/extensions/browser/extensionsWorkbenchService": {
            "not found": "Nie znaleziono rozszerzenia {0}.",
            "not found version": "Brak wersji {1} rozszerzenia {0}."
        }
    }));
    let (_fixture, workbench, cx) = workbench_on_gallery("missing-install", &[], cx);
    for (version, expected) in [(None, "Nie znaleziono rozszerzenia test.missing."), (Some("1.2.3"), "Brak wersji 1.2.3 rozszerzenia test.missing.")] {
        workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery("test.missing".into(), version.map(str::to_owned), false, None, cx)));
        cx.run_until_parked();
        workbench.read_with(cx, |workbench, _| assert!(workbench.notifications.model.items.iter().any(|item| item.message.raw == expected)));
    }
}

#[gpui::test]
fn refresh_finds_a_local_changelog_with_the_gallery_offline(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("offline-changelog", &[], cx);
    let extensions = fixture.dir.join("extensions");
    let folder = extensions.join("fixture.cache-1.0.0");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("package.json"), r#"{"name":"cache","publisher":"fixture","version":"1.0.0","engines":{"vscode":"^1.90.0"}}"#).unwrap();
    std::fs::write(extensions.join("extensions.json"), r#"[{"identifier":{"id":"fixture.cache"},"version":"1.0.0","relativeLocation":"fixture.cache-1.0.0"}]"#).unwrap();
    let (other_group, other_model) = workbench.update_in(cx, |workbench, window, cx| {
        workbench.stores = exthost::stores::test_support::product_gallery(&exthost::stores::test_support::closed_url(), &crate::VERSION);
        workbench.extensions_viewlet.user = Some(UserExtensions::new(extensions, &crate::VERSION));
        workbench.extensions_viewlet.builtins = vec![exthost::scan::scan_extension(&Path::new(env!("VSCODE_SRC")).join("extensions/markdown-language-features"), true).unwrap()];
        assert!(workbench.rescan_installed_extensions());
        let neighbor = workbench.find_extension("vscode.markdown-language-features").unwrap();
        workbench.open_extension_editor(neighbor, false, window, cx);
        let other = (workbench.editors.id, workbench.editors.pane_editor().unwrap().model_id);
        drop(workbench.execute_command("workbench.action.newGroupRight", vec![], window, cx));
        assert_ne!(workbench.editors.id, other.0);
        let extension = workbench.find_extension("fixture.cache").unwrap();
        workbench.open_extension_editor(extension, false, window, cx);
        other
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-changelog-tab").is_none());
    std::fs::write(folder.join("CHANGELOG.md"), "# New history").unwrap();
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.execute_command("workbench.extensions.action.refreshExtension", vec![], window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-changelog-tab").is_some());
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.editors.group_active(other_group).map(|(pane, _)| pane.model_id), Some(other_model));
        assert_eq!(workbench.extension_editors.len(), 2, "refresh keeps the other group's README state");
    });
}

/// The Extensions view's installed Zed package names its languages by the window's ids: its "Shell Script" is
/// VS Code's `shellscript`, not Zed's `shell script`.
#[gpui::test]
fn the_installed_zed_package_s_languages_take_the_window_s_ids(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("zed-installed-ids", &[], cx);
    exthost::zed_manifest::test_support::write_package(&fixture.dir.join("extensions/zed.toml-1.1.0"));
    std::fs::write(fixture.dir.join("extensions/extensions.json"), r#"[{ "identifier": { "id": "zed.toml" }, "relativeLocation": "zed.toml-1.1.0", "version": "1.1.0" }]"#).unwrap();
    let shell = exthost::scan::scan_extension(&Path::new(env!("VSCODE_SRC")).join("extensions/shellscript"), true).unwrap();
    workbench.update(cx, |workbench, _| {
        let user = exthost::extension_management::UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
        workbench.extensions_viewlet.builtins = vec![shell];
        workbench.extensions_viewlet.user = Some(user);
        assert!(workbench.rescan_installed_extensions());
        let zed = workbench.extensions_viewlet.installed.iter().find(|extension| extension.id == "zed.toml").unwrap();
        let ids: Vec<&str> = zed.description["contributes"]["languages"].as_array().unwrap().iter().map(|language| language["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"shellscript") && !ids.contains(&"shell script"), "{ids:?}");
    });
}

/// A Zed package's settings and debuggers: a section of `<server>.*` settings per language server, a binary path
/// per debug adapter, a key another extension registered first stays that extension's; its debug adapters are
/// debug types with their schema for launch and attach.
#[test]
fn a_zed_package_s_settings_and_debuggers_register() {
    let folder = std::env::temp_dir().join(format!("zed-settings-{}", std::process::id()));
    exthost::zed_manifest::test_support::write_package(&folder);
    let zed = exthost::scan::scan_extension(&folder, false).unwrap();
    let first = json!({ "contributes": { "configuration": { "properties": { "taplo.settings": { "type": "object" } } } } });
    // Other windows report scan diagnostics under zed.toml in the process-wide message log.
    // Give this registration its own key so only its configuration diagnostics are observed.
    let registration = "zed.settings-test";
    let registry = Registry::with_extensions(&[("someone.taplo", &first), (registration, &zed.description)]);
    assert!(registry.property("taplo.binary.path").is_some_and(|property| property.schema["type"] == "string" && property.restricted));
    assert!(registry.property("rdbg.binary.path").is_some());
    let messages = crate::workbench::extension_features::extension_messages(registration, &registry);
    assert_eq!(messages, [(crate::notifications::Severity::Warning, "Cannot register 'taplo.settings'. This property is already registered.".to_owned())]);
    let debuggers = config::debuggers::debuggers(&[(zed.id.as_str(), &zed.description)]);
    assert_eq!(debuggers.iter().map(|debugger| (debugger.debug_type.as_str(), debugger.label())).collect::<Vec<_>>(), [("rdbg", "rdbg")]);
    assert_eq!(debuggers[0].contribution["configurationAttributes"]["attach"]["properties"]["script"]["type"], "string");
    std::fs::remove_dir_all(folder).unwrap();
}

/// A Zed package brings its languages, tree-sitter grammars, themes, icon themes and snippets when it starts and
/// takes them along when it stops, without a restart; an open document of its language takes its grammar, its
/// configuration and its outline.
#[gpui::test]
fn a_zed_package_s_contributions_come_and_go_with_it(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("zed-contributions", &[], cx);
    let folder = fixture.dir.join("extensions/zed.toml-1.1.0");
    exthost::zed_manifest::test_support::write_package(&folder);
    let zed = exthost::scan::scan_extension(&folder, false).unwrap();
    let file = fixture.dir.join("Cargo.toml");
    std::fs::write(&file, "[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1\"\n").unwrap();
    workbench.update(cx, |workbench, cx| workbench.set_running_extensions(vec![zed.clone()], cx));
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(file.clone(), true, window, cx));
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        let document = workbench.editors.active().unwrap().document();
        assert_eq!(document.language_id, "toml");
        assert!(document.tokens.is_tree_sitter());
        assert_eq!(workbench.languages.comments("toml").line, Some("#"));
        assert_eq!(workbench.color_themes.iter().map(|theme| theme.label.as_str()).collect::<Vec<_>>(), ["Fam Dark", "Fam Light"]);
        assert_eq!(crate::file_icons::file_icon_themes(&workbench.extensions).into_iter().map(|theme| theme.id).collect::<Vec<_>>(), ["Icons"]);
        assert_eq!(workbench.extensions[0].description["contributes"]["snippets"][0]["zedGlobal"], true);
    });
    let uri = json!({ "scheme": "file", "path": file.to_string_lossy() });
    let symbols = workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("_executeDocumentSymbolProvider", vec![uri], window, cx));
    cx.run_until_parked();
    let crate::commands::Outcome::Pending(symbols) = symbols else { panic!("the outline is computed") };
    let symbols = futures::executor::block_on(symbols).unwrap().unwrap();
    let names = |symbols: &serde_json::Value| symbols.as_array().unwrap().iter().map(|symbol| symbol["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(&symbols), ["package", "dependencies"]);
    assert_eq!(names(&symbols[1]["children"]), ["serde"]);

    workbench.update(cx, |workbench, cx| workbench.set_running_extensions(Vec::new(), cx));
    cx.run_until_parked();
    workbench.read_with(cx, |workbench, _| {
        assert!(!workbench.editors.active().unwrap().document().tokens.is_tree_sitter());
        assert!(workbench.color_themes.is_empty());
        assert!(!workbench.languages.is_registered("toml"));
        assert!(!workbench.has_document_symbol_provider(workbench.editors.active().unwrap().model_id));
    });
}

/// `onDidChangeAllowedExtensionsConfigValue` in a running window: an extension the new `extensions.allowed` leaves out
/// stops and cannot be enabled, a VSIX and a gallery install of it are refused with upstream's message, its Install
/// button is disabled; once the list names it, it starts again.
#[gpui::test]
fn the_allowed_list_follows_the_setting_in_a_running_window(cx: &mut TestAppContext) {
    use crate::extension_enablement::EnablementState;
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-setting", &[("b.yaml", &[], &[]), ("c.tool", &[], &[])], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    let vsix = write_vsix(&fixture.dir, &[], &[]);
    let installed = user.install_vsix(&vsix).unwrap();
    let state = |workbench: &Workbench| workbench.find_extension("a.root").unwrap().enablement;
    workbench.update(cx, |workbench, cx| {
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        workbench.stores = workbench.stores.clone().with_allowed(workbench.extensions_viewlet.allowed.clone());
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        workbench.extensions = vec![installed.clone()];
        assert_eq!(state(workbench), EnablementState::EnabledGlobally);
        set_allowed(workbench, json!({ "b": "stable" }), cx);
        assert_eq!(state(workbench), EnablementState::DisabledByAllowlist);
        assert!(!workbench.can_change_enablement("a.root"));
    });
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), [(Vec::new(), vec!["a.root".to_owned()])], "the extension the list leaves out stops");

    workbench.update(cx, |workbench, cx| {
        workbench.extensions.clear();
        // The window's installs and its store lookups ask the same list.
        let refused = workbench.extensions_viewlet.user.as_ref().unwrap().install_vsix(&vsix).unwrap_err();
        assert!(refused.to_string().starts_with("This extension cannot be installed because it is not in the [allowed list]("), "{refused:#}");
        assert!(workbench.stores.installable_extension("a.root", None, false, None).is_err());
        let offered = workbench.stores.installable_extension("b.yaml", None, true, None).unwrap();
        assert!(!offered.is_pre_release_version, "\"stable\" offers the release under a pre-release");

        drop(workbench.install_from_gallery("c.tool".into(), None, false, None, cx));
    });
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| {
        let messages: Vec<&str> = workbench.notifications.model.items.iter().map(|item| item.message.raw.as_str()).collect();
        assert!(messages.iter().any(|message| message.starts_with("This extension cannot be installed because it is not in the [allowed list](command:workbench.action.openSettings?")), "{messages:?}");
        let _ = sent_deltas(&fixture.messages);
        set_allowed(workbench, json!({ "b": "stable", "A.Root": ["1.0.0"] }), cx);
        assert_eq!(state(workbench), EnablementState::EnabledGlobally);
    });
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), [(vec!["a.root".to_owned()], Vec::new())], "the extension the list names again starts");
}

fn set_allowed(workbench: &mut Workbench, value: serde_json::Value, cx: &mut gpui::Context<Workbench>) {
    let before = workbench.model_creation_options();
    let change = workbench.settings.lock().unwrap().update_value(exthost::allowed_extensions::SETTING, Some(&value), config::service::Target::User, None, &[]).unwrap();
    workbench.configuration_changed(&change, before, cx);
}

#[gpui::test]
fn allowed_changes_disable_user_packages_regardless_of_manifest_flags(cx: &mut TestAppContext) {
    use crate::extension_enablement::EnablementState;
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-package-flags", &[], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    let ids = ["p.builtin", "p.dev", "p.plain"];
    for name in ["builtin", "dev", "plain"] {
        let mut manifest = json!({"name":name,"publisher":"p","version":"1.0.0","engines":{"vscode":"*"}});
        if name == "builtin" {
            manifest["__metadata"] = json!({"isBuiltin":true});
        } else if name == "dev" {
            manifest["isUnderDevelopment"] = json!(true);
        }
        let path = fixture.dir.join(format!("{name}.vsix"));
        std::fs::write(&path, exthost::zip::write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
        user.install_vsix(&path).unwrap();
    }
    workbench.update(cx, |workbench, cx| {
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        let running = user.scan().unwrap();
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        workbench.extensions = running;
        set_allowed(workbench, json!({"p":false}), cx);
        for id in ids {
            assert_eq!(workbench.find_extension(id).unwrap().enablement, EnablementState::DisabledByAllowlist);
        }
    });
    cx.run_until_parked();
    let mut removed: Vec<_> = sent_deltas(&fixture.messages).into_iter().flat_map(|(_, removed)| removed).collect();
    removed.sort();
    assert_eq!(removed, ids);
}

#[gpui::test]
fn allowed_changes_respect_restricted_mode(cx: &mut TestAppContext) {
    use crate::workspace_trust::{Startup, WorkspaceTrust};
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-restricted", &[], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    for (name, supported) in [("restricted", false), ("safe", true)] {
        let manifest = json!({"name": name, "publisher": "p", "version": "1.0.0", "engines": {"vscode": "^1.80.0"}, "main": "./main.js",
            "capabilities": {"untrustedWorkspaces": {"supported": supported}}});
        let vsix = fixture.dir.join(format!("{name}.vsix"));
        std::fs::write(&vsix, exthost::zip::write_stored(&[("extension/package.json", manifest.to_string().as_bytes()), ("extension/main.js", b"")])).unwrap();
        user.install_vsix(&vsix).unwrap();
    }
    workbench.update(cx, |workbench, cx| {
        workbench.workspace_trust = WorkspaceTrust::new(Arc::new(Mutex::new(storage::Storage::in_memory())), Startup {
            enabled: true, workspace: None, empty_window_trusted: false, workspace_storage: &mut workbench.workspace_storage.lock().unwrap(), user_data: &fixture.dir,
        });
        assert!(!workbench.workspace_trust.is_trusted());
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        set_allowed(workbench, json!({"p": false}), cx);
        set_allowed(workbench, json!({"p": true}), cx);
    });
    cx.run_until_parked();
    assert_eq!(sent_deltas(&fixture.messages), [(vec!["p.safe".to_owned()], Vec::new())]);
}

#[gpui::test]
fn reallowed_while_removal_is_pending(cx: &mut TestAppContext) {
    reallow_during_removal(cx, false);
}

#[gpui::test]
fn reallowed_after_a_failed_removal_reply(cx: &mut TestAppContext) {
    reallow_during_removal(cx, true);
}

fn reallow_during_removal(cx: &mut TestAppContext, failed: bool) {
    let name = if failed { "allowed-removal-error" } else { "allowed-in-flight" };
    let (fixture, workbench, cx) = workbench_on_gallery(name, &[], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    let installed = user.install_vsix(&write_vsix(&fixture.dir, &[], &[])).unwrap();
    let outcome = workbench.update(cx, |workbench, cx| {
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        workbench.extensions = vec![installed.clone()];
        let outcome = if failed {
            workbench.extensions_viewlet.set_allowed(Some(&json!({"a": false})));
            Some(workbench.run_enablement_delta(Vec::new(), vec!["a.root".into()], cx))
        } else {
            set_allowed(workbench, json!({"a": false}), cx);
            None
        };
        set_allowed(workbench, json!("*"), cx);
        outcome
    });
    cx.run_until_parked();
    let (Job::Delta(add, remove), reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("removal") };
    assert!(add.is_empty());
    assert_eq!(remove, ["a.root"]);
    assert!(sent_deltas(&fixture.messages).is_empty());
    let reply = if failed {
        reply.send(Err("removal timed out".into())).unwrap();
        cx.run_until_parked();
        let (Job::Delta(add, remove), sync) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("sync") };
        assert!(add.is_empty() && remove.is_empty());
        sync
    } else {
        reply
    };
    reply.send(Ok(Vec::new())).unwrap();
    cx.run_until_parked();
    let (Job::Delta(add, remove), reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("addition") };
    assert_eq!(add.len(), 1);
    assert_eq!(add[0].id, installed.id);
    assert!(remove.is_empty());
    reply.send(Ok(add)).unwrap();
    cx.run_until_parked();
    if let Some(outcome) = outcome {
        let crate::commands::Outcome::Pending(mut reply) = outcome else { panic!("pending removal") };
        assert_eq!(reply.try_recv().unwrap().unwrap().unwrap_err()["message"], "removal timed out");
    }
    assert!(workbench.read_with(cx, |workbench, _| workbench.find_extension("a.root").unwrap().running));
    assert!(sent_deltas(&fixture.messages).is_empty());
}

#[gpui::test]
fn withdrawn_allowed_waiver_requires_consent_and_failure_saves_no_trust(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-waiver", &[("b.tool", &[], &[])], cx);
    let package = workbench.update(cx, |workbench, cx| {
        let package = workbench.stores.installable_extension("b.tool", None, false, None).unwrap();
        workbench.extensions_viewlet.set_allowed(Some(&json!({"b": true})));
        assert!(workbench.check_trusted_publishers(std::slice::from_ref(&package), Vec::new(), &[], cx).unwrap().is_none());
        workbench.extensions_viewlet.set_allowed(Some(&json!("*")));
        workbench.skip_dialogs = false;
        package
    });
    let key = package.publisher_trust_key();
    for (button, success) in [(2, false), (0, false), (0, true)] {
        workbench.update(cx, |workbench, cx| {
            drop(workbench.dispatch_gallery(vec![package.clone()], vec![fixture.dir.join("tool")], Vec::new(), cx));
        });
        cx.run_until_parked();
        assert!(sent_jobs(&fixture.messages).is_empty(), "wait for renewed consent");
        workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(button, cx));
        cx.run_until_parked();
        assert!(!workbench.read_with(cx, |workbench, _| workbench.user_trusted_publishers().contains(&key)));
        if button == 2 {
            assert!(sent_jobs(&fixture.messages).is_empty());
            continue;
        }
        let (_, reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap();
        reply.send(if success { Ok(Vec::new()) } else { Err("install refused".into()) }).unwrap();
        cx.run_until_parked();
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.user_trusted_publishers().contains(&key)), success);
    }
}

#[gpui::test]
fn required_dependency_refused_by_allowed_list_stops_root(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-required", &[("a.root", &["a.dep"], &[]), ("a.dep", &[], &[])], cx);
    workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery("a.root".into(), None, false, None, cx)));
    cx.run_until_parked();
    let (Job::InstallGallery { path, gallery: dependency, .. }, reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("dependency") };
    assert_eq!(dependency.id, "a.dep");
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    user.allowed.set(Some(&json!({"a.root": true})));
    let manifest = json!({"name": "dep", "publisher": "a", "version": dependency.version, "engines": {"vscode":"*"}});
    std::fs::write(&path, exthost::zip::write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
    let error = user.install_gallery(&path, &dependency).unwrap_err().to_string();
    assert!(error.contains("allowed list"), "{error}");
    reply.send(Err(error)).unwrap();
    cx.run_until_parked();
    assert!(sent_jobs(&fixture.messages).is_empty());
    assert!(user.scan().unwrap().is_empty());
}

#[gpui::test]
fn allowed_changes_refresh_cached_install_buttons(cx: &mut TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_gallery("allowed-buttons", &[("a.other", &[], &[]), ("b.yaml", &[], &[])], cx);
    workbench.update_in(cx, |workbench, window, cx| workbench.search_extensions("@id:a.other @id:b.yaml", window, cx));
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| {
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        set_allowed(workbench, json!({"b": "stable"}), cx);
        let rows = &workbench.extensions_viewlet.panes[0].extensions;
        let row = |id: &str| rows.iter().find(|item| item.identifier().id == id).unwrap();
        assert_eq!(row("a.other").not_allowed_reason.as_deref(), Some("This extension cannot be installed because it is not in the allowed list"));
        assert_eq!(row("a.other").install_allowed, (false, false));
        assert_eq!(row("b.yaml").install_allowed, (true, false));
        let buttons = workbench.extension_buttons(row("a.other"), false);
        assert!(buttons[0].command.is_empty() && buttons[0].dropdown.is_empty());
        let buttons = workbench.extension_buttons(row("b.yaml"), false);
        assert_eq!(buttons[0].command, "extensions.install");
        assert!(buttons[0].dropdown.is_empty());
        set_allowed(workbench, json!("*"), cx);
        assert!(workbench.extensions_viewlet.panes[0].extensions.iter().all(|row| row.install_allowed == (true, true)));
    });
}

#[gpui::test]
fn disallowed_root_stops_dispatch_before_dependencies(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-root", &[("a.root", &["a.dep"], &[]), ("a.dep", &[], &[])], cx);
    workbench.update(cx, |workbench, cx| {
        let selection = ["a.dep", "a.root"].map(|id| workbench.stores.installable_extension(id, None, false, None).unwrap());
        workbench.extensions_viewlet.set_allowed(Some(&json!({"a.dep": true})));
        drop(workbench.dispatch_gallery(selection.into(), vec![fixture.dir.join("dep"), fixture.dir.join("root")], Vec::new(), cx));
    });
    cx.run_until_parked();
    assert!(sent_jobs(&fixture.messages).is_empty());
    assert!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().any(|item| item.message.raw.contains("allowed list"))));
}

#[gpui::test]
fn admission_refusal_stops_only_required_gallery_dependencies(cx: &mut TestAppContext) {
    for required in [true, false] {
        let member = &["b.member"][..];
        let (dependencies, pack) = if required { (member, &[][..]) } else { (&[][..], member) };
        let (fixture, workbench, cx) = workbench_on_gallery(if required { "required-refusal" } else { "pack-refusal" }, &[("b.member", &[], &[]), ("a.root", dependencies, pack)], cx);
        workbench.update(cx, |workbench, cx| {
            let selection = ["b.member", "a.root"].map(|id| workbench.stores.installable_extension(id, None, false, None).unwrap());
            workbench.extensions_viewlet.set_allowed(Some(&json!({"a": true, "b": true})));
            drop(workbench.dispatch_gallery(selection.into(), vec![fixture.dir.join("member"), fixture.dir.join("root")], Vec::new(), cx));
        });
        cx.run_until_parked();
        let (Job::InstallGallery { gallery, .. }, reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("member") };
        assert_eq!(gallery.id, "b.member");
        let allowed = exthost::allowed_extensions::AllowedExtensions::default();
        allowed.set(Some(&json!({"b.member": false})));
        let error = exthost::stores::vscode::InstallError::NotAllowed(allowed.gallery(&gallery).unwrap_err());
        reply.send(Err(error.to_string())).unwrap();
        cx.run_until_parked();
        assert_eq!(sent_jobs(&fixture.messages), if required { vec![] } else { vec!["a.root"] });
    }
}

#[gpui::test]
fn gallery_dispatch_stops_when_the_host_changes(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("changed-host", &[("b.dep", &[], &[]), ("a.root", &["b.dep"], &[])], cx);
    workbench.update(cx, |workbench, cx| {
        let selection = ["b.dep", "a.root"].map(|id| workbench.stores.installable_extension(id, None, false, None).unwrap());
        workbench.extensions_viewlet.set_allowed(Some(&json!({"a": true, "b": true})));
        drop(workbench.dispatch_gallery(selection.into(), vec![fixture.dir.join("dep"), fixture.dir.join("root")], Vec::new(), cx));
    });
    cx.run_until_parked();
    let (Job::InstallGallery { gallery, waived_by_list, .. }, reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("dependency") };
    assert_eq!(gallery.id, "b.dep");
    assert!(waived_by_list);
    reply.send(Ok(Vec::new())).unwrap();
    workbench.update(cx, |workbench, cx| workbench.extension_host_started(cx));
    cx.run_until_parked();
    assert!(sent_jobs(&fixture.messages).is_empty());
    assert!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().any(|item| item.message.raw.contains("host changed"))));
}

#[gpui::test]
fn denied_while_addition_is_pending_removes_only_once(cx: &mut TestAppContext) {
    pending_addition_removal(cx, false);
}

#[gpui::test]
fn reallowed_during_compensating_removal_starts_again(cx: &mut TestAppContext) {
    pending_addition_removal(cx, true);
}

fn pending_addition_removal(cx: &mut TestAppContext, reallow: bool) {
    let name = if reallow { "allowed-compensation" } else { "allowed-add-reply" };
    let (fixture, workbench, cx) = workbench_on_gallery(name, &[], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    user.install_vsix(&write_vsix(&fixture.dir, &[], &[])).unwrap();
    workbench.update(cx, |workbench, cx| {
        workbench.settings.lock().unwrap().update_value("extensions.autoCheckUpdates", Some(&json!(false)), config::service::Target::User, None, &[]).unwrap();
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        set_allowed(workbench, json!({"a": false}), cx);
        set_allowed(workbench, json!("*"), cx);
    });
    cx.run_until_parked();
    let (Job::Delta(add, _), reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("addition") };
    assert_eq!(add[0].id, "a.root");
    workbench.update(cx, |workbench, cx| set_allowed(workbench, json!({"a": false}), cx));
    assert!(sent_deltas(&fixture.messages).is_empty());
    reply.send(Ok(add.clone())).unwrap();
    cx.run_until_parked();
    let (Job::Delta(start, stop), reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("removal") };
    assert!(start.is_empty());
    assert_eq!(stop, ["a.root"]);
    if reallow {
        workbench.update(cx, |workbench, cx| set_allowed(workbench, json!("*"), cx));
        assert!(sent_deltas(&fixture.messages).is_empty());
        reply.send(Ok(Vec::new())).unwrap();
        cx.run_until_parked();
        assert_eq!(sent_deltas(&fixture.messages), [(vec!["a.root".to_owned()], Vec::new())]);
        return;
    }
    reply.send(Ok(add)).unwrap();
    cx.run_until_parked();
    assert!(sent_deltas(&fixture.messages).is_empty(), "already activated, waiting for restart");
}

#[gpui::test]
fn bulk_enablement_skips_disallowed_extensions(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-bulk", &[], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    let root = user.install_vsix(&write_vsix(&fixture.dir, &[], &[])).unwrap();
    let path = fixture.dir.join("blocked.vsix");
    let manifest = json!({"name":"blocked","publisher":"b","version":"1.0.0","engines":{"vscode":"*"}});
    std::fs::write(&path, exthost::zip::write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
    user.install_vsix(&path).unwrap();
    workbench.update(cx, |workbench, cx| {
        workbench.set_installed_extensions(Vec::new(), user, Vec::new(), cx);
        workbench.extensions = vec![root];
        workbench.extensions_viewlet.set_allowed(Some(&json!({"a": true})));
    });
    for (command, enable) in [("workbench.extensions.action.disableAll", false), ("workbench.extensions.action.enableAll", true)] {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(command, Vec::new(), window, cx)));
        cx.run_until_parked();
        let (Job::Delta(add, remove), reply) = fixture.messages.try_iter().find_map(|message| message.extensions).unwrap() else { panic!("bulk delta") };
        if enable {
            assert_eq!(add.iter().map(|local| local.id.as_str()).collect::<Vec<_>>(), ["a.root"]);
            assert!(remove.is_empty());
        } else {
            assert!(add.is_empty());
            assert_eq!(remove, ["a.root"]);
        }
        reply.send(Ok(add)).unwrap();
        cx.run_until_parked();
        workbench.read_with(cx, |workbench, _| {
            assert_eq!(workbench.find_extension("a.root").unwrap().running, enable);
            assert_eq!(workbench.find_extension("b.blocked").unwrap().enablement, crate::extension_enablement::EnablementState::DisabledByAllowlist);
            assert!(workbench.notifications.model.items.is_empty());
        });
    }
}

#[gpui::test]
fn allowed_status_in_the_list_and_editor_tracks_installation(cx: &mut TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_gallery("allowed-status", &[("a.root", &[], &[])], cx);
    let user = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(700.)));
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.set_installed_extensions(Vec::new(), user.clone_for_profile(), Vec::new(), cx);
        workbench.update_setting("extensions.autoUpdate", json!("off"));
        workbench.search_extensions("@id:a.root", window, cx);
    });
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.extensions_viewlet.set_allowed(Some(&json!({"a.root": ["2.0.0"]})));
        workbench.refresh_extensions_views(cx);
        workbench.open_extension_editor(workbench.extensions_viewlet.panes[0].extensions[0].clone(), false, window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-auto-update").is_none());
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.extensions_viewlet.panes[0].extensions[0].install_allowed.0);
        workbench.extensions_viewlet.set_allowed(Some(&json!({"b": true})));
        workbench.refresh_extensions_views(cx);
    });
    for action in ["cannot be installed", "is disabled"] {
        cx.run_until_parked();
        assert!(cx.debug_bounds("extension-policy-status").is_some());
        assert!(cx.debug_bounds("extension-auto-update").is_none());
        assert!(cx.debug_bounds("extension-row-policy").is_some());
        workbench.read_with(cx, |workbench, _| {
            let row = &workbench.extensions_viewlet.panes[0].extensions[0];
            assert_eq!(row.not_allowed_reason.as_deref().unwrap(), format!("This extension {action} because it is not in the allowed list"));
        });
        if action == "cannot be installed" {
            let installer = UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
            installer.install_vsix(&write_vsix(&fixture.dir, &[], &[])).unwrap();
            workbench.update(cx, |workbench, cx| workbench.refresh_extensions_views(cx));
        }
    }
    workbench.update(cx, |workbench, cx| {
        workbench.extensions_viewlet.set_allowed(None);
        workbench.refresh_extensions_views(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-policy-status").is_none());
    assert!(cx.debug_bounds("extension-auto-update").is_some());
}

/// The reasons only the port has: a store that is off, removed, missing or changed.
#[test]
fn a_store_that_cannot_install_is_named_in_the_display_language() {
    use exthost::stores::vscode::InstallError;
    let _pack = crate::nls::test_pack::set(crate::nls::test_pack::gaps("de"));
    let (id, store) = ("a.b".to_owned(), "Meins".to_owned());
    for (error, message) in [
        (InstallError::StoreDisabled(id.clone(), store.clone()), "Die Erweiterung „a.b“ kann nicht installiert werden, weil ihr Store „Meins“ deaktiviert ist."),
        (InstallError::StoreRemoved(id.clone(), store), "Die Erweiterung „a.b“ kann nicht installiert werden, weil ihr Store „Meins“ entfernt wurde."),
        (InstallError::NoStore(id.clone()), "Die Erweiterung „a.b“ kann nicht installiert werden, weil kein Erweiterungsstore aktiviert ist. Aktivieren Sie einen unter „Erweiterungen: Stores verwalten...“"),
        (InstallError::SourceChanged(id.clone()), "Die Quelle von „a.b“ hat sich geändert oder wurde deaktiviert."),
    ] {
        assert_eq!(super::install_error(&error.into()), message);
    }
    // The error itself stays English, for a caller without the pack.
    assert_eq!(InstallError::NotFound(id, None).to_string(), "The extension 'a.b' cannot be installed because it was not found.");
}
