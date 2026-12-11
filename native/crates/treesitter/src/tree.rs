//! The syntax tree of one text model, ported from treeSitterTree.ts: edits from content changes, a parse that a
//! newer version abandons, and the ranges whose tokens the new tree changes. Every method takes `&self`, so the
//! model's owner can hold the tree in an `Arc` and parse on a background thread. A parse publishes a
//! `ParsedTree`, the tree of one version, and every read of a tree goes through one, so the tokens it gives
//! belong to that version's text.

use std::fmt;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tree_sitter::{InputEdit, ParseOptions, Parser, Point, Range, Tree};

use crate::cursor_utils::{
    OutOfSync, get_closest_previous_nodes, goto_nth_child, goto_parent,
    next_sibling_or_parent_sibling,
};
use crate::engine::{Error, create_parser};
use crate::grammar::Grammar;
use crate::injections::{
    Host, InjectionLayer, InjectionResolver, LayerUpdate, captures_with_injections, edit_layers,
    offset_after_edit, tag_injected_tokens, update_layers,
};
use crate::text::{TextBuffer, TextSource};
use crate::tokens::{
    ContentChange, EndOffsetAndScopes, QueryCapture, RangeChange, TextRange,
    create_tokens_from_captures, find_likely_relevant_lines,
};

/// `TreeParseUpdateEvent`: the tree of a version, and the ranges whose tokens it changed.
#[derive(Clone, Debug)]
pub struct TreeParseUpdate {
    pub ranges: Vec<RangeChange>,
    pub tree: Arc<ParsedTree>,
    pub version_id: u64,
}

/// Viewport guess tokens of a content (`_forceParseAndTokenizeContent`), relative to the content's start.
#[derive(Clone, Debug)]
pub struct GuessedTokens {
    pub tokens: Vec<EndOffsetAndScopes>,
    /// The length of the likely relevant lines parsed before the content.
    pub prefix_length: usize,
}

/// The tree of one version of the text, with its included ranges and its injected languages. It never changes,
/// so it answers queries on any thread while newer versions parse; every query takes the text of
/// `version_id`, and the nodes it reads all lie inside that text.
pub struct ParsedTree {
    grammar: Arc<Grammar>,
    injection_layers: Vec<InjectionLayer>,
    ranges: Option<Vec<Range>>,
    tree: Tree,
    unresolved_injections: Vec<String>,
    version_id: u64,
}

impl fmt::Debug for ParsedTree {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ParsedTree")
            .field("language_id", &self.grammar.language_id())
            .field("version_id", &self.version_id)
            .finish_non_exhaustive()
    }
}

