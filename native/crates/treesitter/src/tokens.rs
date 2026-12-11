//! From captures to tokens, and the token bookkeeping of one model: the parts of treeSitterTokenizationImpl.ts
//! that need no theme and no text model. Offsets are UTF-8 bytes of the document.

use std::sync::Arc;

use tree_sitter::Point;

use crate::text::TextSource;
use crate::token_store::{OffsetRange, TokenQuality, TokenStore, TokenUpdate};

/// `TREESITTER_BASE_SCOPES`: the scope of text no capture covers, per language id.
pub const TREESITTER_BASE_SCOPES: [(&str, &str); 4] = [
    ("css", "source.css"),
    ("typescript", "source.ts"),
    ("ini", "source.ini"),
    ("regex", "source.regex"),
];

/// The base scope of a language, `source` for one without an entry.
pub fn base_scope(language_id: &str) -> &'static str {
    TREESITTER_BASE_SCOPES
        .iter()
        .find(|(id, _)| *id == language_id)
        .map_or("source", |(_, scope)| scope)
}

/// `_handleTreeUpdate`'s chunk: a changed range longer than this many lines is tokenized in pieces.
pub const CHUNK_SIZE_LINES: usize = 1000;

/// A range of the document in tree-sitter points: 0-based rows, byte columns.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextRange {
    pub start: Point,
    pub end: Point,
}

impl TextRange {
    pub fn new(start: Point, end: Point) -> Self {
        TextRange { start, end }
    }

    /// `Range.fromPositions`: the two positions in document order.
    pub fn from_positions(a: Point, b: Point) -> Self {
        if b < a {
            TextRange { start: b, end: a }
        } else {
            TextRange { start: a, end: b }
        }
    }

    /// `Range.intersectRanges`.
    pub fn intersect(&self, other: &TextRange) -> Option<TextRange> {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        (start <= end).then_some(TextRange { start, end })
    }
}

/// `RangeChange`: a range whose tokens changed with a new tree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangeChange {
    pub new_range: TextRange,
    pub new_range_start_offset: usize,
    pub new_range_end_offset: usize,
}

/// `RangeWithOffsets`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangeWithOffsets {
    pub range: TextRange,
    pub start_offset: usize,
    pub end_offset: usize,
}

/// One change of a model content change event, in bytes and points.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentChange {
    pub range: TextRange,
    pub range_offset: usize,
    pub range_length: usize,
    pub text: String,
}

/// `QueryCapture`: one capture of a highlights query.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryCapture {
    /// The scope the theme matches: the capture name of a VS Code query, the mapped scope of a Zed one.
    pub name: Arc<str>,
    /// The capture name as the query writes it.
    pub capture_name: Arc<str>,
    pub start_index: usize,
    pub end_index: usize,
    pub start_position: Point,
    pub end_position: Point,
    /// Where `[{}[\]<>()]` occur in the node's text when the name contains `punctuation`.
    pub bracket_indices: Vec<usize>,
    pub encoded_language_id: u32,
}

/// `EndOffsetAndScopes`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndOffsetAndScopes {
    pub end_offset: usize,
    pub scopes: Vec<Arc<str>>,
    pub bracket: Option<Vec<usize>>,
    pub encoded_language_id: u32,
}

/// `EndOffsetToken`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EndOffsetToken {
    pub end_offset: usize,
    pub metadata: u32,
}

/// The offsets of the brackets `BRACKETS` finds in `text`.
pub fn bracket_indices(capture_name: &str, text: &[u8]) -> Vec<usize> {
    if !capture_name.contains("punctuation") {
        return Vec::new();
    }
    text.iter()
        .enumerate()
        .filter(|(_, byte)| matches!(byte, b'{' | b'}' | b'[' | b']' | b'<' | b'>' | b'(' | b')'))
        .map(|(index, _)| index)
        .collect()
}

struct Token {
    end_offset: isize,
    scopes: Vec<Arc<str>>,
    bracket: Option<Vec<isize>>,
    encoded_language_id: u32,
}

fn brackets(capture: &QueryCapture, start_offset: isize) -> Option<Vec<isize>> {
    (!capture.bracket_indices.is_empty()).then(|| {
        capture
            .bracket_indices
            .iter()
            .map(|&index| start_offset + index as isize)
            .collect()
    })
}

