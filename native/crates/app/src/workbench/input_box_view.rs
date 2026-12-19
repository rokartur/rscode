//! The input element of `InputBox` as the workbench draws it: the value with its selection, IME marked text
//! and blinking caret, its caret keys, mouse selection, text commands and the platform input handler. The quick
//! input, the Explorer's inline editor and the editor find widget's two inputs each own an `InputBox` and an `InputView`.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Context, ElementInputHandler, FocusHandle, Font, KeyDownEvent, MouseButton, MouseDownEvent, Modifiers, MouseMoveEvent, LineGeometry, Pixels, ShapedLine, Task, TextRun, UTF16Selection, UnderlineStyle,
    Window, canvas, div, fill, point, prelude::*, px, size,
};

use super::Workbench;
use super::search_editor_widget::SEARCH_EDITOR_FIELDS;
use super::search_view::{SEARCH_FIELDS, SearchField};
use crate::commands::Outcome;
use crate::input_box::{InputBox, Motion};
use crate::keybindings::{OS, Os};
use crate::workbench::editor_options::CURSOR_BLINKING;

/// Which input element: the quick input's, the Explorer's inline editor, the find widget's, one of the Search view's
/// inputs, one of the search editor's query widget, or the Keyboard Shortcuts editor's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputId {
    QuickInput,
    Explorer,
    ExplorerFind,
    OutlineFind,
    DebugHoverFind,
    ReplFind,
    Find,
    Replace,
    Search(SearchField),
    KeybindingsSearch,
    KeybindingsWhen,
    SearchEditor(SearchField),
    OutputFilter,
    ProblemsFilter,
    ScmInput,
    ExtensionsSearch,
    SettingsSearch,
    SettingsValue,
    SettingsListKey,
    SettingsListValue,
    DebugView,
    BreakpointWidget,
    DebugConsole,
    TerminalFind,
    NotebookFind,
    NotebookReplace,
    Rename,
    ProfileName,
    AppearanceName,
    IconSelectSearch,
    CommentsFilter,
    DebugConsoleFilter,
    TestingFilter,
    TrustedPath,
    /// One of the custom dialog's inputs (dialog.ts `inputs`).
    Dialog(usize),
}

const INPUTS: [InputId; 32] = [
    InputId::QuickInput,
    InputId::Explorer,
    InputId::ExplorerFind,
    InputId::OutlineFind,
    InputId::DebugHoverFind,
    InputId::ReplFind,
    InputId::Find,
    InputId::Replace,
    InputId::KeybindingsSearch,
    InputId::KeybindingsWhen,
    InputId::OutputFilter,
    InputId::ProblemsFilter,
    InputId::ScmInput,
    InputId::ExtensionsSearch,
    InputId::SettingsSearch,
    InputId::SettingsValue,
    InputId::SettingsListKey,
    InputId::SettingsListValue,
    InputId::DebugView,
    InputId::BreakpointWidget,
    InputId::DebugConsole,
    InputId::TerminalFind,
    InputId::NotebookFind,
    InputId::NotebookReplace,
    InputId::Rename,
    InputId::ProfileName,
    InputId::AppearanceName,
    InputId::IconSelectSearch,
    InputId::CommentsFilter,
    InputId::DebugConsoleFilter,
    InputId::TestingFilter,
    InputId::TrustedPath,
];

/// The view state of one input element.
pub struct InputView {
    /// The IME's marked text, a UTF-16 range of the value.
    pub marked: Option<Range<usize>>,
    selecting: bool,
    trailing: Option<usize>,
    /// On the executor's clock, which the blink timer runs on: a test's clock in tests.
    caret_moved: Instant,
    blink: Option<Task<()>>,
    /// The shaped text, its window position, and the scroll that keeps the caret visible.
    text: Rc<RefCell<InputText>>,
}

#[derive(Default)]
struct InputText {
    lines: Vec<InputLine>,
    bounds: gpui::Bounds<Pixels>,
    style: Option<InputStyle>,
    top: f32,
    line_height: f32,
    scroll: f32,
    scroll_y: f32,
}

struct InputLine {
    char_start: usize,
    byte_start: usize,
    marked: Option<Range<usize>>,
    shaped: ShapedLine,
    geometry: LineGeometry,
}

#[derive(Clone, PartialEq)]
struct InputStyle {
    font: Font,
    font_size: Pixels,
    font_generation: usize,
    color: gpui::Hsla,
    password: bool,
    top_aligned: bool,
    multiline_height: Pixels,
}

struct InputDisplay {
    value: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    caret: usize,
    trailing: bool,
}

impl InputDisplay {
    fn new(input: &InputBox, view: &InputView, password: bool) -> Self {
        // Mask before mapping char offsets to UTF-8. The paint callback and
        // its retained shapes should never capture the cleartext or undo stack.
        let value = if password { "\u{2022}".repeat(input.len()) } else { input.value.clone() };
        let ascii = value.is_ascii();
        let byte_at = |index: usize| {
            if ascii { index.min(value.len()) } else { value.char_indices().nth(index).map_or(value.len(), |(byte, _)| byte) }
        };
        let selection = byte_at(input.selected_range().start)..byte_at(input.selected_range().end);
        let caret = byte_at(input.selection.1);
        let trailing = view.trailing == Some(input.selection.1);
        let marked = view.marked.as_ref().map(|range| byte_at(utf16_to_chars(&input.value, range.start))..byte_at(utf16_to_chars(&input.value, range.end)));
        Self { value, selection, marked, caret, trailing }
    }
}

