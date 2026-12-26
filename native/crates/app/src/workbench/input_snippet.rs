//! snippetController2.ts in the inputs that are code editors upstream and that the port draws itself (`snippet_input`): an
//! inserted snippet's session, which follows the input's edits, and the moves between its placeholders. An input has one
//! cursor, so the other placeholders of the current index take the text of the one it is in.

use gpui::{AnyElement, BoxShadow, Context, MouseButton, ScrollEvent, Window, deferred, div, point, prelude::*, px};
use serde_json::json;

use super::Workbench;
use super::input_box_view::InputId;
use super::snippet_actions::snippet_input;
use crate::commands::Outcome;
use crate::editor::snippet_session::{Inserted, SnippetSession};
use crate::editor::{Indentation, Position, Selection, SnippetText, end_of, text_between};
use crate::input_box::InputBox;
use crate::symbol_icons::completion_kind_icon;

#[cfg(test)]
mod tests;

const CHOICE_MAX_VISIBLE: usize = 12;
const CHOICE_WIDTH: f32 = 240.;
const CHOICE_RADIUS: f32 = 8.;
const CHOICE_ROW_HEIGHT: f32 = 17.;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct InputSnippetChoice {
    pub(super) options: Vec<String>,
    pub(super) selected: usize,
    pub(super) top: usize,
}

impl InputSnippetChoice {
    fn select(&mut self, delta: isize, wrap: bool) {
        if self.options.is_empty() {
            return;
        }
        let count = self.options.len() as isize;
        let target = self.selected as isize + delta;
        self.selected = if wrap { target.rem_euclid(count) } else { target.clamp(0, count - 1) } as usize;
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + CHOICE_MAX_VISIBLE {
            self.top = self.selected + 1 - CHOICE_MAX_VISIBLE;
        }
    }
}

#[derive(Clone, Copy)]
enum ChoiceCommand {
    Trigger,
    Accept,
    Hide,
    Select(isize, bool),
}

pub(super) struct InputSnippet {
    session: SnippetSession,
    /// The input's value as the session knows it: a value set from elsewhere ends it (`onDidChangeModelContent`'s `isFlush`).
    value: String,
    choice: Option<InputSnippetChoice>,
    choice_shown: Option<(Position, Position)>,
}

fn lines(value: &str) -> Vec<String> {
    value.split('\n').map(str::to_owned).collect()
}

/// The position of char `offset` of `value`.
fn position(value: &str, offset: usize) -> Position {
    end_of(Position::new(0, 0), &value.chars().take(offset).collect::<String>())
}

fn offset(value: &str, position: Position) -> usize {
    value.split('\n').take(position.line).map(|line| line.chars().count() + 1).sum::<usize>() + position.column
}

fn select(input: &mut InputBox, selections: &[Selection]) {
    if let Some(selection) = selections.first() {
        input.selection = (offset(&input.value, selection.anchor), offset(&input.value, selection.head));
    }
}

impl InputSnippet {
    /// `_doInsert`: the snippet replaces the input's selection and a session starts on its placeholders, or it joins the
    /// one `running`.
    fn insert(running: Option<InputSnippet>, input: &mut InputBox, text: &SnippetText) -> Option<InputSnippet> {
        input.push_undo_stop();
        let version = input.undo_depth();
        let range = input.selected_range();
        let (start, end) = (position(&input.value, range.start), position(&input.value, range.end));
        let running = running.filter(|snippet| snippet.value == input.value);
        input.insert(None, &text.text);
        input.push_undo_stop();
        let inserted = [Inserted { start, text: &text.text, stops: &text.stops, choices: &text.choices, transforms: &text.transforms, line_indent: &text.line_indent }];
        let session = match running {
            Some(InputSnippet { mut session, .. }) => {
                session.track(start, end, &text.text);
                let trivial = text.stops.iter().all(|(index, _)| *index == 0);
                if !trivial && session.merge(&inserted) {
                    select(input, &session.selections());
                }
                session
            }
            None if text.stops.is_empty() => return None,
            None => {
                let mut session = SnippetSession::new(&inserted, version);
                let selections = session.move_to(true);
                select(input, &selections);
                session
            }
        };
        InputSnippet { session, value: String::new(), choice: None, choice_shown: None }.update_state(input)
    }

    /// Runs an edit or a caret move of the input and follows it; `None` when it ends the session.
    fn follow(mut self, input: &mut InputBox, edit: impl FnOnce(&mut InputBox)) -> Option<InputSnippet> {
        let known = input.value == self.value;
        edit(input);
        if !known {
            return None;
        }
        if input.value != self.value {
            self.track_edit(input)?;
        }
        self.update_state(input)
    }

