use super::*;

fn temp_folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("rscode-recommendations-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn write(folder: &Path, dir: &str, text: &str) {
    std::fs::create_dir_all(folder.join(dir)).unwrap();
    std::fs::write(folder.join(dir).join("extensions.json"), text).unwrap();
}

#[test]
fn rscode_wins_per_key_over_vscode() {
    let folder = temp_folder("per-key");
    write(&folder, ".vscode", r#"{ // comment
        "recommendations": ["a.vscode"], "unwantedRecommendations": ["b.vscode"], }"#);
    write(&folder, ".rscode", r#"{ "recommendations": ["a.rscode"] }"#);
    let config = read_folder_config(&folder);
    assert_eq!(config.recommendations, Some(vec!["a.rscode".into()]));
    assert_eq!(config.unwanted_recommendations, Some(vec!["b.vscode".into()]), "a key only .vscode has stays");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn workspace_file_extensions_key() {
    let folder = temp_folder("workspace-file");
    let file = folder.join("a.code-workspace");
    std::fs::write(&file, r#"{ "folders": [], "extensions": { "recommendations": ["pub.ws", 3] } }"#).unwrap();
    assert_eq!(read_workspace_file_config(&file).unwrap().recommendations, Some(vec!["pub.ws".into()]), "non string entries are dropped");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn bad_ids_are_dropped_with_a_warning_and_unwanted_ones_filtered() {
    let configs = [
        ExtensionsConfig { recommendations: Some(vec!["Pub.One".into(), "bad id".into(), "pub.two".into()]), unwanted_recommendations: Some(vec!["pub.two".into()]) },
        ExtensionsConfig { recommendations: Some(vec!["pub.one".into(), "pub.three".into()]), unwanted_recommendations: None },
    ];
    let workspace = workspace_recommendations(&configs);
    assert_eq!(workspace.warning.as_deref(), Some("The 1 extension(s) below, in workspace recommendations have issues:\nbad id (bad format) Expected: <provider>.<name>\n"));
    assert_eq!(allowed_recommendations(&workspace, &[]), ["pub.one", "pub.three"]);
    assert_eq!(allowed_recommendations(&workspace, &parse_ignored(Some(r#"["PUB.THREE"]"#))), ["pub.one"]);
}

#[test]
fn a_zed_id_with_an_underscore_is_a_recommendation() {
    let configs = [ExtensionsConfig { recommendations: Some(vec!["zed.git_firefly".into(), "pub_lisher.name".into()]), unwanted_recommendations: None }];
    let workspace = workspace_recommendations(&configs);
    assert_eq!(workspace.recommendations, ["zed.git_firefly"]);
    assert_eq!(workspace.warning.as_deref(), Some("The 1 extension(s) below, in workspace recommendations have issues:\npub_lisher.name (bad format) Expected: <provider>.<name>\n"));
}

#[test]
fn prompt_names_one_extension_or_its_publishers() {
    let one = |name: &str, publisher: &str| (name.to_owned(), publisher.to_owned());
    assert_eq!(prompt_message(&[one("Rust", "rust-lang")], "this repository"), "Do you want to install the recommended 'Rust' extension from rust-lang for this repository?");
    assert_eq!(prompt_message(&[one("A", "p"), one("B", "p")], "this repository"), "Do you want to install the recommended extensions from p for this repository?");
    assert_eq!(prompt_message(&[one("A", "p"), one("B", "q")], "this repository"), "Do you want to install the recommended extensions from p and q for this repository?");
    assert_eq!(prompt_message(&[one("A", "p"), one("B", "q"), one("C", "r")], "this repository"), "Do you want to install the recommended extensions from p, q and others for this repository?");
}

#[test]
fn an_open_file_is_offered_the_extensions_of_its_language_or_path() {
    let rules = json!({
        "Pub.Rust": { "onFileOpen": [{ "languages": ["rust"], "important": true }] },
        "pub.wgsl": { "onFileOpen": [{ "pathGlob": "**/*.{wgsl,wesl}", "important": true }] },
        "pub.python": { "onFileOpen": [{ "languages": ["python"], "important": true, "whenNotInstalled": ["other.python"] }] }
    });
    let offered = |uri: &str, language: &str, installed: &[String]| file_recommendations(&rules, uri, language, installed);
    assert_eq!(offered("file:///w/main.rs", "rust", &[]), (vec!["pub.rust".to_owned()], true));
    assert_eq!(offered("file:///w/Shader.WGSL", "plaintext", &[]), (vec!["pub.wgsl".to_owned()], false));
    assert_eq!(offered("file:///w/a.py", "python", &[]), (vec!["pub.python".to_owned()], true));
    assert_eq!(offered("file:///w/a.py", "python", &["Other.Python".to_owned()]), (Vec::new(), false));
    assert_eq!(offered("file:///w/a.txt", "plaintext", &[]), (Vec::new(), false));
    let rules = json!({
        "pub.here": { "onFileOpen": [{ "languages": ["swift"], "os": std::env::consts::OS }] },
        "pub.elsewhere": { "onFileOpen": [{ "languages": ["swift"], "os": "another" }] }
    });
    assert_eq!(file_recommendations(&rules, "file:///w/a.swift", "swift", &[]).0, ["pub.here"]);
}

/// Every id is `publisher.name` and every rule has a condition this port reads, or it would never match.
#[test]
fn the_product_s_file_recommendations_cover_each_core_language() {
    let rules = crate::product::get("extensionRecommendations");
    for (id, rule) in rules.as_object().unwrap() {
        assert_eq!(id.split('.').count(), 2, "{id}");
        for condition in rule["onFileOpen"].as_array().unwrap() {
            assert!(condition["languages"].is_array() || condition["pathGlob"].is_string(), "{id}");
            assert!(condition["os"].is_null() || ["linux", "macos", "windows"].iter().any(|os| condition["os"] == *os), "{id}");
            assert!(condition["whenInstalled"].is_null() && condition["contentPattern"].is_null(), "{id}");
        }
    }
    let first = |uri: &str, language: &str| file_recommendations(rules, uri, language, &[]).0;
    for (language, id) in [("rust", "rust-lang.rust-analyzer"), ("go", "golang.go"), ("c", "llvm-vs-code-extensions.vscode-clangd"), ("cpp", "llvm-vs-code-extensions.vscode-clangd"), ("python", "ms-python.python"), ("csharp", "muhammad-sammy.csharp"), ("php", "bmewburn.vscode-intelephense-client"), ("swift", "swiftlang.swift-vscode"), ("sql", "mtxr.sqltools")] {
        assert!(first("file:///w/file", language).iter().any(|found| found == id), "{language}");
    }
    assert_eq!(first("file:///w/a.wgsl", "plaintext"), ["wgsl-analyzer.wgsl-analyzer"]);
    assert_eq!(first("file:///w/eslint.config.js", "javascript"), ["dbaeumer.vscode-eslint"]);
}

#[test]
fn an_answered_file_recommendation_is_not_offered_again() {
    let folder = temp_folder("file-recommendations");
    let mut profile = storage::Storage::open(&folder.join("state.vscdb"));
    let ids = ["pub.a".to_owned(), "pub.b".to_owned(), "pub.c".to_owned(), "pub.d".to_owned()];
    assert_eq!(unanswered_file_recommendations(&profile, &ids, "rust"), ids);
    add_prompted_recommendations(&mut profile, "rust", &ids[..1]);
    ignore_important_recommendations(&mut profile, &ids[1..2]);
    profile.set(IGNORED_RECOMMENDATIONS_KEY, r#"["Pub.C"]"#.into());
    assert_eq!(unanswered_file_recommendations(&profile, &ids, "rust"), ["pub.d"]);
    assert_eq!(unanswered_file_recommendations(&profile, &ids, "c"), ["pub.a", "pub.d"], "an answer counts for its language");
    drop(profile);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_recommended_view_keeps_a_week_of_opened_files_latest_first() {
    let folder = temp_folder("file-recommendations-week");
    let mut profile = storage::Storage::open(&folder.join("state.vscdb"));
    let rules = json!({ "Pub.Old": {}, "pub.first": {}, "pub.last": {} });
    remember_file_recommendations(&mut profile, &["pub.old".to_owned()], 0);
    remember_file_recommendations(&mut profile, &["pub.first".to_owned(), "pub.dropped".to_owned()], 1);
    remember_file_recommendations(&mut profile, &["pub.last".to_owned()], 2);
    assert_eq!(remembered_file_recommendations(&profile, &rules, WEEK_MS), ["pub.last", "pub.first", "pub.old"]);
    assert_eq!(remembered_file_recommendations(&profile, &rules, WEEK_MS + 1), ["pub.last", "pub.first"]);
    drop(profile);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn product_distribution_recommends_only_from_the_reviewed_enabled_source() {
    use exthost::stores::{StoreSettings, Stores};
    use serde_json::json;
    let sources = json!([{"id":"test","name":"Test","type":"vscode","url":"https://example.org/gallery"}]);
    let distribution = json!({"test":{"pub.theme":{"mode":"recommended"},"pub.other":{},"pub.opt":{"mode":"optional"},"pub.local":{"mode":"builtin"}}});
    let offers = |user: Value| {
        let settings = StoreSettings { product: Some(&sources), user: Some(&user), ..Default::default() };
        let (stores, _) = Stores::from_settings(&settings, "1.151.0");
        product_recommendations(&distribution, &sources, &stores)
    };
    assert_eq!(offers(json!([])), [("test".to_owned(), "pub.theme".to_owned())]);
    assert!(offers(json!([{"id":"test","enabled":false}])).is_empty());
    assert!(offers(json!([{"id":"test","url":"https://example.net/gallery"}])).is_empty());
}

#[test]
fn product_distribution_dismissal_survives_restart_per_source_and_profile() {
    let folder = temp_folder("product-tip");
    let path = folder.join("state.vscdb");
    {
        let mut profile = storage::Storage::open(&path);
        let key = pending_product_tip(&profile, "test", "pub.theme").unwrap();
        profile.set(&key, "true".into());
    }
    let mut profile = storage::Storage::open(&path);
    assert!(pending_product_tip(&profile, "test", "pub.theme").is_none());
    assert!(pending_product_tip(&profile, "other", "pub.theme").is_some());
    profile.set(IGNORED_RECOMMENDATIONS_KEY, r#"["Pub.Theme"]"#.into());
    assert!(pending_product_tip(&profile, "other", "pub.theme").is_none());
    drop(profile);
    std::fs::remove_dir_all(folder).unwrap();
}
