//! platform/webview on Linux: a WebKitGTK view in a GTK offscreen window, loading upstream's host page
//! (src/vs/workbench/contrib/webview/browser/pre/index.html) as macos.rs does. GPUI draws the view's pixels from a
//! dynamic texture and hands it the pointer and the keys over its box, on X11 and Wayland alike: a Wayland surface cannot
//! hold another client's (port/notes.md milestone 23, "Webviews"). WebKitGTK refuses a scheme handler on `https`, so a
//! TLS proxy on loopback, set as the view's https proxy, stands in for the service worker: it answers
//! `https://*.vscode-webview.vscode-cdn.net` and `https://*.vscode-resource.vscode-cdn.net` with a certificate the
//! view's context trusts for those hosts only, and tunnels every other host. A script message handler stands in for the
//! window `message` event, as on macOS. GTK runs on GPUI's main thread, iterated by `pump_gtk`.

use std::cell::{Cell, OnceCell, RefCell};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::unix::fs::MetadataExt;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::Duration;

use async_openssl::SslStream;
use base64::Engine;
use futures::channel::oneshot;
use futures::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use gpui::{
    AnyWindowHandle, App, Bounds, ContentMask, DevicePixels, DispatchPhase, DynamicTexture, Hitbox, HitboxBehavior, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent,
    Window, canvas, point, prelude::*, px, size,
};
use gtk::glib::translate::{FromGlibPtrFull, ToGlibPtr};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use openssl::pkey::PKey;
use openssl::ssl::{Ssl, SslContext, SslMethod};
use openssl::x509::X509;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
pub use std::rc::Rc as Retained;
use webkit2gtk::{
    NetworkProxyMode, NetworkProxySettings, SecurityManagerExt, SettingsExt, UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebContext, WebContextExt, WebInspectorExt,
    WebViewExt, WebsiteDataManagerExt,
};
use x11::xlib;

use super::{BRIDGE_SCRIPT, PAGE_KEY, HOST_SITE, HTTP_LOOPBACK_ONLY_RULES, MESSAGE_HANDLER, RESOURCE_AUTHORITY, Resources, Response, Webview, css_color, is_subdomain, reason};
use crate::theme::Theme;

/// The view of a webview, which `place` shows.
pub type View = Rc<Offscreen>;

mod pump;

thread_local! {
    static SUPPORTED: OnceCell<bool> = const { OnceCell::new() };
    /// Every live view, for `pump_gtk` to upload what GTK painted and to hand keys to the one with the keyboard.
    static VIEWS: RefCell<Vec<Weak<Offscreen>>> = const { RefCell::new(Vec::new()) };
    /// The style of the views' GTK popups for the workbench's theme (`set_popup_theme`), and the provider that holds it
    /// once GTK runs.
    static POPUP_STYLE: RefCell<(String, Option<gtk::CssProvider>)> = const { RefCell::new((String::new(), None)) };
    /// The straight-alpha rows `Offscreen::upload` hands GPUI. Every upload runs on this thread, one after another
    /// (`upload_painted`), so the views share one buffer, as large as the largest region, kept between uploads so a
    /// frame allocates nothing and freed with the last view.
    static PIXELS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// GTK lives on the thread that initialized it: GPUI's main thread, which unit tests do not run on.
pub fn supported() -> bool {
    SUPPORTED.with(|supported| *supported.get_or_init(|| std::thread::current().name() == Some("main") && init_gtk()))
}

/// `gtk::init` on GPUI's backend: in GPUI's X11 session GDK is held to X11 before GTK opens a display (a Wayland
/// desktop with `WAYLAND_DISPLAY` unset still offers GTK `wayland-0`), so message boxes can be transient for GPUI's
/// window (`gpui_x_window`).
fn init_gtk() -> bool {
    if !gtk::is_initialized() && crate::guess_compositor() == "X11" {
        gdk::set_allowed_backends("x11");
    }
    if gtk::init().is_err() {
        return false;
    }
    follow_popups_to_anchors();
    POPUP_STYLE.with(|style| {
        let (css, provider) = &mut *style.borrow_mut();
        let created = gtk::CssProvider::new();
        if let Some(screen) = gdk::Screen::default() {
            // Above the GTK theme's own rules (STYLE_PROVIDER_PRIORITY_THEME), whatever their specificity.
            gtk::StyleContext::add_provider_for_screen(&screen, &created, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        load_popup_style(&created, css);
        *provider = Some(created);
    });
    true
}

/// The style class of the views' GTK popups (`anchor_popup`), which `popup_css` styles.
const POPUP_CLASS: &str = "rscode-webview-popup";

/// Styles the views' GTK popups, WebKit's `title` tooltip and its `<select>` list, after `theme`, from the next popup
/// on. GTK draws them with its own theme, unrelated to the workbench's: Adwaita's tooltip is a black box with white
/// text in its light variant too (`tooltip.background { background-color: rgba(0, 0, 0, 0.8) }`, `tooltip * { color:
/// white }`), so on a light theme every webview tooltip was a black box, and the `<select>` list stayed white with
/// Adwaita's blue on a dark one. Called wherever the theme reaches the webviews (`restyle_webviews`); before GTK
/// runs, the style waits for `init_gtk`.
pub fn set_popup_theme(theme: &Theme) {
    let css = popup_css(theme);
    POPUP_STYLE.with(|style| {
        let (current, provider) = &mut *style.borrow_mut();
        if *current != css {
            if let Some(provider) = provider {
                load_popup_style(provider, &css);
            }
            *current = css;
        }
    });
}

fn load_popup_style(provider: &gtk::CssProvider, css: &str) {
    if let Err(error) = provider.load_from_data(css.as_bytes()) {
        eprintln!("[webview] GTK popup style: {error}");
    }
}

/// GTK CSS for the views' popups: the tooltip as the workbench's hover (workbench/hover.rs: `editorHoverWidget`
/// colors, a 1px border, 12px text, 8px from the sides) and the `<select>` list as upstream's select box list
/// (selectBox.ts `defaultSelectBoxStyles`: `dropdown.listBackground`, else `dropdown.background`, with
/// `dropdown.foreground`, the `dropdown.border` and the focused row in `quickInputList.focus*`). Rules apply only to
/// popups that carry `POPUP_CLASS`; a color the theme lacks leaves GTK's.
///
/// Both are square and cast no shadow, unlike the hover's 8px corners and shadow: their windows have no alpha. GTK
/// gives a popup the screen's RGBA visual only for client-side decorations, which on X11 need the window manager's
/// `_GTK_FRAME_EXTENTS` (gtkwindow.c `gtk_window_supports_client_shadow`); WSLg's Weston WM does not announce it, and
/// Xvfb has no window manager, so GtkTooltipWindow is 24-bit. What a rounded corner (or Adwaita's 5px one, or a
/// shadow) leaves outside the box is cleared to transparent black, which a 24-bit window shows as black: the black
/// corners of the 8px tooltip.
fn popup_css(theme: &Theme) -> String {
    let declaration = |property: &str, key: &str| theme.color(key).map(|color| format!(" {property}: {};", css_color(color))).unwrap_or_default();
    let list_background = theme.color("dropdown.listBackground").or_else(|| theme.color("dropdown.background")).map(|color| format!(" background-color: {};", css_color(color))).unwrap_or_default();
    let class = POPUP_CLASS;
    // GtkTooltipWindow's box keeps its 6px margins (gtktooltipwindow.ui): the label adds 2px to reach the hover's 8px.
    // The border is drawn over the background, as GPUI draws the hover's, so a translucent border reads the same.
    [
        format!("tooltip.{class}.background {{{}{} border-width: 1px; border-style: solid; border-radius: 0; background-clip: border-box; box-shadow: none; }}", declaration("background-color", "editorHoverWidget.background"), declaration("border-color", "editorHoverWidget.border")),
        format!("tooltip.{class} * {{{} background-color: transparent; text-shadow: none; padding: 0; font-size: 12px; }}", declaration("color", "editorHoverWidget.foreground")),
        format!("tooltip.{class} label {{ padding: 0 2px; }}"),
        // A window draws no CSS border of its own unless client-side decorated (gtkwindow.c `gtk_window_draw`): the
        // list's border is its GtkScrolledWindow's frame, which WebPopupMenuProxyGtk gives a shadow, so GTK draws it.
        format!("window.{class} {{{list_background} border-style: none; border-radius: 0; box-shadow: none; }}"),
        format!("window.{class} scrolledwindow {{{} border-width: 1px; border-style: solid; border-radius: 0; box-shadow: none; }}", declaration("border-color", "dropdown.border")),
        format!("window.{class} scrolledwindow * {{ border-style: none; }}"),
        format!("window.{class} treeview.view {{{list_background}{} }}", declaration("color", "dropdown.foreground")),
        format!("window.{class} treeview.view:selected, window.{class} treeview.view:selected:focus {{{}{} }}", declaration("background-color", "quickInputList.focusBackground"), declaration("color", "quickInputList.focusForeground")),
    ]
    .join("\n")
}

/// Keeps GTK's popups of the views (WebKit's `title` tooltip, its `<select>` list) transient for the view's anchor.
///
/// GTK makes such a popup transient for the view's toplevel, the offscreen window, and places it with
/// `gdk_window_move_to_rect` from that parent. GDK takes no parent of another backend (gdkwindow.c
/// `gdk_window_set_transient_for` returns when the two windows' impl classes differ: X11 and offscreen), so the popup
/// kept none, `gdk_window_move_to_rect` returned on its `window->transient_for` assertion, and the popup mapped at the
/// screen's top left. GTK sets the GDK parent when the popup is realized and when its GTK parent changes
/// (gtkwindow.c `gtk_window_realize`, `gtk_window_set_transient_for`, which notifies `transient-for` after); after
/// each, a popup transient for a view's offscreen window is made transient for its anchor instead, an X window at the
/// view's origin, so the popup's rectangle, in offscreen coordinates, is the same from it. Every window GTK realizes
/// goes through an emission hook of `realize` (run after GtkWindow's own handler, `realize` being RUN_FIRST), which
/// also follows its `transient-for` from then on (`notify` takes no emission hook: G_SIGNAL_NO_HOOKS). GtkMenu
/// (WebKit's context menu) needs none of this: it takes the embedder of an offscreen window itself (gtkmenu.c
/// `gtk_menu_position`).
fn follow_popups_to_anchors() {
    unsafe extern "C" fn realized(_hint: *mut glib::gobject_ffi::GSignalInvocationHint, _count: std::ffi::c_uint, values: *const glib::gobject_ffi::GValue, _data: glib::ffi::gpointer) -> glib::ffi::gboolean {
        // SAFETY: the first value of an emission is its instance, the GtkWidget being realized.
        let object: glib::Object = unsafe { glib::translate::from_glib_none(glib::gobject_ffi::g_value_get_object(values)) };
        if let Ok(popup) = object.downcast::<gtk::Window>() {
            anchor_popup(&popup);
            // SAFETY: a key of this function's own, read and written as `bool` only.
            let first = unsafe {
                let first = popup.data::<bool>("rscode-follows-anchor").is_none();
                popup.set_data("rscode-follows-anchor", true);
                first
            };
            if first {
                popup.connect_transient_for_notify(anchor_popup);
            }
        }
        glib::ffi::GTRUE
    }
    // SAFETY: a signal of a live type, and a hook that lives as long as the process.
    unsafe {
        let realize = glib::gobject_ffi::g_signal_lookup(c"realize".as_ptr(), gtk::ffi::gtk_widget_get_type());
        glib::gobject_ffi::g_signal_add_emission_hook(realize, 0, Some(realized), std::ptr::null_mut(), None);
    }
}

/// Gives `popup`, when a view's offscreen window is its parent, the class of the views' popups (`POPUP_CLASS`), and
/// takes it away from any other popup; makes its GDK window transient for the view's anchor, and unless it is a
/// tooltip, hands it the pointer GPUI may hold (`Anchor::release_gpui_pointer`).
fn anchor_popup(popup: &gtk::Window) {
    let view = popup.transient_for().and_then(|parent| live_views().into_iter().find(|view| view.window.upcast_ref::<gtk::Window>() == &parent));
    let Some(view) = view else {
        // GTK keeps one tooltip window per display for every widget (gtktooltip.c `gtk_tooltip_set_last_window` makes
        // it transient for the hovered widget's toplevel, or for none): after a view's tooltip, another window's (the
        // Web Inspector's) would keep the views' style.
        popup.style_context().remove_class(POPUP_CLASS);
        return;
    };
    // Styled after the workbench's theme (`set_popup_theme`), on X11 and Wayland alike; GTK reads the class before it
    // first draws the popup, set when its parent is (the tooltip window, shared by every widget) or when it is realized.
    popup.style_context().add_class(POPUP_CLASS);
    let Some(window) = popup.window() else { return };
    {
        let state = view.state.borrow();
        let Some(anchor) = &state.anchor else { return };
        window.set_transient_for(anchor.window.upcast_ref::<gdk::Window>());
        // A tooltip takes no grab; a list or a menu does, right after (`release_gpui_pointer`).
        if popup.type_hint() == gdk::WindowTypeHint::Tooltip {
            return;
        }
        anchor.release_gpui_pointer();
    }
    // GPUI never sees the release of the button that opened the popup, which the popup's grab takes: the press ends
    // here, or every later move anywhere in the window would reach the view as a drag, and the next release elsewhere
    // as this button's.
    view.state.borrow_mut().pressed = false;
}

/// Runs GTK's pending events from GPUI's loop, which has no glib main context to share, then uploads what the views
/// painted; the view with the keyboard takes the keys of its window.
pub fn pump_gtk(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        if PAGE_KEY.get() {
            return;
        }
        let Some(view) = keyboard_view(window) else { return };
        if view.send_key(&event.keystroke) {
            cx.stop_propagation();
        }
    })
    .detach();
    // GTK's events run as soon as one of GLib's poll fds is ready, a GLib timeout is due, or GPUI hands
    // GTK something (`pump::nudge_pump`); at least every 50 ms, and every 8 ms while there is no doorbell.
    cx.spawn(async move |cx| {
        let mut pump = pump::Pump::new(Duration::from_millis(8));
        loop {
            if SUPPORTED.with(|supported| supported.get() == Some(&true)) {
                let context = glib::MainContext::default();
                let mut dispatched = false;
                while context.iteration(false) {
                    dispatched = true;
                }
                cx.update(upload_painted);
                pump.ran(&context, dispatched);
            }
            pump.wait(cx.background_executor()).await;
        }
    })
    .detach();
}

/// Whether `keystroke`, which GPUI received in `window`, goes to the page of the webview with the keyboard there
/// (`pump_gtk`) rather than to the workbench's keybindings. The page hands every key back as `did-keydown` (index.html
/// `handleInnerKeydown`), which reaches the keybindings through `dispatch_page_keystroke`, as upstream's webviews do.
/// GPUI runs every keystroke interceptor whatever an earlier one did, so `pump_gtk`'s `stop_propagation` keeps the key
/// from GPUI's keymap but not from the workbench's keybindings, an interceptor too, which skip it here: dispatched on
/// the way in as well, a key ran its binding twice (Ctrl+V pasted twice, Ctrl+Z undid twice).
pub fn page_takes_keystroke(keystroke: &Keystroke, window: &Window) -> bool {
    if PAGE_KEY.get() {
        return false;
    }
    #[cfg(test)]
    if TEST_KEYBOARD_WINDOW.get() == Some(window.window_handle()) {
        return takes_key(keystroke, true);
    }
    keyboard_view(window).is_some_and(|view| takes_key(keystroke, view.web.window().is_some()))
}

/// The view with the keyboard in `window`, the one `pump_gtk` hands its keys to: `page_takes_keystroke` asks about the
/// same view, so the workbench skips exactly the keys that view takes.
fn keyboard_view(window: &Window) -> Option<Rc<Offscreen>> {
    live_views().into_iter().find(|view| {
        let state = view.state.borrow();
        state.keyboard && state.window == Some(window.window_handle())
    })
}

/// Whether the view with the keyboard takes `keystroke` from GPUI: `pump_gtk` stops the keys `Offscreen::send_key`
/// presses in the view, those GTK has a key value for, once the view has a GDK window (`realized`). Any other key (a
/// lone modifier, one GTK cannot name) stays with GPUI and the workbench's keybindings.
fn takes_key(keystroke: &Keystroke, realized: bool) -> bool {
    realized && gdk_keyval(keystroke).is_some()
}

#[cfg(test)]
thread_local! {
    /// The window whose keys a webview's page takes in tests, which have no GTK and so no view.
    static TEST_KEYBOARD_WINDOW: Cell<Option<AnyWindowHandle>> = const { Cell::new(None) };
}

/// Gives the keys of `window` to a webview's page in a test, as a view with the keyboard there would take them.
#[cfg(test)]
pub fn set_test_keyboard_window(window: Option<AnyWindowHandle>) {
    TEST_KEYBOARD_WINDOW.set(window);
}

fn live_views() -> Vec<Rc<Offscreen>> {
    VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        views.retain(|view| view.strong_count() > 0);
        views.iter().filter_map(Weak::upgrade).collect()
    })
}

