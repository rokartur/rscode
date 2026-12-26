//! The sashes between split terminals (terminalGroup.ts `SplitPaneContainer` and its `SplitView`): dragging one moves
//! the boundary of the two panes beside it, no pane goes under `SplitPaneMinSize`, and a double click gives every pane
//! the same width. The sizes are flex weights kept with the group; a split or a closed pane resets them to equal, as
//! `Sizing.Distribute` does.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, Context, CursorStyle, EntityId, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Task, Window, canvas, div, prelude::*, px, relative};

use super::{Group, SelectionDrag};
use crate::workbench::Workbench;
use crate::workbench::layout::{Part, Position};

/// terminalGroup.ts `Constants.SplitPaneMinSize`.
const MINIMUM_WIDTH: f32 = 80.;

#[derive(Default)]
pub(super) struct PaneSash {
    hovered: Option<usize>,
    hover: Option<Task<()>>,
    pub(super) drag: Option<Drag>,
    /// The painted width of the group's panes, 0 before the first paint.
    pub(super) width: Rc<Cell<f32>>,
}

pub(super) struct Drag {
    /// The panes the press landed on. The group is found by them: its index moves when another group goes.
    panes: Vec<u32>,
    index: usize,
    /// Where the pointer pressed the sash.
    from: f32,
    /// The weights when the press landed, and the pixels one weight takes then.
    start: Vec<f32>,
    px_per_weight: f32,
}

/// The panes' flex weights as painted at `width`: equal until a sash moves them, and again after the group's panes
/// change. A pane shows no narrower than `MINIMUM_WIDTH` while the width has room for every pane's (see `fit_minimums`).
pub(super) fn weights(group: &Group, width: f32) -> Vec<f32> {
    let weights = if group.weights.len() == group.instances.len() { group.weights.clone() } else { vec![1.; group.instances.len()] };
    fit_minimums(weights, width)
}

/// `SplitView`'s minimum sizes at `width`: a pane the weights would show narrower than `MINIMUM_WIDTH` takes the
/// minimum, and the others share what is left by their weights. When the panes cannot all keep the minimum they stand
/// equal, as `SplitView` does not lay them out below it.
fn fit_minimums(weights: Vec<f32>, width: f32) -> Vec<f32> {
    let count = weights.len();
    let total: f32 = weights.iter().sum();
    if count < 2 || width <= 0. {
        return weights;
    }
    if count as f32 * MINIMUM_WIDTH > width {
        return vec![1.; count];
    }
    let minimum = MINIMUM_WIDTH * total / width;
    let mut fixed = vec![false; count];
    loop {
        let fixed_count = fixed.iter().filter(|&&fixed| fixed).count() as f32;
        if fixed_count == count as f32 {
            return vec![minimum; count];
        }
        let free: f32 = weights.iter().zip(&fixed).filter(|(_, fixed)| !**fixed).map(|(weight, _)| weight).sum();
        let scale = (total - fixed_count * minimum) / free;
        let mut clamped = false;
        for (weight, fixed) in weights.iter().zip(fixed.iter_mut()) {
            if !*fixed && weight * scale < minimum {
                *fixed = true;
                clamped = true;
            }
        }
        if !clamped {
            return weights.iter().zip(&fixed).map(|(&weight, &fixed)| if fixed { minimum } else { weight * scale }).collect();
        }
    }
}

/// The two weights a drag from `start` gives the panes beside sash `index` when the pointer moved `delta` pixels, or
/// `None` when the panes have no room for both minimums.
fn dragged_weights(start: &[f32], index: usize, delta: f32, px_per_weight: f32) -> Option<Vec<f32>> {
    let pair = start[index] + start[index + 1];
    let minimum = MINIMUM_WIDTH / px_per_weight;
    if pair < 2. * minimum {
        return None;
    }
    let first = (start[index] + delta / px_per_weight).clamp(minimum, pair - minimum);
    let mut weights = start.to_vec();
    weights[index] = first;
    weights[index + 1] = pair - first;
    Some(weights)
}

/// terminal.ts `Direction`: the keys of `workbench.action.terminal.resizePane*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// terminalGroup.ts `Constants.ResizePartCellCount`: a keyboard resize moves an edge by this many cells.
const RESIZE_CELL_COUNT: f32 = 4.;