fn has_brackets(bracket: &Option<Vec<isize>>) -> bool {
    bracket.as_ref().is_some_and(|bracket| !bracket.is_empty())
}

/// `_createTokensFromCaptures`: the tokens of `[range_start_offset, range_end_offset)` from its captures in
/// query order, later captures of the same span adding their scope after the earlier ones'. `None` without a
/// tree and without captures.
pub fn create_tokens_from_captures(
    captures: &[QueryCapture],
    range_start_offset: usize,
    range_end_offset: usize,
    has_tree: bool,
    base_scope: &Arc<str>,
    encoded_language_id: u32,
) -> Option<Vec<EndOffsetAndScopes>> {
    let range_start_offset = range_start_offset as isize;
    let range_end_offset = range_end_offset as isize;
    let range_length = range_end_offset - range_start_offset;

    if captures.is_empty() {
        return has_tree.then(|| {
            vec![EndOffsetAndScopes {
                end_offset: range_length.max(0) as usize,
                scopes: Vec::new(),
                bracket: None,
                encoded_language_id,
            }]
        });
    }

    let empty_token = || Token {
        end_offset: 0,
        scopes: vec![base_scope.clone()],
        bracket: None,
        encoded_language_id,
    };
    let mut end_offsets_and_scopes: Vec<Token> =
        (0..captures.len()).map(|_| empty_token()).collect();
    let mut token_index: usize = 0;

    let add_current_token_to_array =
        |end_offsets_and_scopes: &mut Vec<Token>,
         token_index: &mut usize,
         capture: &QueryCapture,
         start_offset: isize,
         end_offset: isize,
         position: Option<usize>| {
            if let Some(mut position) = position {
                let old_scopes = end_offsets_and_scopes[position].scopes.clone();
                let mut old_bracket = end_offsets_and_scopes[position].bracket.clone();
                let prev_end_offset = if position > 0 {
                    end_offsets_and_scopes[position - 1].end_offset
                } else {
                    0
                };
                if prev_end_offset != start_offset {
                    let mut pre_insert_bracket = None;
                    if let Some(bracket) =
                        old_bracket.as_ref().filter(|bracket| !bracket.is_empty())
                    {
                        let pre: Vec<isize> = bracket
                            .iter()
                            .copied()
                            .filter(|&offset| offset < start_offset)
                            .collect();
                        let post: Vec<isize> = bracket
                            .iter()
                            .copied()
                            .filter(|&offset| offset > end_offset)
                            .collect();
                        pre_insert_bracket = (!pre.is_empty()).then_some(pre);
                        old_bracket = (!post.is_empty()).then_some(post);
                    }
                    end_offsets_and_scopes.insert(
                        position,
                        Token {
                            end_offset: start_offset,
                            scopes: old_scopes.clone(),
                            bracket: pre_insert_bracket,
                            encoded_language_id: capture.encoded_language_id,
                        },
                    );
                    position += 1;
                    end_offsets_and_scopes.push(empty_token());
                    *token_index += 1;
                }
                let mut scopes = old_scopes;
                scopes.push(capture.name.clone());
                end_offsets_and_scopes.insert(
                    position,
                    Token {
                        end_offset,
                        scopes,
                        bracket: brackets(capture, start_offset),
                        encoded_language_id: capture.encoded_language_id,
                    },
                );
                end_offsets_and_scopes[*token_index].bracket = old_bracket;
            } else {
                end_offsets_and_scopes[*token_index] = Token {
                    end_offset,
                    scopes: vec![base_scope.clone(), capture.name.clone()],
                    bracket: brackets(capture, start_offset),
                    encoded_language_id: capture.encoded_language_id,
                };
            }
            *token_index += 1;
        };

    for (capture_index, capture) in captures.iter().enumerate() {
        let node_start = capture.start_index as isize;
        let node_end = capture.end_index as isize;
        let token_end_index = if node_end < range_end_offset {
            if node_end < range_start_offset {
                range_start_offset
            } else {
                node_end
            }
        } else {
            range_end_offset
        };
        let token_start_index = if node_start < range_start_offset {
            range_start_offset
        } else {
            node_start
        };

        let end_offset = token_end_index - range_start_offset;

        let current_token_length = token_end_index - token_start_index;
        let previous_end_offset = if capture_index > 0 {
            end_offsets_and_scopes[token_index.saturating_sub(1)].end_offset
        } else {
            token_start_index - range_start_offset - 1
        };
        let start_offset = end_offset - current_token_length;
        if previous_end_offset >= 0 && previous_end_offset < start_offset {
            end_offsets_and_scopes[token_index] = Token {
                end_offset: start_offset,
                scopes: vec![base_scope.clone()],
                bracket: None,
                encoded_language_id,
            };
            token_index += 1;
            end_offsets_and_scopes.push(empty_token());
        }

        if current_token_length < 0 {
            continue;
        }

        if previous_end_offset >= end_offset {
            let mut within_token_index = token_index as isize - 1;
            let mut previous_token_end_offset =
                end_offsets_and_scopes[within_token_index as usize].end_offset;
            let mut previous_token_start_offset = if within_token_index >= 2 {
                end_offsets_and_scopes[within_token_index as usize - 1].end_offset
            } else {
                0
            };
            loop {
                if previous_token_start_offset + current_token_length == previous_token_end_offset {
                    if previous_token_start_offset == start_offset {
                        let within = &mut end_offsets_and_scopes[within_token_index as usize];
                        within.scopes.push(capture.name.clone());
                        if !has_brackets(&within.bracket) {
                            within.bracket = brackets(capture, start_offset);
                        }
                    }
                } else if previous_token_start_offset <= start_offset {
                    add_current_token_to_array(
                        &mut end_offsets_and_scopes,
                        &mut token_index,
                        capture,
                        start_offset,
                        end_offset,
                        Some(within_token_index as usize),
                    );
                    break;
                }
                within_token_index -= 1;
                previous_token_start_offset = if within_token_index >= 1 {
                    end_offsets_and_scopes[within_token_index as usize - 1].end_offset
                } else {
                    0
                };
                previous_token_end_offset = if within_token_index >= 0 {
                    end_offsets_and_scopes[within_token_index as usize].end_offset
                } else {
                    0
                };
                if previous_token_end_offset <= start_offset {
                    break;
                }
            }
        } else {
            add_current_token_to_array(
                &mut end_offsets_and_scopes,
                &mut token_index,
                capture,
                start_offset,
                end_offset,
                None,
            );
        }
    }

    let last_end_offset = end_offsets_and_scopes[token_index.saturating_sub(1)].end_offset;
    if last_end_offset < range_length && range_length - last_end_offset > 0 {
        end_offsets_and_scopes.push(empty_token());
        let scopes = std::mem::take(&mut end_offsets_and_scopes[token_index].scopes);
        end_offsets_and_scopes[token_index] = Token {
            end_offset: range_length,
            scopes,
            bracket: None,
            encoded_language_id,
        };
    }
    if let Some(end) = end_offsets_and_scopes
        .iter()
        .enumerate()
        .position(|(index, token)| token.end_offset == 0 && index != 0)
    {
        end_offsets_and_scopes.truncate(end);
    }
    Some(
        end_offsets_and_scopes
            .into_iter()
            .map(|token| EndOffsetAndScopes {
                end_offset: token.end_offset.max(0) as usize,
                scopes: token.scopes,
                bracket: token.bracket.map(|bracket| {
                    bracket
                        .into_iter()
                        .map(|offset| offset.max(0) as usize)
                        .collect()
                }),
                encoded_language_id: token.encoded_language_id,
            })
            .collect(),
    )
}

