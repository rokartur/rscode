use exthost::stores::test_support::{gallery_entry, serve_gallery, serve_zed, zed_package, zed_row};
use exthost::stores::{SETTING, Store, StoreKind, Stores};
use serde_json::json;

use super::{AddStore, MANAGE_STORES, SEARCH_BY_STORE};
use crate::quick_input::Event;
use crate::workbench::Workbench;

fn stores() -> Stores {
    let store = |name: &str, url: &str| Store { enabled: true, kind: StoreKind::VsCode, name: name.into(), url: url.into() };
    Stores::new(vec![store("Open VSX", "https://open-vsx.org/vscode/gallery"), store("example.com", "https://example.com/")], &crate::VERSION)
}

#[test]
fn a_store_url_is_https_or_loopback_http_and_no_store_has() {
    let stores = stores();
    assert_eq!(super::store_url_error(&stores, "http://example.org").as_deref(), Some("Type an https URL."));
    assert_eq!(super::store_url_error(&stores, "http://127.0.0.1:8080/registry"), None);
    assert_eq!(super::store_url_error(&stores, "http://localhost:8080"), None);
    assert_eq!(super::store_url_error(&stores, "example.org").as_deref(), Some("Type an https URL."));
    assert_eq!(super::store_url_error(&stores, "https://open-vsx.org/vscode/gallery/").as_deref(), Some("The store 'Open VSX' has this URL."));
    assert_eq!(super::store_url_error(&stores, "https://example.org/registry"), None);
}

#[test]
fn a_store_name_defaults_to_the_host_and_is_unique() {
    let stores = stores();
    assert_eq!(super::unique_store_name(&stores, "https://registry.example.org/api"), "registry.example.org");
    assert_eq!(super::unique_store_name(&stores, "https://example.com:8080/other"), "example.com (2)");
    assert_eq!(super::store_name_error(&stores, "open vsx").as_deref(), Some("A store named 'Open VSX' exists."));
    assert_eq!(super::store_name_error(&stores, "").as_deref(), Some("Type a name for the store."));
    assert_eq!(super::store_name_error(&stores, "Mine"), None);
}

struct Fixture {
    dir: std::path::PathBuf,
    messages: std::sync::mpsc::Receiver<crate::host_sync::HostMessage>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A workbench whose `extensions.stores` are `stores`, with custom dialogs and the side bar showing; the host is a
/// channel.
fn workbench_on_stores<'a>(name: &str, stores: serde_json::Value, cx: &'a mut gpui::TestAppContext) -> (Fixture, gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext) {
    let dir = std::env::temp_dir().join(format!("code-gpui-stores-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let user = dir.join("data/User");
    std::fs::create_dir_all(&user).unwrap();
    let settings = json!({ "extensions.stores": stores, "extensions.verifySignature": false, "window.dialogStyle": "custom" });
    std::fs::write(user.join("settings.json"), settings.to_string()).unwrap();
    let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), user, None)));
    let (sender, messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| {
        let mut workbench = Workbench::new(theme, app_root, None, crate::languages::Languages::new(&[]), settings, crate::host_sync::HostSync::new(sender), cx);
        workbench.set_part_hidden(crate::workbench::layout::Part::SideBar, false, cx);
        workbench
    });
    (Fixture { dir, messages }, workbench, cx)
}

fn search(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext, value: &str) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.extensions.search", vec![json!(value)], window, cx)));
    cx.run_until_parked();
}

