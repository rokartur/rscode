//! windowActions.ts `BaseZoomAction` and platform/window/electron-browser/window.ts `applyZoom`: View: Zoom In,
//! Zoom Out and Reset Zoom scale the whole window, as Chromium's page zoom does. Each window, an editor window too,
//! has its level; with `window.zoomPerWindow` off, the commands write `window.zoomLevel` and zoom the workbench's
//! windows together. Another workbench follows through its own settings.

use config::configuration::Overrides;
use gpui::{Context, Pixels, Window, px};
use serde_json::json;

use super::Workbench;
use crate::commands::Outcome;
use crate::windows_state::{MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL, zoom_level_to_factor};

/// titlebarPart.ts `preventZoom` (titlebarpart.css `.counter-zoom`): zoomed out, the title bar stays as large as the
/// window's own buttons. A title bar length times this is that length in the window's zoomed pixels.
pub(super) fn title_bar_counter_zoom(window: &Window) -> f32 {
    (1. / window.zoom_factor()).max(1.)
}

/// `px` for the title bar's lengths (`title_bar_counter_zoom`).
pub(super) fn counter_zoomed(window: &Window) -> impl Fn(f32) -> Pixels + Copy + use<> {
    let zoom = title_bar_counter_zoom(window);
    move |length| px(length * zoom)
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

/// `window.zoomPerWindow` in `settings`, on unless the setting is exactly `false`.
pub(super) fn zoom_per_window_in(settings: &config::service::Settings) -> bool {
    settings.get_value(Some("window.zoomPerWindow"), &Overrides::default()) != Some(json!(false))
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
        zoom_per_window_in(&self.settings.lock().unwrap())
    }

    /// The `window.zoomLevel` setting: the level a window follows until it has one of its own.
    pub(crate) fn configured_zoom_level(&self) -> f64 {
        crate::windows_state::configured_zoom_level(&self.settings.lock().unwrap())
    }

    /// The level the main window shows: its own, else the setting.
    pub(crate) fn current_zoom_level(&self) -> f64 {
        self.zoom_level.unwrap_or_else(|| self.configured_zoom_level())
    }

    /// Restores a loading window's zoom level: its own `level` when `window.zoomPerWindow` is on, else the
    /// configured `window.zoomLevel` (so shared mode is enforced on startup restore).
    pub(crate) fn restore_zoom_level(&mut self, level: Option<f64>, window: &mut Window) {
        let per_window = self.zoom_per_window();
        self.zoom_level = per_window.then_some(level).flatten();
        self.last_configured_zoom = (self.configured_zoom_level(), per_window);
        apply_zoom(self.current_zoom_level(), window);
    }

    /// `getZoomLevel` of the window of `part`, the main window's without one.
    pub(super) fn part_zoom_level(&self, part: Option<u32>) -> f64 {
        part.and_then(|part| self.auxiliary_windows.zoom_level(part)).unwrap_or_else(|| self.current_zoom_level())
    }

    fn zoom_step(&mut self, delta: f64, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // In shared mode step from the authoritative setting, not a potentially stale window cache.
        let base = if self.zoom_per_window() { self.part_zoom_level(self.auxiliary_part_of_window(window)) } else { self.configured_zoom_level() };
        let level = base + delta;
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
            // Matches upstream `updateValue('window.zoomLevel', level)` without a target (sync write, matching other
            // settings commands in this repo; moving writes off the UI thread is a settings-service follow-up).
            let written = self.settings.lock().unwrap().update_value_derived("window.zoomLevel", Some(&json!(level as i64)));
            match written {
                Ok(change) if !change.is_empty() => self.configuration_changed(&change, before, cx),
                Ok(_) => {}
                Err(error) => return Outcome::error(error),
            }
            self.zoom_all_windows(level, Some(window.window_handle()), cx);
            return Outcome::done();
        }
        match self.auxiliary_part_of_window(window) {
            Some(part) => self.auxiliary_windows.set_zoom_level(Some(part), level),
            None => self.set_main_zoom_level(level),
        }
        apply_zoom(level, window);
        cx.notify();
        Outcome::done()
    }

    /// window.ts `handleOnDidChangeZoomLevel`: only a level other than the setting is the window's own.
    fn set_main_zoom_level(&mut self, level: f64) {
        self.zoom_level = (level != self.configured_zoom_level()).then_some(level);
    }

    /// `applyZoom(level, ApplyZoomTarget.ALL_WINDOWS)`: the main window and its editor windows. Deferred, because
    /// this runs inside the update of one of them; `issuing` ensures the calling window is zoomed even before its
    /// first render populates `auxiliary_windows.main_window`.
    fn zoom_all_windows(&mut self, level: f64, issuing: Option<gpui::AnyWindowHandle>, cx: &mut Context<Self>) {
        self.set_main_zoom_level(level);
        self.auxiliary_windows.set_zoom_level(None, level);
        let mut handles = self.auxiliary_windows.handles();
        if let Some(handle) = issuing
            && !handles.contains(&handle)
        {
            handles.push(handle);
        }
        cx.defer(move |cx| {
            for handle in handles {
                let _ = handle.update(cx, |_, window, _| apply_zoom(level, window));
            }
        });
        cx.notify();
    }

    /// window.ts `onDidChangeConfiguredWindowZoomLevel`.
    pub(super) fn apply_configured_zoom(&mut self, cx: &mut Context<Self>) {
        self.zoom_all_windows(self.configured_zoom_level(), None, cx);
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

    fn temp_dir(name: &str) -> std::path::PathBuf {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("rscode-window-zoom-{name}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn workbench(cx: &mut TestAppContext) -> (gpui::Entity<Workbench>, &mut VisualTestContext) {
        workbench_with("default", "{}", None, cx)
    }

    /// A workbench with the user settings `user`, and a folder with `.vscode/settings.json` `folder`.
    fn workbench_with<'a>(name: &str, user: &str, folder: Option<&str>, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut VisualTestContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = load_theme(&[themes], "Dark Modern").unwrap();
        let dir = temp_dir(name);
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

    /// In shared mode, Zoom In computes from the authoritative `window.zoomLevel` setting rather than a stale cache.
    #[gpui::test]
    fn shared_zoom_step_reads_the_configured_setting_over_a_stale_window_zoom(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("shared-stale", r#"{ "window.zoomPerWindow": false }"#, None, cx);
        let user_settings = workbench.read_with(cx, |workbench, _| workbench.settings.lock().unwrap().user_home().join("settings.json"));
        // Seed a stale window-level cache directly because `restore_zoom_level` enforces shared mode on restore.
        workbench.update(cx, |workbench, _| workbench.zoom_level = Some(0.));
        std::fs::write(&user_settings, r#"{ "window.zoomPerWindow": false, "window.zoomLevel": 2 }"#).unwrap();
        // Reload settings without firing `configuration_changed` so the window still displays level 0.
        workbench.update(cx, |workbench, _| {
            let _ = workbench.settings.lock().unwrap().reload_changed_files();
        });
        assert_eq!(zoom(cx, &workbench), (0., 1.));
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.configured_zoom_level()), 2.);

        run(&workbench, "workbench.action.zoomIn", cx);
        assert_eq!(zoom(cx, &workbench), (3., crate::windows_state::zoom_level_to_factor(3.)));
    }

    /// Startup restore must not let a persisted per-window zoom level override `window.zoomPerWindow: false`.
    #[gpui::test]
    fn restore_zoom_level_enforces_shared_mode_over_saved_level(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("restore-shared", r#"{ "window.zoomPerWindow": false, "window.zoomLevel": 1 }"#, None, cx);
        workbench.update_in(cx, |workbench, window, _| workbench.restore_zoom_level(Some(4.), window));
        assert_eq!(zoom(cx, &workbench), (1., crate::windows_state::zoom_level_to_factor(1.)));
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.zoom_level), None);
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.last_configured_zoom), (1., false));
    }

    /// Matches VS Code `windowActions.ts` (`updateValue('window.zoomLevel', level)` without a target): when a folder
    /// sets `window.zoomPerWindow: false` and leaves `window.zoomLevel` unset, shared zoom writes user scope.
    #[gpui::test]
    fn shared_zoom_with_folder_zoom_per_window_false_writes_user_level(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("shared-folder-scope", "{}", Some(r#"{ "window.zoomPerWindow": false }"#), cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        assert_eq!(zoom(cx, &workbench).0, 1.);
        let (user_settings, folder_settings) = workbench.read_with(cx, |workbench, _| {
            let settings = workbench.settings.lock().unwrap();
            (settings.user_home().join("settings.json"), settings.workspace.as_ref().unwrap().folders[0].fs_path().join(".vscode/settings.json"))
        });
        assert!(std::fs::read_to_string(user_settings).unwrap().contains(r#""window.zoomLevel": 1"#));
        assert!(!std::fs::read_to_string(folder_settings).unwrap().contains("window.zoomLevel"));
    }

    /// Touching `window.zoomLevel` in configuration without changing this workbench's effective value leaves local
    /// per-window zoom intact (e.g. another workbench edited profile-level settings under a workspace override).
    #[gpui::test]
    fn touching_zoom_level_without_changing_effective_value_keeps_per_window_zoom(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench_with("unchanged-effective", r#"{ "window.zoomLevel": 0 }"#, Some(r#"{ "window.zoomLevel": 2 }"#), cx);
        run(&workbench, "workbench.action.zoomIn", cx);
        assert_eq!(zoom(cx, &workbench).0, 3.);
        let user_settings = workbench.read_with(cx, |workbench, _| workbench.settings.lock().unwrap().user_home().join("settings.json"));
        std::fs::write(&user_settings, r#"{ "window.zoomLevel": 1, "files.autoSave": "off" }"#).unwrap();
        workbench.update(cx, |workbench, cx| {
            workbench.reload_changed_settings_files(cx);
            let before = workbench.model_creation_options();
            let change = config::model::Change { keys: vec!["window.zoomLevel".into()], overrides: Vec::new() };
            workbench.configuration_changed(&change, before, cx);
        });
        cx.run_until_parked();
        assert_eq!(zoom(cx, &workbench).0, 3.);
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
        let (workbench, cx) = workbench(cx);
        let no_user_keybindings = temp_dir("shortcuts").join("keybindings.json");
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
