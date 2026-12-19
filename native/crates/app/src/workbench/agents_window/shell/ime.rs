//! IME commits for the independent PTY. Never expose shell input or scrollback.
use super::*;
use gpui::{InputHandler, Point, UTF16Selection, point};
use std::ops::Range;

pub(super) struct Commit {
    view: WeakEntity<AgentsWindow>,
    generation: u64,
    caret: Bounds<Pixels>,
}
impl Commit {
    pub(super) fn new(
        view: WeakEntity<AgentsWindow>,
        generation: u64,
        t: &TerminalInstance,
        bounds: Bounds<Pixels>,
    ) -> Self {
        let cursor = t.term.cursor().point;
        let col = cursor.column.0.min(t.term.columns().saturating_sub(1));
        let row = (cursor.line.0 + t.term.display_offset() as i32)
            .clamp(0, t.term.screen_lines().saturating_sub(1) as i32);
        let (w, h) = t.cell_size;
        let origin = grid::grid_origin(bounds, t) + point(px(col as f32 * w), px(row as f32 * h));
        Self {
            view,
            generation,
            caret: Bounds::new(origin, size(px(w), px(h))),
        }
    }
}
fn printable(range: Option<Range<usize>>, text: &str) -> bool {
    range.is_none_or(|r| r == (0..0))
        && !text.is_empty()
        && text.len() <= 65536
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}
impl InputHandler for Commit {
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !printable(range, text) || !window.is_window_active() || window.pending_input().is_some()
        {
            return;
        }
        let _ = self.view.update(cx, |view, cx| {
            if view.dock.active != Some(dock::Pane::Terminal)
                || view.shell.generation != self.generation
                || view.shell.pending.is_some()
                || view.customize.is_some()
                || view.automations.open
                || view.dock.confirm_close
                || view.dock.projects.is_some()
                || !view
                    .shell
                    .focus
                    .as_ref()
                    .is_some_and(|f| f.is_focused(window))
                || !view
                    .workspace_owner
                    .as_ref()
                    .is_some_and(|owner| view.shell.matches(owner.read(cx)))
            {
                return;
            }
            if let Some(t) = view.shell.instance.as_mut()
                && !t.waiting_on_exit
                && t.exit_code.is_none()
                && t.spawn_error.is_none()
            {
                t.input(text);
                cx.notify();
            }
        });
    }
    // Uncommitted preedit must never be sent to a shell.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}
#[test]
fn printable_commits_only() {
    for s in ["日本語", "한글", "е\u{308}", "Привет"] {
        assert!(printable(None, s));
    }
    for s in ["", "x\r", "x\n", "\x1b[A", "a\u{2028}b", "\t"] {
        assert!(!printable(None, s));
    }
    assert!(!printable(Some(1..2), "x"));
}