fn upload_painted(cx: &mut App) {
    for view in live_views() {
        let Some(handle) = view.state.borrow().window.filter(|_| view.state.borrow().damage.is_some()) else { continue };
        let _ = handle.update(cx, |_, window, cx| view.upload(window, cx));
    }
}

/// A WebKitGTK view in a GTK offscreen window, and the texture GPUI draws it from.
pub struct Offscreen {
    web: webkit2gtk::WebView,
    window: gtk::OffscreenWindow,
    state: RefCell<OffscreenState>,
}

#[derive(Default)]
struct OffscreenState {
    /// The GPUI window the view was last placed in.
    window: Option<AnyWindowHandle>,
    /// The GPUI view whose paint paints the texture, which draws again for a new texture.
    painted_in: Option<gpui::EntityId>,
    /// GPUI's scale over GTK's: GTK pixels per GPUI pixel, the page's zoom.
    zoom: f64,
    /// The part of the view GPUI shows, in device pixels from the view's origin, and the texture holding it.
    shown: Bounds<DevicePixels>,
    texture: Option<(DynamicTexture, gpui::Size<DevicePixels>)>,
    /// What GTK painted since the last upload, in device pixels from the view's origin.
    damage: Option<Bounds<DevicePixels>>,
    keyboard: bool,
    hovered: bool,
    pressed: bool,
    /// Where the view sits in GPUI's X window, for GTK's popups; `None` off X11.
    anchor: Option<Anchor>,
    /// The view's origin on the screen, in GDK pixels, for the root coordinates of its pointer events
    /// (`set_root_coords`), and the place it was read for (`read_root_origin`); `None` without an anchor.
    root_origin: Option<(RootPlace, (f64, f64))>,
}

/// Where a view sits for X: GPUI's window origin (it changes when the window moves), GPUI's X window and the anchor's
/// position in it.
type RootPlace = (gpui::Point<Pixels>, xlib::Window, (i32, i32));

/// The offscreen window's embedder: an unmapped 1x1 X window, a child of GPUI's X window at the view's origin.
///
/// GTK places every popup it opens from the view (the `title` tooltip, a `<select>` list, the context menu, a
/// `<datalist>`'s suggestions, the input method's candidates) from the root coordinates and the pointer of the view's
/// toplevel. An offscreen toplevel without an embedder has neither: its root coordinates are its own and its pointer is
/// (0, 0) (gdkoffscreenwindow.c `get_root_coords`, `get_device_state`), so those popups opened at the screen's top
/// left. Through the embedder both come from X. The embedder sits where the view's origin is, so offscreen and embedder
/// coordinates are the same (`to-embedder` and `from-embedder` are the identity): gtktooltip.c `gtk_tooltip_position`
/// reads the pointer from the effective toplevel, the embedder, and places the tooltip from the offscreen window, and
/// an embedder with its own origin would shift every tooltip by the view's offset in the window. GDK takes the anchor as
/// a toplevel (`foreign_new_for_display` parents a window it does not know, GPUI's, to the root window), so the effective
/// toplevel stops at it. Unmapped, it takes no input and draws nothing.
struct Anchor {
    /// GPUI's X window, its parent.
    parent: xlib::Window,
    /// GPUI's XCB connection, which holds the pointer while a button pressed in GPUI's window is down.
    gpui_connection: std::ptr::NonNull<std::ffi::c_void>,
    window: gdkx11::X11Window,
    /// Its position in GPUI's window, in X pixels.
    position: (i32, i32),
}

impl OffscreenState {
    /// Whether this view gives up the keyboard when `taker` gets it: a window has one focused element, as upstream's
    /// document has one focused iframe. A view not placed yet has no window to share.
    fn loses_keyboard_to(&self, taker: &OffscreenState) -> bool {
        self.keyboard && self.window.is_some() && self.window == taker.window
    }
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        if let Some((texture, _)) = self.state.get_mut().texture.take() {
            texture.remove();
        }
        if let Some(anchor) = self.state.get_mut().anchor.take() {
            self.set_embedder(None);
            anchor.destroy();
        }
        // With the last view gone nothing uploads until a webview opens again, so the shared rows go too. The
        // `try_` forms keep a view dropped while the thread's locals are torn down from panicking.
        let last = VIEWS.try_with(|views| views.try_borrow().is_ok_and(|views| views.iter().all(|view| view.strong_count() == 0))).unwrap_or(false);
        if last {
            let _ = PIXELS.try_with(|pixels| {
                if let Ok(mut pixels) = pixels.try_borrow_mut() {
                    *pixels = Vec::new();
                }
            });
        }
    }
}