/// The metadata half of `_tokenizeCapturesWithMetadata`: `find_metadata(scopes, encoded language id, has
/// brackets)` is the theme's `findMetadata`.
pub fn tokens_with_metadata(
    tokens: &[EndOffsetAndScopes],
    mut find_metadata: impl FnMut(&[Arc<str>], u32, bool) -> u32,
) -> Vec<EndOffsetToken> {
    tokens
        .iter()
        .map(|token| EndOffsetToken {
            end_offset: token.end_offset,
            metadata: find_metadata(
                &token.scopes,
                token.encoded_language_id,
                token
                    .bracket
                    .as_ref()
                    .is_some_and(|bracket| !bracket.is_empty()),
            ),
        })
        .collect()
}

/// `_rangeTokensAsUpdates`: tokens relative to a range as store updates at `range_offset`, skipping what ends
/// before `starting_offset_in_array`.
pub fn range_tokens_as_updates(
    range_offset: usize,
    end_offset_tokens: &[EndOffsetToken],
    starting_offset_in_array: Option<usize>,
) -> Vec<TokenUpdate> {
    let starting_offset = starting_offset_in_array.filter(|&offset| offset != 0);
    let mut updates = Vec::with_capacity(end_offset_tokens.len());
    let mut last_end = 0;
    for token in end_offset_tokens {
        if token.end_offset <= last_end
            || starting_offset.is_some_and(|offset| token.end_offset < offset)
        {
            continue;
        }
        let update = match starting_offset {
            Some(offset) if last_end < offset => TokenUpdate {
                start_offset_inclusive: range_offset + offset,
                length: token.end_offset - offset,
                token: token.metadata,
            },
            _ => TokenUpdate {
                start_offset_inclusive: range_offset + last_end,
                length: token.end_offset - last_end,
                token: token.metadata,
            },
        };
        updates.push(update);
        last_end = token.end_offset;
    }
    updates
}

