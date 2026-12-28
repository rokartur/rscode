//! The suggest widget of a search box (suggestEnabledInput.ts): a typed trigger character opens the completions of the
//! word before the caret. The Settings editor's search box (settingsEditor2.ts) and the Extensions view's
//! (extensionsViewlet.ts) each give it their `SuggestResultsProvider`.

use gpui::{AnyElement, Context, MouseButton, ScrollEvent, Window, anchored, canvas, deferred, div, point, prelude::*, px};
use serde_json::json;

use super::Workbench;
use super::input_box_view::InputId;
use super::keybindings_editor_view::highlighted;
use crate::commands::Outcome;
use crate::filters::{FuzzyScoreOptions, Matches, create_matches, fuzzy_score};
use crate::settings_editor::search_suggestions;

/// The `lineHeight` of `getSuggestEnabledInputOptions`, which the rows take.
const ITEM_HEIGHT: f32 = 20.;
const MAX_VISIBLE: usize = 12;
/// suggest.css `.suggest-widget` width and the large corner radius.
const WIDTH: f32 = 430.;
const RADIUS: f32 = 8.;

/// The search boxes with a suggest widget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SuggestInput {
    Settings,
    Extensions,
}

impl SuggestInput {
    const ALL: [SuggestInput; 2] = [SuggestInput::Settings, SuggestInput::Extensions];

    fn id(self) -> InputId {
        match self {
            SuggestInput::Settings => InputId::SettingsSearch,
            SuggestInput::Extensions => InputId::ExtensionsSearch,
        }
    }

    /// `SuggestResultsProvider.triggerCharacters`.
    fn trigger_characters(self) -> &'static [char] {
        match self {
            SuggestInput::Settings => &['@', ':'],
            SuggestInput::Extensions => &['@'],
        }
    }

    fn element_ids(self) -> (&'static str, &'static str) {
        match self {
            SuggestInput::Settings => ("settings-suggest-widget", "settings-suggest"),
            SuggestInput::Extensions => ("extensions-suggest-widget", "extensions-suggest"),
        }
    }
}

pub(super) struct Suggest {
    /// The char offset where the completed word starts, the range a pick replaces up to the caret.
    word_start: usize,
    items: Vec<(String, Matches)>,
    selected: usize,
    top: usize,
}

#[derive(Clone, Copy)]
enum SuggestCommand {
    Accept,
    Hide,
    Select(isize, bool),
}

impl Workbench {
    fn search_suggest(&self, input: SuggestInput) -> Option<&Suggest> {
        match input {
            SuggestInput::Settings => self.settings_editor.suggest.as_ref(),
            SuggestInput::Extensions => self.extensions_viewlet.suggest.as_ref(),
        }
    }

    fn search_suggest_mut(&mut self, input: SuggestInput) -> &mut Option<Suggest> {
        match input {
            SuggestInput::Settings => &mut self.settings_editor.suggest,
            SuggestInput::Extensions => &mut self.extensions_viewlet.suggest,
        }
    }

    /// The search box whose widget shows: it is open and its box has the focus.
    fn shown_search_suggest(&self, window: &Window) -> Option<SuggestInput> {
        SuggestInput::ALL.into_iter().find(|&input| self.search_suggest(input).is_some() && self.input_focus(input.id()).is_focused(window))
    }

    /// The suggest commands run on the search box whose widget shows, else on the editor's SuggestController
    /// registered before.
    pub(in crate::workbench) fn register_search_suggest_commands(&mut self) {
        let page = MAX_VISIBLE as isize - 1;
        let commands = [
            ("acceptSelectedSuggestion", SuggestCommand::Accept),
            ("hideSuggestWidget", SuggestCommand::Hide),
            ("selectNextSuggestion", SuggestCommand::Select(1, true)),
            ("selectPrevSuggestion", SuggestCommand::Select(-1, true)),
            ("selectNextPageSuggestion", SuggestCommand::Select(page, false)),
            ("selectPrevPageSuggestion", SuggestCommand::Select(-page, false)),
        ];
        for (id, command) in commands {
            let editor_handler = self.commands.get(id);
            self.commands.register(id, move |workbench, args, window, cx| {
                let Some(input) = workbench.shown_search_suggest(window) else {
                    return editor_handler.as_ref().map_or_else(Outcome::done, |handler| handler(workbench, args, window, cx));
                };
                match command {
                    SuggestCommand::Accept => workbench.accept_search_suggestion(input, None, window, cx),
                    SuggestCommand::Hide => *workbench.search_suggest_mut(input) = None,
                    SuggestCommand::Select(delta, wrap) => workbench.search_suggest_mut(input).as_mut().expect("checked above").select(delta, wrap),
                }
                cx.notify();
                Outcome::done()
            });
        }
    }

