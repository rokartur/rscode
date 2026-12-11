//! A language as the highlighter runs it: the tree-sitter language with its highlights and injections queries,
//! the scope each capture gives a token, and the base scope of its text.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use tree_sitter::{
    Language, Node, Query, QueryCursor, QueryPredicateArg, StreamingIterator, TextProvider, Tree,
};

use crate::capture_names::textmate_scope;
use crate::engine::Error;
use crate::text::TextSource;
use crate::tokens::{QueryCapture, TextRange, base_scope, bracket_indices};

/// How a highlights query names its captures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureNames {
    /// TextMate scopes, as VS Code's own queries write them.
    Scopes,
    /// Zed's names (`function.method`, `punctuation.bracket`), mapped to TextMate scopes; `_`-prefixed ones are
    /// ignored.
    Zed,
}

pub struct GrammarOptions<'a> {
    pub language_id: &'a str,
    /// The app's id for the language in token metadata (`ILanguageIdCodec.encodeLanguageId`).
    pub encoded_language_id: u32,
    /// The scope of text no capture covers; `TREESITTER_BASE_SCOPES` or `source` without one.
    pub base_scope: Option<&'a str>,
    pub language: Language,
    pub highlights: &'a str,
    pub injections: Option<&'a str>,
    pub capture_names: CaptureNames,
}

struct InjectionPattern {
    language: Option<Box<str>>,
    combined: bool,
}

struct Injections {
    query: Query,
    content_capture: Option<u32>,
    host_capture: Option<u32>,
    language_capture: Option<u32>,
    patterns: Vec<InjectionPattern>,
}

/// The matches that share one layer: those of the same language whose `@injection.host` is the same node, or
/// else those of one `injection.combined` pattern.
#[derive(Eq, Hash, PartialEq)]
enum InjectionGroup {
    Combined(usize),
    Host(usize, usize),
}

/// One injected region set as the injections query finds it: an unresolved language name, the ranges it covers,
/// the bytes of every node its matches captured, and the pattern of an `injection.combined` one.
pub(crate) struct InjectionMatch {
    pub combined: Option<usize>,
    pub language_name: String,
    pub ranges: Vec<tree_sitter::Range>,
    pub span: Range<usize>,
}

pub struct Grammar {
    language_id: String,
    encoded_language_id: u32,
    base_scope: Arc<str>,
    language: Language,
    highlights: Query,
    capture_names: Vec<Arc<str>>,
    capture_scopes: Vec<Option<Arc<str>>>,
    injections: Option<Injections>,
}

impl Grammar {
    pub fn new(options: GrammarOptions) -> Result<Self, Error> {
        let highlights = Query::new(&options.language, options.highlights)?;
        let capture_names: Vec<Arc<str>> = highlights
            .capture_names()
            .iter()
            .map(|&name| Arc::from(name))
            .collect();
        let capture_scopes = capture_names
            .iter()
            .map(|name| match options.capture_names {
                CaptureNames::Scopes => Some(name.clone()),
                CaptureNames::Zed if name.starts_with('_') => None,
                CaptureNames::Zed => {
                    Some(textmate_scope(name).map_or_else(|| name.clone(), Arc::from))
                }
            })
            .collect();
        let injections = match options.injections {
            Some(source) => Some(Injections::new(Query::new(&options.language, source)?)),
            None => None,
        };
        Ok(Grammar {
            language_id: options.language_id.to_owned(),
            encoded_language_id: options.encoded_language_id,
            base_scope: Arc::from(
                options
                    .base_scope
                    .unwrap_or_else(|| base_scope(options.language_id)),
            ),
            language: options.language,
            highlights,
            capture_names,
            capture_scopes,
            injections,
        })
    }

    pub fn language_id(&self) -> &str {
        &self.language_id
    }

    pub fn encoded_language_id(&self) -> u32 {
        self.encoded_language_id
    }

    pub fn base_scope(&self) -> &Arc<str> {
        &self.base_scope
    }

    pub fn language(&self) -> &Language {
        &self.language
    }

    pub fn highlights(&self) -> &Query {
        &self.highlights
    }

    /// The query's capture names, and the scope each gives a token (`None` for an ignored one), by capture index.
    pub fn capture_names(&self) -> impl Iterator<Item = (&Arc<str>, Option<&Arc<str>>)> {
        self.capture_names
            .iter()
            .zip(self.capture_scopes.iter().map(Option::as_ref))
    }

    pub fn has_injections(&self) -> bool {
        self.injections.is_some()
    }