    /// The edit that turned the known value into the input's moves the placeholders, and the current index's other
    /// placeholders take the text of the one with the caret.
    fn track_edit(&mut self, input: &mut InputBox) -> Option<()> {
        let (old, new): (Vec<char>, Vec<char>) = (self.value.chars().collect(), input.value.chars().collect());
        // The caret is after what typing, pasting or deleting wrote; undo may have put it anywhere.
        let caret = input.selection.1;
        let after = new.len() - caret;
        let (old_end, new_end) = match old.len().checked_sub(after) {
            Some(old_end) if old[old_end..] == new[caret..] => (old_end, caret),
            _ if self.session.selections().len() > 1 => return self.track_repeated_edit(&old, &new).then_some(()),
            _ => {
                let same = old.iter().rev().zip(new.iter().rev()).take_while(|(old, new)| old == new).count();
                (old.len() - same, new.len() - same)
            }
        };
        let start = old[..old_end].iter().zip(&new[..new_end]).take_while(|(old, new)| old == new).count();
        self.session.track(position(&self.value, start), position(&self.value, old_end), &new[start..new_end].iter().collect::<String>());

        let caret = position(&input.value, caret);
        let Some(source) = self.session.selections().iter().position(|range| range.anchor <= caret && caret <= range.head) else { return Some(()) };
        let text = |session: &SnippetSession, input: &InputBox, index: usize| {
            let range = session.selections()[index];
            (range, text_between(&lines(&input.value), range.anchor, range.head))
        };
        let (_, typed) = text(&self.session, input, source);
        for index in (0..self.session.selections().len()).filter(|index| *index != source) {
            let (range, shown) = text(&self.session, input, index);
            if shown != typed {
                input.replace_too(offset(&input.value, range.anchor)..offset(&input.value, range.head), &typed);
                self.session.track(range.anchor, range.head, &typed);
            }
        }
        Some(())
    }

    /// Reconciles an undo or redo that changed every repeated placeholder of the current stop identically.
    fn track_repeated_edit(&mut self, old: &[char], new: &[char]) -> bool {
        let mut ranges: Vec<(usize, usize, Selection)> = self
            .session
            .selections()
            .into_iter()
            .map(|sel| (offset(&self.value, sel.anchor), offset(&self.value, sel.head), sel))
            .collect();
        ranges.sort_by_key(|(start, _, _)| *start);
        let placeholder_len: usize = ranges.iter().map(|(start, end, _)| end - start).sum();
        let Some(fixed_len) = old.len().checked_sub(placeholder_len) else { return false };
        let Some(replaced_total) = new.len().checked_sub(fixed_len) else { return false };
        if replaced_total % ranges.len() != 0 {
            return false;
        }
        let each_len = replaced_total / ranges.len();
        let mut old_pos = 0;
        let mut new_pos = 0;
        let mut replacement: Option<&[char]> = None;
        for &(start, end, _) in &ranges {
            let fixed = &old[old_pos..start];
            if new_pos + fixed.len() > new.len() || &new[new_pos..new_pos + fixed.len()] != fixed {
                return false;
            }
            new_pos += fixed.len();
            if new_pos + each_len > new.len() {
                return false;
            }
            let slice = &new[new_pos..new_pos + each_len];
            match replacement {
                Some(prev) if prev != slice => return false,
                None => replacement = Some(slice),
                _ => {}
            }
            new_pos += each_len;
            old_pos = end;
        }
        if &old[old_pos..] != &new[new_pos..] {
            return false;
        }
        let text: String = replacement.unwrap_or_default().iter().collect();
        for (_, _, sel) in ranges.into_iter().rev() {
            self.session.track(sel.anchor, sel.head, &text);
        }
        true
    }

    /// `next` and `prev`: the transforms of the placeholders being left, then the next ones' selection.
    fn step(mut self, input: &mut InputBox, forward: bool, indentation: Indentation) -> Option<InputSnippet> {
        if input.value != self.value {
            return None;
        }
        let value_lines = lines(&input.value);
        let mut edits = self.session.transform_edits(&value_lines, indentation);
        edits.retain(|(start, end, text)| text_between(&value_lines, *start, *end) != *text);
        edits.sort_by_key(|(start, ..)| std::cmp::Reverse(*start));
        input.push_undo_stop();
        for (index, (start, end, text)) in edits.into_iter().enumerate() {
            let range = offset(&input.value, start)..offset(&input.value, end);
            match index {
                0 => input.insert(Some(range), &text),
                _ => input.replace_too(range, &text),
            }
            self.session.track(start, end, &text);
        }
        input.push_undo_stop();
        let selections = self.session.move_to(forward);
        select(input, &selections);
        self.update_state(input)
    }