    /// The keys the suggest widget's keybindings need while it shows under the focused search box.
    pub(super) fn search_suggest_context(&self, input: SuggestInput, context: &mut crate::contextkey::KeyContext) {
        let (Some(suggest), Some(search)) = (self.search_suggest(input), self.input_box(input.id())) else { return };
        let word: String = search.value.chars().skip(suggest.word_start).take(search.selection.1.saturating_sub(suggest.word_start)).collect();
        context.insert("textInputFocus".into(), json!(true));
        context.insert("suggestWidgetVisible".into(), json!(true));
        context.insert("suggestWidgetHasFocusedSuggestion".into(), json!(true));
        context.insert("suggestWidgetMultipleSuggestions".into(), json!(suggest.items.len() > 1));
        context.insert("suggestionMakesTextEdit".into(), json!(suggest.items[suggest.selected].0 != word));
        context.insert("acceptSuggestionOnEnter".into(), json!(true));
    }

    /// After an edit of the search box: a typed trigger character opens the widget, and an open one follows the word.
    pub(super) fn update_search_suggest(&mut self, input: SuggestInput, typed: Option<char>) {
        let open = self.search_suggest(input).is_some() || typed.is_some_and(|typed| input.trigger_characters().contains(&typed));
        *self.search_suggest_mut(input) = if open { self.search_completions(input) } else { None };
    }

    /// `provideResults` of the box's provider, each with its `sortKey` (the label when the provider has none).
    fn search_suggest_results(&self, input: SuggestInput, query: &str) -> Vec<(String, String)> {
        match input {
            SuggestInput::Settings => {
                let languages: Vec<&str> = self.languages.sorted_names().into_iter().map(|(_, id)| id).collect();
                let mut extensions: Vec<&str> = self.settings_editor.groups.iter().filter_map(|group| group.extension_id.as_deref()).collect();
                extensions.dedup();
                search_suggestions(query, &languages, &extensions).into_iter().map(|label| (label.clone(), label)).collect()
            }
            SuggestInput::Extensions => crate::extensions_model::suggestions(query).into_iter().map(|label| (crate::extensions_model::suggestion_sort_key(&label).to_owned(), label)).collect(),
        }
    }

    /// `provideCompletionItems`: the word runs from the last space before the caret; typed text without a trigger gets nothing.
    fn search_completions(&self, input: SuggestInput) -> Option<Suggest> {
        let search = self.input_box(input.id())?;
        let chars: Vec<char> = search.value.chars().collect();
        let caret = search.selection.1.min(chars.len());
        let word_start = chars[..caret].iter().rposition(|&char| char == ' ').map_or(0, |space| space + 1);
        let word: String = chars[word_start..caret].iter().collect();
        if word.chars().next().is_some_and(|first| !input.trigger_characters().contains(&first)) {
            return None;
        }
        // CompletionModel: `fuzzyScore` against the typed word, best score first, then the `sortText`, then the label.
        let word_low = word.to_lowercase();
        let mut scored = Vec::new();
        for (sort_key, label) in self.search_suggest_results(input, &search.value) {
            let label_low = label.to_lowercase();
            let matched = match word.is_empty() {
                true => Some((0, Matches::new())),
                false => fuzzy_score(&word, &word_low, 0, &label, &label_low, 0, FuzzyScoreOptions::default()).map(|score| (score.score, create_matches(Some(&score)))),
            };
            let Some((score, matches)) = matched else { continue };
            scored.push((score, sort_key.to_lowercase(), label_low, label, matches));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
        let items: Vec<(String, Matches)> = scored.into_iter().map(|(_, _, _, label, matches)| (label, matches)).collect();
        (!items.is_empty()).then_some(Suggest { word_start, items, selected: 0, top: 0 })
    }

    /// `acceptSelectedSuggestion`: the label replaces the typed word; accepting never reopens the widget.
    fn accept_search_suggestion(&mut self, input: SuggestInput, item: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggest) = self.search_suggest_mut(input).take() else { return };
        let label = suggest.items[item.unwrap_or(suggest.selected)].0.clone();
        let Some(caret) = self.input_box(input.id()).map(|search| search.selection.1) else { return };
        self.edit_input_box(input.id(), window, cx, |search| search.insert(Some(suggest.word_start..caret), &label));
        *self.search_suggest_mut(input) = None;
    }