impl InputText {
    // The IME can ask synchronously after an edit, before the next paint.
    // Reuse each unchanged row across these requests, scrolling and caret blinks.
    fn arrange(&mut self, display: &InputDisplay, style: InputStyle, bounds: gpui::Bounds<Pixels>, window: &Window) -> (usize, f32) {
        let restyle = self.style.as_ref() != Some(&style);
        let (mut byte_start, mut char_start, mut count) = (0, 0, 0);
        let mut content_width = 0_f32;
        for (row, value) in display.value.split('\n').enumerate() {
            let byte_end = byte_start + value.len();
            let marked = display.marked.as_ref().map(|range| range.start.clamp(byte_start, byte_end) - byte_start..range.end.clamp(byte_start, byte_end) - byte_start).filter(|r| !r.is_empty());
            if !restyle && let Some(line) = self.lines.get_mut(row) && line.shaped.text.as_ref() == value && line.marked == marked {
                line.byte_start = byte_start;
                line.char_start = char_start;
            } else {
                let plain = |len| TextRun { len, font: style.font.clone(), color: style.color, background_color: None, underline: None, strikethrough: None };
                let mut runs = Vec::new();
                if let Some(range) = &marked {
                    if range.start > 0 {
                        runs.push(plain(range.start));
                    }
                    let underline = UnderlineStyle { thickness: px(1.), color: Some(style.color), wavy: false };
                    runs.push(TextRun { underline: Some(underline), ..plain(range.len()) });
                    if range.end < value.len() {
                        runs.push(plain(value.len() - range.end));
                    }
                } else if !value.is_empty() {
                    runs.push(plain(value.len()));
                }
                let (shaped, native) = if value.is_ascii() {
                    (window.text_system().shape_line(value.to_owned().into(), style.font_size, &runs, None), Vec::new())
                } else {
                    window.text_system().shape_line_with_carets(value.to_owned().into(), style.font_size, &runs)
                };
                let geometry = LineGeometry::with_carets(&shaped, value, &native);
                let line = InputLine { byte_start, char_start, marked, shaped, geometry };
                if row == self.lines.len() {
                    self.lines.push(line);
                } else {
                    self.lines[row] = line;
                }
            }
            content_width = content_width.max(f32::from(self.lines[row].shaped.width()));
            byte_start = byte_end + 1;
            char_start += value.chars().count() + 1;
            count += 1;
        }
        self.lines.truncate(count);

        let row = self.lines.partition_point(|line| line.byte_start <= display.caret) - 1;
        let line = &self.lines[row];
        let x = f32::from(line.geometry.caret(display.caret - line.byte_start, display.trailing));
        let width = f32::from(bounds.size.width);
        self.scroll = self.scroll.max(x - width + 1.).min(x).min((content_width - width + 1.).max(0.)).max(0.);
        let height = f32::from(bounds.size.height);
        if style.top_aligned || self.lines.len() > 1 {
            let pitch = f32::from(style.multiline_height);
            // Chromium reveals the caret's glyph box, centered in its line, without the padding.
            let glyph_height = f32::from(line.shaped.ascent + line.shaped.descent);
            let caret_top = 2. + row as f32 * pitch + (pitch - glyph_height) / 2.;
            self.scroll_y = self.scroll_y.max(caret_top + glyph_height - height).min(caret_top).min(self.lines.len() as f32 * pitch + 4. - height).max(0.);
            self.top = f32::from(bounds.origin.y) + 2. - self.scroll_y;
            self.line_height = pitch;
        } else {
            self.scroll_y = 0.;
            self.line_height = 18.;
            self.top = f32::from(bounds.origin.y) + (height - self.line_height) / 2.;
        }
        self.bounds = bounds;
        self.style = Some(style);
        (row, x)
    }

    /// The line holding the char at `index`, and the index's byte offset in it.
    fn line_of(&self, index: usize) -> Option<(usize, &InputLine, usize)> {
        let row = self.lines.partition_point(|line| line.char_start <= index).checked_sub(1)?;
        let line = &self.lines[row];
        let byte = line.shaped.text.char_indices().nth(index - line.char_start).map_or(line.shaped.len(), |(byte, _)| byte);
        Some((row, line, byte))
    }

    /// The char offset and side closest to a window point.
    fn hit_test(&self, x: f32, y: f32) -> (usize, bool) {
        let row = ((y - self.top) / self.line_height).floor().max(0.) as usize;
        let Some(line) = self.lines.get(row.min(self.lines.len().saturating_sub(1))) else { return (0, false) };
        let (byte, trailing) = line.geometry.hit_test(px(x + self.scroll) - self.bounds.origin.x);
        (line.char_start + line.shaped.text[..byte].chars().count(), trailing)
    }
}

impl Default for InputView {
    fn default() -> Self {
        InputView { marked: None, selecting: false, trailing: None, caret_moved: Instant::now(), blink: None, text: Rc::default() }
    }
}

impl InputView {
    /// The element hides: the IME composition and the caret blink end.
    pub fn reset(&mut self) {
        self.marked = None;
        self.selecting = false;
        self.trailing = None;
        self.blink = None;
        self.text = Rc::default();
    }

    /// `x_of_char` as it reads later in the frame, once the input painted.
    pub fn x_of_char_after_paint(&self) -> impl Fn(&str, usize) -> f32 + 'static {
        let text = self.text.clone();
        move |value, index| x_of_char(&text.borrow(), value, index)
    }

    /// The x of the char at `index` of `value` from the input's left edge, as last painted.
    pub fn x_of_char(&self, value: &str, index: usize) -> f32 {
        x_of_char(&self.text.borrow(), value, index)
    }
}

fn x_of_char(text: &InputText, value: &str, index: usize) -> f32 {
    let Some((_, line, byte)) = text.line_of(index.min(value.chars().count())) else { return 0. };
    f32::from(line.geometry.caret(byte, false)) - text.scroll
}

/// What the input element draws besides its value.
pub struct InputLook {
    pub password: bool,
    pub placeholder: Option<String>,
    pub focused: bool,
}

/// What Chromium does with Ctrl and a caret or delete key in an `<input>` off macOS: by words, and Home and End to the
/// value's ends. macOS has these on Option and Cmd, which `input_key_down` takes.
fn ctrl_edit(key: &str, modifiers: Modifiers) -> Option<Box<dyn FnOnce(&mut InputBox)>> {
    if OS == Os::Macintosh || modifiers.alt || modifiers.platform {
        return None;
    }
    let extend = modifiers.shift;
    let motion = match key {
        "left" => Motion::WordLeft,
        "right" => Motion::WordRight,
        "home" => Motion::ValueStart,
        "end" => Motion::ValueEnd,
        "backspace" if !extend => return Some(Box::new(|input| input.delete(Motion::WordLeft))),
        "delete" if !extend => return Some(Box::new(|input| input.delete(Motion::WordRight))),
        _ => return None,
    };
    Some(Box::new(move |input| input.move_caret(motion, extend)))
}

