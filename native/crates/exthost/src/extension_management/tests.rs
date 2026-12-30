use super::*;
use crate::zip::write_stored;

struct Fixture {
    root: PathBuf,
    extensions: UserExtensions,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("extension-management-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let extensions = UserExtensions::new(root.join("extensions"), "1.147.0");
        Fixture { root, extensions }
    }

    fn vsix(&self, version: &str, engine: &str) -> PathBuf {
        let manifest = json!({ "name": "Sample", "publisher": "Port", "version": version, "engines": { "vscode": engine }, "main": "./main.js" }).to_string();
        let file = self.root.join(format!("sample-{version}.vsix"));
        let archive = write_stored(&[("extension.vsixmanifest", b"<xml/>"), ("extension/package.json", manifest.as_bytes()), ("extension/main.js", b"exports.activate = () => {};")]);
        std::fs::write(&file, archive).unwrap();
        file
    }

    fn profile_ids(&self) -> Vec<(String, String)> {
        let entries: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(self.extensions.folder.join("extensions.json")).unwrap()).unwrap();
        entries.iter().map(|entry| (entry_id(entry).to_owned(), entry["relativeLocation"].as_str().unwrap().to_owned())).collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn rebuilding_a_missing_profile_preserves_an_install_published_since_the_scan() {
    let fixture = Fixture::new("profile-published");
    let user = &fixture.extensions;
    assert!(!user.extensions_file.exists());
    user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let published = std::fs::read(&user.extensions_file).unwrap();
    user.initialize_profile(true).unwrap();
    assert_eq!(std::fs::read(&user.extensions_file).unwrap(), published);
}

#[test]
fn installs_a_vsix_into_the_profile() {
    let fixture = Fixture::new("install");
    let installed = fixture.extensions.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    assert_eq!(installed.id, "Port.Sample");
    assert_eq!(installed.location, fixture.extensions.folder.join("port.sample-1.0.0"));
    assert!(installed.location.join("main.js").is_file());
    assert_eq!(installed.description["isBuiltin"], json!(false));
    assert_eq!(fixture.profile_ids(), [("port.sample".to_owned(), "port.sample-1.0.0".to_owned())]);
    let metadata = &fixture.extensions.profile().unwrap()[0]["metadata"];
    assert_eq!(metadata["source"], json!("vsix"));
    let scanned = fixture.extensions.scan().unwrap();
    assert_eq!(scanned.iter().map(|extension| extension.id.as_str()).collect::<Vec<_>>(), ["Port.Sample"]);
}

/// extensionManagementService.ts `install(vsix)`: a VSIX whose id or version `extensions.allowed` leaves out is
/// refused before anything is written, also in the copy of the list another thread holds.
#[test]
fn refuses_a_vsix_the_allowed_list_leaves_out() {
    use serde_json::json;
    let fixture = Fixture::new("allowed");
    let session = fixture.extensions.clone_for_profile();
    let install = |version: &str| session.install_vsix(&fixture.vsix(version, "^1.80.0"));

    fixture.extensions.allowed.set(Some(&json!({ "other": true })));
    let refused = install("1.0.0").unwrap_err();
    assert_eq!(refused.to_string(), "This extension cannot be installed because it is not in the [allowed list](command:workbench.action.openSettings?%255B%257B%2522query%2522%253A%2522%2540id%253Aextensions.allowed%2522%257D%255D)");
    assert!(!fixture.extensions.folder.join("port.sample-1.0.0").exists());
    assert!(fixture.extensions.scan().unwrap().is_empty());

    fixture.extensions.allowed.set(Some(&json!({ "Port.Sample": ["1.0.0"] })));
    let version = install("1.1.0").unwrap_err();
    assert!(version.to_string().starts_with("This extension cannot be installed because the version 1.1.0 of this extension is not in the [allowed list]("), "{version}");
    assert_eq!(install("1.0.0").unwrap().id, "Port.Sample");
    // A VSIX is installed without a target platform: a version listed for one platform would disable it at the next
    // scan (`AllowedExtensions::local`), so it does not install.
    fixture.extensions.allowed.set(Some(&json!({ "port.sample": ["1.1.0@linux-x64"] })));
    assert!(install("1.1.0").unwrap_err().to_string().contains("the version 1.1.0 of this extension is not in the"));

    fixture.extensions.allowed.set(Some(&json!({ "port": false, "*": true })));
    let publisher = install("1.1.0").unwrap_err();
    assert!(publisher.to_string().starts_with("This extension cannot be installed because the extensions from this publisher are not in the [allowed list]("), "{publisher}");
    fixture.extensions.allowed.set(Some(&json!("*")));
    assert_eq!(install("1.1.0").unwrap().id, "Port.Sample");
}

#[test]
fn installs_another_editors_extension_folder_without_its_metadata() {
    let fixture = Fixture::new("folder");
    let folder = fixture.root.join("vscode/port.sample-1.0.0-darwin-arm64");
    std::fs::create_dir_all(folder.join("out")).unwrap();
    let manifest = json!({ "name": "Sample", "publisher": "Port", "version": "1.0.0", "engines": { "vscode": "^1.80.0" }, "__metadata": { "id": "marketplace-uuid", "source": "gallery" } });
    std::fs::write(folder.join("package.json"), manifest.to_string()).unwrap();
    std::fs::write(folder.join("out/main.js"), "exports.activate = () => {};").unwrap();
    let installed = fixture.extensions.install_folder(&folder).unwrap();
    assert_eq!(installed.location, fixture.extensions.folder.join("port.sample-1.0.0"));
    assert!(installed.location.join("out/main.js").is_file());
    assert_eq!(installed.description["uuid"], Value::Null);
    assert_eq!(fixture.profile_ids(), [("port.sample".to_owned(), "port.sample-1.0.0".to_owned())]);
    assert!(folder.join("package.json").is_file(), "the source folder stays");
}

#[test]
fn keeps_double_spaces_in_manifest_strings() {
    let fixture = Fixture::new("spaces");
    let manifest = json!({ "name": "sample", "publisher": "port", "version": "1.0.0", "engines": { "vscode": "^1.80.0" }, "description": "a  b" }).to_string();
    let vsix = fixture.root.join("spaces.vsix");
    std::fs::write(&vsix, write_stored(&[("extension/package.json", manifest.as_bytes())])).unwrap();
    let installed = fixture.extensions.install_vsix(&vsix).unwrap();
    let written = std::fs::read_to_string(installed.location.join("package.json")).unwrap();
    assert!(written.starts_with("{\n\t\""));
    assert_eq!(serde_json::from_str::<Value>(&written).unwrap()["description"], json!("a  b"));
}

#[test]
fn refuses_an_incompatible_engine() {
    let fixture = Fixture::new("engine");
    let Err(error) = fixture.extensions.install_vsix(&fixture.vsix("1.0.0", "^1.200.0")) else { panic!("installed") };
    assert_eq!(error.to_string(), "Unable to install extension 'port.sample' as it is not compatible with RSCode '1.147.0'.");
    assert!(!fixture.extensions.folder.join("port.sample-1.0.0").exists());
}

#[test]
fn refuses_a_folder_name_outside_the_folder() {
    let fixture = Fixture::new("escape");
    let victim = fixture.root.join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::create_dir_all(fixture.extensions.folder.join("port.sample-1")).unwrap();
    let manifest = json!({ "name": "sample", "publisher": "port", "version": "1/../../victim", "engines": { "vscode": "^1.80.0" } }).to_string();
    let vsix = fixture.root.join("escape.vsix");
    std::fs::write(&vsix, write_stored(&[("extension/package.json", manifest.as_bytes())])).unwrap();
    let Err(error) = fixture.extensions.install_vsix(&vsix) else { panic!("installed") };
    assert_eq!(error.to_string(), "VSIX invalid: 'port.sample-1/../../victim' is not a valid extension folder name.");
    assert!(victim.exists());
}

#[test]
fn an_update_marks_the_old_version_for_removal() {
    let fixture = Fixture::new("update");
    fixture.extensions.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    fixture.extensions.install_vsix(&fixture.vsix("1.1.0", "^1.80.0")).unwrap();
    assert_eq!(fixture.profile_ids(), [("port.sample".to_owned(), "port.sample-1.1.0".to_owned())]);
    assert_eq!(fixture.extensions.removed().unwrap(), json!({ "port.sample-1.0.0": true }).as_object().unwrap().clone());
    fixture.extensions.clean_up().unwrap();
    assert!(!fixture.extensions.folder.join("port.sample-1.0.0").exists());
    assert!(fixture.extensions.removed().unwrap().is_empty());
}

#[test]
fn gallery_uninstall_marks_and_deletes_the_platform_folder() {
    let fixture = Fixture::new("gallery-platform");
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..GalleryExtension::default() };
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    let installed = fixture.extensions.install_gallery(&vsix, &gallery).unwrap();
    let folder_name = installed.location.file_name().unwrap().to_string_lossy().into_owned();
    fixture.extensions.uninstall("port.sample").unwrap();
    assert!(fixture.extensions.removed().unwrap().contains_key(&folder_name));
    fixture.extensions.clean_up().unwrap();
    assert!(!installed.location.exists());
    assert!(fixture.extensions.removed().unwrap().is_empty());
}

