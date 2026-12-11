//! The grammars that can tokenize each language, TextMate and tree-sitter, with the extension that provides each,
//! and the choice among them (docs/tree-sitter.md "Grammar choice").

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use config::configuration::Overrides;
use config::service::Settings;
use serde_json::Value;
use treesitter::{CaptureNames, InjectionResolver};

/// The extension id VS Code's own tree-sitter grammars register under, after their npm package `@vscode/tree-sitter-wasm`.
pub const VSCODE_TREE_SITTER: &str = "vscode.tree-sitter-wasm";

/// treeSitterLibraryService.ts `TREESITTER_ALLOWED_SUPPORT`, each with whether it has an injections query.
const VSCODE_TREE_SITTER_LANGUAGES: [(&str, bool); 4] = [("css", false), ("ini", false), ("regex", false), ("typescript", true)];

/// `EDITOR_EXPERIMENTAL_PREFER_TREESITTER`.
pub const PREFER_TREE_SITTER: &str = "editor.experimental.preferTreeSitter";

/// The language-overridable setting that names the extension whose grammar tokenizes a language.
pub const GRAMMAR_SETTING: &str = "editor.grammar";

static APP_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Where VS Code's tree-sitter grammars and queries are: the packaged app folder, else the VS Code tree.
pub fn set_app_root(root: &Path) {
    let _ = APP_ROOT.set(root.to_path_buf());
}

fn app_root() -> &'static Path {
    APP_ROOT.get_or_init(|| PathBuf::from(env!("VSCODE_SRC")))
}

/// languagesRegistry.ts `LanguageIdCodec`: each language id a number of its own for the life of the process, from 1,
/// so a token's language survives a registry rebuilt for another set of running extensions.
static LANGUAGE_IDS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// `LanguageIdCodec.encodeLanguageId`.
pub fn encode_language_id(language: &str) -> u32 {
    if let Some(position) = LANGUAGE_IDS.read().unwrap_or_else(PoisonError::into_inner).iter().position(|id| id == language) {
        return position as u32 + 1;
    }
    let mut ids = LANGUAGE_IDS.write().unwrap_or_else(PoisonError::into_inner);
    match ids.iter().position(|id| id == language) {
        Some(position) => position as u32 + 1,
        None => {
            ids.push(language.to_string());
            ids.len() as u32
        }
    }
}

/// `LanguageIdCodec.decodeLanguageId`.
pub fn decode_language_id(encoded_language_id: u32) -> Option<String> {
    let index = (encoded_language_id as usize).checked_sub(1)?;
    LANGUAGE_IDS.read().unwrap_or_else(PoisonError::into_inner).get(index).cloned()
}

