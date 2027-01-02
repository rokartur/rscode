//! View zones: whitespace the view inserts below a model line, as viewZones.ts and linesLayout.ts lay them out for
//! one line height. A zone widget (zoneWidget.ts) draws over the whitespace of its zone.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::{Deref, DerefMut, Range};
use std::rc::Rc;

use super::word_wrap::ViewStarts;
use super::{OpenEditor, Position, Viewport, end_of, folding::tracked};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewZone {
    pub id: u32,
    /// The model position the zone follows (`afterLineNumber`, `afterColumn`): the zone sits below its view line; `None`
    /// is `afterLineNumber` 0, above the first line. `zone_after` is a position without `afterColumn`.
    pub anchor: Option<Position>,
    pub height: f32,
    /// renderLines.ts `maxCharsPerLine` including the extra columns, converted to pixels in `scroll_width`.
    min_columns: f32,
    /// The zone sits above its anchor's line instead (`afterLineNumber` of the line before, 0 above the first).
    pub before: bool,
    /// `ordinal: 0`: the zone goes before the zones of the default ordinal after the same line.
    pub first: bool,
}

/// The anchor of a zone below all view lines of 1-based `line` (`afterLineNumber` without `afterColumn`), 0 above the first.
pub fn zone_after(line: usize) -> Option<Position> {
    // Past every column: `position_view_line` takes the last view line.
    line.checked_sub(1).map(|line| Position::new(line, u32::MAX as usize))
}

/// The height of the zones up to a line, for many lines: the zones, as (line, height), are summed once.
pub struct ZoneHeights(Vec<(usize, f32)>);

impl ZoneHeights {
    pub fn new(mut zones: Vec<(usize, f32)>) -> ZoneHeights {
        zones.sort_by_key(|zone| zone.0);
        let mut sum = 0.;
        for (_, height) in &mut zones {
            sum += *height;
            *height = sum;
        }
        ZoneHeights(zones)
    }

    pub fn up_to(&self, line: usize) -> f32 {
        self.0.partition_point(|zone| zone.0 <= line).checked_sub(1).map_or(0., |last| self.0[last].1)
    }
}

/// An editor's view zones in the order they were added. Any change to them forgets where they lie.
#[derive(Default)]
pub struct ViewZones {
    zones: Vec<ViewZone>,
    placed: RefCell<Option<(PlacedFor, Rc<PlacedZones>)>>,
}

impl Deref for ViewZones {
    type Target = Vec<ViewZone>;

    fn deref(&self) -> &Vec<ViewZone> {
        &self.zones
    }
}

impl DerefMut for ViewZones {
    fn deref_mut(&mut self) -> &mut Vec<ViewZone> {
        self.placed.take();
        &mut self.zones
    }
}

/// What the view lines of the zones depend on: the line count, the hidden lines and the wrapping.
struct PlacedFor {
    lines: usize,
    hidden: Vec<Range<usize>>,
    starts: Option<Rc<ViewStarts>>,
}

/// The shown zones in the order linesLayout.ts sorts them. Every drawn line asks for its top, so they are placed once
/// for all: a wrapped diff can have a fill at each of its lines.
struct PlacedZones {
    /// The view lines above each, its height and its id.
    zones: Vec<(usize, f32, u32)>,
    heights: ZoneHeights,
}

impl PlacedZones {
    /// The heights of the zones before the one at `index`.
    fn before(&self, index: usize) -> f32 {
        index.checked_sub(1).map_or(0., |last| self.heights.0[last].1)
    }

    /// Where the zone at `index` starts below `viewport.top_whitespace`.
    fn top(&self, index: usize, line_height: f32) -> f32 {
        self.zones[index].0 as f32 * line_height + self.before(index)
    }

    /// The first zone that ends below `offset`, which counts as `top` does.
    fn ending_below(&self, offset: f32, line_height: f32) -> usize {
        let (mut first, mut end) = (0, self.zones.len());
        while first < end {
            let middle = (first + end) / 2;
            if self.top(middle, line_height) + self.zones[middle].1 <= offset {
                first = middle + 1;
            } else {
                end = middle;
            }
        }
        first
    }
}

impl OpenEditor {
    pub fn add_view_zone(&mut self, anchor: Option<Position>, height: f32) -> u32 {
        let id = self.view_zones.iter().map(|zone| zone.id + 1).max().unwrap_or(1);
        self.view_zones.push(ViewZone { id, anchor, height, min_columns: 0., before: false, first: false });
        id
    }

