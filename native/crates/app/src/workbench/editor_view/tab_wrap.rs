//! Wrapped tabs (`workbench.editor.wrapTabs`, multiEditorTabsControl.ts `doLayoutTabsWrapping`): with the setting on
//! and the tabs wider than their bar, they wrap over rows when every tab fits a row and the rows fit the group. The rows
//! above the last show their tabs as the pinned tabs' own bar does (`connected-tab-upper-row`), the last row keeps the
//! connected tabs and the editor actions at its end.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyElement, Context, Div, Window, canvas, div, prelude::*, px};

use super::super::Workbench;
use super::{TabRow, WRAPPED_TAB_ROW_HEIGHT};

#[cfg(test)]
mod tests;

/// connectedEditorTabs.css: the wrapped strip's 2px padding at the top and the start, and the 1px under the last row.
const CONNECTED_PADDING: f32 = 2.;
/// `--modern-ui-tab-terminal-gutter`: the shoulder radius beside connected tabs, 4px beside pills.
const CONNECTED_GUTTER: f32 = super::tab_scroll::CONNECTED_TAB_RADIUS;
const PILL_GUTTER: f32 = 4.;

/// The widths one group's tab bar measured in the last frame, read to lay out the next.
#[derive(Clone, Default)]
pub(in crate::workbench) struct TabWrap {
    /// Each tab's width by model id, as laid out.
    widths: Rc<RefCell<HashMap<u32, f32>>>,
    strip_width: Rc<Cell<f32>>,
    toolbar_width: Rc<Cell<f32>>,
    /// The add tab button's width with its margins; 0 without the button.
    pub(in crate::workbench) add_tab_width: Rc<Cell<f32>>,
    /// The height of the group: wrapped rows taller than it do not wrap.
    group_height: Rc<Cell<f32>>,
}

/// `doLayoutTabsWrapping` over the tabs' widths: rows filled in order, the last tab keeping `trailing` (its gutter, the
/// add tab button and the editor actions) beside it. `None` when a tab does not fit a row (`tabsFitWrapped`).
pub(super) fn wrap_rows(widths: &[f32], available: f32, trailing: f32) -> Option<Vec<Range<usize>>> {
    let mut rows = Vec::new();
    let (mut start, mut used) = (0, 0.);
    for (index, width) in widths.iter().enumerate() {
        let needed = if index + 1 == widths.len() { width + trailing } else { *width };
        // Allow for rounding at zoom levels (#116385).
        if needed - available > 1. {
            return None;
        }
        if index > start && used + needed - available > 1. {
            rows.push(start..index);
            (start, used) = (index, 0.);
        }
        used += width;
    }
    rows.push(start..widths.len());
    Some(rows)
}

impl Workbench {
    pub(in crate::workbench) fn tab_wrap(&self, group: u32) -> TabWrap {
        self.editor_groups.tab_wraps.borrow_mut().entry(group).or_default().clone()
    }

    fn wraps_tabs(&self) -> bool {
        self.setting("workbench.editor.wrapTabs") == serde_json::json!(true)
    }

    /// The rows of the active group's tabs when they wrap; `None` lays them out in one scrolled bar. Wraps only the
    /// tabs of a group without the pinned tabs' own bar.
    // shortcut: with `pinnedTabsOnSeparateRow` neither bar wraps, upgrade when a user wraps both.
    pub(super) fn tab_wrap_rows(&self) -> Option<Vec<Range<usize>>> {
        if !self.wraps_tabs() || self.two_tab_bars() {
            return None;
        }
        let wrap = self.tab_wrap(self.editors.id);
        let measured = wrap.widths.borrow();
        let widths: Vec<f32> = self.editors.editors.iter().map(|editor| measured.get(&editor.model_id).copied()).collect::<Option<_>>()?;
        let connected = self.connected_editor_tabs();
        let (padding, gutter) = if connected { (CONNECTED_PADDING, CONNECTED_GUTTER) } else { (0., PILL_GUTTER) };
        // tabs.css `.add-tab-follows-last-tab`: the last tab keeps room for its gutter, the button and its gutter.
        let add_tab = match wrap.add_tab_width.get() {
            0. => 0.,
            width => width + gutter,
        };
        let rows = wrap_rows(&widths, wrap.strip_width.get() - padding, gutter + add_tab + wrap.toolbar_width.get())?;
        let height = self.wrapped_strip_height(rows.len());
        (rows.len() > 1 && height <= wrap.group_height.get()).then_some(rows)
    }

    pub(super) fn wrapped_strip_height(&self, rows: usize) -> f32 {
        let padding = if self.connected_editor_tabs() { CONNECTED_PADDING + 1. } else { 0. };
        rows as f32 * WRAPPED_TAB_ROW_HEIGHT + padding
    }