#[test]
fn cleanup_removes_folders_from_legacy_platformless_obsolete_keys() {
    let fixture = Fixture::new("legacy-obsolete");
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..GalleryExtension::default() };
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    let installed = fixture.extensions.install_gallery(&vsix, &gallery).unwrap();
    fixture.extensions.uninstall("port.sample").unwrap();
    fixture.extensions.write_removed(&[("port.sample-1.0.0".to_owned(), json!(true))].into_iter().collect()).unwrap();
    fixture.extensions.clean_up().unwrap();
    assert!(!installed.location.exists());
    assert!(fixture.extensions.removed().unwrap().is_empty());
}

#[test]
fn uninstall_and_reinstall() {
    let fixture = Fixture::new("uninstall");
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    fixture.extensions.install_vsix(&vsix).unwrap();
    fixture.extensions.uninstall("port.sample").unwrap();
    assert!(fixture.extensions.scan().unwrap().is_empty());
    assert!(fixture.extensions.uninstall("port.sample").is_err());
    // Reinstalling before a restart unmarks and replaces the folder.
    fixture.extensions.install_vsix(&vsix).unwrap();
    assert!(fixture.extensions.removed().unwrap().is_empty());
    assert_eq!(fixture.extensions.scan().unwrap().len(), 1);
    let leftovers: Vec<_> = std::fs::read_dir(&fixture.extensions.folder).unwrap().flatten().map(|child| child.file_name()).collect();
    assert_eq!(leftovers.len(), 2, "{leftovers:?}");
}

#[test]
fn initializes_the_profile_from_the_folder() {
    let fixture = Fixture::new("initialize");
    let folder = fixture.extensions.folder.join("port.other-2.0.0");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("package.json"), r#"{"name":"other","publisher":"port","version":"2.0.0","engines":{"vscode":"^1.0.0"}}"#).unwrap();
    assert_eq!(fixture.extensions.scan().unwrap()[0].id, "port.other");
    assert_eq!(fixture.profile_ids(), [("port.other".to_owned(), "port.other-2.0.0".to_owned())]);
}

#[test]
fn another_profile_starts_empty_and_keeps_a_folder_in_use() {
    let fixture = Fixture::new("profiles");
    fixture.extensions.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let profiles_home = fixture.root.join("User/profiles");
    let other = UserExtensions { extensions_file: profiles_home.join("p1/extensions.json"), profiles_home: Some(profiles_home.clone()), ..UserExtensions::new(fixture.extensions.folder.clone(), "1.147.0") };
    assert!(other.scan().unwrap().is_empty());
    other.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    assert_eq!(other.scan().unwrap().len(), 1);
    let default = UserExtensions { profiles_home: Some(profiles_home), ..UserExtensions::new(fixture.extensions.folder.clone(), "1.147.0") };
    default.uninstall("port.sample").unwrap();
    assert!(default.removed().unwrap().is_empty(), "the other profile still lists the folder");
    other.uninstall("port.sample").unwrap();
    assert_eq!(other.removed().unwrap().len(), 1);
}