/// The first view's rows: id and footer.
fn rows(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> Vec<(String, String)> {
    workbench.read_with(cx, |workbench, _| workbench.extensions_viewlet.panes[0].extensions.iter().map(|extension| (extension.identifier().id, super::super::extensions_list_view::row_publisher(extension))).collect())
}

fn stores_setting(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> serde_json::Value {
    workbench.read_with(cx, |workbench, _| workbench.setting(SETTING))
}

fn gallery() -> String {
    serve_gallery(vec![("redhat.toml".into(), gallery_entry("redhat.toml", &[], &[]))])
}

fn zed() -> String {
    let rows = vec![zed_row("toml", "1.0.0", &["grammars", "slash-commands"], Some("0.7.0"))];
    serve_zed(rows, vec![(("toml".into(), "1.0.0".into()), zed_package("toml", "1.0.0"))]).0
}

fn both(gallery: String, zed: String) -> serde_json::Value {
    json!([{ "name": "Open VSX", "type": "vscode", "url": gallery }, { "name": "Zed Extensions", "type": "zed", "url": zed }])
}

/// A search lists every enabled store's results in one view, each row naming its store; `@store:` and Filter > Store
/// narrow it to one store.
#[gpui::test]
fn a_search_merges_the_stores_and_each_row_names_its_store(cx: &mut gpui::TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_stores("merge", both(gallery(), zed()), cx);
    search(&workbench, cx, "toml");
    assert_eq!(rows(&workbench, cx), [("redhat.toml".to_owned(), "Red Hat · Open VSX".to_owned()), ("zed.toml".to_owned(), "zed-extensions · Zed Extensions".to_owned())]);
    let zed_row = workbench.read_with(cx, |workbench, _| workbench.extensions_viewlet.panes[0].extensions[1].gallery.clone().unwrap());
    assert_eq!((zed_row.install_count, zed_row.rating_count, zed_row.icon.is_none()), (10., 0., true), "a download count, no rating, the default icon");
    search(&workbench, cx, "@store:\"Zed Extensions\" toml");
    assert_eq!(rows(&workbench, cx).len(), 1);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(&format!("{SEARCH_BY_STORE}Open VSX"), Vec::new(), window, cx)));
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.extensions_viewlet.search.value.clone()), "@store:\"Open VSX\"");
}

/// A store that does not answer gets its error row and the others still list; Retry asks that store alone again.
#[gpui::test]
fn an_unreachable_store_has_an_error_row_and_retry_asks_it_again(cx: &mut gpui::TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_stores("retry", both(exthost::stores::test_support::closed_url(), zed()), cx);
    search(&workbench, cx, "toml");
    let failed = |workbench: &Workbench| workbench.extensions_viewlet.panes[0].stores.iter().filter(|paging| paging.error.is_some()).map(|paging| paging.store.clone()).collect::<Vec<_>>();
    assert_eq!(workbench.read_with(cx, |workbench, _| (failed(workbench), workbench.extensions_viewlet.panes[0].message.clone())), (vec!["Open VSX".to_owned()], None));
    assert_eq!(rows(&workbench, cx).len(), 1);
    let url = gallery();
    workbench.update(cx, |workbench, cx| {
        let mut stores = workbench.stores.all().to_vec();
        stores[0].url = url;
        workbench.stores = Stores::new(stores, &crate::VERSION);
        workbench.retry_store(0, "Open VSX", cx);
    });
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| failed(workbench).is_empty()));
    assert_eq!(rows(&workbench, cx).iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["zed.toml", "redhat.toml"]);
}

/// With every store disabled a search says so and offers Manage Stores; an `@store:` of a disabled store finds nothing.
#[gpui::test]
fn no_enabled_store_offers_manage_stores(cx: &mut gpui::TestAppContext) {
    let stores = json!([{ "enabled": false, "name": "Open VSX", "type": "vscode", "url": gallery() }]);
    let (_fixture, workbench, cx) = workbench_on_stores("none", stores, cx);
    let message = |workbench: &Workbench| (workbench.extensions_viewlet.panes[0].no_stores, workbench.extensions_viewlet.panes[0].message.as_ref().map(|(_, message)| message.clone()));
    search(&workbench, cx, "toml");
    assert_eq!(workbench.read_with(cx, |workbench, _| message(workbench)), (true, Some(super::super::extensions_view::NO_STORES.to_owned())));
    search(&workbench, cx, "@store:\"Open VSX\" toml");
    assert_eq!(workbench.read_with(cx, |workbench, _| message(workbench)), (false, Some("No extensions found.".to_owned())));
}