fn read_query(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// A tree-sitter grammar an extension provides for a language: its wasm, its queries, how its captures are named
/// and the scope of text no capture covers.
#[derive(Clone, Debug)]
pub struct TreeSitterRegistration {
    pub base_scope: Option<String>,
    pub capture_names: CaptureNames,
    pub extension_id: String,
    /// The grammar's name in its wasm module, which exports `tree_sitter_<grammar>`.
    pub grammar: String,
    pub highlights: PathBuf,
    pub injections: Option<PathBuf>,
    pub language_id: String,
    /// Zed's `outline.scm`: the grammar's document symbols (`crate::syntax::outline`).
    pub outline: Option<PathBuf>,
    pub wasm: PathBuf,
}

/// A registered tree-sitter grammar, compiled on its first use off the main thread.
pub struct TreeSitterGrammar {
    pub registration: TreeSitterRegistration,
    pub encoded_language_id: u32,
    loaded: OnceLock<Result<Arc<treesitter::Grammar>, String>>,
    outline: OnceLock<Option<Arc<treesitter::OutlineQuery>>>,
}

impl TreeSitterGrammar {
    /// Reads the wasm and the queries and compiles them, once; slow (the highlights query alone takes tens of
    /// milliseconds), so never on the main thread.
    pub fn load(&self) -> Result<Arc<treesitter::Grammar>, String> {
        self.loaded.get_or_init(|| self.compile().map(Arc::new)).clone()
    }

    fn compile(&self) -> Result<treesitter::Grammar, String> {
        let registration = &self.registration;
        let wasm = std::fs::read(&registration.wasm).map_err(|error| format!("{}: {error}", registration.wasm.display()))?;
        let language = treesitter::load_language(&registration.grammar, &wasm).map_err(|error| error.to_string())?;
        let highlights = read_query(&registration.highlights)?;
        let injections = registration.injections.as_deref().map(read_query).transpose()?;
        treesitter::Grammar::new(treesitter::GrammarOptions {
            language_id: &registration.language_id,
            encoded_language_id: self.encoded_language_id,
            base_scope: registration.base_scope.as_deref(),
            language,
            highlights: &highlights,
            injections: injections.as_deref(),
            capture_names: registration.capture_names,
        })
        .map_err(|error| error.to_string())
    }

    /// The outline query, compiled on its first use with the grammar; none without `outline.scm` or when it does not
    /// compile, which is reported once as a message of the extension.
    pub fn outline(&self) -> Option<Arc<treesitter::OutlineQuery>> {
        self.outline
            .get_or_init(|| {
                let path = self.registration.outline.as_deref()?;
                let compiled = read_query(path).and_then(|source| treesitter::OutlineQuery::new(self.load()?.language(), &source).map_err(|error| format!("{}: {error}", path.display())));
                match compiled {
                    Ok(query) => query.map(Arc::new),
                    Err(error) => {
                        crate::perf::extension_point_message(&self.registration.extension_id, crate::notifications::Severity::Error, error);
                        None
                    }
                }
            })
            .clone()
    }

    /// The load failed; the grammar is passed over from then on.
    pub fn failed(&self) -> bool {
        matches!(self.loaded.get(), Some(Err(_)))
    }
}

#[derive(Clone)]
pub enum GrammarKind {
    TextMate { scope_name: String },
    TreeSitter(Arc<TreeSitterGrammar>),
}

/// One grammar that can tokenize a language and the extension that contributes it.
#[derive(Clone)]
pub struct GrammarProvider {
    pub builtin: bool,
    pub display_name: String,
    pub extension_id: String,
    pub kind: GrammarKind,
}

impl GrammarProvider {
    /// The same grammar of the same extension, also from the registry of another set of running extensions.
    pub fn same(&self, other: &GrammarProvider) -> bool {
        self.extension_id == other.extension_id
            && match (&self.kind, &other.kind) {
                (GrammarKind::TextMate { scope_name: a }, GrammarKind::TextMate { scope_name: b }) => a == b,
                (GrammarKind::TreeSitter(a), GrammarKind::TreeSitter(b)) => a.registration.language_id == b.registration.language_id && a.registration.wasm == b.registration.wasm,
                _ => false,
            }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            GrammarKind::TextMate { .. } => "TextMate",
            GrammarKind::TreeSitter(_) => "tree-sitter",
        }
    }

    /// Who provides the grammar, as the Change Grammar picker and the language status name it.
    pub fn provider_label(&self) -> String {
        if self.builtin {
            return "built-in".into();
        }
        if self.display_name.is_empty() { self.extension_id.clone() } else { self.display_name.clone() }
    }

    fn usable(&self) -> bool {
        match &self.kind {
            GrammarKind::TextMate { .. } => true,
            GrammarKind::TreeSitter(grammar) => !grammar.failed(),
        }
    }
}

/// The tree-sitter grammars by the names an injection can give their language: its id, aliases, file extensions and
/// file names.
#[derive(Default)]
pub struct TreeSitterIndex {
    /// Each language's tree-sitter grammars in registration order.
    grammars: HashMap<String, Vec<Arc<TreeSitterGrammar>>>,
    /// The language of each lowercased name.
    names: HashMap<String, String>,
}

impl TreeSitterIndex {
    fn grammar(&self, name: &str) -> Option<&Arc<TreeSitterGrammar>> {
        let name = name.to_lowercase();
        let language = self.names.get(&name).unwrap_or(&name);
        self.grammars.get(language)?.iter().rev().find(|grammar| !grammar.failed())
    }

    /// Whether `name` resolves to a grammar, without loading it.
    pub fn knows(&self, name: &str) -> bool {
        self.grammar(name).is_some()
    }
}

impl InjectionResolver for TreeSitterIndex {
    fn resolve(&self, name: &str) -> Option<Arc<treesitter::Grammar>> {
        self.grammar(name)?.load().ok()
    }
}

/// The injection index the trees of the open documents resolve through. A registry rebuilt for another set of
/// running extensions takes over the one it replaces (`Grammars::take_over_injections`), so a grammar registered
/// after a document opened reaches its tree.
#[derive(Default)]
pub struct InjectionLanguages(RwLock<Arc<TreeSitterIndex>>);

impl InjectionLanguages {
    pub fn current(&self) -> Arc<TreeSitterIndex> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set(&self, index: Arc<TreeSitterIndex>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = index;
    }
}

impl InjectionResolver for InjectionLanguages {
    fn resolve(&self, name: &str) -> Option<Arc<treesitter::Grammar>> {
        self.current().resolve(name)
    }
}

/// The grammar registry of the languages: per language its providers in registration order.
#[derive(Default)]
pub struct Grammars {
    providers: std::collections::HashMap<String, Vec<GrammarProvider>>,
    tree_sitter: Vec<Arc<TreeSitterGrammar>>,
    injections: Arc<InjectionLanguages>,
}