/// extensionsScannerService.ts `scanExtensionsFromProfile` and abstractExtensionManagementService.ts
/// `toggleApplicationScope`: an application scoped extension of the default profile is in every profile.
#[test]
fn an_application_scoped_extension_is_in_every_profile() {
    let fixture = Fixture::new("application-scope");
    let profiles_home = fixture.root.join("User/profiles");
    let other = UserExtensions { extensions_file: profiles_home.join("p1/extensions.json"), profiles_home: Some(profiles_home.clone()), ..UserExtensions::new(fixture.extensions.folder.clone(), "1.147.0") };
    std::fs::create_dir_all(&fixture.extensions.folder).unwrap();
    assert!(fixture.extensions.scan().unwrap().is_empty());
    other.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    assert!(fixture.extensions.scan().unwrap().is_empty());

    other.toggle_application_scope("port.sample").unwrap();
    let scoped = fixture.extensions.scan().unwrap();
    assert_eq!(scoped.iter().map(|extension| (extension.id.as_str(), &extension.description["isApplicationScoped"])).collect::<Vec<_>>(), [("Port.Sample", &json!(true))]);
    assert_eq!(other.scan().unwrap()[0].description["isApplicationScoped"], json!(true), "the default profile's copy wins");
    let third = UserExtensions { extensions_file: profiles_home.join("p2/extensions.json"), ..other.clone_for_profile() };
    assert_eq!(third.scan().unwrap().len(), 1);

    other.toggle_application_scope("port.sample").unwrap();
    assert!(third.scan().unwrap().is_empty());
    assert_eq!(other.scan().unwrap()[0].description["isApplicationScoped"], json!(false));
    assert_eq!(fixture.extensions.scan().unwrap()[0].description["isApplicationScoped"], json!(false), "the default profile keeps it, unscoped");

    fixture.extensions.toggle_application_scope("port.sample").unwrap();
    assert_eq!(third.scan().unwrap().len(), 1);
    third.uninstall("port.sample").unwrap();
    assert!(fixture.extensions.scan().unwrap().is_empty());
    assert!(third.scan().unwrap().is_empty());
}

/// abstractExtensionManagementService.ts `installExtensions`: a language pack installs into the default profile.
#[test]
fn a_language_pack_installs_for_every_profile() {
    let fixture = Fixture::new("language-pack");
    let manifest = json!({ "name": "pack", "publisher": "Port", "version": "1.0.0", "engines": { "vscode": "^1.80.0" }, "contributes": { "localizations": [{ "languageId": "de" }] } }).to_string();
    let vsix = fixture.root.join("pack.vsix");
    std::fs::write(&vsix, write_stored(&[("extension/package.json", manifest.as_bytes())])).unwrap();
    let profiles_home = fixture.root.join("User/profiles");
    let other = UserExtensions { extensions_file: profiles_home.join("p1/extensions.json"), profiles_home: Some(profiles_home), ..UserExtensions::new(fixture.extensions.folder.clone(), "1.147.0") };
    other.install_vsix(&vsix).unwrap();
    assert_eq!(fixture.profile_ids(), [("port.pack".to_owned(), "port.pack-1.0.0".to_owned())]);
    assert_eq!(fixture.extensions.scan().unwrap()[0].description["isApplicationScoped"], json!(true));
    assert!(other.profile().unwrap().is_empty());
}

#[test]
fn skips_an_invalid_extension() {
    let fixture = Fixture::new("invalid");
    let folder = fixture.extensions.folder.join("port.bad-1.0.0");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("package.json"), r#"{"name":"bad","publisher":"port","version":"1.0.0","engines":{"vscode":"^9.0.0"},"main":"x"}"#).unwrap();
    assert!(fixture.extensions.scan().unwrap().is_empty());
}

#[test]
fn stable_artifact_is_allowed_after_a_pre_release() {
    let fixture = Fixture::new("stable-after-preview");
    for (version, preview) in [("1.0.0", true), ("1.1.0", false)] {
        let gallery = GalleryExtension { id: "port.sample".into(), version: version.into(), target_platform: "universal", is_pre_release_version: preview, ..Default::default() };
        fixture.extensions.install_gallery(&fixture.vsix(version, "^1.80.0"), &gallery).unwrap();
    }
    fixture.extensions.allowed.set(Some(&json!({"port.sample": "stable"})));
    let local = fixture.extensions.scan().unwrap().pop().unwrap();
    assert_eq!(local.description["preRelease"], true);
    assert_eq!(local.description["isPreReleaseVersion"], false);
    assert!(fixture.extensions.allowed.local(&local).is_ok());
}

