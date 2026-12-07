//! The extension decorations of a text editor (`createTextEditorDecorationType` and `setDecorations`), drawn as
//! decorationRenderOptions.ts turns them into CSS: background, outline and border boxes per line (the whole line with
//! `isWholeLine`), text color, font style, text decoration and opacity over the range, the `before` and `after`
//! content as injected text in their own box, the `hoverMessage` in the content hover, and overview ruler marks.

use std::borrow::Cow;
use std::ops::Range;

use gpui::{AnyElement, Div, FontStyle, FontWeight, HighlightStyle, Rgba, StrikethroughStyle, UnderlineStyle, div, prelude::*, px};
use serde_json::json;

use super::Workbench;
use super::css_color::css_color;
use crate::editor::decoration_types::{ContentStyle, CssLength, DecorationColor, DecorationStyle, Stroke, TextDecoration, css_tokens};
use crate::editor::injected_text::{InjectedText, InjectionOwner, LineLayout, WrapWidth};
use crate::editor::{OpenEditor, Position, expand_tabs};
use crate::workbench::content_hover::{Anchor, Part, PartContent, Participant};
use crate::workbench::inlay_hints::EDITOR_CHAR_EM;

impl Workbench {
    /// The style of one decoration's type for the theme's kind: a registered type's is read when it registers.
    fn decoration_style(&self, decoration: &TextDecoration) -> Option<Cow<'_, DecorationStyle>> {
        let dark = !self.theme.kind.is_light();
        let options = match decoration.key.as_str() {
            // referencesWidget.css `.reference-decoration` and the hierarchy peeks' alike, their previews' own decoration types.
            super::super::references_peek::REFERENCE_DECORATION | super::super::hierarchy_peek::HIERARCHY_DECORATION => {
                json!({ "backgroundColor": { "id": "peekViewEditor.matchHighlightBackground" }, "border": "2px solid", "borderColor": { "id": "peekViewEditor.matchHighlightBorder" } })
            }
            // findWidget.ts theming: `.findMatch` and `.findMatchInline`.
            super::super::output_view::FILTER_MATCH_DECORATION => {
                let find_border = if self.theme.kind.is_high_contrast() { "1px dotted" } else { "1px solid" };
                json!({ "backgroundColor": { "id": "editor.findMatchHighlightBackground" }, "border": find_border, "borderColor": { "id": "editor.findMatchHighlightBorder" }, "color": { "id": "editor.findMatchHighlightForeground" }, "overviewRulerColor": { "id": "editorOverviewRuler.findMatchForeground" }, "overviewRulerLane": 2 })
            }
            key if key.starts_with(super::super::testing_message_colorizer::PREFIX) => super::super::testing_message_colorizer::decoration_options(key),
            key => return self.editors.decoration_types.get(key).map(|decoration_type| Cow::Borrowed(decoration_type.style(dark))),
        };
        Some(Cow::Owned(DecorationStyle::from_options(&options, dark)))
    }

    /// The `before` (`side` 0) or `after` (1) of a decoration: its type's declarations with its own `renderOptions`
    /// after them. Without a `content` (or a `width`) the pseudo element is not drawn.
    fn decoration_content_style(&self, decoration: &TextDecoration, side: usize) -> Option<ContentStyle> {
        let style = self.decoration_style(decoration)?;
        let own = decoration.render_options.as_ref().and_then(|options| options.attachment(!self.theme.kind.is_light(), side));
        let base = if side == 0 { style.before.as_ref() } else { style.after.as_ref() };
        if base.is_none() && own.is_none() {
            return None;
        }
        let content = ContentStyle::resolve(base.into_iter().chain(own).flat_map(|attachment| &attachment.declarations));
        (!content.content_text.is_empty() || content.width.is_some()).then_some(content)
    }

    fn text_decoration_color(&self, color: &Option<DecorationColor>) -> Option<Rgba> {
        match color.as_ref()? {
            DecorationColor::Theme(id) => self.theme.color(id),
            DecorationColor::Css(css) => self.css_value_color(css),
        }
    }

    /// A CSS color, or `var(--vscode-<id>, <fallback>)`: colorRegistry.ts `asCssVariableName` writes a theme color's
    /// `.` as `-`.
    fn css_value_color(&self, css: &str) -> Option<Rgba> {
        let Some(variable) = css.trim().strip_prefix("var(").and_then(|css| css.strip_suffix(')')) else { return css_color(css) };
        let (name, fallback) = variable.split_once(',').map_or((variable, None), |(name, fallback)| (name, Some(fallback)));
        let theme = name.trim().strip_prefix("--vscode-").and_then(|id| self.theme.color(&id.replace('-', ".")));
        theme.or_else(|| self.css_value_color(fallback?))
    }

    /// A drawn stroke's side widths and color; `currentColor` is the decoration's text color, else the editor's.
    fn stroke_color(&self, stroke: &Stroke, current: &Option<DecorationColor>) -> Option<([f32; 4], Rgba)> {
        let widths = stroke.drawn_widths()?;
        let color = match &stroke.color {
            Some(color) => self.text_decoration_color(&Some(color.clone()))?,
            None => self.text_decoration_color(current).or_else(|| self.theme.color("editor.foreground"))?,
        };
        Some((widths, color))
    }

    /// The boxes of the decorations on model line `line`: a range spans its chars, after the injected text at its
    /// start and before the one at its end (`convertModelRangeToViewRange`).
    pub(super) fn text_decoration_boxes(&self, editor: &OpenEditor, line: usize, scroll_left: f32, layout: &LineLayout, char_width: f32) -> Vec<Div> {
        let line_length = editor.document().lines[line].chars().count();
        let font_size = self.editor_font_size(editor);
        let mut boxes = Vec::new();
        for decoration in editor.text_decorations.iter().filter(|decoration| decoration.start.line <= line && line <= decoration.end.line) {
            let Some(style) = self.decoration_style(decoration) else { continue };
            let from = if line == decoration.start.line { decoration.start.column } else { 0 };
            let to = if line == decoration.end.line { decoration.end.column } else { line_length };
            // A whole-line decoration ending at column 0 of its last line does not reach that line (Range of lines).
            if style.is_whole_line && line == decoration.end.line && to == 0 && decoration.end.line > decoration.start.line {
                continue;
            }
            let (left, right) = match style.is_whole_line {
                true => (scroll_left, None),
                false => {
                    let (start, end) = layout.range(from, to);
                    (start * char_width, Some((end - start) * char_width))
                }
            };
            let place = |area: Div, grow: f32| {
                let area = area.absolute().top(px(-grow)).bottom(px(-grow)).left(px(left - grow));
                match right {
                    Some(width) => area.w(px(width + 2. * grow)),
                    None => area.right(px(-grow)),
                }
            };
            // The border sits inside the box (`box-sizing: border-box`).
            let mut area = place(div(), 0.);
            if let Some(background) = self.text_decoration_color(&style.background_color) {
                area = area.bg(background);
            }
            if let Some(radius) = style.border_radius {
                area = area.rounded(px(radius.px(font_size, font_size * EDITOR_CHAR_EM, right.unwrap_or_default())));
            }
            if let Some((widths, color)) = self.stroke_color(&style.border, &style.color) {
                area = bordered(area, widths, color, style.border.is_dashed());
            }
            boxes.push(area);
            // The outline is drawn outside the box and takes no room.
            if let Some(([width, ..], color)) = self.stroke_color(&style.outline, &style.color) {
                let outline = bordered(place(div(), width), [width; 4], color, style.outline.is_dashed());
                boxes.push(outline.debug_selector(move || format!("text-decoration-outline-{line}")));
            }
        }
        boxes
    }

    /// The `before` and `after` content of `editor`'s decorations as injected text, `id` being twice the
    /// decoration's index, plus one for `after`: upstream draws them as inline pseudo elements that move the text
    /// behind them by their margin box.
    // shortcut: the widths are taken when the decorations are set; a theme kind switch or a font size change that changes them applies at the next set.
    pub(in crate::workbench) fn decoration_content_text(&self, editor: &OpenEditor) -> Vec<InjectedText> {
        let font_size = self.editor_font_size(editor);
        let char_width = font_size * EDITOR_CHAR_EM;
        let mut injections = Vec::new();
        for (index, decoration) in editor.text_decorations.iter().enumerate() {
            for (side, position) in [(0, decoration.start), (1, decoration.end)] {
                let Some(content) = self.decoration_content_style(decoration, side) else { continue };
                let columns = content.layout(font_size, char_width).advance() / char_width;
                injections.push(InjectedText { position, columns, content: content.text().into_owned(), wrap: WrapWidth::Chars, owner: InjectionOwner::DecorationContent, id: index * 2 + side, at_range_start: side == 0 });
            }
        }
        injections
    }

    /// One `before` or `after` box: its margins around it, its border, padding, background and inset shadow, and its
    /// text in the editor font unless it gives its own size or family.
    pub(super) fn decoration_content_element(&self, editor: &OpenEditor, id: usize, left: f32, line_height: f32) -> Option<AnyElement> {
        let content = self.decoration_content_style(editor.text_decorations.get(id / 2)?, id % 2)?;
        let font_size = self.editor_font_size(editor);
        let char_width = font_size * EDITOR_CHAR_EM;
        let layout = content.layout(font_size, char_width);
        let [top, right, bottom, left_padding] = layout.padding;
        let mut element = div()
            .absolute()
            .top_0()
            .left(px(left + layout.margin_left))
            .w(px(layout.width))
            .h(px(layout.height.unwrap_or(line_height)))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .pt(px(top))
            .pr(px(right))
            .pb(px(bottom))
            .pl(px(left_padding));
        if content.font_size.is_some() {
            element = element.text_size(px(layout.font_size));
        }
        if let Some(family) = content.font_family.as_deref().and_then(|family| family.split(',').next()) {
            element = element.font_family(family.trim().trim_matches(['"', '\'']).to_string());
        }
        if let Some(color) = self.text_decoration_color(&content.color) {
            element = element.text_color(color);
        }
        if let Some(background) = self.text_decoration_color(&content.background_color) {
            element = element.bg(background);
        }
        if let Some(radius) = content.border_radius {
            element = element.rounded(px(radius.px(layout.font_size, char_width * layout.font_size / font_size, layout.width)));
        }
        if let Some((widths, color)) = self.stroke_color(&content.border, &content.color) {
            element = bordered(element, widths, color, content.border.is_dashed());
        }
        if content.font_style.as_deref() == Some("italic") {
            element = element.italic();
        }
        if let Some(weight) = content.font_weight.as_deref().and_then(font_weight) {
            element = element.font_weight(weight);
        }
        if let Some(opacity) = content.opacity {
            element = element.opacity(opacity);
        }
        if let Some(decoration) = content.text_decoration.as_deref() {
            let (underline, strikethrough) = self.text_lines(decoration);
            let text = element.text_style();
            (text.underline, text.strikethrough) = (underline, strikethrough);
        }
        // `box-shadow: inset 2px 0 <color>`: a bar inside the left edge (the right one for a negative offset), and
        // alike for the vertical offset.
        if let Some((x, y, color)) = &content.inset_shadow
            && let Some(color) = self.text_decoration_color(&Some(color.clone()))
        {
            let (x, y) = (x.px(layout.font_size, char_width, 0.), y.px(layout.font_size, char_width, 0.));
            let bar = || div().absolute().bg(color);
            if x != 0. {
                let bar = bar().top_0().bottom_0().w(px(x.abs()));
                element = element.child(if x > 0. { bar.left_0() } else { bar.right_0() });
            }
            if y != 0. {
                let bar = bar().left_0().right_0().h(px(y.abs()));
                element = element.child(if y > 0. { bar.top_0() } else { bar.bottom_0() });
            }
        }
        let text = content.text().into_owned();
        Some(element.child(text).debug_selector(move || format!("decoration-content-{id}")).into_any_element())
    }

    /// The underline and line-through of a CSS `text-decoration` (`underline wavy red`, `line-through 2px`); `dotted`
    /// and `dashed` lines are drawn solid, `overline` is not drawn.
    fn text_lines(&self, decoration: &str) -> (Option<UnderlineStyle>, Option<StrikethroughStyle>) {
        let tokens = css_tokens(decoration);
        let color = tokens.iter().find_map(|token| self.css_value_color(token)).map(Into::into);
        let thickness = px(tokens.iter().find_map(|token| match CssLength::parse(token) {
            Some(CssLength::Px(width)) => Some(width),
            _ => None,
        }).unwrap_or(1.));
        let has = |line: &str| tokens.iter().any(|token| token == line);
        let underline = has("underline").then_some(UnderlineStyle { thickness, color, wavy: has("wavy") });
        let strikethrough = has("line-through").then_some(StrikethroughStyle { thickness, color });
        (underline, strikethrough)
    }

    /// The text styles of the decorations on model line `line`, as byte ranges of its tab-expanded text.
    pub(in crate::workbench) fn text_decoration_styles(&self, editor: &OpenEditor, line: usize, tab_size: usize) -> Vec<(Range<usize>, HighlightStyle)> {
        let text = &editor.document().lines[line];
        let byte = |column: usize| expand_tabs(&text.chars().take(column).collect::<String>(), tab_size).len();
        let mut styles = Vec::new();
        for decoration in editor.text_decorations.iter().filter(|decoration| decoration.start.line <= line && line <= decoration.end.line) {
            let Some(style) = self.decoration_style(decoration) else { continue };
            let (underline, strikethrough) = style.text_decoration.as_deref().map(|decoration| self.text_lines(decoration)).unwrap_or_default();
            let highlight = HighlightStyle {
                color: self.text_decoration_color(&style.color).map(Into::into),
                font_style: (style.font_style.as_deref() == Some("italic")).then_some(FontStyle::Italic),
                font_weight: style.font_weight.as_deref().and_then(font_weight),
                fade_out: style.opacity.map(|opacity| 1. - opacity),
                underline,
                strikethrough,
                ..Default::default()
            };
            if highlight == HighlightStyle::default() {
                continue;
            }
            let (from, to) = match style.is_whole_line {
                true => (0, text.chars().count()),
                false => (if line == decoration.start.line { decoration.start.column } else { 0 }, if line == decoration.end.line { decoration.end.column } else { text.chars().count() }),
            };
            if from < to {
                styles.push((byte(from)..byte(to), highlight));
            }
        }
        styles.sort_by_key(|(range, _)| range.start);
        styles
    }

    /// `overviewRulerColor` marks: first and last line, color and `OverviewRulerLane`.
    pub(super) fn text_decoration_ruler_marks(&self, editor: &OpenEditor) -> Vec<(usize, usize, Rgba, u64)> {
        let mut marks = Vec::new();
        for decoration in &editor.text_decorations {
            let Some(style) = self.decoration_style(decoration) else { continue };
            if let Some(color) = self.text_decoration_color(&style.overview_ruler_color) {
                marks.push((decoration.start.line, decoration.end.line, color, style.overview_ruler_lane));
            }
        }
        marks
    }

    /// markdownHoverParticipant.ts `computeSync`: the `hoverMessage` of each decoration around the anchor
    /// (contentHoverComputer.ts `_getLineDecorations`), over the decoration's range on the anchor's line.
    pub(in crate::workbench) fn text_decoration_hover_parts(&self, editor: &OpenEditor, anchor: Anchor) -> Vec<Part> {
        let line = anchor.line;
        let max_column = editor.document().lines[line].chars().count();
        let mut parts = Vec::new();
        for decoration in editor.text_decorations.iter().filter(|decoration| !decoration.hover_message.is_empty() && decoration.start.line <= line && line <= decoration.end.line) {
            let whole_line = self.decoration_style(decoration).is_some_and(|style| style.is_whole_line);
            let start = if decoration.start.line == line { decoration.start.column } else { 0 };
            let end = if decoration.end.line == line { decoration.end.column } else { max_column };
            if !whole_line && (anchor.start < start || end < anchor.end) {
                continue;
            }
            let messages: Vec<_> = decoration.hover_message.iter().filter(|message| message["value"].as_str().is_some_and(|value| !value.is_empty())).cloned().collect();
            if messages.is_empty() {
                continue;
            }
            let ordinal = 1000 + parts.len();
            parts.push(Part { participant: Participant::Markdown, ordinal, start: Position::new(line, start), end: Position::new(line, end), content: PartContent::Markdown(messages), source: None });
        }
        parts
    }
}

/// A CSS `font-weight`: `bold`, `bolder` or a number; `normal` and `lighter` leave the font's.
fn font_weight(weight: &str) -> Option<FontWeight> {
    match weight.trim() {
        "bold" | "bolder" => Some(FontWeight::BOLD),
        weight => weight.parse::<f32>().ok().filter(|weight| *weight != 400.).map(FontWeight),
    }
}

fn bordered(area: Div, widths: [f32; 4], color: Rgba, dashed: bool) -> Div {
    let [top, right, bottom, left] = widths;
    area.border_t(px(top)).border_r(px(right)).border_b(px(bottom)).border_l(px(left)).border_color(color).when(dashed, |area| area.border_dashed())
}
