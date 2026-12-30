//! allowedExtensionsService.ts: the `extensions.allowed` setting and its `AllowedExtensions` policy, the list of the
//! extensions, publishers and versions a user or an organization lets install and run. The setting's value is an
//! object from an extension id, a publisher or `*` to `true`, `false`, `"stable"` or a list of versions
//! (`"1.2.3"`, `"1.2.3@linux-x64"`); any other value, and `{ "*": true }` alone, allows every extension.
//!
//! One list answers every caller of a process: the installs (`extension_management.rs::UserExtensions`), the store
//! lookups (`stores`) and the workbench's enablement. It is a shared handle, so a change of the setting reaches the
//! copies other threads hold.

use std::sync::{Arc, PoisonError, RwLock};

use serde_json::{Map, Value};

use crate::extension_validator::semver_version;
use crate::scan::ScannedExtension;
use crate::stores::{GalleryExtension, UNDEFINED, UNIVERSAL};

/// extensionEnablementService.ts exempts system extensions and development paths.
pub fn is_exempt(extension: &ScannedExtension) -> bool {
    let description = &extension.description;
    (description["isBuiltin"] == true && description["isUserBuiltin"] != true) || description["isUnderDevelopment"] == true
}

/// `AllowedExtensionsConfigKey`.
pub const SETTING: &str = "extensions.allowed";

/// `createCommandUri('workbench.action.openSettings', { query: '@id:extensions.allowed' }).toString()`: the arguments
/// are encoded once by `createCommandUri` and once more as the URI's query.
const SETTINGS_LINK: &str = "command:workbench.action.openSettings?%255B%257B%2522query%2522%253A%2522%2540id%253Aextensions.allowed%2522%257D%255D";

/// What `isAllowed` is asked about. The publisher is the id up to its first `.`, as upstream reads it for an
/// extension that is neither a gallery nor a local one: the port's ids are always `<publisher>.<name>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Candidate<'a> {
    pub id: &'a str,
    /// Stands in for the publisher when product.json `extensionPublisherOrgs` names it.
    pub publisher_display_name: Option<&'a str>,
    /// `None` is upstream's `'*'`: no version is asked about, so a list of versions allows it.
    pub version: Option<&'a str>,
    pub pre_release: bool,
    /// `None` is `TargetPlatform.UNIVERSAL`, which any platform of a listed version allows.
    pub target_platform: Option<&'a str>,
}

/// Why `isAllowed` refuses: upstream's messages, each a clause that follows "This extension cannot be installed
/// because" or "This extension is disabled because".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAllowed {
    Extension,
    PreRelease,
    /// The version asked about.
    Version(String),
    /// The publisher's key in the list.
    Publisher(String),
    PublisherPreRelease(String),
}

impl NotAllowed {
    /// The message's key in upstream's `vs/platform/extensionManagement/common/allowedExtensionsService` and its
    /// English text.
    pub fn text(&self) -> (&'static str, &'static str) {
        match self {
            NotAllowed::Extension => ("specific extension not allowed", "it is not in the [allowed list]({0})"),
            NotAllowed::PreRelease => ("extension prerelease not allowed", "the pre-release versions of this extension are not in the [allowed list]({0})"),
            NotAllowed::Version(_) => ("specific version of extension not allowed", "the version {0} of this extension is not in the [allowed list]({1})"),
            NotAllowed::Publisher(_) => ("publisher not allowed", "the extensions from this publisher are not in the [allowed list]({1})"),
            NotAllowed::PublisherPreRelease(_) => ("prerelease versions from this publisher not allowed", "the pre-release versions from this publisher are not in the [allowed list]({1})"),
        }
    }

    /// The arguments `nls.localize` gets, the link to the setting last.
    pub fn arguments(&self) -> Vec<&str> {
        match self {
            NotAllowed::Extension | NotAllowed::PreRelease => vec![SETTINGS_LINK],
            NotAllowed::Version(first) | NotAllowed::Publisher(first) | NotAllowed::PublisherPreRelease(first) => vec![first, SETTINGS_LINK],
        }
    }
}

/// The English message, a markdown clause, for the CLI and for the errors of an install on the host thread.
impl std::fmt::Display for NotAllowed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut message = self.text().1.to_owned();
        for (index, argument) in self.arguments().iter().enumerate() {
            message = message.replace(&format!("{{{index}}}"), argument);
        }
        formatter.write_str(&message)
    }
}

/// `abstractExtensionManagementService.ts` `canInstall` and `extensionManagementService.ts` `install(vsix)`: the error
/// of an install the list refuses.
pub const CANNOT_INSTALL: &str = "This extension cannot be installed because {0}";

#[derive(Debug, Default)]
pub(crate) struct List {
    /// `allowedExtensionsConfigValue`: the entries by lower-case key, `None` when every extension is allowed.
    entries: Option<Map<String, Value>>,
    /// product.json `extensionPublisherOrgs`, lower-case.
    publisher_orgs: Vec<String>,
}

