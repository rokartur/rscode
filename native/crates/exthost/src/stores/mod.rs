//! The extension stores of `extensions.stores` (port/notes.md "Extension stores"): galleries that speak
//! extensionGalleryService.ts's protocol (`vscode.rs`: Open VSX and compatible) or Zed's extension registry
//! (`zed.rs`), behind one registry. The registry searches every enabled store on its own, resolves an id in the stores
//! of its kind in order (`zed.<id>` in zed stores, `publisher.name` in vscode stores), and downloads a package with the
//! checks its store asks for. The shared model is upstream's `IGalleryExtension` with the store it came from.

use std::path::{Path, PathBuf};

use anyhow::bail;
use serde_json::{Value, json};

use crate::scan::ScannedExtension;
use vscode::Gallery;
use zed::ZedStore;

pub mod vscode;
pub mod zed;

/// The setting that lists the stores.
pub const SETTING: &str = "extensions.stores";
/// The installed extension's description key with the name of the store it came from (`metadata.store`).
pub const STORE_KEY: &str = "store";

/// `getTargetPlatform(platform, arch)`; also the update feed's platform name.
#[cfg(target_os = "macos")]
pub const CURRENT_TARGET_PLATFORM: &str = if cfg!(target_arch = "aarch64") { "darwin-arm64" } else { "darwin-x64" };
#[cfg(target_os = "linux")]
pub const CURRENT_TARGET_PLATFORM: &str = if cfg!(target_arch = "aarch64") { "linux-arm64" } else { "linux-x64" };
#[cfg(target_os = "windows")]
pub const CURRENT_TARGET_PLATFORM: &str = if cfg!(target_arch = "aarch64") { "win32-arm64" } else { "win32-x64" };
pub const UNDEFINED: &str = "undefined";
pub const UNIVERSAL: &str = "universal";
pub const UNKNOWN: &str = "unknown";

/// The protocol a store speaks, the `type` of its `extensions.stores` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreKind {
    #[default]
    VsCode,
    Zed,
}

impl StoreKind {
    pub fn parse(text: &str) -> Option<StoreKind> {
        match text {
            "vscode" => Some(StoreKind::VsCode),
            "zed" => Some(StoreKind::Zed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            StoreKind::VsCode => "vscode",
            StoreKind::Zed => "zed",
        }
    }

    /// The kind whose stores know `id`: Zed's registry names its extensions `zed.<id>`.
    pub fn of_id(id: &str) -> StoreKind {
        match id.get(..zed::ID_PREFIX.len()) {
            Some(prefix) if prefix.eq_ignore_ascii_case(zed::ID_PREFIX) => StoreKind::Zed,
            _ => StoreKind::VsCode,
        }
    }

    /// The authority that registers the kind's publisher names, which names the publisher in a trust key: none for a
    /// vscode store, whose galleries share the Marketplace's namespace of publisher ids as in upstream; `github.com`
    /// for a zed store, whose publisher is the GitHub owner of the extension's repository.
    pub fn publisher_authority(self) -> Option<&'static str> {
        match self {
            StoreKind::VsCode => None,
            StoreKind::Zed => Some(GITHUB),
        }
    }

    /// The gallery manifest's `capabilities.signing`: Open VSX signs every public extension, as the product's gallery
    /// of upstream; Zed's registry signs nothing, so its packages rest on the TLS connection alone.
    pub fn signing(self) -> Option<Signing> {
        match self {
            StoreKind::VsCode => Some(Signing { all_private_repository_signed: false, all_public_repository_signed: true }),
            StoreKind::Zed => None,
        }
    }
}

/// `IExtensionGalleryManifest.capabilities.signing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signing {
    pub all_private_repository_signed: bool,
    pub all_public_repository_signed: bool,
}

/// `shouldRequireRepositorySignatureFor`: an unsigned extension of a store that signs its repository is refused, or
/// installed only through Install Anyway.
pub fn requires_signature(extension: &GalleryExtension) -> bool {
    extension.store_kind.signing().is_some_and(|signing| if extension.private { signing.all_private_repository_signed } else { signing.all_public_repository_signed })
}

/// One entry of `extensions.stores`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    pub enabled: bool,
    pub kind: StoreKind,
    pub name: String,
    pub url: String,
}

impl Store {
    /// The entry as the setting holds it.
    pub fn to_value(&self) -> Value {
        json!({ "enabled": self.enabled, "name": self.name, "type": self.kind.as_str(), "url": self.url })
    }