/// Manage Stores lists every store, checked while enabled; accepting writes `enabled`, and the shown views query the
/// stores again.
#[gpui::test]
fn manage_stores_enables_the_checked_stores_and_the_views_follow(cx: &mut gpui::TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_stores("toggle", both(gallery(), zed()), cx);
    search(&workbench, cx, "toml");
    assert_eq!(rows(&workbench, cx).len(), 2);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(MANAGE_STORES, Vec::new(), window, cx)));
    cx.run_until_parked();
    let shown = workbench.read_with(cx, |workbench, _| {
        let input = workbench.quick_inputs.current().expect("the pick");
        let rows: Vec<_> = input.order.iter().map(|row| (input.rows[*row].item.label.clone(), input.rows[*row].item.description.clone().unwrap_or_default())).collect();
        (input.title.clone(), input.custom_label.clone(), input.selected_handles(), rows.into_iter().map(|(label, _)| label).collect::<Vec<_>>())
    });
    assert_eq!(shown, (Some("Manage Stores".into()), Some("Add Store...".into()), vec![0, 1], vec!["Open VSX".to_owned(), "Zed Extensions".to_owned()]));
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.with_current_quick_input(window, cx, |input| {
            input.set_selected_items(&[0]);
            input.accept_from_ui();
        }))
    });
    cx.run_until_parked();
    assert_eq!(stores_setting(&workbench, cx)[1]["enabled"], json!(false));
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.stores.enabled().count()), 1);
    assert_eq!(rows(&workbench, cx), [("redhat.toml".to_owned(), "Red Hat · Open VSX".to_owned())]);
}

/// Remove Store of a store extensions were installed from says they stay installed and won't update, then drops it.
#[gpui::test]
fn removing_a_store_with_installed_extensions_asks_first(cx: &mut gpui::TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_stores("remove", both(gallery(), zed()), cx);
    let installed = exthost::scan::ScannedExtension { id: "zed.toml".into(), location: fixture.dir.clone(), description: json!({ "name": "toml", "publisher": "zed", "version": "1.0.0", "store": "Zed Extensions" }).into() };
    workbench.update(cx, |workbench, _| workbench.extensions = vec![installed]);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(MANAGE_STORES, Vec::new(), window, cx)));
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.with_current_quick_input(window, cx, |input| input.events.push(Event::TriggerItemButton(1, 0, None)))));
    cx.run_until_parked();
    let dialog = workbench.update(cx, |workbench, cx| {
        let shown = workbench.dialogs.first().map(|shown| (shown.dialog.message.clone(), shown.dialog.detail.clone())).expect("the dialog");
        workbench.close_custom_dialog(0, cx);
        shown
    });
    assert_eq!(dialog, ("Remove the store 'Zed Extensions'?".into(), Some("1 extension installed from it stays installed and won't update.".into())));
    cx.run_until_parked();
    assert_eq!(stores_setting(&workbench, cx).as_array().unwrap().iter().map(|store| store["name"].clone()).collect::<Vec<_>>(), [json!("Open VSX")]);
}