impl Grammars {
    /// VS Code's own tree-sitter grammars, registered before every extension's grammar so that a TextMate grammar
    /// stays the default as `editor.experimental.preferTreeSitter` defaults off.
    pub(crate) fn vscode_tree_sitter() -> impl Iterator<Item = TreeSitterRegistration> {
        let root = app_root();
        VSCODE_TREE_SITTER_LANGUAGES.into_iter().map(move |(language_id, has_injections)| {
            let query = |kind: &str| root.join(format!("src/vs/editor/common/languages/{kind}/{language_id}.scm"));
            TreeSitterRegistration {
                base_scope: None,
                capture_names: CaptureNames::Scopes,
                extension_id: VSCODE_TREE_SITTER.into(),
                grammar: language_id.into(),
                highlights: query("highlights"),
                injections: has_injections.then(|| query("injections")),
                language_id: language_id.into(),
                outline: None,
                wasm: root.join(format!("node_modules/@vscode/tree-sitter-wasm/wasm/tree-sitter-{language_id}.wasm")),
            }
        })
    }

    pub(super) fn register_tree_sitter(&mut self, registration: TreeSitterRegistration, builtin: bool, display_name: &str) {
        let language = registration.language_id.clone();
        let encoded_language_id = encode_language_id(&language);
        let grammar = Arc::new(TreeSitterGrammar { encoded_language_id, loaded: OnceLock::new(), outline: OnceLock::new(), registration });
        self.tree_sitter.push(grammar.clone());
        self.push(&language, GrammarProvider { builtin, display_name: display_name.into(), extension_id: grammar.registration.extension_id.clone(), kind: GrammarKind::TreeSitter(grammar) });
    }

    pub(super) fn register_textmate(&mut self, language: &str, scope_name: &str, extension_id: &str, builtin: bool, display_name: &str) {
        self.push(language, GrammarProvider { builtin, display_name: display_name.into(), extension_id: extension_id.into(), kind: GrammarKind::TextMate { scope_name: scope_name.into() } });
    }

    fn push(&mut self, language: &str, provider: GrammarProvider) {
        let providers = self.providers.entry(language.to_string()).or_default();
        providers.retain(|known| !known.same(&provider));
        providers.push(provider);
    }

    /// Publishes the injection index of the tree-sitter grammars registered so far under `names`, each lowercased
    /// name of a language with its id.
    pub(super) fn publish_injection_index(&self, names: HashMap<String, String>) {
        let mut grammars: HashMap<String, Vec<Arc<TreeSitterGrammar>>> = HashMap::new();
        for grammar in &self.tree_sitter {
            grammars.entry(grammar.registration.language_id.clone()).or_default().push(grammar.clone());
        }
        self.injections.set(Arc::new(TreeSitterIndex { grammars, names }));
    }

    /// The tree-sitter grammars by the names an injection gives their language, as the trees resolve them.
    pub fn injections(&self) -> &Arc<InjectionLanguages> {
        &self.injections
    }

    /// Takes the place of `previous`, the registry of the extensions that ran before: the trees resolving through
    /// its injection index resolve through this registry's grammars from now on.
    pub fn take_over_injections(&mut self, previous: &Grammars) {
        previous.injections.set(self.injections.current());
        self.injections = previous.injections.clone();
    }

    /// Every grammar of `language`, in registration order.
    pub fn providers(&self, language: &str) -> &[GrammarProvider] {
        self.providers.get(language).map_or(&[], Vec::as_slice)
    }

    /// tokenizationTextModelPart.ts `_createTokenBackend` with a choice among the grammars: the extension
    /// `editor.grammar` names for the language, else with `editor.experimental.preferTreeSitter.<language>` VS
    /// Code's tree-sitter grammar of one of its four languages, else the last one registered. A grammar that failed
    /// to load is passed over.
    pub fn resolve(&self, language: &str, settings: &Settings, resource: Option<&Path>) -> Option<&GrammarProvider> {
        let providers = self.providers(language);
        let overrides = Overrides { resource, override_identifier: Some(language) };
        let named = settings.get_value(Some(GRAMMAR_SETTING), &overrides).and_then(|value| value.as_str().map(str::to_string)).filter(|id| !id.is_empty());
        if let Some(provider) = named.and_then(|id| providers.iter().rev().find(|provider| provider.extension_id.eq_ignore_ascii_case(&id) && provider.usable())) {
            return Some(provider);
        }
        let prefer_tree_sitter = VSCODE_TREE_SITTER_LANGUAGES.iter().any(|(id, _)| *id == language) && settings.get_value(Some(&format!("{PREFER_TREE_SITTER}.{language}")), &Overrides::default()) == Some(Value::Bool(true));
        if prefer_tree_sitter && let Some(provider) = providers.iter().rev().find(|provider| provider.extension_id == VSCODE_TREE_SITTER && provider.usable()) {
            return Some(provider);
        }
        providers.iter().rev().find(|provider| provider.usable())
    }
}

#[cfg(test)]
mod tests;
