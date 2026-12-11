//! outlineModel.ts `OutlineModelService` and documentSymbols.ts: the document symbols of a model from every
//! `DocumentSymbolProvider`, cached per model version, and the `_executeDocumentSymbolProvider` API command. The port
//! adds one provider of its own: the outline query of a document's tree-sitter grammar (`crate::syntax::outline`).

use std::sync::Arc;

use gpui::{AppContext, Context, Task};
use serde_json::{Value, json};

use super::Workbench;
use crate::commands::Outcome;
use crate::language_features::Candidate;
use crate::outline_model::{DocumentSymbol, OutlineModel, Range};

pub(super) const REGISTER: &str = "$registerDocumentSymbolProvider";
/// The tree-sitter outline: a provider of each document whose grammar is a tree-sitter one with an outline query.
pub(super) const TREE_SITTER_OUTLINE_PROVIDER: u64 = u64::MAX - 6;

/// `LRUCache<string, CacheEntry>(15, 0.7)`: the model id, the version and the provider handles the outline was
/// computed for, and the outline, the last used last.
#[derive(Default)]
pub(super) struct DocumentSymbols {
    cache: Vec<(u32, u32, Vec<u64>, OutlineModel)>,
}

const CACHE_LIMIT: usize = 15;
/// `LRUCache.checkTrim`: past the limit it keeps `Math.round(15 * 0.7)`.
const CACHE_TRIM: usize = 11;

impl Workbench {
    pub(super) fn register_tree_sitter_outline_provider(&mut self) {
        self.language_features.register(REGISTER, vec![json!(TREE_SITTER_OUTLINE_PROVIDER), json!({ "language": "*" }), Value::Null]);
    }

    pub(super) fn register_document_symbol_commands(&mut self) {
        self.commands.register("_executeDocumentSymbolProvider", |workbench, args, _, cx| {
            let Some((scheme, path)) = args.first().and_then(|uri| super::host_requests::uri_parts(uri).ok()) else { return Outcome::error("Illegal argument") };
            let Some(model_id) = workbench.editors.model(scheme, &path).map(|editor| editor.model_id) else {
                return Outcome::error("Illegal argument");
            };
            let outline = workbench.outline_model(model_id, cx);
            let (sender, receiver) = futures::channel::oneshot::channel();
            cx.spawn(async move |_, _| {
                let symbols = outline.await.map(|outline| outline.top_level_symbols().into_iter().map(symbol_dto).collect()).unwrap_or_default();
                let _ = sender.send(Ok(Value::Array(symbols)));
            })
            .detach();
            Outcome::Pending(receiver)
        });
    }

    /// `documentSymbolProvider.has(model)`.
    pub(super) fn has_document_symbol_provider(&self, model_id: u32) -> bool {
        self.editors.editor_by_id(model_id).is_some_and(|editor| !self.document_symbol_providers(editor).is_empty())
    }

    /// The document symbol providers of a model in score order, each handle with its display name; the tree-sitter
    /// outline only while the model's grammar has an outline query.
    pub(super) fn document_symbol_providers(&self, editor: &crate::editor::OpenEditor) -> Vec<(u64, Option<String>)> {
        let document = editor.document();
        let uri = document.uri();
        let outline_grammar = tree_sitter_outline_grammar(&document.tokens).is_some();
        self.language_features
            .ordered(REGISTER, &Candidate { uri: &uri, language: &document.language_id })
            .into_iter()
            .filter(|registration| registration.handle != TREE_SITTER_OUTLINE_PROVIDER || outline_grammar)
            .map(|registration| match registration.handle {
                TREE_SITTER_OUTLINE_PROVIDER => (registration.handle, document.tokens.provider().map(|provider| provider.provider_label())),
                _ => (registration.handle, registration.display_name.clone()),
            })
            .collect()
    }

    /// The symbols of the tree-sitter outline, computed on the background executor from the tree of the model's
    /// version over the text it was parsed from; none once the model moved on.
    pub(super) fn tree_sitter_document_symbols(&self, editor: &crate::editor::OpenEditor, cx: &mut Context<Self>) -> Task<Vec<DocumentSymbol>> {
        let document = editor.document();
        let (Some(grammar), Some(tree_text)) = (tree_sitter_outline_grammar(&document.tokens), document.tokens.tree_text()) else { return Task::ready(Vec::new()) };
        cx.background_spawn(async move {
            let Some(query) = grammar.outline() else { return Vec::new() };
            tree_text.read(|parsed, text| crate::syntax::outline::document_symbols(&query, parsed.tree(), text.text())).await.unwrap_or_default()
        })
    }