impl Anchor {
    /// A new anchor in `parent` at `position`; `None` if X refused it (GPUI's window was gone).
    fn new(display: &gdkx11::X11Display, parent: xlib::Window, gpui_connection: std::ptr::NonNull<std::ffi::c_void>, position: (i32, i32)) -> Option<Self> {
        // SAFETY: the display's own Xlib connection, a window id from GPUI's live X window; X errors are trapped, and the
        // trap's pop syncs before the new id is wrapped.
        unsafe {
            let xdisplay = gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0);
            display.error_trap_push();
            // Depth, visual and border from the parent (0, null): an InputOutput window, so GDK may make surfaces
            // similar to it (the offscreen window's surface is made similar to its embedder).
            let window = xlib::XCreateWindow(xdisplay, parent, position.0, position.1, 1, 1, 0, 0, xlib::InputOutput as u32, std::ptr::null_mut(), 0, std::ptr::null_mut());
            // GDK learns of its end, with GPUI's window, through DestroyNotify, and stops using it.
            xlib::XSelectInput(xdisplay, window, xlib::StructureNotifyMask);
            if display.error_trap_pop() != 0 || window == 0 {
                return None;
            }
            Some(Anchor { parent, gpui_connection, window: gdkx11::X11Window::foreign_new_for_display(display, window), position })
        }
    }

    fn move_to(&mut self, position: (i32, i32)) {
        if self.position == position {
            return;
        }
        self.position = position;
        let Ok(display) = self.window.upcast_ref::<gdk::Window>().display().downcast::<gdkx11::X11Display>() else { return };
        // SAFETY: the anchor's own X window on the display's connection; an error (the window is gone) is trapped.
        unsafe {
            display.error_trap_push();
            xlib::XMoveWindow(gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0), self.window.xid(), position.0, position.1);
            display.error_trap_pop_ignored();
        }
    }

    /// Ends GPUI's hold on the pointer, so a popup of the view can take it.
    ///
    /// A press in GPUI's window grabs the pointer for GPUI's X client until the button is released (X's implicit grab),
    /// and GTK's grab from its own connection fails meanwhile (AlreadyGrabbed). WebKit opens a `<select>` list while
    /// handling the press, and when `gdk_seat_grab` fails GDK hides the list it had just shown (WebPopupMenuProxyGtk.cpp
    /// `showPopupMenu`), so the list never opened. GPUI gives the pointer away the same way before the window manager
    /// moves its window (`send_moveresize`). GPUI then misses that button's release; it reads the held buttons of each
    /// move from X's state, so its next move carries none.
    fn release_gpui_pointer(&self) {
        // SAFETY: GPUI's own XCB connection, open as long as its X client, which is the process's; the wrapper made here
        // does not close it.
        let connection = unsafe { x11rb::xcb_ffi::XCBConnection::from_raw_xcb_connection(self.gpui_connection.as_ptr(), false) };
        let released = connection.map_err(|error| error.to_string()).and_then(|connection| {
            let cookie = x11rb::protocol::xproto::ConnectionExt::ungrab_pointer(&connection, x11rb::CURRENT_TIME).map_err(|error| error.to_string())?;
            cookie.check().map_err(|error| error.to_string())
        });
        if let Err(error) = released {
            eprintln!("[webview] X11 UngrabPointer for a webview popup: {error}");
        }
    }

    /// Destroys the X window; `gdk_window_destroy` would only unmap a foreign window and ask it to close.
    fn destroy(self) {
        let Ok(display) = self.window.upcast_ref::<gdk::Window>().display().downcast::<gdkx11::X11Display>() else { return };
        // SAFETY: as in `move_to`.
        unsafe {
            display.error_trap_push();
            xlib::XDestroyWindow(gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0), self.window.xid());
            display.error_trap_pop_ignored();
        }
    }
}

/// The anchor's position for a view whose frame starts at `origin` (GPUI pixels) in a window of `scale`: X pixels, rounded
/// as `show` rounds the shown part. The offscreen window's coordinates are GTK pixels, GPUI's times the zoom, and X's
/// are GTK's times GTK's scale, so from the anchor's origin they are the same: both are GPUI's times GPUI's scale.
fn anchor_position(origin: gpui::Point<Pixels>, scale: f32) -> (i32, i32) {
    let device = |pixels: Pixels| (f32::from(pixels) * scale).round() as i32;
    (device(origin.x), device(origin.y))
}

impl Offscreen {
    fn new(web: webkit2gtk::WebView) -> Rc<Self> {
        let window = gtk::OffscreenWindow::new();
        // An alpha visual and no theme background let the editor show through the transparent page, as through
        // upstream's transparent iframe; without them GTK paints Adwaita's light gray behind the page.
        if let Some(visual) = WidgetExt::screen(&window).and_then(|screen| screen.rgba_visual()) {
            window.set_visual(Some(&visual));
        }
        window.set_app_paintable(true);
        window.add(&web);
        let view = Rc::new(Offscreen { web, window, state: RefCell::new(OffscreenState { zoom: 1., ..Default::default() }) });
        let weak = Rc::downgrade(&view);
        view.window.connect_damage_event(move |window, event| {
            let Some(view) = weak.upgrade() else { return false };
            let scale = window.scale_factor();
            let area = event.area();
            let painted = Bounds::new(point(DevicePixels(area.x() * scale), DevicePixels(area.y() * scale)), size(DevicePixels(area.width() * scale), DevicePixels(area.height() * scale)));
            let mut state = view.state.borrow_mut();
            state.damage = Some(state.damage.map_or(painted, |damage| damage.union(&painted)));
            false
        });
        view.window.show_all();
        // The anchor sits at the view's origin, so offscreen and embedder coordinates are the same.
        if let Some(offscreen) = view.window.window() {
            for signal in ["to-embedder", "from-embedder"] {
                offscreen.connect_local(signal, false, |values| {
                    let (Ok(x), Ok(y)) = (values[1].get::<f64>(), values[2].get::<f64>()) else { return None };
                    // SAFETY: the signal's last two arguments are the `gdouble *` it reads the answer from.
                    unsafe {
                        *(glib::gobject_ffi::g_value_get_pointer(values[3].to_glib_none().0) as *mut f64) = x;
                        *(glib::gobject_ffi::g_value_get_pointer(values[4].to_glib_none().0) as *mut f64) = y;
                    }
                    None
                });
            }
        }
        VIEWS.with(|views| views.borrow_mut().push(Rc::downgrade(&view)));
        view
    }

    /// macos.rs `hide` (`setHidden:`), as a hidden webview's iframe stops rendering upstream: the offscreen window is
    /// unmapped, so WebKit takes the page as not visible (WebKitWebViewBase's unmap drops `ActivityState::IsVisible`)
    /// and stops its animation frames and painting until `show` maps it again. A view left mapped kept painting while
    /// its panel was hidden: a spinner in a background tab woke GTK, the upload and GPUI's frames at the display's rate.
    /// The view gives the keyboard back first, as a hidden view always did.
    fn hide(self: &Rc<Self>) {
        self.release_keyboard();
        if self.window.is_visible() {
            self.window.hide();
            pump::nudge_pump();
        }
    }

    /// Sizes the view to `frame` and shows its part inside `clip`, all in GPUI window coordinates; the pointer reaches
    /// the view over `hit_rects` only, never over `hole`, which the view also leaves undrawn.
    fn show(self: &Rc<Self>, window: &mut Window, frame: Bounds<Pixels>, clip: Bounds<Pixels>, hit_rects: Vec<Bounds<Pixels>>, hole: Option<Bounds<Pixels>>, cx: &mut App) {
        // A view `hide` unmapped is mapped again: WebKit paints it anew, into `damage`.
        if !self.window.is_visible() {
            self.window.show();
            pump::nudge_pump();
        }
        let scale = window.scale_factor();
        let zoom = f64::from(scale) / f64::from(self.window.scale_factor());
        let gtk_size = |pixels: Pixels| ((f64::from(f32::from(pixels)) * zoom).round() as i32).max(1);
        let (width, height) = (gtk_size(frame.size.width), gtk_size(frame.size.height));
        if self.window.size() != (width, height) {
            pump::nudge_pump();
            self.web.set_size_request(width, height);
            self.window.resize(width, height);
        }
        let device = |pixels: Pixels| DevicePixels((f32::from(pixels) * scale).round() as i32);
        self.anchor(window, anchor_position(frame.origin, scale));
        let visible = clip.intersect(&frame);
        let shown = Bounds::new(point(device(visible.origin.x - frame.origin.x), device(visible.origin.y - frame.origin.y)), size(device(visible.size.width), device(visible.size.height)));
        let placed_with_keyboard = {
            let mut state = self.state.borrow_mut();
            let handle = Some(Window::window_handle(window));
            let moved = std::mem::replace(&mut state.window, handle) != handle;
            if state.zoom != zoom {
                state.zoom = zoom;
                self.web.set_zoom_level(zoom);
                pump::nudge_pump();
            }
            if state.shown != shown {
                state.shown = shown;
                state.damage = Some(shown);
            }
            moved && state.keyboard
        };
        // It took the keyboard before it was placed in this window (the first placement, or a move from another window), so
        // a view here may still have it.
        if placed_with_keyboard {
            self.release_other_views();
        }
        let pieces = |rects: &[Bounds<Pixels>]| -> Vec<Bounds<Pixels>> { rects.iter().map(|rect| rect.intersect(&visible)).filter(|rect| !rect.is_empty()).flat_map(|rect| subtract(rect, hole)).collect() };
        let (painted, hit) = (pieces(&[visible]), pieces(&hit_rects));
        let view = self.clone();
        let mut element = canvas(
            move |_, window, _| hit.iter().map(|rect| window.insert_hitbox(*rect, HitboxBehavior::BlockMouse)).collect::<Vec<Hitbox>>(),
            move |_, hitboxes, window, _| {
                view.state.borrow_mut().painted_in = Some(window.current_view());
                if let Some((texture, _)) = view.state.borrow().texture {
                    let shown = view.state.borrow().shown;
                    let logical = |pixels: DevicePixels| px(pixels.0 as f32 / scale);
                    let bounds = Bounds::new(frame.origin + point(logical(shown.origin.x), logical(shown.origin.y)), size(logical(shown.size.width), logical(shown.size.height)));
                    for piece in &painted {
                        window.with_content_mask(Some(ContentMask { bounds: *piece }), |window| {
                            let _ = window.paint_dynamic_texture(bounds, texture);
                        });
                    }
                }
                view.listen(window, frame.origin, Rc::new(hitboxes));
            },
        )
        .w(clip.size.width)
        .h(clip.size.height)
        .into_any_element();
        // A deferred element is drawn laid out, as `gpui::deferred` lays out its child before deferring it.
        element.layout_as_root(clip.size.into(), window, cx);
        window.defer_draw(element, clip.origin, 1, None);
    }

    /// Keeps the view's anchor in its GPUI window at `position`, a new one when the view moved to another window.
    fn anchor(&self, window: &Window, position: (i32, i32)) {
        let Some(parent) = gpui_x_window(window) else { return };
        let mut state = self.state.borrow_mut();
        if let Some(anchor) = state.anchor.as_mut().filter(|anchor| anchor.parent == parent && !anchor.window.upcast_ref::<gdk::Window>().is_destroyed()) {
            anchor.move_to(position);
        } else {
            let display = gdk::Display::default().and_then(|display| display.downcast::<gdkx11::X11Display>().ok());
            let anchor = display.zip(gpui_x_connection(window)).and_then(|(display, connection)| Anchor::new(&display, parent, connection, position));
            // The new embedder goes in before the old one's X window goes away.
            self.set_embedder(anchor.as_ref());
            if let Some(old) = std::mem::replace(&mut state.anchor, anchor) {
                old.destroy();
            }
        }
        drop(state);
        self.read_root_origin((window.bounds().origin, parent, position));
    }

    /// Reads the view's origin on the screen when it sits at a new `place`. Through the anchor GDK answers it with a
    /// round trip to X (`XTranslateCoordinates`), once here rather than for every pointer event (`set_root_coords`).
    /// A move of GPUI's window reaches the events from the next frame on.
    fn read_root_origin(&self, place: RootPlace) {
        let mut state = self.state.borrow_mut();
        if state.anchor.is_none() {
            state.root_origin = None;
        } else if state.root_origin.is_none_or(|(read, _)| read != place) {
            let origin = self.web.window().map(|view| view.root_coords(0, 0));
            state.root_origin = origin.map(|(x, y)| (place, (f64::from(x), f64::from(y))));
        }
    }

    /// Makes `anchor` the offscreen window's embedder, or leaves it without one.
    fn set_embedder(&self, anchor: Option<&Anchor>) {
        let Some(offscreen) = self.window.window() else { return };
        let embedder = anchor.map(|anchor| anchor.window.upcast_ref::<gdk::Window>());
        // SAFETY: GDK takes a NULL embedder as none (gdkoffscreenwindow.c), and refs the one it keeps.
        unsafe { gdk::ffi::gdk_offscreen_window_set_embedder(offscreen.to_glib_none().0, embedder.to_glib_none().0) };
    }