#[test]
fn policy_revoked_after_publication_prevents_host_admission() {
    let fixture = Fixture::new("published-denial");
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    let pending = window.user.prepare_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let published = pending.commit(&window.user).unwrap();
    window.user.allowed.set(Some(&json!({"port.sample": false})));
    let (host, peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    drop(peer); // Any attempted host RPC would fail.
    let error = window.admit_published(&mut Session::new(host), published).unwrap_err();
    assert!(matches!(error.downcast_ref(), Some(crate::stores::vscode::InstallError::NotAllowed(_))));
    assert!(window.running.is_empty());
    assert_eq!(fixture.profile_ids().len(), 1);
}

fn responding_host(methods: &'static [&str], mut inspect: impl FnMut(usize, &Value) + Send + 'static) -> (Session, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    use crate::frame::{Frame, FrameReader, FrameType, encode_frame};
    use crate::rpc::{Arg, Message, Reply, decode, encode};

    let (host, mut peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let responder = std::thread::spawn(move || {
        let mut reader = FrameReader::default();
        let mut buffer = [0; 4096];
        for (index, expected) in methods.iter().enumerate() {
            let id = index as u32 + 1;
            let frame = loop {
                if let Some(frame) = reader.next_frame().unwrap() {
                    if frame.kind == FrameType::Regular { break frame }
                    continue;
                }
                let n = peer.read(&mut buffer).unwrap();
                assert_ne!(n, 0);
                reader.push(&buffer[..n]);
            };
            let Message::Request { req, method, args, .. } = decode(&frame.data).unwrap() else { panic!("request") };
            assert_eq!(method, *expected);
            let Arg::Json(value) = &args[0] else { panic!("JSON argument") };
            inspect(index, value);
            let mut reply = Vec::new();
            encode_frame(&Frame { kind: FrameType::Regular, id, ack: frame.id, data: encode(&Message::ReplyOk { req, value: Reply::Empty }) }, &mut reply);
            peer.write_all(&reply).unwrap();
        }
    });
    (Session::new(host), responder)
}

fn delta_window(fixture: &Fixture) -> WindowExtensions {
    WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() }
}

fn contributing(id: &str, contributes: Value) -> ScannedExtension {
    ScannedExtension {
        id: id.into(), location: id.into(),
        description: json!({"identifier":{"value":id},"version":"1.0.0","contributes":contributes}).into(),
    }
}

#[test]
fn failed_removal_keeps_the_last_acknowledged_extension() {
    use std::io::Write;
    use crate::frame::{Frame, FrameType, encode_frame};
    use crate::rpc::{Message, Reply, encode};
    let fixture = Fixture::new("failed-host-removal");
    let mut window = delta_window(&fixture);
    let (host, mut peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let mut session = Session::new(host);
    let mut replies = Vec::new();
    for (id, message) in [(1, Message::ReplyOk { req: 1, value: Reply::Empty }), (2, Message::ReplyErr { req: 2, error: None })] {
        encode_frame(&Frame { kind: FrameType::Regular, id, ack: 0, data: encode(&message) }, &mut replies);
    }
    peer.write_all(&replies).unwrap();
    window.run(&mut session, Job::Delta(vec![contributing("p.user", json!({}))], Vec::new())).unwrap();
    let remove = vec!["p.user".to_owned()];
    assert!(window.run(&mut session, Job::Delta(Vec::new(), remove.clone())).is_err());
    assert_eq!(session.applicable_delta(&[], &remove).1, remove);
    assert_eq!(window.running[0].id, "p.user");
    assert_eq!(window.run(&mut session, Job::Delta(Vec::new(), Vec::new())).unwrap()[0].id, "p.user");
}

#[test]
fn revocation_restores_a_retained_zed_language() {
    let fixture = Fixture::new("revoked-language");
    let mut window = delta_window(&fixture);
    let mut zed = contributing("p.zed", json!({"languages":[{"zedName":"Shell Script","id":"shell script","aliases":["Shell Script"]}]}));
    std::sync::Arc::make_mut(&mut zed.description)["zedManifest"] = json!({});
    let shell = contributing("p.shell", json!({"languages":[{"id":"shellscript","aliases":["Shell Script"]}]}));
    let allowed = window.user.allowed.clone();
    let (mut session, responder) = responding_host(&["$deltaExtensions", "$deltaExtensions", "$deltaExtensions"], move |index, delta| {
        let language = &delta["toAdd"][0]["contributes"]["languages"][0];
        if index == 1 {
            assert_eq!(language["id"], "shellscript");
            allowed.set(Some(&json!({"p.shell":false,"*":true})));
        } else if index == 2 {
            assert_eq!(delta["toRemove"], json!([{"value":"p.shell"},{"value":"p.zed"}]));
            assert_eq!(language["id"], "shell script");
            assert_eq!(language["aliases"], json!(["Shell Script"]));
        }
    });
    window.run(&mut session, Job::Delta(vec![zed], Vec::new())).unwrap();
    let running = window.run(&mut session, Job::Delta(vec![shell], Vec::new())).unwrap();
    responder.join().unwrap();
    assert_eq!(running[0].description["contributes"]["languages"][0]["id"], "shell script");
}

#[test]
fn partial_revocation_reports_the_retained_command_schema() {
    let fixture = Fixture::new("revoked-setting");
    let mut window = delta_window(&fixture);
    let command = contributing("p.command", json!({"commands":[{"command":"p.run","title":"Run"}]}));
    let setting = contributing("p.setting", json!({"configuration":{"properties":{"p.enabled":{"type":"boolean","default":true}}}}));
    let allowed = window.user.allowed.clone();
    let (mut session, responder) = responding_host(&["$acceptConfigurationChanged", "$deltaExtensions", "$acceptConfigurationChanged", "$deltaExtensions", "$onFileEvent"], move |index, value| {
        if index == 1 {
            allowed.set(Some(&json!({"p.setting":false,"*":true})));
        } else if index == 4 {
            assert!(value["changed"].as_array().unwrap().iter().any(|uri| uri["path"] == "/keybindings"));
        }
    });
    let settings = config::service::Settings::load(Registry::with_extensions(&[]), fixture.root.clone(), None);
    session.configuration = Some(crate::main_thread_configuration::MainThreadConfiguration::new(std::sync::Arc::new(std::sync::Mutex::new(settings)), false));
    window.run(&mut session, Job::Delta(vec![command, setting], Vec::new())).unwrap();
    responder.join().unwrap();
}

#[test]
fn policy_revoked_during_host_delta_removes_without_activation() {
    let fixture = Fixture::new("in-flight-denial");
    let mut window = delta_window(&fixture);
    let extension = ScannedExtension {
        id: "P.User".into(), location: fixture.root.join("user"),
        description: json!({"identifier":{"value":"P.User"}, "version":"1.0.0", "activationEvents":["*"], "main":"./main.js"}).into(),
    };
    let allowed = window.user.allowed.clone();
    let (mut session, responder) = responding_host(&["$deltaExtensions", "$deltaExtensions"], move |index, delta| {
        if index == 0 {
            assert_eq!(delta["toAdd"][0]["identifier"]["value"], "P.User");
            allowed.set(Some(&json!({"p.user": false})));
        } else {
            assert_eq!(delta["toRemove"], json!([{"value":"P.User"}]));
            assert_eq!(delta["toAdd"], json!([]));
        }
    });
    let running = window.run(&mut session, Job::Delta(vec![extension], Vec::new())).unwrap();
    responder.join().unwrap();
    assert!(running.is_empty() && window.running.is_empty());
}

#[test]
fn revoked_upgrade_restores_the_permitted_running_version() {
    let fixture = Fixture::new("revoked-upgrade");
    let mut window = delta_window(&fixture);
    let allowed = window.user.allowed.clone();
    let (mut session, responder) = responding_host(&["$deltaExtensions", "$deltaExtensions", "$deltaExtensions"], move |index, delta| {
        if index == 1 {
            assert_eq!(delta["toAdd"][0]["version"], "2.0.0");
            allowed.set(Some(&json!({"port.sample": ["1.0.0"]})));
        } else if index == 2 {
            assert_eq!(delta["toRemove"].as_array().unwrap().len(), 1);
            assert_eq!(delta["toRemove"][0]["value"], "Port.Sample");
            assert_eq!(delta["toAdd"][0]["version"], "1.0.0");
        }
    });
    window.run(&mut session, Job::InstallVsix(fixture.vsix("1.0.0", "^1.80.0"))).unwrap();
    let mut upgrade = window.user.prepare_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap().commit(&window.user).unwrap();
    assert!(window.user.removed().unwrap().contains_key("port.sample-1.0.0"));
    std::sync::Arc::make_mut(&mut upgrade.0.description)["activationEvents"] = json!(["*"]);
    let error = window.admit_published(&mut session, upgrade).unwrap_err();
    responder.join().unwrap();
    assert!(matches!(error.downcast_ref(), Some(crate::stores::vscode::InstallError::NotAllowed(_))));
    assert_eq!(window.running.len(), 1);
    assert_eq!(window.running[0].description["version"], "1.0.0");
    assert!(!window.user.removed().unwrap().contains_key("port.sample-1.0.0"));
    let installed = window.user.scan().unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].description["version"], "1.0.0");
    assert!(window.user.allowed.local(&installed[0]).is_ok());
}

