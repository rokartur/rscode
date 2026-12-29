//! windowActions.ts `BaseZoomAction` and platform/window/electron-browser/window.ts `applyZoom`: View: Zoom In,
//! Zoom Out and Reset Zoom scale the whole window, as Chromium's page zoom does. Each window, an editor window too,
//! has its level; with `window.zoomPerWindow` off, the commands write `window.zoomLevel` and zoom the workbench's
//! windows together. Another workbench follows through its own settings.

use config::configuration::Overrides;
use gpui::{AnyElement, Context, ElementId, Keystroke, Pixels, Rgba, Size, Window, div, prelude::*, px};
use serde_json::json;

use super::Workbench;
use super::hover::{FONT_SIZE, HoverContent, HoverOptions, LINE_HEIGHT, text_width};
use crate::commands::Outcome;
use crate::main_thread_status_bar::StatusEntry;
use crate::nls::{localize_args, localize_key};
use crate::windows_state::{MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL, zoom_level_to_factor};

/// window.ts `ZoomStatusEntry`: the entry's id, and its priority on the right, ahead of the editor's entries.
const STATUS_ENTRY: &str = "status.windowZoom";
pub(super) const STATUS_ENTRY_PRIORITY: f64 = 102.;

/// window.ts `createZoomEntry`: the items of the tooltip's two action bars. An action is its command, label key, label and
/// codicon; the level, a disabled action upstream, is `None`.
const TOOLTIP_ITEMS: [Option<(&str, &str, &str, Option<&str>)>; 5] = [
    Some(("workbench.action.zoomOut", "vs/workbench/electron-browser/window#zoomOut", "Zoom Out", Some("remove"))),
    None,
    Some(("workbench.action.zoomIn", "vs/workbench/electron-browser/window#zoomIn", "Zoom In", Some("plus"))),
    Some(("workbench.action.zoomReset", "vs/workbench/electron-browser/window#zoomReset", "Reset", None)),
    Some(("workbench.action.openSettings", "vs/workbench/electron-browser/window#zoomSettings", "Settings", Some("settings-gear"))),
];
const TOOLTIP_BARS: [std::ops::Range<usize>; 2] = [0..3, 3..5];
/// window.css `.zoom-status-right`.
const TOOLTIP_RIGHT_MARGIN: f32 = 10.;
/// actionbar.css `.action-label`: 11px text in 3px of padding; hover.css draws a codicon at the tooltip's font size.
const ACTION_FONT_SIZE: f32 = 11.;
const ACTION_PADDING: f32 = 3.;
const ACTION_RADIUS: f32 = 4.;

/// titlebarPart.ts `preventZoom` (titlebarpart.css `.counter-zoom`): zoomed out, the title bar stays as large as the
/// window's own buttons. A title bar length times this is that length in the window's zoomed pixels.
/// shortcut: the title bar's actions that other parts draw too (editor actions, the docked debug toolbar, the update entry,
/// an extension's buttons) do not take it and shrink with the window.
pub(super) fn title_bar_counter_zoom(window: &Window) -> f32 {
    (1. / window.zoom_factor()).max(1.)
}

/// `px` for the title bar's lengths (`title_bar_counter_zoom`).
pub(super) fn counter_zoomed(window: &Window) -> impl Fn(f32) -> Pixels + Copy + use<> {
    let zoom = title_bar_counter_zoom(window);
    move |length| px(length * zoom)
}

/// The item of the tooltip a key moves the focus to, none for the tooltip itself: hoverWidget.ts `addFocusTrap` takes Tab
/// around the tooltip and the first item of each bar, actionbar.ts the arrows, Home and End around inside a bar.
pub(super) fn next_tooltip_item(focused: Option<usize>, keystroke: &Keystroke) -> Option<Option<usize>> {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.alt {
        return None;
    }
    let bar_of = |item: usize| TOOLTIP_BARS.iter().position(|bar| bar.contains(&item)).expect("every item is in a bar");
    if keystroke.key == "tab" {
        let stop = focused.map_or(0, |item| bar_of(item) + 1);
        let next = (stop + if modifiers.shift { 2 } else { 1 }) % 3;
        return Some(next.checked_sub(1).map(|bar| TOOLTIP_BARS[bar].start));
    }
    let item = focused.filter(|_| !modifiers.shift)?;
    let bar = &TOOLTIP_BARS[bar_of(item)];
    let last = bar.end - 1;
    Some(Some(match keystroke.key.as_str() {
        "left" => if item == bar.start { last } else { item - 1 },
        "right" => if item == last { bar.start } else { item + 1 },
        "home" => bar.start,
        "end" => last,
        _ => return None,
    }))
}