    /// `captureAtRange`: the highlight captures of the tree that overlap the range, in query order.
    pub fn captures(
        &self,
        tree: &Tree,
        text: &dyn TextSource,
        range: TextRange,
    ) -> Vec<QueryCapture> {
        let mut cursor = QueryCursor::new();
        cursor.set_point_range(range.start..range.end);
        self.collect_captures(&mut cursor, tree.root_node(), text)
    }

    /// The highlight captures between two byte offsets.
    pub fn captures_in_bytes(
        &self,
        tree: &Tree,
        text: &dyn TextSource,
        start_offset: usize,
        end_offset: usize,
    ) -> Vec<QueryCapture> {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(start_offset..end_offset);
        self.collect_captures(&mut cursor, tree.root_node(), text)
    }

    fn collect_captures(
        &self,
        cursor: &mut QueryCursor,
        root: Node,
        text: &dyn TextSource,
    ) -> Vec<QueryCapture> {
        let mut result = Vec::new();
        let mut captures = cursor.captures(&self.highlights, root, NodeText(text));
        while let Some((query_match, capture_index)) = captures.next() {
            if !satisfies_zed_predicates(
                &self.highlights,
                query_match.pattern_index,
                query_match.captures(),
            ) {
                continue;
            }
            let capture = query_match.captures()[*capture_index];
            let index = capture.index as usize;
            let Some(name) = &self.capture_scopes[index] else {
                continue;
            };
            let node = capture.node;
            let brackets = if name.contains("punctuation") {
                bracket_indices(
                    name,
                    text.text_in_range(node.start_byte(), node.end_byte())
                        .as_bytes(),
                )
            } else {
                Vec::new()
            };
            result.push(QueryCapture {
                name: name.clone(),
                capture_name: self.capture_names[index].clone(),
                start_index: node.start_byte(),
                end_index: node.end_byte(),
                start_position: node.start_position(),
                end_position: node.end_position(),
                bracket_indices: brackets,
                encoded_language_id: self.encoded_language_id,
            });
        }
        result
    }

    /// The regions the injections query finds in the tree, or only in the matches that overlap `within`: the
    /// matches of one language with the same `@injection.host` node form one region set, and so do those of a
    /// pattern that says `injection.combined`.
    pub(crate) fn injection_matches(
        &self,
        tree: &Tree,
        text: &dyn TextSource,
        within: Option<&[Range<usize>]>,
    ) -> Vec<InjectionMatch> {
        let Some(injections) = &self.injections else {
            return Vec::new();
        };
        let mut result: Vec<InjectionMatch> = Vec::new();
        let mut groups: HashMap<(InjectionGroup, String), usize> = HashMap::new();
        let mut seen: HashSet<(usize, Vec<usize>)> = HashSet::new();
        let whole = [0..usize::MAX];
        let ranges = within.unwrap_or(&whole);
        let mut cursor = QueryCursor::new();
        for range in ranges {
            cursor.set_byte_range(range.clone());
            let mut matches = cursor.matches(&injections.query, tree.root_node(), NodeText(text));
            while let Some(query_match) = matches.next() {
                if ranges.len() > 1
                    && !seen.insert((
                        query_match.pattern_index,
                        query_match
                            .captures()
                            .iter()
                            .map(|capture| capture.node.id())
                            .collect(),
                    ))
                {
                    continue;
                }
                if !satisfies_zed_predicates(
                    &injections.query,
                    query_match.pattern_index,
                    query_match.captures(),
                ) {
                    continue;
                }
                let pattern = &injections.patterns[query_match.pattern_index];
                let mut content = Vec::new();
                let mut language_name = pattern.language.as_deref().map(str::to_owned);
                let mut host = None;
                let mut span = usize::MAX..0;
                for capture in query_match.captures() {
                    span = span.start.min(capture.node.start_byte())
                        ..span.end.max(capture.node.end_byte());
                    if Some(capture.index) == injections.content_capture {
                        content.push(capture.node.range());
                    } else if Some(capture.index) == injections.host_capture {
                        host = Some((capture.node.start_byte(), capture.node.end_byte()));
                    } else if Some(capture.index) == injections.language_capture
                        && language_name.is_none()
                    {
                        language_name = Some(
                            text.text_in_range(capture.node.start_byte(), capture.node.end_byte()),
                        );
                    }
                }
                let Some(language_name) = language_name else {
                    continue;
                };
                let language_name = match language_name.rfind('.') {
                    Some(dot) => language_name[dot + 1..].to_owned(),
                    None => language_name,
                };
                if content.is_empty() || language_name.is_empty() {
                    continue;
                }
                let combined =
                    (host.is_none() && pattern.combined).then_some(query_match.pattern_index);
                let group = match (host, combined) {
                    (Some((start, end)), _) => Some(InjectionGroup::Host(start, end)),
                    (None, Some(pattern_index)) => Some(InjectionGroup::Combined(pattern_index)),
                    (None, None) => None,
                };
                if let Some(group) = group {
                    match groups.entry((group, language_name.clone())) {
                        std::collections::hash_map::Entry::Occupied(entry) => {
                            let injection = &mut result[*entry.get()];
                            injection.ranges.extend(content);
                            injection.span = injection.span.start.min(span.start)
                                ..injection.span.end.max(span.end);
                            continue;
                        }
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(result.len());
                        }
                    }
                }
                result.push(InjectionMatch {
                    combined,
                    language_name,
                    ranges: content,
                    span,
                });
            }
        }
        for injection in &mut result {
            normalize_ranges(&mut injection.ranges);
        }
        result
    }
}