    /// `OutlineModelService.getOrCreate`: the cached model of this version, else every provider asked in score order
    /// (a failing one gives no symbols), grouped by provider under its display name. `None` for a closed model.
    pub(super) fn outline_model(&mut self, model_id: u32, cx: &mut Context<Self>) -> Task<Option<OutlineModel>> {
        let Some(editor) = self.editors.editor_by_id(model_id).or_else(|| self.editors.all_tabs().find(|editor| editor.model_id == model_id)) else { return Task::ready(None) };
        let version = editor.text_model().version_id;
        let uri = editor.document().uri();
        let registrations = self.document_symbol_providers(editor);
        // outlineModel.ts `getOrCreate`: a provider registered or gone since makes the cached outline stale.
        let providers: Vec<u64> = registrations.iter().map(|(handle, _)| *handle).collect();
        if let Some(index) = self.document_symbols.cache.iter().position(|(id, cached, handles, _)| *id == model_id && *cached == version && *handles == providers) {
            let entry = self.document_symbols.cache.remove(index);
            let outline = entry.3.clone();
            self.document_symbols.cache.push(entry);
            return Task::ready(Some(outline));
        }
        let mut calls = Vec::new();
        for (handle, display_name) in registrations {
            let label = display_name.unwrap_or_else(|| "Unknown Outline Provider".to_owned());
            let call = match handle {
                TREE_SITTER_OUTLINE_PROVIDER => SymbolCall::TreeSitter(self.tree_sitter_document_symbols(editor, cx)),
                _ => SymbolCall::Host(self.host.call_cancellable("ExtHostLanguageFeatures", "$provideDocumentSymbols", vec![json!(handle), uri.clone()])),
            };
            calls.push((label, call));
        }
        cx.spawn(async move |workbench, cx| {
            let mut answers = Vec::new();
            for (label, call) in calls {
                let symbols = match call {
                    SymbolCall::TreeSitter(task) => task.await,
                    SymbolCall::Host(call) => match call.await {
                        Ok(Ok(Value::Array(symbols))) => symbols.iter().filter_map(DocumentSymbol::from_dto).collect(),
                        _ => Vec::new(),
                    },
                };
                answers.push((label, symbols));
            }
            let outline = OutlineModel::new(answers);
            let _ = workbench.update(cx, |workbench, _| {
                let cache = &mut workbench.document_symbols.cache;
                cache.retain(|(id, ..)| *id != model_id);
                cache.push((model_id, version, providers, outline.clone()));
                if cache.len() > CACHE_LIMIT {
                    cache.drain(..cache.len() - CACHE_TRIM);
                }
            });
            Some(outline)
        })
    }
}

/// One provider's answer to come.
pub(super) enum SymbolCall {
    Host(futures::channel::oneshot::Receiver<Result<Value, Value>>),
    TreeSitter(Task<Vec<DocumentSymbol>>),
}

/// The tree-sitter grammar of the tokenization when it has an outline query.
fn tree_sitter_outline_grammar(tokens: &crate::syntax::Tokenization) -> Option<Arc<crate::languages::TreeSitterGrammar>> {
    match &tokens.provider()?.kind {
        crate::languages::GrammarKind::TreeSitter(grammar) if grammar.registration.outline.is_some() && !grammar.failed() => Some(grammar.clone()),
        _ => None,
    }
}

fn range_dto(range: Range) -> Value {
    json!({ "startLineNumber": range.start.0, "startColumn": range.start.1, "endLineNumber": range.end.0, "endColumn": range.end.1 })
}

/// `languages.DocumentSymbol` as the API command answers it.
pub(super) fn symbol_dto(symbol: &DocumentSymbol) -> Value {
    let mut dto = json!({
        "name": symbol.name,
        "detail": symbol.detail,
        "kind": symbol.kind,
        "tags": symbol.tags,
        "range": range_dto(symbol.range),
        "selectionRange": range_dto(symbol.selection_range),
        "children": symbol.children.iter().map(symbol_dto).collect::<Vec<_>>(),
    });
    if let Some(container) = &symbol.container_name {
        dto["containerName"] = json!(container);
    }
    dto
}
