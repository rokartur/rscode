//! windowActions.ts `BaseZoomAction` and platform/window/electron-browser/window.ts `applyZoom`: the View: Zoom In,
//! Zoom Out and Reset Zoom commands change `window.zoomLevel`, one 1.2x step per level from -8 to 8, on the active
//! window or on every window with `window.zoomPerWindow` off.

use gpui::{AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Rgba, Size, Stateful, StatefulInteractiveElement, Styled, Window, div, px};
use serde_json::json;

use super::Workbench;
use super::hover::{HoverContent, HoverOptions, text_width};
use crate::commands::Outcome;

/// `MIN_ZOOM_LEVEL` and `MAX_ZOOM_LEVEL`.
pub(crate) const MIN_ZOOM_LEVEL: f64 = -8.;
pub(crate) const MAX_ZOOM_LEVEL: f64 = 8.;

/// `zoomLevelToZoomFactor`: Electron's `scale := 1.2 ^ level`.
pub(crate) fn factor(level: f64) -> f32 {
    1.2_f64.powf(level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL)) as f32
}

/// `getZoomLevel(window)`: the window's current level, which its paint scale factor carries. A configured level may
/// be fractional, so this only reads the level back out of the factor.
pub(crate) fn level(window: &Window) -> f64 {
    f64::from(window.zoom_factor()).ln() / 1.2_f64.ln()
}

/// A level as the status entry's label shows it, without the noise of the logarithm (`Math.round(level * 100) / 100`
/// with the trailing zeros dropped).
fn level_label(level: f64) -> String {
    format!("{}", (level * 100.).round() / 100.)
}

/// The tooltip's action boxes (window.css `/ .zoom-status`): the codicon buttons and the Reset label, 22px high.
const ZOOM_ACTION_HEIGHT: f32 = 22.;
const ZOOM_GAP: f32 = 10.;

impl Workbench {
    pub(super) fn register_zoom_commands(&mut self) {
        self.commands.register("workbench.action.zoomIn", |workbench, _, window, cx| {
            workbench.zoom_by(1., window, cx);
            Outcome::done()
        });
        self.commands.register("workbench.action.zoomOut", |workbench, _, window, cx| {
            workbench.zoom_by(-1., window, cx);
            Outcome::done()
        });
        self.commands.register("workbench.action.zoomReset", |workbench, _, window, cx| {
            workbench.reset_zoom(window, cx);
            Outcome::done()
        });
    }

