//! Which extension host runs an extension in a remote window, and the remote host's extensions and init data
//! (P2 of port/notes.md "Remote (proposal)"): extensionsUtil.ts `getExtensionKind`, extensionRunningLocationTracker.ts
//! `_pickRunningLocation`, remoteExtensionHost.ts `_createExtHostInitData`, and the remote extensions' contributions in
//! the workbench (abstractExtensionService.ts `_doHandleExtensionPoints` over the local and the remote extensions).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use exthost::scan::ScannedExtension;
use serde_json::{Value, json};

/// `ExtensionKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ui,
    Workspace,
    Web,
}

/// extensionsUtil.ts `getExtensionKind` without the product's overrides: the manifest's `extensionKind`, else
/// `workspace` (and `web` with a `browser` entry) for code, `web` for browser-only code, and anywhere for an extension
/// without code.
pub fn extension_kinds(manifest: &Value) -> Vec<Kind> {
    let parse = |kind: &Value| match kind.as_str() {
        Some("ui") => Some(Kind::Ui),
        Some("workspace") => Some(Kind::Workspace),
        Some("web") => Some(Kind::Web),
        _ => None,
    };
    match &manifest["extensionKind"] {
        Value::String(_) => return parse(&manifest["extensionKind"]).into_iter().collect(),
        Value::Array(kinds) if !kinds.is_empty() => return kinds.iter().filter_map(parse).collect(),
        _ => {}
    }
    let has_main = manifest.get("main").is_some();
    let has_browser = manifest.get("browser").is_some();
    match (has_main, has_browser) {
        (true, true) => vec![Kind::Workspace, Kind::Web],
        (true, false) => vec![Kind::Workspace],
        (false, true) => vec![Kind::Web],
        // extensionsUtil.ts: an extension pack or a declarative extension runs where it is installed.
        (false, false) => vec![Kind::Ui, Kind::Workspace, Kind::Web],
    }
}

/// `ExtensionRunningLocation` of a remote window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Local,
    Remote,
    None,
}

/// extensionRunningLocationTracker.ts `_pickRunningLocation` of a desktop remote window: the first kind with an
/// installation of its side.
pub fn pick_running_location(kinds: &[Kind], installed_locally: bool, installed_remotely: bool) -> Location {
    for kind in kinds {
        match kind {
            Kind::Ui if installed_locally => return Location::Local,
            Kind::Workspace if installed_remotely => return Location::Remote,
            _ => {}
        }
    }
    Location::None
}

/// The local host of a remote window runs the local extensions whose kinds put them on the user's machine. Before the
/// connection the remote installation is not known: a `workspace` extension is taken to be installed there too.
pub fn runs_on_local_host(extension: &ScannedExtension, installed: Option<&HashSet<String>>) -> bool {
    let remote = installed.is_none_or(|ids| ids.contains(&extension.id.to_lowercase()));
    pick_running_location(&extension_kinds(&extension.description), true, remote) == Location::Local
}

/// The remote extensions the remote host runs: those whose kinds pick the remote side, given the local ones.
pub fn runs_on_remote_host(extension: &Value, local_ids: &HashSet<String>) -> bool {
    let id = identifier(extension).to_lowercase();
    pick_running_location(&extension_kinds(extension), local_ids.contains(&id), true) == Location::Remote
}

/// extensions.ts `isResolverExtension`: the extension resolves `authority`'s remote name, so it runs whatever the
/// workspace trust, as the window cannot connect without it.
pub fn is_resolver_for(extension: &ScannedExtension, authority: Option<&str>) -> bool {
    let Some(authority) = authority else { return false };
    let event = format!("onResolveRemoteAuthority:{}", crate::remote_authority::remote_name(authority));
    extension.description["activationEvents"].as_array().into_iter().flatten().any(|activation| activation.as_str() == Some(event.as_str()))
}

/// `IExtensionDescription.identifier.value`.
pub fn identifier(description: &Value) -> &str {
    description["identifier"]["value"].as_str().or_else(|| description["identifier"].as_str()).unwrap_or_default()
}

/// The remote scan's descriptions as the session's extensions; `location` is the path on the server.
pub fn scanned(descriptions: &[Value]) -> Vec<ScannedExtension> {
    descriptions
        .iter()
        .map(|description| ScannedExtension {
            id: identifier(description).to_owned(),
            location: PathBuf::from(location(description).path),
            description: Arc::new(description.clone()),
        })
        .collect()
}