    fn client(&self, product_version: &str) -> Client {
        match self.kind {
            StoreKind::VsCode => Client::VsCode(Gallery { name: self.name.clone(), service_url: self.url.clone(), product_version: product_version.into() }),
            StoreKind::Zed => Client::Zed(ZedStore { name: self.name.clone(), url: self.url.clone(), product_version: product_version.into() }),
        }
    }
}

enum Client {
    VsCode(Gallery),
    Zed(ZedStore),
}

/// An entry of the setting that the registry leaves out, by its index in the array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingProblem {
    pub index: usize,
    pub message: String,
}

/// Where an installed extension updates from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledStore<'a> {
    /// Not installed from a store: a VSIX, a folder, a built-in. Updates come from the first store that has it.
    None,
    Enabled(&'a Store),
    Disabled(&'a Store),
    /// The store it came from is no longer in the setting: it is never updated.
    Removed(String),
}

/// One store's answer to a search, so that a store that fails leaves the others' results standing.
#[derive(Debug)]
pub struct StorePage {
    pub store: String,
    /// The page and the store's total, or why the store did not answer.
    pub result: Result<(Vec<GalleryExtension>, usize), String>,
}

/// The store registry: the stores of the setting in its order, duplicates and invalid entries left out.
#[derive(Debug, Clone, Default)]
pub struct Stores {
    stores: Vec<Store>,
    product_version: String,
}

impl Stores {
    pub fn new(stores: Vec<Store>, product_version: &str) -> Stores {
        Stores { stores, product_version: product_version.into() }
    }

    /// The registry of the setting's value. An entry that is not a store, or whose name or URL an earlier entry has, is
    /// left out and named in the problems.
    pub fn from_setting(value: &Value, product_version: &str) -> (Stores, Vec<SettingProblem>) {
        let mut stores: Vec<Store> = Vec::new();
        let mut problems = Vec::new();
        for (index, entry) in value.as_array().into_iter().flatten().enumerate() {
            let mut problem = |message: String| problems.push(SettingProblem { index, message });
            let name = entry["name"].as_str().map(str::trim).unwrap_or_default();
            let url = entry["url"].as_str().map(|url| url.trim().trim_end_matches('/')).unwrap_or_default();
            if name.is_empty() {
                problem("A store without a name is ignored.".into());
                continue;
            }
            let Some(kind) = entry["type"].as_str().and_then(StoreKind::parse) else {
                problem(format!("The store '{name}' is ignored: its type must be \"vscode\" or \"zed\"."));
                continue;
            };
            if !is_store_url(url) {
                problem(format!("The store '{name}' is ignored: its URL must start with https://, or with http:// for localhost."));
                continue;
            }
            if stores.iter().any(|store| store.name.eq_ignore_ascii_case(name)) {
                problem(format!("The store '{name}' is listed more than once; only the first entry is used."));
                continue;
            }
            if let Some(store) = stores.iter().find(|store| store.url.eq_ignore_ascii_case(url)) {
                problem(format!("The store '{name}' has the URL of the store '{}'; only the first entry is used.", store.name));
                continue;
            }
            stores.push(Store { enabled: entry["enabled"].as_bool().unwrap_or(true), kind, name: name.into(), url: url.into() });
        }
        (Stores::new(stores, product_version), problems)
    }

    /// Add Store's probe: the protocol the URL answers, the Zed registry's tried first; None when it answers neither.
    pub fn probe(url: &str, product_version: &str) -> Option<StoreKind> {
        let store = |kind| Store { enabled: true, kind, name: String::new(), url: url.into() };
        [StoreKind::Zed, StoreKind::VsCode].into_iter().find(|kind| match store(*kind).client(product_version) {
            Client::VsCode(gallery) => gallery.answers_queries(),
            Client::Zed(registry) => registry.answers_queries(),
        })
    }

    /// Every store of the setting, the disabled ones too.
    pub fn all(&self) -> &[Store] {
        &self.stores
    }

    pub fn enabled(&self) -> impl Iterator<Item = &Store> {
        self.stores.iter().filter(|store| store.enabled)
    }

    /// The store of `name`, matched as duplicates are: case-insensitively.
    pub fn get(&self, name: &str) -> Option<&Store> {
        self.stores.iter().find(|store| store.name.eq_ignore_ascii_case(name))
    }

    /// The registry of the enabled store `name` alone, for a search narrowed by `@store:`; empty when no enabled store
    /// has the name.
    pub fn only(&self, name: &str) -> Stores {
        Stores::new(self.get(name).filter(|store| store.enabled).cloned().into_iter().collect(), &self.product_version)
    }

    /// The registry of the stores of one protocol, for what only that protocol offers (language packs, VSIX downloads).
    pub fn of_kind(&self, kind: StoreKind) -> Stores {
        Stores::new(self.stores.iter().filter(|store| store.kind == kind).cloned().collect(), &self.product_version)
    }

    /// The VS Code galleries of the enabled vscode stores, in order.
    pub fn galleries(&self) -> impl Iterator<Item = Gallery> + '_ {
        self.enabled().filter_map(|store| match store.client(&self.product_version) {
            Client::VsCode(gallery) => Some(gallery),
            Client::Zed(_) => None,
        })
    }

    /// The store an installed extension came from, by the name its install recorded.
    pub fn installed_store(&self, extension: &ScannedExtension) -> InstalledStore<'_> {
        let Some(name) = extension.description[STORE_KEY].as_str() else { return InstalledStore::None };
        match self.get(name) {
            Some(store) if store.enabled => InstalledStore::Enabled(store),
            Some(store) => InstalledStore::Disabled(store),
            None => InstalledStore::Removed(name.into()),
        }
    }

    /// The store an install of `id` comes from: an installed extension's own store, else `requested` (the store of the
    /// row it was installed from), else none, so the stores of its kind are asked in order. An installed extension
    /// whose store is disabled or removed is refused.
    pub fn install_store(&self, id: &str, installed: Option<&ScannedExtension>, requested: Option<&str>) -> anyhow::Result<Option<String>> {
        match installed.map(|extension| self.installed_store(extension)) {
            Some(InstalledStore::Enabled(store)) => Ok(Some(store.name.clone())),
            Some(InstalledStore::Disabled(store)) => bail!("The store '{}' of '{id}' is disabled.", store.name),
            Some(InstalledStore::Removed(name)) => bail!("The store '{name}' of '{id}' was removed."),
            Some(InstalledStore::None) | None => Ok(requested.map(str::to_owned)),
        }
    }

    /// `query` in every enabled store at once: one page per store, in the setting's order.
    pub fn search(&self, options: &QueryOptions) -> Vec<StorePage> {
        let pages: Vec<(String, usize)> = self.enabled().map(|store| (store.name.clone(), options.page_number)).collect();
        self.search_pages(&pages, options)
    }

    /// `query` at a page of its own in each named enabled store at once, in the order given: the pager asks only the
    /// stores with more results, each for its next page.
    pub fn search_pages(&self, pages: &[(String, usize)], options: &QueryOptions) -> Vec<StorePage> {
        std::thread::scope(|scope| {
            let searches: Vec<_> = pages
                .iter()
                .filter_map(|(name, page)| self.get(name).filter(|store| store.enabled).map(|store| (store, *page)))
                .map(|(store, page)| scope.spawn(move || self.search_store(store, &QueryOptions { page_number: page, ..options.clone() })))
                .collect();
            searches.into_iter().map(|search| search.join().expect("a store search does not panic")).collect()
        })
    }

    /// `query` in one store, for a retry after its failure.
    pub fn search_store(&self, store: &Store, options: &QueryOptions) -> StorePage {
        let result = match store.client(&self.product_version) {
            Client::VsCode(gallery) => gallery.query(options),
            Client::Zed(zed) => zed.query(options),
        };
        StorePage { store: store.name.clone(), result: result.map_err(|error| format!("{error:#}")) }
    }

    /// `getExtensions` across the enabled stores: each id is looked up in the stores of its kind in order, and the first
    /// store that has it answers. Fails only when no store answered and every store that was asked failed.
    pub fn get_extensions(&self, infos: &[ExtensionInfo], compatible: bool) -> anyhow::Result<Vec<GalleryExtension>> {
        let mut found: Vec<GalleryExtension> = Vec::new();
        let mut errors = Vec::new();
        let mut asked = 0;
        for store in self.enabled() {
            let wanted: Vec<ExtensionInfo> =
                infos.iter().filter(|info| StoreKind::of_id(&info.id) == store.kind && !found.iter().any(|extension| extension.id.eq_ignore_ascii_case(&info.id))).cloned().collect();
            if wanted.is_empty() {
                continue;
            }
            asked += 1;
            let answer = match store.client(&self.product_version) {
                Client::VsCode(gallery) => gallery.get_extensions(&wanted, compatible),
                Client::Zed(zed) => zed.get_extensions(&wanted),
            };
            match answer {
                Ok(extensions) => found.extend(extensions),
                Err(error) => errors.push(anyhow::anyhow!("{}: {error:#}", store.name)),
            }
        }
        if found.is_empty() && asked > 0 && errors.len() == asked {
            return Err(errors.remove(0));
        }
        Ok(infos.iter().filter_map(|info| found.iter().find(|extension| extension.id.eq_ignore_ascii_case(&info.id)).cloned()).collect())
    }

    /// `installable_extension` in `store`, or in the first store of the id's kind that has the extension.
    pub fn installable_extension(&self, id: &str, version: Option<&str>, pre_release: bool, store: Option<&str>) -> anyhow::Result<GalleryExtension> {
        let kind = StoreKind::of_id(id);
        let stores: Vec<&Store> = match store {
            Some(name) => match self.get(name) {
                Some(store) if store.enabled && store.kind == kind => vec![store],
                Some(store) if store.enabled => bail!("The extension '{id}' cannot be installed from '{}', a store of another kind.", store.name),
                _ => bail!("The extension '{id}' cannot be installed because its store '{name}' is not enabled."),
            },
            None => self.enabled().filter(|store| store.kind == kind).collect(),
        };
        let mut last_error = None;
        for store in stores {
            let found = match store.client(&self.product_version) {
                Client::VsCode(gallery) => gallery.installable_extension(id, version, pre_release),
                Client::Zed(zed) => zed.installable_extension(id, version),
            };
            match found {
                Ok(extension) => return Ok(extension),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("The extension '{id}' cannot be installed because it was not found.")))
    }

    /// `getAllDepsAndPackExtensions` in the vscode store `store`, or in the first vscode store: what an install brings
    /// along. Zed packages have neither dependencies nor packs.
    pub fn dependencies_and_packs(&self, store: Option<&str>, id: &str, dependencies: &[String], pack: &[String], installed: &[ScannedExtension], pre_release: bool) -> anyhow::Result<Vec<GalleryExtension>> {
        if dependencies.is_empty() && pack.is_empty() {
            return Ok(Vec::new());
        }
        let gallery = match store {
            Some(name) => self.galleries().find(|gallery| gallery.name == name),
            None => self.galleries().next(),
        };
        match gallery {
            Some(gallery) => gallery.dependencies_and_packs(id, dependencies, pack, installed, pre_release),
            None => bail!("No enabled VS Code store can install the dependencies of '{id}'."),
        }
    }

    /// `getAllCompatibleVersions` in the first store of the id's kind that knows the extension.
    pub fn get_all_compatible_versions(&self, id: &str, uuid: Option<&str>, include_pre_release: bool) -> anyhow::Result<Vec<GalleryVersion>> {
        let mut last = Ok(Vec::new());
        for store in self.enabled().filter(|store| store.kind == StoreKind::of_id(id)) {
            last = match store.client(&self.product_version) {
                Client::VsCode(gallery) => gallery.get_all_compatible_versions(id, uuid, include_pre_release),
                Client::Zed(zed) => zed.versions(id),
            };
            if last.as_ref().is_ok_and(|versions| !versions.is_empty()) {
                break;
            }
        }
        last
    }

    /// The latest compatible version of each installed user extension in the store it came from; an extension not
    /// installed from a store asks the stores of its kind in order. An extension whose store is disabled or removed
    /// is not asked for.
    pub fn updates(&self, installed: &[ScannedExtension]) -> anyhow::Result<Vec<GalleryExtension>> {
        let info = |extension: &ScannedExtension| ExtensionInfo {
            id: extension.id.clone(),
            uuid: extension.description["uuid"].as_str().map(str::to_owned),
            version: None,
            pre_release: extension.description["preRelease"] == true,
        };
        let mut found = Vec::new();
        let mut errors = Vec::new();
        for store in self.enabled() {
            let infos: Vec<ExtensionInfo> = installed.iter().filter(|extension| self.installed_store(extension) == InstalledStore::Enabled(store)).map(info).collect();
            if infos.is_empty() {
                continue;
            }
            let answer = match store.client(&self.product_version) {
                Client::VsCode(gallery) => gallery.get_extensions(&infos, true),
                Client::Zed(zed) => zed.get_extensions(&infos),
            };
            match answer {
                Ok(extensions) => found.extend(extensions),
                Err(error) => errors.push(anyhow::anyhow!("{}: {error:#}", store.name)),
            }
        }
        let storeless: Vec<ExtensionInfo> = installed.iter().filter(|extension| self.installed_store(extension) == InstalledStore::None).map(info).collect();
        if !storeless.is_empty() {
            match self.get_extensions(&storeless, true) {
                Ok(extensions) => found.extend(extensions),
                Err(error) => errors.push(error),
            }
        }
        if found.is_empty() && let Some(error) = errors.into_iter().next() {
            return Err(error);
        }
        Ok(found)
    }

    /// `ExtensionsDownloader.download` into the store's folder of `folder` with the checks of the extension's store.
    pub fn download(&self, extension: &GalleryExtension, operation: Operation, folder: &Path, verify_signature: bool) -> anyhow::Result<PathBuf> {
        match extension.store_kind {
            StoreKind::VsCode => Gallery { name: extension.store.clone(), service_url: String::new(), product_version: self.product_version.clone() }.download(extension, operation, folder, verify_signature),
            StoreKind::Zed => ZedStore { name: extension.store.clone(), url: String::new(), product_version: self.product_version.clone() }.download(extension, folder),
        }
    }

    /// The extension's README from its store; a Zed extension's from its repository, else its description.
    pub fn get_readme(&self, extension: &GalleryExtension) -> anyhow::Result<String> {
        match self.client_of(extension) {
            Some(Client::VsCode(gallery)) => gallery.get_readme(extension),
            _ if extension.store_kind == StoreKind::Zed => Ok(zed::readme(extension.repository.as_deref(), &extension.name, &extension.description, &self.product_version)),
            _ => Ok(String::new()),
        }
    }

    pub fn get_changelog(&self, extension: &GalleryExtension) -> anyhow::Result<String> {
        match self.client_of(extension) {
            Some(Client::VsCode(gallery)) => gallery.get_changelog(extension),
            _ => Ok(String::new()),
        }
    }

    fn client_of(&self, extension: &GalleryExtension) -> Option<Client> {
        match extension.store_kind {
            StoreKind::VsCode => Some(Client::VsCode(Gallery { name: extension.store.clone(), service_url: String::new(), product_version: self.product_version.clone() })),
            StoreKind::Zed => self.get(&extension.store).map(|store| store.client(&self.product_version)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Asset {
    pub uri: String,
    pub fallback_uri: String,
}

/// `IGalleryExtension`, with the store it came from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GalleryExtension {
    pub id: String,
    pub uuid: String,
    pub name: String,
    pub version: String,
    pub display_name: String,
    pub publisher_id: String,
    pub publisher: String,
    pub publisher_display_name: String,
    pub description: String,
    pub install_count: f64,
    pub rating: f64,
    pub rating_count: f64,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub release_date: String,
    pub last_updated: String,
    pub all_target_platforms: Vec<&'static str>,
    pub target_platform: &'static str,
    pub is_pre_release_version: bool,
    pub has_pre_release_version: bool,
    pub engine: String,
    pub dependencies: Vec<String>,
    pub extension_pack: Vec<String>,
    pub localized_languages: Vec<String>,
    pub download: Asset,
    pub manifest: Option<Asset>,
    pub readme: Option<Asset>,
    pub changelog: Option<Asset>,
    pub license: Option<Asset>,
    pub icon: Option<Asset>,
    pub signature: Option<Asset>,
    pub public_key: Option<String>,
    pub repository: Option<String>,
    pub preview: bool,
    pub is_signed: bool,
    pub blocked: bool,
    pub private: bool,
    pub detail_link: String,
    /// `publisherLink`: none on Open VSX, whose product configuration has no `publisherUrl`; a Zed extension's
    /// GitHub owner.
    pub publisher_link: Option<String>,
    /// `publisherDomain`: the domain link and whether the gallery verified it.
    pub publisher_domain: Option<(String, bool)>,
    /// A Zed extension's `authors`.
    pub authors: Vec<String>,
    /// A Zed extension's `provides`: the kinds of parts it brings.
    pub provides: Vec<String>,
    /// The name of the store it came from.
    pub store: String,
    pub store_kind: StoreKind,
}

impl GalleryExtension {
    pub fn display_name_or_id(&self) -> &str {
        if self.display_name.is_empty() { &self.id } else { &self.display_name }
    }

    /// The key of `extensions.trustedPublishers`: the lower-case publisher, after its store kind's publisher authority
    /// (`github.com/<owner>`), so that one name registered with two authorities is two publishers.
    pub fn publisher_trust_key(&self) -> String {
        let publisher = self.publisher.to_lowercase();
        match self.store_kind.publisher_authority() {
            Some(authority) => format!("{authority}/{publisher}"),
            None => publisher,
        }
    }
}

const GITHUB: &str = "github.com";

/// A store URL: https, or http on the loopback host, where no network carries the unsigned packages.
pub fn is_store_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = match host_and_port.strip_prefix('[') {
        Some(bracketed) => bracketed.split_once(']').map(|(host, _)| host).unwrap_or_default(),
        None => host_and_port.split(':').next().unwrap_or_default(),
    };
    if host.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => ["localhost", "127.0.0.1", "::1"].iter().any(|loopback| host.eq_ignore_ascii_case(loopback)),
        _ => false,
    }
}