impl Workbench {
    /// terminalGroup.ts `resizePane`. The keys across the axis of the part the Terminal view is in resize that part
    /// (`layoutService.resizePart`), shrinking it when they point at its edge. The keys along it move the boundary of
    /// the active pane, which is the split's only axis here: the panes stand side by side. Up and Down in a split with
    /// the view at a side would resize a vertical stack, which the port does not lay out.
    pub(super) fn resize_terminal_pane(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let view = &self.terminal_view;
        let group_index = view.active_group;
        let Some(group) = view.groups.get(group_index) else { return };
        let Some(&id) = group.instances.get(group.active) else { return };
        let Some(metrics) = view.pane_metrics(id) else { return };
        let horizontal_key = matches!(direction, Direction::Left | Direction::Right);
        let part = self.panel_view_part(super::TERMINAL_VIEW_ID);
        // `_getPosition`: a side bar's is its side, the secondary one's the other.
        let arrangement = self.arrangement();
        let position = match (part, arrangement.side_bar) {
            (Part::SideBar, side) => side,
            (Part::AuxiliaryBar, Position::Left) => Position::Right,
            (Part::AuxiliaryBar, _) => Position::Left,
            _ => arrangement.panel,
        };
        let amount = RESIZE_CELL_COUNT * if horizontal_key { metrics.cell_width } else { metrics.cell_height };
        if horizontal_key != position.is_horizontal() {
            let shrink = matches!((position, direction), (Position::Left, Direction::Left) | (Position::Right, Direction::Right) | (Position::Bottom, Direction::Down) | (Position::Top, Direction::Up));
            self.resize_part(part, if shrink { -amount } else { amount }, cx);
        } else if horizontal_key && self.resize_terminal_pane_split(group_index, direction, amount) {
            self.notify_terminal_parts(id, cx);
        }
    }

    /// `SplitPaneContainer.resizePane`: the active pane grows by `amount` toward `direction`, and the pane beside it
    /// (the right one, or the left one for the last pane) gives it up, each keeping `SplitPaneMinSize`. Answers whether
    /// the weights changed.
    fn resize_terminal_pane_split(&mut self, group_index: usize, direction: Direction, amount: f32) -> bool {
        let view = &mut self.terminal_view;
        let width = view.pane_sash.width.get();
        let Some(current) = view.groups.get_mut(group_index) else { return false };
        let start = weights(current, width);
        if start.len() <= 1 || width == 0. {
            return false;
        }
        let last = start.len() - 1;
        let index = current.active;
        let px_per_weight = width / start.iter().sum::<f32>();
        // The sash between the pair moves by `delta` pixels, toward the pane that grows.
        let (pair, delta) = if index != last {
            (index, if direction == Direction::Right { amount } else { -amount })
        } else {
            (index - 1, if direction == Direction::Left { -amount } else { amount })
        };
        let Some(weights) = dragged_weights(&start, pair, delta, px_per_weight) else { return false };
        current.weights = weights;
        true
    }
}

impl Workbench {
    /// The sashes between the active group's panes, each at the boundary its weights put it.
    pub(super) fn terminal_pane_sashes(&self, group: &Group, part: EntityId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let weights = weights(group, self.terminal_view.pane_sash.width.get());
        let total: f32 = weights.iter().sum();
        let mut before = 0.;
        let mut sashes = Vec::new();
        for index in 0..weights.len().saturating_sub(1) {
            before += weights[index];
            sashes.push(self.terminal_pane_sash(index, before / total, part, cx));
        }
        sashes
    }

    /// The sash after pane `index`, at `at` of the panes' width.
    fn terminal_pane_sash(&self, index: usize, at: f32, part: EntityId, cx: &mut Context<Self>) -> AnyElement {
        let sash = &self.terminal_view.pane_sash;
        let (size, hover_size) = (self.sash_size(), self.sash_hover_size());
        let highlight = div().absolute().top_0().bottom_0().left(px((size - hover_size) / 2.)).w(px(hover_size));
        let active = sash.hovered == Some(index) || sash.drag.as_ref().is_some_and(|drag| drag.index == index);
        div()
            .id(("terminal-pane-sash", index))
            .occlude()
            .debug_selector(move || format!("terminal-pane-sash-{index}").into())
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(at))
            .ml(px(-size / 2.))
            .w(px(size))
            .children(self.sash_highlight(("terminal-pane-sash", index), active, highlight))
            .cursor(CursorStyle::ResizeColumn)
            .on_hover(cx.listener(move |workbench, hovered: &bool, window, cx| {
                let delay = workbench.sash_hover_delay();
                let sash = &mut workbench.terminal_view.pane_sash;
                sash.hovered = None;
                sash.hover = hovered.then(|| {
                    cx.spawn_in(window, async move |workbench, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = workbench.update(cx, move |workbench, cx| {
                            workbench.terminal_view.pane_sash.hovered = Some(index);
                            gpui::App::notify(cx, part);
                        });
                    })
                });
                gpui::App::notify(cx, part);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workbench, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    workbench.start_terminal_pane_drag(index, event, part, cx);
                }),
            )
            .into_any_element()
    }

    /// A press on a sash: a double click gives the panes equal widths, any other press starts a drag.
    pub(super) fn start_terminal_pane_drag(&mut self, index: usize, event: &MouseDownEvent, part: EntityId, cx: &mut Context<Self>) {
        let view = &mut self.terminal_view;
        let width = view.pane_sash.width.get();
        let Some(current) = view.groups.get_mut(view.active_group) else { return };
        if event.click_count == 2 {
            current.weights.clear();
            view.pane_sash.drag = None;
            // SplitView keeps the pointer until the release: a mouse-reporting program gets none without a press.
            view.selecting = SelectionDrag::Canceled;
        } else if width > 0. && index + 1 < current.instances.len() {
            // The sash is the last frame's: a pane that closed since then can have taken it along.
            let start = weights(current, width);
            let px_per_weight = width / start.iter().sum::<f32>();
            view.pane_sash.drag = Some(Drag { panes: current.instances.clone(), index, from: f32::from(event.position.x), start, px_per_weight });
        }
        gpui::App::notify(cx, part);
    }
}