    /// A zone of `ordinal: 0`, after the other such zones and before the rest.
    pub fn add_view_zone_first(&mut self, anchor: Option<Position>, height: f32) -> u32 {
        let id = self.view_zones.iter().map(|zone| zone.id + 1).max().unwrap_or(1);
        let index = self.view_zones.iter().position(|zone| !zone.first).unwrap_or(self.view_zones.len());
        self.view_zones.insert(index, ViewZone { id, anchor, height, min_columns: 0., before: false, first: true });
        id
    }

    /// A zone whose content is `min_columns` typical halfwidth characters wide.
    pub fn add_wide_view_zone(&mut self, anchor: Option<Position>, height: f32, min_columns: f32) -> u32 {
        let id = self.add_view_zone(anchor, height);
        self.view_zones.last_mut().expect("just added").min_columns = min_columns;
        self.max_zone_columns = self.max_zone_columns.max(min_columns);
        id
    }

    /// `add_wide_view_zone` for many zones, (anchor, height, columns), which looks for a free id once. Returns their ids.
    pub fn add_view_zones(&mut self, zones: impl Iterator<Item = (Option<Position>, f32, f32)>) -> Range<u32> {
        let first = self.view_zones.iter().map(|zone| zone.id + 1).max().unwrap_or(1);
        let mut next = first;
        for (anchor, height, min_columns) in zones {
            self.view_zones.push(ViewZone { id: next, anchor, height, min_columns, before: false, first: false });
            self.max_zone_columns = self.max_zone_columns.max(min_columns);
            next += 1;
        }
        first..next
    }

    /// A zone above model line `line`, which follows the line's start.
    pub fn add_view_zone_before(&mut self, line: usize, height: f32) -> u32 {
        let id = self.add_view_zone(Some(Position::new(line, 0)), height);
        self.view_zones.last_mut().expect("just added").before = true;
        id
    }

    pub fn remove_view_zone(&mut self, id: u32) {
        self.retain_view_zones(|zone| zone.id != id);
    }

    pub fn remove_view_zones(&mut self, ids: impl Iterator<Item = u32>) {
        let ids: HashSet<u32> = ids.collect();
        self.retain_view_zones(|zone| !ids.contains(&zone.id));
    }

    fn retain_view_zones(&mut self, keep: impl Fn(&ViewZone) -> bool) {
        let mut widest = 0_f32;
        self.view_zones.retain(|zone| {
            if !keep(zone) {
                return false;
            }
            widest = widest.max(zone.min_columns);
            true
        });
        self.max_zone_columns = widest;
    }

    /// The zones as (1-based model line they follow, 0 above the first line, height): `getWhitespaces` in model lines.
    pub fn view_zones_after_lines(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.view_zones.iter().map(|zone| (zone.anchor.map_or(0, |anchor| anchor.line + usize::from(!zone.before)), zone.height))
    }

    pub fn view_zone(&self, id: u32) -> Option<&ViewZone> {
        self.view_zones.iter().find(|zone| zone.id == id)
    }

    /// viewZones.ts `_computeWhitespaceProps`: the view lines above the zone; a zone in a folded range is not shown
    /// (`showInHiddenAreas` false), `None`.
    fn zone_view_position(&self, zone: &ViewZone) -> Option<usize> {
        let Some(anchor) = zone.anchor else { return Some(0) };
        let view_line = self.view_line(anchor.line);
        (self.model_line(view_line) == anchor.line).then(|| if zone.before { view_line } else { self.position_view_line(anchor, false) + 1 })
    }

    /// The shown zones, `None` without any.
    fn placed_zones(&self) -> Option<Rc<PlacedZones>> {
        if self.view_zones.is_empty() {
            return None;
        }
        let lines = self.document().lines.len();
        let (hidden, starts) = (self.folding.hidden(), self.wraps().then(|| self.view_starts()));
        if let Some((placed_for, placed)) = &*self.view_zones.placed.borrow()
            && placed_for.lines == lines
            && placed_for.hidden == hidden
            && placed_for.starts.as_ref().map(Rc::as_ptr) == starts.as_ref().map(Rc::as_ptr)
        {
            return Some(placed.clone());
        }
        let mut zones: Vec<(usize, f32, u32)> = self.view_zones.iter().filter_map(|zone| Some((self.zone_view_position(zone)?, zone.height, zone.id))).collect();
        zones.sort_by_key(|zone| zone.0);
        let heights = ZoneHeights::new(zones.iter().map(|zone| (zone.0, zone.1)).collect());
        let placed = Rc::new(PlacedZones { zones, heights });
        *self.view_zones.placed.borrow_mut() = Some((PlacedFor { lines, hidden: hidden.to_vec(), starts }, placed.clone()));
        Some(placed)
    }

