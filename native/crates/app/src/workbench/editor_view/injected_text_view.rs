//! viewLineRenderer.ts with injected text: the line's text drawn in pieces between the injected texts, each piece at
//! its x from the line's `LineLayout`, and each injected text drawn by its owner in the gap left for it.

use std::ops::Range;

use gpui::{AnyElement, Context, HighlightStyle, prelude::*, px};

use super::{EditorMetrics, Workbench};
use crate::editor::injected_text::{InjectionOwner, LineLayout};
use crate::editor::{OpenEditor, push_drawn_char};

impl Workbench {
    // Measure only rows in use. Keep shaped fragments with their projection: the next frame
    // must not select with yesterday's font or paint a second shaping of the same string.
    pub(super) fn prepare_line(
        &self, editor: &OpenEditor, index: usize, text: &str, highlights: Vec<(Range<usize>, HighlightStyle)>,
        style: &super::font_info::EditorTextStyle, color: gpui::Rgba, window: &gpui::Window,
    ) -> std::rc::Rc<LineLayout> {
        use crate::editor::shaped::{Piece, ShapedText};
        let tab_size = editor.document().indentation.tab_size;
        let system = window.text_system();
        let generation = system.font_generation();
        let default = gpui::TextStyle {
            font_family: style.font.family.clone(), font_weight: style.font.weight, font_style: style.font.style,
            font_features: style.font.features.clone(), font_fallbacks: style.font.fallbacks.clone(), color: color.into(),
            ..Default::default()
        };
        let base = default.to_run(text.len());
        let injections = editor.injected_text_on(index);
        let wraps = editor.word_wrap.line_offsets(index);
        let cache = editor.layouts.borrow();
        if cache.version == editor.text_model().version_id && cache.tab_size == tab_size
            && let Some(cached) = cache.rows.get(&index)
            && let Some(previous) = &cached.shaped
            && previous.generation == generation && previous.size == style.size && previous.base == base
            && previous.char_width == style.char_width && previous.letter_spacing == style.letter_spacing
            && previous.two_cells == style.two_cells && previous.highlights == highlights && previous.wraps == wraps
            && injections.len() == cached.injections.len()
            && injections.iter().enumerate().all(|(i, injection)| {
                let (at, width, last) = cached.injections[i];
                at == injection.position.column && self.measured_injection(editor, injection, style, window).is_none_or(|advance| advance == (width, last))
            })
        {
            return cached.clone();
        }
        drop(cache);
        let mut layout = editor.unshaped_layout(index, Some(text.len()));
        let (rendered, bytes, runs) = drawn_line(highlights.clone(), text, &layout, tab_size);
        let mut cuts = Vec::with_capacity(injections.len() + wraps.len() + 1);
        for (i, injection) in injections.iter().enumerate() {
            if let Some((columns, last)) = self.measured_injection(editor, injection, style, window) {
                layout.set_injection_width(i, columns, last);
            }
            cuts.push(injection.position.column);
        }
        cuts.extend_from_slice(wraps);
        cuts.push(bytes.len() - 1);
        cuts.sort_unstable();
        cuts.dedup();
        let (mut pieces, mut left, mut start) = (Vec::with_capacity(cuts.len()), 0., 0);
        for end in cuts {
            if end <= start || end >= bytes.len() {
                continue;
            }
            let (first, last) = (bytes[start], bytes[end]);
            let mut styled = Vec::new();
            let mut cursor = first;
            let run_start = runs.partition_point(|(r, _)| r.end <= first);
            for (range, highlight) in runs[run_start..].iter().take_while(|(r, _)| r.start < last) {
                let from = range.start.max(first);
                let to = range.end.min(last);
                if cursor < from { styled.push(default.to_run(from - cursor)); }
                if from < to {
                    styled.push(default.clone().highlight(*highlight).to_run(to - from));
                }
                cursor = to;
            }
            if cursor < last { styled.push(default.to_run(last - cursor)); }
            let piece_text = &rendered[first..last];
            let (mut line, carets) = system.shape_line_with_carets(piece_text.to_owned().into(), px(style.size), &styled);
            let mut geometry = gpui::LineGeometry::with_carets(&line, piece_text, &carets);
            if style.letter_spacing != 0. || style.two_cells {
                let mut adjustments = Vec::new();
                let mut stops = geometry.stops().peekable();
                while let Some((byte, x, _)) = stops.next() {
                    let Some(&(next, _, right)) = stops.peek() else { break };
                    let grapheme = &piece_text[byte..next];
                    let width = f32::from((right - x).abs());
                    let mut chars = grapheme.chars();
                    let double = style.two_cells && right > x && chars.next().is_some_and(|c| crate::editor::minimap::is_full_width_character(c as u32)) && chars.next().is_none();
                    let extra = if double { style.char_width * 2. - width } else if width > 0. { style.letter_spacing.max(-width) } else { 0. };
                    if extra != 0. {
                        adjustments.push((byte, px(if double { extra * 0.5 } else { 0. }), px(extra)));
                    }
                }
                drop(stops);
                geometry.adjust_spacing(&mut line, &adjustments);
            }
            let width = f32::from(line.width()) / style.char_width;
            pieces.push(Piece { columns: start..end, left, line, geometry });
            left += width;
            start = end;
        }
        layout.shaped = Some(Box::new(ShapedText {
            bytes, pieces, char_width: style.char_width, highlights, base, size: style.size, generation,
            letter_spacing: style.letter_spacing, two_cells: style.two_cells, wraps: wraps.to_vec(),
        }));
        std::rc::Rc::new(layout)
    }
}

