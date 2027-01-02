//! Workspace extension recommendations: workspaceExtensionsConfig.ts reads `extensions.json` of each folder and the
//! workspace file's `extensions` key, workspaceRecommendations.ts validates the ids, and
//! extensionIgnoredRecommendationsService.ts drops the unwanted and globally ignored ones.
//! fileBasedRecommendations.ts: the extensions product.json `extensionRecommendations` names for an open file.
//! Port decision: a folder's `extensions.json` is read from `.vscode/` and `.rscode/`, `.rscode/` winning per key.

use std::path::Path;

use config::json::{self, ParseOptions};
use config::service::FOLDER_CONFIG_DIRS;
use files::glob;
use serde_json::{Map, Value, json};

/// extensionIgnoredRecommendationsService.ts `ignoredRecommendationsStorageKey` (profile storage).
pub const IGNORED_RECOMMENDATIONS_KEY: &str = "extensionsAssistant/ignored_recommendations";
/// extensionRecommendationNotificationService.ts `donotShowWorkspaceRecommendationsStorageKey` (workspace storage).
pub const DONOT_SHOW_WORKSPACE_RECOMMENDATIONS_KEY: &str = "extensionsAssistant/workspaceRecommendationsIgnore";
/// extensionRecommendationNotificationService.ts `ignoreImportantExtensionRecommendationStorageKey` (profile storage).
const IGNORED_IMPORTANT_RECOMMENDATIONS_KEY: &str = "extensionsAssistant/importantRecommendationsIgnore";
/// fileBasedRecommendations.ts `promptedRecommendationsStorageKey` (profile storage): language id to answered ids.
const PROMPTED_RECOMMENDATIONS_KEY: &str = "fileBasedRecommendations/promptedRecommendations";
/// fileBasedRecommendations.ts `recommendationsStorageKey` (profile storage): id to its last match in milliseconds.
const FILE_RECOMMENDATIONS_KEY: &str = "extensionsAssistant/recommendations";
const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// `IExtensionsConfigContent`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtensionsConfig {
    pub recommendations: Option<Vec<String>>,
    pub unwanted_recommendations: Option<Vec<String>>,
}

/// `resolveWorkspaceFolderExtensionConfig`: `<folder>/.vscode/extensions.json`, then `.rscode/extensions.json` per key.
pub fn read_folder_config(folder: &Path) -> ExtensionsConfig {
    let mut config = ExtensionsConfig::default();
    for dir in FOLDER_CONFIG_DIRS {
        let Some(value) = read_json(&folder.join(dir).join("extensions.json")) else { continue };
        let read = config_from(&value);
        if read.recommendations.is_some() {
            config.recommendations = read.recommendations;
        }
        if read.unwanted_recommendations.is_some() {
            config.unwanted_recommendations = read.unwanted_recommendations;
        }
    }
    config
}

/// `resolveWorkspaceExtensionConfig`: the `.code-workspace` file's `extensions` object.
pub fn read_workspace_file_config(file: &Path) -> Option<ExtensionsConfig> {
    read_json(file)?.get("extensions").map(config_from)
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    json::parse(&text, &mut Vec::new(), ParseOptions { allow_trailing_comma: true, allow_empty_content: true, ..ParseOptions::default() })
}

/// `parseExtensionConfig`: only string entries of the two arrays count.
fn config_from(value: &Value) -> ExtensionsConfig {
    let strings = |key: &str| value.get(key).and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect());
    ExtensionsConfig { recommendations: strings("recommendations"), unwanted_recommendations: strings("unwantedRecommendations") }
}

/// What `WorkspaceRecommendations.fetch` keeps: valid recommendations, the unwanted ids, and the warning for bad ids.
#[derive(Debug, Default, PartialEq)]
pub struct WorkspaceRecommendations {
    pub recommendations: Vec<String>,
    pub unwanted: Vec<String>,
    pub warning: Option<String>,
}

pub fn workspace_recommendations(configs: &[ExtensionsConfig]) -> WorkspaceRecommendations {
    let pattern = regex::Regex::new(r"^(?:[a-zA-Z0-9][a-zA-Z0-9-]*\.[a-zA-Z0-9][a-zA-Z0-9-]*|(?i:zed)\.[a-zA-Z0-9_-]+)$").expect("EXTENSION_IDENTIFIER_PATTERN with a Zed id's `_`");
    let mut invalid: Vec<&str> = Vec::new();
    for id in configs.iter().flat_map(|config| config.recommendations.iter().flatten()) {
        if !pattern.is_match(id) && !invalid.contains(&id.as_str()) {
            invalid.push(id);
        }
    }
    let mut result = WorkspaceRecommendations::default();
    for config in configs {
        result.unwanted.extend(config.unwanted_recommendations.iter().flatten().filter(|id| !invalid.contains(&id.as_str())).map(|id| id.to_lowercase()));
        result.recommendations.extend(config.recommendations.iter().flatten().filter(|id| !invalid.contains(&id.as_str())).cloned());
    }
    if !invalid.is_empty() {
        let message: String = invalid.iter().map(|id| format!("{id} (bad format) Expected: <provider>.<name>\n")).collect();
        result.warning = Some(format!("The {} extension(s) below, in workspace recommendations have issues:\n{message}", invalid.len()));
    }
    result
}

