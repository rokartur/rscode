use std::path::Path;

use config::registry::Registry;

use super::*;
use crate::languages::Languages;

fn languages() -> Languages {
    Languages::new(&exthost::scan::scan_builtin_extensions(&Path::new(env!("VSCODE_SRC")).join("extensions")).unwrap())
}

/// Settings with `user` as the user's settings.json.
fn settings(name: &str, user: &str) -> Settings {
    let dir = std::env::temp_dir().join(format!("vsrustium-grammars-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), user).unwrap();
    let settings = Settings::load(Registry::with_extensions(&[]), dir.clone(), None);
    std::fs::remove_dir_all(&dir).unwrap();
    settings
}

fn resolved(languages: &Languages, settings: &Settings, language: &str) -> (String, &'static str) {
    let provider = languages.grammar_providers.resolve(language, settings, Some(Path::new("/a.ts"))).expect("a grammar");
    (provider.extension_id.clone(), provider.kind_label())
}

/// Built-in tree-sitter grammars register first, so the last one registered, the extension's TextMate grammar, wins.
#[test]
fn the_last_grammar_registered_wins() {
    let languages = languages();
    let settings = settings("order", "{}");
    let providers: Vec<_> = languages.grammar_providers.providers("typescript").iter().map(|provider| (provider.extension_id.as_str(), provider.kind_label(), provider.provider_label())).collect();
    assert_eq!(providers, [("vscode.tree-sitter-wasm", "tree-sitter", "built-in".to_string()), ("vscode.typescript", "TextMate", "built-in".to_string())]);
    assert_eq!(resolved(&languages, &settings, "typescript"), ("vscode.typescript".into(), "TextMate"));
    assert_eq!(languages.grammar_providers.providers("regex").len(), 1, "regex is a grammar for injections only");
}

/// `editor.experimental.preferTreeSitter.<language>` picks VS Code's tree-sitter grammar of its four languages.
#[test]
fn prefer_tree_sitter_picks_the_built_in_tree_sitter_grammar() {
    let languages = languages();
    let settings = settings("prefer", r#"{ "editor.experimental.preferTreeSitter.typescript": true, "editor.experimental.preferTreeSitter.css": false }"#);
    assert_eq!(resolved(&languages, &settings, "typescript"), (VSCODE_TREE_SITTER.into(), "tree-sitter"));
    assert_eq!(resolved(&languages, &settings, "css"), ("vscode.css".into(), "TextMate"));
}

/// The language's `editor.grammar` wins over `preferTreeSitter` and the registration order.
#[test]
fn the_grammar_setting_wins() {
    let languages = languages();
    let settings = settings("setting", r#"{ "editor.experimental.preferTreeSitter.typescript": true, "[typescript]": { "editor.grammar": "vscode.typescript" }, "[css]": { "editor.grammar": "vscode.tree-sitter-wasm" } }"#);
    assert_eq!(resolved(&languages, &settings, "typescript"), ("vscode.typescript".into(), "TextMate"));
    assert_eq!(resolved(&languages, &settings, "css"), (VSCODE_TREE_SITTER.into(), "tree-sitter"));
}

/// An id no installed extension has, and a grammar that fails to load, fall back to the next rule.
#[test]
fn an_uninstalled_or_failed_grammar_falls_back() {
    let mut languages = languages();
    let settings = settings("fallback", r#"{ "[typescript]": { "editor.grammar": "someone.uninstalled" } }"#);
    assert_eq!(resolved(&languages, &settings, "typescript"), ("vscode.typescript".into(), "TextMate"));
    languages.register_tree_sitter_grammar(
        TreeSitterRegistration {
            base_scope: Some("source.ts".into()),
            capture_names: CaptureNames::Zed,
            extension_id: "someone.broken".into(),
            grammar: "typescript".into(),
            highlights: PathBuf::from("/nonexistent/highlights.scm"),
            injections: None,
            language_id: "typescript".into(),
            outline: None,
            wasm: PathBuf::from("/nonexistent/tree-sitter-typescript.wasm"),
        },
        false,
        "Broken Grammar",
    );
    let (extension_id, kind) = resolved(&languages, &settings, "typescript");
    assert_eq!((extension_id.as_str(), kind), ("someone.broken", "tree-sitter"), "the last one registered");
    let GrammarKind::TreeSitter(grammar) = &languages.grammar_providers.resolve("typescript", &settings, None).unwrap().kind else { unreachable!() };
    assert!(grammar.load().is_err());
    assert_eq!(resolved(&languages, &settings, "typescript"), ("vscode.typescript".into(), "TextMate"));
    assert_eq!(languages.grammar_providers.providers("typescript")[2].provider_label(), "Broken Grammar");
}

fn toml_registration() -> TreeSitterRegistration {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../port/fixtures/zed-toml");
    TreeSitterRegistration {
        base_scope: Some("source.toml".into()),
        capture_names: CaptureNames::Zed,
        extension_id: "someone.toml".into(),
        grammar: "toml".into(),
        highlights: fixture.join("highlights.scm"),
        injections: None,
        language_id: "toml".into(),
        outline: None,
        wasm: fixture.join("toml.wasm"),
    }
}

/// An injection names a language by its id, an alias, a file extension or a file name, whether the language or
/// its tree-sitter grammar registered first.
#[test]
fn the_injection_index_knows_a_language_by_each_of_its_names() {
    let mut languages = languages();
    let index = languages.grammar_providers.injections().current();
    assert!(["typescript", "TypeScript", "ts", "ini", "Ini"].iter().all(|name| index.knows(name)));
    assert!(!index.knows("gitconfig"), "properties has no tree-sitter grammar");
    let ini = Grammars::vscode_tree_sitter().find(|registration| registration.language_id == "ini").unwrap();
    languages.register_tree_sitter_grammar(TreeSitterRegistration { extension_id: "someone.properties".into(), language_id: "properties".into(), ..ini }, false, "");
    let index = languages.grammar_providers.injections().current();
    assert!(["gitconfig", "properties", "Properties", "cfg"].iter().all(|name| index.knows(name)));
    assert!(!index.knows("toml"));
    languages.register_tree_sitter_grammar(toml_registration(), false, "");
    assert!(languages.grammar_providers.injections().current().knows("TOML"), "a language no extension declares, by its id");
}

/// The registry of another set of running extensions resolves the injections of the trees opened before it.
#[test]
fn a_rebuilt_registry_takes_over_the_injections_of_the_open_trees() {
    let previous = languages();
    let open_trees = previous.grammar_providers.injections().clone();
    let mut languages = languages();
    languages.register_tree_sitter_grammar(toml_registration(), false, "");
    languages.grammar_providers.take_over_injections(&previous.grammar_providers);
    assert!(Arc::ptr_eq(languages.grammar_providers.injections(), &open_trees));
    assert!(open_trees.current().knows("toml"));
    languages.register_tree_sitter_grammar(TreeSitterRegistration { language_id: "toml2".into(), ..toml_registration() }, false, "");
    assert!(open_trees.current().knows("toml2"), "a grammar registered after the take-over");
}

/// Two Zed extensions with a grammar for one language: the one installed last colors it, Change Grammar lists both.
#[test]
fn of_two_zed_extensions_for_one_language_the_last_installed_wins() {
    let root = std::env::temp_dir().join(format!("vsrustium-grammars-two-zed-{}", std::process::id()));
    let package = |folder: &str, id: &str, name: &str| {
        let folder = root.join(folder);
        exthost::zed_manifest::test_support::write_package(&folder);
        let manifest = exthost::zed_manifest::test_support::MANIFEST.replace("id = \"toml\"", &format!("id = \"{id}\"")).replace("name = \"TOML\"", &format!("name = \"{name}\""));
        std::fs::write(folder.join("extension.toml"), manifest).unwrap();
        exthost::scan::scan_extension(&folder, false).unwrap()
    };
    let mut extensions = vec![package("first", "toml", "TOML"), package("second", "toml-two", "TOML Two")];
    exthost::zed_manifest::resolve_language_ids(&mut extensions, &[]);
    let languages = Languages::new(&extensions);
    let settings = settings("two-zed", "{}");
    let providers: Vec<_> = languages.grammar_providers.providers("toml").iter().map(|provider| (provider.extension_id.as_str(), provider.kind_label(), provider.provider_label())).collect();
    assert_eq!(providers, [("zed.toml", "tree-sitter", "TOML".to_owned()), ("zed.toml-two", "tree-sitter", "TOML Two".to_owned())]);
    assert_eq!(resolved(&languages, &settings, "toml"), ("zed.toml-two".into(), "tree-sitter"));
    std::fs::remove_dir_all(root).unwrap();
}