    /// Hands GTK the pointer over the view's hitboxes, and while a button is held, everywhere.
    fn listen(self: &Rc<Self>, window: &mut Window, origin: gpui::Point<Pixels>, hitboxes: Rc<Vec<Hitbox>>) {
        let over = |hitboxes: &[Hitbox], window: &Window| hitboxes.iter().any(|hitbox| hitbox.is_hovered(window));
        let (view, boxes) = (self.clone(), hitboxes.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let hovered = over(&boxes, window);
            let (was_hovered, pressed) = {
                let mut state = view.state.borrow_mut();
                (std::mem::replace(&mut state.hovered, hovered), state.pressed)
            };
            if hovered || pressed {
                // Only a press the view received makes a drag: a button pressed outside it and dragged over it is a hover, as
                // X's implicit grab keeps such a move from the view.
                view.send_pointer(gdk_pointer(Pointer::Move { held: event.pressed_button.filter(|_| pressed) }, event.modifiers), event.position - origin);
            } else if was_hovered {
                view.send_pointer(gdk_pointer(Pointer::Leave, event.modifiers), event.position - origin);
            }
        });
        let (view, boxes) = (self.clone(), hitboxes.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !over(&boxes, window) {
                return;
            }
            cx.stop_propagation();
            view.take_keyboard();
            view.state.borrow_mut().pressed = true;
            view.send_pointer(gdk_pointer(Pointer::Down { button: event.button }, event.modifiers), event.position - origin);
        });
        let view = self.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
            if phase != DispatchPhase::Bubble || !std::mem::take(&mut view.state.borrow_mut().pressed) {
                return;
            }
            view.send_pointer(gdk_pointer(Pointer::Up { button: event.button }, event.modifiers), event.position - origin);
        });
        let (view, boxes) = (self.clone(), hitboxes);
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !over(&boxes, window) {
                return;
            }
            cx.stop_propagation();
            // GDK's smooth deltas count lines down and right; WebKitGTK scrolls 40 pixels per line.
            let (x, y) = match event.delta {
                ScrollDelta::Lines(lines) | ScrollDelta::Pages(lines) => (-f64::from(lines.x), -f64::from(lines.y)),
                ScrollDelta::Pixels(pixels) => (-f64::from(f32::from(pixels.x)) / 40., -f64::from(f32::from(pixels.y)) / 40.),
            };
            view.send_scroll(event.position - origin, x, y, event.modifiers);
        });
    }

    /// Copies what GTK painted inside the shown part into the texture.
    fn upload(&self, window: &mut Window, cx: &mut App) {
        let mut guard = self.state.borrow_mut();
        let state = &mut *guard;
        let Some(damage) = state.damage.take() else { return };
        let shown = state.shown;
        if shown.is_empty() {
            return;
        }
        let rebuild = state.texture.is_none_or(|(_, size)| size != shown.size);
        let region = if rebuild { shown } else { damage.intersect(&shown) };
        if region.is_empty() {
            return;
        }
        PIXELS.with_borrow_mut(|pixels| {
            let Some(stride) = self.read(region, pixels) else { return };
            if rebuild {
                if let Some((texture, _)) = state.texture.take() {
                    window.remove_dynamic_texture(texture);
                }
                state.texture = window.create_dynamic_texture(shown.size, pixels, stride).ok().map(|texture| (texture, shown.size));
                // The view painting the texture paints the new one; the rest of the window is as it was.
                match state.painted_in {
                    Some(view) => cx.notify(view),
                    None => window.refresh(),
                }
                return;
            }
            let (texture, _) = state.texture.expect("not rebuilt");
            let at = Bounds::new(point(region.origin.x - shown.origin.x, region.origin.y - shown.origin.y), region.size);
            if window.update_dynamic_texture(texture, at, pixels, stride).is_err() {
                // The renderer still holds earlier uploads; this region goes again after the next frame.
                state.damage = Some(region);
            }
        });
    }

    /// The view's pixels in `region` (device pixels) as straight-alpha BGRA rows into `out`, and their stride. GTK
    /// paints an offscreen window into an image surface in device pixels, whose rows are copied straight out of it;
    /// any other surface is painted into one first.
    fn read(&self, region: Bounds<DevicePixels>, out: &mut Vec<u8>) -> Option<u32> {
        let surface = self.window.surface()?;
        if let Some(stride) = read_image(&surface, region, out) {
            return Some(stride);
        }
        let mut image = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, region.size.width.0, region.size.height.0).ok()?;
        {
            let context = gtk::cairo::Context::new(&image).ok()?;
            context.translate(-f64::from(region.origin.x.0), -f64::from(region.origin.y.0));
            let scale = f64::from(self.window.scale_factor());
            context.scale(scale, scale);
            context.set_source_surface(&surface, 0., 0.).ok()?;
            context.set_operator(gtk::cairo::Operator::Source);
            context.paint().ok()?;
        }
        image.flush();
        let stride = image.stride() as u32;
        out.clear();
        out.extend_from_slice(&image.data().ok()?);
        unpremultiply_bgra(out);
        Some(stride)
    }

    fn take_keyboard(&self) {
        if std::mem::replace(&mut self.state.borrow_mut().keyboard, true) {
            return;
        }
        self.release_other_views();
        self.send_focus(true);
        self.web.grab_focus();
    }

    /// Takes the keyboard from the window's other views: `keyboard_view` hands the keys to the first view that has it.
    fn release_other_views(&self) {
        for view in live_views() {
            if !std::ptr::eq(&*view, self) && view.state.borrow().loses_keyboard_to(&self.state.borrow()) {
                view.release_keyboard();
            }
        }
    }

    fn release_keyboard(&self) {
        if std::mem::replace(&mut self.state.borrow_mut().keyboard, false) {
            self.send_focus(false);
        }
    }

    fn send_pointer(&self, pointer: GdkPointer, position: gpui::Point<Pixels>) {
        let GdkPointer { kind, button, state } = pointer;
        let Some(target) = self.web.window() else { return };
        let zoom = self.state.borrow().zoom;
        let (x, y) = (f64::from(f32::from(position.x)) * zoom, f64::from(f32::from(position.y)) * zoom);
        // SAFETY: a new event of `kind`, whose union member matches it; the event owns the window reference it is
        // given and frees it with the event.
        unsafe {
            let event = gdk::ffi::gdk_event_new(kind);
            match kind {
                gdk::ffi::GDK_MOTION_NOTIFY => {
                    let motion = &mut (*event).motion;
                    (motion.window, motion.send_event, motion.x, motion.y, motion.x_root, motion.y_root, motion.state) = (target.to_glib_full(), 1, x, y, x, y, state);
                }
                gdk::ffi::GDK_LEAVE_NOTIFY => {
                    let crossing = &mut (*event).crossing;
                    (crossing.window, crossing.send_event, crossing.x, crossing.y, crossing.x_root, crossing.y_root) = (target.to_glib_full(), 1, x, y, x, y);
                }
                _ => {
                    let press = &mut (*event).button;
                    (press.window, press.send_event, press.x, press.y, press.x_root, press.y_root, press.button, press.state) = (target.to_glib_full(), 1, x, y, x, y, button, state);
                }
            }
            dispatch(event, false);
        }
    }

    fn send_scroll(&self, position: gpui::Point<Pixels>, delta_x: f64, delta_y: f64, modifiers: gpui::Modifiers) {
        let Some(target) = self.web.window() else { return };
        let zoom = self.state.borrow().zoom;
        let (x, y) = (f64::from(f32::from(position.x)) * zoom, f64::from(f32::from(position.y)) * zoom);
        // SAFETY: a new scroll event, filled through its union member; it owns the window reference.
        unsafe {
            let event = gdk::ffi::gdk_event_new(gdk::ffi::GDK_SCROLL);
            let scroll = &mut (*event).scroll;
            (scroll.window, scroll.send_event, scroll.x, scroll.y, scroll.x_root, scroll.y_root, scroll.state) = (target.to_glib_full(), 1, x, y, x, y, gdk_state(modifiers));
            (scroll.direction, scroll.delta_x, scroll.delta_y) = (gdk::ffi::GDK_SCROLL_SMOOTH, delta_x, delta_y);
            dispatch(event, false);
        }
    }

    /// Focus and key events go to the view's own window: sent to the offscreen toplevel, GTK asks X for the pointer
    /// of a window X does not have (a BadWindow that GDK's error handler exits on).
    fn send_focus(&self, focused: bool) {
        let Some(target) = self.web.window() else { return };
        // SAFETY: a new focus change event, filled through its union member; it owns the window reference.
        unsafe {
            let event = gdk::ffi::gdk_event_new(gdk::ffi::GDK_FOCUS_CHANGE);
            let focus = &mut (*event).focus_change;
            (focus.window, focus.send_event, focus.in_) = (target.to_glib_full(), 1, i16::from(focused));
            dispatch(event, true);
        }
    }

    /// Presses and releases `keystroke` in the view; false for a key GTK has no key value for.
    fn send_key(&self, keystroke: &Keystroke) -> bool {
        let Some(keyval) = gdk_keyval(keystroke) else { return false };
        let Some(target) = self.web.window() else { return false };
        let keymap = gdk::Keymap::for_display(&target.display());
        let keycode = keymap.and_then(|keymap| keymap.entries_for_keyval(keyval).first().map(|key| key.keycode())).unwrap_or(0);
        for kind in [gdk::ffi::GDK_KEY_PRESS, gdk::ffi::GDK_KEY_RELEASE] {
            // SAFETY: a new key event, filled through its union member; it owns the window reference.
            unsafe {
                let event = gdk::ffi::gdk_event_new(kind);
                let key = &mut (*event).key;
                (key.window, key.send_event, key.keyval, key.hardware_keycode, key.state) = (target.to_glib_full(), 1, keyval, keycode as u16, gdk_state(keystroke.modifiers));
                dispatch(event, true);
            }
        }
        true
    }
}

/// Gives a synthesized pointer event the root coordinates X gives a real one (`x_root`, WebKit's `globalPosition`, a
/// page's `screenX`): its window's origin on the screen plus its coordinates in that window. A view with an anchor
/// keeps that origin (`read_root_origin`): GDK would answer it through the anchor with a round trip to X per event.
/// Without one GDK answers it from the offscreen window alone.
///
/// # Safety
/// `event` is a live event, its window set.
unsafe fn set_root_coords(event: *mut gdk::ffi::GdkEvent) {
    // SAFETY: the caller's live event; each union member is written only for its own event types.
    unsafe {
        let (mut x, mut y) = (0., 0.);
        let window = (*event).any.window;
        if window.is_null() || gdk::ffi::gdk_event_get_coords(event, &mut x, &mut y) == glib::ffi::GFALSE {
            return;
        }
        let view = live_views().into_iter().find(|view| view.web.window().is_some_and(|view_window| view_window.as_ptr() == window));
        let (origin_x, origin_y) = match view.and_then(|view| view.state.borrow().root_origin) {
            Some((_, origin)) => origin,
            None => {
                let (mut origin_x, mut origin_y) = (0, 0);
                gdk::ffi::gdk_window_get_root_coords(window, 0, 0, &mut origin_x, &mut origin_y);
                (f64::from(origin_x), f64::from(origin_y))
            }
        };
        let root = (x + origin_x, y + origin_y);
        match (*event).any.type_ {
            gdk::ffi::GDK_MOTION_NOTIFY => ((*event).motion.x_root, (*event).motion.y_root) = root,
            gdk::ffi::GDK_BUTTON_PRESS | gdk::ffi::GDK_DOUBLE_BUTTON_PRESS | gdk::ffi::GDK_TRIPLE_BUTTON_PRESS | gdk::ffi::GDK_BUTTON_RELEASE => ((*event).button.x_root, (*event).button.y_root) = root,
            gdk::ffi::GDK_ENTER_NOTIFY | gdk::ffi::GDK_LEAVE_NOTIFY => ((*event).crossing.x_root, (*event).crossing.y_root) = root,
            gdk::ffi::GDK_SCROLL => ((*event).scroll.x_root, (*event).scroll.y_root) = root,
            _ => {}
        }
    }
}