/// `ExtensionRecommendationsService.getWorkspaceRecommendations`: distinct lowercase ids that are neither unwanted
/// by the workspace nor ignored globally.
pub fn allowed_recommendations(workspace: &WorkspaceRecommendations, globally_ignored: &[String]) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for id in &workspace.recommendations {
        let id = id.to_lowercase();
        if !result.contains(&id) && !workspace.unwanted.contains(&id) && !globally_ignored.contains(&id) {
            result.push(id);
        }
    }
    result
}

/// The globally ignored ids as stored (a JSON array of ids).
pub fn parse_ignored(stored: Option<&str>) -> Vec<String> {
    stored.and_then(|text| serde_json::from_str::<Vec<String>>(text).ok()).unwrap_or_default().iter().map(|id| id.to_lowercase()).collect()
}

/// extensionRecommendationNotificationService.ts `promptRecommendationsNotification`: the message names the one
/// extension and its publisher, else up to two publishers; `name` is what they are recommended for.
pub fn prompt_message(extensions: &[(String, String)], name: &str) -> String {
    let what = match extensions {
        [(name, publisher)] => crate::nls::localize_args("vs/workbench/contrib/extensions/browser/extensionRecommendationNotificationService#extensionFromPublisher", "'{0}' extension from {1}", &[name, publisher]),
        _ => {
            let mut publishers: Vec<&str> = Vec::new();
            for (_, publisher) in extensions {
                if !publishers.contains(&publisher.as_str()) {
                    publishers.push(publisher);
                }
            }
            match publishers.as_slice() {
                [one] => crate::nls::localize_args("vs/workbench/contrib/extensions/browser/extensionRecommendationNotificationService#extensionsFromPublisher", "extensions from {0}", &[one]),
                [first, second] => crate::nls::localize_args("vs/workbench/contrib/extensions/browser/extensionRecommendationNotificationService#extensionsFromPublishers", "extensions from {0} and {1}", &[first, second]),
                [first, second, ..] => crate::nls::localize_args("vs/workbench/contrib/extensions/browser/extensionRecommendationNotificationService#extensionsFromMultiplePublishers", "extensions from {0}, {1} and others", &[first, second]),
                [] => String::new(),
            }
        }
    };
    crate::nls::localize_args("vs/workbench/contrib/extensions/browser/extensionRecommendationNotificationService#recommended", "Do you want to install the recommended {0} for {1}?", &[&what, name])
}

/// `promptImportantRecommendations`: the ids `rules` (product.json `extensionRecommendations`) names for a file, and
/// whether one matched its language, not its path. `os` is the port's own condition: the one system the extension runs on.
/// shortcut: every condition counts as `important`, `whenInstalled` and `contentPattern` are not read; port them when port/product.json needs one.
pub fn file_recommendations(rules: &Value, uri: &str, language: &str, installed: &[String]) -> (Vec<String>, bool) {
    let is_installed = |id: &Value| id.as_str().is_some_and(|id| installed.iter().any(|installed| installed.eq_ignore_ascii_case(id)));
    let mut ids = Vec::new();
    let mut by_language = false;
    for (id, rule) in rules.as_object().into_iter().flatten() {
        for condition in rule["onFileOpen"].as_array().into_iter().flatten() {
            let other_os = condition["os"].as_str().is_some_and(|os| os != std::env::consts::OS);
            if other_os || condition["whenNotInstalled"].as_array().into_iter().flatten().any(is_installed) {
                continue;
            }
            let language_matched = condition["languages"].as_array().into_iter().flatten().any(|id| id == language);
            let path_matched = condition["pathGlob"].as_str().is_some_and(|pattern| glob::match_pattern(pattern, uri, glob::Options { ignore_case: true, ..glob::Options::default() }));
            if language_matched || path_matched {
                by_language |= language_matched;
                ids.push(id.to_lowercase());
                break;
            }
        }
    }
    (ids, by_language)
}

