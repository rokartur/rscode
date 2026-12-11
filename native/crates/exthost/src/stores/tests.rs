use serde_json::json;

use super::test_support::{closed_url, gallery_entry, serve_gallery, serve_zed, zed_package, zed_row};
use super::*;
use crate::extension_management::UserExtensions;

const VERSION: &str = "1.147.0";

fn store(name: &str, kind: StoreKind, url: &str) -> Store {
    Store { enabled: true, kind, name: name.into(), url: url.into() }
}

fn installed(id: &str, store: Option<&str>) -> ScannedExtension {
    let mut description = json!({ "name": id, "version": "0.0.1" });
    if let Some(store) = store {
        description[STORE_KEY] = json!(store);
    }
    ScannedExtension { id: id.into(), location: PathBuf::new(), description: description.into() }
}

fn names<'a>(stores: impl Iterator<Item = &'a Store>) -> Vec<&'a str> {
    stores.map(|store| store.name.as_str()).collect()
}

fn temp(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("stores-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn the_registry_keeps_the_setting_order_and_skips_disabled_stores() {
    let setting = json!([
        { "name": "Zed Extensions", "type": "zed", "url": "https://api.zed.dev/" },
        { "name": "Off", "type": "vscode", "url": "https://off.example/gallery", "enabled": false },
        { "name": "Open VSX", "type": "vscode", "url": "https://open-vsx.org/vscode/gallery" },
    ]);
    let (stores, problems) = Stores::from_setting(&setting, VERSION);
    assert!(problems.is_empty());
    assert_eq!(names(stores.all().iter()), ["Zed Extensions", "Off", "Open VSX"]);
    assert_eq!(names(stores.enabled()), ["Zed Extensions", "Open VSX"]);
    assert_eq!(stores.get("Zed Extensions").unwrap().url, "https://api.zed.dev");
    assert_eq!(stores.get("zed extensions").unwrap().name, "Zed Extensions", "names match case-insensitively, as duplicates do");
    assert_eq!(names(stores.only("open vsx").all().iter()), ["Open VSX"]);
    assert!(stores.only("Off").all().is_empty(), "a disabled store answers no narrowed search");
    assert_eq!(stores.galleries().map(|gallery| gallery.name).collect::<Vec<_>>(), ["Open VSX"]);
    assert_eq!(names(stores.of_kind(StoreKind::VsCode).all().iter()), ["Off", "Open VSX"]);
    assert_eq!(stores.get("Off").unwrap().to_value(), json!({ "enabled": false, "name": "Off", "type": "vscode", "url": "https://off.example/gallery" }));
}

#[test]
fn duplicate_and_invalid_stores_are_ignored_and_reported() {
    let setting = json!([
        { "name": "Open VSX", "type": "vscode", "url": "https://open-vsx.org/vscode/gallery" },
        { "name": "open vsx", "type": "vscode", "url": "https://other.example/gallery" },
        { "name": "Mirror", "type": "vscode", "url": "https://open-vsx.org/vscode/gallery/" },
        { "name": "Wrong", "type": "npm", "url": "https://registry.example" },
        { "name": "", "type": "zed", "url": "https://zed.example" },
        { "name": "Local", "type": "zed", "url": "file:///tmp/registry" },
        "Open VSX",
        { "name": "Plain", "type": "vscode", "url": "http://gallery.example" },
        { "name": "Loopback", "type": "zed", "url": "http://127.0.0.1:8080" },
        { "name": "Named Loopback", "type": "zed", "url": "http://LocalHost:8080/registry" },
        { "name": "IPv6 Loopback", "type": "vscode", "url": "http://[::1]:8080/gallery" },
        { "name": "Disguised", "type": "zed", "url": "http://localhost@registry.example" },
    ]);
    let (stores, problems) = Stores::from_setting(&setting, VERSION);
    assert_eq!(names(stores.all().iter()), ["Open VSX", "Loopback", "Named Loopback", "IPv6 Loopback"]);
    let reported: Vec<(usize, &str)> = problems.iter().map(|problem| (problem.index, problem.message.as_str())).collect();
    assert_eq!(
        reported,
        [
            (1, "The store 'open vsx' is listed more than once; only the first entry is used."),
            (2, "The store 'Mirror' has the URL of the store 'Open VSX'; only the first entry is used."),
            (3, "The store 'Wrong' is ignored: its type must be \"vscode\" or \"zed\"."),
            (4, "A store without a name is ignored."),
            (5, "The store 'Local' is ignored: its URL must start with https://, or with http:// for localhost."),
            (6, "A store without a name is ignored."),
            (7, "The store 'Plain' is ignored: its URL must start with https://, or with http:// for localhost."),
            (11, "The store 'Disguised' is ignored: its URL must start with https://, or with http:// for localhost."),
        ]
    );
}

#[test]
fn the_product_stores_are_the_setting_default() {
    let product: Value = serde_json::from_str(include_str!("../../../../../port/product.json")).unwrap();
    let registry = config::registry::Registry::core();
    let property = registry.property(SETTING).expect("extensions.stores is registered");
    assert_eq!(property.schema["default"], product["extensionStores"]);
    let (stores, problems) = Stores::from_setting(&product["extensionStores"], VERSION);
    assert!(problems.is_empty());
    assert_eq!(names(stores.enabled()), ["Open VSX", "Zed Extensions"]);
}

#[test]
fn a_store_url_is_https_or_http_on_the_loopback_host() {
    for url in ["https://open-vsx.org/vscode/gallery", "HTTPS://api.zed.dev", "http://localhost", "http://127.0.0.1:8080/x", "http://[::1]:8080", "http://user@localhost:1"] {
        assert!(is_store_url(url), "{url}");
    }
    for url in ["http://example.org", "http://127.0.0.2", "http://localhost.example.org", "http://localhost@example.org", "http://::1/", "file:///tmp", "https://", "https:// example.org", "example.org", ""] {
        assert!(!is_store_url(url), "{url}");
    }
}

#[test]
fn publishers_are_trusted_under_the_authority_of_their_store_kind() {
    let open_vsx = GalleryExtension { publisher: "Foo".into(), store_kind: StoreKind::VsCode, ..GalleryExtension::default() };
    let zed = GalleryExtension { publisher: "Foo".into(), store_kind: StoreKind::Zed, ..GalleryExtension::default() };
    assert_eq!(open_vsx.publisher_trust_key(), "foo");
    assert_eq!(zed.publisher_trust_key(), "github.com/foo");
}

#[test]
fn a_version_that_is_not_semver_is_never_listed() {
    let zed = ZedStore { name: "Zed Extensions".into(), url: "https://api.zed.dev".into(), product_version: VERSION.into() };
    for version in ["1.0.0\\..\\..\\x", "1.0.0/../../x", "..", "latest", "1.0", ""] {
        assert!(zed.to_extension(&zed_row("theme", version, &["themes"], None)).is_none(), "{version}");
    }
    assert!(zed.to_extension(&zed_row("theme", "1.0.0-beta.1+build", &["themes"], None)).is_some());
}

#[test]
fn a_download_never_leaves_its_store_folder() {
    let root = temp("download-location");
    let stores = Stores::new(vec![store("Gallery", StoreKind::VsCode, &closed_url()), store("Zed", StoreKind::Zed, &closed_url())], VERSION);
    for (id, store, kind) in [("a.b", "Gallery", StoreKind::VsCode), ("zed.b", "Zed", StoreKind::Zed)] {
        for version in ["1.0.0\\..\\..\\x", "1.0.0/../../x", "C:x"] {
            let hostile = GalleryExtension { id: id.into(), version: version.into(), target_platform: UNDEFINED, store: store.into(), store_kind: kind, ..GalleryExtension::default() };
            let error = stores.download(&hostile, Operation::Install, &root, false).unwrap_err();
            assert_eq!(error.to_string(), format!("The store '{store}' sent an invalid extension id or version: '{id}-{}'.", version.to_lowercase()));
        }
    }
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "nothing is written for a refused key");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn each_store_downloads_into_a_folder_of_its_own() {
    let root = temp("download-folders");
    let extension = |store: &str, store_kind| GalleryExtension { id: "a.b".into(), version: "1.0.0".into(), target_platform: UNIVERSAL, store: store.into(), store_kind, ..GalleryExtension::default() };
    assert_eq!(download_location(&extension("Open VSX", StoreKind::VsCode), &root).unwrap(), root.join("Open%20VSX/a.b-1.0.0-universal"));
    assert_eq!(download_location(&extension("Mirror", StoreKind::VsCode), &root).unwrap(), root.join("Mirror/a.b-1.0.0-universal"));
    assert_eq!(download_location(&extension("../Up", StoreKind::Zed), &root).unwrap(), root.join("%2E%2E%2FUp/a.b-1.0.0-universal"));
    assert!(root.join("Open%20VSX").is_dir() && root.join("Mirror").is_dir());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn ids_route_to_the_stores_of_their_kind() {
    assert_eq!(StoreKind::of_id("zed.toml"), StoreKind::Zed);
    assert_eq!(StoreKind::of_id("Zed.TOML"), StoreKind::Zed);
    assert_eq!(StoreKind::of_id("redhat.vscode-yaml"), StoreKind::VsCode);
    assert_eq!(StoreKind::of_id("zedx.theme"), StoreKind::VsCode);
}

#[test]
fn signatures_are_a_capability_of_vscode_stores() {
    let vscode = GalleryExtension { store_kind: StoreKind::VsCode, ..GalleryExtension::default() };
    assert!(requires_signature(&vscode));
    assert!(!requires_signature(&GalleryExtension { private: true, ..vscode.clone() }));
    assert!(!requires_signature(&GalleryExtension { store_kind: StoreKind::Zed, ..GalleryExtension::default() }));
    assert_eq!(StoreKind::Zed.signing(), None);
}

#[test]
fn a_zed_row_becomes_a_gallery_extension() {
    let zed = ZedStore { name: "Zed Extensions".into(), url: "https://api.zed.dev".into(), product_version: VERSION.into() };
    let extension = zed.to_extension(&zed_row("toml", "1.1.0", &["languages", "grammars", "language-servers"], Some("0.7.0"))).unwrap();
    assert_eq!(extension.id, "zed.toml");
    assert_eq!(extension.name, "toml");
    assert_eq!(extension.display_name, "TOML");
    assert_eq!(extension.publisher, "zed-extensions");
    assert_eq!(extension.publisher_display_name, "zed-extensions");
    assert_eq!(extension.publisher_link.as_deref(), Some("https://github.com/zed-extensions"));
    assert_eq!(extension.uuid, "");
    assert_eq!(extension.install_count, 10.0);
    assert_eq!(extension.categories, ["Programming Languages"]);
    assert_eq!(extension.authors, ["Jane Doe <jane@example.com>"]);
    assert_eq!(extension.repository.as_deref(), Some("https://github.com/zed-extensions/toml"));
    assert_eq!(extension.target_platform, UNDEFINED);
    assert_eq!(extension_key(&extension), "zed.toml-1.1.0");
    assert_eq!(extension.download.uri, "https://api.zed.dev/extensions/toml/1.1.0/download?min_schema_version=0&max_schema_version=1&min_wasm_api_version=0.0.1&max_wasm_api_version=0.8.0");
    assert!(!extension.is_signed);
    assert_eq!((extension.store.as_str(), extension.store_kind), ("Zed Extensions", StoreKind::Zed));
    let mut without_repository = zed_row("theme", "1.0.0", &["themes"], None);
    without_repository["repository"] = Value::Null;
    assert_eq!(zed.to_extension(&without_repository).unwrap().publisher, "Jane Doe");
    let mut invalid = zed_row("theme", "1.0.0", &["themes"], None);
    invalid["id"] = json!("../theme");
    assert!(zed.to_extension(&invalid).is_none());
}

#[test]
fn zed_search_lists_what_the_host_can_run() {
    let mut schema_2 = zed_row("future", "1.0.0", &["languages"], None);
    schema_2["schema_version"] = json!(2);
    let rows = vec![
        zed_row("toml", "1.1.0", &["languages", "grammars"], Some("0.7.0")),
        zed_row("old", "0.0.1", &[], Some("0.0.4")),
        zed_row("one-dark", "1.0.0", &["themes"], None),
        zed_row("ai", "1.0.0", &["context-servers", "slash-commands"], Some("0.6.0")),
        zed_row("mixed", "1.0.0", &["context-servers", "languages"], Some("0.6.0")),
        zed_row("newer", "1.0.0", &["languages"], Some("0.9.0")),
        schema_2,
    ];
    let (url, requests) = serve_zed(rows, Vec::new());
    let stores = Stores::new(vec![store("Zed", StoreKind::Zed, &url)], VERSION);
    let search = |text: &str, sort_by: Option<SortBy>, page_size: Option<usize>, page_number: usize| {
        let mut pages = stores.search(&QueryOptions { text: text.into(), sort_by, page_size, page_number, ..QueryOptions::default() });
        let page = pages.remove(0);
        assert_eq!(page.store, "Zed");
        let (extensions, total) = page.result.unwrap();
        (extensions.into_iter().map(|extension| extension.id).collect::<Vec<_>>(), total)
    };
    assert_eq!(search("", None, None, 0), (vec!["zed.toml".into(), "zed.old".into(), "zed.one-dark".into(), "zed.mixed".into()], 4));
    assert_eq!(search("", Some(SortBy::Title), Some(2), 2), (vec!["zed.one-dark".into(), "zed.toml".into()], 4));
    assert_eq!(search("category:themes", None, None, 1), (vec!["zed.one-dark".into()], 1));
    assert_eq!(search("category:\"Programming Languages\" to", None, None, 1), (vec!["zed.toml".into()], 1));
    assert_eq!(search("category:Linters", None, None, 1), (Vec::new(), 0));
    assert_eq!(search("tag:toml", None, None, 1), (Vec::new(), 0));
    assert_eq!(search("featured", None, None, 1), (Vec::new(), 0));
    let requests = requests.lock().unwrap();
    assert_eq!(requests[0], "/extensions?max_schema_version=1&filter=");
    assert!(requests.contains(&"/extensions?max_schema_version=1&filter=to&provides=languages".to_owned()));
    assert_eq!(requests.len(), 4, "a filter the registry cannot answer asks nothing");
}

#[test]
fn a_store_that_fails_leaves_the_others_standing() {
    let (url, _) = serve_zed(vec![zed_row("toml", "1.1.0", &["languages"], Some("0.7.0"))], Vec::new());
    let stores = Stores::new(vec![store("Down", StoreKind::VsCode, &closed_url()), store("Zed", StoreKind::Zed, &url)], VERSION);
    let pages = stores.search(&QueryOptions::default());
    assert_eq!(pages.iter().map(|page| page.store.as_str()).collect::<Vec<_>>(), ["Down", "Zed"]);
    assert!(pages[0].result.is_err());
    assert_eq!(pages[1].result.as_ref().unwrap().1, 1);
    let found = stores.get_extensions(&[ExtensionInfo { id: "zed.toml".into(), ..ExtensionInfo::default() }, ExtensionInfo { id: "redhat.vscode-yaml".into(), ..ExtensionInfo::default() }], true).unwrap();
    assert_eq!(found.iter().map(|extension| extension.id.as_str()).collect::<Vec<_>>(), ["zed.toml"]);
    assert!(stores.get_extensions(&[ExtensionInfo { id: "redhat.vscode-yaml".into(), ..ExtensionInfo::default() }], true).is_err(), "every store asked failed");
}

#[test]
fn ids_resolve_in_the_stores_of_their_kind_in_order() {
    let gallery = serve_gallery(vec![("redhat.vscode-yaml".into(), gallery_entry("redhat.vscode-yaml", &[], &[]))]);
    let (first, first_requests) = serve_zed(vec![zed_row("html", "1.0.0", &["languages"], Some("0.7.0"))], Vec::new());
    let (second, _) = serve_zed(vec![zed_row("toml", "1.0.0", &["languages"], Some("0.7.0")), zed_row("toml", "1.1.0", &["languages"], Some("0.7.0"))], Vec::new());
    let stores = Stores::new(vec![store("Zed A", StoreKind::Zed, &first), store("Open VSX", StoreKind::VsCode, &gallery), store("Zed B", StoreKind::Zed, &second)], VERSION);
    let toml = stores.installable_extension("zed.toml", None, false, None).unwrap();
    assert_eq!((toml.version.as_str(), toml.store.as_str()), ("1.1.0", "Zed B"));
    assert_eq!(stores.installable_extension("zed.toml", Some("1.0.0"), false, None).unwrap().version, "1.0.0");
    assert_eq!(stores.installable_extension("zed.html", None, false, None).unwrap().store, "Zed A");
    assert_eq!(stores.installable_extension("redhat.vscode-yaml", None, false, None).unwrap().store, "Open VSX");
    assert_eq!(stores.installable_extension("zed.toml", None, false, Some("Zed A")).unwrap_err().to_string(), "The extension 'zed.toml' cannot be installed because it was not found.");
    assert_eq!(stores.installable_extension("zed.toml", Some("9.0.0"), false, None).unwrap_err().to_string(), "The extension 'zed.toml' cannot be installed because the requested version '9.0.0' was not found.");
    assert!(stores.installable_extension("zed.toml", None, false, Some("Open VSX")).is_err());
    assert!(first_requests.lock().unwrap().iter().all(|request| !request.contains("vscode-yaml")), "a vscode id never reaches a zed store");
    let versions = stores.get_all_compatible_versions("zed.toml", None, false).unwrap();
    assert_eq!(versions.iter().map(|version| version.version.as_str()).collect::<Vec<_>>(), ["1.1.0", "1.0.0"]);
    assert!(stores.dependencies_and_packs(Some("Zed B"), "zed.toml", &[], &[], &[], false).unwrap().is_empty());
}

#[test]
fn updates_ask_only_the_store_an_extension_came_from() {
    let (first, _) = serve_zed(vec![zed_row("toml", "1.0.0", &["languages"], Some("0.7.0"))], Vec::new());
    let (second, _) = serve_zed(vec![zed_row("toml", "2.0.0", &["languages"], Some("0.7.0"))], Vec::new());
    let (third, third_requests) = serve_zed(vec![zed_row("toml", "3.0.0", &["languages"], Some("0.7.0"))], Vec::new());
    let mut disabled = store("Zed C", StoreKind::Zed, &third);
    disabled.enabled = false;
    let stores = Stores::new(vec![store("Zed A", StoreKind::Zed, &first), store("Zed B", StoreKind::Zed, &second), disabled], VERSION);
    let updates = |extension: ScannedExtension| stores.updates(&[extension]).unwrap().into_iter().map(|update| (update.version, update.store)).collect::<Vec<_>>();
    assert_eq!(updates(installed("zed.toml", Some("Zed B"))), [("2.0.0".to_owned(), "Zed B".to_owned())]);
    assert_eq!(updates(installed("zed.toml", None)), [("1.0.0".to_owned(), "Zed A".to_owned())], "a storeless install asks the stores of its kind in order");
    assert!(updates(installed("zed.toml", Some("Zed C"))).is_empty());
    assert!(updates(installed("zed.toml", Some("Removed"))).is_empty());
    assert!(third_requests.lock().unwrap().is_empty(), "a disabled store is never asked");
    assert_eq!(stores.installed_store(&installed("zed.toml", Some("Zed B"))), InstalledStore::Enabled(&stores.all()[1]));
    assert_eq!(stores.installed_store(&installed("zed.toml", Some("Zed C"))), InstalledStore::Disabled(&stores.all()[2]));
    assert_eq!(stores.installed_store(&installed("zed.toml", Some("Removed"))), InstalledStore::Removed("Removed".into()));
    assert_eq!(stores.installed_store(&installed("zed.toml", None)), InstalledStore::None);
}

#[test]
fn a_zed_package_installs_and_uninstalls() {
    let root = temp("zed-install");
    let packages = vec![(("toml".into(), "1.1.0".into()), zed_package("toml", "1.1.0")), (("evil".into(), "1.0.0".into()), super::test_support::tar_gz(&[super::test_support::TarEntry::File("../evil", b"x", 0o644)]))];
    let (url, requests) = serve_zed(vec![zed_row("toml", "1.1.0", &["grammars"], Some("0.7.0")), zed_row("evil", "1.0.0", &["themes"], None)], packages);
    let stores = Stores::new(vec![store("Zed Extensions", StoreKind::Zed, &url)], VERSION);
    let cache = root.join("CachedExtensionVSIXs");
    let evil = stores.installable_extension("zed.evil", None, false, None).unwrap();
    assert_eq!(format!("{:#}", stores.download(&evil, Operation::Install, &cache, true).unwrap_err()), "The package entry ../evil leaves the package.");

    let gallery = stores.installable_extension("zed.toml", None, false, None).unwrap();
    let package = stores.download(&gallery, Operation::Install, &cache, true).unwrap();
    assert_eq!(package, cache.join("Zed%20Extensions/zed.toml-1.1.0"));
    let mut user = UserExtensions::new(root.join("extensions"), VERSION);
    user.global_storage = Some(root.join("User/globalStorage"));
    let extension = user.install_gallery(&package, &gallery).unwrap();
    assert_eq!(extension.id, "zed.toml");
    assert_eq!(extension.location, root.join("extensions/zed.toml-1.1.0"));
    assert!(extension.location.join("grammars/grammar.wasm").is_file());
    assert_eq!(extension.description["displayName"], "TOML");
    assert_eq!(extension.description[STORE_KEY], "Zed Extensions");
    let written: Value = serde_json::from_slice(&std::fs::read(extension.location.join(crate::zed_manifest::METADATA_FILE)).unwrap()).unwrap();
    assert!(written["installedTimestamp"].is_number());
    let entries: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(root.join("extensions/extensions.json")).unwrap()).unwrap();
    let metadata = &entries[0]["metadata"];
    assert_eq!(entries[0]["relativeLocation"], "zed.toml-1.1.0");
    assert_eq!((&metadata["source"], &metadata[STORE_KEY], &metadata["targetPlatform"]), (&json!("gallery"), &json!("Zed Extensions"), &json!("undefined")));
    assert!(metadata.get("id").is_none() && metadata.get("publisherId").is_none());
    assert_eq!(stores.installed_store(&user.scan().unwrap()[0]), InstalledStore::Enabled(&stores.all()[0]));

    std::fs::write(extension.location.join("marker"), "kept").unwrap();
    let downloads = requests.lock().unwrap().iter().filter(|request| request.contains("/download")).count();
    let again = user.install_gallery(&stores.download(&gallery, Operation::Install, &cache, true).unwrap(), &gallery).unwrap();
    assert_eq!(again.location, extension.location);
    assert!(again.location.join("marker").is_file(), "the same version is not extracted again");
    assert_eq!(requests.lock().unwrap().iter().filter(|request| request.contains("/download")).count(), downloads, "the cached package is reused");

    let work = root.join("User/globalStorage/zed.toml");
    std::fs::create_dir_all(&work).unwrap();
    user.uninstall("zed.toml").unwrap();
    assert!(user.scan().unwrap().is_empty());
    assert!(!work.exists());
    assert!(std::fs::read_to_string(root.join("extensions/.obsolete")).unwrap().contains("zed.toml-1.1.0"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_extension_of_only_left_out_parts_is_never_found() {
    let (url, _) = serve_zed(vec![zed_row("ai", "1.0.0", &["context-servers"], Some("0.6.0")), zed_row("mixed", "1.0.0", &["context-servers", "languages"], Some("0.6.0"))], Vec::new());
    let stores = Stores::new(vec![store("Zed", StoreKind::Zed, &url)], VERSION);
    let info = |id: &str| ExtensionInfo { id: id.into(), ..ExtensionInfo::default() };
    assert_eq!(stores.get_extensions(&[info("zed.ai"), info("zed.mixed")], true).unwrap().iter().map(|extension| extension.id.as_str()).collect::<Vec<_>>(), ["zed.mixed"]);
    assert_eq!(stores.installable_extension("zed.ai", None, false, None).unwrap_err().to_string(), "The extension 'zed.ai' cannot be installed because it was not found.");
    assert!(stores.updates(&[installed("zed.ai", Some("Zed"))]).unwrap().is_empty());
    assert!(stores.get_all_compatible_versions("zed.ai", None, false).unwrap().is_empty());
}

#[test]
fn an_install_comes_from_the_installed_store_else_the_requested_one() {
    let mut disabled = store("Off", StoreKind::Zed, "https://off.example");
    disabled.enabled = false;
    let stores = Stores::new(vec![store("Zed", StoreKind::Zed, "https://zed.example"), disabled], VERSION);
    assert_eq!(stores.install_store("zed.toml", Some(&installed("zed.toml", Some("zed"))), Some("Other")).unwrap().as_deref(), Some("Zed"));
    assert_eq!(stores.install_store("zed.toml", Some(&installed("zed.toml", None)), Some("Zed")).unwrap().as_deref(), Some("Zed"));
    assert_eq!(stores.install_store("zed.toml", None, None).unwrap(), None);
    assert_eq!(stores.install_store("zed.toml", Some(&installed("zed.toml", Some("Off"))), None).unwrap_err().to_string(), "The store 'Off' of 'zed.toml' is disabled.");
    assert_eq!(stores.install_store("zed.toml", Some(&installed("zed.toml", Some("Gone"))), None).unwrap_err().to_string(), "The store 'Gone' of 'zed.toml' was removed.");
}

#[test]
fn each_store_is_asked_for_its_own_page() {
    let rows = (0..5).map(|index| zed_row(&format!("a{index}"), "1.0.0", &["languages"], None)).collect();
    let (url, requests) = serve_zed(rows, Vec::new());
    let stores = Stores::new(vec![store("Zed", StoreKind::Zed, &url), store("Down", StoreKind::VsCode, &closed_url())], VERSION);
    let pages = stores.search_pages(&[("Zed".into(), 2), ("Missing".into(), 1)], &QueryOptions { page_size: Some(2), ..QueryOptions::default() });
    assert_eq!(pages.len(), 1, "a store not in the registry is not asked");
    let (extensions, total) = pages[0].result.as_ref().unwrap();
    assert_eq!((extensions.iter().map(|extension| extension.id.as_str()).collect::<Vec<_>>(), *total), (vec!["zed.a2", "zed.a3"], 5));
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[test]
fn a_probe_tells_a_zed_registry_from_a_gallery() {
    let (zed, _) = serve_zed(Vec::new(), Vec::new());
    let gallery = serve_gallery(Vec::new());
    let zed_store = |url: &str| ZedStore { name: String::new(), url: url.into(), product_version: VERSION.into() };
    let gallery_store = |url: &str| Gallery { name: String::new(), service_url: url.into(), product_version: VERSION.into() };
    assert!(zed_store(&zed).answers_queries());
    assert!(!gallery_store(&zed).answers_queries());
    assert!(gallery_store(&gallery).answers_queries());
    assert!(!zed_store(&closed_url()).answers_queries() && !gallery_store(&closed_url()).answers_queries());
    assert_eq!(Stores::probe(&zed, VERSION), Some(StoreKind::Zed));
    assert_eq!(Stores::probe(&gallery, VERSION), Some(StoreKind::VsCode));
    assert_eq!(Stores::probe(&closed_url(), VERSION), None);
}

#[test]
fn a_zed_readme_comes_from_its_github_repository_else_its_description() {
    let readme = |repository: &str, id: &str| zed::readme_url(repository, id);
    assert_eq!(readme("https://github.com/zed-extensions/toml", "toml").as_deref(), Some("https://raw.githubusercontent.com/zed-extensions/toml/HEAD/README.md"));
    assert_eq!(readme("https://github.com/owner/repo.git/", "repo").as_deref(), Some("https://raw.githubusercontent.com/owner/repo/HEAD/README.md"));
    assert_eq!(readme("https://www.github.com/owner/repo", "repo").as_deref(), Some("https://raw.githubusercontent.com/owner/repo/HEAD/README.md"));
    assert_eq!(readme("git@github.com:owner/repo.git", "repo").as_deref(), Some("https://raw.githubusercontent.com/owner/repo/HEAD/README.md"));
    assert_eq!(readme("git@github.com:owner/repo", "repo").as_deref(), Some("https://raw.githubusercontent.com/owner/repo/HEAD/README.md"));
    assert_eq!(readme("https://github.com/zed-industries/zed", "html").as_deref(), Some("https://raw.githubusercontent.com/zed-industries/zed/HEAD/extensions/html/README.md"));
    assert_eq!(readme("https://gitlab.com/owner/repo", "repo"), None);
    assert_eq!(readme("https://github.com/owner/../x", "x"), None);
    assert_eq!(zed::readme(Some("https://gitlab.com/owner/repo"), "toml", "TOML support.", VERSION), "TOML support.");
    assert_eq!(zed::readme(None, "toml", "TOML support.", VERSION), "TOML support.");
}

#[test]
fn a_zed_publisher_is_the_github_owner_of_any_form_of_its_repository_url() {
    for repository in ["https://github.com/zed-extensions/toml", "https://www.github.com/zed-extensions/toml/", "git@github.com:zed-extensions/toml.git", "http://github.com/zed-extensions/toml.git"] {
        assert_eq!(zed::github_owner(repository).as_deref(), Some("zed-extensions"), "{repository}");
    }
    assert_eq!(zed::github_owner("https://gitlab.com/zed-extensions/toml"), None);
}