    /// `getVerticalOffsetForLineNumber`: the whitespace above, the lines before and the zones before
    /// (`getWhitespaceAccumulatedHeightBeforeLineNumber` for a 0-based view line).
    pub fn line_top(&self, view_line: usize, viewport: Viewport) -> f32 {
        viewport.line_top(view_line) + self.placed_zones().map_or(0., |placed| placed.heights.up_to(view_line))
    }

    /// `line_top` for many lines.
    pub fn line_tops(&self, viewport: Viewport) -> impl Fn(usize) -> f32 + use<> {
        let placed = self.placed_zones();
        move |view_line| viewport.line_top(view_line) + placed.as_ref().map_or(0., |placed| placed.heights.up_to(view_line))
    }

    /// The top of a zone's whitespace (`getVerticalOffsetForWhitespaceIndex`), `None` while it is folded away.
    pub fn view_zone_top(&self, id: u32, viewport: Viewport) -> Option<f32> {
        let placed = self.placed_zones()?;
        let index = placed.zones.iter().position(|zone| zone.2 == id)?;
        Some(viewport.top_whitespace + placed.top(index, viewport.line_height))
    }

    /// `getLineNumberAtOrAfterVerticalOffset` as a 0-based view line, not clamped to the line count: an offset in
    /// a zone is the line after it.
    pub fn view_line_at(&self, offset: f32, viewport: Viewport) -> usize {
        let offset = (offset - viewport.top_whitespace).max(0.);
        let Some(placed) = self.placed_zones() else { return (offset / viewport.line_height).floor() as usize };
        let index = placed.ending_below(offset, viewport.line_height);
        match placed.zones.get(index) {
            Some(zone) if offset >= placed.top(index, viewport.line_height) => zone.0,
            _ => ((offset - placed.before(index)) / viewport.line_height).floor() as usize,
        }
    }

    /// linesLayout.ts `getWhitespaceViewportData`: the height of the zones wholly above the viewport and
    /// the zones that intersect it. Either edge can be inside a zone, even when neither adjacent line shows.
    pub fn visible_zones(&self, viewport: Viewport) -> (f32, Vec<(usize, f32, u32)>) {
        let Some(placed) = self.placed_zones() else { return (0., Vec::new()) };
        let top = self.scroll.top - viewport.top_whitespace;
        let first = placed.ending_below(top, viewport.line_height);
        let shown = (first..placed.zones.len()).take_while(|&index| placed.top(index, viewport.line_height) < top + viewport.height);
        (placed.before(first), shown.map(|index| placed.zones[index]).collect())
    }

