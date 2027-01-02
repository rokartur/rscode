//! Word wrap settings for the active editor (editorOptions.ts `EditorLayoutInfoComputer` wrapping info) and
//! View: Toggle Word Wrap with its context keys (toggleWordWrap.ts).


use config::configuration::Overrides;
use serde_json::{Value, json};

use super::Workbench;
use crate::commands::Outcome;
use crate::diff_editor::{DiffInput, ZoneSide};
use crate::workbench::editor_options::WORD_WRAP_INDICATOR;
use gpui::{Div, ParentElement, Styled, div, px};

use crate::editor::injected_text::LineLayout;
use crate::editor::word_wrap::{BREAK_AFTER, BREAK_BEFORE, Segment, WrapOptions, WrappingIndent};
use crate::editor::{OpenEditor, Viewport};

impl Workbench {
    pub(super) fn register_word_wrap_commands(&mut self) {
        // `ToggleWordWrapAction`: the first toggle overrides the configured wrapping with its opposite, the
        // second drops the override.
        self.commands.register("editor.action.toggleWordWrap", |workbench, _, _, cx| {
            let Some(editor) = workbench.editors.active().filter(|editor| workbench.can_toggle_word_wrap(editor)) else { return Outcome::done() };
            let in_diff = workbench.diff_side_of(editor).is_some();
            let toggled = match editor.word_wrap.toggled {
                Some(_) => None,
                None => Some(!editor.wraps()),
            };
            workbench.editors.active_mut().expect("checked above").word_wrap.toggled = toggled;
            // The other side of a diff editor goes along, but for the hidden original of an inline one.
            let tab = workbench.editors.active_tab().map(|tab| tab.model_id);
            if in_diff && let Some(input) = tab.and_then(|tab| workbench.editors.diffs.get_mut(&tab)) {
                let inline = input.inline_now;
                for side in [input.original_editor.as_mut().filter(|_| !inline), input.modified_editor.as_mut()].into_iter().flatten() {
                    side.word_wrap.toggled = toggled;
                }
            }
            workbench.configure_word_wrap();
            cx.notify();
            Outcome::done()
        });
    }

    /// `canToggleWordWrap` and `editorWordWrap` of the focused or active code editor.
    pub(super) fn word_wrap_context(&self, context: &mut crate::contextkey::KeyContext) {
        let editor = self.editors.active().filter(|editor| self.can_toggle_word_wrap(editor));
        context.insert("canToggleWordWrap".into(), json!(editor.is_some()));
        context.insert("editorWordWrap".into(), json!(editor.is_some_and(OpenEditor::wraps)));
        // `ToggleWordWrapController`: `isWordWrapMinified` needs accessibility mode, which the port does not have.
        context.insert("isWordWrapMinified".into(), json!(false));
        context.insert("isDominatedByLongLines".into(), json!(editor.is_some_and(|editor| editor.word_wrap.dominated_by_long_lines)));
    }

    /// toggleWordWrap.ts `canToggleWordWrap`: not the original side of an inline diff editor.
    fn can_toggle_word_wrap(&self, editor: &OpenEditor) -> bool {
        !self.diff_side_of(editor).is_some_and(|(input, side)| never_wraps(input, side))
    }

    /// A wrapped view line shows its segment of the model line's content: the content moves left by the
    /// segment's x and is clipped from the wrapped indent to the segment's end, 1px wider on each side for a
    /// cursor at either end (viewCursor.ts draws it 1px left of its column); 2px on the right shows the next glyph.
    pub(super) fn wrapped_segment_clip(&self, content: Div, bounds: Option<(f32, Option<f32>)>, shift: f32, scroll_left: f32) -> Div {
        let Some((clip_left, width)) = bounds else { return content };
        let clip = div().absolute().top_0().bottom_0().left(px(clip_left)).overflow_hidden().child(content.left(px(-scroll_left - shift - clip_left)));
        match width {
            Some(width) => clip.w(px(width)),
            None => clip.right_0(),
        }
    }

    /// The left and the width of the clip of a wrapped view line, whose last one goes to the right edge; none for a line
    /// that does not wrap.
    pub(super) fn wrapped_segment_bounds(&self, segment: Segment, layout: &LineLayout, scroll_left: f32, char_width: f32) -> Option<(f32, Option<f32>)> {
        if segment.first && segment.last {
            return None;
        }
        let left = segment.indent as f32 * char_width - scroll_left - 1.;
        let width = (!segment.last).then(|| (segment.end_x(layout) - segment.start_x(layout)) * char_width + 1.);
        Some((left, width))
    }

    /// wordWrapIndicator.ts: `editor.wordWrapIndicator` puts U+21A9 at the wrapping column of every view line
    /// that continues on the next one.
    pub(super) fn word_wrap_indicator(&self, editor: &OpenEditor, segment: Segment, scroll_left: f32, char_width: f32) -> Option<Div> {
        let options = editor.word_wrap.options()?;
        if segment.last || !self.editor_option(editor, &WORD_WRAP_INDICATOR) {
            return None;
        }
        let left = options.column as f32 * char_width - scroll_left;
        Some(div().absolute().top_0().left(px(left)).text_color(self.color("editorWordWrapIndicator.foreground")).child("\u{21A9}"))
    }