/// remoteExtensionHost.ts `_createExtHostInitData` over the local host's init data: the server's paths, the server's
/// process as the parent (the host exits when it is gone), `isRemote` with the connection, and the extensions of this
/// host. `autoStart` stays false: the session sends `$startExtensionHost` as for the local host.
pub fn remote_init_data(init: &mut Value, environment: &remote::environment::Environment, authority: &str, address: &remote::connection::Address) {
    init["parentPid"] = json!(environment.pid());
    for key in ["appRoot", "globalStorageHome", "workspaceStorageHome"] {
        init["environment"][key] = environment.uri(key).clone();
    }
    init["logsLocation"] = environment.uri("extensionHostLogsPath").clone();
    init["remote"] = json!({
        "isRemote": true,
        "authority": authority,
        // `RemoteConnectionType.WebSocket` (0).
        "connectionData": { "connectTo": { "type": 0, "host": address.host, "port": address.port }, "connectionToken": address.connection_token },
    });
    init["consoleForward"] = json!({ "includeStack": false, "logNative": false });
}

/// The extensions whose contributions a connected remote window reads (abstractExtensionService.ts
/// `_doHandleExtensionPoints` of the running extensions): the ids installed on the server and its extensions the remote
/// host runs, each readable on this machine.
#[derive(Clone, Default)]
pub struct RemoteContributions {
    pub installed: HashSet<String>,
    pub running: Vec<ScannedExtension>,
}

/// The workbench's running extensions in a connected remote window: the local ones whose kinds keep them on this
/// machine, then the remote host's; a local extension that runs on neither side (a `workspace` one the server lacks)
/// contributes nothing, as upstream registers only running extensions.
pub fn merge(local: &[ScannedExtension], remote: &RemoteContributions) -> Vec<ScannedExtension> {
    let mut merged: Vec<ScannedExtension> = local
        .iter()
        .filter(|extension| runs_on_local_host(extension, Some(&remote.installed)))
        .cloned()
        .collect();
    let ids: HashSet<String> = merged.iter().map(|extension| extension.id.to_lowercase()).collect();
    merged.extend(remote.running.iter().filter(|extension| !ids.contains(&extension.id.to_lowercase())).cloned());
    merged
}

/// Where the copies of a server's extension files go: `<user data>/CachedRemoteExtensions/<authority hash>`.
pub fn contributions_cache(user_data: &Path, authority: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    authority.hash(&mut hasher);
    user_data.join("CachedRemoteExtensions").join(format!("{:016x}", hasher.finish()))
}

/// The marker of a complete copy.
const COMPLETE: &str = ".rscode-complete-v2";
/// The extension files the readers of contributions open: grammars, language configurations, themes and their fonts,
/// snippets, icons, walkthrough media.
const COPIED_EXTENSIONS: [&str; 15] = ["json", "jsonc", "plist", "tmlanguage", "tmtheme", "code-snippets", "svg", "png", "jpg", "jpeg", "gif", "webp", "woff", "woff2", "ttf"];
/// A file larger than this is not copied.
const MAX_COPIED_SIZE: usize = 16 << 20;

/// Validates that an extension cache folder name is a single safe path component across POSIX and Windows.
/// Guards against path traversal (`..`, `/`, `\`), NUL/control characters, Windows drive prefixes (`C:`),
/// invalid filename chars (`: * ? " < > |`), trailing dots/spaces, and Windows reserved device names.
fn is_safe_folder_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.ends_with(['.', ' ']) {
        return false;
    }
    if name.bytes().any(|b| b < 0x20 || matches!(b, b'/' | b'\\' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|')) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Validates a single relative file path segment inside a copied extension directory.
fn is_safe_relative_segment(segment: &str) -> bool {
    !segment.is_empty() && segment != "." && segment != ".." && is_safe_folder_name(segment)
}

/// Normalizes a relative `Path` to forward slashes (`/`) for sending to the remote Linux server's `fs.read_file`.
fn remote_relative_path(file: &Path) -> String {
    file.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// A string of a manifest or a theme file that names a file of the extension, relative to `base` (a folder inside it):
/// relative, inside the extension's folder, with an extension the readers open.
fn relative_file(base: &Path, value: &str) -> Option<PathBuf> {
    if value.len() > 512 || value.contains("://") || value.starts_with(['$', '#', '/', '\\']) || value.contains('\\') || value.contains('\0') {
        return None;
    }
    let path = base.join(value);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !COPIED_EXTENSIONS.contains(&extension.as_str()) && extension != "md" {
        return None;
    }
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let text = part.to_str()?;
                if !is_safe_relative_segment(text) {
                    return None;
                }
                normal.push(part);
            }
            Component::ParentDir if normal.pop() => {}
            _ => return None,
        }
    }
    (!normal.as_os_str().is_empty()).then_some(normal)
}