    /// A tab whose width the next layout reads, while `workbench.editor.wrapTabs` is on.
    pub(super) fn measured_tab(&self, index: usize, active: bool, row: TabRow, window: &Window, cx: &mut Context<Self>) -> Div {
        let tab = self.tab(index, active, row, window, cx);
        if !self.wraps_tabs() {
            return tab;
        }
        let widths = self.tab_wrap(self.editors.id).widths;
        let id = self.editors.editors[index].model_id;
        let measure = move |bounds: gpui::Bounds<gpui::Pixels>, _: &mut Window, _: &mut gpui::App| {
            widths.borrow_mut().insert(id, f32::from(bounds.size.width));
        };
        div().relative().h_full().flex_none().child(tab).child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
    }

    /// Measures the strip, its editor actions and the group for the next layout.
    pub(super) fn measure_tab_strip(&self, strip: Div, actions: Option<Div>) -> (Div, Option<Div>) {
        if !self.wraps_tabs() {
            return (strip, actions);
        }
        let wrap = self.tab_wrap(self.editors.id);
        let (strip_width, toolbar_width) = (wrap.strip_width.clone(), wrap.toolbar_width.clone());
        // Measured again by the button when it is drawn.
        wrap.add_tab_width.set(0.);
        let strip = strip.child(canvas(move |bounds, _, _| strip_width.set(f32::from(bounds.size.width)), |_, _, _, _| {}).absolute().size_full());
        if actions.is_none() {
            toolbar_width.set(0.);
        }
        let actions = actions.map(|actions| actions.child(canvas(move |bounds, _, _| toolbar_width.set(f32::from(bounds.size.width)), |_, _, _, _| {}).absolute().size_full()));
        (strip, actions)
    }

    /// The group's height, measured on its editor part.
    pub(super) fn measure_group_height(&self, part: Div) -> Div {
        if !self.wraps_tabs() {
            return part;
        }
        let height = self.tab_wrap(self.editors.id).group_height;
        part.child(canvas(move |bounds, _, _| height.set(f32::from(bounds.size.height)), |_, _, _, _| {}).absolute().size_full())
    }

    /// The wrapped strip: the rows above the last as the pinned tabs' bar, then the last row with the add tab button and
    /// the editor actions at its end (`.wrapping .editor-toolbars`, absolute at the bottom).
    pub(super) fn wrapped_tab_strip(&self, rows: Vec<Range<usize>>, actions: Option<Div>, window: &Window, cx: &mut Context<Self>) -> Div {
        let connected = self.connected_editor_tabs();
        let active = self.editors.active_index().expect("tab bars are drawn only with an editor open");
        let last = rows.len() - 1;
        let height = self.wrapped_strip_height(rows.len());
        let bottom_line = connected.then(|| div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(self.connected_tab_border()));
        let rows: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(at, range)| {
                let first = range.start;
                let row = |index: usize| match at == last {
                    true => TabRow::Main { first: index == first, clip: Default::default(), after_sticky: false, wrapped: true },
                    false => TabRow::Upper { wrapped: true, first: index == first },
                };
                // The last row reaches 1px further, through the strip's bottom line, where its shoulders end.
                let row_height = if at == last && connected { WRAPPED_TAB_ROW_HEIGHT + 1. } else { WRAPPED_TAB_ROW_HEIGHT };
                div()
                    .flex_none()
                    .h(px(row_height))
                    .flex()
                    .children(range.map(|index| self.measured_tab(index, index == active, row(index), window, cx)))
                    .when(at == last, |row| row.children(self.add_tab_button(self.editors.id, false, window, cx)))
                    .into_any_element()
            })
            .collect();
        let group = self.editors.id;
        let strip = div()
            .debug_selector(|| "editor-tab-strip".into())
            .relative()
            .flex_none()
            .h(px(height))
            .cursor_pointer()
            .flex()
            .flex_col()
            .bg(if connected { self.tab_strip_background() } else { self.pill_tab_strip_background() })
            .when(connected, |strip| strip.pt(px(CONNECTED_PADDING)).pl(px(CONNECTED_PADDING)))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |workbench, event: &gpui::MouseDownEvent, window, cx| workbench.show_tabs_bar_context_menu(group, event.position, window, cx)))
            .children(bottom_line)
            .children(rows);
        // connectedEditorTabs.css `.wrapping > .editor-toolbars`: one wrapped row high, 1px above the strip's bottom.
        let actions = actions.map(|actions| actions.absolute().right_0().bottom(px(if connected { 1. } else { 0. })).h(px(WRAPPED_TAB_ROW_HEIGHT)));
        let (strip, actions) = self.measure_tab_strip(strip, actions);
        self.clip_to_part_corners(strip.children(actions))
    }
}
