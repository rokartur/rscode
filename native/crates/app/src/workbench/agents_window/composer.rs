use super::*;
use gpui::{
    DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    TextLayout,
};
use std::cell::Cell;

// InputBox stores scalar offsets; GPUI shapes and hit-tests UTF-8 byte offsets.
fn byte_at(text: &str, offset: usize) -> usize {
    text.char_indices()
        .nth(offset)
        .map_or(text.len(), |(i, _)| i)
}

fn scalar_at(text: &str, byte: usize) -> usize {
    text[..text.floor_char_boundary(byte)].chars().count()
}

#[test]
fn draft_offsets_round_trip_across_multibyte_text_and_line_breaks() {
    let text = "α\n猫\u{1d11e}e\u{301}\n";
    for (scalar, byte) in [0, 2, 3, 6, 10, 11, 13, 14].into_iter().enumerate() {
        assert_eq!(byte_at(text, scalar), byte);
        assert_eq!(scalar_at(text, byte), scalar);
    }
    assert_eq!(scalar_at(text, 5), 2);
    assert_eq!(scalar_at(text, usize::MAX), 7);
    assert_eq!(byte_at(text, 8), text.len());
}

fn draft_hit(layout: &TextLayout, position: Point<Pixels>) -> usize {
    let mut origin = layout.bounds().origin;
    if position.y < origin.y {
        return 0;
    }
    let height = layout.line_height();
    let mut start = 0;
    for line in layout.line_layouts() {
        let bottom = origin.y + line.size(height).height;
        if position.y < bottom {
            // Outside the glyphs GPUI returns the nearest edge of this visual row.
            let index = line
                .closest_index_for_position(position - origin, height)
                .unwrap_or_else(|index| index);
            return start + index;
        }
        origin.y = bottom;
        start += line.len() + 1;
    }
    layout.len()
}

// Keyboard navigation follows explicit line breaks even before the first layout.
fn vertical_target(value: &str, caret: usize, up: bool) -> usize {
    let chars: Vec<_> = value.chars().collect();
    let caret = caret.min(chars.len());
    let start = |end| {
        chars[..end]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1)
    };
    let end = |start: usize| {
        chars[start..]
            .iter()
            .position(|&c| c == '\n')
            .map_or(chars.len(), |i| start + i)
    };
    let line = start(caret);
    let column = caret - line;
    if up {
        let previous_end = line.saturating_sub(1);
        (start(previous_end) + column).min(previous_end)
    } else {
        let next = (end(caret) + 1).min(chars.len());
        (next + column).min(end(next))
    }
}

#[test]
fn vertical_navigation_clamps_columns_and_respects_empty_lines() {
    let draft = "αβγ\nx\n\n猫犬";
    assert_eq!(vertical_target(draft, 3, false), 5);
    assert_eq!(vertical_target(draft, 5, true), 1);
    assert_eq!(vertical_target(draft, 9, true), 6);
    assert_eq!(vertical_target(draft, 6, false), 7);
    assert_eq!(vertical_target(draft, 2, true), 0);
    assert_eq!(vertical_target(draft, 7, false), 9);
}

impl AgentsWindow {
    // Leave email addresses and replacements in the normal input path.
    pub(super) fn at_context_boundary(&self) -> bool {
        let (anchor, caret) = self.draft.selection;
        anchor == caret
            && (caret == 0
                || self
                    .draft
                    .value
                    .chars()
                    .nth(caret - 1)
                    .is_some_and(char::is_whitespace))
    }

    pub(super) fn compose_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        use crate::input_box::Motion;

        let ks = &event.keystroke;
        let m = ks.modifiers;
        let ctrl = m.control || m.platform;
        let shift = m.shift;
        let key = ks.key.as_str();

        if key == "escape" && self.model_picker.take().is_some() {
            cx.notify();
            return true;
        }
        let mut handled = true;
        let mut changed = false;

