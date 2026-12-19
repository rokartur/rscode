//! A shaped line can omit, repeat or reorder its source indices. Keep the
//! insertion points separately so painting, selection and hit testing use
//! the same positions (viewLine.ts RenderedViewLine, cosmic-text LayoutRun).

use super::LineLayout;
use crate::{Pixels, ShapedLine, px};
use std::{ops::Range, sync::Arc};
use unicode_bidi::{BidiClass, ParagraphBidiInfo, bidi_class};
use unicode_segmentation::UnicodeSegmentation;

/// The two edges of an extended grapheme in logical order. For RTL the
/// leading edge is on the right. The next byte offset is the next entry's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    byte: usize,
    leading: Pixels,
    trailing: Pixels,
}

/// Caret and selection geometry in a shaped line's unscaled coordinates.
/// All indices are UTF-8 byte offsets into the display text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineGeometry {
    len: usize,
    width: Pixels,
    // Leave these empty for uniform ASCII, and the permutation empty for LTR.
    cells: Vec<Cell>,
    visual: Vec<usize>,
}

impl LineGeometry {
    /// Use the glyph positions of the line that will be painted.
    pub fn new(layout: &LineLayout, text: &str) -> Self {
        Self::with_carets(layout, text, &[])
    }

    /// Refine glyph positions with native insertion points. Each entry
    /// contains a byte boundary, the beginning of the following grapheme
    /// and the end of the preceding one. Entries can be sparse, in byte order.
    pub fn with_carets(
        layout: &LineLayout,
        text: &str,
        native: &[(usize, Pixels, Pixels)],
    ) -> Self {
        let len = text.len();
        if len == 0 {
            return Self::default();
        }
        let width = layout.width.max(px(0.));
        let glyphs = || layout.runs.iter().flat_map(|run| &run.glyphs);
        if text.is_ascii() && native.is_empty() {
            // A proportional font can have the expected total width yet put
            // every interior caret in the wrong place.
            let step = width / len as f32;
            if glyphs()
                .map(|g| (g.index, g.position.x))
                .eq((0..len).map(|i| (i, step * i)))
            {
                return Self {
                    len,
                    width,
                    ..Self::default()
                };
            }
        }

        let levels = text
            .chars()
            .any(|c| {
                c >= '\u{590}'
                    && matches!(
                        bidi_class(c),
                        BidiClass::R
                            | BidiClass::AL
                            | BidiClass::RLE
                            | BidiClass::RLO
                            | BidiClass::RLI
                    )
            })
            .then(|| ParagraphBidiInfo::new(text, None).reordered_levels(0..len));
        let mut cells = Vec::with_capacity(layout.runs.iter().map(|r| r.glyphs.len()).sum());
        cells.extend(text.grapheme_indices(true).map(|(byte, _)| Cell {
            byte,
            leading: px(-1.),
            trailing: px(0.),
        }));

        // Merge in one pass for ascending indices, even over ligatures.
        // A reordering or repeated mark can jump back to an earlier cell.
        let mut current = 0;
        for glyph in glyphs() {
            if glyph.index < cells[current].byte {
                current = cells.partition_point(|c| c.byte <= glyph.index) - 1;
            } else {
                while current + 1 < cells.len() && cells[current + 1].byte <= glyph.index {
                    current += 1;
                }
            }
            let cell = &mut cells[current];
            if glyph.index < len && cell.leading < px(0.) {
                cell.leading = glyph.position.x.clamp(px(0.), width);
            }
        }
        if cells[0].leading < px(0.) {
            cells[0].leading = px(0.);
        }

        // A cluster ends at the next positioned cluster in visual order,
        // which can be in another fallback font or direction.
        let mut visual = Vec::new();
        if levels.is_some() {
            visual.extend(0..cells.len());
            visual.sort_unstable_by_key(|&i| (cells[i].leading, i));
        }
        let mut right = width;
        for i in (0..cells.len()).rev() {
            let cell = &mut cells[visual.get(i).copied().unwrap_or(i)];
            if cell.leading >= px(0.) {
                cell.trailing = right;
                cell.leading = cell.leading.min(right);
                right = cell.leading;
            }
        }

        // A single glyph can encode several editable graphemes. Only divide
        // that cluster's advance, excluding format controls the shaper omitted.
        let mut i = 0;
        while i < cells.len() {
            let mut end = i + 1;
            while end < cells.len() && cells[end].leading < px(0.) {
                end += 1;
            }
            let Cell {
                byte,
                mut leading,
                mut trailing,
            } = cells[i];
            if levels.as_ref().is_some_and(|l| l[byte].is_rtl()) {
                std::mem::swap(&mut leading, &mut trailing);
            }
            if end == i + 1 {
                cells[i].leading = leading;
                cells[i].trailing = trailing;
            } else {
                let visible = |cell: &Cell| {
                    !text[cell.byte..]
                        .starts_with(['\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}'])
                };
                let group = &mut cells[i..end];
                let count = group.iter().filter(|cell| visible(cell)).count().max(1);
                let mut used = 0;
                let mut edge = leading;
                for cell in group {
                    cell.leading = edge;
                    used += usize::from(visible(cell));
                    edge = if used == count {
                        trailing
                    } else {
                        leading + (trailing - leading) * (used as f32 / count as f32)
                    };
                    cell.trailing = edge;
                }
            }
            i = end;
        }

        // A backend may report the *whole* ligature for a position inside
        // it. Keep the interpolated stop if the reported edge would erase
        // one of the editable cells.
        let complete = native.len() == cells.len() + 1
            && native.iter().map(|edge| edge.0).eq(cells.iter().map(|c| c.byte).chain([len]));
        let mut i = 0;
        for &(byte, following, preceding) in native {
            while i < cells.len() && cells[i].byte < byte {
                i += 1;
            }
            if byte > len || cells.get(i).map_or(len, |cell| cell.byte) != byte {
                continue;
            }
            if !complete && following == preceding && i > 0 && i < cells.len() {
                let before = cells[i - 1];
                let after = cells[i];
                if before.trailing == after.leading
                    && before.leading != before.trailing
                    && after.leading != after.trailing
                    && !(before.leading.min(after.trailing) < following
                        && following < before.leading.max(after.trailing))
                {
                    continue;
                }
            }
            if let Some(next) = cells.get_mut(i)
                && following.0.is_finite()
                && (complete || next.leading == next.trailing || following != next.trailing)
            {
                next.leading = following;
            }
            if i > 0 && preceding.0.is_finite() {
                let prev = &mut cells[i - 1];
                if complete || prev.leading == prev.trailing || preceding != prev.leading {
                    prev.trailing = preceding;
                }
            }
        }
        if !visual.is_empty() {
            visual.sort_unstable_by_key(|&i| {
                let cell = cells[i];
                (
                    cell.leading.min(cell.trailing),
                    cell.leading.max(cell.trailing),
                    i,
                )
            });
        }
        Self {
            len,
            width,
            cells,
            visual,
        }
    }

