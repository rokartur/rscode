//! The platform input method's text for the focused terminal (xterm.js `CompositionHelper`). On macOS every
//! character a plain key types comes here, as `terminal_key` leaves such keys to the input method; on Linux,
//! XIM/IBus commits can arrive without a KeyDown. Other keys that dispatch_key consumes stop propagation, so
//! GPUI doesn't also deliver their text here.

use std::ops::Range;

use gpui::{App, Bounds, InputHandler, Pixels, Point, UTF16Selection, WeakEntity, Window, point, px, size};

use super::{TerminalInstance, Workbench, grid};
use crate::workbench::menubar::MenubarState;

/// A pane is not an editable document. Do not expose scrollback, shell input
/// (which could be a password), or the contents of the editor behind it: the
/// only text the input method sees is its own composition.
pub(super) struct TerminalIme {
    workbench: WeakEntity<Workbench>,
    id: u32,
    caret: Bounds<Pixels>,
}

impl TerminalIme {
    pub(super) fn new(workbench: WeakEntity<Workbench>, instance: &TerminalInstance, bounds: Bounds<Pixels>) -> Self {
        let term = &instance.term;
        let cursor = term.cursor().point;
        let col = cursor.column.0.min(term.columns().saturating_sub(1));
        let row = (cursor.line.0 + term.display_offset() as i32).clamp(0, term.screen_lines().saturating_sub(1) as i32);
        let (width, height) = instance.cell_size;
        let origin = grid::grid_origin(bounds, instance) + point(px(col as f32 * width), px(row as f32 * height));
        Self { workbench, id: instance.id, caret: Bounds::new(origin, size(px(width), px(height))) }
    }

    fn focused(&self, workbench: &Workbench, window: &Window) -> bool {
        workbench.terminal_takes_input_method_text(self.id, window)
    }

    /// This terminal's composition, as the input method last set it.
    fn composition(&self, cx: &App) -> Option<String> {
        let workbench = self.workbench.upgrade()?;
        workbench.read(cx).terminal_view.composition.as_ref().filter(|(owner, _)| *owner == self.id).map(|(_, text)| text.clone())
    }

    /// Ends this terminal's composition; true if it had one.
    fn end_composition(&self, workbench: &mut Workbench) -> bool {
        let ends = workbench.terminal_view.composition.as_ref().is_some_and(|(owner, _)| *owner == self.id);
        if ends {
            workbench.terminal_view.composition = None;
        }
        ends
    }
}

impl Workbench {
    /// Both panel splits and editor terminals share a FocusHandle: re-check the exact recipient at commit time, even
    /// between a focus change and repaint. A terminal that is not shown has no input handler, so `terminal_key` sends
    /// its keys itself.
    pub(super) fn terminal_takes_input_method_text(&self, id: u32, window: &Window) -> bool {
        let view = &self.terminal_view;
        window.is_window_active()
            && view.focus.is_focused(window)
            && view.active_instance_id() == Some(id)
            && (if view.active_editor.is_some() { self.active_terminal_editor() == Some(id) } else { self.terminal_view_visible() })
            && self.dialogs.is_empty()
            && self.context_menu.is_none()
            && self.menubar_focus.state < MenubarState::Focused
            && self.quick_inputs.current().is_none()
            && !self.action_widget_visible()
            && !self.modal_group_open()
            && self.marked_text.is_none()
            && !self.input_composing()
            && self.chord_status().is_none()
            && window.pending_input().is_none()
    }
}