/// `_endOffsetTokensToUint32Array`: end offset and metadata, two numbers per token.
pub fn end_offset_tokens_to_array(tokens: &[EndOffsetToken]) -> Vec<u32> {
    tokens
        .iter()
        .flat_map(|token| [token.end_offset as u32, token.metadata])
        .collect()
}

/// `getLineFirstNonWhitespaceColumn`: the 1-based column of the first character that is not a space or a tab,
/// 0 for a blank line.
fn first_non_whitespace_column(line: &str) -> usize {
    line.bytes()
        .position(|byte| byte != b' ' && byte != b'\t')
        .map_or(0, |index| index + 1)
}

/// `findLikelyRelevantLines` without a state store: the lines above `row`, each less indented than the one
/// before it, in document order.
pub fn find_likely_relevant_lines(text: &dyn TextSource, row: usize) -> Vec<String> {
    let mut non_whitespace_column = first_non_whitespace_column(text.line_content(row));
    let mut likely_relevant_lines = Vec::new();
    let mut line = row;
    while non_whitespace_column > 1 && line > 0 {
        line -= 1;
        let content = text.line_content(line);
        let new_non_whitespace_index = first_non_whitespace_column(content);
        if new_non_whitespace_index == 0 {
            continue;
        }
        if new_non_whitespace_index < non_whitespace_column {
            likely_relevant_lines.push(content.to_owned());
            non_whitespace_column = new_non_whitespace_index;
        }
    }
    likely_relevant_lines.reverse();
    likely_relevant_lines
}

/// The per-line split of `_guessTokensForLinesContent`: tokens over `lines` joined by an `eol_length` line
/// break, as end offset and metadata pairs per line.
pub fn split_tokens_by_line(
    tokens: &[EndOffsetToken],
    lines: &[&str],
    eol_length: usize,
) -> Vec<Vec<u32>> {
    let mut tokens_by_line = Vec::with_capacity(lines.len());
    let mut tokens_index = 0;
    let mut token_start_offset = 0;
    let mut line_start_offset = 0;
    for line in lines {
        let mut tokens_for_line = Vec::new();
        let mut move_to_next_line = false;
        let mut j = tokens_index;
        while !move_to_next_line && j < tokens.len() {
            let token = tokens[j];
            let line_adjusted_end_offset = token.end_offset as isize - line_start_offset as isize;
            let line_adjusted_start_offset =
                token_start_offset as isize - line_start_offset as isize;
            if line_adjusted_end_offset <= line.len() as isize {
                tokens_for_line.push(EndOffsetToken {
                    end_offset: line_adjusted_end_offset.max(0) as usize,
                    metadata: token.metadata,
                });
                tokens_index += 1;
            } else if line_adjusted_start_offset < line.len() as isize {
                tokens_for_line.push(EndOffsetToken {
                    end_offset: line.len(),
                    metadata: token.metadata,
                });
                move_to_next_line = true;
            } else {
                move_to_next_line = true;
            }
            token_start_offset = token.end_offset;
            j += 1;
        }
        tokens_by_line.push(end_offset_tokens_to_array(&tokens_for_line));
        line_start_offset += line.len() + eol_length;
    }
    tokens_by_line
}

