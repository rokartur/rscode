//! coreCommands.ts `CursorMove` and `EditorScroll` with their arguments, and the moves of cursorMoveCommands.ts
//! (`simpleMove`, `viewportMove`) that the other cursor commands do not have.

use std::ops::Range;

use serde::Deserialize;
use serde_json::Value;

use super::cursor::{self, Position};
use super::edit::{char_column, utf16_column};
use super::word_wrap::Segment;
use super::{OpenEditor, Viewport, folding};

/// cursorMoveCommands.ts `CursorMove.RawDirection`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum MoveTo {
    Left,
    Right,
    Up,
    Down,
    PrevBlankLine,
    NextBlankLine,
    WrappedLineStart,
    WrappedLineFirstNonWhitespaceCharacter,
    WrappedLineColumnCenter,
    WrappedLineEnd,
    WrappedLineLastNonWhitespaceCharacter,
    ViewPortTop,
    ViewPortCenter,
    ViewPortBottom,
    ViewPortIfOutside,
}

/// cursorMoveCommands.ts `CursorMove.RawUnit`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum MoveBy {
    Line,
    WrappedLine,
    Character,
    HalfLine,
    FoldedLine,
}

/// `CursorMove.ParsedArguments`.
#[derive(Clone, Copy, Debug)]
pub struct CursorMove {
    to: MoveTo,
    by: Option<MoveBy>,
    select: bool,
    value: i64,
    pub no_history: bool,
}

impl CursorMove {
    /// `CursorMove.parse`: `None` for an unknown `to`; an unknown `by` counts as none.
    pub fn parse(args: &Value) -> Option<Self> {
        let by = MoveBy::deserialize(&args["by"]).ok();
        // `_targetFoldedDown` and `_targetFoldedUp` take a step for a part of one.
        let whole = |value: f64| if by == Some(MoveBy::FoldedLine) { value.ceil() } else { value };
        Some(CursorMove {
            to: MoveTo::deserialize(&args["to"]).ok()?,
            by,
            select: args["select"] == true,
            value: args["value"].as_f64().filter(|value| *value != 0.).map_or(1, |value| whole(value) as i64),
            no_history: args["noHistory"] == true,
        })
    }
}

/// `EditorScroll_.RawDirection`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ScrollTo {
    Up,
    Right,
    Down,
    Left,
}

/// `EditorScroll_.RawUnit`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ScrollBy {
    Line,
    WrappedLine,
    Page,
    HalfPage,
    Editor,
    Column,
}

/// `EditorScroll_.ParsedArguments`.
#[derive(Clone, Copy, Debug)]
pub struct EditorScroll {
    to: ScrollTo,
    by: ScrollBy,
    value: i64,
    reveal_cursor: bool,
    select: bool,
}

impl EditorScroll {
    /// `EditorScroll_.parse`, and `determineScrollMethod`: `None` also for a unit that does not go in the direction.
    pub fn parse(args: &Value) -> Option<Self> {
        let to = ScrollTo::deserialize(&args["to"]).ok()?;
        let by = ScrollBy::deserialize(&args["by"]).unwrap_or(ScrollBy::WrappedLine);
        if matches!(to, ScrollTo::Left | ScrollTo::Right) != (by == ScrollBy::Column) {
            return None;
        }
        let value = args["value"].as_f64().filter(|value| *value != 0.).map_or(1, |value| value.floor() as i64);
        Some(EditorScroll { to, by, value, reveal_cursor: args["revealCursor"] == true, select: args["select"] == true })
    }
}

/// Where a move puts one cursor's head.
struct Moved {
    head: Position,
    leftover: isize,
    /// The injections at `head` it goes past.
    past: usize,
    /// It stays on the view line it ends (`set_row_ends`).
    row_end: bool,
}

impl Moved {
    fn at(head: Position) -> Self {
        Moved { head, leftover: 0, past: 0, row_end: false }
    }
}