/// `TargetPlatformToString`.
pub fn target_platform_label(platform: &str) -> &str {
    match platform {
        "win32-x64" => "Windows 64 bit",
        "win32-arm64" => "Windows ARM",
        "linux-x64" => "Linux 64 bit",
        "linux-armhf" => "Linux ARM",
        "alpine-x64" => "Alpine Linux 64 bit",
        "alpine-arm64" => "Alpine ARM 64",
        "web" => "Web",
        "linux-arm64" => "Linux ARM 64",
        "darwin-x64" => "Mac",
        "darwin-arm64" => "Mac Silicon",
        platform => platform,
    }
}

/// `IGalleryExtensionVersion`.
#[derive(Debug, Clone, PartialEq)]
pub struct GalleryVersion {
    pub version: String,
    /// `lastUpdated`, an ISO date.
    pub date: String,
    pub is_pre_release_version: bool,
    pub target_platforms: Vec<&'static str>,
}

/// `IExtensionInfo`.
#[derive(Debug, Clone, Default)]
pub struct ExtensionInfo {
    pub id: String,
    pub uuid: Option<String>,
    pub version: Option<String>,
    pub pre_release: bool,
}

/// `IQueryOptions`.
#[derive(Debug, Clone, Default)]
pub struct QueryOptions {
    pub text: String,
    pub page_size: Option<usize>,
    /// The pager's page, from 1; 0 reads as 1.
    pub page_number: usize,
    pub sort_by: Option<SortBy>,
    pub sort_order: Option<u8>,
    pub include_pre_release: bool,
}