// Reject the whole commit rather than joining fragments across a line break.
// Only the key and explicit paste paths may send controls to the shell.
fn printable(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

// Text already written to the PTY cannot be replaced: a commit replaces nothing, or
// the composition (`composed`, its length in UTF-16 units), whose text the shell has not seen.
fn printable_insert(range: Option<Range<usize>>, text: &str, composed: usize) -> bool {
    range.is_none_or(|range| range == (0..0) || (range.end <= composed && composed > 0)) && printable(text)
}

/// The UTF-16 `range` of `text`, clamped to its length and widened to whole characters.
fn utf16_slice(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    let (mut start, mut end, mut offset) = (None, None, 0);
    let mut slice = String::new();
    for c in text.chars() {
        let next = offset + c.len_utf16();
        if next > range.start && offset < range.end {
            start.get_or_insert(offset);
            end = Some(next);
            slice.push(c);
        }
        offset = next;
    }
    let start = start.unwrap_or(range.start.min(offset));
    (slice, start..end.unwrap_or(start))
}

impl InputHandler for TerminalIme {
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut App) {
        let composed = self.composition(cx).map_or(0, |text| text.encode_utf16().count());
        let _ = self.workbench.update(cx, |workbench, cx| {
            // `_finalizeComposition`: the composition ends whether or not its text reaches the shell.
            if self.end_composition(workbench) {
                cx.notify();
            }
            if !printable_insert(range, text, composed) || !self.focused(workbench, window) {
                return;
            }
            let Some(instance) = workbench.terminal_view.instance_mut(self.id) else { return };
            if instance.waiting_on_exit || instance.exit_code.is_some() {
                return;
            }
            instance.input(text);
            workbench.terminal_view.cursor_blink_off = false;
            workbench.terminal_did_type(self.id, text);
            workbench.sync_terminals_to_host();
            cx.notify();
        });
    }

    // `compositionupdate`: the composition shows at the cursor until the input method commits it; bytes already
    // written to the PTY could not be changed or cancelled.
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut App) {
        let _ = self.workbench.update(cx, |workbench, cx| {
            let composes = printable(text) && self.focused(workbench, window);
            if composes {
                workbench.terminal_view.composition = Some((self.id, text.to_owned()));
                workbench.terminal_view.cursor_blink_off = false;
            } else if !self.end_composition(workbench) {
                return;
            }
            cx.notify();
        });
    }

    // The input method ends the composition without committing it (a click, a blur): nothing reaches the shell.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        let _ = self.workbench.update(cx, |workbench, cx| {
            if self.end_composition(workbench) {
                cx.notify();
            }
        });
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.composition(cx).map(|text| 0..text.encode_utf16().count())
    }

    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, cx: &mut App) -> Option<String> {
        let text = self.composition(cx)?;
        let (slice, actual) = utf16_slice(&text, range);
        *adjusted = Some(actual);
        Some(slice)
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut App) -> Option<UTF16Selection> {
        let end = self.composition(cx).map_or(0, |text| text.encode_utf16().count());
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }

    // A held key repeats its character, as in other terminals, rather than opening the accent menu.
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    use super::*;
    use crate::terminal::ShellLaunchConfig;
    use crate::workbench::terminal_editor::EditorTarget;

    #[test]
    fn committed_text_is_a_single_printable_insertion() {
        for text in ["Привет, Ёж!", "ёЁ №", "abc", "е\u{308}", "こんにちは", "🙂", "tiếng Việt"] {
            assert!(printable_insert(None, text, 0));
            assert!(printable_insert(Some(0..0), text, 0));
        }
        for text in ["", "\r", "\n", "команда\r\n", "a\tb", "x\0", "\x1b[A", "\u{85}", "\u{2028}", "\u{2029}"] {
            assert!(!printable_insert(None, text, 0));
            assert!(!printable_insert(None, text, 3));
        }
        assert!(!printable_insert(Some(0..1), "ё", 0));
        assert!(!printable_insert(Some(1..1), "ё", 0));
        // A commit may replace the composition, never text the shell already has.
        assert!(printable_insert(Some(0..3), "tiế", 3));
        assert!(printable_insert(Some(2..3), "ế", 3));
        assert!(!printable_insert(Some(0..4), "tiế", 3));
    }

    #[test]
    fn a_utf16_range_of_the_composition_is_its_whole_characters() {
        assert_eq!(utf16_slice("tiế", 0..3), ("tiế".to_string(), 0..3));
        assert_eq!(utf16_slice("tiế", 1..9), ("iế".to_string(), 1..3));
        assert_eq!(utf16_slice("a🙂b", 2..3), ("🙂".to_string(), 1..3));
        assert_eq!(utf16_slice("ab", 5..6), (String::new(), 2..2));
    }

    #[gpui::test]
    fn terminal_ime_commits_only_to_its_focused_pane(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root, None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        cx.update(|window, _| window.activate_window());
        cx.simulate_resize(size(px(1024.), px(768.)));
        let received = Rc::new(RefCell::new(Vec::new()));
        let (mut first, mut second) = workbench.update_in(cx, |workbench, window, cx| {
            let mut add = |parent| {
                let launch = ShellLaunchConfig { extension_pty: true, cwd: std::env::temp_dir(), ..Default::default() };
                let id = workbench.add_terminal(launch, parent, window, cx);
                let instance = workbench.terminal_view.instance_mut(id).unwrap();
                let sink = received.clone();
                instance.process_input = Some(Box::new(move |text| sink.borrow_mut().push((id, text.to_owned()))));
                TerminalIme::new(cx.weak_entity(), instance, Bounds::default())
            };
            let first = add(None);
            let second = add(Some(first.id));
            workbench.show_terminal_tab(window, cx);
            (first, second)
        });
        cx.run_until_parked();

        cx.update(|window, cx| {
            first.replace_text_in_range(None, "inactive split", window, cx);
            second.replace_and_mark_text_in_range(None, "Пред", None, window, cx);
            second.unmark_text(window, cx);
            second.replace_text_in_range(None, "команда\n", window, cx);
            assert!(second.text_for_range(0..9, &mut None, window, cx).is_none());
            assert!(received.borrow().is_empty());
            second.replace_text_in_range(None, "Привет, Ёж!", window, cx);
        });
        assert_eq!(*received.borrow(), [(second.id, "Привет, Ёж!".to_string())]);
        received.borrow_mut().clear();

        workbench.update_in(cx, |workbench, window, cx| workbench.move_terminal_to_editor(first.id, EditorTarget::Active, window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            second.replace_text_in_range(None, "old panel", window, cx);
            first.replace_text_in_range(None, "№1", window, cx);
        });
        assert_eq!(*received.borrow(), [(first.id, "№1".to_string())]);
        received.borrow_mut().clear();

        cx.update(|window, cx| {
            workbench.update(cx, |workbench, _| workbench.menubar_focus.state = MenubarState::Open);
            first.replace_text_in_range(None, "menu", window, cx);
            assert!(received.borrow().is_empty(), "a menu owns the keyboard");
            workbench.update(cx, |workbench, _| workbench.menubar_focus.state = MenubarState::Visible);
            // A terminal editor redirects editor_focus to its own pane on repaint.
            // Blur and deliver a queued commit before that pane can repaint.
            window.blur(cx);
            assert!(!workbench.read(cx).terminal_view.focus.is_focused(window));
            first.replace_text_in_range(None, "late commit", window, cx);
            assert!(received.borrow().is_empty(), "late commit after focus loss");
        });
    }

    /// Vietnamese Telex on macOS: "tieengs" composes "tiếng" at the cursor, and only the commit reaches the shell.
    #[gpui::test]
    fn the_composition_shows_until_the_input_method_commits_it(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root, None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        cx.update(|window, _| window.activate_window());
        cx.simulate_resize(size(px(1024.), px(768.)));
        let received = Rc::new(RefCell::new(Vec::new()));
        let mut ime = workbench.update_in(cx, |workbench, window, cx| {
            let launch = ShellLaunchConfig { extension_pty: true, cwd: std::env::temp_dir(), ..Default::default() };
            let id = workbench.add_terminal(launch, None, window, cx);
            workbench.show_terminal_tab(window, cx);
            let instance = workbench.terminal_view.instance_mut(id).unwrap();
            let sink = received.clone();
            instance.process_input = Some(Box::new(move |text| sink.borrow_mut().push(text.to_owned())));
            TerminalIme::new(cx.weak_entity(), instance, Bounds::default())
        });
        cx.run_until_parked();
        let composition = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.terminal_view.composition.clone());

        cx.update(|window, cx| {
            for step in ["t", "ti", "tie", "tiê", "tiên", "tiêng", "tiếng"] {
                let end = step.encode_utf16().count();
                ime.replace_and_mark_text_in_range(None, step, Some(end..end), window, cx);
            }
            assert_eq!(ime.marked_text_range(window, cx), Some(0..5));
            assert_eq!(ime.selected_text_range(false, window, cx).map(|selection| selection.range), Some(5..5));
            assert_eq!(ime.text_for_range(3..5, &mut None, window, cx).as_deref(), Some("ng"));
        });
        assert_eq!(composition(cx), Some((ime.id, "tiếng".to_string())));
        assert!(received.borrow().is_empty(), "the composition is not sent");

        cx.update(|window, cx| ime.replace_text_in_range(Some(0..5), "tiếng", window, cx));
        assert_eq!(*received.borrow(), ["tiếng"]);
        assert_eq!(composition(cx), None);
        cx.update(|window, cx| {
            assert_eq!(ime.marked_text_range(window, cx), None);
            assert_eq!(ime.text_for_range(0..5, &mut None, window, cx), None, "the shell's text is not the input method's");
            ime.replace_text_in_range(None, " ", window, cx);
        });
        assert_eq!(*received.borrow(), ["tiếng", " "]);
        received.borrow_mut().clear();

        // A click ends the composition: the input method discards it.
        cx.update(|window, cx| {
            ime.replace_and_mark_text_in_range(None, "Việ", None, window, cx);
            ime.unmark_text(window, cx);
        });
        assert_eq!(composition(cx), None);
        // So does the input method's empty composition (Escape).
        cx.update(|window, cx| {
            ime.replace_and_mark_text_in_range(None, "ư", None, window, cx);
            ime.replace_and_mark_text_in_range(None, "", None, window, cx);
        });
        assert_eq!(composition(cx), None);
        assert!(received.borrow().is_empty());
    }
}