/// window.ts `applyZoom` on one window. macOS's buttons stay in the middle of the title bar (electron-browser
/// titlebarPart.ts `layout`, window.ts `getMacOSWindowControlsPosition`).
pub(super) fn apply_zoom(level: f64, window: &mut Window) {
    let factor = zoom_level_to_factor(level);
    window.set_zoom_factor(factor);
    #[cfg(target_os = "macos")]
    {
        let offset = px((((35. * factor.max(1.)).round() - 14.) / 2.).floor());
        window.set_traffic_light_position(gpui::point(offset, offset));
    }
}

impl Workbench {
    pub(crate) fn register_window_zoom_commands(&mut self) {
        self.commands.register("workbench.action.zoomIn", |workbench, _, window, cx| workbench.zoom_step(1., window, cx));
        self.commands.register("workbench.action.zoomOut", |workbench, _, window, cx| workbench.zoom_step(-1., window, cx));
        self.commands.register("workbench.action.zoomReset", |workbench, _, window, cx| {
            let level = if workbench.zoom_per_window() { workbench.configured_zoom_level() } else { 0. };
            workbench.set_zoom_level(level, window, cx)
        });
    }

    /// `window.zoomPerWindow`, on unless the setting is exactly `false`.
    pub(super) fn zoom_per_window(&self) -> bool {
        self.settings.lock().unwrap().get_value(Some("window.zoomPerWindow"), &Overrides::default()) != Some(json!(false))
    }

    /// The `window.zoomLevel` setting: the level a window follows until it has one of its own.
    pub(crate) fn configured_zoom_level(&self) -> f64 {
        crate::windows_state::configured_zoom_level(&self.settings.lock().unwrap())
    }

    /// The level the main window shows: its own, else the setting.
    pub(crate) fn current_zoom_level(&self) -> f64 {
        self.zoom_level.unwrap_or_else(|| self.configured_zoom_level())
    }

    /// windowImpl.ts `getZoomLevel` of a window that loads: its own `level`, else the setting.
    pub(crate) fn restore_zoom_level(&mut self, level: Option<f64>, window: &mut Window) {
        self.zoom_level = level;
        apply_zoom(self.current_zoom_level(), window);
    }

    /// `getZoomLevel` of the window of `part`, the main window's without one.
    pub(super) fn part_zoom_level(&self, part: Option<u32>) -> f64 {
        part.and_then(|part| self.auxiliary_windows.zoom_level(part)).unwrap_or_else(|| self.current_zoom_level())
    }

    fn zoom_step(&mut self, delta: f64, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let level = self.part_zoom_level(self.auxiliary_part_of_window(window)) + delta;
        // `Math.round`: a half rounds up, also below zero.
        self.set_zoom_level((level + 0.5).floor(), window, cx)
    }

    /// `BaseZoomAction.setZoomLevel`: a level past a limit changes nothing (microsoft/vscode#48357), nor does a
    /// setting that cannot be written.
    fn set_zoom_level(&mut self, level: f64, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if !(MIN_ZOOM_LEVEL..=MAX_ZOOM_LEVEL).contains(&level) {
            return Outcome::done();
        }
        if !self.zoom_per_window() {
            let before = self.model_creation_options();
            let written = self.settings.lock().unwrap().update_value_derived("window.zoomLevel", Some(&json!(level as i64)));
            match written {
                Ok(change) if !change.is_empty() => self.configuration_changed(&change, before, cx),
                Ok(_) => {}
                Err(error) => return Outcome::error(error),
            }
            self.zoom_all_windows(level, cx);
            return Outcome::done();
        }
        match self.auxiliary_part_of_window(window) {
            Some(part) => self.auxiliary_windows.set_zoom_level(Some(part), level),
            None => self.set_main_zoom_level(level),
        }
        let viewport = window.viewport_size();
        apply_zoom(level, window);
        self.window_zoomed(window.viewport_size() - viewport, self.own_zoom_level(window).is_some(), window, cx);
        cx.notify();
        Outcome::done()
    }

    /// window.ts `updateWindowZoomStatusEntry`: while the window's level is not the setting's, a prominent entry that shows
    /// its tooltip on a click.
    pub(super) fn window_zoom_status_entry(&self, foreground: Rgba, window: &Window, cx: &mut Context<Self>) -> Option<(bool, AnyElement)> {
        let level = self.own_zoom_level(window)?;
        let entry = StatusEntry {
            entry_id: STATUS_ENTRY.into(),
            extension_id: None,
            id: STATUS_ENTRY.into(),
            name: localize_key(Some("vs/workbench/electron-browser/window#status.windowZoom"), "Window Zoom").into_owned(),
            text: if level < self.configured_zoom_level() { "$(zoom-out)" } else { "$(zoom-in)" }.into(),
            tooltip: None,
            command: None,
            color: None,
            background_color: None,
            kind: Some("prominent"),
            align_left: false,
            priority: STATUS_ENTRY_PRIORITY,
            secondary: 0,
            show_progress: false,
        };
        // Each window draws an entry of its own.
        let hover = ElementId::from((STATUS_ENTRY, window.window_handle().window_id().as_u64()));
        let item = self.extension_status_item(&entry, false, foreground, cx);
        let item = self
            .status_item_hover(item.cursor_pointer(), entry.kind)
            .role(gpui::Role::Button)
            .aria_label(entry.name.clone())
            .child(self.hover_target(hover.clone(), HoverContent::WindowZoom, HoverOptions::status_bar()))
            .on_click(cx.listener(move |workbench, _, window, cx| workbench.show_status_tooltip(&hover, window, cx)));
        self.status_bar_entry(&entry.id, &entry.name, None, true, item, cx)
    }