/// Hands `event` to GTK, with the seat's keyboard or pointer as its device (a headless compositor has no seat), then
/// frees it.
///
/// # Safety
/// `event` is a new event this call takes.
unsafe fn dispatch(event: *mut gdk::ffi::GdkEvent, keyboard: bool) {
    let seat = gdk::Display::default().and_then(|display| display.default_seat());
    let device = seat.and_then(|seat| if keyboard { seat.keyboard() } else { seat.pointer() });
    // SAFETY: `event` is the caller's new event; GTK copies what it keeps of it.
    unsafe {
        if let Some(device) = device {
            gdk::ffi::gdk_event_set_device(event, device.to_glib_none().0);
        }
        if !keyboard {
            set_root_coords(event);
        }
        gtk::ffi::gtk_main_do_event(event);
        gdk::ffi::gdk_event_free(event);
    }
    pump::nudge_pump();
}

fn gdk_button(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::Navigate(gpui::NavigationDirection::Back) => 8,
        MouseButton::Navigate(gpui::NavigationDirection::Forward) => 9,
    }
}

/// A GPUI pointer event over a view, as `listen` hands it to GTK.
#[derive(Clone, Copy)]
enum Pointer {
    Move { held: Option<MouseButton> },
    Leave,
    Down { button: MouseButton },
    Up { button: MouseButton },
}

/// The synthetic GDK event that hands WebKitGTK one pointer event: its type, its `button` field (presses and releases)
/// and its `state`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GdkPointer {
    kind: gdk::ffi::GdkEventType,
    button: u32,
    state: u32,
}

/// WebKitGTK reads the pressed buttons of a move from its state (WebEventFactory.cpp `pressedMouseButtons`), so a move
/// with a button held carries that button's mask, or a drag is a hover and selects nothing; a release's state, as X
/// reports it, still holds the button being released. A press is always a plain GDK_BUTTON_PRESS: WebKitGTK counts
/// double and triple clicks itself (WebKitWebViewBase.cpp `ClickCounter`), and a GDK_2BUTTON_PRESS handed over outside
/// GDK's queue would be counted again on top of the press before it.
fn gdk_pointer(pointer: Pointer, modifiers: gpui::Modifiers) -> GdkPointer {
    let modifiers = gdk_state(modifiers);
    let (kind, button, held) = match pointer {
        Pointer::Move { held } => (gdk::ffi::GDK_MOTION_NOTIFY, 0, held.map_or(0, |button| gdk_button_mask(gdk_button(button)))),
        Pointer::Leave => (gdk::ffi::GDK_LEAVE_NOTIFY, 0, 0),
        Pointer::Down { button } => (gdk::ffi::GDK_BUTTON_PRESS, gdk_button(button), 0),
        Pointer::Up { button } => (gdk::ffi::GDK_BUTTON_RELEASE, gdk_button(button), gdk_button_mask(gdk_button(button))),
    };
    GdkPointer { kind, button, state: modifiers | held }
}

/// GDK's state mask for a held `button` (1 to 5; the navigation buttons have none).
fn gdk_button_mask(button: u32) -> u32 {
    match button {
        1..=5 => gdk::ffi::GDK_BUTTON1_MASK << (button - 1),
        _ => 0,
    }
}

fn gdk_state(modifiers: gpui::Modifiers) -> u32 {
    let mut state = 0;
    for (held, mask) in [(modifiers.shift, gdk::ffi::GDK_SHIFT_MASK), (modifiers.control, gdk::ffi::GDK_CONTROL_MASK), (modifiers.alt, gdk::ffi::GDK_MOD1_MASK), (modifiers.platform, gdk::ffi::GDK_SUPER_MASK)] {
        if held {
            state |= mask;
        }
    }
    state
}

/// The GDK key value of `keystroke`: the character it types unless a command modifier is held, else its key's.
fn gdk_keyval(keystroke: &Keystroke) -> Option<u32> {
    let modifiers = keystroke.modifiers;
    let command = modifiers.control || modifiers.alt || modifiers.platform;
    let mut chars = keystroke.key_char.as_deref().filter(|_| !command).unwrap_or(&keystroke.key).chars();
    if let (Some(char), None) = (chars.next(), chars.next()) {
        let char = if modifiers.shift { char.to_ascii_uppercase() } else { char };
        // SAFETY: a pure lookup.
        return Some(unsafe { gdk::ffi::gdk_unicode_to_keyval(char as u32) });
    }
    let named = match keystroke.key.as_str() {
        "enter" => "Return",
        "backspace" => "BackSpace",
        "tab" => "Tab",
        "escape" => "Escape",
        "delete" => "Delete",
        "insert" => "Insert",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "space" => "space",
        key if key.starts_with('f') && key[1..].parse::<u8>().is_ok() => return keyval_from_name(&key.to_uppercase()),
        _ => return None,
    };
    keyval_from_name(named)
}

/// `gdk_keyval_from_name`, `None` for GDK_KEY_VoidSymbol.
fn keyval_from_name(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: a pure lookup of a NUL-terminated name.
    let keyval = unsafe { gdk::ffi::gdk_keyval_from_name(name.as_ptr()) };
    (keyval != 0xff_ffff).then_some(keyval)
}

/// `region` (device pixels) of `surface` as straight-alpha BGRA rows into `out`, and their stride, when `surface` is an
/// ARGB32 image surface holding all of `region`: its rows are copied straight out, without the paint, the surface and
/// the copy a cairo readback costs per upload. Else none, for `Offscreen::read` to paint it.
fn read_image(surface: &gtk::cairo::Surface, region: Bounds<DevicePixels>, out: &mut Vec<u8>) -> Option<u32> {
    let image = gtk::cairo::ImageSurface::try_from(surface.clone()).ok()?;
    if image.format() != gtk::cairo::Format::ARgb32 {
        return None;
    }
    let [x, y, width, height] = [region.origin.x.0, region.origin.y.0, region.size.width.0, region.size.height.0].map(|value| usize::try_from(value).ok());
    let (x, y, width, height) = (x?, y?, width?, height?);
    if width == 0 || height == 0 || x + width > usize::try_from(image.width()).ok()? || y + height > usize::try_from(image.height()).ok()? {
        return None;
    }
    let stride = usize::try_from(image.stride()).ok()?;
    let row = width * 4;
    out.clear();
    out.reserve(row * height);
    image
        .with_data(|data| {
            for line in data.chunks_exact(stride).skip(y).take(height) {
                out.extend_from_slice(&line[x * 4..x * 4 + row]);
            }
        })
        .ok()?;
    unpremultiply_bgra(out);
    u32::try_from(row).ok()
}

/// Cairo's ARGB32 is BGRA in memory, premultiplied; GPUI's sprites take straight alpha. A lookup per channel instead
/// of a division: `UNPREMULTIPLY[a][c]` is `c * 255 / a`, at most 255.
fn unpremultiply_bgra(bytes: &mut [u8]) {
    static UNPREMULTIPLY: OnceLock<Box<[[u8; 256]; 256]>> = OnceLock::new();
    let table = UNPREMULTIPLY.get_or_init(|| {
        let mut table = Box::new([[0u8; 256]; 256]);
        for (alpha, row) in table.iter_mut().enumerate().skip(1) {
            for (channel, straight) in row.iter_mut().enumerate() {
                *straight = (channel * 255 / alpha).min(255) as u8;
            }
        }
        table
    });
    for pixel in bytes.chunks_exact_mut(4) {
        let alpha = pixel[3];
        if alpha != 0 && alpha != 255 {
            let row = &table[usize::from(alpha)];
            for channel in &mut pixel[..3] {
                *channel = row[usize::from(*channel)];
            }
        }
    }
}

/// `rect` without `hole`: up to four rects around it.
fn subtract(rect: Bounds<Pixels>, hole: Option<Bounds<Pixels>>) -> Vec<Bounds<Pixels>> {
    let Some(hole) = hole.map(|hole| hole.intersect(&rect)).filter(|hole| !hole.is_empty()) else { return vec![rect] };
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let pieces = [
        Bounds::from_corners(point(left, top), point(right, hole.top())),
        Bounds::from_corners(point(left, hole.bottom()), point(right, bottom)),
        Bounds::from_corners(point(left, hole.top()), point(hole.left(), hole.bottom())),
        Bounds::from_corners(point(hole.right(), hole.top()), point(right, hole.bottom())),
    ];
    pieces.into_iter().filter(|piece| !piece.is_empty()).collect()
}

pub(super) struct Native {
    view: View,
    content: UserContentManager,
    proxy: gio::SocketService,
}

impl Native {
    pub(super) fn new(_window: &Window, resources: Rc<Resources>, url: String) -> Self {
        let context = WebContext::new_ephemeral();
        let (certificate, tls) = proxy_certificate();
        let proxy = gio::SocketService::new();
        let address = gio::InetSocketAddress::new(&gio::InetAddress::new_loopback(gio::SocketFamily::Ipv4), 0);
        let address = proxy.add_address(&address, gio::SocketType::Stream, gio::SocketProtocol::Tcp, None::<&glib::Object>).expect("a loopback port");
        let port = address.downcast::<gio::InetSocketAddress>().expect("an inet address").port();
        let trusted = certificate.clone();
        let (proxy_token, proxy_auth) = proxy_credentials();
        let state = Rc::new(ProxyState { resources: resources.clone(), context: context.clone(), certificate, tls, port, proxy_auth });
        proxy.connect_incoming(move |_, connection, _| {
            glib::MainContext::default().spawn_local(serve(connection.clone(), state.clone()));
            false
        });
        proxy.start();
        let mut settings = NetworkProxySettings::new(None, &[]);
        settings.add_proxy_for_scheme("https", &format!("http://rscode:{proxy_token}@127.0.0.1:{port}"));
        context.website_data_manager().expect("a context has a data manager").set_network_proxy_settings(NetworkProxyMode::Custom, Some(&mut settings));
        // HTTP_LOOPBACK_ONLY_RULES keep http to loopback.
        context.security_manager().expect("a context has a security manager").register_uri_scheme_as_secure("http");

        let content = UserContentManager::new();
        content.register_script_message_handler(MESSAGE_HANDLER);
        content.connect_script_message_received(Some(MESSAGE_HANDLER), move |_, result| {
            let Some(text) = result.js_value().map(|value| value.to_string()) else { return };
            resources.receive(&text);
        });
        content.add_script(&UserScript::new(BRIDGE_SCRIPT, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::Start, &[], &[]));

        let web = webkit2gtk::WebView::builder().web_context(&context).user_content_manager(&content).build();
        // The page background shows until the host page paints, as the transparent iframe does upstream.
        web.set_background_color(&gdk::RGBA::new(0., 0., 0., 0.));
        // The host page's host is trusted before its first load, so the page never waits on the proxy's CONNECT for it.
        if let Some(host) = proxied_host(&url) {
            context.allow_tls_certificate_for_host(&trusted, &host);
        }
        reload_on_own_certificate(&web, context.clone(), trusted);
        load_with_http_rules(&web, &content, url);
        pump::nudge_pump();
        Native { view: Offscreen::new(web), content, proxy }
    }