/// Sorts regions by their start and drops each that overlaps the one before it.
pub(crate) fn normalize_ranges(ranges: &mut Vec<tree_sitter::Range>) {
    ranges.sort_by_key(|range| (range.start_byte, range.end_byte));
    let mut end = 0;
    ranges.retain(|range| {
        let keep = range.start_byte >= end;
        if keep {
            end = range.end_byte;
        }
        keep
    });
}

impl Injections {
    fn new(query: Query) -> Self {
        let capture = |names: [&str; 2]| {
            names
                .iter()
                .find_map(|name| query.capture_index_for_name(name))
        };
        let content_capture = capture(["injection.content", "content"]);
        let host_capture = query.capture_index_for_name("injection.host");
        let language_capture = capture(["injection.language", "language"]);
        let patterns = (0..query.pattern_count())
            .map(|pattern_index| {
                let properties = query.property_settings(pattern_index);
                let language = properties
                    .iter()
                    .find(|property| matches!(&*property.key, "injection.language" | "language"))
                    .and_then(|property| property.value.clone());
                let combined = properties
                    .iter()
                    .any(|property| matches!(&*property.key, "injection.combined" | "combined"));
                InjectionPattern { language, combined }
            })
            .collect();
        Injections {
            query,
            content_capture,
            host_capture,
            language_capture,
            patterns,
        }
    }
}

/// Zed's own predicates, `#has-parent?` and `#not-has-parent?` (`@capture "kind" ...`): whether the captured
/// node's parent is of one of the kinds. The query cursor checks the text predicates itself.
fn satisfies_zed_predicates(
    query: &Query,
    pattern_index: usize,
    captures: &[tree_sitter::QueryCapture],
) -> bool {
    query
        .general_predicates(pattern_index)
        .iter()
        .all(|predicate| {
            let expected = match &*predicate.operator {
                "has-parent?" => true,
                "not-has-parent?" => false,
                _ => return true,
            };
            let Some(QueryPredicateArg::Capture(capture_index)) = predicate.args.first() else {
                return true;
            };
            let kinds: Vec<&str> = predicate.args[1..]
                .iter()
                .filter_map(|arg| {
                    if let QueryPredicateArg::String(kind) = arg {
                        Some(&**kind)
                    } else {
                        None
                    }
                })
                .collect();
            captures
                .iter()
                .filter(|capture| capture.index == *capture_index)
                .all(|capture| {
                    capture
                        .node
                        .parent()
                        .is_some_and(|parent| kinds.contains(&parent.kind()))
                        == expected
                })
        })
}

/// The text of a node in chunks, for the query cursor's text predicates.
pub(crate) struct NodeText<'a>(pub &'a dyn TextSource);

impl<'a> TextProvider<&'a [u8]> for NodeText<'a> {
    type I = NodeChunks<'a>;

    fn text(&mut self, node: Node) -> NodeChunks<'a> {
        NodeChunks {
            text: self.0,
            offset: node.start_byte(),
            end: node.end_byte(),
        }
    }
}

pub(crate) struct NodeChunks<'a> {
    text: &'a dyn TextSource,
    offset: usize,
    end: usize,
}

impl<'a> Iterator for NodeChunks<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.offset >= self.end {
            return None;
        }
        let chunk = self.text.chunk_at(self.offset);
        if chunk.is_empty() {
            return None;
        }
        let chunk = &chunk[..chunk.len().min(self.end - self.offset)];
        self.offset += chunk.len();
        Some(chunk)
    }
}