impl OpenEditor {
    /// `CursorMoveImpl._move`.
    pub fn cursor_move(&mut self, args: CursorMove, viewport: Viewport) {
        let CursorMove { to, by, select, value, .. } = args;
        // A negative count goes the other way.
        let forward = matches!(to, MoveTo::Right | MoveTo::Down) == (value > 0);
        let count = value.unsigned_abs().min(u32::MAX.into()) as usize;
        let cursors = 0..self.selections.len();
        let moves = match to {
            MoveTo::Left | MoveTo::Right if by == Some(MoveBy::HalfLine) => {
                return self.move_horizontally_by(to == MoveTo::Right, select, |editor, index| (editor.segment_length(editor.head_segment(index)) + 1) / 2);
            }
            MoveTo::Left | MoveTo::Right => return self.move_horizontally_by(forward, select, |_, _| count),
            MoveTo::Up | MoveTo::Down => match by {
                Some(MoveBy::WrappedLine) => return self.move_vertically(forward, select, count),
                Some(MoveBy::FoldedLine) => cursors.map(|index| self.move_by_folded_lines(index, to == MoveTo::Down, select, value)).collect(),
                _ => cursors.map(|index| Some(self.move_by_model_lines(index, to == MoveTo::Down, select, value))).collect(),
            },
            MoveTo::PrevBlankLine | MoveTo::NextBlankLine => cursors.map(|index| Some(Moved::at(self.blank_line(index, to == MoveTo::NextBlankLine, by == Some(MoveBy::WrappedLine))))).collect(),
            MoveTo::WrappedLineEnd => cursors
                .map(|index| {
                    let segment = self.head_segment(index);
                    let past = if segment.last { usize::MAX } else { 0 };
                    Some(Moved { past, row_end: !segment.last, ..Moved::at(Position::new(segment.line, segment.end)) })
                })
                .collect(),
            MoveTo::WrappedLineStart | MoveTo::WrappedLineFirstNonWhitespaceCharacter | MoveTo::WrappedLineColumnCenter | MoveTo::WrappedLineLastNonWhitespaceCharacter => {
                cursors.map(|index| Some(Moved::at(self.position_in_segment(self.head_segment(index), to)))).collect()
            }
            MoveTo::ViewPortTop | MoveTo::ViewPortCenter | MoveTo::ViewPortBottom => vec![Some(Moved::at(self.viewport_position(to, value, viewport)))],
            MoveTo::ViewPortIfOutside => {
                let visible = self.completely_visible_lines(viewport);
                cursors.map(|index| self.move_into_view_if_outside(index, &visible)).collect()
            }
        };
        self.apply_moves(select, moves);
    }

    /// `EditorScrollImpl._runVerticalEditorScroll` and `_runHorizontalEditorScroll`.
    pub fn scroll_editor(&mut self, args: EditorScroll, viewport: Viewport) {
        let EditorScroll { to, by, value, reveal_cursor, select } = args;
        let signed = if matches!(to, ScrollTo::Up | ScrollTo::Left) { value.saturating_neg() } else { value };
        if by == ScrollBy::Column {
            self.set_scroll(self.scroll.top, self.scroll.left + signed as f32 * viewport.char_width, viewport);
            return;
        }
        let page_size = viewport.page_size();
        let by_lines = |lines: f32| self.scroll.top + lines * viewport.line_height;
        let top = match by {
            ScrollBy::Line => {
                let first = self.model_line(self.completely_visible_lines(viewport).start) as i64;
                let last = self.document().lines.len() as i64 - 1;
                self.line_top(self.view_line(first.saturating_add(signed).clamp(0, last) as usize), viewport)
            }
            ScrollBy::Editor if to == ScrollTo::Up => 0.,
            ScrollBy::Editor => match self.document().lines.len().saturating_sub(page_size) {
                0 => 0.,
                line => self.line_top(line - 1, viewport),
            },
            ScrollBy::Page => by_lines(signed as f32 * page_size as f32),
            ScrollBy::HalfPage => by_lines(signed as f32 * page_size.div_ceil(2) as f32),
            ScrollBy::WrappedLine | ScrollBy::Column => by_lines(signed as f32),
        };
        self.set_scroll(top, self.scroll.left, viewport);
        if reveal_cursor {
            // `getViewRangeWithCursorPadding`, without `editor.cursorSurroundingLines`.
            let mut visible = self.completely_visible_lines(viewport);
            let padding = viewport.sticky_scroll_lines.min(visible.len() / 2);
            let padded = visible.start + padding..visible.end - padding.saturating_sub(1);
            if !padded.is_empty() {
                visible = padded;
            }
            let moved = self.move_into_view_if_outside(0, &visible);
            self.apply_moves(select, vec![moved]);
        }
    }