/// The chunking of `_handleTreeUpdate`: changed ranges cut into pieces of at most `CHUNK_SIZE_LINES` lines,
/// each starting after the one before it.
pub fn chunk_range_changes(ranges: &[RangeChange], text: &dyn TextSource) -> Vec<RangeWithOffsets> {
    let mut range_changes: Vec<RangeWithOffsets> = Vec::new();
    for (i, change) in ranges.iter().enumerate() {
        let range = change.new_range;
        let range_lines_length = range.end.row.saturating_sub(range.start.row);
        if range_lines_length > CHUNK_SIZE_LINES {
            let full_range_end_line = range.end.row;
            let mut chunk_line_start = range.start.row;
            let mut chunk_column_start = range.start.column;
            let mut chunk_line_end = chunk_line_start + CHUNK_SIZE_LINES;
            loop {
                let chunk_end_column = if chunk_line_end == range.end.row {
                    range.end.column
                } else {
                    text.line_length(chunk_line_end)
                };
                let chunk_range = TextRange::from_positions(
                    Point::new(chunk_line_start, chunk_column_start),
                    Point::new(chunk_line_end, chunk_end_column),
                );
                range_changes.push(RangeWithOffsets {
                    range: chunk_range,
                    start_offset: text.offset_at(chunk_range.start),
                    end_offset: text.offset_at(chunk_range.end),
                });
                chunk_line_start = chunk_line_end + 1;
                chunk_column_start = 0;
                if chunk_line_end < full_range_end_line
                    && chunk_line_end + CHUNK_SIZE_LINES > full_range_end_line
                {
                    chunk_line_end = full_range_end_line;
                } else {
                    chunk_line_end += CHUNK_SIZE_LINES;
                }
                if chunk_line_end > full_range_end_line {
                    break;
                }
            }
        } else {
            match i
                .checked_sub(1)
                .and_then(|previous| range_changes.get(previous))
                .copied()
            {
                Some(previous) if previous.end_offset >= change.new_range_start_offset => {
                    if previous.end_offset < change.new_range_end_offset {
                        let start_position = text.position_at(previous.end_offset + 1);
                        range_changes.push(RangeWithOffsets {
                            range: TextRange::new(start_position, range.end),
                            start_offset: previous.end_offset + 1,
                            end_offset: change.new_range_end_offset,
                        });
                    }
                }
                _ => range_changes.push(RangeWithOffsets {
                    range,
                    start_offset: change.new_range_start_offset,
                    end_offset: change.new_range_end_offset,
                }),
            }
        }
    }
    range_changes
}

/// `_getNeedsRefresh` and `_refreshNeedsRefresh`: the store's stale ranges as changes to tokenize again.
pub fn needs_refresh_changes(
    needs_refresh: &[OffsetRange],
    text: &dyn TextSource,
) -> Vec<RangeChange> {
    needs_refresh
        .iter()
        .map(|range| RangeChange {
            new_range: TextRange::from_positions(
                text.position_at(range.start_offset),
                text.position_at(range.end_offset),
            ),
            new_range_start_offset: range.start_offset,
            new_range_end_offset: range.end_offset,
        })
        .collect()
}

/// A store update for one range: its tokens and, when known, the length of what they replace.
#[derive(Clone, Debug, Default)]
pub struct TokensUpdate {
    pub old_range_length: Option<usize>,
    pub new_tokens: Vec<TokenUpdate>,
}

/// The tokens of one text model and the versions they are accurate and guessed for: the token store half of
/// `TreeSitterTokenizationImpl`, which lives with the model.
#[derive(Clone, Debug)]
pub struct TreeSitterTokens {
    token_store: TokenStore,
    accurate_version: u64,
    guess_version: u64,
}