/// `SortBy` with the values of the gallery manifest's sorting capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    NoneOrRelevance = 0,
    LastUpdatedDate = 1,
    Title = 2,
    PublisherName = 3,
    InstallCount = 4,
    AverageRating = 6,
    PublishedDate = 10,
    WeightedRating = 12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Install,
    Update,
}

/// `ExtensionKey.toString()`: `<id>-<version>`, with `-<targetPlatform>` unless the gallery names none.
pub fn extension_key(extension: &GalleryExtension) -> String {
    match extension.target_platform {
        UNDEFINED => format!("{}-{}", extension.id, extension.version),
        platform => format!("{}-{}-{platform}", extension.id, extension.version),
    }
}

/// Where the package of `extension` is kept in `folder` (`CachedExtensionVSIXs`): the store's own folder, so that two
/// stores' packages of one id and version stay apart, and the extension's key, which the store chose and which is
/// checked to be one plain file name.
pub fn download_location(extension: &GalleryExtension, folder: &Path) -> anyhow::Result<PathBuf> {
    let key = extension_key(extension).to_lowercase();
    if !is_folder_name(&key) {
        bail!("The store '{}' sent an invalid extension id or version: '{key}'.", extension.store);
    }
    let folder = folder.join(cache_folder_name(&extension.store));
    std::fs::create_dir_all(&folder)?;
    Ok(folder.join(key))
}

/// A name that stays one entry of the folder it is joined to on every platform: not empty, no separator, no drive or
/// stream `:`, no `..`, no leading `.` (an install in progress).
pub fn is_folder_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.contains("..")
}

/// A store name as a folder name: every byte but ASCII letters, digits, `-` and `_` percent-encoded, so no name
/// leaves the cache or meets another's folder.
fn cache_folder_name(store: &str) -> String {
    let mut name = String::new();
    for byte in store.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => name.push(byte as char),
            byte => name.push_str(&format!("%{byte:02X}")),
        }
    }
    name
}

/// `EXTENSION_IDENTIFIER_REGEX`.
pub fn is_extension_identifier(id: &str) -> bool {
    let part = |part: &str| part.chars().next().is_some_and(|first| first.is_ascii_alphanumeric()) && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    id.split_once('.').is_some_and(|(publisher, name)| part(publisher) && part(name))
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