/// Listen on every painted group body. A press and release can both arrive before the next frame, so the rendered frame
/// cannot tell us whether a sash is being dragged.
pub(super) fn track_terminal_pane_sash(workbench: Entity<Workbench>, part: EntityId, window: &mut Window) {
    let pressed = workbench.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
        // A drag whose release a hidden view missed ends at the next press, wherever it lands: a press on a sash
        // starts its own after this.
        if phase.capture() && event.button == MouseButton::Left && pressed.read(cx).terminal_view.pane_sash.drag.is_some() {
            pressed.update(cx, |workbench, cx| {
                workbench.terminal_view.pane_sash.drag = None;
                gpui::App::notify(cx, part);
            });
        }
    });
    let moved = workbench.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if !phase.capture() || moved.read(cx).terminal_view.pane_sash.drag.is_none() {
            return;
        }
        moved.update(cx, |workbench, cx| {
            if event.pressed_button != Some(MouseButton::Left) {
                // A release while the view was hidden must not turn a later hover into a drag.
                workbench.terminal_view.pane_sash.drag = None;
                gpui::App::notify(cx, part);
                return;
            }
            // SplitView takes the pointer during the drag: a mouse-reporting program gets neither its motion nor its release.
            cx.stop_propagation();
            let view = &mut workbench.terminal_view;
            let Some(drag) = &view.pane_sash.drag else { return };
            // The drag belongs to the group of its panes: when a split, a closed pane or a moved terminal changed them, it ends.
            let Some(group) = view.groups.iter().position(|group| group.instances == drag.panes) else {
                view.pane_sash.drag = None;
                // The button is still down: its release must not reach a mouse-reporting program that saw no press.
                view.selecting = SelectionDrag::Canceled;
                gpui::App::notify(cx, part);
                return;
            };
            let delta = f32::from(event.position.x) - drag.from;
            let Some(weights) = dragged_weights(&drag.start, drag.index, delta, drag.px_per_weight) else { return };
            view.groups[group].weights = weights;
            gpui::App::notify(cx, part);
        });
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if !phase.capture() || event.button != MouseButton::Left || workbench.read(cx).terminal_view.pane_sash.drag.is_none() {
            return;
        }
        cx.stop_propagation();
        workbench.update(cx, |workbench, cx| {
            workbench.terminal_view.pane_sash.drag = None;
            gpui::App::notify(cx, part);
        });
    });
}

/// Records the group's painted width for the sashes' drags, and listens for them.
pub(super) fn pane_sash_tracker(workbench: Entity<Workbench>, width: Rc<Cell<f32>>, part: EntityId) -> impl IntoElement + use<> {
    canvas(
        move |bounds, _, _| width.set(f32::from(bounds.size.width)),
        move |_, _, window, _| track_terminal_pane_sash(workbench, part, window),
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_moves_the_boundary_and_keeps_both_panes_above_the_minimum() {
        // 800px over three equal panes: 266.67px each, so one weight is 800 / 3 px.
        let start = [1., 1., 1.];
        let ppw = 800. / 3.;
        let moved = dragged_weights(&start, 0, 100., ppw).unwrap();
        assert!((moved[0] - 1.375).abs() < 1e-5 && (moved[1] - 0.625).abs() < 1e-5 && moved[2] == 1.);
        // Both neighbours stop at 80px.
        let minimum = MINIMUM_WIDTH / ppw;
        let weights = dragged_weights(&start, 0, -10_000., ppw).unwrap();
        assert_eq!(weights[0], minimum);
        assert!((weights[1] - (2. - minimum)).abs() < 1e-5);
        // Two panes that cannot both keep 80px give no drag.
        assert_eq!(dragged_weights(&[0.1, 0.1], 0, 5., 400.), None);
    }

    #[test]
    fn the_minimum_holds_when_the_width_shrinks() {
        // 300px over weights 1, 0.1, 1: the middle pane would show 14px, so it takes 80px and the others share the rest.
        let weights = fit_minimums(vec![1., 0.1, 1.], 300.);
        let per_weight = 300. / 2.1;
        assert!(weights.iter().all(|weight| weight * per_weight >= MINIMUM_WIDTH - 1e-3));
        assert!((weights[1] * per_weight - MINIMUM_WIDTH).abs() < 1e-3);
        assert!((weights.iter().sum::<f32>() - 2.1).abs() < 1e-4);
        // Three panes that cannot all keep 80px stand equal, and a window with room for them keeps its weights.
        assert_eq!(fit_minimums(vec![1., 0.1, 1.], 200.), vec![1., 1., 1.]);
        assert_eq!(fit_minimums(vec![1., 2.], 800.), vec![1., 2.]);
    }
}