    pub(super) fn view(&self) -> View {
        self.view.clone()
    }

    pub(super) fn hide(&self) {
        self.view.hide();
    }

    /// WebKitGTK's editing commands in the page, as Ctrl+C runs them, for the reason macos.rs gives.
    pub(super) fn edit_command(&self, command: &str) {
        let command = match command {
            "cut" => "Cut",
            "copy" => "Copy",
            "paste" => "Paste",
            "selectAll" => "SelectAll",
            "undo" => "Undo",
            "redo" => "Redo",
            _ => return,
        };
        self.view.web.execute_editing_command(command);
        pump::nudge_pump();
    }

    /// Gives the view the keyboard, as a click into it does.
    pub(super) fn take_keyboard(&self) {
        self.view.take_keyboard();
    }

    /// Gives the keyboard back to GPUI.
    pub(super) fn release_keyboard(&self) {
        self.view.release_keyboard();
    }

    pub(super) fn has_keyboard(&self) -> bool {
        self.view.state.borrow().keyboard
    }

    /// The Web Inspector of the view.
    pub(super) fn open_inspector(&self) {
        if let Some(settings) = WebViewExt::settings(&self.view.web) {
            settings.set_enable_developer_extras(true);
        }
        if let Some(inspector) = self.view.web.inspector() {
            inspector.show();
        }
    }

    pub(super) fn evaluate(&self, script: &str) {
        self.view.web.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
        pump::nudge_pump();
    }
}

/// The host of `url` when the proxy answers it with its own certificate (the host page and resource hosts).
fn proxied_host(url: &str) -> Option<String> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    (is_subdomain(&host, HOST_SITE) || is_subdomain(&host, RESOURCE_AUTHORITY)).then_some(host)
}

/// How many times one view reloads a page its own certificate was refused for before WebKit's error page shows.
const TLS_RELOADS: u32 = 3;

/// A page of the proxy's hosts refused for the proxy's own certificate (the trust reached a network process that is
/// gone, or reached it after the handshake) is trusted again and reloaded, a few times, instead of showing WebKit's
/// "Unacceptable TLS certificate". Any other certificate keeps WebKit's error.
fn reload_on_own_certificate(view: &webkit2gtk::WebView, context: WebContext, certificate: gio::TlsCertificate) {
    let reloads = Cell::new(0u32);
    view.connect_load_failed_with_tls_errors(move |view, uri, refused, _| {
        let Some(host) = proxied_host(uri) else { return false };
        if !refused.is_same(&certificate) || reloads.get() >= TLS_RELOADS {
            return false;
        }
        reloads.set(reloads.get() + 1);
        context.allow_tls_certificate_for_host(&certificate, &host);
        view.load_uri(uri);
        true
    });
}

/// Loads `url` in `view` once HTTP_LOOPBACK_ONLY_RULES are a filter of `content`; webkit2gtk-rs binds no filter store.
fn load_with_http_rules(view: &webkit2gtk::WebView, content: &UserContentManager, url: String) {
    unsafe extern "C" fn saved(store: *mut glib::gobject_ffi::GObject, result: *mut gio::ffi::GAsyncResult, data: glib::ffi::gpointer) {
        // SAFETY: `data` is the box made below, `store` the filter store it saved to.
        let (view, content, url) = *unsafe { Box::from_raw(data as *mut (webkit2gtk::WebView, UserContentManager, String)) };
        let mut error = std::ptr::null_mut();
        // SAFETY: `store` and `result` are what GIO passed this callback; `error` is a local the call fills.
        let filter = unsafe { webkit2gtk::ffi::webkit_user_content_filter_store_save_finish(store.cast(), result, &mut error) };
        // SAFETY: a null filter means the call set `error`, owned by us.
        assert!(!filter.is_null(), "HTTP_LOOPBACK_ONLY_RULES: {}", unsafe { glib::Error::from_glib_full(error) });
        // SAFETY: `filter` is non-null (asserted above); the manager takes its own reference, so ours is dropped here.
        unsafe {
            webkit2gtk::ffi::webkit_user_content_manager_add_filter(content.to_glib_none().0, filter);
            webkit2gtk::ffi::webkit_user_content_filter_unref(filter);
        }
        view.load_uri(&url);
    }
    let path = glib::user_cache_dir().join("rscode").join("webview-content-filters");
    let rules = glib::Bytes::from_static(HTTP_LOOPBACK_ONLY_RULES.as_bytes());
    let data = Box::into_raw(Box::new((view.clone(), content.clone(), url)));
    // SAFETY: webkit_user_content_filter_store_save (WebKitGTK 2.24+) holds the store until `saved` runs.
    unsafe {
        let store = webkit2gtk::ffi::webkit_user_content_filter_store_new(path.to_glib_none().0);
        webkit2gtk::ffi::webkit_user_content_filter_store_save(store, c"http-loopback-only".as_ptr(), rules.to_glib_none().0, std::ptr::null_mut(), Some(saved), data.cast());
        glib::gobject_ffi::g_object_unref(store.cast());
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.content.unregister_script_message_handler(MESSAGE_HANDLER);
        self.release_keyboard();
        self.proxy.stop();
        self.proxy.close();
        // SAFETY: the view and its offscreen window are this webview's; nothing else holds the GTK widgets.
        unsafe {
            self.view.web.destroy();
            self.view.window.destroy();
        }
    }
}

/// Shows `view` over `bounds`, in GPUI window coordinates. Called from prepaint.
pub fn place(view: &View, window: &mut Window, bounds: Bounds<Pixels>, cx: &mut App) {
    view.show(window, bounds, bounds, vec![bounds], None, cx);
}

/// The notebook's back layer webview (backLayerWebView.ts) lies behind the cells upstream; here GPUI draws it over its
/// layer inside the notebook list only, and presses reach the webview over its outputs and markdown previews only,
/// GPUI's cells everywhere else.
pub struct ClipView;

impl ClipView {
    pub fn hide(&self) {}

    pub fn remove(&self) {}

    pub fn new(_window: &Window, _webview: &Webview) -> Retained<Self> {
        Rc::new(ClipView)
    }

    /// Shows the webview inside `bounds` (GPUI window coordinates), its frame at `webview_frame`, and hit rects and the
    /// hole relative to the clip's origin. Called from prepaint.
    pub fn place(&self, webview: &View, window: &mut Window, bounds: Bounds<Pixels>, webview_frame: Bounds<Pixels>, hit_rects: Vec<Bounds<Pixels>>, hole: Option<Bounds<Pixels>>, cx: &mut App) {
        let absolute = |rect: Bounds<Pixels>| Bounds::new(bounds.origin + rect.origin, rect.size);
        webview.show(window, absolute(webview_frame), bounds, hit_rects.into_iter().map(absolute).collect(), hole.map(absolute), cx);
    }
}

/// GPUI's X window, which a GTK message box is transient for; `None` unless GPUI and GTK both run on X11.
pub fn gpui_x_window(window: &Window) -> Option<xlib::Window> {
    if !supported() || !gdk::Display::default().is_some_and(|display| display.is::<gdkx11::X11Display>()) {
        return None;
    }
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get().into()),
        RawWindowHandle::Xlib(handle) => Some(handle.window),
        _ => None,
    }
}

/// GPUI's XCB connection for `window`, on X11.
fn gpui_x_connection(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    match HasDisplayHandle::display_handle(window).ok()?.as_raw() {
        RawDisplayHandle::Xcb(handle) => handle.connection,
        _ => None,
    }
}

/// The proxy's certificate, for the view's context to trust, and the TLS context serving it, made once per process.
/// OpenSSL serves it: GnuTLS, glib-networking's backend, refuses a resource host's SNI (`file+.vscode-resource...`).
fn proxy_certificate() -> (gio::TlsCertificate, SslContext) {
    static PEM: OnceLock<(String, String)> = OnceLock::new();
    let (certificate, key) = PEM.get_or_init(|| {
        let names = vec![format!("*.{HOST_SITE}"), format!("*.{RESOURCE_AUTHORITY}")];
        let certified = rcgen::generate_simple_self_signed(names).expect("a self-signed certificate");
        (certified.cert.pem(), certified.signing_key.serialize_pem())
    });
    let trusted = gio::TlsCertificate::from_pem(certificate).expect("rcgen's PEM");
    let mut tls = SslContext::builder(SslMethod::tls_server()).expect("an OpenSSL context");
    tls.set_certificate(&X509::from_pem(certificate.as_bytes()).expect("rcgen's PEM")).expect("the certificate");
    tls.set_private_key(&PKey::private_key_from_pem(key.as_bytes()).expect("rcgen's PEM")).expect("the key");
    (trusted, tls.build())
}

struct ProxyState {
    resources: Rc<Resources>,
    context: WebContext,
    certificate: gio::TlsCertificate,
    tls: SslContext,
    port: u16,
    proxy_auth: String,
}

/// Per-proxy random token and its expected `Proxy-Authorization` header value, used when a transparent local proxy
/// (e.g. corporate AV) rewrites the loopback client socket UID so `/proc/net/tcp` no longer matches ours.
fn proxy_credentials() -> (String, String) {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source is readable");
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let header = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("rscode:{token}")));
    (token, header)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Debug, PartialEq, Eq)]
enum ProxyAuth {
    Allowed,
    Challenge,
    Denied,
}

fn authorize_proxy_client(own_connection: bool, provided: Option<&str>, expected: &str) -> ProxyAuth {
    if own_connection {
        return ProxyAuth::Allowed;
    }
    match provided {
        Some(value) if constant_time_eq(value.as_bytes(), expected.as_bytes()) => ProxyAuth::Allowed,
        None => ProxyAuth::Challenge,
        Some(_) => ProxyAuth::Denied,
    }
}