    /// `setCursorStates` with one entry per cursor that stays, `None` where it does not move.
    fn apply_moves(&mut self, select: bool, moves: Vec<Option<Moved>>) {
        let (mut selections, mut leftovers, mut heads, mut row_ends) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (index, moved) in moves.into_iter().enumerate() {
            let selection = self.selections[index];
            let (anchor_leftover, head_leftover) = self.leftover(index);
            let (selection, leftover, past, row_end) = match moved {
                Some(Moved { head, leftover, past, row_end }) => (selection.moved(head, select), (if select { anchor_leftover } else { leftover }, leftover), past, row_end),
                None => (selection, (anchor_leftover, head_leftover), self.head_past_injections(index), self.head_at_row_end(index)),
            };
            selections.push(selection);
            leftovers.push(leftover);
            heads.push((selection.head, past));
            if row_end {
                row_ends.push(selection.head);
            }
        }
        self.set_cursor_states(selections, leftovers);
        self.set_heads_past_injections(heads);
        self.set_row_ends(row_ends);
    }

    fn head_segment(&self, index: usize) -> Segment {
        self.segment(self.head_view_line(index))
    }

    /// `getLineLength` of a view line, the wrapped indent included.
    fn segment_length(&self, segment: Segment) -> usize {
        let document = self.document();
        let line = &document.lines[segment.line];
        segment.indent + utf16_column(line, segment.end) - utf16_column(line, segment.start)
    }

    /// The head `columns - 1` UTF-16 columns on, kept on its view line so that the step after it leaves the line at most
    /// by one (`MoveOperations.moveLeft`, `moveRight`).
    pub(super) fn shifted_head(&self, index: usize, right: bool, columns: usize) -> Position {
        let head = self.selections[index].head;
        if columns <= 1 {
            return head;
        }
        let segment = self.head_segment(index);
        let document = self.document();
        let line = &document.lines[head.line];
        let from = utf16_column(line, head.column);
        let column = if right {
            let end = if segment.last { segment.end } else { cursor::left(&document.lines, Position::new(head.line, segment.end)).column };
            let target = from + columns - 1;
            let column = char_column(line, target);
            // Inside a surrogate pair the step goes on from the pair's start.
            (column - usize::from(utf16_column(line, column) > target)).min(end).max(head.column)
        } else {
            let start = if segment.first { segment.start } else { cursor::right(&document.lines, Position::new(head.line, segment.start)).column };
            char_column(line, from.saturating_sub(columns - 1)).max(start).min(head.column)
        };
        Position::new(head.line, column)
    }

    /// The end of the selection a vertical move starts from: the head, or without `select` the selection's edge.
    fn vertical_start(&self, index: usize, down: bool, select: bool) -> Position {
        let selection = self.selections[index];
        match (select, down) {
            (true, _) => selection.head,
            (false, true) => selection.end(),
            (false, false) => selection.start(),
        }
    }

    /// `_moveDownByModelLines`, `_moveUpByModelLines`: wrapped lines count once and folded lines count.
    fn move_by_model_lines(&self, index: usize, down: bool, select: bool, count: i64) -> Moved {
        let from = self.vertical_start(index, down, select);
        let target = (from.line as i64).saturating_add(if down { count } else { count.saturating_neg() });
        let document = self.document();
        let to = usize::try_from(target).ok().filter(|line| *line < document.lines.len());
        let (_, leftover) = self.leftover(index);
        let (head, leftover) = cursor::vertical_over_injections(&document.lines, &[], &[], from, 0, leftover, target > 0, to, document.indentation.tab_size);
        Moved { leftover, ..Moved::at(head) }
    }

    /// `_moveDownByFoldedLines`, `_moveUpByFoldedLines`: a fold is one step, and the last line there is to go to is kept.
    fn move_by_folded_lines(&self, index: usize, down: bool, select: bool, count: i64) -> Option<Moved> {
        let from = self.vertical_start(index, down, select).line;
        let line_count = self.document().lines.len();
        let mut line = from;
        for _ in 0..count {
            let Some(next) = folding::shown_neighbour(line_count, self.folding.hidden(), line, down) else { break };
            line = next;
        }
        (line != from).then(|| self.move_by_model_lines(index, down, select, line.abs_diff(from) as i64))
    }