impl Workbench {
    pub(super) fn input_view(&self, id: InputId) -> &InputView {
        match id {
            InputId::QuickInput => &self.quick_inputs.input,
            InputId::Explorer => &self.explorer.input,
            InputId::ExplorerFind => &self.explorer.find.view,
            InputId::OutlineFind => &self.outline_pane.find.view,
            InputId::DebugHoverFind => &self.debug_hover.find.view,
            InputId::ReplFind => &self.debug_console.find.view,
            InputId::Find => &self.find.find_view,
            InputId::Replace => &self.find.replace_view,
            InputId::Search(field) => &self.search.input(field).view,
            InputId::KeybindingsSearch => &self.keybindings_editor.search_view,
            InputId::KeybindingsWhen => &self.keybindings_editor.when_view,
            InputId::SearchEditor(field) => &self.search_editor_widget.view.input(field).view,
            InputId::OutputFilter => &self.output_view.filter_view,
            InputId::ProblemsFilter => &self.problems.filter_view,
            InputId::ScmInput => &self.scm.input_view,
            InputId::ExtensionsSearch => &self.extensions_viewlet.search_view,
            InputId::SettingsSearch => &self.settings_editor.search_view,
            InputId::SettingsValue => &self.settings_editor.value_view,
            InputId::ProfileName => &self.user_data_profiles.editor.name_view,
            InputId::AppearanceName => &self.appearance_editor.name_view,
            InputId::IconSelectSearch => self.icon_select.picker.as_ref().map_or(&self.user_data_profiles.editor.name_view, |picker| &picker.search_view),
            InputId::SettingsListKey => &self.settings_editor.list.key_view,
            InputId::SettingsListValue => &self.settings_editor.list.value_view,
            InputId::DebugView => &self.debug_view.input_view,
            InputId::BreakpointWidget => &self.debug_view.widget_view,
            InputId::CommentsFilter => &self.comments.view.filter_view,
            InputId::TestingFilter => &self.testing_view.filter.view,
            InputId::DebugConsoleFilter => &self.debug_console.filter_view,
            InputId::DebugConsole => &self.debug_console.input_view,
            InputId::TerminalFind => &self.terminal_view.find.view,
            InputId::NotebookFind => &self.notebook_views.find.find_view,
            InputId::NotebookReplace => &self.notebook_views.find.replace_view,
            InputId::Rename => &self.rename.view,
            InputId::TrustedPath => &self.trust_editor.path_view,
            InputId::Dialog(index) => self.dialog_input(index).map_or(&self.rename.view, |input| &input.view),
        }
    }

    pub(super) fn input_view_mut(&mut self, id: InputId) -> &mut InputView {
        match id {
            InputId::QuickInput => &mut self.quick_inputs.input,
            InputId::Explorer => &mut self.explorer.input,
            InputId::ExplorerFind => &mut self.explorer.find.view,
            InputId::OutlineFind => &mut self.outline_pane.find.view,
            InputId::DebugHoverFind => &mut self.debug_hover.find.view,
            InputId::ReplFind => &mut self.debug_console.find.view,
            InputId::Find => &mut self.find.find_view,
            InputId::Replace => &mut self.find.replace_view,
            InputId::Search(field) => &mut self.search.input_mut(field).view,
            InputId::KeybindingsSearch => &mut self.keybindings_editor.search_view,
            InputId::KeybindingsWhen => &mut self.keybindings_editor.when_view,
            InputId::SearchEditor(field) => &mut self.search_editor_widget.view.input_mut(field).view,
            InputId::OutputFilter => &mut self.output_view.filter_view,
            InputId::ProblemsFilter => &mut self.problems.filter_view,
            InputId::ScmInput => &mut self.scm.input_view,
            InputId::ExtensionsSearch => &mut self.extensions_viewlet.search_view,
            InputId::SettingsSearch => &mut self.settings_editor.search_view,
            InputId::SettingsValue => &mut self.settings_editor.value_view,
            InputId::ProfileName => &mut self.user_data_profiles.editor.name_view,
            InputId::AppearanceName => &mut self.appearance_editor.name_view,
            InputId::IconSelectSearch => match &mut self.icon_select.picker {
                Some(picker) => &mut picker.search_view,
                None => &mut self.user_data_profiles.editor.name_view,
            },
            InputId::SettingsListKey => &mut self.settings_editor.list.key_view,
            InputId::SettingsListValue => &mut self.settings_editor.list.value_view,
            InputId::DebugView => &mut self.debug_view.input_view,
            InputId::BreakpointWidget => &mut self.debug_view.widget_view,
            InputId::CommentsFilter => &mut self.comments.view.filter_view,
            InputId::TestingFilter => &mut self.testing_view.filter.view,
            InputId::DebugConsoleFilter => &mut self.debug_console.filter_view,
            InputId::DebugConsole => &mut self.debug_console.input_view,
            InputId::TerminalFind => &mut self.terminal_view.find.view,
            InputId::NotebookFind => &mut self.notebook_views.find.find_view,
            InputId::NotebookReplace => &mut self.notebook_views.find.replace_view,
            InputId::Rename => &mut self.rename.view,
            InputId::TrustedPath => &mut self.trust_editor.path_view,
            InputId::Dialog(index) => match self.dialogs.first_mut().and_then(|shown| shown.inputs.get_mut(index)) {
                Some(input) => &mut input.view,
                None => &mut self.rename.view,
            },
        }
    }

    pub(super) fn input_focus(&self, id: InputId) -> &FocusHandle {
        match id {
            InputId::QuickInput => &self.quick_inputs.focus,
            InputId::Explorer => &self.explorer.input_focus,
            InputId::ExplorerFind => &self.explorer.find.focus,
            InputId::OutlineFind => &self.outline_pane.find.focus,
            InputId::DebugHoverFind => &self.debug_hover.find.focus,
            InputId::ReplFind => &self.debug_console.find.focus,
            InputId::Find => &self.find.find_focus,
            InputId::Replace => &self.find.replace_focus,
            InputId::Search(field) => &self.search.input(field).focus,
            InputId::KeybindingsSearch => &self.keybindings_editor.search_focus,
            InputId::KeybindingsWhen => &self.keybindings_editor.when_focus,
            InputId::SearchEditor(field) => &self.search_editor_widget.view.input(field).focus,
            InputId::OutputFilter => &self.output_view.filter_focus,
            InputId::ProblemsFilter => &self.problems.filter_focus,
            InputId::ScmInput => &self.scm.input_focus,
            InputId::ExtensionsSearch => &self.extensions_viewlet.search_focus,
            InputId::SettingsSearch => &self.settings_editor.search_focus,
            InputId::SettingsValue => &self.settings_editor.value_focus,
            InputId::ProfileName => self.user_data_profiles.editor.name_focus.as_ref().unwrap_or(&self.settings_editor.value_focus),
            InputId::AppearanceName => self.appearance_editor.name_focus.as_ref().unwrap_or(&self.settings_editor.value_focus),
            InputId::IconSelectSearch => self.icon_select.search_focus.as_ref().unwrap_or(&self.settings_editor.value_focus),
            InputId::SettingsListKey => &self.settings_editor.list.key_focus,
            InputId::SettingsListValue => &self.settings_editor.list.value_focus,
            InputId::DebugView => &self.debug_view.input_focus,
            InputId::BreakpointWidget => &self.debug_view.widget_focus,
            InputId::CommentsFilter => &self.comments.view.filter_focus,
            InputId::TestingFilter => &self.testing_view.filter.focus,
            InputId::DebugConsoleFilter => &self.debug_console.filter_focus,
            InputId::DebugConsole => &self.debug_console.input_focus,
            InputId::TerminalFind => &self.terminal_view.find.focus,
            InputId::NotebookFind => &self.notebook_views.find.find_focus,
            InputId::NotebookReplace => &self.notebook_views.find.replace_focus,
            InputId::Rename => &self.rename.focus,
            InputId::TrustedPath => self.trust_editor.path_focus.as_ref().unwrap_or(&self.rename.focus),
            InputId::Dialog(index) => self.dialog_input(index).map_or(&self.rename.focus, |input| &input.focus),
        }
    }