#[test]
fn recovery_only_replaces_its_own_published_profile_entry() {
    let fixture = Fixture::new("recovery-profile");
    let user = &fixture.extensions;
    let old = user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let original = user.profile().unwrap().remove(0);
    let (_, change) = user.prepare_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap().commit(user).unwrap();
    let unrelated = profile_entry("Other.Sample", "1.0.0", &user.folder.join("other.sample-1.0.0"), Value::Null);
    let mut entries = vec![change.entry.clone(), unrelated.clone()];
    entries[0]["metadata"]["pinned"] = json!(true);
    user.write_profile(&change.file, &entries).unwrap();
    change.restore(user, &old).unwrap();
    assert_eq!(user.profile().unwrap(), entries);
    assert!(user.removed().unwrap().contains_key("port.sample-1.0.0"));

    entries[0] = change.entry.clone();
    user.write_profile(&change.file, &entries).unwrap();
    change.restore(user, &old).unwrap();
    assert_eq!(user.profile().unwrap(), [original, unrelated]);
}

#[test]
fn policy_revoked_during_recovery_removes_the_restore_without_activation() {
    let fixture = Fixture::new("revoked-restore");
    let mut window = delta_window(&fixture);
    let allowed = window.user.allowed.clone();
    let (mut session, responder) = responding_host(&["$deltaExtensions"; 4], move |index, delta| match index {
        1 => {
            assert_eq!(delta["toAdd"][0]["version"], "2.0.0");
            allowed.set(Some(&json!({"port.sample": ["1.0.0"]})));
        }
        2 => {
            assert_eq!(delta["toAdd"][0]["version"], "1.0.0");
            allowed.set(Some(&json!({"port.sample": false})));
        }
        3 => {
            assert_eq!(delta["toRemove"].as_array().unwrap().len(), 1);
            assert_eq!(delta["toRemove"][0]["value"], "Port.Sample");
            assert_eq!(delta["toAdd"], json!([]));
        }
        _ => {}
    });
    window.run(&mut session, Job::InstallVsix(fixture.vsix("1.0.0", "^1.80.0"))).unwrap();
    std::sync::Arc::make_mut(&mut window.running[0].description)["activationEvents"] = json!(["*"]);
    let error = window.run(&mut session, Job::InstallVsix(fixture.vsix("2.0.0", "^1.80.0"))).unwrap_err();
    drop(session);
    responder.join().unwrap();
    assert!(matches!(error.downcast_ref(), Some(crate::stores::vscode::InstallError::NotAllowed(_))));
    assert!(window.running.is_empty());
    assert!(window.user.removed().unwrap().contains_key("port.sample-1.0.0"));
}

#[test]
fn activated_upgrade_waits_for_restart_without_an_admission_error() {
    let fixture = Fixture::new("activated-upgrade");
    let mut window = delta_window(&fixture);
    let (mut session, responder) = responding_host(&["$deltaExtensions"], |_, _| {});
    window.run(&mut session, Job::InstallVsix(fixture.vsix("1.0.0", "^1.80.0"))).unwrap();
    responder.join().unwrap();
    session.log.activation_started.insert("port.sample".into());
    let running = window.run(&mut session, Job::InstallVsix(fixture.vsix("2.0.0", "^1.80.0"))).unwrap();
    assert_eq!(running[0].description["version"], "1.0.0");
}