impl TreeSitterTokens {
    /// A store of one `empty_token` over the whole text, as the tokenizer starts (`_createEmptyTokens`).
    pub fn new(text_length: usize, version_id: u64, empty_token: u32) -> Self {
        let mut token_store = TokenStore::new(text_length);
        token_store.build_store(
            &[TokenUpdate {
                start_offset_inclusive: 0,
                length: text_length,
                token: empty_token,
            }],
            TokenQuality::None,
        );
        TreeSitterTokens {
            token_store,
            accurate_version: version_id,
            guess_version: version_id,
        }
    }

    pub fn token_store(&self) -> &TokenStore {
        &self.token_store
    }

    pub fn accurate_version(&self) -> u64 {
        self.accurate_version
    }

    pub fn guess_version(&self) -> u64 {
        self.guess_version
    }

    /// `handleContentChanged`: an insert grows the token before it, a delete removes the deleted tokens, both
    /// as edit guesses until the next tree.
    pub fn handle_content_changed(
        &mut self,
        changes: &[ContentChange],
        version_id: u64,
        text_length: usize,
    ) {
        self.guess_version = version_id;
        self.token_store.set_text_length(text_length);
        for change in changes {
            let text_length = change.text.len();
            if text_length > change.range_length {
                let offset = if change.range_offset > 0 {
                    change.range_offset - 1
                } else {
                    change.range_offset
                };
                let old_token = self.token_store.get_token_at(offset);
                let new_token = match old_token {
                    Some(old_token) => {
                        self.token_store.mark_for_refresh(
                            offset,
                            change.range_offset + text_length.max(change.range_length),
                        );
                        TokenUpdate {
                            start_offset_inclusive: old_token.start_offset_inclusive,
                            length: old_token.length + text_length - change.range_length,
                            token: old_token.token,
                        }
                    }
                    None => TokenUpdate {
                        start_offset_inclusive: offset,
                        length: text_length,
                        token: 0,
                    },
                };
                self.token_store.update(
                    old_token.map_or(0, |token| token.length),
                    &[new_token],
                    TokenQuality::EditGuess,
                );
            } else if text_length < change.range_length {
                self.token_store
                    .delete(change.range_length - text_length, change.range_offset);
            }
        }
    }

    /// `_updateTokensInStore`.
    pub fn update_tokens_in_store(
        &mut self,
        version: u64,
        updates: &[TokensUpdate],
        token_quality: TokenQuality,
    ) {
        self.accurate_version = version;
        for update in updates {
            let old_range_length = match (update.new_tokens.first(), update.new_tokens.last()) {
                (Some(first), Some(last)) if self.guess_version >= version => {
                    last.start_offset_inclusive + last.length - first.start_offset_inclusive
                }
                _ => update.old_range_length.unwrap_or(0),
            };
            self.token_store
                .update(old_range_length, &update.new_tokens, token_quality);
        }
    }

    pub fn mark_for_refresh(&mut self, start_offset: usize, end_offset: usize) {
        self.token_store.mark_for_refresh(start_offset, end_offset);
    }

    /// `hasTokens`: without a range, or with every guess resolved, always; else whether the range is accurate.
    pub fn has_tokens(&self, accurate_for_range: Option<(usize, usize)>) -> bool {
        match accurate_for_range {
            Some((start_offset, end_offset)) if self.guess_version != self.accurate_version => {
                !self
                    .token_store
                    .range_needs_refresh(start_offset, end_offset)
            }
            _ => true,
        }
    }

    /// `_rangeHasTokens`.
    pub fn range_has_tokens(
        &self,
        start_offset: usize,
        end_offset: usize,
        minimum_token_quality: TokenQuality,
    ) -> bool {
        self.token_store
            .range_has_tokens(start_offset, end_offset, minimum_token_quality)
    }

    /// `getTokens`: the tokens of the line between the offsets as end offset in the line and metadata pairs.
    pub fn get_tokens(&self, line_start_offset: usize, line_end_offset: usize) -> Vec<u32> {
        self.token_store
            .get_tokens_in_range(line_start_offset, line_end_offset)
            .iter()
            .flat_map(|token| {
                [
                    (token.start_offset_inclusive - line_start_offset + token.length) as u32,
                    token.token,
                ]
            })
            .collect()
    }

    pub fn get_needs_refresh(&self) -> Vec<OffsetRange> {
        self.token_store.get_needs_refresh()
    }
}

#[cfg(test)]
mod tests;