    pub(super) fn input_box(&self, id: InputId) -> Option<&InputBox> {
        match id {
            InputId::QuickInput => self.quick_inputs.current().map(|input| &input.input_box),
            InputId::Explorer => self.explorer.edit.as_ref().map(|edit| &edit.input),
            InputId::ExplorerFind => Some(&self.explorer.find.input),
            InputId::OutlineFind => Some(&self.outline_pane.find.input),
            InputId::DebugHoverFind => Some(&self.debug_hover.find.input),
            InputId::ReplFind => Some(&self.debug_console.find.input),
            InputId::Find => Some(&self.find.find_input),
            InputId::Replace => Some(&self.find.replace_input),
            InputId::Search(field) => Some(&self.search.input(field).value),
            InputId::KeybindingsSearch => Some(&self.keybindings_editor.search),
            InputId::KeybindingsWhen => self.keybindings_editor.when.as_ref().map(|when| &when.input),
            InputId::SearchEditor(field) => Some(&self.search_editor_widget.view.input(field).value),
            InputId::OutputFilter => Some(&self.output_view.filter),
            InputId::ProblemsFilter => Some(&self.problems.filter),
            InputId::ScmInput => Some(&self.scm.input),
            InputId::ExtensionsSearch => Some(&self.extensions_viewlet.search),
            InputId::SettingsSearch => Some(&self.settings_editor.search),
            InputId::SettingsValue => self.settings_editor.value.as_ref().map(|(_, input)| input),
            InputId::ProfileName => Some(&self.user_data_profiles.editor.name),
            InputId::AppearanceName => Some(&self.appearance_editor.name),
            InputId::IconSelectSearch => self.icon_select.picker.as_ref().map(|picker| &picker.search),
            InputId::SettingsListKey => Some(&self.settings_editor.list.key),
            InputId::SettingsListValue => Some(&self.settings_editor.list.value),
            InputId::DebugView => self.debug_view.editing.as_ref().map(|_| &self.debug_view.input),
            InputId::BreakpointWidget => self.breakpoint_widget.as_ref().map(|widget| &widget.input),
            InputId::CommentsFilter => Some(&self.comments.view.filter),
            InputId::TestingFilter => Some(&self.testing_view.filter.input),
            InputId::DebugConsoleFilter => Some(&self.debug_console.filter),
            InputId::DebugConsole => Some(&self.debug_console.input),
            InputId::TerminalFind => Some(&self.terminal_view.find.input),
            InputId::NotebookFind => Some(&self.notebook_views.find.find_input),
            InputId::NotebookReplace => Some(&self.notebook_views.find.replace_input),
            InputId::Rename => self.rename.widget.as_ref().map(|widget| &widget.input),
            InputId::TrustedPath => self.trust_editor.edit.as_ref().map(|(_, input)| input),
            InputId::Dialog(index) => self.dialog_input(index).map(|input| &input.input),
        }
    }

    /// The input element with the keyboard focus.
    pub(super) fn focused_input(&self, window: &Window) -> Option<InputId> {
        self.input_ids().find(|id| self.input_focus(*id).is_focused(window))
    }

    /// Any input element in an IME composition: the IME owns the keys.
    pub(super) fn input_composing(&self) -> bool {
        self.input_ids().any(|id| self.input_view(id).marked.is_some())
    }

    fn input_ids(&self) -> impl Iterator<Item = InputId> + use<> {
        let dialog_inputs = self.dialogs.first().map_or(0, |shown| shown.inputs.len());
        INPUTS.into_iter().chain(SEARCH_FIELDS.map(InputId::Search)).chain(SEARCH_EDITOR_FIELDS.map(InputId::SearchEditor)).chain((0..dialog_inputs).map(InputId::Dialog))
    }