/// Every file `value` names, relative to `base`.
fn named_files(value: &Value, base: &Path, files: &mut Vec<PathBuf>) {
    match value {
        Value::String(text) => files.extend(relative_file(base, text)),
        Value::Array(items) => items.iter().for_each(|item| named_files(item, base, files)),
        // A command title such as `Run README.md` is text. Whitespace itself is valid in paths.
        Value::Object(map) => map.iter().filter(|(key, item)| !item.is_string() || !matches!(key.as_str(), "title" | "label" | "description")).for_each(|(_, item)| named_files(item, base, files)),
        _ => {}
    }
}

/// Copies the files the contributions of `description` read from the server into `target`, then follows the files a
/// copied theme names (`include`, `tokenColors`, fonts, `iconPath`) relative to it. A file the server does not have is
/// skipped, as a local reader skips it; a lost connection leaves the copy incomplete, so the next connection copies again.
fn copy_extension(fs: &mut dyn files::FileSystem, source: &files::Resource, description: &Value, target: &Path) -> anyhow::Result<()> {
    let mut queue = Vec::new();
    named_files(&description["contributes"], Path::new(""), &mut queue);
    named_files(&description["icon"], Path::new(""), &mut queue);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut budget = 2000;
    while let Some(file) = queue.pop() {
        if !seen.insert(file.clone()) || budget == 0 {
            continue;
        }
        budget -= 1;
        let relative_remote = remote_relative_path(&file);
        if relative_remote.is_empty() {
            continue;
        }
        let path = target.join(&file);
        if !path.starts_with(target) || path == target {
            continue;
        }
        let resource = files::Resource { path: format!("{}/{}", source.path.trim_end_matches('/'), relative_remote), ..source.clone() };
        let content = match fs.read_file(&resource, &|| false) {
            Ok(content) => content,
            // A provider error (`EntryNotFound (FileSystemError)`, `FileIsADirectory`): the extension lacks the file.
            Err(error) if error.name.contains("FileSystemError") || error.name.contains("ENOENT") || error.name.contains("EISDIR") => continue,
            Err(error) => anyhow::bail!("{}: {}", resource.path, error.message),
        };
        if content.len() > MAX_COPIED_SIZE {
            continue;
        }
        std::fs::create_dir_all(path.parent().expect("a file inside the copy"))?;
        std::fs::write(&path, &content)?;
        if file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc"))
            && let Ok(text) = std::str::from_utf8(&content)
            && let Ok(json) = serde_json::from_str::<Value>(&crate::theme::strip_jsonc(text))
        {
            named_files(&json, file.parent().unwrap_or(Path::new("")), &mut queue);
        }
    }
    std::fs::create_dir_all(target)?;
    std::fs::write(target.join(COMPLETE), b"")?;
    Ok(())
}

