use std::path::Path;

use exthost::scan::scan_extension;
use gpui::{Decorations, TestAppContext, Tiling};

use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

fn workbench<'a>(settings_json: &str, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext) {
    themed_workbench("Dark Modern", settings_json, cx)
}

fn themed_workbench<'a>(theme: &str, settings_json: &str, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], theme).unwrap();
    let user = std::env::temp_dir().join(format!("code-gpui-title-bar-style-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&user);
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(user.join("settings.json"), settings_json).unwrap();
    let removed = user.clone();
    cx.on_quit(move || drop(std::fs::remove_dir_all(removed)));
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), user, None)));
    cx.add_window_view(|_, cx| {
        Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(std::sync::mpsc::channel().0), cx)
    })
}

/// The platform decorates the window with `decorations`, and the window draws again (main.rs's observer does that
/// in the app; auxiliary_windows/tests.rs checks the editor window's).
fn decorate(decorations: Decorations, cx: &mut gpui::VisualTestContext) {
    let window = cx.update(|window, _| window.window_handle());
    cx.simulate_window_decorations_change(window, decorations);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

/// What the window draws of its frame after the platform decorated it with `decorations`: the window controls and
/// the resize edges.
fn frame(settings_json: &str, decorations: Decorations, cx: &mut TestAppContext) -> (bool, bool) {
    let (_, cx) = workbench(settings_json, cx);
    decorate(decorations, cx);
    let controls = ["window-minimize", "window-maximize", "window-close"].map(|id| cx.debug_bounds(id).is_some());
    let edges = ["window-resize-top", "window-resize-left", "window-resize-bottom-right"].map(|id| cx.debug_bounds(id).is_some());
    assert!(controls.iter().all(|shown| *shown == controls[0]), "{controls:?}");
    assert!(edges.iter().all(|shown| *shown == edges[0]), "{edges:?}");
    (controls[0], edges[0])
}

#[gpui::test]
fn a_client_decorated_linux_window_draws_its_controls_and_resize_edges(cx: &mut TestAppContext) {
    assert_eq!(frame("{}", Decorations::Client { tiling: Tiling::default() }, cx), (true, true));
}

#[gpui::test]
fn a_server_decorated_linux_window_leaves_its_frame_to_the_desktop(cx: &mut TestAppContext) {
    assert_eq!(frame(r#"{ "window.titleBarStyle": "native" }"#, Decorations::Server, cx), (false, false));
}

#[gpui::test]
fn hidden_window_controls_keep_the_resize_edges(cx: &mut TestAppContext) {
    assert_eq!(frame(r#"{ "window.controlsStyle": "hidden" }"#, Decorations::Client { tiling: Tiling::default() }, cx), (false, true));
}

/// titlebarPart.ts `createContentArea`: a window that draws its frame shows the app icon, 35px wide, then the custom
/// menu bar unless `window.menuBarVisibility` hides it; one the desktop decorates shows neither.
#[gpui::test]
fn the_app_icon_and_the_custom_menu_bar_show_in_a_window_that_draws_its_frame(cx: &mut TestAppContext) {
    let shown = |settings_json: &str, decorations: Decorations, cx: &mut TestAppContext| {
        let (_, cx) = workbench(settings_json, cx);
        decorate(decorations, cx);
        (cx.debug_bounds("window-appicon").map(|icon| icon.size.width), cx.debug_bounds("menubar-0").map(|menu| menu.origin.x))
    };
    let client = || Decorations::Client { tiling: Tiling::default() };
    assert_eq!(shown("{}", client(), cx), (Some(gpui::px(35.)), Some(gpui::px(35.))));
    assert_eq!(shown(r#"{ "window.menuBarVisibility": "hidden" }"#, client(), cx), (Some(gpui::px(35.)), None));
    assert_eq!(shown(r#"{ "window.titleBarStyle": "native", "window.menuStyle": "custom" }"#, Decorations::Server, cx), (None, Some(gpui::px(0.))));
}

/// Under the desktop's title bar: window.ts `hasNativeMenu` puts the menu bar in a row of its own above the custom
/// title bar, which layoutService.ts `shouldShowCustomTitleBar` hides when it is empty or under `never`.
#[gpui::test]
fn a_native_title_bar_shows_the_menu_bar_above_the_custom_title_bar_unless_it_is_hidden(cx: &mut TestAppContext) {
    let shown = |settings_json: &str, cx: &mut TestAppContext| {
        let (_, cx) = workbench(settings_json, cx);
        decorate(Decorations::Server, cx);
        let top = |id: &'static str, cx: &mut gpui::VisualTestContext| cx.debug_bounds(id).map(|bounds| bounds.origin.y);
        (top("native-menubar", cx), top("titlebar", cx), cx.debug_bounds("window-appicon").is_some())
    };
    let native = r#""window.titleBarStyle": "native""#;
    assert_eq!(shown(&format!("{{ {native} }}"), cx), (Some(gpui::px(0.)), Some(gpui::px(24.)), false));
    assert_eq!(shown(&format!(r#"{{ {native}, "window.customTitleBarVisibility": "never" }}"#), cx), (Some(gpui::px(0.)), None, false));
    let empty = r#""window.commandCenter": false, "workbench.layoutControl.enabled": false"#;
    assert_eq!(shown(&format!("{{ {native}, {empty} }}"), cx), (Some(gpui::px(0.)), None, false));
    assert_eq!(shown(&format!(r#"{{ {native}, "window.menuBarVisibility": "hidden" }}"#), cx), (None, Some(gpui::px(0.)), false));
    assert_eq!(shown(&format!(r#"{{ {empty}, "window.customTitleBarVisibility": "never" }}"#), cx).1, Some(gpui::px(0.)), "never counts only under a native title bar");
}

/// Every resize edge and corner, in `resize_edges` order.
const RESIZE_EDGES: [&str; 8] = [
    "window-resize-top",
    "window-resize-bottom",
    "window-resize-left",
    "window-resize-right",
    "window-resize-top-left",
    "window-resize-top-right",
    "window-resize-bottom-left",
    "window-resize-bottom-right",
];

/// How far the resize edge `id` stops short of the window's `side`.
fn distance_to(side: &str, id: &'static str, cx: &mut gpui::VisualTestContext) -> gpui::Pixels {
    let size = cx.update(|window, _| window.viewport_size());
    let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is drawn"));
    match side {
        "top" => bounds.top(),
        "bottom" => size.height - bounds.bottom(),
        "left" => bounds.left(),
        _ => size.width - bounds.right(),
    }
}

/// An edge tiled against the screen or another window does not resize, nor do the corners at its ends; the edges
/// along it then run to the window's corner instead of leaving the end to the corner.
#[gpui::test]
fn tiled_edges_do_not_resize(cx: &mut TestAppContext) {
    let (_, cx) = workbench("{}", cx);
    // The tiled side, the edges and corners it hides, the edges along it.
    let sides = [
        ("top", ["window-resize-top", "window-resize-top-left", "window-resize-top-right"], ["window-resize-left", "window-resize-right"]),
        ("bottom", ["window-resize-bottom", "window-resize-bottom-left", "window-resize-bottom-right"], ["window-resize-left", "window-resize-right"]),
        ("left", ["window-resize-left", "window-resize-top-left", "window-resize-bottom-left"], ["window-resize-top", "window-resize-bottom"]),
        ("right", ["window-resize-right", "window-resize-top-right", "window-resize-bottom-right"], ["window-resize-top", "window-resize-bottom"]),
    ];
    for (side, hidden, along) in sides {
        let tiling = Tiling { top: side == "top", bottom: side == "bottom", left: side == "left", right: side == "right" };
        decorate(Decorations::Client { tiling }, cx);
        let drawn: Vec<&str> = RESIZE_EDGES.into_iter().filter(|id| cx.debug_bounds(id).is_some()).collect();
        let expected: Vec<&str> = RESIZE_EDGES.into_iter().filter(|id| !hidden.contains(id)).collect();
        assert_eq!(drawn, expected, "{side} tiled");
        for id in along {
            assert_eq!(distance_to(side, id, cx), gpui::px(0.), "{id} with {side} tiled");
        }
    }
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    for (side, _, along) in sides {
        for id in along {
            assert_eq!(distance_to(side, id, cx), super::RESIZE_CORNER, "{id} leaves its {side} end to the corner");
        }
    }
}

/// A Wayland compositor without xdg-decoration gives a `native` window client decorations: the workbench draws its
/// frame then, or the window would have none.
#[gpui::test]
fn a_native_window_the_platform_gave_client_decorations_draws_its_frame(cx: &mut TestAppContext) {
    // `window.controlsStyle` `hidden` counts only under the custom title bar (window.ts `getWindowControlsStyle`).
    let settings = r#"{ "window.titleBarStyle": "native", "window.controlsStyle": "hidden" }"#;
    assert_eq!(frame(settings, Decorations::Client { tiling: Tiling::default() }, cx), (true, true));
}

/// titlebarpart.css `.fullscreen .window-controls-container`: no window controls and no resize edges in full screen.
#[gpui::test]
fn a_full_screen_window_draws_no_frame(cx: &mut TestAppContext) {
    let (_, cx) = workbench("{}", cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    cx.update(|window, _| window.toggle_fullscreen());
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.update(|window, _| window.is_fullscreen()));
    assert_eq!((cx.debug_bounds("window-close").is_some(), cx.debug_bounds("window-resize-top").is_some()), (false, false));
}

/// Clicks the window control `id` of a client-decorated window; what the window asked the platform for.
fn click_control(id: &'static str, cx: &mut TestAppContext) -> Vec<gpui::TestWindowRequest> {
    let (_, cx) = workbench("{}", cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    let control = cx.debug_bounds(id).expect("the control is drawn");
    cx.simulate_click(control.center(), gpui::Modifiers::default());
    cx.window_requests()
}

#[gpui::test]
fn the_minimize_and_maximize_controls_ask_the_platform(cx: &mut TestAppContext) {
    for (id, request) in [("window-minimize", gpui::TestWindowRequest::Minimize), ("window-maximize", gpui::TestWindowRequest::Zoom)] {
        assert_eq!(click_control(id, cx), [request], "{id}");
    }
}

#[gpui::test]
fn a_maximized_window_has_no_resize_edges(cx: &mut TestAppContext) {
    let (_, cx) = workbench("{}", cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    let maximize = cx.debug_bounds("window-maximize").expect("the maximize control");
    cx.simulate_click(maximize.center(), gpui::Modifiers::default());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.update(|window, _| window.is_maximized()));
    assert!(cx.debug_bounds("window-resize-top").is_none(), "no resize edges");
}

/// electron-browser titlebarPart.ts: Close is `closeWindow`, which asks the lifecycle first.
#[gpui::test]
fn the_close_control_runs_close_window(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench("{}", cx);
    let runs = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = runs.clone();
    workbench.update(cx, |workbench, _| {
        workbench.commands.register("workbench.action.closeWindow", move |_, _, _, _| {
            counted.set(counted.get() + 1);
            crate::commands::Outcome::done()
        })
    });
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    let control = cx.debug_bounds("window-close").expect("the control is drawn");
    cx.simulate_click(control.center(), gpui::Modifiers::default());
    assert_eq!(runs.get(), 1);
}

#[gpui::test]
fn the_edges_and_corners_resize_the_window_from_their_side(cx: &mut TestAppContext) {
    use gpui::ResizeEdge;
    let (_, cx) = workbench("{}", cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    for id in RESIZE_EDGES {
        let edge = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is drawn"));
        cx.simulate_click(edge.center(), gpui::Modifiers::default());
    }
    let sides = [ResizeEdge::Top, ResizeEdge::Bottom, ResizeEdge::Left, ResizeEdge::Right, ResizeEdge::TopLeft, ResizeEdge::TopRight, ResizeEdge::BottomLeft, ResizeEdge::BottomRight];
    assert_eq!(cx.window_requests(), sides.map(gpui::TestWindowRequest::Resize));
}

/// Without the command center the bar is 30px high (titlebarPart.ts `minimumHeight`), and it leaves the window title
/// to the desktop's title bar when it has one (titlebarPart.ts `createTitle` is the custom title bar's).
#[gpui::test]
fn without_the_command_center_the_bar_is_30px_and_titled_only_when_frameless(cx: &mut TestAppContext) {
    let (_, cx) = workbench(r#"{ "window.commandCenter": false }"#, cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    assert_eq!(cx.debug_bounds("window-close").map(|control| control.size.height), Some(gpui::px(30.)));
    assert!(cx.debug_bounds("window-title").is_some_and(|title| title.size.width > gpui::px(0.)), "the title text is drawn");
    decorate(Decorations::Server, cx);
    assert!(cx.debug_bounds("window-title").is_none());
}

/// relauncher.ts: `window.titleBarStyle` applies after a restart, so a window keeps the style it opened with when the
/// restart is declined; with it, `window.controlsStyle` `hidden` (custom title bar only) keeps hiding the controls.
#[gpui::test]
fn a_title_bar_style_change_without_a_restart_keeps_the_window_controls(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(r#"{ "window.controlsStyle": "hidden", "window.dialogStyle": "custom" }"#, cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    assert!(cx.debug_bounds("window-close").is_none());
    let render = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| {
            window.activate_window();
            window.refresh();
        });
        cx.run_until_parked();
    };
    render(cx);
    workbench.update(cx, |workbench, _| workbench.update_setting("window.titleBarStyle", serde_json::json!("native")));
    render(cx);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.dialogs.len()), 1, "the change asks to restart");
    workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(1, cx));
    render(cx);
    assert!(workbench.read_with(cx, |workbench, _| workbench.dialogs.is_empty()), "the restart is declined");
    assert!(cx.debug_bounds("window-close").is_none(), "the window keeps its custom title bar's hidden controls");
}

/// relauncher.contribution.ts asks to restart for `window.controlsStyle` off macOS: declined, the controls stay as
/// the app started with them.
#[gpui::test]
fn a_controls_style_change_applies_after_the_restart(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(r#"{ "window.controlsStyle": "hidden", "window.dialogStyle": "custom" }"#, cx);
    decorate(Decorations::Client { tiling: Tiling::default() }, cx);
    let render = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| {
            window.activate_window();
            window.refresh();
        });
        cx.run_until_parked();
    };
    render(cx);
    workbench.update(cx, |workbench, _| workbench.update_setting("window.controlsStyle", serde_json::json!("custom")));
    render(cx);
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.dialogs.len()), 1, "the change asks to restart");
    assert!(cx.debug_bounds("window-close").is_none(), "the controls stay hidden until the restart");
}

/// titlebarPart.ts `updateStyles`: on Linux the controls' hover follows the title bar's background (`.light` when it
/// `isLighter`), not the theme's kind.
#[gpui::test]
fn the_window_controls_hover_follows_the_title_bar_background(cx: &mut TestAppContext) {
    let customized = |color: &str| format!(r#"{{ "workbench.colorCustomizations": {{ "titleBar.activeBackground": "{color}", "titleBar.inactiveBackground": "{color}" }} }}"#);
    for (theme, bar, hover) in [("Light Modern", "#000000", 0xffffff1a), ("Dark Modern", "#ffffff", 0x0000001a)] {
        let (_, cx) = themed_workbench(theme, &customized(bar), cx);
        // An active window: an inactive bar draws its contents at 0.6 opacity.
        cx.update(|window, _| window.activate_window());
        decorate(Decorations::Client { tiling: Tiling::default() }, cx);
        let control = cx.debug_bounds("window-minimize").expect("the minimize control");
        cx.simulate_mouse_move(control.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        let painted = cx.update(|window, _| {
            let center = control.center().scale(window.scale_factor());
            window.painted_quads().into_iter().filter(|quad| quad.bounds.contains(&center)).map(|quad| quad.background).collect::<Vec<_>>()
        });
        let hover = gpui::Background::from(gpui::Hsla::from(gpui::rgba(hover)));
        assert!(painted.contains(&hover), "{theme} with a {bar} bar: the hovered control paints {hover:?}, painted {painted:?}");
    }
}