/// `IAllowedExtensionsService`. A clone is the same list: `set` on one changes what every clone answers.
#[derive(Debug, Clone, Default)]
pub struct AllowedExtensions(Arc<RwLock<Arc<List>>>);

impl AllowedExtensions {
    pub fn vsix(&self, id: &str, manifest: &Value) -> Result<(), NotAllowed> {
        self.list().vsix(id, manifest)
    }

    /// The list of the setting's `value` (the policy's when there is one); `publisher_orgs` is product.json
    /// `extensionPublisherOrgs`.
    pub fn new(value: Option<&Value>, publisher_orgs: &[String]) -> AllowedExtensions {
        let publisher_orgs = publisher_orgs.iter().map(|org| org.to_lowercase()).collect();
        AllowedExtensions(Arc::new(RwLock::new(Arc::new(List { entries: entries(value), publisher_orgs }))))
    }

    /// `onDidChangeConfiguration`: the setting's new value, for every clone.
    pub fn set(&self, value: Option<&Value>) {
        let next = Arc::new(List { entries: entries(value), publisher_orgs: self.list().publisher_orgs.clone() });
        let previous = std::mem::replace(&mut *self.0.write().unwrap_or_else(PoisonError::into_inner), next);
        drop(previous);
    }

    /// Order the final admission check and profile rename against changes made by `set`.
    pub(crate) fn publish_checked<T>(&self, publish: impl FnOnce(&List) -> T) -> T {
        let policy = self.0.read().unwrap_or_else(PoisonError::into_inner);
        publish(&policy)
    }

    pub(crate) fn list(&self) -> Arc<List> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether `allowedExtensionsConfigValue` is defined: the list leaves some extension out.
    pub fn restricts(&self) -> bool {
        self.list().entries.is_some()
    }

    /// `isAllowed`: the extension's own entry decides, then its publisher's, then `*`; without any it is refused.
    pub fn is_allowed(&self, candidate: &Candidate) -> Result<(), NotAllowed> {
        Self::check(&self.list(), candidate)
    }

    fn check(list: &List, candidate: &Candidate) -> Result<(), NotAllowed> {
        let Some(entries) = &list.entries else { return Ok(()) };
        let id = candidate.id.to_lowercase();
        if let Some(value) = entries.get(&id) {
            return match value {
                Value::Bool(true) => Ok(()),
                Value::Bool(false) => Err(NotAllowed::Extension),
                Value::String(stable) if stable == "stable" && candidate.pre_release => Err(NotAllowed::PreRelease),
                Value::Array(versions) => match candidate.version.filter(|version| *version != "*") {
                    Some(version) if !versions.iter().any(|allowed| allows_version(allowed, version, candidate.target_platform)) => Err(NotAllowed::Version(plain(version))),
                    _ => Ok(()),
                },
                _ => Ok(()),
            };
        }
        // `id.substring(0, id.indexOf('.'))`: empty for an id without a publisher.
        let publisher = id.split_once('.').map_or("", |(publisher, _)| publisher);
        let display_name = candidate.publisher_display_name.map(str::to_lowercase);
        let key = match &display_name {
            Some(name) if !name.is_empty() && list.publisher_orgs.contains(name) => name.as_str(),
            _ => publisher,
        };
        if let Some(value) = entries.get(key) {
            return match value {
                Value::Bool(false) => Err(NotAllowed::Publisher(plain(key))),
                Value::String(stable) if stable == "stable" && candidate.pre_release => Err(NotAllowed::PublisherPreRelease(plain(key))),
                _ => Ok(()),
            };
        }
        if entries.get("*") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        Err(NotAllowed::Extension)
    }

    /// The versions the list names for `id`, newest first, without their platforms. A store that is no gallery picks
    /// its newest version without asking the list (`Stores::installable_extension`), so it is asked for these.
    pub fn listed_versions(&self, id: &str) -> Vec<String> {
        let list = self.list();
        let Some(Value::Array(listed)) = list.entries.as_ref().and_then(|entries| entries.get(&id.to_lowercase())) else { return Vec::new() };
        let mut versions: Vec<&str> = listed.iter().filter_map(|entry| entry.as_str().and_then(parse_version)).map(|(version, _)| version).collect();
        versions.sort_by(|a, b| semver_version(b).cmp(&semver_version(a)).then_with(|| b.cmp(a)));
        versions.dedup();
        versions.into_iter().map(str::to_owned).collect()
    }

    /// `isAllowed({ id, publisherDisplayName })`: the extension whatever its version, as `canInstall` asks.
    pub fn extension(&self, id: &str, publisher_display_name: Option<&str>) -> Result<(), NotAllowed> {
        self.is_allowed(&Candidate { id, publisher_display_name, ..Candidate::default() })
    }

    pub fn gallery(&self, extension: &GalleryExtension) -> Result<(), NotAllowed> {
        self.list().gallery(extension)
    }

    pub fn waives_publisher_consent(&self, extension: &GalleryExtension) -> bool {
        self.list().waives_publisher_consent(extension)
    }