impl ParsedTree {
    /// The version of the text the tree was parsed from (`treeLastParsedVersion`).
    pub fn version_id(&self) -> u64 {
        self.version_id
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// The included ranges, `None` for the whole text.
    pub fn ranges(&self) -> Option<&[Range]> {
        self.ranges.as_deref()
    }

    /// The language names the tree's injections give that the resolver knew no language of, each once: once one
    /// resolves, `TreeSitterTree::reparse_injections` brings its layers.
    pub fn unresolved_injections(&self) -> &[String] {
        &self.unresolved_injections
    }

    /// `captureAtRangeWithInjections`: the captures in the range, with those of the injected languages inside
    /// it. `text` is the text of `version_id`.
    pub fn captures(&self, text: &dyn TextSource, range: TextRange) -> Vec<QueryCapture> {
        captures_with_injections(
            &self.grammar,
            &self.tree,
            &self.injection_layers,
            text,
            range,
        )
        .0
    }

    /// `_tokenize` up to the metadata: the scopes of the range's tokens. `text` is the text of `version_id`.
    /// A token inside an injected region carries the injected language's id.
    pub fn tokenize(
        &self,
        text: &dyn TextSource,
        range: TextRange,
        range_start_offset: usize,
        range_end_offset: usize,
    ) -> Option<Vec<EndOffsetAndScopes>> {
        let (captures, regions) = captures_with_injections(
            &self.grammar,
            &self.tree,
            &self.injection_layers,
            text,
            range,
        );
        let mut tokens = create_tokens_from_captures(
            &captures,
            range_start_offset,
            range_end_offset,
            true,
            self.grammar.base_scope(),
            self.grammar.encoded_language_id(),
        )?;
        tag_injected_tokens(&mut tokens, range_start_offset, &regions);
        Some(tokens)
    }
}

/// `TreeSitterTree._applyEdits` for one change: the tree edit, with the new end where the inserted text ends.
pub fn input_edit(change: &ContentChange) -> InputEdit {
    InputEdit {
        start_byte: change.range_offset,
        old_end_byte: change.range_offset + change.range_length,
        new_end_byte: change.range_offset + change.text.len(),
        start_position: change.range.start,
        old_end_position: change.range.end,
        new_end_position: point_after(change.range.start, &change.text),
    }
}

/// A point moved over a text the way tree-sitter counts: a row per `\n`, the column in bytes after the last one.
pub fn point_after(start: Point, text: &str) -> Point {
    match text.rfind('\n') {
        Some(last_break) => Point::new(
            start.row + text.bytes().filter(|&byte| byte == b'\n').count(),
            text.len() - last_break - 1,
        ),
        None => Point::new(start.row, start.column + text.len()),
    }
}

/// `rangesEqual`.
pub fn ranges_equal(a: &Range, b: &Range) -> bool {
    a.start_point == b.start_point
        && a.end_point == b.end_point
        && a.start_byte == b.start_byte
        && a.end_byte == b.end_byte
}

/// `rangesIntersect`.
pub fn ranges_intersect(a: &Range, b: &Range) -> bool {
    (a.start_byte <= b.start_byte && a.end_byte >= b.start_byte)
        || (b.start_byte <= a.start_byte && b.end_byte >= a.start_byte)
}

fn whole_document(text: &dyn TextSource) -> RangeChange {
    RangeChange {
        new_range: TextRange::new(Point::new(0, 0), text.position_at(text.len())),
        new_range_start_offset: 0,
        new_range_end_offset: text.len(),
    }
}

/// `changes` with each one over the whole tree cut to the nodes whose content changed, and the regions whose
/// injected tokens changed. `_findTreeChanges` grows a change to the named node strictly around it, from the start
/// of the node before it, which for a change in a top-level node is the root; such a change keeps only what lies
/// in the nodes `changed_node_span` finds around the `changed` regions of the host.
fn clip_to_changed_nodes(
    changes: &[RangeChange],
    tree: &Tree,
    changed: &[std::ops::Range<usize>],
    injection_changes: &[std::ops::Range<usize>],
    text: &dyn TextSource,
) -> Vec<RangeChange> {
    let spans = merge_regions(
        changed
            .iter()
            .map(|region| changed_node_span(tree, region))
            .collect(),
    );
    let root = tree.root_node();
    let mut regions: Vec<std::ops::Range<usize>> = Vec::with_capacity(changes.len());
    for change in changes {
        let change = change.new_range_start_offset..change.new_range_end_offset;
        if change.start > root.start_byte() || change.end < root.end_byte() {
            regions.push(change);
            continue;
        }
        regions.extend(spans.iter().filter_map(|span| {
            let start = span.start.max(change.start);
            let end = span.end.min(change.end);
            (start < end).then_some(start..end)
        }));
    }
    regions.extend(
        injection_changes
            .iter()
            .filter(|region| region.start < region.end)
            .cloned(),
    );
    merge_regions(regions)
        .into_iter()
        .map(|region| RangeChange {
            new_range: TextRange::new(text.position_at(region.start), text.position_at(region.end)),
            new_range_start_offset: region.start,
            new_range_end_offset: region.end,
        })
        .collect()
}

/// The bytes of the nodes whose content a changed region of the tree touches: the deepest named node around it, or,
/// where the region spans several children of the root or lies between two, those children or the gap between
/// them, so a change in one top-level node never takes in the whole document.
fn changed_node_span(tree: &Tree, region: &std::ops::Range<usize>) -> std::ops::Range<usize> {
    let touches = |node: &tree_sitter::Node| {
        if region.is_empty() {
            node.start_byte() <= region.start && node.end_byte() >= region.start
        } else {
            node.start_byte() < region.end && node.end_byte() > region.start
        }
    };
    let root = tree.root_node();
    let mut node = root;
    let mut named = root;
    loop {
        let mut cursor = node.walk();
        let mut gap = 0..usize::MAX;
        let mut touched = Vec::new();
        for child in node.children(&mut cursor) {
            if touches(&child) {
                touched.push(child);
            } else if child.end_byte() <= region.start {
                gap.start = child.end_byte();
            } else {
                gap.end = child.start_byte();
                break;
            }
        }
        match touched[..] {
            [child] if child.start_byte() <= region.start && child.end_byte() >= region.end => {
                if child.is_named() {
                    named = child;
                }
                if child.child_count() == 0 {
                    return named.byte_range();
                }
                node = child;
            }
            [] if node.id() == root.id() => return gap,
            [first, ..] if node.id() == root.id() => {
                let last = touched[touched.len() - 1];
                return first.start_byte().min(region.start)..last.end_byte().max(region.end);
            }
            _ => return named.byte_range(),
        }
    }
}

fn merge_regions(mut regions: Vec<std::ops::Range<usize>>) -> Vec<std::ops::Range<usize>> {
    regions.sort_unstable_by_key(|region| (region.start, region.end));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(regions.len());
    for region in regions {
        match merged.last_mut() {
            Some(last) if region.start <= last.end => last.end = last.end.max(region.end),
            _ => merged.push(region),
        }
    }
    merged
}

#[derive(Default)]
struct Pending {
    edits: Vec<(u64, InputEdit)>,
    ranges: Option<(u64, Vec<Range>)>,
}

/// What the parses build on. A parse that a newer version abandons leaves it edited up to its version and
/// reports nothing, so the next parse starts from it and reports the changes of both.
struct TreeState {
    /// The byte regions of the edits since the last full parse, in the latest text.
    edited_regions: Vec<std::ops::Range<usize>>,
    injection_layers: Vec<InjectionLayer>,
    injection_parser: Option<Parser>,
    /// The count of `injection_requests` the layers answer.
    injections_for_requests: u64,
    last_fully_parsed: Option<Tree>,
    last_fully_parsed_with_edits: Option<Tree>,
    parser: Parser,
    ranges: Option<Vec<Range>>,
    tree: Option<Tree>,
    unreported_ranges: Vec<Range>,
    unresolved_injections: Vec<String>,
}

pub struct TreeSitterTree {
    grammar: Arc<Grammar>,
    guess_parser: Mutex<Option<Parser>>,
    /// How many times every injection was asked to be looked for again; a parse that answers fewer looks for all.
    injection_requests: AtomicU64,
    injection_resolver: Option<Arc<dyn InjectionResolver>>,
    latest_version: AtomicU64,
    parsed: Mutex<Option<Arc<ParsedTree>>>,
    pending: Mutex<Pending>,
    state: Mutex<TreeState>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TreeSitterTree {
    /// A tree for a model at `version_id`, over the whole text or only `ranges`; `parse` makes its first tree.
    /// Injected languages resolve through `injection_resolver`.
    pub fn new(
        grammar: Arc<Grammar>,
        ranges: Option<Vec<Range>>,
        version_id: u64,
        injection_resolver: Option<Arc<dyn InjectionResolver>>,
    ) -> Result<Self, Error> {
        let mut parser = create_parser()?;
        parser.set_language(grammar.language())?;
        Ok(TreeSitterTree {
            grammar,
            guess_parser: Mutex::new(None),
            injection_requests: AtomicU64::new(0),
            injection_resolver,
            latest_version: AtomicU64::new(version_id),
            parsed: Mutex::new(None),
            pending: Mutex::new(Pending::default()),
            state: Mutex::new(TreeState {
                edited_regions: Vec::new(),
                injection_layers: Vec::new(),
                injection_parser: None,
                injections_for_requests: 0,
                last_fully_parsed: None,
                last_fully_parsed_with_edits: None,
                parser,
                ranges,
                tree: None,
                unreported_ranges: Vec::new(),
                unresolved_injections: Vec::new(),
            }),
        })
    }

    pub fn grammar(&self) -> &Arc<Grammar> {
        &self.grammar
    }

    pub fn language_id(&self) -> &str {
        self.grammar.language_id()
    }

    /// The version of the latest content change; a parse of an older version stops and returns nothing.
    pub fn latest_version(&self) -> u64 {
        self.latest_version.load(Ordering::Acquire)
    }

    /// The tree of the last parse that finished, `None` before the first. It can be older than the latest
    /// version: query it only with the text of its own `version_id`.
    pub fn parsed(&self) -> Option<Arc<ParsedTree>> {
        lock(&self.parsed).clone()
    }

    /// `handleContentChange`: records the model's changes of `version_id` and, for an injected tree, its new
    /// ranges. The next `parse` applies them; a running parse of an older version stops.
    pub fn handle_content_change(
        &self,
        changes: &[ContentChange],
        version_id: u64,
        ranges: Option<Vec<Range>>,
    ) {
        {
            let mut pending = lock(&self.pending);
            pending.edits.extend(
                changes
                    .iter()
                    .map(|change| (version_id, input_edit(change))),
            );
            if let Some(ranges) = ranges {
                pending.ranges = Some((version_id, ranges));
            }
        }
        self.latest_version.store(version_id, Ordering::Release);
    }

    /// The task `handleContentChange` queues: parses `text`, the content at `version_id`, with its injected
    /// languages, and returns the new tree with the ranges it changed. Returns nothing when a newer change came
    /// in before or during the parse; the parse of that change does the work.
    pub fn parse(&self, text: &dyn TextSource, version_id: u64) -> Option<TreeParseUpdate> {
        let mut state = lock(&self.state);
        if self.latest_version() != version_id {
            return None;
        }
        let (edits, ranges) = self.take_pending(version_id);
        if let Some(ranges) = ranges {
            let unknown_ranges = state.set_ranges(ranges);
            state.unreported_ranges.extend(unknown_ranges);
            state
                .unreported_ranges
                .sort_by_key(|range| (range.start_byte, range.end_byte));
        }
        for edit in &edits {
            for region in &mut state.edited_regions {
                *region =
                    offset_after_edit(region.start, edit)..offset_after_edit(region.end, edit);
            }
            state
                .edited_regions
                .push(edit.start_byte..edit.new_end_byte);
            if let Some(tree) = &mut state.tree {
                tree.edit(edit);
            }
            if let Some(tree) = &mut state.last_fully_parsed_with_edits {
                tree.edit(edit);
            }
        }
        edit_layers(&mut state.injection_layers, &edits);

        let changed_nodes = match (
            &state.last_fully_parsed_with_edits,
            &state.last_fully_parsed,
        ) {
            (Some(with_edits), Some(last)) => state.find_changed_nodes(with_edits, last).ok(),
            _ => None,
        };
        let old_tree_exists = state.last_fully_parsed.is_some();

        let completed = state.parse_and_update_tree(text, version_id, &self.latest_version)?;
        state.tree = Some(completed.clone());
        let changed = state.changed_regions(&completed);
        let requests = self.injection_requests.load(Ordering::Acquire);
        let injection_changes = changed
            .as_deref()
            .filter(|_| requests == state.injections_for_requests);
        let injections = self.update_injections(
            &mut state,
            &completed,
            text,
            version_id,
            injection_changes,
            requests,
        )?;

        let ranges = match &changed_nodes {
            None => state.ranges.as_ref().map(|ranges| {
                ranges
                    .iter()
                    .map(|range| RangeChange {
                        new_range: TextRange::new(range.start_point, range.end_point),
                        new_range_start_offset: range.start_byte,
                        new_range_end_offset: range.end_byte,
                    })
                    .collect()
            }),
            Some(changed_nodes) if old_tree_exists => {
                Some(state.find_tree_changes(&completed, changed_nodes, &state.unreported_ranges))
            }
            Some(_) => None,
        };
        let ranges = ranges.unwrap_or_else(|| vec![whole_document(text)]);
        let ranges = match &changed {
            Some(changed) => {
                clip_to_changed_nodes(&ranges, &completed, changed, &injections.changed, text)
            }
            None => ranges,
        };

        state.unreported_ranges.clear();
        state.edited_regions.clear();
        state.injection_layers = injections.layers.clone();
        state.last_fully_parsed = Some(completed.clone());
        state.last_fully_parsed_with_edits = Some(completed.clone());
        let parsed = ParsedTree {
            grammar: self.grammar.clone(),
            injection_layers: injections.layers,
            ranges: state.ranges.clone(),
            tree: completed,
            unresolved_injections: injections.unresolved,
            version_id,
        };
        Some(self.publish(parsed, ranges))
    }

    /// Parses the injected languages of the tree of `version_id` again, for the languages the resolver did not
    /// know at the parse: call it with the text of `version_id` after the app installs a grammar. The update
    /// names the whole document, a full refresh. Returns nothing when the last tree is not of `version_id` or a
    /// newer change came in; the next `parse` then looks for every injection.
    pub fn reparse_injections(
        &self,
        text: &dyn TextSource,
        version_id: u64,
    ) -> Option<TreeParseUpdate> {
        let requests = self.injection_requests.fetch_add(1, Ordering::AcqRel) + 1;
        let mut state = lock(&self.state);
        let parsed = self
            .parsed()
            .filter(|parsed| parsed.version_id == version_id)?;
        if self.latest_version() != version_id {
            return None;
        }
        let injections =
            self.update_injections(&mut state, &parsed.tree, text, version_id, None, requests)?;
        state.injection_layers = injections.layers.clone();
        let reparsed = ParsedTree {
            grammar: self.grammar.clone(),
            injection_layers: injections.layers,
            ranges: parsed.ranges.clone(),
            tree: parsed.tree.clone(),
            unresolved_injections: injections.unresolved,
            version_id,
        };
        Some(self.publish(reparsed, vec![whole_document(text)]))
    }

    /// `createParsedTreeSync`: a throwaway tree of `source`, from a parser of its own that no document parse
    /// holds.
    pub fn create_parsed_tree_sync(&self, source: &str) -> Option<Tree> {
        let mut guess_parser = lock(&self.guess_parser);
        if guess_parser.is_none() {
            let mut parser = create_parser().ok()?;
            parser.set_language(self.grammar.language()).ok()?;
            *guess_parser = Some(parser);
        }
        guess_parser.as_mut()?.parse(source, None)
    }

    /// `_forceParseAndTokenizeContent`: tokens for `content`, the text from line `start_row` on, from a
    /// throwaway parse of it after the lines above that likely set its context.
    pub fn force_parse_and_tokenize_content(
        &self,
        text: &dyn TextSource,
        start_row: usize,
        content: &str,
    ) -> Option<GuessedTokens> {
        let likely_relevant_prefix = find_likely_relevant_lines(text, start_row).join(text.eol());
        let source = TextBuffer::new(format!("{likely_relevant_prefix}{content}"));
        let tree = self.create_parsed_tree_sync(source.text())?;
        let prefix_length = likely_relevant_prefix.len();
        let captures = self
            .grammar
            .captures_in_bytes(&tree, &source, prefix_length, source.len());
        let tokens = create_tokens_from_captures(
            &captures,
            prefix_length,
            source.len(),
            true,
            self.grammar.base_scope(),
            self.grammar.encoded_language_id(),
        )?;
        Some(GuessedTokens {
            tokens,
            prefix_length,
        })
    }

    /// The edits up to `version_id` and the ranges of the latest of them that set any.
    fn take_pending(&self, version_id: u64) -> (Vec<InputEdit>, Option<Vec<Range>>) {
        let mut pending = lock(&self.pending);
        let split = pending
            .edits
            .partition_point(|(version, _)| *version <= version_id);
        let edits = pending.edits.drain(..split).map(|(_, edit)| edit).collect();
        let ranges = match &pending.ranges {
            Some((version, _)) if *version <= version_id => {
                pending.ranges.take().map(|(_, ranges)| ranges)
            }
            _ => None,
        };
        (edits, ranges)
    }

    /// The injected layers of a host tree of `version_id`, looked for again only in the `changed` regions when
    /// given, and the names no language resolved; nothing when a newer version stopped their parse.
    fn update_injections(
        &self,
        state: &mut TreeState,
        host_tree: &Tree,
        text: &dyn TextSource,
        version_id: u64,
        changed: Option<&[std::ops::Range<usize>]>,
        requests: u64,
    ) -> Option<LayerUpdate> {
        let Some(resolver) = self
            .injection_resolver
            .as_deref()
            .filter(|_| self.grammar.has_injections())
        else {
            return Some(LayerUpdate::default());
        };
        let parser = match &mut state.injection_parser {
            Some(parser) => parser,
            injection_parser => match create_parser() {
                Ok(parser) => injection_parser.insert(parser),
                Err(_) => return Some(LayerUpdate::default()),
            },
        };
        let mut update = update_layers(
            &state.injection_layers,
            Host {
                grammar: &self.grammar,
                tree: host_tree,
            },
            text,
            resolver,
            parser,
            changed,
            &|| self.latest_version() != version_id,
        )?;
        if changed.is_some() {
            update
                .unresolved
                .extend(state.unresolved_injections.iter().cloned());
            update.unresolved.sort_unstable();
            update.unresolved.dedup();
        }
        state.unresolved_injections = update.unresolved.clone();
        state.injections_for_requests = requests;
        Some(update)
    }

    fn publish(&self, parsed: ParsedTree, ranges: Vec<RangeChange>) -> TreeParseUpdate {
        let version_id = parsed.version_id;
        let tree = Arc::new(parsed);
        *lock(&self.parsed) = Some(tree.clone());
        TreeParseUpdate {
            ranges,
            tree,
            version_id,
        }
    }
}

impl TreeState {
    /// The byte regions of the host a parse to `completed` changed: where tree-sitter reports the tree differs from
    /// the last full parse, the ranges no update reported yet and the edits made since, merged; none before the
    /// first full parse.
    fn changed_regions(&self, completed: &Tree) -> Option<Vec<std::ops::Range<usize>>> {
        let old = self.last_fully_parsed_with_edits.as_ref()?;
        let regions: Vec<std::ops::Range<usize>> = old
            .changed_ranges(completed)
            .map(|range| range.start_byte..range.end_byte)
            .chain(
                self.unreported_ranges
                    .iter()
                    .map(|range| range.start_byte..range.end_byte),
            )
            .chain(self.edited_regions.iter().cloned())
            .collect();
        Some(merge_regions(regions))
    }