    /// A zone follows its anchor like a decoration with `NeverGrowsWhenTypingAtEdges`.
    pub(super) fn track_view_zones(&mut self, start: Position, end: Position, text: &str) {
        let new_end = end_of(start, text);
        for zone in self.view_zones.iter_mut() {
            zone.anchor = zone.anchor.map(|anchor| tracked(anchor, start, end, new_end, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::LINE_HEIGHT;
    use crate::editor::edit::tests::editor;

    const VIEWPORT: Viewport = Viewport { width: 400., height: 360., char_width: 7.2, line_height: LINE_HEIGHT, sticky_scroll_lines: 0, surrounding_lines: (0, false), top_whitespace: 0., stop_rendering_line_after: None, vertical_scrollbar_width: 14., horizontal_scrollbar_height: 12., scroll_beyond_last_line: true };

    #[test]
    fn a_zone_pushes_the_lines_below_it_down() {
        let mut editor = editor("a\nb\nc\nd", "\n");
        let id = editor.add_view_zone(Some(Position::new(1, 0)), 50.);
        assert_eq!(editor.line_top(1, VIEWPORT), LINE_HEIGHT);
        assert_eq!(editor.line_top(2, VIEWPORT), 2. * LINE_HEIGHT + 50.);
        assert_eq!(editor.view_zone_top(id, VIEWPORT), Some(2. * LINE_HEIGHT));
        assert_eq!(editor.view_line_at(2. * LINE_HEIGHT + 10., VIEWPORT), 2);
        assert_eq!(editor.view_line_at(2. * LINE_HEIGHT + 50. + LINE_HEIGHT + 1., VIEWPORT), 3);
        assert_eq!(editor.view_line_at(LINE_HEIGHT + 1., VIEWPORT), 1);
        assert_eq!(editor.visible_zones(VIEWPORT), (0., vec![(2, 50., id)]));
        editor.scroll.top = 2. * LINE_HEIGHT + 50.;
        assert_eq!(editor.visible_zones(VIEWPORT), (50., vec![]));
    }

    #[test]
    fn a_zone_above_the_first_line_comes_before_it() {
        let mut editor = editor("a\nb", "\n");
        let id = editor.add_view_zone(None, 50.);
        assert_eq!(editor.line_top(0, VIEWPORT), 50.);
        assert_eq!(editor.view_zone_top(id, VIEWPORT), Some(0.));
        assert_eq!(editor.view_line_at(10., VIEWPORT), 0);
        assert_eq!(editor.visible_zones(VIEWPORT), (0., vec![(0, 50., id)]));
        editor.scroll.top = 50.;
        assert_eq!(editor.visible_zones(VIEWPORT), (50., vec![]));
    }

    #[test]
    fn a_tall_zone_survives_both_viewport_edges_between_two_lines() {
        let mut editor = editor("head\ntail", "\n");
        let anchor = Some(Position::new(0, 0));
        let first = editor.add_view_zone(anchor, 20.);
        let height = 4096. * LINE_HEIGHT;
        let tall = editor.add_view_zone(anchor, height);
        let last = editor.add_view_zone(anchor, 30.);
        assert_eq!(editor.visible_lines(VIEWPORT), 0..1);
        assert_eq!(editor.visible_zones(VIEWPORT), (0., vec![(1, 20., first), (1, height, tall)]));
        editor.scroll.top = 2000. * LINE_HEIGHT;
        assert_eq!(editor.visible_lines(VIEWPORT), 1..2);
        assert_eq!(editor.visible_zones(VIEWPORT), (20., vec![(1, height, tall)]));
        editor.scroll.top = LINE_HEIGHT + 20. + height;
        assert_eq!(editor.visible_zones(VIEWPORT), (20. + height, vec![(1, 30., last)]));
    }

    #[test]
    fn a_zone_before_the_first_line_pushes_every_line_down() {
        let mut editor = editor("a\nb", "\n");
        let id = editor.add_view_zone_before(0, 20.);
        assert_eq!(editor.view_zone_top(id, VIEWPORT), Some(0.));
        assert_eq!(editor.line_top(0, VIEWPORT), 20.);
        let below = editor.add_view_zone_before(1, 10.);
        assert_eq!(editor.view_zone_top(below, VIEWPORT), Some(20. + LINE_HEIGHT));
        assert_eq!(editor.line_top(1, VIEWPORT), 30. + LINE_HEIGHT);
    }

    #[test]
    fn many_lines_have_the_tops_each_has_alone() {
        let mut editor = editor("a\nb\nc\nd\ne", "\n");
        let ids: Vec<u32> = [(3, 7.), (1, 50.), (1, 5.), (4, 9.)].map(|(line, height)| editor.add_view_zone(Some(Position::new(line, 0)), height)).to_vec();
        editor.add_view_zone(None, 20.);
        let alone = |editor: &OpenEditor| (0..6).map(|line| editor.line_top(line, VIEWPORT)).collect::<Vec<_>>();
        let together = |editor: &OpenEditor| (0..6).map(editor.line_tops(VIEWPORT)).collect::<Vec<_>>();
        assert_eq!(together(&editor), alone(&editor));
        editor.remove_view_zones(ids.into_iter().take(3));
        assert_eq!(together(&editor), alone(&editor));
        assert_eq!(editor.view_zones.iter().map(|zone| zone.height).collect::<Vec<_>>(), [9., 20.]);
    }

    #[test]
    fn a_zone_follows_its_line_through_edits() {
        let mut editor = editor("a\nb\nc", "\n");
        let id = editor.add_view_zone(Some(Position::new(1, 0)), 50.);
        editor.track_view_zones(Position::new(0, 0), Position::new(0, 0), "x\ny\n");
        assert_eq!(editor.view_zone(id).unwrap().anchor, Some(Position::new(3, 0)));
        editor.remove_view_zone(id);
        assert!(editor.view_zone(id).is_none());
    }
}