/// One proxy connection: `CONNECT host:port`, then the host page or resources over TLS, or a tunnel to another host.
async fn serve(connection: gio::SocketConnection, state: Rc<ProxyState>) {
    let client = connection.remote_address().ok().and_then(|address| address.downcast::<gio::InetSocketAddress>().ok()).map(SocketAddr::from);
    let uid = std::fs::metadata("/proc/self").map(|metadata| metadata.uid());
    let table = std::fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    let own_connection = match (client, uid) {
        (Some(SocketAddr::V4(client)), Ok(uid)) => is_own_connection(&table, client, state.port, uid),
        _ => false,
    };
    let Ok(stream) = connection.clone().into_async_read_write() else { return };
    let mut stream = BufReader::new(stream);
    let Some(head) = read_head(&mut stream).await else { return };
    let output = connection.output_stream();
    // Any local user can reach a loopback port; accept our own UID directly, or fall back to Proxy-Authorization
    // when a transparent loopback proxy (e.g. corporate AV) owns the client socket under another UID.
    match authorize_proxy_client(own_connection, head.proxy_authorization.as_deref(), &state.proxy_auth) {
        ProxyAuth::Allowed => {}
        ProxyAuth::Challenge => {
            let _ = output
                .write_all_future(
                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rscode\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    glib::Priority::DEFAULT,
                )
                .await;
            return;
        }
        ProxyAuth::Denied => return,
    }
    let Some(target) = head.line.strip_prefix("CONNECT ").and_then(|rest| rest.split(' ').next()).map(str::to_string) else { return };
    let host = target.rsplit_once(':').map_or(target.as_str(), |(host, _)| host).to_ascii_lowercase();
    if !is_subdomain(&host, HOST_SITE) && !is_subdomain(&host, RESOURCE_AUTHORITY) {
        let Ok(upstream) = gio::SocketClient::new().connect_to_host_future(&target, 443).await else {
            let _ = output.write_all_future(b"HTTP/1.1 502 Bad Gateway\r\n\r\n", glib::Priority::DEFAULT).await;
            return;
        };
        if output.write_all_future(b"HTTP/1.1 200 Connection Established\r\n\r\n", glib::Priority::DEFAULT).await.is_err() {
            return;
        }
        let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
        let up = upstream.output_stream().splice_future(&connection.input_stream(), flags, glib::Priority::DEFAULT);
        let down = output.splice_future(&upstream.input_stream(), flags, glib::Priority::DEFAULT);
        futures::future::select(up, down).await;
        return;
    }
    // On every CONNECT, never once per host: WebKit sends the trust to the network process it has now and a network
    // process it launches again (after one exits) starts without it, so a host trusted once stays trusted only if every
    // tunnel to it asks again. Asked once per host, every load after a relaunch failed with "Unacceptable TLS certificate".
    state.context.allow_tls_certificate_for_host(&state.certificate, &host);
    if output.write_all_future(b"HTTP/1.1 200 Connection Established\r\n\r\n", glib::Priority::DEFAULT).await.is_err() {
        return;
    }
    let Ok(ssl) = Ssl::new(&state.tls) else { return };
    let Ok(mut tls) = SslStream::new(ssl, stream.into_inner()) else { return };
    if Pin::new(&mut tls).accept().await.is_err() {
        return;
    }
    let mut tls = BufReader::new(tls);
    while let Some(head) = read_head(&mut tls).await {
        let (status, headers, body) = answer(&state, &host, &head).await;
        let mut response = format!("HTTP/1.1 {status} {}\r\nContent-Length: {}\r\n", reason(status), body.len());
        for (key, value) in headers {
            response.push_str(&format!("{key}: {value}\r\n"));
        }
        response.push_str("\r\n");
        let mut bytes = response.into_bytes();
        bytes.extend(body);
        if tls.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

struct Head {
    line: String,
    range: Option<String>,
    proxy_authorization: Option<String>,
}

const MAX_LINE_BYTES: usize = 8192;

/// A request line and its headers, of which `Range` and `Proxy-Authorization` are kept; `None` once the connection closed or exceeded bounds.
async fn read_head(reader: &mut (impl AsyncBufRead + Unpin)) -> Option<Head> {
    let line = read_line(reader).await?;
    let mut range = None;
    let mut proxy_authorization = None;
    for _ in 0..64 {
        let header = read_line(reader).await?;
        if header.is_empty() {
            return Some(Head { line, range, proxy_authorization });
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("proxy-authorization") {
                proxy_authorization = Some(value.trim().to_string());
            }
        }
    }
    None
}

/// A line without its line break; `None` once the connection closed or exceeded `MAX_LINE_BYTES`.
async fn read_line(reader: &mut (impl AsyncBufRead + Unpin)) -> Option<String> {
    let mut line = String::new();
    match reader.take((MAX_LINE_BYTES + 1) as u64).read_line(&mut line).await {
        Ok(0) | Err(_) => None,
        Ok(n) if n > MAX_LINE_BYTES => None,
        Ok(_) => Some(line.trim_end().to_string()),
    }
}

/// `Resources::serve` for a GET on a host the proxy terminates.
async fn answer(state: &ProxyState, host: &str, head: &Head) -> Response {
    let mut parts = head.line.split(' ');
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else { return (405, Vec::new(), Vec::new()) };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (sender, receiver) = oneshot::channel();
    state.resources.serve(host, &crate::uri::percent_decode(path), &crate::uri::percent_decode(query), head.range.clone(), move |response| {
        let _ = sender.send(response);
    });
    // The workbench dropped the read without an answer.
    receiver.await.unwrap_or((404, Vec::new(), Vec::new()))
}

/// Whether /proc/net/tcp shows the connection from `client` to the proxy on 127.0.0.1:`proxy_port` owned by `uid`.
/// The whole addresses count: a client on 127.0.0.2 can take the proxy's port.
fn is_own_connection(table: &str, client: SocketAddrV4, proxy_port: u16, uid: u32) -> bool {
    // The kernel prints each IPv4 address as the u32 it holds in network order.
    let address = |ip: Ipv4Addr, port: u16| format!("{:08X}:{port:04X}", u32::from_ne_bytes(ip.octets()));
    let (local, remote) = (address(*client.ip(), client.port()), address(Ipv4Addr::LOCALHOST, proxy_port));
    table.lines().skip(1).any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.len() > 7 && fields[1] == local && fields[2] == remote && fields[7] == uid.to_string()
    })
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddrV4};

    use gpui::{Modifiers, MouseButton};
    use gtk::gdk;

    use super::{GdkPointer, OffscreenState, Pointer, ProxyAuth, authorize_proxy_client, gdk_pointer, is_own_connection, proxied_host, proxy_credentials, read_image, unpremultiply_bgra};

    #[test]
    fn unpremultiply_matches_the_division_for_every_alpha_and_channel() {
        for alpha in 0..=255u32 {
            let mut bytes: Vec<u8> = (0..=255u8).flat_map(|channel| [channel, channel, channel, alpha as u8]).collect();
            unpremultiply_bgra(&mut bytes);
            for (channel, pixel) in bytes.chunks_exact(4).enumerate() {
                let expected = if alpha == 0 || alpha == 255 { channel as u32 } else { (channel as u32 * 255 / alpha).min(255) };
                assert_eq!(pixel, [expected as u8, expected as u8, expected as u8, alpha as u8], "alpha {alpha}, channel {channel}");
            }
        }
    }

    #[test]
    fn read_image_copies_the_region_rows_as_straight_alpha() {
        use gpui::{Bounds, DevicePixels, point, size};
        let mut image = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 5, 4).unwrap();
        let stride = image.stride() as usize;
        {
            let mut data = image.data().unwrap();
            for y in 0..4 {
                for x in 0..5 {
                    let at = y * stride + x * 4;
                    data[at..at + 4].copy_from_slice(&[(10 * y + x) as u8, 1, 2, if x == 3 { 128 } else { 255 }]);
                }
            }
        }
        let region = Bounds::new(point(DevicePixels(2), DevicePixels(1)), size(DevicePixels(2), DevicePixels(2)));
        let mut out = vec![9; 3];
        assert_eq!(read_image(&image, region, &mut out), Some(8));
        assert_eq!(out, [12, 1, 2, 255, 25, 1, 3, 128, 22, 1, 2, 255, 45, 1, 3, 128]);
        let outside = Bounds::new(point(DevicePixels(4), DevicePixels(3)), size(DevicePixels(2), DevicePixels(1)));
        assert_eq!(read_image(&image, outside, &mut out), None);
    }

    #[test]
    fn proxied_host_names_the_hosts_the_proxy_answers_with_its_own_certificate() {
        assert_eq!(proxied_host("https://abc123.vscode-webview.vscode-cdn.net/index.html?id=1").as_deref(), Some("abc123.vscode-webview.vscode-cdn.net"));
        assert_eq!(proxied_host("https://File+.VSCODE-resource.vscode-cdn.net/home/a.png").as_deref(), Some("file+.vscode-resource.vscode-cdn.net"));
        assert_eq!(proxied_host("https://example.com/index.html"), None);
        assert_eq!(proxied_host("https://vscode-webview.vscode-cdn.net.example.com/"), None);
        assert_eq!(proxied_host("not a url"), None);
    }

    fn loopback(last: u8, port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, last), port)
    }

    /// GTK places a popup at the offscreen window's coordinates of the pointer, read from the anchor: a point of the view
    /// must be the same point from both, so the anchor sits at the view's origin in X pixels, scrolled out of the window
    /// (a notebook's back layer) included.
    #[test]
    fn a_point_of_the_view_is_the_same_point_from_its_anchor() {
        use gpui::{point, px};

        use super::anchor_position;

        for (scale, gtk_scale) in [(1., 1), (1.5, 1), (2., 2), (2., 1)] {
            let zoom = f64::from(scale) / f64::from(gtk_scale);
            for origin in [point(px(0.), px(0.)), point(px(300.), px(35.)), point(px(1201.5), px(-640.25))] {
                let (anchor_x, anchor_y) = anchor_position(origin, scale);
                for pointer in [point(px(10.), px(20.)), point(px(250.5), px(77.))] {
                    // The pointer as the offscreen window sees it (`send_pointer`): GTK pixels from the view's origin.
                    let offscreen = (f64::from(f32::from(pointer.x)) * zoom, f64::from(f32::from(pointer.y)) * zoom);
                    // The pointer as X reports it from the anchor, in GDK's pixels.
                    let x = |gpui: f32| (gpui * scale).round();
                    let from_anchor = ((f64::from(x(f32::from(origin.x + pointer.x))) - f64::from(anchor_x)) / f64::from(gtk_scale), (f64::from(x(f32::from(origin.y + pointer.y))) - f64::from(anchor_y)) / f64::from(gtk_scale));
                    assert!((offscreen.0 - from_anchor.0).abs() <= 1. && (offscreen.1 - from_anchor.1).abs() <= 1., "scale {scale}, origin {origin:?}, pointer {pointer:?}: {offscreen:?} != {from_anchor:?}");
                }
            }
        }
    }

    /// The views' GTK popups take the workbench theme's colors: a light theme's tooltip is its light hover, not
    /// Adwaita's black box, and the `<select>` list is the theme's select box list, on light and dark themes.
    #[test]
    fn the_popups_of_the_views_follow_the_workbench_theme() {
        use super::{css_color, popup_css};
        use crate::theme::load_theme;

        let themes = [exthost::scan::scan_extension(&std::path::Path::new(env!("VSCODE_SRC")).join("extensions/theme-defaults"), true).unwrap()];
        for (name, hover, list, focus) in [("Light Modern", "#f8f8f8", "#ffffff", "#005fb8"), ("Dark Modern", "#202020", "#1f1f1f", "#04395e")] {
            let theme = load_theme(&themes, name).unwrap();
            let css = popup_css(&theme);
            let rule = |selector: &str| css.lines().find(|line| line.starts_with(&format!("{selector} {{"))).unwrap_or_else(|| panic!("{name}: no rule for {selector} in\n{css}")).to_owned();
            let foreground = css_color(theme.color("editorHoverWidget.foreground").unwrap());
            let border = css_color(theme.color("editorHoverWidget.border").unwrap());
            assert!(rule("tooltip.rscode-webview-popup.background").contains(&format!("background-color: {hover}; border-color: {border};")), "{name}: {css}");
            assert!(rule("tooltip.rscode-webview-popup *").contains(&format!("color: {foreground};")), "{name}: {css}");
            assert!(rule("window.rscode-webview-popup treeview.view").contains(&format!("background-color: {list};")), "{name}: {css}");
            assert!(rule("window.rscode-webview-popup treeview.view:selected, window.rscode-webview-popup treeview.view:selected:focus").contains(&format!("background-color: {focus};")), "{name}: {css}");
        }
    }

    /// The popups' windows have no alpha on X11 without `_GTK_FRAME_EXTENTS` (WSLg's Weston WM, Xvfb), so what a
    /// rounded corner or a shadow leaves outside the box shows black: both windows are square, with no shadow, and no
    /// rule rounds anything.
    #[test]
    fn the_popups_of_the_views_are_square_without_shadow() {
        use super::popup_css;
        use crate::theme::load_theme;

        let themes = [exthost::scan::scan_extension(&std::path::Path::new(env!("VSCODE_SRC")).join("extensions/theme-defaults"), true).unwrap()];
        for name in ["Light Modern", "Dark Modern"] {
            let css = popup_css(&load_theme(&themes, name).unwrap());
            let rule = |selector: &str| css.lines().find(|line| line.starts_with(&format!("{selector} {{"))).unwrap_or_else(|| panic!("{name}: no rule for {selector} in\n{css}")).to_owned();
            for selector in ["tooltip.rscode-webview-popup.background", "window.rscode-webview-popup", "window.rscode-webview-popup scrolledwindow"] {
                assert!(rule(selector).contains(" border-radius: 0; ") && rule(selector).contains(" box-shadow: none; "), "{name}: {selector} in\n{css}");
            }
            assert!(css.lines().all(|line| !line.contains("border-radius") || line.contains("border-radius: 0;")), "{name}: a rounded rule in\n{css}");
        }
    }

    /// GTK lives on the one thread that initialized it, and a test of dialog/linux.rs initializes it in this binary too,
    /// so a GTK test runs alone in a child of the test binary, under X11. True in that child, with GTK initialized; false
    /// in the parent, which asserts the child's verdict, and without a display.
    fn in_gtk_child(test: &str) -> bool {
        use gtk::gdk;

        if std::env::var_os("DISPLAY").is_none() {
            return false;
        }
        if std::env::var_os("RSCODE_GTK_TEST").is_some() {
            gdk::set_allowed_backends("x11");
            gtk::init().unwrap();
            return true;
        }
        let path = format!("{}::{test}", module_path!().split_once("::").map_or(module_path!(), |(_, path)| path));
        let status = std::process::Command::new(std::env::current_exe().unwrap()).args([path.as_str(), "--exact", "--test-threads=1", "--nocapture"]).env("RSCODE_GTK_TEST", "1").status().unwrap();
        assert!(status.success(), "{path} under GTK: {status}");
        false
    }

    /// A view on an anchor at `position` in an X window of its own, with GPUI's XCB connection played by `connection`.
    fn anchored_view(connection: &x11rb::xcb_ffi::XCBConnection, position: (i32, i32)) -> (std::rc::Rc<super::Offscreen>, x11::xlib::Window) {
        use gtk::gdk;
        use gtk::prelude::*;

        let view = super::Offscreen::new(webkit2gtk::WebView::new());
        let parent_window = gtk::Window::new(gtk::WindowType::Toplevel);
        parent_window.realize();
        let parent = parent_window.window().unwrap().downcast::<gdkx11::X11Window>().unwrap().xid();
        let display = gdk::Display::default().unwrap().downcast::<gdkx11::X11Display>().unwrap();
        let anchor = super::Anchor::new(&display, parent, std::ptr::NonNull::new(connection.get_raw_xcb_connection()).unwrap(), position).unwrap();
        view.set_embedder(Some(&anchor));
        view.state.borrow_mut().anchor = Some(anchor);
        // The parent's GTK window stays alive with GTK's list of toplevels.
        (view, parent)
    }

    /// A `<select>` list a view opens on a press takes that press's release from GPUI (`release_gpui_pointer`), so the
    /// press ends there; and GTK's tooltip window, shared by every widget, loses the views' style when another window's
    /// widget, or none, shows it.
    #[test]
    fn a_views_popup_ends_its_press_and_other_tooltips_keep_gtks_style() {
        use gtk::gdk;
        use gtk::prelude::*;

        use super::{POPUP_CLASS, anchor_popup};

        if !in_gtk_child("a_views_popup_ends_its_press_and_other_tooltips_keep_gtks_style") {
            return;
        }
        let tooltip = gtk::Window::new(gtk::WindowType::Popup);
        tooltip.set_type_hint(gdk::WindowTypeHint::Tooltip);
        // After a view's tooltip, the same window shows the tooltip of another window's widget (the Web Inspector's)...
        let other = gtk::Window::new(gtk::WindowType::Toplevel);
        tooltip.style_context().add_class(POPUP_CLASS);
        tooltip.set_transient_for(Some(&other));
        anchor_popup(&tooltip);
        let styled_for_another_window = tooltip.style_context().has_class(POPUP_CLASS);
        // ...or of a widget outside any window.
        tooltip.style_context().add_class(POPUP_CLASS);
        tooltip.set_transient_for(None::<&gtk::Window>);
        anchor_popup(&tooltip);
        let styled_for_no_window = tooltip.style_context().has_class(POPUP_CLASS);

        let (connection, _) = x11rb::xcb_ffi::XCBConnection::connect(None).unwrap();
        let (view, _) = anchored_view(&connection, (0, 0));
        view.state.borrow_mut().pressed = true;
        let list = gtk::Window::new(gtk::WindowType::Popup);
        list.set_type_hint(gdk::WindowTypeHint::Combo);
        list.set_transient_for(Some(&view.window));
        list.realize();
        anchor_popup(&list);
        let still_pressed = view.state.borrow().pressed;

        assert!(list.style_context().has_class(POPUP_CLASS), "the view's list lost the views' style");
        assert_eq!((styled_for_another_window, styled_for_no_window, still_pressed), (false, false, false), "(tooltip of another window styled, tooltip of no window styled, view still pressed)");
    }

    /// The root coordinates of a view's pointer events come from its origin as read once for its place
    /// (`read_root_origin`), what GDK answers through the anchor, and the events themselves ask X nothing.
    #[test]
    fn a_views_pointer_events_ask_x_nothing_for_their_root_coordinates() {
        use gtk::gdk;
        use gtk::glib::translate::ToGlibPtr;
        use gtk::prelude::*;

        use super::set_root_coords;

        if !in_gtk_child("a_views_pointer_events_ask_x_nothing_for_their_root_coordinates") {
            return;
        }
        let (connection, _) = x11rb::xcb_ffi::XCBConnection::connect(None).unwrap();
        let (view, parent) = anchored_view(&connection, (37, 53));
        view.read_root_origin((gpui::point(gpui::px(0.), gpui::px(0.)), parent, (37, 53)));
        let target = view.web.window().unwrap();
        let (origin_x, origin_y) = target.root_coords(0, 0);
        let display = gdk::Display::default().unwrap().downcast::<gdkx11::X11Display>().unwrap();
        // SAFETY: GDK's own Xlib connection, read only; a new motion event, filled through its union member, which owns
        // the window reference it is given and is freed here.
        let (root, requests) = unsafe {
            let xdisplay = gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0);
            let event = gdk::ffi::gdk_event_new(gdk::ffi::GDK_MOTION_NOTIFY);
            let motion = &mut (*event).motion;
            (motion.window, motion.x, motion.y) = (target.to_glib_full(), 10., 20.);
            let before = x11::xlib::XNextRequest(xdisplay);
            set_root_coords(event);
            let requests = x11::xlib::XNextRequest(xdisplay) - before;
            let root = ((*event).motion.x_root, (*event).motion.y_root);
            gdk::ffi::gdk_event_free(event);
            (root, requests)
        };
        assert_eq!(root, (f64::from(origin_x) + 10., f64::from(origin_y) + 20.));
        assert_eq!(requests, 0, "X requests for one event's root coordinates");
    }

    #[test]
    fn proxy_answers_only_connections_of_its_user() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:D431 0100007F:A2F0 01 00000000:00000000 00:00000000 00000000  1000        0 123 1\n   1: 0100007F:D432 0100007F:A2F0 01 00000000:00000000 00:00000000 00000000  1001        0 124 1\n";
        assert!(is_own_connection(table, loopback(1, 0xD431), 0xA2F0, 1000));
        assert!(!is_own_connection(table, loopback(1, 0xD432), 0xA2F0, 1000));
        assert!(!is_own_connection(table, loopback(1, 0xD431), 0xA2F1, 1000));
    }

    /// Another user binds 127.0.0.2 on the proxy's port: the proxy's accepted socket, ours, then shows the same ports
    /// reversed.
    #[test]
    fn proxy_refuses_a_client_on_its_own_port_from_another_loopback_address() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0200007F:A2F0 0100007F:A2F0 01 00000000:00000000 00:00000000 00000000  1001        0 123 1\n   1: 0100007F:A2F0 0200007F:A2F0 01 00000000:00000000 00:00000000 00000000  1000        0 124 1\n";
        assert!(!is_own_connection(table, loopback(2, 0xA2F0), 0xA2F0, 1000));
        assert!(is_own_connection(table, loopback(2, 0xA2F0), 0xA2F0, 1001));
    }

    #[test]
    fn proxy_auth_falls_back_to_token_when_uid_does_not_match() {
        let (_token, expected) = proxy_credentials();
        assert_eq!(authorize_proxy_client(true, None, &expected), ProxyAuth::Allowed);
        assert_eq!(authorize_proxy_client(false, None, &expected), ProxyAuth::Challenge);
        assert_eq!(authorize_proxy_client(false, Some("Basic wrong"), &expected), ProxyAuth::Denied);
        assert_eq!(authorize_proxy_client(false, Some(&expected), &expected), ProxyAuth::Allowed);
    }

    /// rscode#864: two chat panels, a click into the second one: the first gives up the keyboard, and a view of another
    /// window or one without the keyboard is left alone.
    #[gpui::test]
    fn a_view_taking_the_keyboard_takes_it_from_the_others_of_its_window(cx: &mut gpui::TestAppContext) {
        let [window, other]: [gpui::AnyWindowHandle; 2] = std::array::from_fn(|_| cx.add_window(|_, _| gpui::Empty).into());
        let view = |window, keyboard| OffscreenState { window, keyboard, ..OffscreenState::default() };
        let taker = view(Some(window), true);
        assert!(view(Some(window), true).loses_keyboard_to(&taker));
        assert!(!view(Some(window), false).loses_keyboard_to(&taker));
        assert!(!view(Some(other), true).loses_keyboard_to(&taker));
        assert!(!view(None, true).loses_keyboard_to(&view(None, true)), "views not placed yet share no window");
    }

    /// A drag selects text only if WebKitGTK sees the button held: each move with it down carries its mask (rscode#401).
    #[test]
    fn a_move_with_a_button_held_carries_its_mask() {
        let shift = Modifiers { shift: true, ..Modifiers::default() };
        assert_eq!(gdk_pointer(Pointer::Move { held: Some(MouseButton::Left) }, Modifiers::default()), GdkPointer { kind: gdk::ffi::GDK_MOTION_NOTIFY, button: 0, state: gdk::ffi::GDK_BUTTON1_MASK });
        assert_eq!(gdk_pointer(Pointer::Move { held: Some(MouseButton::Right) }, shift), GdkPointer { kind: gdk::ffi::GDK_MOTION_NOTIFY, button: 0, state: gdk::ffi::GDK_BUTTON3_MASK | gdk::ffi::GDK_SHIFT_MASK });
        assert_eq!(gdk_pointer(Pointer::Move { held: None }, shift), GdkPointer { kind: gdk::ffi::GDK_MOTION_NOTIFY, button: 0, state: gdk::ffi::GDK_SHIFT_MASK });
    }

    /// As X reports a release: its state still holds the button being released.
    #[test]
    fn a_release_holds_the_released_button_in_its_state() {
        assert_eq!(gdk_pointer(Pointer::Up { button: MouseButton::Left }, Modifiers::default()), GdkPointer { kind: gdk::ffi::GDK_BUTTON_RELEASE, button: 1, state: gdk::ffi::GDK_BUTTON1_MASK });
        assert_eq!(gdk_pointer(Pointer::Up { button: MouseButton::Navigate(gpui::NavigationDirection::Back) }, Modifiers::default()), GdkPointer { kind: gdk::ffi::GDK_BUTTON_RELEASE, button: 8, state: 0 });
    }
}
