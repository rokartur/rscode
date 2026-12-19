//! viewLine.ts RenderedViewLine. The editor addresses model characters, while a shaped piece
//! addresses UTF-8 bytes after tab expansion. Keep both coordinates so a hit never counts glyphs.

use std::ops::Range;
use std::rc::Rc;
use std::collections::HashMap;

use gpui::{HighlightStyle, LineGeometry, ShapedLine, px};

use super::injected_text::LineLayout;
use super::Position;

#[derive(Default)]
pub struct ViewLayouts {
    pub rows: HashMap<usize, Rc<LineLayout>>,
    pub version: u32,
    pub tab_size: usize,
    pub full_width: f32,
    pub two_cells: bool,
    pub advanced: bool,
    pub pending_reveal: Option<(u32, Vec<(Position, Position)>, bool, f32)>,
    pub affinity: Option<(Position, bool)>,
}

impl ViewLayouts {
    pub fn synchronize(&mut self, model: &super::TextModel) {
        let tab_size = model.document.indentation.tab_size;
        if self.tab_size != tab_size {
            self.rows.clear();
            self.tab_size = tab_size;
        }
        if self.version == model.version_id { return; }
        // Reuse an untouched neighbor after typing. Only the bounded visible set is
        // visited; reproject tabs, injected fragments and previews after edits.
        self.rows.retain(|&index, layout| {
            let Some(line) = model.document.lines.get(index) else { return false };
            let Some(shaped) = &layout.shaped else { return false };
            layout.injections.is_empty() && !line.as_bytes().contains(&b'\t') &&
                matches!(shaped.pieces.as_slice(), [piece] if piece.line.text.as_ref() == line.as_str())
        });
        self.affinity = None;
        self.version = model.version_id;
    }
}

#[derive(Debug)]
pub struct Piece {
    pub columns: Range<usize>,
    pub left: f32,
    pub line: ShapedLine,
    pub geometry: LineGeometry,
}

#[derive(Debug)]
pub struct ShapedText {
    pub bytes: Vec<usize>,
    pub pieces: Vec<Piece>,
    pub char_width: f32,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
    pub base: gpui::TextRun,
    pub size: f32,
    pub generation: usize,
    pub letter_spacing: f32,
    pub two_cells: bool,
    pub wraps: Vec<usize>,
}

impl ShapedText {
    pub fn caret(&self, column: usize, trailing: bool) -> f32 {
        let column = column.min(self.bytes.len() - 1);
        let index = self.pieces.partition_point(|p| p.columns.end < column || (!trailing && p.columns.end == column));
        let Some(piece) = self.pieces.get(index).or_else(|| self.pieces.last()) else { return 0. };
        let byte = self.bytes[column] - self.bytes[piece.columns.start];
        piece.left + f32::from(piece.geometry.caret(byte, trailing)) / self.char_width
    }

    // At an RTL boundary the logical caret may be inside the row. The wrap clip and the next
    // injected object still belong at the outside edge of the shaped piece.
    pub fn edge(&self, column: usize) -> f32 {
        if column == 0 {
            return 0.;
        }
        let i = self.pieces.partition_point(|p| p.columns.end < column);
        if let Some(p) = self.pieces.get(i).or_else(|| self.pieces.last())
            && column >= p.columns.end
        {
            return p.left + f32::from(p.line.width()) / self.char_width;
        }
        self.caret(column, false)
    }

    pub fn hit(&self, x: f32, hover: bool) -> (usize, bool) {
        let index = self.pieces.partition_point(|p| p.left + f32::from(p.line.width()) / self.char_width < x);
        let Some(piece) = self.pieces.get(index).or_else(|| self.pieces.last()) else { return (0, false) };
        let local = px((x - piece.left) * self.char_width);
        let (mut byte, trailing) = piece.geometry.hit_test(local);
        if hover && let Some(under) = piece.geometry.index_for_x(local) {
            byte = under;
        }
        let start = piece.columns.start;
        let end = piece.columns.end;
        let byte = self.bytes[start] + byte;
        let next = self.bytes[start..=end].partition_point(|&at| at < byte) + start;
        if next > start && next <= end && self.bytes[next] > byte {
            // All expanded spaces of a tab map to just two legal insertion points.
            let previous = next - 1;
            let left = self.caret(previous, false);
            let right = self.caret(next, true);
            return if hover || (x - left).abs() <= (x - right).abs() { (previous, false) } else { (next, true) };
        }
        (next.min(end), trailing)
    }
}