    /// The widget under the word it completes, `top` below the box's text: inside the box's positioned container, or
    /// over the parts around it with `overflow` (`fixedOverflowWidgets`), as a box in the narrow side bar needs.
    pub(super) fn search_suggest_widget(&self, input: SuggestInput, text_left: f32, top: f32, overflow: bool, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggest = self.search_suggest(input).filter(|_| self.input_focus(input.id()).is_focused(window))?;
        let search = self.input_box(input.id())?;
        let view = self.input_view(input.id());
        // suggestWidget.ts showSuggestions: the widget sits at the caret, not at the word start.
        let caret_x = view.x_of_char(&search.value, search.selection.1);
        let left = text_left + caret_x;
        // The input lays its text out as it paints, before this widget: a caret moved by the typed char draws again.
        let painted_x = view.x_of_char_after_paint();
        let (value, caret) = (search.value.clone(), search.selection.1);
        let follow_caret = canvas(|_, _, _| (), move |_, _, window, cx| {
            if painted_x(&value, caret) != caret_x {
                super::part_view::redraw_after_frame(window, cx);
            }
        });
        let (widget_id, row_id) = input.element_ids();
        let visible = suggest.items.len().min(MAX_VISIBLE);
        let rows = suggest.items.iter().enumerate().skip(suggest.top).take(visible).map(|(index, (label, matches))| {
            let selected = index == suggest.selected;
            let (foreground, highlight) = match selected {
                true => (self.color("editorSuggestWidget.selectedForeground"), self.color("editorSuggestWidget.focusHighlightForeground")),
                false => (self.color("editorSuggestWidget.foreground"), self.color("editorSuggestWidget.highlightForeground")),
            };
            div()
                .id((row_id, index))
                .h(px(ITEM_HEIGHT))
                .pl(px(2.))
                .pr(px(10.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(foreground)
                .when(selected, |row| row.bg(self.color("editorSuggestWidget.selectedBackground")))
                .child(highlighted(label, matches, highlight))
                .on_mouse_down(MouseButton::Left, cx.listener(move |workbench, _, window, cx| {
                    cx.stop_propagation();
                    workbench.accept_search_suggestion(input, Some(index), window, cx);
                }))
        });
        let widget = div()
            .id(widget_id)
            .w(px(WIDTH))
            .rounded(px(RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(self.theme.color("editorSuggestWidget.border").unwrap_or(gpui::rgba(0)))
            .bg(self.color("editorSuggestWidget.background"))
            .shadow(vec![gpui::BoxShadow {
                color: self.color("widget.shadow").into(),
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_size(px(13.))
            .on_scroll(cx.listener(move |workbench, event: &ScrollEvent, window, cx| {
                let Some(suggest) = workbench.search_suggest_mut(input) else { return };
                let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
                let rows = (-delta / ITEM_HEIGHT).round() as isize;
                suggest.top = suggest.top.saturating_add_signed(rows).min(suggest.items.len().saturating_sub(MAX_VISIBLE));
                cx.notify();
            }))
            .children(rows)
            .child(follow_caret);
        Some(match overflow {
            true => deferred(anchored().position_mode(gpui::AnchoredPositionMode::Local).offset(point(px(left), px(top))).child(widget)).with_priority(2).into_any_element(),
            false => div().absolute().top(px(top)).left(px(left)).child(widget).into_any_element(),
        })
    }
}

impl Suggest {
    #[cfg(test)]
    pub(super) fn labels(&self) -> Vec<String> {
        self.items.iter().map(|(label, _)| label.clone()).collect()
    }

    /// `selectNext`/`selectPrevious` wrap around the ends; the page moves stop at them.
    fn select(&mut self, delta: isize, wrap: bool) {
        let count = self.items.len() as isize;
        let target = self.selected as isize + delta;
        self.selected = if wrap { target.rem_euclid(count) } else { target.clamp(0, count - 1) } as usize;
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + MAX_VISIBLE {
            self.top = self.selected + 1 - MAX_VISIBLE;
        }
    }
}