    /// `_parseAndUpdateTree`: the new tree, or nothing when a newer version came in. An abandoned parse is
    /// reset, so the next one starts from the edited tree and not from where this one stopped.
    fn parse_and_update_tree(
        &mut self,
        text: &dyn TextSource,
        version_id: u64,
        latest_version: &AtomicU64,
    ) -> Option<Tree> {
        let included_ranges = self.ranges.clone().unwrap_or_default();
        if self.parser.set_included_ranges(&included_ranges).is_err() {
            return None;
        }
        let mut progress = |_: &tree_sitter::ParseState| {
            if latest_version.load(Ordering::Acquire) == version_id {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        };
        let tree = self.parser.parse_with_options(
            &mut |offset, _| text.chunk_at(offset),
            self.tree.as_ref(),
            Some(ParseOptions::new().progress_callback(&mut progress)),
        );
        match tree {
            Some(tree) if latest_version.load(Ordering::Acquire) == version_id => Some(tree),
            _ => {
                self.parser.reset();
                None
            }
        }
    }

    /// `_setRanges`: takes the new ranges and returns those that intersect none of the old ones.
    fn set_ranges(&mut self, new_ranges: Vec<Range>) -> Vec<Range> {
        let unknown_ranges = match &self.ranges {
            Some(ranges) => new_ranges
                .iter()
                .filter(|new_range| {
                    !ranges.iter().any(|existing| {
                        ranges_equal(existing, new_range) || ranges_intersect(existing, new_range)
                    })
                })
                .copied()
                .collect(),
            None => new_ranges.clone(),
        };
        self.ranges = Some(new_ranges);
        unknown_ranges
    }

    /// `_findChangedNodes`: walks the edited copy of the last tree beside the last tree and collects the ranges
    /// of the changed nodes, each from the end of the node before it.
    fn find_changed_nodes(
        &self,
        new_tree: &Tree,
        old_tree: &Tree,
    ) -> Result<Vec<Range>, OutOfSync> {
        let root_row = new_tree.root_node().start_position().row;
        if self
            .ranges
            .as_ref()
            .is_some_and(|ranges| ranges.iter().all(|range| range.start_point.row != root_row))
            || root_row != 0
        {
            return Ok(Vec::new());
        }
        let mut new_cursor = new_tree.walk();
        let mut old_cursor = old_tree.walk();
        let mut nodes = Vec::new();
        let mut next = true;
        loop {
            let new_node = new_cursor.node();
            if new_node.has_changes() {
                let old_node = old_cursor.node();
                let old_child_count = old_node.child_count() as usize;
                let mut walker = new_node.walk();
                let index_changed_children: Vec<usize> = new_node
                    .children(&mut walker)
                    .enumerate()
                    .filter(|&(index, child)| child.has_changes() || old_child_count <= index)
                    .map(|(index, _)| index)
                    .collect();
                if index_changed_children.is_empty() || new_node.has_error() != old_node.has_error()
                {
                    while new_cursor.node().parent().is_some()
                        && next
                        && !new_cursor.node().is_named()
                    {
                        next = goto_parent(&mut new_cursor, &mut old_cursor)?;
                    }
                    let new_node = new_cursor.node();
                    let closest_previous_node =
                        get_closest_previous_nodes(&new_cursor, new_tree).unwrap_or(new_node);
                    nodes.push(Range {
                        start_byte: closest_previous_node.start_byte(),
                        end_byte: new_node.end_byte(),
                        start_point: closest_previous_node.start_position(),
                        end_point: new_node.end_position(),
                    });
                    next = next_sibling_or_parent_sibling(&mut new_cursor, &mut old_cursor)?;
                } else {
                    next = goto_nth_child(
                        &mut new_cursor,
                        &mut old_cursor,
                        index_changed_children[0],
                    )?;
                }
            } else {
                next = next_sibling_or_parent_sibling(&mut new_cursor, &mut old_cursor)?;
            }
            if !next {
                break;
            }
        }
        Ok(nodes)
    }

    /// `_findTreeChanges`: for each changed node, the smallest named node of the new tree around it, merged
    /// where they touch and joined with the new ranges.
    fn find_tree_changes(
        &self,
        new_tree: &Tree,
        changed_nodes: &[Range],
        new_ranges: &[Range],
    ) -> Vec<RangeChange> {
        let mut new_range_index = 0;
        let mut merged_changes: Vec<RangeChange> = Vec::new();

        for node in changed_nodes {
            if let Some(last) = merged_changes.last()
                && node.start_byte >= last.new_range_start_offset
                && node.end_byte <= last.new_range_end_offset
            {
                continue;
            }

            let mut cursor = new_tree.walk();
            let cursor_contains_node = |cursor: &tree_sitter::TreeCursor| {
                cursor.node().start_byte() < node.start_byte
                    && cursor.node().end_byte() > node.end_byte
            };
            while cursor_contains_node(&cursor) {
                let mut child = cursor.goto_first_child();
                let mut found_child = false;
                while child {
                    if cursor_contains_node(&cursor) && cursor.node().is_named() {
                        found_child = true;
                        break;
                    }
                    child = cursor.goto_next_sibling();
                }
                if !found_child {
                    cursor.goto_parent();
                    break;
                }
                if cursor.node().child_count() == 0 {
                    break;
                }
            }

            let current = cursor.node();
            let (start_position, end_position, start_index, end_index) = (
                current.start_position(),
                current.end_position(),
                current.start_byte(),
                current.end_byte(),
            );
            let mut new_change = RangeChange {
                new_range: TextRange::new(start_position, end_position),
                new_range_start_offset: start_index,
                new_range_end_offset: end_index,
            };
            let current_range = Range {
                start_byte: start_index,
                end_byte: end_index,
                start_point: start_position,
                end_point: end_position,
            };
            if new_range_index < new_ranges.len()
                && ranges_intersect(&new_ranges[new_range_index], &current_range)
            {
                let new_range = new_ranges[new_range_index];
                if new_range.start_byte < new_change.new_range_start_offset {
                    new_change.new_range.start = new_range.start_point;
                    new_change.new_range_start_offset = new_range.start_byte;
                }
                if new_range.end_byte > new_change.new_range_end_offset {
                    new_change.new_range.end = new_range.end_point;
                    new_change.new_range_end_offset = new_range.end_byte;
                }
                new_range_index += 1;
            } else if new_range_index < new_ranges.len()
                && new_ranges[new_range_index].end_byte < new_change.new_range_start_offset
            {
                let new_range = new_ranges[new_range_index];
                merged_changes.push(RangeChange {
                    new_range: TextRange::new(new_range.start_point, new_range.end_point),
                    new_range_start_offset: new_range.start_byte,
                    new_range_end_offset: new_range.end_byte,
                });
            }

            match merged_changes.last_mut() {
                Some(last) if last.new_range_end_offset >= new_change.new_range_start_offset => {
                    last.new_range =
                        TextRange::from_positions(last.new_range.start, new_change.new_range.end);
                    last.new_range_end_offset = new_change.new_range_end_offset;
                }
                _ => merged_changes.push(new_change),
            }
        }
        self.constrain_ranges(merged_changes)
    }

    /// `_constrainRanges`: the changes cut to the tree's included ranges.
    fn constrain_ranges(&self, mut changes: Vec<RangeChange>) -> Vec<RangeChange> {
        let Some(ranges) = &self.ranges else {
            return changes;
        };
        let mut constrained_changes = Vec::new();
        let mut changes_index = 0;
        let mut ranges_index = 0;
        while changes_index < changes.len() && ranges_index < ranges.len() {
            let change = &mut changes[changes_index];
            let range = &ranges[ranges_index];
            if change.new_range_end_offset < range.start_byte {
                changes_index += 1;
            } else if change.new_range_start_offset > range.end_byte {
                ranges_index += 1;
            } else {
                let new_range_start_offset = change.new_range_start_offset.max(range.start_byte);
                let new_range_end_offset = change.new_range_end_offset.min(range.end_byte);
                let Some(new_range) = change
                    .new_range
                    .intersect(&TextRange::new(range.start_point, range.end_point))
                else {
                    changes_index += 1;
                    continue;
                };
                constrained_changes.push(RangeChange {
                    new_range,
                    new_range_start_offset,
                    new_range_end_offset,
                });
                if new_range_end_offset < change.new_range_end_offset {
                    change.new_range =
                        TextRange::from_positions(new_range.end, change.new_range.end);
                    change.new_range_start_offset = new_range_end_offset + 1;
                } else {
                    changes_index += 1;
                }
            }
        }
        constrained_changes
    }
}

#[cfg(test)]
mod tests;