/// Add Store... asks an https URL, probes which protocol answers it, proposes the host as the name and confirms before
/// the store joins the setting.
#[gpui::test]
fn add_store_probes_names_and_confirms(cx: &mut gpui::TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_stores("add", json!([]), cx);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(MANAGE_STORES, Vec::new(), window, cx)));
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.with_current_quick_input(window, cx, |input| input.events.push(Event::Custom))));
    cx.run_until_parked();
    let validation = |workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.quick_inputs.current().and_then(|input| input.validation_message.clone()));
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.with_current_quick_input(window, cx, |input| input.set_value("http://example.org".into()))));
    assert_eq!(validation(&workbench, cx).as_deref(), Some("Type an https URL."));
    let (zed, _) = serve_zed(Vec::new(), Vec::new());
    workbench.update_in(cx, |workbench, window, cx| {
        let id = workbench.quick_inputs.current().unwrap().id;
        workbench.set_add_store_step(id, AddStore::Probing(zed.clone()), None);
        workbench.probe_store(id, zed.clone(), window, cx);
    });
    cx.run_until_parked();
    let name = workbench.read_with(cx, |workbench, _| workbench.quick_inputs.current().map(|input| input.input_box.value.clone()));
    assert_eq!(name.as_deref(), Some("127.0.0.1"));
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.with_current_quick_input(window, cx, |input| {
            input.set_value("Local".into());
            input.accept_from_ui();
        }))
    });
    cx.run_until_parked();
    let message = workbench.update(cx, |workbench, cx| {
        let message = workbench.dialogs.first().map(|shown| shown.dialog.message.clone()).expect("the confirmation");
        workbench.close_custom_dialog(0, cx);
        message
    });
    assert_eq!(message, "Extensions from 'Local' run with your user rights. Only add stores you trust.");
    cx.run_until_parked();
    assert_eq!(stores_setting(&workbench, cx), json!([{ "enabled": true, "name": "Local", "type": "zed", "url": zed }]));
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.stores.enabled().map(|store| store.name.clone()).collect::<Vec<_>>()), ["Local"]);
}

/// The extensions of the gallery installs sent to the host, with the store each came from.
fn installs(messages: &std::sync::mpsc::Receiver<crate::host_sync::HostMessage>) -> Vec<(String, String)> {
    messages.try_iter().filter_map(|message| match message.extensions {
        Some((exthost::extension_management::Job::InstallGallery(_, extension), _)) => Some((extension.id, extension.store)),
        _ => None,
    }).collect()
}

fn two_zed_stores() -> serde_json::Value {
    let rows = || vec![zed_row("toml", "1.0.0", &["grammars"], Some("0.7.0"))];
    let packages = || vec![(("toml".into(), "1.0.0".into()), zed_package("toml", "1.0.0"))];
    json!([{ "name": "Zed Extensions", "type": "zed", "url": serve_zed(rows(), packages()).0 }, { "name": "Mirror", "type": "zed", "url": serve_zed(rows(), packages()).0 }])
}

/// An install from a row asks the row's store; a Zed extension's publisher is the GitHub owner of its repository, whom
/// the trusted-publisher dialog names.
#[gpui::test]
fn a_row_installs_from_its_store_after_trusting_the_github_owner(cx: &mut gpui::TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_stores("row-install", two_zed_stores(), cx);
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("extensions.install", vec![json!("zed.toml"), json!(false), json!("Mirror")], window, cx)));
    cx.run_until_parked();
    let message = workbench.update(cx, |workbench, cx| {
        let message = workbench.dialogs.first().map(|shown| shown.dialog.message.clone()).expect("the trust dialog");
        workbench.close_custom_dialog(0, cx);
        message
    });
    assert_eq!(message, "Do you trust the publisher \"zed-extensions\"?");
    cx.run_until_parked();
    assert_eq!(installs(&fixture.messages), [("zed.toml".to_owned(), "Mirror".to_owned())]);
}