    /// Runs `edit` on the element's value and restarts the caret blink.
    pub(super) fn edit_input_box(&mut self, id: InputId, window: &mut Window, cx: &mut Context<Self>, edit: impl FnOnce(&mut InputBox)) -> Outcome {
        let view = self.input_view_mut(id);
        view.caret_moved = cx.background_executor().now();
        view.trailing = None;
        match id {
            InputId::QuickInput => {
                let before = self.quick_inputs.current().map(|input| input.input_box.value.clone());
                let outcome = self.with_current_quick_input(window, cx, |input| input.edit_input(edit));
                // quickInputBox.ts `hideHoverOnValueChange`: typing hides the hover a key down leaves.
                if self.quick_inputs.current().map(|input| &input.input_box.value) != before.as_ref() {
                    self.dismiss_hover(cx);
                }
                outcome
            }
            InputId::Explorer => {
                self.edit_explorer_input(edit, cx);
                Outcome::done()
            }
            InputId::ExplorerFind => {
                self.edit_explorer_find_input(edit, window, cx);
                Outcome::done()
            }
            InputId::OutlineFind => {
                self.edit_outline_find_input(edit, cx);
                Outcome::done()
            }
            InputId::DebugHoverFind => {
                self.edit_debug_hover_find_input(edit, cx);
                Outcome::done()
            }
            InputId::ReplFind => {
                self.edit_repl_find_input(edit, cx);
                Outcome::done()
            }
            InputId::Find | InputId::Replace => {
                self.edit_find_input(id, edit, window, cx);
                Outcome::done()
            }
            InputId::Search(field) => {
                self.edit_search_input(field, edit, window, cx);
                Outcome::done()
            }
            InputId::KeybindingsSearch => {
                self.edit_keybindings_search(edit, window, cx);
                Outcome::done()
            }
            InputId::KeybindingsWhen => {
                self.edit_when_input(edit, cx);
                Outcome::done()
            }
            InputId::SearchEditor(field) => {
                self.edit_search_editor_input(field, edit, window, cx);
                Outcome::done()
            }
            InputId::OutputFilter => {
                self.edit_output_filter(edit, window, cx);
                Outcome::done()
            }
            InputId::ProblemsFilter => {
                self.edit_problems_filter(edit, window, cx);
                Outcome::done()
            }
            InputId::ScmInput => {
                self.edit_scm_input(edit, window, cx);
                Outcome::done()
            }
            InputId::ExtensionsSearch => {
                self.edit_extensions_search(edit, window, cx);
                Outcome::done()
            }
            InputId::SettingsSearch => {
                self.edit_settings_search(edit, window, cx);
                Outcome::done()
            }
            InputId::SettingsValue => {
                self.edit_settings_value(edit, window, cx);
                Outcome::done()
            }
            InputId::ProfileName => {
                self.edit_profile_name(edit, cx);
                Outcome::done()
            }
            InputId::AppearanceName => {
                self.edit_appearance_name(edit, cx);
                Outcome::done()
            }
            InputId::IconSelectSearch => {
                self.edit_icon_select_search(edit, cx);
                Outcome::done()
            }
            InputId::SettingsListKey | InputId::SettingsListValue => {
                self.edit_settings_list_input(id == InputId::SettingsListKey, edit, cx);
                Outcome::done()
            }
            InputId::DebugView => {
                self.edit_debug_view_input(edit, cx);
                Outcome::done()
            }
            InputId::BreakpointWidget => {
                self.edit_breakpoint_widget_input(edit, cx);
                Outcome::done()
            }
            InputId::CommentsFilter => {
                self.edit_comments_filter(edit, window, cx);
                Outcome::done()
            }
            InputId::TestingFilter => {
                self.edit_testing_filter(edit, window, cx);
                Outcome::done()
            }
            InputId::DebugConsoleFilter => {
                self.edit_debug_console_filter(edit, window, cx);
                Outcome::done()
            }
            InputId::DebugConsole => {
                self.edit_debug_console_input(edit, cx);
                Outcome::done()
            }
            InputId::TerminalFind => {
                self.edit_terminal_find_input(edit, cx);
                Outcome::done()
            }
            InputId::NotebookFind | InputId::NotebookReplace => {
                self.edit_notebook_find_input(id, edit, cx);
                Outcome::done()
            }
            InputId::Rename => {
                if let Some(widget) = self.rename.widget.as_mut() {
                    edit(&mut widget.input);
                    cx.notify();
                }
                Outcome::done()
            }
            InputId::TrustedPath => {
                self.edit_trusted_path_input(edit, cx);
                Outcome::done()
            }
            InputId::Dialog(index) => {
                if let Some(input) = self.dialogs.first_mut().and_then(|shown| shown.inputs.get_mut(index)) {
                    edit(&mut input.input);
                    cx.notify();
                }
                Outcome::done()
            }
        }
    }

    /// Whether the focused `id`'s caret shows `since_moved` after an edit or move. Native carets blink at a 1s period; the
    /// inputs that are code editors with simpleEditorOptions.ts's `cursorBlinking` keep it under "solid", and in a
    /// screenshot as ref-screenshot's `editor.cursorBlinking: solid` does.
    pub(super) fn input_caret_on(&self, id: InputId, since_moved: Duration) -> bool {
        let code_editor = matches!(id, InputId::SettingsSearch | InputId::ExtensionsSearch | InputId::ScmInput | InputId::DebugConsole | InputId::BreakpointWidget);
        if code_editor && (self.input_carets_hidden || self.global_editor_option(&CURSOR_BLINKING) == "solid") {
            return true;
        }
        self.native_caret_on(since_moved)
    }

    /// Whether a native input's caret shows `since_moved` after an edit or move: a 1s blink, hidden in a screenshot.
    pub(super) fn native_caret_on(&self, since_moved: Duration) -> bool {
        !self.input_carets_hidden && (since_moved.as_millis() / 500) % 2 == 0
    }

    /// The caret blinks while the input has focus; a key restarts the blink.
    pub(super) fn blink_caret(&mut self, id: InputId, window: &mut Window, cx: &mut Context<Self>) {
        self.input_view_mut(id).caret_moved = cx.background_executor().now();
        self.input_view_mut(id).blink = Some(Self::caret_blink_task(window, cx));
    }

    /// Redraws every half of a caret's blink until the task is dropped.
    pub(super) fn caret_blink_task(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |workbench, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if workbench.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
    }