    /// `_updateState`: undoing the insert, reaching the last placeholder or leaving the placeholders ends the session.
    fn update_state(mut self, input: &mut InputBox) -> Option<InputSnippet> {
        if input.undo_depth() == self.session.version || !self.session.has_placeholder() {
            return None;
        }
        let selection = Selection { anchor: position(&input.value, input.selection.0), head: position(&input.value, input.selection.1) };
        if self.session.is_at_last() || !self.session.selections_within(&[selection]) {
            input.push_undo_stop();
            return None;
        }
        self.value.clone_from(&input.value);
        match self.session.active_choice() {
            Some((options, start, end)) => {
                let range = (start, end);
                if self.choice_shown != Some(range) {
                    self.choice_shown = Some(range);
                    self.choice = Some(InputSnippetChoice { options: options.to_vec(), selected: 0, top: 0 });
                }
            }
            None => {
                self.choice_shown = None;
                self.choice = None;
            }
        }
        Some(self)
    }

    pub(super) fn active_choice(&self) -> Option<&InputSnippetChoice> {
        self.choice.as_ref()
    }

    fn show_choice(&mut self, value: &str) {
        if let Some((options, start, end)) = self.session.active_choice() {
            let typed = text_between(&lines(value), start, end);
            let selected = if typed.is_empty() {
                0
            } else {
                let needle = typed.to_lowercase();
                options
                    .iter()
                    .position(|option| option.as_str() == typed.as_str())
                    .or_else(|| options.iter().position(|option| option.to_lowercase().starts_with(&needle)))
                    .or_else(|| options.iter().position(|option| option.to_lowercase().contains(&needle)))
                    .unwrap_or(0)
            };
            let top = if selected >= CHOICE_MAX_VISIBLE { selected + 1 - CHOICE_MAX_VISIBLE } else { 0 };
            self.choice_shown = Some((start, end));
            self.choice = Some(InputSnippetChoice { options: options.to_vec(), selected, top });
        }
    }

    fn hide_choice(&mut self) {
        self.choice = None;
    }

    fn select_choice(&mut self, delta: isize, wrap: bool) {
        if let Some(choice) = &mut self.choice {
            choice.select(delta, wrap);
        }
    }

    fn choice_replacement(&self, input: &InputBox, index: Option<usize>) -> Option<(std::ops::Range<usize>, String)> {
        let choice = self.choice.as_ref()?;
        let option = choice.options.get(index.unwrap_or(choice.selected))?.clone();
        let (_, start, end) = self.session.active_choice()?;
        Some((offset(&input.value, start)..offset(&input.value, end), option))
    }

    /// The placeholders to draw as char ranges of the value, each with whether it is the final one.
    pub(super) fn placeholders(&self) -> Vec<(std::ops::Range<usize>, bool)> {
        self.session.placeholders().map(|(placeholder, _)| (offset(&self.value, placeholder.start)..offset(&self.value, placeholder.end), placeholder.is_final)).collect()
    }
}

impl Workbench {
    /// The focused input when it has its own `SnippetController2`: the snippet commands are its, not the active editor's.
    pub(super) fn focused_snippet_input(&self, window: &Window) -> Option<InputId> {
        self.focused_input(window).and_then(snippet_input).map(|(id, _)| id)
    }

    /// The session running in `id`.
    pub(super) fn input_snippet(&self, id: InputId) -> Option<&InputSnippet> {
        let value = &self.input_box(id)?.value;
        self.input_view(id).snippet.as_ref().filter(|snippet| snippet.value == *value)
    }

    fn apply_snippet_edit(
        &mut self,
        id: InputId,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(Option<InputSnippet>, &mut InputBox) -> Option<InputSnippet>,
    ) -> crate::commands::Outcome {
        if id == InputId::DebugConsole {
            self.input_view_mut(id).caret_moved = cx.background_executor().now();
            self.input_view_mut(id).row_end = None;
            let snippet = self.debug_console.input_view.snippet.take();
            let before = self.debug_console.input.len();
            let next = edit(snippet, &mut self.debug_console.input);
            self.debug_console.input_view.snippet = next;
            let input = &self.debug_console.input;
            let typed = (input.len() == before + 1).then(|| input.value.chars().nth(input.selection.1.wrapping_sub(1))).flatten();
            self.update_repl_suggest(typed, cx);
            cx.notify();
            return crate::commands::Outcome::done();
        }
        let snippet = self.input_view_mut(id).snippet.take();
        let mut next = None;
        let outcome = self.apply_input_edit(id, window, cx, |input| next = edit(snippet, input));
        self.input_view_mut(id).snippet = next;
        outcome
    }