/// An installed extension installs again only from the store it came from, and never while that store is disabled or
/// removed.
#[gpui::test]
fn an_installed_extension_installs_only_from_its_enabled_store(cx: &mut gpui::TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_stores("recorded-store", two_zed_stores(), cx);
    let installed = |store: &str| exthost::scan::ScannedExtension { id: "zed.toml".into(), location: fixture.dir.clone(), description: json!({ "name": "toml", "publisher": "zed", "version": "0.9.0", "store": store }).into() };
    workbench.update(cx, |workbench, _| {
        workbench.trust_publishers(&[("github.com/zed-extensions".into(), "zed-extensions".into())]);
        workbench.extensions = vec![installed("Mirror")];
    });
    workbench.update(cx, |workbench, cx| drop(workbench.install_from_gallery("zed.toml".into(), None, false, Some("Zed Extensions".into()), cx)));
    cx.run_until_parked();
    assert_eq!(installs(&fixture.messages), [("zed.toml".to_owned(), "Mirror".to_owned())]);
    let refusal = |workbench: &mut Workbench, store: &str, cx: &mut gpui::Context<Workbench>| {
        workbench.extensions = vec![installed(store)];
        match workbench.install_from_gallery("zed.toml".into(), None, false, None, cx) {
            crate::commands::Outcome::Ready(Err(error)) => error.to_string(),
            _ => panic!("refused at once"),
        }
    };
    workbench.update(cx, |workbench, cx| {
        let mut stores = workbench.stores.all().to_vec();
        stores[1].enabled = false;
        workbench.stores = Stores::new(stores, &crate::VERSION);
        assert!(refusal(workbench, "Mirror", cx).contains("The store 'Mirror' of 'zed.toml' is disabled."));
        assert!(refusal(workbench, "Gone", cx).contains("The store 'Gone' of 'zed.toml' was removed."));
    });
    cx.run_until_parked();
    assert_eq!(installs(&fixture.messages), []);
}

/// A Zed package another window or the CLI installs from a store starts here and lists under Installed without a
/// restart, and stops once uninstalled.
#[gpui::test]
fn a_zed_package_installed_elsewhere_starts_and_lists_without_a_restart(cx: &mut gpui::TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_stores("live-add", two_zed_stores(), cx);
    let cli = exthost::extension_management::UserExtensions::new(fixture.dir.join("extensions"), &crate::VERSION);
    workbench.update(cx, |workbench, _| workbench.extensions_viewlet.user = Some(cli.clone_for_profile()));
    let changed = vec![files::watcher::Change { path: cli.extensions_file.clone(), kind: files::watcher::ChangeType::Updated }];
    let stores = workbench.read_with(cx, |workbench, _| workbench.stores.clone());
    let extension = stores.installable_extension("zed.toml", None, false, None).unwrap();
    let package = stores.download(&extension, exthost::stores::Operation::Install, &fixture.dir.join("downloads"), false).unwrap();
    let deltas = |messages: &std::sync::mpsc::Receiver<crate::host_sync::HostMessage>| {
        messages.try_iter().filter_map(|message| match message.extensions {
            Some((exthost::extension_management::Job::Delta(to_add, to_remove), _)) => Some((to_add.into_iter().map(|extension| extension.id).collect::<Vec<_>>(), to_remove)),
            _ => None,
        }).collect::<Vec<_>>()
    };

    let installed = cli.install_gallery(&package, &extension).unwrap();
    workbench.update(cx, |workbench, cx| workbench.profile_extensions_changed(&changed, cx));
    cx.executor().advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(deltas(&fixture.messages), [(vec!["zed.toml".to_owned()], Vec::new())]);
    search(&workbench, cx, "@installed");
    assert_eq!(rows(&workbench, cx), [("zed.toml".to_owned(), "zed-extensions · Zed Extensions".to_owned())]);

    workbench.update(cx, |workbench, _| workbench.extensions = vec![installed]);
    cli.uninstall("zed.toml").unwrap();
    workbench.update(cx, |workbench, cx| workbench.profile_extensions_changed(&changed, cx));
    cx.executor().advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(deltas(&fixture.messages), [(Vec::new(), vec!["zed.toml".to_owned()])]);
    search(&workbench, cx, "@installed");
    assert_eq!(rows(&workbench, cx), []);
}