pub(super) fn painted_line(layout: std::rc::Rc<LineLayout>, height: f32, segment: crate::editor::word_wrap::Segment) -> impl gpui::IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let Some(shaped) = &layout.shaped else { return };
            let mut injections = layout.injections.iter().peekable();
            let mut injected = 0.;
            let first = shaped.pieces.partition_point(|p| p.columns.end <= segment.start);
            for piece in shaped.pieces[first..].iter().take_while(|p| p.columns.start < segment.end) {
                while let Some(&(_, width, _)) = injections.next_if(|&&(column, ..)| column <= piece.columns.start) {
                    injected += width;
                }
                let x = (piece.left + injected) * shaped.char_width;
                let origin = bounds.origin + gpui::point(px(x), px(0.));
                let _ = piece.line.paint_background(origin, px(height), gpui::TextAlign::Left, None, window, cx);
                let _ = piece.line.paint(origin, px(height), gpui::TextAlign::Left, None, window, cx);
            }
        },
    ).absolute().inset_0()
}

/// viewLineRenderer.ts `_renderLine`: the line with each tab expanded to the tab stop after the injected chars
/// before it, the byte each char starts at in it, and `runs` moved there from the bytes of `expand_tabs(text)`.
fn drawn_line(runs: Vec<(Range<usize>, HighlightStyle)>, text: &str, layout: &LineLayout, tab_size: usize) -> (String, Vec<usize>, Vec<(Range<usize>, HighlightStyle)>) {
    let (mut rendered, mut plain) = (String::new(), String::new());
    let (mut bytes, mut plain_bytes) = (vec![0], vec![0]);
    let mut plain_visible = 0;
    for (column, c) in text.chars().enumerate() {
        push_drawn_char(&mut rendered, c, layout.visible(column), tab_size);
        plain_visible += push_drawn_char(&mut plain, c, plain_visible, tab_size);
        bytes.push(rendered.len());
        plain_bytes.push(plain.len());
    }
    // A run edge inside a tab keeps its offset into the tab's spaces, as far as they reach.
    let moved = |plain_byte: usize| {
        let column = plain_bytes.partition_point(|&byte| byte <= plain_byte) - 1;
        let char_len = bytes.get(column + 1).map_or(0, |next| next - bytes[column]);
        bytes[column] + (plain_byte - plain_bytes[column]).min(char_len)
    };
    let runs = runs.into_iter().map(|(range, style)| (moved(range.start)..moved(range.end), style)).collect();
    (rendered, bytes, runs)
}

impl Workbench {
    /// Each injected text of model line `line`, drawn by its owner at its x.
    pub(super) fn injected_text_elements(&self, editor: &OpenEditor, line: usize, layout: &LineLayout, metrics: &EditorMetrics, style: &super::font_info::EditorTextStyle, window: &gpui::Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let injections = editor.injected_text_on(line);
        let hint_splits = editor.hint_splits(line);
        let mut elements = Vec::new();
        for (index, x) in layout.injection_x() {
            let Some(injection) = injections.get(index) else { break };
            if layout.shaped.as_ref().is_some_and(|s| injection.position.column >= s.bytes.len()) { break; }
            let left = x * metrics.char_width;
            let element = match injection.owner {
                InjectionOwner::InlayHint => {
                    let splits: Vec<usize> = hint_splits.iter().filter(|(split, _)| *split == index).map(|(_, char)| *char).collect();
                    self.inlay_hint_element(editor, injection.id, &splits, left, metrics.line_height, style, window, cx)
                }
                InjectionOwner::Color => self.color_decorator_element(editor, injection.id, left, metrics.line_height, cx),
                InjectionOwner::GhostText => self.ghost_text_element(editor, injection, left, metrics.line_height, style, window),
                InjectionOwner::DecorationContent => self.decoration_content_element(editor, injection, left, metrics.line_height, layout.injection_width(index) * metrics.char_width, style, window),
                InjectionOwner::InlineProgress => None,
                InjectionOwner::DebugInlineValue => Some(self.debug_inline_value_element(&injection.content, left, metrics.line_height)),
                InjectionOwner::StackFrameColumn => Some(self.stack_frame_column_element(injection.id == 1, left, metrics.line_height)),
                InjectionOwner::Coverage => Some(self.coverage_injection_element(&injection.content, left, metrics.line_height)),
                InjectionOwner::InlineBreakpoint => {
                    // The widget sits at the column before its decoration's (`getPosition`).
                    let anchor = injection.position.column.checked_sub(1).map(|column| layout.char_x(column) * metrics.char_width);
                    self.inline_breakpoint_element(editor, injection.id, anchor, metrics.line_height, cx)
                }
            };
            elements.extend(element);
        }
        elements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_after_injected_chars_draws_to_their_tab_stop() {
        // "a" + "xy" + "\tb": the tab takes one column where `expand_tabs` gives it three; `b` keeps its run.
        let layout = LineLayout::new("a\tb", 4, [(1, 2., "xy")]);
        let style = HighlightStyle::default();
        let (rendered, bytes, runs) = drawn_line(vec![(4..5, style)], "a\tb", &layout, 4);
        assert_eq!((rendered.as_str(), bytes, runs), ("a b", vec![0, 1, 2, 3], vec![(2..3, style)]));
    }
}