#[test]
fn queued_delta_obeys_the_current_allowed_list() {
    use std::io::Write;
    use crate::frame::{Frame, FrameType, encode_frame};
    use crate::rpc::{Message, Reply, encode};
    let fixture = Fixture::new("queued-delta");
    let extension = |id: &str, flag: &str| ScannedExtension {
        id: id.into(), location: fixture.root.join(id), description: json!({"identifier": {"value": id}, "version": "1.0.0", (flag): true}).into(),
    };
    let job = Job::Delta(vec![extension("p.user", "user"), extension("p.builtin", "isBuiltin"), extension("p.dev", "isUnderDevelopment")], Vec::new());
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    window.user.allowed.set(Some(&json!({"p": false})));
    let (host, mut peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let mut reply = Vec::new();
    encode_frame(&Frame { kind: FrameType::Regular, id: 1, ack: 0, data: encode(&Message::ReplyOk { req: 1, value: Reply::Empty }) }, &mut reply);
    peer.write_all(&reply).unwrap();
    let running = window.run(&mut Session::new(host), job).unwrap();
    assert_eq!(running.iter().map(|extension| extension.id.as_str()).collect::<Vec<_>>(), ["p.builtin", "p.dev"]);
}

#[test]
fn allowed_vsix_uses_its_declared_target_platform() {
    let fixture = Fixture::new("allowed-platform");
    let vsix = fixture.root.join("target.vsix");
    let manifest = json!({"name":"sample","publisher":"port","version":"1.0.0","engines":{"vscode":"*"},"__metadata":{"targetPlatform":"linux-x64"}});
    std::fs::write(&vsix, write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
    fixture.extensions.allowed.set(Some(&json!({"port.sample":["1.0.0@linux-x64"]})));
    fixture.extensions.install_vsix(&vsix).unwrap();
    let local = fixture.extensions.scan().unwrap().pop().unwrap();
    assert_eq!(local.description["targetPlatform"], "linux-x64");
    assert!(fixture.extensions.allowed.local(&local).is_ok());
}

#[test]
fn queued_gallery_waiver_expires_before_install() {
    let fixture = Fixture::new("expired-waiver");
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    window.user.allowed.set(Some(&json!({"port": true})));
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..Default::default() };
    let job = Job::InstallGallery { path: fixture.vsix("1.0.0", "^1.80.0"), gallery: Box::new(gallery), waived_by_list: true };
    window.user.allowed.set(Some(&json!("*")));
    let (host, _peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let error = window.run(&mut Session::new(host), job).unwrap_err();
    assert!(error.to_string().contains("publisher trust"));
    assert!(window.user.scan().unwrap().is_empty());
    assert!(window.running.is_empty());
}

#[test]
fn allowed_stable_vsix_ignores_embedded_preview_metadata() {
    let fixture = Fixture::new("stable-vsix");
    let vsix = fixture.root.join("stable.vsix");
    let manifest = json!({"name":"sample","publisher":"port","version":"1.0.0","engines":{"vscode":"*"},"__metadata":{"isPreReleaseVersion":true}});
    std::fs::write(&vsix, write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
    fixture.extensions.allowed.set(Some(&json!({"port.sample":"stable"})));
    fixture.extensions.install_vsix(&vsix).unwrap();
    let local = fixture.extensions.scan().unwrap().pop().unwrap();
    assert!(fixture.extensions.allowed.local(&local).is_ok());
}

#[test]
fn expired_waiver_during_extraction_preserves_the_profile() {
    let fixture = Fixture::new("expired-waiver-commit");
    let user = &fixture.extensions;
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.1.0".into(), target_platform: "universal", ..Default::default() };
    for update in [false, true] {
        if update {
            user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
        }
        let before = std::fs::read(&user.extensions_file).ok();
        user.allowed.set(Some(&json!({"port":true})));
        assert!(user.allowed.waives_publisher_consent(&gallery));
        let (archive, manifest) = read_vsix(&fixture.vsix("1.1.0", "^1.80.0")).unwrap();
        let error = user.install(&manifest, Some(&gallery), true, |temp| {
            archive.extract("extension", temp)?;
            user.allowed.set(None);
            Ok(())
        }).unwrap_err();
        assert_eq!(error.to_string(), EXPIRED_WAIVER);
        assert_eq!(std::fs::read(&user.extensions_file).ok(), before);
        assert!(!user.folder.join("port.sample-1.1.0").exists());
        if update {
            assert_eq!(user.scan().unwrap()[0].location, user.folder.join("port.sample-1.0.0"));
        }
    }
}

#[test]
fn refused_replacement_keeps_the_permitted_running_version() {
    let fixture = Fixture::new("refused-replacement");
    let old = fixture.extensions.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let before = std::fs::read(&fixture.extensions.extensions_file).unwrap();
    let new = fixture.extensions.prepare_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap();
    assert!(fixture.extensions.removed().unwrap().is_empty());
    assert_eq!(fixture.extensions.scan().unwrap()[0].description["version"], "1.0.0");
    let mut window = WindowExtensions { builtins: Vec::new(), running: vec![old.clone()], user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    let (host, _peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    window.user.allowed.set(Some(&json!({"port.sample":["1.0.0"]})));
    assert!(window.admit(&mut Session::new(host), new).is_err());
    assert_eq!(window.running.len(), 1);
    assert_eq!(window.running[0].location, old.location);
    assert_eq!(std::fs::read(&window.user.extensions_file).unwrap(), before);
    assert!(window.user.removed().unwrap().is_empty());
    assert!(!window.user.folder.join("port.sample-2.0.0").exists());
    assert_eq!(window.user.scan().unwrap()[0].location, old.location);
}

#[test]
fn expired_waiver_never_publishes_the_pending_install() {
    let fixture = Fixture::new("expired-after-commit");
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..Default::default() };
    window.user.allowed.set(Some(&json!({"port":true})));
    let pending = window.user.install_gallery_with_consent(&fixture.vsix("1.0.0", "^1.80.0"), &gallery, true).unwrap();
    let location = pending.extension.location.clone();
    assert!(!window.user.extensions_file.exists());
    assert!(fixture.extensions.read_profile_inner(&fixture.extensions.extensions_file, false).unwrap().is_empty());
    assert!(!location.exists());
    window.user.allowed.set(None);
    let (host, _peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    assert_eq!(window.admit(&mut Session::new(host), pending).unwrap_err().to_string(), EXPIRED_WAIVER);
    assert!(!window.user.extensions_file.exists());
    assert!(!location.exists());
    assert!(window.user.removed().unwrap().is_empty());
    assert!(window.user.scan().unwrap().is_empty());
    assert!(window.running.is_empty());
}

#[test]
fn package_flags_cannot_exempt_a_user_extension_after_rescan() {
    use std::io::Write;
    use crate::frame::{Frame, FrameType, encode_frame};
    use crate::rpc::{Message, Reply, encode};
    let fixture = Fixture::new("package-flags");
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: fixture.extensions.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    for name in ["builtin", "dev", "plain"] {
        let mut manifest = json!({"name":name,"publisher":"port","version":"1.0.0","engines":{"vscode":"*"}});
        match name {
            "builtin" => manifest["__metadata"] = json!({"isBuiltin":true}),
            "dev" => manifest["isUnderDevelopment"] = json!(true),
            _ => {}
        }
        let path = fixture.root.join(format!("{name}.vsix"));
        std::fs::write(&path, write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
        window.user.install_vsix(&path).unwrap();
    }
    assert!(window.user.profile().unwrap().iter().all(|entry| entry["metadata"]["isBuiltin"] == false));
    let (host, mut peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let mut replies = Vec::new();
    for id in 1..=2 {
        encode_frame(&Frame { kind: FrameType::Regular, id, ack: 0, data: encode(&Message::ReplyOk { req: id, value: Reply::Empty }) }, &mut replies);
    }
    peer.write_all(&replies).unwrap();
    let mut session = Session::new(host);
    let installed = window.user.scan().unwrap();
    let ids = installed.iter().map(|extension| extension.id.clone()).collect();
    assert_eq!(window.run(&mut session, Job::Delta(installed, Vec::new())).unwrap().len(), 3);
    window.user.allowed.set(Some(&json!({"port":false})));
    assert!(window.run(&mut session, Job::Delta(Vec::new(), ids)).unwrap().is_empty());
    std::fs::remove_file(&window.user.extensions_file).unwrap();
    let rescanned = window.user.scan().unwrap();
    assert_eq!(rescanned.len(), 3);
    assert!(rescanned.iter().all(|extension| extension.description["isUserBuiltin"] == false));
    assert!(window.run(&mut session, Job::Delta(rescanned, Vec::new())).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn changing_policy_does_not_wait_for_install_disk_io() {
    use std::sync::mpsc;
    use std::time::Duration;

    let fixture = Fixture::new("blocked-io");
    let user = &fixture.extensions;
    user.write_profile(&user.extensions_file, &[]).unwrap();
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    // Hold the install inside the removal-list read until the policy writer has completed.
    let pipe = user.folder.join(".obsolete");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    std::thread::scope(|scope| {
        let install = scope.spawn(|| user.install_vsix(&vsix));
        let writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        std::fs::remove_file(&pipe).unwrap();
        let (done, changed) = mpsc::channel();
        scope.spawn(move || {
            user.allowed.set(Some(&json!({"port": false})));
            done.send(()).unwrap();
        });
        let result = changed.recv_timeout(Duration::from_secs(5));
        drop(writer);
        result.expect("policy change blocked on the install");
        assert!(install.join().unwrap().is_err());
    });
    assert!(user.scan().unwrap().is_empty());
    assert!(!user.folder.join("port.sample-1.0.0").exists());
}

#[test]
fn legacy_user_builtin_is_subject_to_policy() {
    let fixture = Fixture::new("legacy-builtin");
    let user = &fixture.extensions;
    user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let mut profile = user.profile().unwrap();
    profile[0]["metadata"]["isBuiltin"] = json!(true);
    user.write_profile(&user.extensions_file, &profile).unwrap();
    let installed = user.scan().unwrap();
    assert_eq!(installed[0].description["isBuiltin"], true);
    assert!(!allowed_extensions::is_exempt(&installed[0]));
    user.allowed.set(Some(&json!({})));
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: user.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    let (host, _peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    assert!(window.run(&mut Session::new(host), Job::Delta(installed, Vec::new())).unwrap().is_empty());
}

#[test]
fn only_gallery_metadata_can_supply_the_publisher_organization() {
    let mut fixture = Fixture::new("publisher-org");
    fixture.extensions.allowed = AllowedExtensions::new(None, &["Microsoft".into()]);
    let user = &fixture.extensions;
    for name in ["top", "embedded"] {
        let mut manifest = json!({"name":name,"publisher":"other","version":"1.0.0","engines":{"vscode":"*"}});
        if name == "top" {
            manifest["publisherDisplayName"] = json!("Microsoft");
        } else {
            manifest["__metadata"] = json!({"publisherDisplayName":"Microsoft"});
        }
        let path = fixture.root.join(format!("{name}.vsix"));
        std::fs::write(&path, write_stored(&[("extension/package.json", manifest.to_string().as_bytes())])).unwrap();
        user.install_vsix(&path).unwrap();
    }
    user.allowed.set(Some(&json!({"microsoft":true})));
    for rebuild in [false, true] {
        if rebuild {
            std::fs::remove_file(&user.extensions_file).unwrap();
        }
        let scanned = user.scan().unwrap();
        assert_eq!(scanned.len(), 2);
        assert!(scanned.iter().all(|extension| user.allowed.local(extension).is_err()));
    }
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), publisher_display_name: "Microsoft".into(), target_platform: "universal", ..Default::default() };
    let trusted = user.install_gallery(&fixture.vsix("1.0.0", "^1.80.0"), &gallery).unwrap();
    assert!(user.allowed.local(&trusted).is_ok());
    assert!(user.allowed.local(&user.scan().unwrap().into_iter().find(|extension| extension.id.eq_ignore_ascii_case("port.sample")).unwrap()).is_ok());
}

#[cfg(unix)]
#[test]
fn waiver_revoked_during_commit_keeps_staged_install_out_of_concurrent_scan() {
    let fixture = Fixture::new("scan-during-commit");
    let user = &fixture.extensions;
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..Default::default() };
    user.allowed.set(Some(&json!({"port":true})));
    let pending = user.install_gallery_with_consent(&fixture.vsix("1.0.0", "^1.80.0"), &gallery, true).unwrap();
    let other = user.clone_for_profile();
    assert!(!user.extensions_file.exists());
    let pipe = user.folder.join(".obsolete");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    std::thread::scope(|scope| {
        let install = scope.spawn(|| pending.commit(user));
        let writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        std::fs::remove_file(&pipe).unwrap();
        let scanned = other.scan().unwrap();
        user.allowed.set(Some(&json!("*")));
        drop(writer);
        assert_eq!(install.join().unwrap().unwrap_err().to_string(), EXPIRED_WAIVER);
        assert!(scanned.is_empty());
    });
    assert!(!user.folder.join(extension_key(&gallery)).exists());
    assert_eq!(std::fs::read_to_string(&user.extensions_file).unwrap(), "[]");
}

#[cfg(unix)]
#[test]
fn waiver_revoked_during_commit_restores_reused_folders_removal_key() {
    let fixture = Fixture::new("obsolete-during-commit");
    let user = &fixture.extensions;
    let gallery = GalleryExtension { id: "port.sample".into(), version: "1.0.0".into(), target_platform: "universal", ..Default::default() };
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    user.allowed.set(Some(&json!({"port":true})));
    let old = user.install_gallery(&vsix, &gallery).unwrap();
    user.uninstall(&gallery.id).unwrap();
    let pending = user.install_gallery_with_consent(&vsix, &gallery, true).unwrap();
    assert!(pending.extracted.is_none());
    let key = extension_key(&gallery);
    assert!(user.removed().unwrap().contains_key(&key));
    // Block the profile read after commit has unmarked the reused folder.
    let pipe = &user.extensions_file;
    std::fs::remove_file(pipe).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(pipe).status().unwrap().success());
    std::thread::scope(|scope| {
        let install = scope.spawn(|| pending.commit(user));
        let writer = std::fs::OpenOptions::new().write(true).open(pipe).unwrap();
        std::fs::remove_file(pipe).unwrap();
        user.write_profile(pipe, &[]).unwrap();
        assert!(!user.removed().unwrap().contains_key(&key));
        user.allowed.set(Some(&json!("*")));
        drop(writer);
        assert_eq!(install.join().unwrap().unwrap_err().to_string(), EXPIRED_WAIVER);
    });
    assert!(old.location.is_dir());
    assert!(user.profile().unwrap().is_empty());
    assert_eq!(user.removed().unwrap().get(&key), Some(&json!(true)));
}

#[cfg(unix)]
#[test]
fn waiver_revoked_during_commit_keeps_the_original_without_publishing() {
    let fixture = Fixture::new("waiver-during-commit");
    let user = &fixture.extensions;
    user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let before = std::fs::read(&user.extensions_file).unwrap();
    let gallery = GalleryExtension { id: "port.sample".into(), version: "2.0.0".into(), target_platform: "universal", ..Default::default() };
    let location = user.folder.join(extension_key(&gallery));
    std::fs::create_dir(&location).unwrap();
    let original = location.join("original");
    std::fs::write(&original, "old").unwrap();
    user.allowed.set(Some(&json!({"port":true})));
    let pending = user.install_gallery_with_consent(&fixture.vsix("2.0.0", "^1.80.0"), &gallery, true).unwrap();
    assert!(original.exists());

    // The removal-list read in commit starts after the initial admission check.
    let pipe = user.folder.join(".obsolete");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    std::thread::scope(|scope| {
        let install = scope.spawn(|| pending.commit(user));
        let writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        std::fs::remove_file(&pipe).unwrap();
        user.allowed.set(Some(&json!("*")));
        drop(writer);
        assert_eq!(install.join().unwrap().unwrap_err().to_string(), EXPIRED_WAIVER);
    });
    assert_eq!(std::fs::read(&user.extensions_file).unwrap(), before);
    assert_eq!(std::fs::read_to_string(original).unwrap(), "old");
    assert!(!location.join("package.json").exists());
    assert!(std::fs::read_dir(&user.folder).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().starts_with('.')));
}

#[cfg(unix)]
#[test]
fn failed_old_version_mark_keeps_the_published_install() {
    let fixture = Fixture::new("failed-old-version-mark");
    let user = &fixture.extensions;
    user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let pending = user.prepare_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap();
    let pipe = user.folder.join(".obsolete");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    std::thread::scope(|scope| {
        let install = scope.spawn(|| pending.commit(user));
        let writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        std::fs::remove_file(&pipe).unwrap();
        // Let unmarking succeed but fail the next read, after publication.
        std::fs::create_dir(&pipe).unwrap();
        drop(writer);
        assert!(install.join().unwrap().is_err());
    });
    assert_eq!(user.profile().unwrap()[0]["version"], "2.0.0");
    assert!(user.folder.join("port.sample-2.0.0/package.json").is_file());
}

#[test]
fn failed_removal_list_commit_restores_the_previous_version() {
    let fixture = Fixture::new("failed-removal-list");
    let user = &fixture.extensions;
    let old = user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let pending = user.prepare_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap();
    std::fs::create_dir(user.folder.join(".obsolete")).unwrap();
    assert!(pending.commit(user).is_err());
    assert_eq!(user.scan().unwrap()[0].location, old.location);
    assert!(!user.folder.join("port.sample-2.0.0").exists());
}

#[test]
fn refusal_survives_cleanup_failure_and_preserves_the_original() {
    let fixture = Fixture::new("backup-restore");
    let user = &fixture.extensions;
    let vsix = fixture.vsix("1.0.0", "^1.80.0");
    let old = user.install_vsix(&vsix).unwrap();
    std::fs::write(old.location.join("original"), "old").unwrap();
    let pending = user.prepare_vsix(&vsix).unwrap();
    // A file can be renamed away, but remove_dir_all then fails.
    let staged = &pending.extracted.as_ref().unwrap().location;
    std::fs::remove_dir_all(staged).unwrap();
    std::fs::write(staged, "file").unwrap();
    user.allowed.set(Some(&json!({})));
    let error = pending.commit(user).unwrap_err();
    assert!(matches!(error.downcast_ref::<crate::stores::vscode::InstallError>(), Some(crate::stores::vscode::InstallError::NotAllowed(_))));
    assert!(error.to_string().contains("cleanup failed"));
    assert_eq!(std::fs::read_to_string(old.location.join("original")).unwrap(), "old");
}

#[test]
fn restores_backup_after_staged_removal_fails() {
    let fixture = Fixture::new("failed-staged-removal");
    let location = fixture.root.join("extension");
    let saved = fixture.root.join("backup");
    std::fs::create_dir(&saved).unwrap();
    std::fs::write(saved.join("main.js"), "original").unwrap();
    // Renaming a regular file succeeds, but removing it as a directory fails.
    std::fs::write(&location, "staged").unwrap();
    let staged = StagedFolder { location: location.clone(), backup: Some(saved) };

    assert!(staged.restore(&fixture.extensions, &location).is_err());
    assert_eq!(std::fs::read_to_string(location.join("main.js")).unwrap(), "original");
}

#[test]
fn queued_refused_replacement_keeps_the_running_version() {
    use std::io::Write;
    use crate::frame::{Frame, FrameType, encode_frame};
    use crate::rpc::{Message, Reply, encode};
    let fixture = Fixture::new("queued-replacement");
    let user = &fixture.extensions;
    let old = user.install_vsix(&fixture.vsix("1.0.0", "^1.80.0")).unwrap();
    let new = user.install_vsix(&fixture.vsix("2.0.0", "^1.80.0")).unwrap();
    let mut window = WindowExtensions { builtins: Vec::new(), running: Vec::new(), user: user.clone_for_profile(), proposed_api: crate::proposed_api::ProposedApi::unbuilt() };
    let (host, mut peer) = crate::ExtensionHost::silent(crate::Inbox::default());
    let mut replies = Vec::new();
    for id in 1..=2 {
        encode_frame(&Frame { kind: FrameType::Regular, id, ack: 0, data: encode(&Message::ReplyOk { req: id, value: Reply::Empty }) }, &mut replies);
    }
    peer.write_all(&replies).unwrap();
    let mut session = Session::new(host);
    window.run(&mut session, Job::Delta(vec![old], vec![])).unwrap();
    user.allowed.set(Some(&json!({"port.sample":["1.0.0"]})));
    let running = window.run(&mut session, Job::Delta(vec![new], vec!["port.sample".into()])).unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].description["version"], "1.0.0");
}