/// Accepting Manage Stores without a change writes nothing, and a change leaves the entries the registry ignores as
/// they are.
#[gpui::test]
fn manage_stores_writes_only_a_change_of_the_listed_stores(cx: &mut gpui::TestAppContext) {
    let mut stores = both(gallery(), zed());
    stores.as_array_mut().unwrap().push(json!({ "name": "Broken", "type": "other" }));
    let (fixture, workbench, cx) = workbench_on_stores("unchanged", stores, cx);
    let settings_file = fixture.dir.join("data/User/settings.json");
    let before = std::fs::read_to_string(&settings_file).unwrap();
    let accept = |workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext, selected: &'static [i64]| {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(MANAGE_STORES, Vec::new(), window, cx)));
        cx.run_until_parked();
        workbench.update_in(cx, |workbench, window, cx| {
            drop(workbench.with_current_quick_input(window, cx, |input| {
                input.set_selected_items(selected);
                input.accept_from_ui();
            }))
        });
        cx.run_until_parked();
    };
    accept(&workbench, cx, &[0, 1]);
    assert_eq!(std::fs::read_to_string(&settings_file).unwrap(), before);
    accept(&workbench, cx, &[1]);
    let written = stores_setting(&workbench, cx);
    assert_eq!((written[0]["enabled"].clone(), written[1].get("enabled").cloned(), written[2].clone()), (json!(false), None, json!({ "name": "Broken", "type": "other" })));
}

/// A view rebuilt while its query is out drops the answer to the earlier query: a store search lists its rows once,
/// an `@id:` lookup shows only the last answer.
#[gpui::test]
fn a_view_applies_only_the_answer_to_its_last_query(cx: &mut gpui::TestAppContext) {
    let (_fixture, workbench, cx) = workbench_on_stores("stale", both(gallery(), zed()), cx);
    search(&workbench, cx, "toml");
    workbench.update(cx, |workbench, cx| {
        workbench.show_extensions_views(true, cx);
        workbench.show_extensions_views(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(rows(&workbench, cx).len(), 2);

    search(&workbench, cx, "@id:redhat.toml");
    let found = |workbench: &Workbench| workbench.extensions_viewlet.panes.iter().any(|pane| pane.extensions.iter().any(|extension| extension.identifier().id == "redhat.toml"));
    assert!(workbench.read_with(cx, |workbench, _| found(workbench)));
    workbench.update(cx, |workbench, cx| {
        workbench.show_extensions_views(true, cx);
        let mut stores = workbench.stores.all().to_vec();
        stores[0].url = exthost::stores::test_support::closed_url();
        workbench.stores = Stores::new(stores, &crate::VERSION);
        workbench.show_extensions_views(true, cx);
    });
    cx.run_until_parked();
    let offline = |workbench: &Workbench| workbench.extensions_viewlet.panes.iter().any(|pane| pane.message.as_ref().is_some_and(|(_, message)| message.starts_with("Unable to search the Marketplace")));
    assert_eq!(workbench.read_with(cx, |workbench, _| (found(workbench), offline(workbench))), (false, true));
}

/// The Install of a manage menu asks the store of the row it was opened on, though another store lists the id first.
#[gpui::test]
fn a_manage_menu_installs_from_the_store_of_its_row(cx: &mut gpui::TestAppContext) {
    let (fixture, workbench, cx) = workbench_on_stores("menu-install", two_zed_stores(), cx);
    workbench.update(cx, |workbench, _| workbench.trust_publishers(&[("github.com/zed-extensions".into(), "zed-extensions".into())]));
    search(&workbench, cx, "toml");
    assert_eq!(rows(&workbench, cx).iter().map(|(_, footer)| footer.as_str()).collect::<Vec<_>>(), ["zed-extensions · Zed Extensions", "zed-extensions · Mirror"]);
    workbench.update_in(cx, |workbench, window, cx| {
        let row = workbench.extensions_viewlet.panes[0].extensions[1].clone();
        workbench.show_manage_extension_menu(row, false, gpui::point(gpui::px(0.), gpui::px(0.)), window, cx);
        let menu = workbench.context_menu.as_ref().expect("the manage menu");
        let has_install = menu.levels[0].actions.iter().any(|action| matches!(action, crate::menus::MenuAction::Command { id, .. } if id == "extensions.install"));
        assert!(has_install);
        let args = menu.args.clone();
        workbench.hide_context_menu(window, cx);
        drop(workbench.execute_command("extensions.install", args, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(installs(&fixture.messages), [("zed.toml".to_owned(), "Mirror".to_owned())]);
}