    /// The text commands of the focused input element by their editor ids (`MultiCommand`s fall back to the native input).
    pub(super) fn input_text_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<Outcome> {
        let id = self.focused_input(window)?;
        let selected = self.input_box(id)?.selected_text();
        let password = id == InputId::QuickInput && self.quick_inputs.current().is_some_and(|input| input.password);
        match command {
            "editor.action.clipboardCopyAction" | "editor.action.clipboardCutAction" if selected.is_empty() || password => return Some(Outcome::done()),
            "editor.action.clipboardCopyAction" | "editor.action.clipboardCutAction" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(selected)),
            _ => {}
        }
        let pasted = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        Some(self.edit_input_box(id, window, cx, |input| match command {
            "undo" => input.undo(false),
            "redo" => input.undo(true),
            "editor.action.selectAll" => input.select_all(),
            "editor.action.clipboardCutAction" => input.insert(None, ""),
            // The find widget's textareas and the SCM input editor keep the line breaks of what is pasted, a
            // single-line input drops them.
            "editor.action.clipboardPasteAction" if matches!(id, InputId::Find | InputId::Replace | InputId::ScmInput) => input.insert(None, &super::find_widget::textarea_value(&pasted)),
            "editor.action.clipboardPasteAction" => input.insert(None, &pasted.replace(['\r', '\n'], "")),
            _ => {}
        }))
    }

    /// Keys of the input element that no keybinding took: caret moves and deletes.
    fn input_key_down(&mut self, id: InputId, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        // findWidget.ts `_onFindInputKeyDown`: Ctrl+Enter no keybinding took inserts a line break.
        if matches!(id, InputId::Find | InputId::Replace) && keystroke.key == "enter" && modifiers == (Modifiers { control: true, ..Modifiers::default() }) {
            cx.stop_propagation();
            self.edit_input_box(id, window, cx, |input| input.insert(None, "\n"));
            return;
        }
        // scmInput.ts: the input is a code editor, where Enter and Shift+Enter type a line break; Ctrl/Cmd+Enter
        // is `scm.acceptInput`.
        if id == InputId::ScmInput && keystroke.key == "enter" && !modifiers.control && !modifiers.platform && !modifiers.alt && self.input_view(id).marked.is_none() {
            cx.stop_propagation();
            self.edit_input_box(id, window, cx, |input| input.insert(None, "\n"));
            return;
        }
        if self.input_view(id).marked.is_some() {
            return;
        }
        if modifiers.control {
            if let Some(edit) = ctrl_edit(&keystroke.key, modifiers) {
                cx.stop_propagation();
                self.edit_input_box(id, window, cx, edit);
            }
            return;
        }
        let word = modifiers.alt;
        let line = modifiers.platform;
        let motion = |back: bool| match (back, line, word) {
            (true, true, _) => Motion::Home,
            (false, true, _) => Motion::End,
            (true, false, true) => Motion::WordLeft,
            (false, false, true) => Motion::WordRight,
            (true, false, false) => Motion::Left,
            (false, false, false) => Motion::Right,
        };
        if let InputId::Search(field) = id
            && self.search_input_key(field, keystroke, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if let InputId::SearchEditor(field) = id
            && self.search_editor_input_key(field, keystroke, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if id == InputId::Explorer && self.explorer_input_key(&keystroke.key, window, cx) {
            cx.stop_propagation();
            return;
        }
        if id == InputId::TrustedPath && !modifiers.platform && !modifiers.alt && !modifiers.shift && self.trusted_path_input_key(&keystroke.key, window, cx) {
            cx.stop_propagation();
            return;
        }
        if id == InputId::ExplorerFind && self.explorer_find_input_key(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if id == InputId::OutlineFind && self.outline_find_input_key(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if id == InputId::DebugHoverFind && self.debug_hover_find_input_key(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if id == InputId::ReplFind && self.repl_find_input_key(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if matches!(id, InputId::SettingsListKey | InputId::SettingsListValue) && self.settings_list_input_key(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if matches!(id, InputId::Find | InputId::Replace) && self.find_input_key(id, keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if matches!(id, InputId::NotebookFind | InputId::NotebookReplace) && self.notebook_find_input_key(id, keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        let extend = modifiers.shift;
        let mut trailing = None;
        let edit: Box<dyn FnOnce(&mut InputBox)> = match keystroke.key.as_str() {
            "left" => Box::new(move |input| input.move_caret(motion(true), extend)),
            "right" => Box::new(move |input| input.move_caret(motion(false), extend)),
            "home" => Box::new(move |input| input.move_caret(Motion::Home, extend)),
            "end" => Box::new(move |input| input.move_caret(Motion::End, extend)),
            "up" if line => Box::new(move |input| input.move_caret(Motion::ValueStart, extend)),
            "down" if line => Box::new(move |input| input.move_caret(Motion::ValueEnd, extend)),
            "up" | "down" if self.input_box(id).is_some_and(|input| input.value.contains('\n')) => {
                let Some((target, after)) = self.input_vertical_target(id, keystroke.key == "down") else { return };
                trailing = after.then_some(target);
                Box::new(move |input| input.selection = if extend { (input.selection.0, target) } else { (target, target) })
            }
            "backspace" => Box::new(move |input| input.delete(motion(true))),
            "delete" => Box::new(move |input| input.delete(motion(false))),
            // Tab moves the focus between the widget's controls; the input is the only one the port draws focusable.
            "tab" => Box::new(|_| {}),
            _ => return,
        };
        cx.stop_propagation();
        self.edit_input_box(id, window, cx, edit);
        if trailing.is_some() {
            self.input_view_mut(id).trailing = trailing;
        }
    }

    /// A press in the input text puts the caret there; a double press selects the word, a triple one all.
    fn input_mouse_down(&mut self, id: InputId, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.input_focus(id).clone(), cx);
        // A click in the quick input box moves the DOM focus there from the list.
        if let (InputId::QuickInput, Some(input)) = (id, self.quick_inputs.current_mut()) {
            input.list_focused = false;
        }
        let (index, trailing) = self.input_view(id).text.borrow().hit_test(f32::from(event.position.x), f32::from(event.position.y));
        self.input_view_mut(id).selecting = true;
        let extend = event.modifiers.shift;
        let clicks = event.click_count;
        self.edit_input_box(id, window, cx, |input| match clicks {
            1 if extend => input.selection.1 = index,
            1 => input.selection = (index, index),
            2 => input.select_word_at(index),
            _ => input.select_all(),
        });
        self.input_view_mut(id).trailing = (clicks == 1 && trailing).then_some(index);
    }

    fn input_mouse_move(&mut self, id: InputId, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input_view(id).selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let (index, trailing) = self.input_view(id).text.borrow().hit_test(f32::from(event.position.x), f32::from(event.position.y));
        self.edit_input_box(id, window, cx, |input| input.selection.1 = index);
        self.input_view_mut(id).trailing = trailing.then_some(index);
    }

    /// Up and Down in a textarea: the caret goes to the closest x on the line above or below, past the first or
    /// last line to the value's start or end.
    fn input_vertical_target(&self, id: InputId, down: bool) -> Option<(usize, bool)> {
        let input = self.input_box(id)?;
        let text = self.input_view(id).text.borrow();
        let (row, line, byte) = text.line_of(input.selection.1)?;
        let x = f32::from(line.geometry.caret(byte, self.input_view(id).trailing == Some(input.selection.1)) + text.bounds.origin.x) - text.scroll;
        let target = match (down, row) {
            (false, 0) => return Some((0, false)),
            (true, row) if row + 1 == text.lines.len() => return Some((input.len(), true)),
            (true, row) => row + 1,
            (false, row) => row - 1,
        };
        Some(text.hit_test(x, text.top + (target as f32 + 0.5) * text.line_height))
    }

    /// The input handler's view of the value: UTF-16 offsets.
    pub(super) fn input_text_for_range(&self, id: InputId, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>) -> Option<String> {
        let units: Vec<u16> = self.input_box(id)?.value.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted_range = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    pub(super) fn input_selected_range(&self, id: InputId) -> Option<UTF16Selection> {
        let input = self.input_box(id)?;
        let (anchor, head) = (chars_to_utf16(&input.value, input.selection.0), chars_to_utf16(&input.value, input.selection.1));
        Some(UTF16Selection { range: anchor.min(head)..anchor.max(head), reversed: head < anchor })
    }

    /// Text queries can arrive before the IME's new marked string has painted.
    fn measured_input(&self, id: InputId, window: &Window) -> Option<(std::cell::Ref<'_, InputText>, &InputBox)> {
        let input = self.input_box(id)?;
        let view = self.input_view(id);
        let mut layout = view.text.borrow_mut();
        let mut style = layout.style.clone()?;
        style.font_generation = window.text_system().font_generation();
        if id == InputId::QuickInput {
            style.password = self.quick_inputs.current()?.password;
        }
        let display = InputDisplay::new(input, view, style.password);
        let bounds = layout.bounds;
        layout.arrange(&display, style, bounds, window);
        drop(layout);
        Some((view.text.borrow(), input))
    }

    pub(super) fn input_bounds_for_range(&self, id: InputId, range: Range<usize>, window: &Window) -> Option<gpui::Bounds<Pixels>> {
        let (layout, input) = self.measured_input(id, window)?;
        let start = utf16_to_chars(&input.value, range.start);
        let (row, line, byte) = layout.line_of(start)?;
        let end = utf16_to_chars(&input.value, range.end);
        let (last, _, end_byte) = layout.line_of(end)?;
        let end_byte = if last == row { end_byte } else { line.shaped.len() };
        let x = line.geometry.caret(byte, start == end && self.input_view(id).trailing == Some(start));
        // The platform asks for one rectangle. Keep the first logical edge
        // in its own fragment when a selection crosses a direction change.
        let span = line.geometry.ranges(byte..end_byte).into_iter().find(|span| span.start <= x && x <= span.end).unwrap_or(x..x + px(1.));
        let origin = point(layout.bounds.origin.x - px(layout.scroll) + span.start, px(layout.top + row as f32 * layout.line_height));
        Some(gpui::Bounds::new(origin, size(span.end - span.start, px(layout.line_height))))
    }

    pub(super) fn input_character_index_for_point(&self, id: InputId, position: gpui::Point<Pixels>, window: &Window) -> Option<usize> {
        let (layout, input) = self.measured_input(id, window)?;
        if !layout.bounds.contains(&position) {
            return None;
        }
        let (index, _) = layout.hit_test(position.x.into(), position.y.into());
        Some(chars_to_utf16(&input.value, index))
    }

    /// Typed text and IME composition; marked text replaces the previous marked text and stays marked.
    pub(super) fn input_replace(&mut self, id: InputId, range: Option<Range<usize>>, text: &str, mark: bool, new_selected_range: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input_box(id) else { return };
        let range = range.or(self.input_view(id).marked.clone()).map(|range| utf16_to_chars(&input.value, range.start)..utf16_to_chars(&input.value, range.end));
        let start = range.as_ref().map_or(input.selected_range().start, |range| range.start);
        let start_utf16 = chars_to_utf16(&input.value, start);
        self.input_view_mut(id).marked = (mark && !text.is_empty()).then(|| start_utf16..start_utf16 + text.encode_utf16().count());
        self.edit_input_box(id, window, cx, |input| {
            input.insert(range, text);
            if mark && let Some(selected) = new_selected_range {
                input.select(start + utf16_to_chars(text, selected.start), start + utf16_to_chars(text, selected.end));
            }
        });
    }

    /// The input element: the value (or placeholder) with its selection, marked text and caret.
    pub(super) fn input_text(&self, id: InputId, look: InputLook, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.input_view(id);
        let password = look.password;
        let display = InputDisplay::new(self.input_box(id).unwrap_or(&InputBox::default()), view, password);
        let placeholder = look.placeholder.filter(|_| display.value.is_empty());
        let text_color = if id == InputId::AppearanceName {
            self.appearance_editor_name_text_color().unwrap_or_else(|| self.foreground_or("input.foreground"))
        } else {
            self.foreground_or("input.foreground")
        };
        let placeholder_color = self.color("input.placeholderForeground");
        let selection_color = self.color(if look.focused { "selection.background" } else { "editor.inactiveSelectionBackground" });
        let selection_color = if self.theme.color("selection.background").is_some() { selection_color } else { self.color("editor.selectionBackground") };
        let caret_on = look.focused && self.input_caret_on(id, cx.background_executor().now().saturating_duration_since(view.caret_moved));
        // A Monaco cursor is `lineHeight` tall; these inputs' elements are one editor line.
        let full_height_caret = matches!(id, InputId::SettingsSearch | InputId::DebugConsole);
        // The distance between the lines of a value that holds several: the SCM input editor's `lineHeight`, else the
        // find widget's textarea's 19px.
        let multiline_height = px(if id == InputId::ScmInput { self.scm_input_line_height() } else { 19. });
        // scmInput.ts: the SCM input is a code editor, so its first line, caret and placeholder sit at the 2px top
        // padding whatever the field's height, and stay there when a line is added.
        let top_aligned = id == InputId::ScmInput;
        let layout = view.text.clone();
        let focus = self.input_focus(id).clone();
        let workbench = cx.entity();
        div()
            .id(match id {
                InputId::QuickInput => gpui::ElementId::from("quick-input-text"),
                InputId::Explorer => "explorer-input-text".into(),
                InputId::ExplorerFind => "explorer-find-input-text".into(),
                InputId::OutlineFind => "outline-find-input-text".into(),
                InputId::DebugHoverFind => "debug-hover-find-input-text".into(),
                InputId::ReplFind => "repl-find-input-text".into(),
                InputId::Find => "find-input-text".into(),
                InputId::Replace => "replace-input-text".into(),
                InputId::Search(field) => ("search-input-text", field as usize).into(),
                InputId::KeybindingsSearch => "keybindings-search-text".into(),
                InputId::KeybindingsWhen => "keybindings-when-text".into(),
                InputId::SearchEditor(field) => ("search-editor-input-text", field as usize).into(),
                InputId::OutputFilter => "output-filter-text".into(),
                InputId::ProblemsFilter => "problems-filter-text".into(),
                InputId::ScmInput => "scm-input-text".into(),
                InputId::ExtensionsSearch => "extensions-search-text".into(),
                InputId::SettingsSearch => "settings-search-text".into(),
                InputId::SettingsValue => "settings-value-text".into(),
                InputId::ProfileName => "profile-name-text".into(),
                InputId::AppearanceName => "appearance-name-text".into(),
                InputId::IconSelectSearch => "icon-select-search-text".into(),
                InputId::SettingsListKey => "settings-list-key-text".into(),
                InputId::SettingsListValue => "settings-list-value-text".into(),
                InputId::DebugView => "debug-view-input-text".into(),
                InputId::BreakpointWidget => "breakpoint-widget-input-text".into(),
                InputId::CommentsFilter => "comments-filter-text".into(),
                InputId::TestingFilter => "testing-filter-text".into(),
                InputId::DebugConsoleFilter => "debug-console-filter-text".into(),
                InputId::DebugConsole => "debug-console-input-text".into(),
                InputId::TerminalFind => "terminal-find-text".into(),
                InputId::NotebookFind => "notebook-find-text".into(),
                InputId::NotebookReplace => "notebook-replace-text".into(),
                InputId::Rename => "rename-input-text".into(),
                InputId::TrustedPath => "trusted-path-input-text".into(),
                InputId::Dialog(index) => ("dialog-input-text", index).into(),
            })
            .flex_1()
            .h_full()
            .overflow_hidden()
            // inputBox.css: the input element has the text cursor.
            .cursor_text()
            // The find widget of a code editor without the focus shares the focused one's handles (find_widget.rs `sibling`).
            .when(!(matches!(id, InputId::Find | InputId::Replace) && self.editor_groups.drawing_inactive), |input| input.track_focus(&focus))
            .on_key_down(cx.listener(move |workbench, event, window, cx| workbench.input_key_down(id, event, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |workbench, event, window, cx| workbench.input_mouse_down(id, event, window, cx)))
            .on_mouse_move(cx.listener(move |workbench, event, window, cx| workbench.input_mouse_move(id, event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(move |workbench, _, _, _| workbench.input_view_mut(id).selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |workbench, _, _, _| workbench.input_view_mut(id).selecting = false))
            .child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let font: Font = window.text_style().font();
                        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
                        let line_height = px(18.);
                        let origin_y = bounds.origin.y + (bounds.size.height - line_height) / 2.;
                        if let Some(placeholder) = placeholder {
                            let shape = |text: String, window: &mut Window| {
                                let run = TextRun { len: text.len(), font: font.clone(), color: placeholder_color.into(), background_color: None, underline: None, strikethrough: None };
                                window.text_system().shape_line(text.into(), font_size, &[run], None)
                            };
                            // inputBox.css `text-overflow: ellipsis` on the placeholder.
                            let mut line = shape(placeholder.clone(), window);
                            let mut kept: Vec<char> = placeholder.chars().collect();
                            while line.width > bounds.size.width && !kept.is_empty() {
                                kept.pop();
                                line = shape(format!("{}\u{2026}", kept.iter().collect::<String>()), window);
                            }
                            let (top, height) = if top_aligned { (bounds.origin.y + px(2.), multiline_height) } else { (origin_y, line_height) };
                            let _ = line.paint(point(bounds.origin.x, top), height, gpui::TextAlign::Left, None, window, cx);
                        }
                        let style = InputStyle { font, font_size, font_generation: window.text_system().font_generation(), color: text_color.into(), password, top_aligned, multiline_height };
                        let mut text = layout.borrow_mut();
                        let (caret_row, caret_x) = text.arrange(&display, style, bounds, window);
                        let left = bounds.origin.x - px(text.scroll);
                        let line_height = px(text.line_height);
                        let selection = &display.selection;
                        for (row, line) in text.lines.iter().enumerate() {
                            let row_top = px(text.top + row as f32 * text.line_height);
                            let start = line.byte_start;
                            let end = start + line.shaped.len();
                            if !selection.is_empty() && selection.start < end && selection.end > start {
                                let range = selection.start.max(start) - start..selection.end.min(end) - start;
                                for span in line.geometry.ranges(range) {
                                    window.paint_quad(fill(gpui::Bounds::new(point(left + span.start, row_top), size(span.end - span.start, line_height)), selection_color));
                                }
                            }
                            let _ = line.shaped.paint(point(left, row_top), line_height, gpui::TextAlign::Left, None, window, cx);
                        }
                        if caret_on && selection.is_empty() {
                            let caret_top = px(text.top + caret_row as f32 * text.line_height);
                            let (caret_y, caret_height) = if full_height_caret && !top_aligned && text.lines.len() == 1 { (bounds.origin.y, bounds.size.height) } else { (caret_top, line_height) };
                            window.paint_quad(fill(gpui::Bounds::new(point(left + px(caret_x), caret_y), size(px(1.), caret_height)), text_color));
                        }
                        drop(text);
                        window.handle_input(&focus, ElementInputHandler::new(bounds, workbench), cx);
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
impl Workbench {
    /// The window y of an input's first line and its glyphs' font size, as last drawn.
    pub(super) fn input_first_line(&self, id: InputId) -> (f32, f32) {
        let text = self.input_view(id).text.borrow();
        (text.top, text.lines.first().map_or(0., |line| f32::from(line.shaped.font_size)))
    }
}

/// The char offset of a UTF-16 offset into `text`; an offset inside a surrogate pair rounds up.
pub fn utf16_to_chars(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (index, c) in text.chars().enumerate() {
        if units >= offset {
            return index;
        }
        units += c.len_utf16();
    }
    text.chars().count()
}

pub fn chars_to_utf16(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf16).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbench::goto_symbol::tests::{open, run};

    #[test]
    fn masked_positions_use_display_bytes_but_ime_offsets_use_the_value() {
        let mut input = InputBox::new("a😀中".into());
        input.select(2, 3);
        let view = InputView { marked: Some(1..3), ..InputView::default() };
        let display = InputDisplay::new(&input, &view, true);
        assert_eq!(display.value, "•••");
        assert_eq!(display.selection, "••".len().."•••".len());
        assert_eq!(display.marked, Some("•".len().."••".len()));
    }

    #[gpui::test]
    fn ime_bounds_and_hit_testing_follow_the_current_input_before_repaint(cx: &mut gpui::TestAppContext) {
        let (workbench, cx, _, _) = open(cx, "input-box-geometry", "a");
        run(&workbench, cx, "actions.find");
        workbench.update_in(cx, |workbench, window, cx| {
            let id = InputId::Find;
            workbench.input_replace(id, Some(0..usize::MAX), "A😀", false, None, window, cx);
            workbench.input_replace(id, None, "中文", true, Some(1..1), window, cx);
            assert_eq!(workbench.input_selected_range(id).unwrap().range, 4..4);
            assert_eq!(workbench.input_view(id).marked, Some(3..5));
            let last = workbench.input_bounds_for_range(id, 4..5, window).unwrap();
            let caret = workbench.input_bounds_for_range(id, 4..4, window).unwrap();
            assert_eq!(last.origin.x, caret.origin.x);
            assert!(last.size.width > px(0.));
            for (fraction, index) in [(0.25_f32, 4), (0.75, 5)] {
                let position = last.origin + point(last.size.width * fraction, last.size.height * 0.5);
                assert_eq!(workbench.input_character_index_for_point(id, position, window), Some(index));
            }
        });
    }
}