/// The remote host's extensions as the workbench reads them: a server extension whose id and version a local
/// extension has is read from the local one (the server's built-ins are the app's), the others from copies of their
/// files in `cache`, made once per version. Runs off the window's thread: it reads the server.
pub fn remote_contributions(fs: &mut dyn files::FileSystem, installed: &[Value], running: &[Value], local: &[ScannedExtension], cache: &Path) -> RemoteContributions {
    let local_versions: HashMap<(String, String), &ScannedExtension> = local.iter().map(|extension| ((extension.id.to_lowercase(), extension.description["version"].as_str().unwrap_or_default().to_owned()), extension)).collect();
    let mut contributions = RemoteContributions { installed: installed.iter().map(|extension| identifier(extension).to_lowercase()).collect(), running: Vec::new() };
    for description in running {
        let id = identifier(description).to_owned();
        let version = description["version"].as_str().unwrap_or_default().to_owned();
        if let Some(local) = local_versions.get(&(id.to_lowercase(), version.clone())) {
            contributions.running.push(ScannedExtension { id, location: local.location.clone(), description: Arc::new(description.clone()) });
            continue;
        }
        let folder_name = format!("{}-{version}", id.to_lowercase());
        if !is_safe_folder_name(&folder_name) {
            eprintln!("[remote] skipping extension with disallowed folder name: {id:?} / {version:?}");
            continue;
        }
        let target = cache.join(folder_name);
        if !target.starts_with(cache) || target == cache {
            continue;
        }
        if !target.join(COMPLETE).is_file() {
            let source = location(description);
            if let Err(error) = copy_extension(fs, &source, description, &target) {
                eprintln!("[remote] copying the contributions of {id}: {error:#}");
                continue;
            }
        }
        contributions.running.push(ScannedExtension { id, location: target, description: Arc::new(description.clone()) });
    }
    contributions
}

