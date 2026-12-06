//! `window.titleBarStyle` and `window.controlsStyle` on Linux (window.ts `getTitleBarStyle`,
//! `getWindowControlsStyle`): `custom` opens the window without the desktop's title bar and the workbench's title bar
//! draws the window controls, moves the window and the window's edges resize it, as Electron's frameless window with
//! electron-browser titlebarPart.ts does; `native` keeps the desktop's title bar. `window.titleBarStyle` is read when the
//! window opens and a change asks to restart (relauncher.rs). `window.controlsStyle` is read on every render, so a change
//! applies live; upstream asks to restart for it on Windows and Linux (relauncher.contribution.ts), port/notes.md. On
//! Linux the controls' hover follows the bar's background (menubar.rs `window_controls`). macOS and Windows keep their
//! own title bar paths, Windows its hover from the theme's kind.

#[cfg(test)]
mod tests;

use gpui::{Decorations, Window, WindowDecorations};
use serde_json::Value;

/// The `WindowOptions::window_decorations` of a workbench window: on Linux the custom title bar is a frameless window
/// (windows.ts `defaultBrowserWindowOptions`, `frame: false`), the platform's default elsewhere.
/// window.ts `getTitleBarStyle` off macOS (`nativeTabs` and `nativeFullScreen` count on macOS only): `native`, or
/// `custom` for anything else.
pub fn window_options_decorations(title_bar_style: &Value) -> Option<WindowDecorations> {
    cfg!(target_os = "linux").then(|| if title_bar_style == "native" { WindowDecorations::Server } else { WindowDecorations::Client })
}

/// Whether the workbench draws the window's frame: on Linux when the window got client decorations, which can differ
/// from what it asked for (X11 without a compositor keeps the server's, a Wayland compositor without
/// xdg-decoration gives the client's).
pub fn draws_window_frame(window: &Window) -> bool {
    cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Client { .. })
}

/// A frameless window's resize border (titlebarpart.css `.resizer`, 4px, and Electron's resize border on the other
/// edges): an edge tiled against the screen or another window, and every edge of a maximized or full screen window,
/// does not resize.
const RESIZE_BORDER: f32 = 4.;
const RESIZE_CORNER: f32 = 2. * RESIZE_BORDER;

/// The edges that resize a window the workbench draws the frame of, over the rest of the window's root.
pub fn resize_edges(window: &Window) -> Option<gpui::Div> {
    use gpui::{CursorStyle, InteractiveElement, MouseButton, ParentElement, ResizeEdge, Styled, div, px};
    if !cfg!(target_os = "linux") || window.is_fullscreen() || window.is_maximized() {
        return None;
    }
    let Decorations::Client { tiling } = window.window_decorations() else { return None };
    let edge = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).debug_selector(move || id.to_owned()).absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    let (border, corner) = (px(RESIZE_BORDER), px(RESIZE_CORNER));
    // An edge leaves its ends to the corners, and runs to the window's corner where the neighbouring edge is tiled
    // (no corner there).
    let end = |neighbour_tiled: bool| if neighbour_tiled { px(0.) } else { corner };
    let mut edges = Vec::new();
    if !tiling.top {
        edges.push(edge("window-resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(end(tiling.left)).right(end(tiling.right)).h(border));
    }
    if !tiling.bottom {
        edges.push(edge("window-resize-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(end(tiling.left)).right(end(tiling.right)).h(border));
    }
    if !tiling.left {
        edges.push(edge("window-resize-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(end(tiling.top)).bottom(end(tiling.bottom)).w(border));
    }
    if !tiling.right {
        edges.push(edge("window-resize-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(end(tiling.top)).bottom(end(tiling.bottom)).w(border));
    }
    let corners = [
        ("window-resize-top-left", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight, tiling.top || tiling.left),
        ("window-resize-top-right", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft, tiling.top || tiling.right),
        ("window-resize-bottom-left", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft, tiling.bottom || tiling.left),
        ("window-resize-bottom-right", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight, tiling.bottom || tiling.right),
    ];
    for (id, resize, cursor, tiled) in corners {
        if tiled {
            continue;
        }
        let corner_edge = edge(id, resize, cursor).size(corner);
        let corner_edge = match resize {
            ResizeEdge::TopLeft => corner_edge.top_0().left_0(),
            ResizeEdge::TopRight => corner_edge.top_0().right_0(),
            ResizeEdge::BottomLeft => corner_edge.bottom_0().left_0(),
            _ => corner_edge.bottom_0().right_0(),
        };
        edges.push(corner_edge);
    }
    Some(div().absolute().size_full().top_0().left_0().children(edges))
}

/// GPUI reports a decorations change (a compositor started, an edge tiled) as an appearance change, which redraws
/// nothing by itself; the title bar is a cached part view.
pub fn refresh_on_decorations_change(window: &Window) {
    if cfg!(target_os = "linux") {
        window.observe_window_appearance(|window, _| window.refresh()).detach();
    }
}
