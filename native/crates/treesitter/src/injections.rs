//! Injected languages, as Zed runs them: the host's injections query names regions and their language, each
//! language parses its regions into a tree of its own, and its captures join the host's inside them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::ControlFlow;
use std::sync::Arc;

use tree_sitter::{InputEdit, ParseOptions, ParseState, Parser, Range, Tree};

use crate::grammar::{Grammar, InjectionMatch, normalize_ranges};
use crate::text::TextSource;
use crate::tokens::{EndOffsetAndScopes, QueryCapture, TextRange};

/// How deep injections nest: a host and up to this many injected levels below it.
pub const MAX_INJECTION_DEPTH: usize = 4;

/// The app's languages, as injections name them. `name` is the injected language's name or a path suffix,
/// already cut to what follows its last `.` (`ts` for `file.ts`); the app matches it case-insensitively against
/// its language names and file extensions.
pub trait InjectionResolver: Send + Sync {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>>;
}

/// One injected language's tree over its regions of the document.
#[derive(Clone)]
pub(crate) struct InjectionLayer {
    /// The pattern of an `injection.combined` layer, whose regions are every match of the pattern in its host.
    pub(crate) combined: Option<usize>,
    pub(crate) depth: usize,
    pub(crate) grammar: Arc<Grammar>,
    pub(crate) ranges: Vec<Range>,
    /// The bytes of every node the matches that found the layer captured.
    pub(crate) span: std::ops::Range<usize>,
    pub(crate) tree: Tree,
}

impl InjectionLayer {
    fn start(&self) -> usize {
        self.ranges
            .first()
            .map_or(self.span.start, |range| range.start_byte)
    }
}

/// The layers of a host tree, the byte regions whose injected tokens they changed, and the language names their
/// injections gave that resolved to no language.
#[derive(Default)]
pub(crate) struct LayerUpdate {
    pub(crate) changed: Vec<std::ops::Range<usize>>,
    pub(crate) layers: Vec<InjectionLayer>,
    pub(crate) unresolved: Vec<String>,
}

fn byte_ranges(ranges: &[Range]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    ranges.iter().map(|range| range.start_byte..range.end_byte)
}

/// A region of an injected layer inside a queried range, with the layer's depth and language id.
pub(crate) struct InjectedRegion {
    depth: usize,
    encoded_language_id: u32,
    range: Range,
}

/// An offset of the text before an edit in the text after it; one inside the replaced text goes to the end of the
/// inserted one.
pub(crate) fn offset_after_edit(offset: usize, edit: &InputEdit) -> usize {
    if offset <= edit.start_byte {
        offset
    } else if offset >= edit.old_end_byte {
        offset - edit.old_end_byte + edit.new_end_byte
    } else {
        edit.new_end_byte
    }
}

/// Moves every layer's tree, regions and span along with the document's edits.
pub(crate) fn edit_layers(layers: &mut [InjectionLayer], edits: &[InputEdit]) {
    if edits.is_empty() {
        return;
    }
    for layer in layers {
        for edit in edits {
            layer.tree.edit(edit);
            layer.span =
                offset_after_edit(layer.span.start, edit)..offset_after_edit(layer.span.end, edit);
        }
        layer.ranges = layer.tree.included_ranges();
    }
}

fn touches(span: &std::ops::Range<usize>, changed: &[std::ops::Range<usize>]) -> bool {
    changed
        .iter()
        .any(|range| span.start <= range.end && range.start <= span.end)
}

/// Which old layers stay as they are after a parse that changed only `changed` of the host: a layer whose matches
/// lie outside every changed region, and every layer nested in one that stays. A combined layer collects matches
/// from all over its host, so it is always looked at again.
fn unchanged_layers(
    old_layers: &[InjectionLayer],
    changed: &[std::ops::Range<usize>],
) -> Vec<bool> {
    let mut kept = vec![false; old_layers.len()];
    for (index, layer) in old_layers.iter().enumerate() {
        kept[index] =
            layer.depth == 1 && layer.combined.is_none() && !touches(&layer.span, changed);
    }
    for depth in 2..=MAX_INJECTION_DEPTH {
        let mut parents: Vec<(usize, usize)> = old_layers
            .iter()
            .zip(&kept)
            .filter(|(layer, kept)| **kept && layer.depth == depth - 1)
            .flat_map(|(layer, _)| {
                layer
                    .ranges
                    .iter()
                    .map(|range| (range.start_byte, range.end_byte))
            })
            .collect();
        parents.sort_unstable();
        for (index, layer) in old_layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| layer.depth == depth)
        {
            let start = layer.start();
            let parent = parents.partition_point(|(parent_start, _)| *parent_start <= start);
            kept[index] = parent > 0 && parents[parent - 1].1 >= layer.span.end;
        }
    }
    kept
}

/// The grammar of a document and the tree of its last parse, which the injections are found in.
#[derive(Clone, Copy)]
pub(crate) struct Host<'a> {
    pub(crate) grammar: &'a Grammar,
    pub(crate) tree: &'a Tree,
}