    /// The window's level while it is not the setting's.
    fn own_zoom_level(&self, window: &Window) -> Option<f64> {
        let level = match self.auxiliary_part_of_window(window) {
            Some(part) => self.auxiliary_windows.zoom_level(part),
            None => self.zoom_level,
        };
        level.filter(|level| *level != self.configured_zoom_level())
    }

    /// window.ts `updateZoomLevelLabel`'s tooltip. Its factor is `1.2 ^ level` also where Chromium stops zooming.
    pub(super) fn zoom_level_title(&self, window: &Window) -> String {
        let level = self.part_zoom_level(self.auxiliary_part_of_window(window));
        let percent = (1.2_f64.powf(level) * 100.).round();
        localize_args("vs/workbench/electron-browser/window#zoomNumber", "Zoom Level: {0} ({1}%)", &[&level.to_string(), &percent.to_string()])
    }

    /// window.ts `createZoomEntry`'s tooltip (window.css `.zoom-status`) and its size. `focused` is the item with the keyboard
    /// focus.
    pub(super) fn window_zoom_tooltip(&self, focused: Option<usize>, window: &Window, cx: &mut Context<Self>) -> (Size<f32>, AnyElement) {
        let foreground = self.color("editorHoverWidget.foreground");
        let hover = self.color("toolbar.hoverBackground");
        let border = self.theme.color("focusBorder");
        let context = self.key_context(window);
        let mut width = TOOLTIP_RIGHT_MARGIN;
        let items = TOOLTIP_ITEMS.iter().enumerate().map(|(index, action)| {
            let (command, title, label, icon) = match action {
                Some((command, key, label, icon)) => {
                    let label = localize_key(Some(key), label);
                    (Some(*command), self.keybindings.resolver.append_keybinding(&label, command, &context), label.into_owned(), *icon)
                }
                None => (None, self.zoom_level_title(window), self.part_zoom_level(self.auxiliary_part_of_window(window)).to_string(), None),
            };
            width += 2. * ACTION_PADDING + icon.map_or_else(|| text_width(&label, false, window) * ACTION_FONT_SIZE / FONT_SIZE, |_| FONT_SIZE);
            let id = command.unwrap_or("level");
            let has_focus = focused == Some(index);
            div()
                .id(id)
                .debug_selector(|| format!("zoom-tooltip-{id}"))
                .role(if command.is_some() { gpui::Role::Button } else { gpui::Role::Label })
                .aria_label(title.clone())
                .when(has_focus, |item| item.aria_active_descendant())
                .relative()
                .when(index == TOOLTIP_BARS[1].start, |item| item.ml(px(TOOLTIP_RIGHT_MARGIN)))
                .p(px(ACTION_PADDING))
                .rounded(px(ACTION_RADIUS))
                .tooltip(self.title_tooltip(title))
                .map(|item| match icon {
                    Some(icon) => item.child(self.icon(icon, FONT_SIZE, FONT_SIZE, foreground)),
                    None => item.child(label),
                })
                // hover.css `a:focus`.
                .when_some(border.filter(|_| has_focus), |item, border| item.child(div().absolute().inset_0().rounded(px(ACTION_RADIUS)).border_1().border_color(border)))
                .when(command.is_some(), |item| {
                    item.cursor_pointer()
                        .hover(move |item| item.bg(hover))
                        .on_click(cx.listener(move |workbench, _, window, cx| workbench.run_zoom_tooltip_item(index, window, cx)))
                })
        });
        let row = div().flex().items_center().text_size(px(ACTION_FONT_SIZE)).children(items);
        (Size { width, height: LINE_HEIGHT + 2. * ACTION_PADDING }, row.into_any_element())
    }