    /// Whether neighboring logical ranges may be disjoint on screen.
    pub fn is_bidi(&self) -> bool {
        !self.visual.is_empty()
    }

    /// Legal insertion points in byte order. The two coordinates are the
    /// following and preceding sides, respectively, as in [Self::with_carets].
    pub fn stops(&self) -> impl ExactSizeIterator<Item = (usize, Pixels, Pixels)> + '_ {
        let count = if self.cells.is_empty() {
            self.len
        } else {
            self.cells.len()
        };
        (0..count + 1).map(move |index| {
            if self.cells.is_empty() {
                let x = if index == self.len {
                    self.width
                } else {
                    self.width / self.len as f32 * index
                };
                return (index, x, x);
            }
            if index == count {
                let x = self.cells[index - 1].trailing;
                return (self.len, x, x);
            }
            let cell = self.cells[index];
            let previous = if index == 0 {
                cell.leading
            } else {
                self.cells[index - 1].trailing
            };
            (cell.byte, cell.leading, previous)
        })
    }

    /// X at a byte boundary. A trailing caret stays with the previous
    /// grapheme when the adjacent characters have different directions.
    pub fn caret(&self, index: usize, trailing: bool) -> Pixels {
        if self.cells.is_empty() {
            return if index >= self.len {
                self.width
            } else {
                self.width / self.len as f32 * index
            };
        }
        if index >= self.len {
            return self.cells[self.cells.len() - 1].trailing;
        }
        if trailing && index > 0 {
            self.cells[self.cells.partition_point(|cell| cell.byte < index) - 1].trailing
        } else {
            self.cells[self.cells.partition_point(|cell| cell.byte <= index) - 1].leading
        }
    }

    // Only visual order is monotonic in x. For coincident edges, bias
    // towards the left when finding a caret and the right for a hover.
    fn cell_at(&self, x: Pixels, hover: bool) -> usize {
        let before = |cell: &Cell| {
            let right = cell.leading.max(cell.trailing);
            if hover { right <= x } else { right < x }
        };
        if self.visual.is_empty() {
            self.cells.partition_point(before).min(self.cells.len() - 1)
        } else {
            self.visual[self
                .visual
                .partition_point(|&i| before(&self.cells[i]))
                .min(self.visual.len() - 1)]
        }
    }

    /// Start of the grapheme under x. Outside the line there is no hover target.
    pub fn index_for_x(&self, x: Pixels) -> Option<usize> {
        if x < px(0.) || x >= self.width || self.len == 0 {
            return None;
        }
        if self.cells.is_empty() {
            return Some(((x / (self.width / self.len as f32)) as usize).min(self.len - 1));
        }
        Some(self.cells[self.cell_at(x, true)].byte)
    }

    /// Nearest byte boundary, and whether this is the preceding grapheme's end.
    pub fn hit_test(&self, x: Pixels) -> (usize, bool) {
        if self.cells.is_empty() {
            if self.len == 0 || self.width == px(0.) {
                return (0, false);
            }
            let cell = self.width / self.len as f32;
            let index = ((x / cell) as usize).min(self.len - 1);
            return if x > cell * index + cell * 0.5 {
                (index + 1, true)
            } else {
                (index, false)
            };
        }
        let i = self.cell_at(x, false);
        let cell = self.cells[i];
        if (cell.leading - x).abs() <= (cell.trailing - x).abs() {
            (cell.byte, false)
        } else {
            (
                self.cells.get(i + 1).map_or(self.len, |next| next.byte),
                true,
            )
        }
    }

    /// Nearest legal byte boundary, including the second half of the last grapheme.
    pub fn closest_index(&self, x: Pixels) -> usize {
        self.hit_test(x).0
    }

    /// The visual spans occupied by the graphemes intersecting a byte range.
    pub fn ranges(&self, range: Range<usize>) -> Vec<Range<Pixels>> {
        if range.is_empty() || range.start >= self.len {
            return Vec::new();
        }
        if self.visual.is_empty() {
            let span = self.caret(range.start, false)..self.caret(range.end, true);
            return if span.is_empty() {
                Vec::new()
            } else {
                vec![span]
            };
        }
        let mut spans: Vec<Range<Pixels>> = Vec::new();
        for &i in &self.visual {
            let cell = self.cells[i];
            if cell.byte >= range.end
                || self.cells.get(i + 1).is_some_and(|c| c.byte <= range.start)
            {
                continue;
            }
            let left = cell.leading.min(cell.trailing);
            let right = cell.leading.max(cell.trailing);
            if left == right {
                continue;
            }
            if let Some(last) = spans.last_mut()
                && last.end >= left
            {
                last.end = last.end.max(right);
            } else {
                spans.push(left..right);
            }
        }
        spans
    }

    /// Apply (grapheme byte, ink offset, extra advance) entries, sorted by
    /// byte. Centering moves only the ink. The advance moves the following
    /// graphemes, including all glyphs of each combining sequence together.
    pub fn adjust_spacing(
        &mut self,
        line: &mut ShapedLine,
        adjustments: &[(usize, Pixels, Pixels)],
    ) {
        if self.len == 0 || adjustments.is_empty() {
            return;
        }
        if self.cells.is_empty() {
            let step = self.width / self.len as f32;
            self.cells.extend((0..self.len).map(|byte| Cell {
                byte,
                leading: step * byte,
                trailing: step * (byte + 1),
            }));
        }
        let mut shifts = vec![px(0.); self.cells.len()];
        let mut delta = px(0.);
        let mut adjustment = 0;
        for i in 0..self.cells.len() {
            let i = self.visual.get(i).copied().unwrap_or(i);
            let cell = &mut self.cells[i];
            if self.visual.is_empty() {
                while adjustment < adjustments.len() && adjustments[adjustment].0 < cell.byte {
                    adjustment += 1;
                }
            } else {
                adjustment = adjustments.partition_point(|&(b, ..)| b < cell.byte);
            }
            let (ink, extra) = match adjustments.get(adjustment) {
                Some(&(b, ink, extra)) if b == cell.byte => (ink, extra),
                _ => (px(0.), px(0.)),
            };
            shifts[i] = delta + ink;
            let after = delta + extra.max(-(cell.leading - cell.trailing).abs());
            let (start, end) = if cell.leading <= cell.trailing {
                (delta, after)
            } else {
                (after, delta)
            };
            cell.leading += start;
            cell.trailing += end;
            delta = after;
        }

        // The source layout can still be in the shape cache or used by a
        // different view with another letter spacing.
        let layout = Arc::make_mut(&mut line.layout);
        let mut i = 0;
        for glyph in layout
            .runs
            .iter_mut()
            .flat_map(|run| &mut run.glyphs.glyphs)
        {
            if glyph.index < self.cells[i].byte {
                i = self.cells.partition_point(|c| c.byte <= glyph.index) - 1;
            } else {
                while i + 1 < self.cells.len() && self.cells[i + 1].byte <= glyph.index {
                    i += 1;
                }
            }
            glyph.position.x += shifts[i];
        }
        self.width += delta;
        layout.width = self.width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontId, GlyphId, ShapedGlyph, ShapedRun, point};

    fn shaped(text: &str, width: f32, glyphs: &[(usize, f32)]) -> ShapedLine {
        ShapedLine {
            layout: Arc::new(LineLayout {
                width: px(width),
                len: text.len(),
                runs: vec![ShapedRun {
                    font_id: FontId(0),
                    glyphs: glyphs
                        .iter()
                        .map(|&(index, x)| ShapedGlyph {
                            id: GlyphId(0),
                            index,
                            position: point(px(x), px(0.)),
                            is_emoji: false,
                        })
                        .collect(),
                }],
                ..Default::default()
            }),
            text: text.to_owned().into(),
            ..Default::default()
        }
    }

    #[test]
    fn actual_stops_even_when_the_total_matches_a_grid() {
        for (text, width, positions) in [
            ("Wi", 16., vec![(0, 0.), (1, 12.)]),
            ("ab", 16., vec![(0, 0.), (1, 8.)]),
            (
                "A中ｍ文B",
                59.8,
                vec![(0, 0.), (1, 7.8), (4, 23.4), (7, 36.4), (10, 52.)],
            ),
        ] {
            let line = shaped(text, width, &positions);
            let map = LineGeometry::new(&line, text);
            assert_eq!(map.cells.is_empty(), text == "ab");
            let expected: Vec<_> = positions
                .into_iter()
                .chain([(text.len(), width)])
                .map(|(i, x)| (i, px(x), px(x)))
                .collect();
            assert_eq!(map.stops().collect::<Vec<_>>(), expected);
            for &(index, x, _) in &expected {
                assert_eq!(map.caret(index, false), x);
                assert_eq!(map.closest_index(x), index);
            }
            assert_eq!(map.index_for_x(px(width)), None);
        }
    }

    #[test]
    fn combining_sequences_and_ligatures_have_different_stops() {
        let text = "e\u{301}👩‍💻fi";
        let fi = text.len() - 2;
        let line = shaped(text, 41., &[(0, 0.), (1, 3.), (3, 8.), (fi, 25.)]);
        let fallback = LineGeometry::new(&line, text);
        assert_eq!(
            fallback.stops().map(|s| s.0).collect::<Vec<_>>(),
            [0, 3, fi, fi + 1, text.len()]
        );
        assert_eq!(fallback.caret(fi + 1, true), px(33.));
        assert_eq!(fallback.closest_index(px(6.)), 3);
        assert_eq!(fallback.closest_index(px(20.)), fi);
        assert_eq!(fallback.ranges(1..3), [px(0.)..px(8.)]);
        let native = LineGeometry::with_carets(&line, text, &[(fi + 1, px(35.), px(35.))]);
        assert_eq!(native.ranges(fi..fi + 1), [px(25.)..px(35.)]);
        assert_eq!(native.closest_index(px(37.)), fi + 1);
        let collapsed = LineGeometry::with_carets(&line, text, &[(fi + 1, px(25.), px(25.))]);
        assert_eq!(collapsed, fallback);
    }

    #[test]
    fn a_logical_selection_can_have_two_visual_spans() {
        let text = "aאבb";
        let line = shaped(text, 40., &[(0, 0.), (3, 10.), (1, 20.), (5, 30.)]);
        let map = LineGeometry::new(&line, text);
        assert!(map.is_bidi());
        assert_eq!(map.caret(1, true), px(10.));
        assert_eq!(map.caret(1, false), px(30.));
        assert_eq!(map.hit_test(px(29.)), (1, false));
        assert_eq!(map.hit_test(px(9.)), (1, true));
        assert_eq!(map.index_for_x(px(10.)), Some(3));
        assert_eq!(map.ranges(0..3), [px(0.)..px(10.), px(20.)..px(30.)]);
        assert_eq!(map.ranges(1..5), [px(10.)..px(30.)]);
        assert_eq!(map.ranges(0..6), [px(0.)..px(40.)]);
    }

    #[test]
    fn spacing_preserves_ink_offsets_and_the_cached_layout() {
        let text = "aאבe\u{301}";
        let mut line = shaped(
            text,
            40.,
            &[(0, 0.), (3, 10.), (1, 20.), (5, 30.), (6, 33.)],
        );
        let original = line.clone();
        let mut map = LineGeometry::new(&line, text);
        map.adjust_spacing(&mut line, &[(3, px(1.), px(2.)), (5, px(2.), px(4.))]);
        assert_eq!(line.width, px(46.));
        assert_eq!(map.ranges(3..5), [px(10.)..px(22.)]);
        assert_eq!(map.caret(1, false), px(32.));
        assert_eq!(
            line.runs[0]
                .glyphs
                .iter()
                .map(|g| g.position.x)
                .collect::<Vec<_>>(),
            [px(0.), px(11.), px(22.), px(34.), px(37.)]
        );
        assert_eq!(original.width, px(40.));
        assert_eq!(original.runs[0].glyphs[1].position.x, px(10.));
    }
}