/// The layers of a freshly parsed host tree. With `changed`, the byte regions of the host that the parse changed or
/// the edits touched, only the matches that overlap them are looked for: the layers outside stay as they are, and a
/// combined layer keeps its regions outside them. Without, every match is. A layer of the same language starting
/// where an old one starts parses incrementally from the old tree, or stays as it is when neither its regions nor
/// its text changed. A layer parsed from an old one changed where tree-sitter reports their trees differ, any
/// other layer that came or went all over its regions. Returns nothing when `is_stale` turns true during a parse;
/// the old layers stay as they are for the next one.
pub(crate) fn update_layers(
    old_layers: &[InjectionLayer],
    host: Host<'_>,
    text: &dyn TextSource,
    resolver: &dyn InjectionResolver,
    parser: &mut Parser,
    changed: Option<&[std::ops::Range<usize>]>,
    is_stale: &dyn Fn() -> bool,
) -> Option<LayerUpdate> {
    let kept = changed.map_or_else(
        || vec![false; old_layers.len()],
        |changed| unchanged_layers(old_layers, changed),
    );
    let mut layers: Vec<InjectionLayer> = old_layers
        .iter()
        .zip(&kept)
        .filter(|(_, kept)| **kept)
        .map(|(layer, _)| layer.clone())
        .collect();
    let kept_starts: HashSet<(&str, usize)> = layers
        .iter()
        .filter(|layer| layer.depth == 1)
        .map(|layer| (layer.grammar.language_id(), layer.start()))
        .collect();
    let mut single: HashMap<(usize, &str, usize), usize> = HashMap::new();
    let mut combined: HashMap<(usize, &str, usize), usize> = HashMap::new();
    for (index, layer) in old_layers
        .iter()
        .enumerate()
        .filter(|(index, _)| !kept[*index])
    {
        match layer.combined {
            Some(pattern) => {
                combined.insert((layer.depth, layer.grammar.language_id(), pattern), index)
            }
            None => single.insert(
                (layer.depth, layer.grammar.language_id(), layer.start()),
                index,
            ),
        };
    }
    let mut unresolved = Vec::new();
    let resolve = |depth: usize, matches: Vec<InjectionMatch>, unresolved: &mut Vec<String>| {
        matches
            .into_iter()
            .filter_map(
                |injection| match resolver.resolve(&injection.language_name) {
                    Some(grammar) => Some((depth, grammar, injection)),
                    None => {
                        unresolved.push(injection.language_name);
                        None
                    }
                },
            )
            .collect::<Vec<_>>()
    };
    let mut pending: VecDeque<_> = resolve(
        1,
        host.grammar.injection_matches(host.tree, text, changed),
        &mut unresolved,
    )
    .into();
    if let Some(changed) = changed {
        pending.retain(|(_, grammar, injection)| {
            injection.combined.is_some()
                || touches(&injection.span, changed)
                || !kept_starts.contains(&(grammar.language_id(), injection.ranges[0].start_byte))
        });
        for layer in old_layers.iter().filter(|layer| layer.depth == 1) {
            let Some(pattern) = layer.combined else {
                continue;
            };
            let outside: Vec<Range> = layer
                .ranges
                .iter()
                .filter(|range| !touches(&(range.start_byte..range.end_byte), changed))
                .copied()
                .collect();
            let found = pending.iter_mut().find(|(_, grammar, injection)| {
                injection.combined == Some(pattern)
                    && grammar.language_id() == layer.grammar.language_id()
            });
            match found {
                Some((_, _, injection)) => {
                    injection.ranges.extend(outside);
                    normalize_ranges(&mut injection.ranges);
                    injection.span = injection.span.start.min(layer.span.start)
                        ..injection.span.end.max(layer.span.end);
                }
                None if !outside.is_empty() => pending.push_back((
                    1,
                    layer.grammar.clone(),
                    InjectionMatch {
                        combined: Some(pattern),
                        language_name: layer.grammar.language_id().to_owned(),
                        ranges: outside,
                        span: layer.span.clone(),
                    },
                )),
                None => {}
            }
        }
    }
    let mut reused = vec![false; old_layers.len()];
    let mut changed_regions = Vec::new();
    while let Some((depth, grammar, injection)) = pending.pop_front() {
        let key = match injection.combined {
            Some(pattern) => combined.get(&(depth, grammar.language_id(), pattern)),
            None => single.get(&(depth, grammar.language_id(), injection.ranges[0].start_byte)),
        };
        let old_layer = key.copied().filter(|&index| !reused[index]).map(|index| {
            reused[index] = true;
            &old_layers[index]
        });
        let tree = match old_layer {
            Some(layer)
                if layer.ranges == injection.ranges && !layer.tree.root_node().has_changes() =>
            {
                layer.tree.clone()
            }
            old_layer => {
                if parser.set_language(grammar.language()).is_err()
                    || parser.set_included_ranges(&injection.ranges).is_err()
                {
                    continue;
                }
                let mut progress = |_: &ParseState| {
                    if is_stale() {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                };
                let parsed = parser.parse_with_options(
                    &mut |offset, _| text.chunk_at(offset),
                    old_layer.map(|layer| &layer.tree),
                    Some(ParseOptions::new().progress_callback(&mut progress)),
                );
                match parsed {
                    Some(tree) if !is_stale() => {
                        match old_layer {
                            Some(layer) => changed_regions.extend(
                                layer
                                    .tree
                                    .changed_ranges(&tree)
                                    .map(|range| range.start_byte..range.end_byte),
                            ),
                            None => changed_regions.extend(byte_ranges(&tree.included_ranges())),
                        }
                        tree
                    }
                    _ => {
                        parser.reset();
                        if is_stale() {
                            return None;
                        }
                        continue;
                    }
                }
            }
        };
        if depth < MAX_INJECTION_DEPTH && grammar.has_injections() {
            let nested = resolve(
                depth + 1,
                grammar.injection_matches(&tree, text, None),
                &mut unresolved,
            );
            pending.extend(nested);
        }
        layers.push(InjectionLayer {
            combined: injection.combined,
            depth,
            grammar,
            ranges: tree.included_ranges(),
            span: injection.span,
            tree,
        });
    }
    if is_stale() {
        return None;
    }
    for (layer, _) in old_layers
        .iter()
        .zip(kept.iter().zip(&reused))
        .filter(|(_, (kept, reused))| !**kept && !**reused)
    {
        changed_regions.extend(byte_ranges(&layer.ranges));
    }
    layers.sort_by_key(|layer| (layer.depth, layer.start()));
    unresolved.sort_unstable();
    unresolved.dedup();
    Some(LayerUpdate {
        changed: changed_regions,
        layers,
        unresolved,
    })
}

fn intersects(range: &Range, text_range: &TextRange) -> bool {
    range.start_point <= text_range.end && range.end_point >= text_range.start
}

/// The host's captures in the range with each layer's inside it, and the layers' regions in the range. Every
/// region opens with a capture of the layer's base scope over all of it, so its tokens carry that scope; a
/// capture inside a deeper layer's region, short of covering all of it, gives way to that layer's.
pub(crate) fn captures_with_injections(
    host: &Grammar,
    tree: &Tree,
    layers: &[InjectionLayer],
    text: &dyn TextSource,
    range: TextRange,
) -> (Vec<QueryCapture>, Vec<InjectedRegion>) {
    let mut captures: Vec<(usize, QueryCapture)> = host
        .captures(tree, text, range)
        .into_iter()
        .map(|capture| (0, capture))
        .collect();
    let mut regions: Vec<InjectedRegion> = Vec::new();
    for layer in layers {
        let mut visible = false;
        for region in layer
            .ranges
            .iter()
            .filter(|region| intersects(region, &range))
        {
            visible = true;
            regions.push(InjectedRegion {
                depth: layer.depth,
                encoded_language_id: layer.grammar.encoded_language_id(),
                range: *region,
            });
            let base_scope = layer.grammar.base_scope().clone();
            captures.push((
                layer.depth,
                QueryCapture {
                    name: base_scope.clone(),
                    capture_name: base_scope,
                    start_index: region.start_byte,
                    end_index: region.end_byte,
                    start_position: region.start_point,
                    end_position: region.end_point,
                    bracket_indices: Vec::new(),
                    encoded_language_id: layer.grammar.encoded_language_id(),
                },
            ));
        }
        if visible {
            captures.extend(
                layer
                    .grammar
                    .captures(&layer.tree, text, range)
                    .into_iter()
                    .map(|capture| (layer.depth, capture)),
            );
        }
    }
    if !regions.is_empty() {
        captures.retain(|(depth, capture)| {
            !regions.iter().any(|region| {
                region.depth > *depth
                    && region.range.start_byte <= capture.start_index
                    && capture.end_index <= region.range.end_byte
                    && (region.range.start_byte, region.range.end_byte)
                        != (capture.start_index, capture.end_index)
            })
        });
        captures.sort_by_key(|(_, capture)| capture.start_index);
    }
    (
        captures.into_iter().map(|(_, capture)| capture).collect(),
        regions,
    )
}

/// Gives every token inside an injected region the language id of the deepest region around it.
/// `_createTokensFromCaptures` keeps the first capture's id for a span several captures cover, so the token
/// over exactly a region's span would otherwise keep the host's.
pub(crate) fn tag_injected_tokens(
    tokens: &mut [EndOffsetAndScopes],
    range_start_offset: usize,
    regions: &[InjectedRegion],
) {
    if regions.is_empty() {
        return;
    }
    let mut token_start = range_start_offset;
    for token in tokens {
        let token_end = range_start_offset + token.end_offset;
        if let Some(region) = regions
            .iter()
            .filter(|region| {
                region.range.start_byte <= token_start
                    && token_end <= region.range.end_byte
                    && token_start < token_end
            })
            .max_by_key(|region| region.depth)
        {
            token.encoded_language_id = region.encoded_language_id;
        }
        token_start = token_end;
    }
}
