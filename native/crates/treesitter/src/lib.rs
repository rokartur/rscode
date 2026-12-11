//! Syntax highlighting with tree-sitter grammars compiled to wasm, as VS Code 1.148's tree-sitter backend does
//! it, with injected languages and Zed's capture names on top (docs/tree-sitter.md).
//!
//! A `TreeSitterTree` parses and queries on any thread; the `TreeSitterTokens` of a model and the theme lookup
//! that gives tokens their metadata stay on the thread that owns the model. Every offset is a UTF-8 byte offset
//! of the document, every position a tree-sitter `Point`.

#![forbid(unsafe_code)]

mod capture_names;
mod cursor_utils;
mod engine;
mod grammar;
mod injections;
mod outline;
mod text;
mod token_store;
mod tokens;
mod tree;

pub use capture_names::{
    CAPTURE_SCOPES, TEXTMATE_SCOPE_KEYS, UI_COLORS, scope_keys, textmate_scope, zed_syntax_key,
};
pub use engine::{
    Error, create_parser, engine, load_language, module_cache_stats, set_module_cache_directory,
};
pub use grammar::{CaptureNames, Grammar, GrammarOptions};
pub use injections::{InjectionResolver, MAX_INJECTION_DEPTH};
pub use outline::{OutlineItem, OutlineQuery};
pub use text::{TextBuffer, TextSource};
pub use token_store::{
    LeafNode, ListNode, Node, OffsetRange, TokenQuality, TokenStore, TokenUpdate,
};
pub use tokens::{
    CHUNK_SIZE_LINES, ContentChange, EndOffsetAndScopes, EndOffsetToken, QueryCapture, RangeChange,
    RangeWithOffsets, TREESITTER_BASE_SCOPES, TextRange, TokensUpdate, TreeSitterTokens,
    base_scope, bracket_indices, chunk_range_changes, create_tokens_from_captures,
    end_offset_tokens_to_array, find_likely_relevant_lines, needs_refresh_changes,
    range_tokens_as_updates, split_tokens_by_line, tokens_with_metadata,
};
pub use tree::{
    GuessedTokens, ParsedTree, TreeParseUpdate, TreeSitterTree, input_edit, point_after,
    ranges_equal, ranges_intersect,
};
pub use tree_sitter;