    pub fn local(&self, extension: &ScannedExtension) -> Result<(), NotAllowed> {
        self.list().local(extension)
    }
}

impl List {
    fn is_allowed(&self, candidate: &Candidate) -> Result<(), NotAllowed> {
        AllowedExtensions::check(self, candidate)
    }

    /// Use the same platform before fetching dependencies, at install and on the next scan.
    pub fn vsix(&self, id: &str, manifest: &Value) -> Result<(), NotAllowed> {
        self.is_allowed(&Candidate { id, version: manifest["version"].as_str(), target_platform: Some(manifest["__metadata"]["targetPlatform"].as_str().unwrap_or(UNDEFINED)), ..Default::default() })
    }

    /// `isAllowed(gallery)`: this version of a store's extension.
    pub fn gallery(&self, extension: &GalleryExtension) -> Result<(), NotAllowed> {
        self.is_allowed(&Self::gallery_candidate(extension))
    }

    /// Both conditions must hold on the same policy snapshot, even during a settings change.
    pub fn waives_publisher_consent(&self, extension: &GalleryExtension) -> bool {
        extension.publisher_authority.is_none() && self.entries.is_some() && self.gallery(extension).is_ok()
    }

    fn gallery_candidate(extension: &GalleryExtension) -> Candidate<'_> {
        Candidate {
            id: &extension.id,
            publisher_display_name: Some(&extension.publisher_display_name),
            version: Some(&extension.version),
            pre_release: extension.is_pre_release_version,
            target_platform: Some(extension.target_platform),
        }
    }

    /// `isAllowed(local)`: an installed extension as `UserExtensions::scan` describes it. One installed without a
    /// target platform has `TargetPlatform.UNDEFINED`, which a version listed for one platform does not allow.
    pub fn local(&self, extension: &ScannedExtension) -> Result<(), NotAllowed> {
        let description = &extension.description;
        self.is_allowed(&Candidate {
            id: &extension.id,
            publisher_display_name: description["publisherDisplayName"].as_str(),
            version: Some(description["version"].as_str().unwrap_or_default()),
            pre_release: description["isPreReleaseVersion"].as_bool().unwrap_or(description["preRelease"] == true),
            target_platform: Some(description["targetPlatform"].as_str().unwrap_or(UNDEFINED)),
        })
    }
}

/// `getAllowedExtensionsValue`: an object's entries by lower-case key, the last of two keys that differ in case
/// only. `{ "*": true }` alone and any value that is not an object allow everything.
fn entries(value: Option<&Value>) -> Option<Map<String, Value>> {
    let Value::Object(object) = value? else { return None };
    if object.len() == 1 && object.get("*") == Some(&Value::Bool(true)) {
        return None;
    }
    let mut entries = Map::new();
    for (key, value) in object {
        entries.insert(key.to_lowercase(), value.clone());
    }
    Some(entries)
}

/// A version or a publisher as a message shows it. Both can come from the manifest of a VSIX nobody checked yet, and
/// the message is markdown with a `command:` link: only the characters a version and a publisher are made of pass,
/// so neither can add a link, nor a `{1}` that the next argument would fill.
fn plain(text: &str) -> String {
    text.chars().filter(|character| character.is_alphanumeric() || matches!(character, '.' | '-' | '+' | '_' | ' ')).take(100).collect()
}

/// One entry of a version list against the version and platform asked about. An entry for one platform allows that
/// platform and a universal package.
fn allows_version(allowed: &Value, version: &str, target_platform: Option<&str>) -> bool {
    let Some((allowed_version, allowed_platform)) = allowed.as_str().and_then(parse_version) else { return false };
    if allowed_version != version {
        return false;
    }
    match (target_platform.filter(|platform| *platform != UNIVERSAL), allowed_platform) {
        (Some(platform), Some(allowed_platform)) => platform == allowed_platform,
        _ => true,
    }
}

/// `VersionRegex`, `/^(?<version>\d+\.\d+\.\d+(-.*)?)(@(?<platform>.+))?$/`: the version and the platform after `@`.
/// The greedy `(-.*)?` takes a `@` that follows a pre-release suffix, so `1.2.3-beta@linux-x64` is one version
/// without a platform, as upstream reads it.
fn parse_version(text: &str) -> Option<(&str, Option<&str>)> {
    // `.` matches no line terminator and `$` only the end.
    if text.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let mut rest = text;
    for part in 0..3 {
        let digits = rest.len() - rest.trim_start_matches(|character: char| character.is_ascii_digit()).len();
        if digits == 0 {
            return None;
        }
        rest = &rest[digits..];
        if part < 2 {
            rest = rest.strip_prefix('.')?;
        }
    }
    match rest.strip_prefix('@') {
        _ if rest.is_empty() || rest.starts_with('-') => Some((text, None)),
        Some(platform) if !platform.is_empty() => Some((&text[..text.len() - rest.len()], Some(platform))),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