/// `IExtensionDescription.extensionLocation` of a remote scan: a `vscode-remote` uri.
pub fn location(description: &Value) -> files::Resource {
    let text = |key: &str| description["extensionLocation"][key].as_str().unwrap_or_default().to_owned();
    files::Resource { scheme: text("scheme"), authority: text("authority"), path: text("path"), query: String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_manifest_then_its_code() {
        assert_eq!(extension_kinds(&json!({ "extensionKind": ["ui", "workspace"], "main": "x" })), [Kind::Ui, Kind::Workspace]);
        assert_eq!(extension_kinds(&json!({ "extensionKind": "workspace" })), [Kind::Workspace]);
        assert_eq!(extension_kinds(&json!({ "main": "x" })), [Kind::Workspace]);
        assert_eq!(extension_kinds(&json!({ "main": "x", "browser": "y" })), [Kind::Workspace, Kind::Web]);
        assert_eq!(extension_kinds(&json!({ "contributes": {} })), [Kind::Ui, Kind::Workspace, Kind::Web]);
    }

    /// extensionRunningLocationTracker.test.ts's cases of a desktop remote window.
    #[test]
    fn the_first_kind_with_an_installation_picks_the_side() {
        use Kind::*;
        assert_eq!(pick_running_location(&[Ui, Workspace], true, true), Location::Local);
        assert_eq!(pick_running_location(&[Workspace, Ui], true, true), Location::Remote);
        assert_eq!(pick_running_location(&[Workspace], true, false), Location::None);
        assert_eq!(pick_running_location(&[Ui, Workspace], false, true), Location::Remote);
        assert_eq!(pick_running_location(&[Web], true, true), Location::None);
    }

    #[test]
    fn a_resolver_runs_locally_and_a_language_server_remotely() {
        let resolver = ScannedExtension { id: "jeanp413.open-remote-ssh".into(), location: PathBuf::new(), description: Arc::new(json!({ "extensionKind": ["ui"], "main": "x" })) };
        let server = ScannedExtension { id: "rust-lang.rust-analyzer".into(), location: PathBuf::new(), description: Arc::new(json!({ "main": "x" })) };
        assert!(runs_on_local_host(&resolver, None));
        assert!(!runs_on_local_host(&server, None));
        let local: HashSet<String> = ["vscode.theme-defaults".to_owned()].into();
        assert!(runs_on_remote_host(&json!({ "identifier": { "value": "vscode.git" }, "main": "x" }), &local));
        assert!(!runs_on_remote_host(&json!({ "identifier": { "value": "vscode.theme-defaults" }, "contributes": {} }), &local));
    }

    /// extensionService.ts in a remote window: a `ui` extension stays local, a `workspace` one the server has runs
    /// there, one it lacks runs nowhere, and a server-only one joins.
    #[test]
    fn a_remote_window_reads_the_contributions_of_the_extensions_each_side_runs() {
        let local = |id: &str, description: Value| ScannedExtension { id: id.into(), location: PathBuf::from(format!("/local/{id}")), description: Arc::new(description) };
        let locals = vec![local("pub.theme", json!({ "contributes": {} })), local("pub.ui", json!({ "extensionKind": ["ui"], "main": "x" })), local("pub.lang", json!({ "main": "x" })), local("pub.local-only", json!({ "main": "x" }))];
        let remote = RemoteContributions {
            installed: ["pub.lang", "pub.server-only"].map(String::from).into(),
            running: vec![ScannedExtension { id: "pub.lang".into(), location: "/cache/lang".into(), description: Arc::new(json!({ "main": "x" })) }, ScannedExtension { id: "pub.server-only".into(), location: "/cache/server-only".into(), description: Arc::new(json!({ "main": "x" })) }],
        };
        let merged: Vec<(String, PathBuf)> = merge(&locals, &remote).into_iter().map(|extension| (extension.id, extension.location)).collect();
        assert_eq!(merged, [("pub.theme".into(), "/local/pub.theme".into()), ("pub.ui".into(), "/local/pub.ui".into()), ("pub.lang".into(), "/cache/lang".into()), ("pub.server-only".into(), "/cache/server-only".into())]);
    }

    /// A server with files: `read_file` counts its calls.
    struct Server {
        files: HashMap<String, Vec<u8>>,
        reads: usize,
    }

    impl files::FileSystem for Server {
        fn capabilities(&mut self, _: &str) -> Option<u32> {
            Some(0)
        }
        fn stat(&mut self, _: &files::Resource) -> files::Result<files::Stat> {
            Err(files::plain_error("not used"))
        }
        fn read_dir(&mut self, _: &files::Resource) -> files::Result<Vec<(String, u32)>> {
            Err(files::plain_error("not used"))
        }
        fn read_file(&mut self, resource: &files::Resource, _: &dyn Fn() -> bool) -> files::Result<Vec<u8>> {
            self.reads += 1;
            self.files.get(&resource.path).cloned().ok_or_else(|| files::FileError { name: "EntryNotFound (FileSystemError)".into(), message: resource.path.clone(), operation: None })
        }
        fn write_file(&mut self, _: &files::Resource, _: &[u8], _: bool, _: bool) -> files::Result<()> {
            Err(files::plain_error("not used"))
        }
        fn mkdir(&mut self, _: &files::Resource) -> files::Result<()> {
            Err(files::plain_error("not used"))
        }
        fn delete(&mut self, _: &files::Resource, _: bool, _: bool) -> files::Result<()> {
            Err(files::plain_error("not used"))
        }
        fn rename(&mut self, _: &files::Resource, _: &files::Resource, _: bool) -> files::Result<()> {
            Err(files::plain_error("not used"))
        }
        fn copy(&mut self, _: &files::Resource, _: &files::Resource, _: bool) -> files::Result<()> {
            Err(files::plain_error("not used"))
        }
    }

    #[test]
    fn the_files_of_a_server_extension_are_copied_once_per_version() {
        let dir = std::env::temp_dir().join(format!("rscode-remote-contributions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = "/home/u/.rscode-server/extensions/pub.lang-1.0.0";
        let file = |path: &str, text: &str| (format!("{root}/{path}"), text.as_bytes().to_vec());
        let mut server = Server {
            files: [
                file("syntaxes/lang.tmLanguage.json", "{}"),
                file("language-configuration.json", "{}"),
                file("themes/dark.json", r#"{ // a comment
                    "include": "./base.json", "tokenColors": "../tm/dark.tmTheme" }"#),
                file("themes/base.json", "{}"),
                file("tm/dark.tmTheme", "<plist/>"),
                file("icons/theme.json", r#"{ "fonts": [{ "src": [{ "path": "./font.woff" }] }], "iconDefinitions": { "title": { "iconPath": "./images/file.svg" }, "label": { "iconPath": "./label.svg" }, "description": { "iconPath": "./description.svg" }, "a": { "iconPath": "../../outside.svg" } } }"#),
                file("icons/font.woff", "woff"),
                file("icons/images/file.svg", "title"),
                file("icons/label.svg", "label"),
                file("icons/description.svg", "description"),
            ]
            .into(),
            reads: 0,
        };
        let description = json!({
            "identifier": { "value": "pub.lang" },
            "version": "1.0.0",
            "main": "./out/main.js",
            "extensionLocation": { "scheme": "vscode-remote", "authority": "ssh-remote+h", "path": root },
            "contributes": {
                "commands": [{ "command": "lang.run", "title": "Run README.md", "category": "Lang" }],
                "grammars": [{ "language": "lang", "scopeName": "source.lang", "path": "./syntaxes/lang.tmLanguage.json" }],
                "languages": [{ "id": "lang", "configuration": "./language-configuration.json" }],
                "themes": [{ "label": "Dark", "uiTheme": "vs-dark", "path": "./themes/dark.json" }],
                "iconThemes": [{ "id": "icons", "path": "./icons/theme.json" }],
                "snippets": [{ "language": "lang", "path": "./snippets/missing.code-snippets" }],
                "jsonValidation": [{ "fileMatch": "x.json", "url": "https://example.com/schema.json" }],
            },
        });
        let cache = dir.join("cache");
        let contributions = remote_contributions(&mut server, std::slice::from_ref(&description), std::slice::from_ref(&description), &[], &cache);
        let copy = cache.join("pub.lang-1.0.0");
        assert_eq!(contributions.running[0].location, copy);
        for path in ["syntaxes/lang.tmLanguage.json", "language-configuration.json", "themes/dark.json", "themes/base.json", "tm/dark.tmTheme", "icons/theme.json", "icons/font.woff", "icons/images/file.svg", "icons/label.svg", "icons/description.svg"] {
            assert!(copy.join(path).is_file(), "{path}");
        }
        assert!(!copy.join("snippets").exists());
        assert!(!dir.join("outside.svg").exists());
        // The next connection reads the copy; a local extension of the same version is read where it is.
        let reads = server.reads;
        remote_contributions(&mut server, std::slice::from_ref(&description), std::slice::from_ref(&description), &[], &cache);
        assert_eq!(server.reads, reads);
        let local = ScannedExtension { id: "pub.lang".into(), location: "/app/extensions/lang".into(), description: Arc::new(json!({ "version": "1.0.0" })) };
        let contributions = remote_contributions(&mut server, std::slice::from_ref(&description), std::slice::from_ref(&description), &[local], &dir.join("other"));
        assert_eq!(contributions.running[0].location, PathBuf::from("/app/extensions/lang"));
        assert_eq!(server.reads, reads);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remote_command_only_extension_needs_no_files() {
        let dir = std::env::temp_dir().join(format!("rscode-remote-no-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut server = Server { files: HashMap::new(), reads: 0 };
        let description = json!({
            "identifier": { "value": "pub.commands" }, "version": "1.0.0",
            "contributes": { "commands": [{ "command": "pub.run", "title": "Run README.md" }] },
        });
        let extensions = std::slice::from_ref(&description);
        let contributions = remote_contributions(&mut server, extensions, extensions, &[], &dir);
        assert_eq!(server.reads, 0);
        assert_eq!(contributions.running.len(), 1);
        assert!(contributions.running[0].location.join(COMPLETE).is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn disallowed_extension_folder_names_are_rejected() {
        for bad in ["", ".", "..", "../evil", "a/b", "a\\b", "C:evil", "CON", "prn", "AUX.txt", "NUL", "COM1", "lpt9.json", "foo.", "foo ", "bad\0name", "bad:name", "bad*name", "bad?name"] {
            assert!(!is_safe_folder_name(bad), "expected reject for {bad:?}");
        }
        for good in ["pub.lang-1.0.0", "jeanp413.open-remote-ssh-0.6.2", "한글.확장-1.0.0"] {
            assert!(is_safe_folder_name(good), "expected accept for {good:?}");
        }
    }

    #[test]
    fn remote_paths_use_forward_slashes_and_handle_spaces_and_unicode() {
        let mut path = PathBuf::new();
        path.push("themes");
        path.push("한글 테마");
        path.push("my dark theme.json");
        assert_eq!(remote_relative_path(&path), "themes/한글 테마/my dark theme.json");
        assert!(relative_file(Path::new(""), r"..\..\outside.json").is_none());
        assert!(relative_file(Path::new(""), "C:/windows/system32/evil.json").is_none());
        assert!(relative_file(Path::new(""), "./themes/한글 테마/dark theme.json").is_some());
        assert_eq!(relative_file(Path::new(""), "themes/My Theme.json"), Some(PathBuf::from("themes/My Theme.json")));
        assert_eq!(relative_file(Path::new(""), "My Theme.json"), Some(PathBuf::from("My Theme.json")));
        assert!(relative_file(Path::new(""), "../My Theme.json").is_none());
        assert!(relative_file(Path::new(""), "./CON.json").is_none());
    }

    #[test]
    fn traversal_extension_id_and_unicode_cache_paths() {
        let dir = std::env::temp_dir().join(format!("rscode-remote-sec-한글 테스트-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        let root = "/home/rscode/.rscode-server/extensions/한글.확장-1.0.0";
        let mut server = Server {
            files: [(format!("{root}/themes/한글 테마/my dark.json"), b"{}".to_vec())].into(),
            reads: 0,
        };
        let evil = json!({
            "identifier": { "value": "../../evil" },
            "version": "1.0.0",
            "extensionLocation": { "scheme": "vscode-remote", "authority": "ssh-remote+h", "path": "/tmp/evil" },
            "contributes": { "themes": [{ "path": "./themes/evil.json" }] },
        });
        let good = json!({
            "identifier": { "value": "한글.확장" },
            "version": "1.0.0",
            "extensionLocation": { "scheme": "vscode-remote", "authority": "ssh-remote+h", "path": root },
            "contributes": { "themes": [{ "path": "themes/한글 테마/my dark.json" }] },
        });
        let contributions = remote_contributions(&mut server, &[evil.clone(), good.clone()], &[evil, good], &[], &cache);
        assert_eq!(contributions.running.len(), 1);
        assert!(cache.join("한글.확장-1.0.0/themes/한글 테마/my dark.json").is_file());
        assert!(!dir.parent().unwrap().join("evil-1.0.0").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remote_init_data_serializes_non_null_extensions() {
        let dir = std::env::temp_dir().join(format!("rscode-remote-init-{}", std::process::id()));
        let extension = ScannedExtension {
            id: "pub.sample".into(),
            location: "/home/rscode/.rscode-server/extensions/pub.sample-1.0.0".into(),
            description: Arc::new(json!({
                "identifier": { "value": "pub.sample" },
                "name": "sample",
                "publisher": "pub",
                "version": "1.0.0",
                "main": "./out/extension.js",
                "activationEvents": ["onStartupFinished"],
                "extensionLocation": { "scheme": "vscode-remote", "authority": "ssh-remote+host", "path": "/home/rscode/.rscode-server/extensions/pub.sample-1.0.0" },
            })),
        };
        let paths = exthost::session::SessionPaths { app_root: &dir, user_data: &dir, workspace: None };
        let mut init = exthost::session::init_data(&paths, std::slice::from_ref(&extension), "1.151.0");
        assert!(init.fields["extensions"].is_null());
        let environment = remote::environment::Environment(json!({
            "pid": 1234,
            "appRoot": { "scheme": "vscode-remote", "authority": "ssh-remote+host", "path": "/home/rscode/.rscode-server/bin/test" },
            "globalStorageHome": { "scheme": "vscode-remote", "authority": "ssh-remote+host", "path": "/home/rscode/.rscode-server/data/User/globalStorage" },
            "workspaceStorageHome": { "scheme": "vscode-remote", "authority": "ssh-remote+host", "path": "/home/rscode/.rscode-server/data/User/workspaceStorage" },
            "extensionHostLogsPath": { "scheme": "vscode-remote", "authority": "ssh-remote+host", "path": "/home/rscode/.rscode-server/data/logs/exthost" },
        }));
        let address = remote::connection::Address { host: "127.0.0.1".into(), port: 3813, connection_token: Some("tok".into()) };
        remote_init_data(&mut init.fields, &environment, "ssh-remote+host", &address);
        let serialized = serde_json::to_value(&init).expect("serialize InitData");
        assert_eq!(serialized["extensions"]["versionId"], 1);
        assert_eq!(serialized["extensions"]["allExtensions"].as_array().map(Vec::len), Some(1));
        assert_eq!(serialized["extensions"]["myExtensions"].as_array().map(Vec::len), Some(1));
        assert!(serialized["extensions"]["activationEvents"].as_object().is_some_and(|map| !map.is_empty()));
        assert_eq!(serialized["remote"]["isRemote"], true);
        assert_eq!(serialized["remote"]["authority"], "ssh-remote+host");
    }
}