    /// mouseTarget.ts: a press past a wrapped view line's end puts the cursor at that view line's end, where
    /// its model position alone would show it at the next view line's start.
    pub(super) fn keep_click_at_row_end(&mut self, view_line: usize, visible: f32) {
        let Some(editor) = self.editors.active_mut().filter(|editor| editor.wraps()) else { return };
        let segment = editor.segment(view_line);
        let head = editor.selections.last().expect("an editor has a cursor").head;
        let end_visible = editor.column_x_of(segment.line, segment.end);
        if !segment.last && head == crate::editor::Position::new(segment.line, segment.end) && visible >= end_visible - 0.5 {
            editor.set_row_ends(vec![head]);
        }
    }

    /// `setWrappingSettings` on the active editor with the wrapping of the last layout.
    pub(super) fn configure_word_wrap(&mut self) -> bool {
        let viewport = self.editors.viewport;
        let Some(editor) = self.editors.active() else { return false };
        let options = match self.diff_side_of(editor) {
            Some((input, side)) if never_wraps(input, side) => None,
            _ => self.wrap_options(editor, viewport),
        };
        let editor = self.editors.active_mut().expect("checked above");
        let model = editor.model.clone();
        let changed = editor.word_wrap.configure(options, &model.borrow().document.lines, &editor.injected_text);
        changed
    }

    /// `EditorLayoutInfoComputer.computeLayout`'s wrapping column: `on` wraps at the viewport less the vertical
    /// scrollbar and 2px for the cursor, `wordWrapColumn` at that column, `bounded` at the smaller; a model too
    /// large for tokenization never wraps (viewModelImpl.ts `ViewModelLinesFromModelAsIs`).
    fn wrap_options(&self, editor: &OpenEditor, viewport: Viewport) -> Option<WrapOptions> {
        if editor.document().too_large_for_tokenization || viewport.char_width <= 0. {
            return None;
        }
        let (resource, language) = (editor.document().path.clone(), editor.document().language_id.clone());
        let overrides = Overrides { resource: Some(&resource), override_identifier: Some(&language) };
        let settings = self.settings.lock().unwrap();
        let value = |key: &str| settings.get_value(Some(key), &overrides).unwrap_or(Value::Null);
        // diffEditorEditors.ts: `diffEditor.wordWrap` is a side's `wordWrapOverride1`, under the toggle's `wordWrapOverride2`.
        let diff_word_wrap = self.diff_side_of(editor).and_then(|_| value("diffEditor.wordWrap").as_str().filter(|wrap| matches!(*wrap, "on" | "off")).map(str::to_string));
        let word_wrap = match editor.word_wrap.toggled {
            Some(true) => "on".to_string(),
            Some(false) => "off".to_string(),
            None if diff_word_wrap.is_some() => diff_word_wrap.expect("checked above"),
            // simpleCommentEditor.ts `getEditorOptions`: wordWrap on.
            None if editor.document().scheme == super::comments::INPUT_SCHEME => "on".to_string(),
            // outputView.ts `getConfigurationOverrides`: the Output view wraps unless `[Log]` sets `editor.wordWrap`.
            None if self.editors.id == crate::editor::PANEL_GROUP && editor.document().scheme == crate::output::OUTPUT_SCHEME => {
                let log = settings.get_value(Some("[Log]"), &Overrides::default()).unwrap_or(Value::Null);
                log["editor.wordWrap"].as_str().unwrap_or("on").to_string()
            }
            None => value("editor.wordWrap").as_str().unwrap_or("off").to_string(),
        };
        let word_wrap_column = value("editor.wordWrapColumn").as_u64().unwrap_or(80).max(1) as usize;
        let indicator = value("editor.wordWrapIndicator") == json!(true);
        let viewport_column = (((viewport.width - viewport.vertical_scrollbar_width - 2.) / viewport.char_width).floor() as usize).max(1);
        let viewport_wrapping_column = viewport_column.saturating_sub(usize::from(indicator)).max(1);
        let (column, viewport_wrapping) = match word_wrap.as_str() {
            "on" => (viewport_wrapping_column, true),
            "bounded" => (viewport_wrapping_column.min(word_wrap_column), true),
            "wordWrapColumn" => (word_wrap_column, false),
            _ => return None,
        };
        let string = |key: &str| value(key).as_str().unwrap_or_default().to_string();
        Some(WrapOptions {
            column,
            viewport_wrapping,
            tab_size: editor.document().indentation.tab_size,
            indent: WrappingIndent::from_setting(&string("editor.wrappingIndent")),
            keep_all: string("editor.wordBreak") == "keepAll",
            wrap_on_escaped_line_feeds: value("editor.wrapOnEscapedLineFeeds") == json!(true),
            columns_for_full_width_char: crate::editor::full_width_columns() as f64,
            two_cell_full_width: string("editor.fullwidthCharacterWidth") == "twoCells",
            break_before: BREAK_BEFORE.into(),
            break_after: BREAK_AFTER.into(),
        })
    }
}

/// diffEditorEditors.ts `_adjustOptionsForLeftHandSide`: the hidden original editor of an inline diff never wraps.
/// shortcut: an embedded diff widget (testResultsOutput.ts) never wraps either, upgrade with the options of the editor it is in.
fn never_wraps(input: &DiffInput, side: ZoneSide) -> bool {
    input.embedded || (input.inline_now && side == ZoneSide::Original)
}