    /// `configurationService.getValue('window.zoomLevel')`, 0 when it is not a number.
    pub(crate) fn configured_zoom_level(&self) -> f64 {
        self.setting("window.zoomLevel").as_f64().unwrap_or(0.).clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL)
    }

    /// `window.zoomPerWindow` defaults to true: the commands zoom the active window only.
    fn zoom_per_window(&self) -> bool {
        self.setting("window.zoomPerWindow") != json!(false)
    }

    fn zoom_by(&mut self, delta: f64, window: &mut Window, cx: &mut Context<Self>) {
        // `BaseZoomAction.run`: `Math.round(getZoomLevel(window) + delta)`, as a stored level is whole.
        let level = (level(window) + delta).round().clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        self.apply_zoom(level, window, cx);
    }

    fn reset_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // With every window zoomed, Reset Zoom returns them to 0; otherwise to the configured level.
        let level = if self.zoom_per_window() { self.configured_zoom_level() } else { 0. };
        self.apply_zoom(level, window, cx);
    }

    fn apply_zoom(&mut self, level: f64, window: &mut Window, cx: &mut Context<Self>) {
        if self.zoom_per_window() {
            window.set_zoom_factor(factor(level));
        } else {
            // `ApplyZoomTarget.ALL_WINDOWS` writes the level before it zooms every window. Every level here is whole.
            self.update_setting("window.zoomLevel", json!(level as i64));
            window.set_zoom_factor(factor(level));
            self.zoom_other_windows(level, window, cx);
        }
        cx.notify();
    }

    /// Another window cannot be updated while this one is, so the rest are zoomed at the end of this update.
    fn zoom_other_windows(&self, level: f64, window: &Window, cx: &mut Context<Self>) {
        let current = window.window_handle();
        let factor = factor(level);
        cx.defer(move |cx| {
            for handle in cx.windows() {
                if handle == current {
                    continue;
                }
                let _ = handle.update(cx, |_, window, _| window.set_zoom_factor(factor));
            }
        });
    }

    /// window.ts `ZoomStatusEntry`: while the window's level differs from `window.zoomLevel`, the status bar shows the
    /// zoom in or out glyph and, on hover, the level with Zoom Out, Zoom In, Reset and Settings. `None` at the
    /// configured level.
    pub(super) fn zoom_status_item(&self, window: &Window, foreground: Rgba) -> Option<Stateful<Div>> {
        let level = level(window);
        let configured = self.configured_zoom_level();
        if (level - configured).abs() <= 1e-3 {
            return None;
        }
        // `updateWindowZoomStatusEntry`: an out glyph when the window is below the configured level, an in one above.
        let icon = if level < configured { "zoom-out" } else { "zoom-in" };
        let (margin, padding) = self.status_label_spacing(false, true);
        Some(
            div()
                .id("status-window-zoom")
                .h_full()
                .flex_none()
                .mx(px(margin))
                .px(px(padding))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(self.status_item_icon(icon, 16., foreground))
                .child(self.hover_target("status-window-zoom-hover", HoverContent::Zoom, HoverOptions::status_bar())),
        )
    }

    /// `ZoomStatusEntry.createZoomEntry`: `.zoom-status-left` with Zoom Out, the level and Zoom In, then, 10px apart,
    /// `.zoom-status-right` with Reset and Settings.
    pub(super) fn zoom_hover(&self, window: &Window, cx: &mut Context<Self>) -> (Size<f32>, AnyElement) {
        let foreground = self.color("editorHoverWidget.foreground");
        let hover = self.color("toolbar.hoverBackground");
        let level = level_label(level(window));
        let button = |id: &'static str, command: &'static str, title: &'static str, icon: &str| {
            div()
                .id(id)
                .h(px(ZOOM_ACTION_HEIGHT))
                .w(px(ZOOM_ACTION_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |button| button.bg(hover))
                .tooltip(self.title_tooltip(title.to_owned()))
                .child(self.icon(icon, 16., 16., foreground))
                .on_click(cx.listener(move |workbench, _, window, cx| drop(workbench.execute_command(command, Vec::new(), window, cx))))
        };
        let reset = div()
            .id("zoom-status-reset")
            .h(px(ZOOM_ACTION_HEIGHT))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |button| button.bg(hover))
            .tooltip(self.title_tooltip("Reset".into()))
            .child("Reset")
            .on_click(cx.listener(|workbench, _, window, cx| drop(workbench.execute_command("workbench.action.zoomReset", Vec::new(), window, cx))));
        let settings = div()
            .id("zoom-status-settings")
            .h(px(ZOOM_ACTION_HEIGHT))
            .w(px(ZOOM_ACTION_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |button| button.bg(hover))
            .tooltip(self.title_tooltip("Settings".into()))
            .child(self.icon("gear", 16., 16., foreground))
            .on_click(cx.listener(|workbench, _, window, cx| drop(workbench.execute_command("workbench.action.openSettings", vec![json!("window.zoom")], window, cx))));
        let width = ZOOM_ACTION_HEIGHT + text_width(&level, false, window) + ZOOM_ACTION_HEIGHT + ZOOM_GAP + text_width("Reset", false, window) + 12. + ZOOM_ACTION_HEIGHT;
        let column = div()
            .flex()
            .items_center()
            .child(button("zoom-status-out", "workbench.action.zoomOut", "Zoom Out", "zoom-out"))
            .child(div().px(px(4.)).child(level))
            .child(button("zoom-status-in", "workbench.action.zoomIn", "Zoom In", "zoom-in"))
            .child(div().w(px(ZOOM_GAP)))
            .child(reset)
            .child(settings);
        (Size { width, height: ZOOM_ACTION_HEIGHT }, column.into_any_element())
    }

    /// window.ts `onDidChangeConfiguredWindowZoomLevel`: a changed `window.zoomLevel`, or `window.zoomPerWindow`
    /// turned off, zooms every window to the configured level.
    pub(crate) fn apply_configured_zoom_to_all_windows(&self, cx: &mut Context<Self>) {
        let factor = factor(self.configured_zoom_level());
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = handle.update(cx, |_, window, _| window.set_zoom_factor(factor));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use exthost::scan::scan_extension;
    use gpui::{Entity, TestAppContext, VisualTestContext, px};

    use super::*;
    use crate::host_sync::HostSync;
    use crate::languages::Languages;
    use crate::theme::load_theme;

    fn workbench(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let settings = crate::default_settings();
        let (sender, _) = std::sync::mpsc::channel();
        cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(sender), cx))
    }

    fn run(workbench: &Entity<Workbench>, id: &str, cx: &mut VisualTestContext) {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(id, Vec::new(), window, cx)));
        cx.run_until_parked();
    }

    /// A level is Electron's `1.2 ^ level`, inside -8 to 8.
    #[test]
    fn a_level_is_a_1_2_scale_step() {
        assert!((factor(0.) - 1.).abs() < f32::EPSILON);
        assert!((factor(1.) - 1.2).abs() < 1e-6);
        assert!((factor(-1.) - 1. / 1.2).abs() < 1e-6);
        assert!((factor(99.) - factor(MAX_ZOOM_LEVEL)).abs() < f32::EPSILON);
        assert!((factor(-99.) - factor(MIN_ZOOM_LEVEL)).abs() < f32::EPSILON);
    }

    /// View: Zoom In scales the window and its layout viewport by 1.2; Reset Zoom returns both to 1.
    #[gpui::test]
    fn the_zoom_commands_scale_the_window_and_reset_it(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        let before = cx.update(|window, _| window.viewport_size());
        run(&workbench, "workbench.action.zoomIn", cx);
        let (scale, viewport) = cx.update(|window, _| (window.zoom_factor(), window.viewport_size()));
        assert!((scale - 1.2).abs() < 1e-6);
        assert!((viewport.width - before.width / 1.2).abs() < px(0.01));
        assert!((viewport.height - before.height / 1.2).abs() < px(0.01));
        // A pointer at 120,60 of the window is at 100,50 of the 1.2x layout viewport.
        cx.simulate_mouse_move(gpui::point(px(120.), px(60.)), None, gpui::Modifiers::none());
        let mouse = cx.update(|window, _| window.mouse_position());
        assert!((mouse.x - px(100.)).abs() < px(0.01) && (mouse.y - px(50.)).abs() < px(0.01));
        run(&workbench, "workbench.action.zoomOut", cx);
        assert!((cx.update(|window, _| window.zoom_factor()) - 1.).abs() < 1e-6);
        run(&workbench, "workbench.action.zoomIn", cx);
        run(&workbench, "workbench.action.zoomReset", cx);
        assert!((cx.update(|window, _| window.zoom_factor()) - 1.).abs() < 1e-6);
        run(&workbench, "workbench.action.zoomOut", cx);
        let scale = cx.update(|window, _| window.zoom_factor());
        assert!((scale - 1. / 1.2).abs() < 1e-6);
    }

    /// A configured fractional level stays fractional, Zoom In rounds it as upstream does (`Math.round(0.5 + 1)`),
    /// and the status entry shows only while the window differs from `window.zoomLevel`.
    #[gpui::test]
    fn a_fractional_level_survives_and_the_status_entry_follows_it(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        cx.update(|window, _| window.set_zoom_factor(factor(0.5)));
        let current = cx.update(|window, _| level(window));
        assert!((current - 0.5).abs() < 1e-6);
        let entry = |cx: &mut VisualTestContext| {
            workbench.update_in(cx, |workbench, window, _| workbench.zoom_status_item(window, gpui::black().into()).is_some())
        };
        assert!(entry(cx));
        run(&workbench, "workbench.action.zoomIn", cx);
        assert!((cx.update(|window, _| window.zoom_factor()) - factor(2.)).abs() < 1e-6);
        run(&workbench, "workbench.action.zoomReset", cx);
        assert!(!entry(cx));
    }
}