        match key {
            "enter" if shift => {
                self.draft.insert(None, "\n");
                changed = true;
            }
            "enter" => {
                self.submit(window, cx);
                return true;
            }
            "escape" => {
                self.stop(cx);
                return true;
            }
            "backspace" => {
                self.draft.delete(Motion::Left);
                changed = true;
            }
            "delete" => {
                self.draft.delete(Motion::Right);
                changed = true;
            }
            // Only let empty drafts pass arrow keys through to session navigation.
            "up" | "down" if !self.draft.value.is_empty() && !m.alt && !ctrl => {
                let caret = self.draft.selection.1;
                let target = vertical_target(&self.draft.value, caret, key == "up");
                // End the current undo typing group, preserving the selection anchor.
                self.draft.move_caret(Motion::Home, shift);
                self.draft.selection = (
                    if shift {
                        self.draft.selection.0
                    } else {
                        target
                    },
                    target,
                );
                changed = true;
            }
            "left" => {
                self.draft.move_caret(Motion::Left, shift);
                changed = true;
            }
            "right" => {
                self.draft.move_caret(Motion::Right, shift);
                changed = true;
            }
            "home" => {
                self.draft.move_caret(Motion::Home, shift);
                changed = true;
            }
            "end" => {
                self.draft.move_caret(Motion::End, shift);
                changed = true;
            }
            "a" if ctrl => {
                self.draft.select_all();
                changed = true;
            }
            "c" if ctrl => {
                let text = self.draft.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            "x" if ctrl => {
                let text = self.draft.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.draft.delete(Motion::Right);
                    changed = true;
                }
            }
            "v" if ctrl => {
                if self.paste_attachments(window, cx) {
                    return true;
                }
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    if !text.is_empty() {
                        self.draft.insert(None, &text);
                        changed = true;
                    }
                }
            }
            "z" if ctrl => {
                self.draft.undo(shift);
                changed = true;
            }
            "y" if ctrl => {
                self.draft.undo(true);
                changed = true;
            }
            _ => {
                handled = false;
                if !ctrl {
                    if let Some(text) = ks.key_char.as_deref() {
                        if !text.is_empty() && !text.chars().all(|c| c.is_control()) {
                            self.draft.insert(None, text);
                            changed = true;
                            handled = true;
                        }
                    }
                }
            }
        }

        if handled && changed {
            cx.notify();
        }
        handled
    }

    pub(super) fn draft_element(
        &self,
        dispatch: bool,
        text_color: gpui::Rgba,
        selection_color: gpui::Rgba,
        cx: &Context<Self>,
    ) -> AnyElement {
        let input = if dispatch { &self.dashboard.draft } else { &self.draft };
        let value = &input.value;
        let (anchor, caret) = input.selection;
        let caret = byte_at(value, caret);
        let anchor = byte_at(value, anchor);
        let range = anchor.min(caret)..anchor.max(caret);
        let mut text = gpui::StyledText::new(value.clone());
        if !range.is_empty() {
            text = text.with_highlights([(
                range.clone(),
                gpui::HighlightStyle {
                    background_color: Some(selection_color.into()),
                    ..Default::default()
                },
            )]);
        }
        // Hard breaks have no glyph for StyledText to highlight.
        let breaks: Vec<_> = value[range.clone()]
            .match_indices('\n')
            .map(|(offset, _)| range.start + offset)
            .collect();
        let layout = text.layout().clone();
        let press = cx.listener(move |this, &(byte, shift): &(usize, bool), window, cx| {
            window.focus(&this.focus, cx);
            let input = if dispatch { &mut this.dashboard.draft } else { &mut this.draft };
            let head = scalar_at(&input.value, byte);
            let anchor = if shift { input.selection.0 } else { head };
            // Finish the current typing group before placing the new selection.
            input.move_caret(crate::input_box::Motion::ValueStart, false);
            input.selection = (anchor, head);
            cx.notify();
        });
        let drag = cx.listener(move |this, &byte: &usize, _, cx| {
            let input = if dispatch { &mut this.dashboard.draft } else { &mut this.draft };
            let head = scalar_at(&input.value, byte);
            if input.selection.1 != head {
                input.selection.1 = head;
                cx.notify();
            }
        });
        let overlay = gpui::canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                let height = layout.line_height();
                for index in breaks {
                    if let Some(origin) = layout.position_for_index(index) {
                        let mark = Bounds::new(origin, size(px(4.), height));
                        window.paint_quad(gpui::fill(mark, selection_color));
                    }
                }
                if let Some(origin) = layout.position_for_index(caret) {
                    let cursor = Bounds::new(origin, size(px(1.5), height));
                    window.paint_quad(gpui::fill(cursor, text_color));
                }

                // Keep the gesture across redraws and track it beyond the scroll viewport.
                let dragging = window.use_state(cx, |_, _| Cell::new(false));
                let pressed = dragging.clone();
                let press_layout = layout.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        pressed.read(cx).set(true);
                        let byte = draft_hit(&press_layout, event.position);
                        press(&(byte, event.modifiers.shift), window, cx);
                        cx.stop_propagation();
                    }
                });
                let moving = dragging.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !moving.read(cx).get() {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left) {
                        drag(&draft_hit(&layout, event.position), window, cx);
                    } else {
                        moving.read(cx).set(false);
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        dragging.read(cx).set(false);
                    }
                });
            },
        );
        div()
            .relative()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_color(text_color)
            .child(text)
            .child(overlay.absolute().inset_0())
            .into_any_element()
    }
}
