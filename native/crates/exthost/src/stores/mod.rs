//! The model the extension stores share: upstream's `IGalleryExtension` and the query and version types of
//! extensionManagement.ts. `vscode.rs` is the client of a gallery that speaks extensionGalleryService.ts's protocol.

pub mod vscode;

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

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Asset {
    pub uri: String,
    pub fallback_uri: String,
}

/// `IGalleryExtension`.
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
    /// `publisherLink`: none, as the Open VSX product configuration has no `publisherUrl`.
    pub publisher_link: Option<String>,
    /// `publisherDomain`: the domain link and whether the gallery verified it.
    pub publisher_domain: Option<(String, bool)>,
}

impl GalleryExtension {
    pub fn display_name_or_id(&self) -> &str {
        if self.display_name.is_empty() { &self.id } else { &self.display_name }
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

/// `EXTENSION_IDENTIFIER_REGEX`.
pub fn is_extension_identifier(id: &str) -> bool {
    let part = |part: &str| part.chars().next().is_some_and(|first| first.is_ascii_alphanumeric()) && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    id.split_once('.').is_some_and(|(publisher, name)| part(publisher) && part(name))
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