/// The ids the user has not turned down or answered for `language` (`filterIgnoredOrNotAllowed`, `getPromptedRecommendations`).
pub fn unanswered_file_recommendations(profile: &storage::Storage, ids: &[String], language: &str) -> Vec<String> {
    let mut answered = parse_ignored(profile.get(IGNORED_RECOMMENDATIONS_KEY));
    answered.extend(parse_ignored(profile.get(IGNORED_IMPORTANT_RECOMMENDATIONS_KEY)));
    if language != crate::languages::PLAINTEXT {
        answered.extend(strings(&stored_object(profile, PROMPTED_RECOMMENDATIONS_KEY)[language]));
    }
    ids.iter().filter(|id| !answered.contains(id)).cloned().collect()
}

/// `addToPromptedRecommendations`.
pub fn add_prompted_recommendations(profile: &mut storage::Storage, language: &str, ids: &[String]) {
    let mut prompted = stored_object(profile, PROMPTED_RECOMMENDATIONS_KEY);
    prompted[language] = json!(with_new(strings(&prompted[language]), ids));
    profile.set(PROMPTED_RECOMMENDATIONS_KEY, prompted.to_string());
}

/// `addToImportantRecommendationsIgnore`.
pub fn ignore_important_recommendations(profile: &mut storage::Storage, ids: &[String]) {
    let ignored = with_new(parse_ignored(profile.get(IGNORED_IMPORTANT_RECOMMENDATIONS_KEY)), ids);
    profile.set(IGNORED_IMPORTANT_RECOMMENDATIONS_KEY, json!(ignored).to_string());
}

/// `storeCachedRecommendations`: what the Recommended view lists.
pub fn remember_file_recommendations(profile: &mut storage::Storage, ids: &[String], now: u64) {
    let mut remembered = stored_object(profile, FILE_RECOMMENDATIONS_KEY);
    for id in ids {
        remembered[id] = json!(now);
    }
    profile.set(FILE_RECOMMENDATIONS_KEY, remembered.to_string());
}

/// `getCachedRecommendations`: the matches of the last week that `rules` still names, latest first.
pub fn remembered_file_recommendations(profile: &storage::Storage, rules: &Value, now: u64) -> Vec<String> {
    let ignored = parse_ignored(profile.get(IGNORED_RECOMMENDATIONS_KEY));
    let known: Vec<String> = rules.as_object().into_iter().flatten().map(|(id, _)| id.to_lowercase()).collect();
    let remembered = stored_object(profile, FILE_RECOMMENDATIONS_KEY);
    let mut found: Vec<(u64, &String)> = remembered.as_object().into_iter().flatten().filter_map(|(id, time)| Some((time.as_u64()?, id))).collect();
    found.retain(|(time, id)| now.saturating_sub(*time) <= WEEK_MS && known.contains(id) && !ignored.contains(id));
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, id)| id.clone()).collect()
}

fn with_new(mut ids: Vec<String>, more: &[String]) -> Vec<String> {
    for id in more {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

fn stored_object(profile: &storage::Storage, key: &str) -> Value {
    profile.get(key).and_then(|text| serde_json::from_str(text).ok()).filter(Value::is_object).unwrap_or_else(|| Value::Object(Map::new()))
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// RSCode product tips are scoped to a reviewed endpoint. A user store with the same id
/// or a different protocol must never inherit them, even when it shadows a store name.
pub fn product_recommendations(distribution: &Value, sources: &Value, stores: &exthost::stores::Stores) -> Vec<(String, String)> {
    let mut tips = Vec::new();
    for source in sources.as_array().into_iter().flatten() {
        let Some(key) = source["id"].as_str() else { continue };
        let Some(store) = stores.find(key) else { continue };
        if !store.enabled || store.id != key || store.origin != exthost::stores::Origin::Product || source["url"] != store.url || source["type"] != store.kind.as_str() || source["publicKey"].as_str() != store.public_key.as_deref() {
            continue;
        }
        for (id, rule) in distribution[key].as_object().into_iter().flatten() {
            if rule["mode"] == "recommended" {
                tips.push((key.to_owned(), id.clone()));
            }
        }
    }
    tips
}

/// Record the offer once per profile so closing the toast also dismisses it across restarts.
pub fn pending_product_tip(profile: &storage::Storage, source: &str, id: &str) -> Option<String> {
    let key = format!("extensionsAssistant/productRecommendations/{source}/{id}");
    (profile.get(&key).is_none() && !parse_ignored(profile.get(IGNORED_RECOMMENDATIONS_KEY)).iter().any(|ignored| ignored.eq_ignore_ascii_case(id))).then_some(key)
}

#[cfg(test)]
mod tests;