    /// An edit or caret move of an input, which its snippet session follows.
    pub(super) fn edit_input_box(&mut self, id: InputId, window: &mut Window, cx: &mut Context<Self>, edit: impl FnOnce(&mut InputBox)) -> crate::commands::Outcome {
        if self.input_view(id).snippet.is_none() {
            return self.apply_input_edit(id, window, cx, edit);
        }
        self.apply_snippet_edit(id, window, cx, |snippet, input| snippet.and_then(|snippet| snippet.follow(input, edit)))
    }

    pub(super) fn insert_expanded_snippet(&mut self, id: InputId, text: &SnippetText, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_snippet_edit(id, window, cx, |running, input| InputSnippet::insert(running, input, text));
        cx.notify();
    }

    pub(super) fn move_input_snippet(&mut self, id: InputId, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_view(id).snippet.is_none() {
            return;
        }
        let indentation = self.snippet_input_indentation(id);
        self.apply_snippet_edit(id, window, cx, |snippet, input| snippet.and_then(|snippet| snippet.step(input, forward, indentation)));
        cx.notify();
    }

    /// The context keys of a focused input's own controller, over the active editor's.
    pub(super) fn input_snippet_context(&self, window: &Window, context: &mut crate::contextkey::KeyContext) {
        let Some(id) = self.focused_snippet_input(window) else { return };
        let snippet = self.input_snippet(id);
        let session = snippet.map(|snippet| &snippet.session);
        super::snippet_controller::insert_snippet_keys(context, session);
        if session.is_some() {
            // The snippet keys' bindings need them. The SCM input has `textInputFocus` only here: the port's other
            // commands under it act on the active editor.
            context.insert("textInputFocus".into(), json!(true));
            context.insert("editorHasSelection".into(), json!(self.input_box(id).is_some_and(|input| !input.selected_range().is_empty())));
        }
        if let Some(choice) = snippet.and_then(InputSnippet::active_choice) {
            context.insert("suggestWidgetVisible".into(), json!(true));
            context.insert("suggestWidgetHasFocusedSuggestion".into(), json!(true));
            context.insert("suggestWidgetMultipleSuggestions".into(), json!(choice.options.len() > 1));
            context.insert("suggestionMakesTextEdit".into(), json!(true));
            let accept_on_enter = id != InputId::DebugConsole || self.setting("debug.console.acceptSuggestionOnEnter") == "on";
            context.insert("acceptSuggestionOnEnter".into(), json!(accept_on_enter));
            context.insert("historyNavigationForwardsEnabled".into(), json!(false));
            context.insert("historyNavigationBackwardsEnabled".into(), json!(false));
        }
    }

    pub(super) fn register_input_snippet_choice_commands(&mut self) {
        let page = CHOICE_MAX_VISIBLE as isize - 1;
        let commands = [
            ("editor.action.triggerSuggest", ChoiceCommand::Trigger),
            ("acceptSelectedSuggestion", ChoiceCommand::Accept),
            ("hideSuggestWidget", ChoiceCommand::Hide),
            ("selectNextSuggestion", ChoiceCommand::Select(1, true)),
            ("selectPrevSuggestion", ChoiceCommand::Select(-1, true)),
            ("selectNextPageSuggestion", ChoiceCommand::Select(page, false)),
            ("selectPrevPageSuggestion", ChoiceCommand::Select(-page, false)),
        ];
        for (id, command) in commands {
            let previous = self.commands.get(id);
            self.commands.register(id, move |workbench, args, window, cx| {
                let target = workbench.focused_snippet_input(window).filter(|&input_id| match command {
                    ChoiceCommand::Trigger => workbench.input_snippet(input_id).is_some_and(|snippet| snippet.session.active_choice().is_some()),
                    _ => workbench.input_snippet(input_id).and_then(InputSnippet::active_choice).is_some(),
                });
                let Some(input_id) = target else {
                    return previous.as_ref().map_or_else(Outcome::done, |handler| handler(workbench, args, window, cx));
                };
                match command {
                    ChoiceCommand::Trigger => {
                        let value = workbench.input_box(input_id).map(|input| input.value.clone());
                        if let (Some(value), Some(snippet)) = (value, workbench.input_view_mut(input_id).snippet.as_mut()) {
                            snippet.show_choice(&value);
                        }
                    }
                    ChoiceCommand::Accept => workbench.accept_input_snippet_choice(input_id, None, window, cx),
                    ChoiceCommand::Hide => {
                        if let Some(snippet) = workbench.input_view_mut(input_id).snippet.as_mut() {
                            snippet.hide_choice();
                        }
                    }
                    ChoiceCommand::Select(delta, wrap) => {
                        if let Some(snippet) = workbench.input_view_mut(input_id).snippet.as_mut() {
                            snippet.select_choice(delta, wrap);
                        }
                    }
                }
                cx.notify();
                Outcome::done()
            });
        }
    }