    pub(super) fn run_zoom_tooltip_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((command, ..)) = TOOLTIP_ITEMS[index] else { return };
        let arguments = if command == "workbench.action.openSettings" { vec![json!("window.zoom")] } else { Vec::new() };
        self.execute_command(command, arguments, window, cx);
    }

    /// window.ts `handleOnDidChangeZoomLevel`: only a level other than the setting is the window's own.
    fn set_main_zoom_level(&mut self, level: f64) {
        self.zoom_level = (level != self.configured_zoom_level()).then_some(level);
    }

    /// `applyZoom(level, ApplyZoomTarget.ALL_WINDOWS)`: the main window and its editor windows. Deferred, because
    /// this runs inside the update of one of them.
    fn zoom_all_windows(&mut self, level: f64, cx: &mut Context<Self>) {
        self.set_main_zoom_level(level);
        self.auxiliary_windows.set_zoom_level(None, level);
        self.hide_window_zoom_tooltip(cx);
        let handles = self.auxiliary_windows.handles();
        cx.defer(move |cx| {
            for handle in handles {
                let _ = handle.update(cx, |_, window, _| apply_zoom(level, window));
            }
        });
        cx.notify();
    }

    /// window.ts `onDidChangeConfiguredWindowZoomLevel`.
    pub(super) fn apply_configured_zoom(&mut self, cx: &mut Context<Self>) {
        self.zoom_all_windows(self.configured_zoom_level(), cx);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use config::registry::Registry;
    use config::service::Settings;
    use gpui::{TestAppContext, VisualTestContext};

    use crate::host_sync::HostSync;
    use crate::languages::Languages;
    use crate::theme::load_theme;
    use crate::workbench::Workbench;

    fn workbench(cx: &mut TestAppContext) -> (gpui::Entity<Workbench>, &mut VisualTestContext) {
        workbench_with("default", "{}", None, cx)
    }

    /// A workbench with the user settings `user`, and a folder with `.vscode/settings.json` `folder`.
    fn workbench_with<'a>(name: &str, user: &str, folder: Option<&str>, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut VisualTestContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = load_theme(&[themes], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("rscode-window-zoom-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("User")).unwrap();
        std::fs::write(dir.join("User/settings.json"), user).unwrap();
        let workspace = folder.map(|settings| {
            std::fs::create_dir_all(dir.join("folder/.vscode")).unwrap();
            std::fs::write(dir.join("folder/.vscode/settings.json"), settings).unwrap();
            config::workspace::Workspace::folder(dir.join("folder"))
        });
        let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), workspace.clone())));
        let host = HostSync::new(std::sync::mpsc::channel().0);
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root, workspace, Languages::new(&[]), settings, host, cx));
        cx.run_until_parked();
        (workbench, cx)
    }

    fn run(workbench: &gpui::Entity<Workbench>, id: &str, cx: &mut VisualTestContext) {
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(id, Vec::new(), window, cx)));
        cx.run_until_parked();
    }

    fn zoom(cx: &mut VisualTestContext, workbench: &gpui::Entity<Workbench>) -> (f64, f32) {
        let level = workbench.read_with(cx, |workbench, _| workbench.current_zoom_level());
        let factor = cx.update(|window, _| window.zoom_factor());
        (level, factor)
    }

    #[gpui::test]
    fn zoom_in_scales_the_window_and_reset_follows_the_setting(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        assert_eq!(zoom(cx, &workbench), (0., 1.));

        run(&workbench, "workbench.action.zoomIn", cx);
        let (level, factor) = zoom(cx, &workbench);
        assert_eq!(level, 1.);
        assert!((factor - 1.2).abs() < 1e-5, "each level is 20% larger, got {factor}");

        run(&workbench, "workbench.action.zoomOut", cx);
        assert_eq!(zoom(cx, &workbench), (0., 1.));

        run(&workbench, "workbench.action.zoomIn", cx);
        run(&workbench, "workbench.action.zoomReset", cx);
        assert_eq!(zoom(cx, &workbench), (0., 1.), "Reset Zoom returns the window to the window.zoomLevel setting");
    }

    /// With `window.zoomPerWindow` off the setting is written where it is defined, so each step counts from the last.
    #[gpui::test]
    fn shared_zoom_steps_past_a_level_the_folder_sets(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("folder", r#"{ "window.zoomPerWindow": false }"#, Some(r#"{ "window.zoomLevel": 2 }"#), cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        let (level, factor) = zoom(cx, &workbench);
        assert_eq!((level, workbench.read_with(cx, |workbench, _| workbench.configured_zoom_level())), (4., 4.));
        assert!((factor - 1.2_f32.powi(4)).abs() < 1e-4, "got {factor}");
    }

    /// windowActions.ts awaits `updateValue` before `applyZoom`.
    #[gpui::test]
    fn a_setting_that_cannot_be_written_leaves_the_zoom(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("refused", r#"{ "window.zoomPerWindow": false, "#, None, cx);
        let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("workbench.action.zoomIn", Vec::new(), window, cx));
        cx.run_until_parked();
        assert!(matches!(outcome, crate::commands::Outcome::Ready(Err(_))), "the command fails, which warns the user");
        assert_eq!(zoom(cx, &workbench), (0., 1.));
    }

    /// titlebarPart.ts `preventZoom`: the bar grows with the window, and shrinks no further than the window's buttons.
    #[gpui::test]
    fn the_title_bar_keeps_its_size_while_the_window_is_zoomed_out(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        let mut sizes = |command: &str| {
            run(&workbench, command, cx);
            run(&workbench, command, cx);
            let factor = zoom(cx, &workbench).1;
            let mut on_screen = |selector: &'static str| (f32::from(cx.debug_bounds(selector).unwrap().size.height) * factor * 10.).round() / 10.;
            let sizes = [on_screen("titlebar"), on_screen("command-center-center"), on_screen("workbench.action.togglePanel")];
            run(&workbench, "workbench.action.zoomReset", cx);
            sizes
        };
        assert_eq!(sizes("workbench.action.zoomOut"), [35., 24., 22.]);
        // To the half pixel layout snaps to.
        assert_eq!(sizes("workbench.action.zoomIn"), [50.5, 34.5, 31.5]);
    }

    /// modalEditorPart.ts takes the title bar's height, which `preventZoom` keeps on the screen, off the window's.
    #[gpui::test]
    fn a_maximized_modal_editor_starts_below_a_zoomed_out_title_bar(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("modal", "{}", None, cx);
        for command in ["workbench.action.zoomOut", "workbench.action.zoomOut", "workbench.action.openGlobalKeybindings", "workbench.action.toggleModalEditorMaximized"] {
            run(&workbench, command, cx);
        }
        let (title_bar, modal) = (drawn("titlebar", cx).unwrap(), drawn("modal-editor", cx).expect("the keyboard shortcuts open in a modal editor"));
        assert!(modal.top() > title_bar.bottom() - gpui::px(1.), "{modal:?} is under {title_bar:?}");
    }

    const ENTRY: &str = "status-bar-entry-status.windowZoom";
    const TOOLTIP: &str = "workbench-hover";

    /// Where the last frame drew `selector`, in the window's zoomed pixels.
    fn drawn(selector: &'static str, cx: &mut VisualTestContext) -> Option<gpui::Bounds<gpui::Pixels>> {
        cx.run_until_parked();
        cx.update(|window, cx| drop(window.draw(cx)));
        cx.debug_bounds(selector)
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let center = drawn(selector, cx).unwrap_or_else(|| panic!("{selector} is not drawn")).center();
        let factor = cx.update(|window, _| window.zoom_factor());
        cx.simulate_click(center * factor, gpui::Modifiers::none());
        cx.run_until_parked();
    }

    /// window.ts `updateWindowZoomStatusEntry`.
    #[gpui::test]
    fn the_status_bar_has_a_zoom_entry_while_the_level_is_not_the_setting(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("entry", r#"{ "window.zoomLevel": 1 }"#, None, cx);
        // Startup zooms a window to its setting; a test window has to ask for it.
        run(&workbench, "workbench.action.zoomReset", cx);
        assert_eq!((zoom(cx, &workbench).0, drawn(ENTRY, cx)), (1., None));
        for (command, icon) in [("workbench.action.zoomIn", "codicon-zoom-in"), ("workbench.action.zoomOut", "codicon-zoom-out")] {
            run(&workbench, command, cx);
            assert!(drawn(ENTRY, cx).is_some(), "{command} shows the entry");
            assert!(drawn(icon, cx).is_some(), "{command} draws {icon}");
            run(&workbench, "workbench.action.zoomReset", cx);
            assert_eq!(drawn(ENTRY, cx), None);
        }
    }

    /// The entry's priority is 102: right of an extension's entry above it, left of one between it and the editor's.
    #[gpui::test]
    fn the_zoom_entry_takes_its_place_among_the_extensions_entries(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("entry-order", "{}", None, cx);
        workbench.update(cx, |workbench, _| {
            for (id, priority) in [("above", 103.), ("below", 101.)] {
                crate::main_thread_status_bar::set_or_update_entry(&mut workbench.status_entries, crate::main_thread_status_bar::StatusEntry {
                    entry_id: id.into(),
                    extension_id: None,
                    id: id.into(),
                    name: id.into(),
                    text: id.into(),
                    tooltip: None,
                    command: None,
                    color: None,
                    background_color: None,
                    kind: None,
                    align_left: false,
                    priority,
                    secondary: 0,
                    show_progress: false,
                });
            }
        });
        run(&workbench, "workbench.action.zoomIn", cx);
        let [above, entry, below] = ["status-bar-entry-above", ENTRY, "status-bar-entry-below"].map(|selector| drawn(selector, cx).unwrap_or_else(|| panic!("{selector} is not drawn")));
        assert!(above.right() <= entry.left() && entry.right() <= below.left(), "got {above:?}, {entry:?}, {below:?}");
    }

    /// window.ts `createZoomEntry`: a click shows the tooltip (`ShowTooltipCommand`), which stays while its actions zoom
    /// the window under it, until a click outside it or until the entry goes.
    #[gpui::test]
    fn the_zoom_entrys_tooltip_stays_on_its_entry_until_the_level_is_the_settings(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip", "{}", None, cx);
        let text = |cx: &mut VisualTestContext| workbench.update_in(cx, |workbench, window, _| workbench.last_hover_text(window));
        run(&workbench, "workbench.action.zoomIn", cx);
        click(ENTRY, cx);
        assert_eq!(text(cx).as_deref(), Some("Zoom Level: 1 (120%)"));
        for level in [2., 3., 4.] {
            click("zoom-tooltip-workbench.action.zoomIn", cx);
            assert_eq!(zoom(cx, &workbench).0, level);
            let (entry, tooltip) = (drawn(ENTRY, cx).unwrap(), drawn(TOOLTIP, cx).unwrap());
            assert!(tooltip.left() <= entry.center().x && entry.center().x <= tooltip.right(), "at level {level} the tooltip {tooltip:?} is not above {entry:?}");
            assert!((entry.top() - tooltip.bottom()).abs() < gpui::px(8.), "at level {level} the tooltip {tooltip:?} left {entry:?}");
        }
        click("zoom-tooltip-workbench.action.zoomOut", cx);
        assert_eq!((zoom(cx, &workbench).0, text(cx).as_deref()), (3., Some("Zoom Level: 3 (173%)")));
        let empty_editor = cx.update(|window, _| window.viewport_size().center() * window.zoom_factor());
        cx.simulate_click(empty_editor, gpui::Modifiers::none());
        assert_eq!(drawn(TOOLTIP, cx), None, "a click outside the tooltip closes it");

        click(ENTRY, cx);
        click("zoom-tooltip-workbench.action.zoomReset", cx);
        assert_eq!(zoom(cx, &workbench), (0., 1.));
        assert_eq!((drawn(ENTRY, cx), drawn(TOOLTIP, cx)), (None, None), "the tooltip goes with its entry");
    }

    /// window.ts `updateZoomLevelLabel` rounds `1.2 ^ level`, also where Chromium stops zooming.
    #[gpui::test]
    fn the_zoom_tooltip_names_the_level_as_vs_code_does(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-level", "{}", None, cx);
        for _ in 0..8 {
            run(&workbench, "workbench.action.zoomOut", cx);
        }
        click(ENTRY, cx);
        let text = workbench.update_in(cx, |workbench, window, _| workbench.last_hover_text(window));
        assert_eq!(text.as_deref(), Some("Zoom Level: -8 (23%)"));
    }

    /// hoverWidget.ts `addFocusTrap` and actionbar.ts: the tooltip takes the focus, Tab goes through the first action of its
    /// two bars, the arrows move inside a bar, Enter and Space run the action, and Escape closes the tooltip.
    #[gpui::test]
    fn the_zoom_tooltips_actions_run_from_the_keyboard(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-keys", "{}", None, cx);
        let focus_border = workbench.read_with(cx, |workbench, _| gpui::Hsla::from(workbench.theme.color("focusBorder").unwrap()));
        let has_focus_border = |selector: &'static str, cx: &mut VisualTestContext| {
            let bounds = drawn(selector, cx).unwrap();
            let scale = cx.update(|window, _| window.scale_factor());
            let close = |scaled: gpui::ScaledPixels, length: gpui::Pixels| (scaled.0 / scale - f32::from(length)).abs() < 1.;
            cx.read_rendered_frame(|scene, _| scene.quads.iter().any(|quad| quad.border_color == focus_border && quad.border_widths.top.0 > 0. && close(quad.bounds.origin.x, bounds.origin.x) && close(quad.bounds.size.width, bounds.size.width)))
        };
        run(&workbench, "workbench.action.zoomIn", cx);
        click(ENTRY, cx);
        assert!(has_focus_border(TOOLTIP, cx));
        cx.simulate_keystrokes("tab");
        assert!(has_focus_border("zoom-tooltip-workbench.action.zoomOut", cx));
        cx.simulate_keystrokes("right");
        assert!(has_focus_border("zoom-tooltip-level", cx), "right of Zoom Out is the level");
        cx.simulate_keystrokes("enter");
        assert_eq!(zoom(cx, &workbench).0, 1., "which runs nothing");
        cx.simulate_keystrokes("right enter");
        assert_eq!(zoom(cx, &workbench).0, 2., "right of the level is Zoom In");
        cx.simulate_keystrokes("right space");
        assert_eq!(zoom(cx, &workbench).0, 1., "and past it Zoom Out again");
        cx.simulate_keystrokes("end enter home enter");
        assert_eq!(zoom(cx, &workbench).0, 1., "End is Zoom In, Home is Zoom Out");
        cx.simulate_keystrokes("escape");
        assert_eq!(drawn(TOOLTIP, cx), None);

        click(ENTRY, cx);
        cx.simulate_keystrokes("tab tab tab enter");
        assert_eq!(zoom(cx, &workbench).0, 1., "past the second bar the tooltip itself has the focus");
        cx.simulate_keystrokes("shift-tab enter");
        assert_eq!((zoom(cx, &workbench).0, drawn(TOOLTIP, cx)), (0., None), "the second bar starts with Reset");
    }

    /// Whether the tooltip has the keyboard focus, and whether the status bar has it, where a click on the entry puts it first.
    fn focused(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> (bool, bool) {
        workbench.update_in(cx, |workbench, window, _| (workbench.workbench_hover_focus.is_focused(window), workbench.status_bar_focus.is_focused(window)))
    }

    /// hoverService.ts `_createHover`'s `onDispose`: whatever closes the tooltip, the focus it had goes back to where it was.
    #[gpui::test]
    fn the_zoom_tooltip_gives_its_focus_back_when_something_else_closes_it(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-focus", "{}", None, cx);
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.watch_window_focus(window, cx);
            window.activate_window();
        });
        run(&workbench, "workbench.action.zoomIn", cx);
        type Close = fn(&gpui::Entity<Workbench>, &mut VisualTestContext);
        let closings: [(&str, Close); 4] = [
            // hoverWidget.ts: "Hide when the window loses focus".
            ("another app took the focus", |_, cx| cx.deactivate_window()),
            ("a press on an empty editor", |_, cx| {
                let empty_editor = cx.update(|window, _| window.viewport_size().center() * window.zoom_factor());
                cx.simulate_mouse_down(empty_editor, gpui::MouseButton::Left, gpui::Modifiers::none());
            }),
            ("a press on a button with a hover of its own", |_, cx| click("workbench.action.navigateBack", cx)),
            // window.ts `onDidChangeConfiguredWindowZoomLevel` disposes the entry too, so this one is last.
            ("the setting changed", |workbench, cx| workbench.update(cx, |workbench, cx| workbench.apply_configured_zoom(cx))),
        ];
        for (closing, close) in closings {
            click(ENTRY, cx);
            assert_eq!(focused(&workbench, cx), (true, false), "{closing}");
            close(&workbench, cx);
            assert_eq!(drawn(TOOLTIP, cx), None, "{closing}");
            assert_eq!(focused(&workbench, cx), (false, true), "{closing}");
        }
        assert_eq!(drawn(ENTRY, cx), None);
    }

    /// quickInputController.ts `hide`: closing the command palette puts the focus back into the tooltip, or into the editor when
    /// the tooltip closed meanwhile.
    #[gpui::test]
    fn the_command_palette_gives_the_focus_back_to_an_open_zoom_tooltip(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-palette", "{}", None, cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        click(ENTRY, cx);
        run(&workbench, "workbench.action.showCommands", cx);
        assert_eq!(focused(&workbench, cx), (false, false));
        run(&workbench, "workbench.action.closeQuickOpen", cx);
        assert_eq!(focused(&workbench, cx), (true, false));
        assert!(drawn(TOOLTIP, cx).is_some());

        run(&workbench, "workbench.action.showCommands", cx);
        let row = drawn("quick-input-label", cx).unwrap().center() * cx.update(|window, _| window.zoom_factor());
        cx.simulate_mouse_down(row, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(drawn(TOOLTIP, cx), None, "a press in the palette is outside the tooltip");
        run(&workbench, "workbench.action.closeQuickOpen", cx);
        assert!(workbench.update_in(cx, |workbench, window, _| workbench.editor_focus.is_focused(window)));
    }

    /// `onDispose` gives back only a focus the tooltip still has.
    #[gpui::test]
    fn the_zoom_tooltip_leaves_a_focus_that_moved_on_where_it_is(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-focus-elsewhere", "{}", None, cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        click(ENTRY, cx);
        workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.editor_focus, cx));
        run(&workbench, "workbench.action.zoomReset", cx);
        assert_eq!(drawn(TOOLTIP, cx), None);
        assert!(workbench.update_in(cx, |workbench, window, _| workbench.editor_focus.is_focused(window)));
    }

    /// base/browser/ui/hover/hoverWidget.ts gives the tooltip its role; in the DOM the action with the focus is what a screen
    /// reader reads.
    #[gpui::test]
    fn a_screen_reader_follows_the_focus_through_the_zoom_tooltip(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-screen-reader", "{}", None, cx);
        cx.simulate_accessibility_activation();
        run(&workbench, "workbench.action.zoomIn", cx);
        click(ENTRY, cx);
        let mut read = |keys: &str| {
            cx.simulate_keystrokes(keys);
            cx.update(|window, cx| drop(window.draw(cx)));
            let tree: serde_json::Value = serde_json::from_str(&cx.update(|window, _| window.debug_a11y_tree_json()).unwrap()).unwrap();
            let focus = ["active_descendant_focus", "gpui_focus"].iter().find_map(|focus| tree[focus].as_str());
            let aria = &tree["nodes"][focus.expect("the focus is on a node")]["aria"];
            format!("{} {}", aria["role"].as_str().unwrap(), aria["label"].as_str().unwrap())
        };
        assert_eq!(read(""), "Tooltip Zoom Level: 1 (120%)");
        assert_eq!(read("tab"), "Button Zoom Out");
        assert_eq!(read("right"), "Label Zoom Level: 1 (120%)");
        assert_eq!(read("right"), "Button Zoom In");
        assert_eq!(read("enter"), "Button Zoom In");
        assert_eq!(read("tab"), "Button Reset");
        assert_eq!(read("shift-tab shift-tab"), "Tooltip Zoom Level: 2 (144%)");
    }

    /// The tooltip a resting pointer opened stays while the pointer goes on to its actions.
    #[gpui::test]
    fn the_pointer_reaches_the_zoom_tooltip_it_opened(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("tooltip-pointer", "{}", None, cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        let factor = cx.update(|window, _| window.zoom_factor());
        let entry = drawn(ENTRY, cx).unwrap().center() * factor;
        cx.simulate_mouse_move(entry, None, gpui::Modifiers::none());
        cx.executor().advance_clock(std::time::Duration::from_millis(1600));
        let action = drawn("zoom-tooltip-workbench.action.zoomIn", cx).expect("shown on hover").center() * factor;
        cx.simulate_mouse_move(action, None, gpui::Modifiers::none());
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        click("zoom-tooltip-workbench.action.zoomIn", cx);
        assert_eq!(zoom(cx, &workbench).0, 2.);
    }

    /// Each window reads its own workspace's settings.
    #[gpui::test]
    fn a_folders_zoom_settings_leave_another_workbench_alone(cx: &mut TestAppContext) {
        let (other, other_cx) = workbench_with("other", "{}", None, cx);
        run(&other, "workbench.action.zoomIn", other_cx);
        let before = zoom(other_cx, &other);
        let (workbench, cx) = workbench_with("own", "{}", Some("{}"), &mut other_cx.cx);
        let folder = workbench.read_with(cx, |workbench, _| workbench.settings.lock().unwrap().workspace.as_ref().unwrap().folders[0].fs_path().to_path_buf());
        std::fs::write(folder.join(".vscode/settings.json"), r#"{ "window.zoomLevel": 3, "window.zoomPerWindow": false }"#).unwrap();
        workbench.update(cx, |workbench, cx| workbench.reload_changed_settings_files(cx));
        cx.run_until_parked();
        let (level, factor) = zoom(cx, &workbench);
        assert_eq!(level, 3.);
        assert!((factor - 1.2_f32.powi(3)).abs() < 1e-4, "got {factor}");
        let mut other_cx = VisualTestContext::from_window(other.read_with(cx, |other, _| other.auxiliary_windows.handles()[0]), cx);
        assert_eq!(zoom(&mut other_cx, &other), before);
    }

    #[gpui::test]
    fn the_default_shortcuts_zoom_the_window(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("shortcuts", "{}", None, cx);
        let no_user_keybindings = std::env::temp_dir().join(format!("rscode-window-zoom-shortcuts-{}/User/keybindings.json", std::process::id()));
        // An earlier process with this id may have left its folder.
        let _ = std::fs::remove_file(&no_user_keybindings);
        assert!(!no_user_keybindings.exists());
        workbench.update(cx, |workbench, _| workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), no_user_keybindings));
        cx.simulate_keystrokes(&crate::keybindings::primary_keys("secondary-="));
        assert_eq!(zoom(cx, &workbench).0, 1.);
        cx.simulate_keystrokes(&crate::keybindings::primary_keys("secondary--"));
        assert_eq!(zoom(cx, &workbench), (0., 1.));
    }

    /// Platform input reaches a window through the callback GPUI's `reentrant_window` registers, which replaces the
    /// one `Window::new` registers: a zoomed window must still get pointer positions in its own pixels.
    #[gpui::test]
    fn a_zoomed_window_gets_pointer_positions_in_its_own_pixels(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        use gpui::{InteractiveElement as _, IntoElement, MouseButton, Point, Pixels, Render, Styled as _, div, point, px};

        struct Clicks(Rc<Cell<Option<Point<Pixels>>>>);
        impl Render for Clicks {
            fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let clicked = self.0.clone();
                div().size_full().on_mouse_down(MouseButton::Left, move |event, _, _| clicked.set(Some(event.position)))
            }
        }

        let clicked = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            |_, _| Clicks(clicked)
        });
        cx.update(|window, _| window.set_zoom_factor(2.0));
        cx.run_until_parked();

        cx.simulate_mouse_down(point(px(100.), px(60.)), MouseButton::Left, Default::default());

        assert_eq!(clicked.get(), Some(point(px(50.), px(30.))), "the platform's position, divided by the zoom factor");
    }
}