    /// `MoveOperations.moveToPrevBlankLine`, `moveToNextBlankLine` over view lines or model lines.
    fn blank_line(&self, index: usize, next: bool, by_view_lines: bool) -> Position {
        let document = self.document();
        if by_view_lines {
            // One model line's characters at a time: its view lines come one after the other.
            let mut blanks = (usize::MAX, Vec::new());
            let blank = |view_line| {
                let (line, start, end) = self.view_line_columns(view_line);
                if blanks.0 != line {
                    #[cfg(test)]
                    LINE_SCANS.set(LINE_SCANS.get() + 1);
                    blanks = (line, document.lines[line].chars().map(is_blank_char).collect());
                }
                blanks.1[start..end.unwrap_or(blanks.1.len())].iter().all(|blank| *blank)
            };
            let segment = self.segment(find_blank_line(self.head_view_line(index), self.view_line_count(), next, blank));
            return Position::new(segment.line, segment.start);
        }
        let blank = |line: usize| document.lines[line].chars().all(is_blank_char);
        Position::new(find_blank_line(self.selections[index].head.line, document.lines.len(), next, blank), 0)
    }

    /// `_moveToViewMinColumn`, `_moveToViewFirstNonWhitespaceColumn`, `_moveToViewCenterColumn` and
    /// `_moveToViewLastNonWhitespaceColumn`; a blank view line has no such character and gives its start.
    fn position_in_segment(&self, segment: Segment, to: MoveTo) -> Position {
        let document = self.document();
        let line = &document.lines[segment.line];
        let mut chars = line.chars().take(segment.end).enumerate().skip(segment.start).filter(|(_, c)| !is_blank_char(*c)).map(|(column, _)| column);
        let column = match to {
            MoveTo::WrappedLineFirstNonWhitespaceCharacter => chars.next(),
            MoveTo::WrappedLineLastNonWhitespaceCharacter => chars.last().map(|column| column + 1),
            MoveTo::WrappedLineColumnCenter => {
                let length = self.segment_length(segment) - segment.indent;
                Some(char_column(line, utf16_column(line, segment.start) + length.div_ceil(2)))
            }
            _ => None,
        };
        Position::new(segment.line, column.unwrap_or(segment.start))
    }

    /// `viewportMove` to the `value`th line that starts in the viewport from its top or bottom, or to the center one.
    fn viewport_position(&self, to: MoveTo, value: i64, viewport: Viewport) -> Position {
        let visible = self.completely_visible_lines(viewport);
        let (first, last) = (self.segment(visible.start), self.model_line(visible.end - 1) as i64);
        let first_start = first.line as i64 + i64::from(!first.first);
        let line = match to {
            MoveTo::ViewPortTop => last.min(first_start.saturating_add(value.saturating_sub(1))),
            MoveTo::ViewPortBottom => first_start.max(last.saturating_sub(value.saturating_sub(1))),
            _ => (first.line as i64 + last + 1) / 2,
        };
        let document = self.document();
        let line = line.clamp(0, document.lines.len() as i64 - 1) as usize;
        Position::new(line, document.lines[line].chars().position(|c| !is_blank_char(c)).unwrap_or(0))
    }

    /// `findPositionInViewportIfOutside`: upstream leaves out the last visible view line.
    fn move_into_view_if_outside(&self, index: usize, visible: &Range<usize>) -> Option<Moved> {
        let line = self.head_view_line(index);
        let last = visible.end.saturating_sub(2);
        let target = if line > last { last } else { line.max(visible.start) };
        if target == line {
            return None;
        }
        let (_, leftover) = self.leftover(index);
        let (head, leftover, row_end) = self.vertical_in_view(self.selections[index].head, self.head_at_row_end(index), leftover, target > line, target.abs_diff(line));
        Some(Moved { leftover, row_end, ..Moved::at(head) })
    }
}

fn is_blank_char(c: char) -> bool {
    c == ' ' || c == '\t'
}

#[cfg(test)]
thread_local! {
    /// The model lines a blank line search over view lines read.
    pub(super) static LINE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Past the blank lines at `line`, then to the next blank one or the edge.
fn find_blank_line(mut line: usize, line_count: usize, next: bool, mut blank: impl FnMut(usize) -> bool) -> usize {
    for leaving in [true, false] {
        while blank(line) == leaving
            && let Some(neighbour) = folding::shown_neighbour(line_count, &[], line, next)
        {
            line = neighbour;
        }
    }
    line
}

#[cfg(test)]
mod tests;