    pub(super) fn accept_input_snippet_choice(&mut self, id: InputId, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((range, option)) = self.input_box(id).and_then(|input| self.input_snippet(id)?.choice_replacement(input, index)) else { return };
        if let Some(snippet) = self.input_view_mut(id).snippet.as_mut() {
            snippet.hide_choice();
        }
        self.edit_input_box(id, window, cx, |input| input.insert(Some(range), &option));
        self.move_input_snippet(id, true, window, cx);
    }

    pub(super) fn input_snippet_choice_widget(&self, id: InputId, text_left: f32, anchor_height: f32, above: bool, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.focused_snippet_input(window) != Some(id) {
            return None;
        }
        let choice = self.input_snippet(id)?.active_choice()?;
        let input = self.input_box(id)?;
        let left = text_left + self.input_view(id).x_of_char(&input.value, input.selection.1);
        let (codicon, icon_color) = completion_kind_icon(13);
        let rows = choice.options.iter().enumerate().skip(choice.top).take(CHOICE_MAX_VISIBLE).map(|(index, option)| {
            let selected = index == choice.selected;
            let foreground = match selected {
                true => self.color("editorSuggestWidget.selectedForeground"),
                false => self.color("editorSuggestWidget.foreground"),
            };
            let icon_color = match (selected, icon_color) {
                (true, _) => self.theme.color("editorSuggestWidget.selectedIconForeground").unwrap_or(foreground),
                (false, Some(key)) => self.foreground_or(key),
                (false, None) => foreground,
            };
            div()
                .id(("input-snippet-choice", index))
                .h(px(CHOICE_ROW_HEIGHT))
                .pl(px(2.))
                .pr(px(10.))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .overflow_hidden()
                .cursor_pointer()
                .text_color(foreground)
                .when(selected, |row| row.bg(self.color("editorSuggestWidget.selectedBackground")))
                .child(div().flex_none().mr(px(4.)).child(self.icon(codicon, 16., 16., icon_color)))
                .child(option.clone())
                .on_mouse_down(MouseButton::Left, cx.listener(move |workbench, _, window, cx| {
                    cx.stop_propagation();
                    workbench.accept_input_snippet_choice(id, Some(index), window, cx);
                }))
        });
        let widget = div()
            .id("input-snippet-choice-widget")
            .debug_selector(|| "input-snippet-choice-widget".into())
            .absolute()
            .when(above, |widget| widget.bottom(px(anchor_height)))
            .when(!above, |widget| widget.top(px(anchor_height)))
            .left(px(left))
            .w(px(CHOICE_WIDTH))
            .rounded(px(CHOICE_RADIUS))
            .overflow_hidden()
            .text_size(px(12.))
            .when_some(self.theme.color("editorSuggestWidget.border"), |widget, border| widget.border_1().border_color(border))
            .bg(self.color("editorSuggestWidget.background"))
            .shadow(vec![BoxShadow { color: self.color("widget.shadow").into(), offset: point(px(0.), px(2.)), blur_radius: px(8.), spread_radius: px(0.), inset: false }])
            .on_scroll(cx.listener(move |workbench, event: &ScrollEvent, window, cx| {
                let Some(choice) = workbench.input_view_mut(id).snippet.as_mut().and_then(|snippet| snippet.choice.as_mut()) else { return };
                let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
                let rows = (-delta / CHOICE_ROW_HEIGHT).round() as isize;
                choice.top = choice.top.saturating_add_signed(rows).min(choice.options.len().saturating_sub(CHOICE_MAX_VISIBLE));
                cx.notify();
            }))
            .children(rows);
        Some(deferred(widget).with_priority(1).into_any_element())
    }
}
