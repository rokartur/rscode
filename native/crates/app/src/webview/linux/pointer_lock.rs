//! The pointer lock of a view's page (https://w3c.github.io/pointerlock/), which Electron gives upstream's webviews:
//! index.html's sandbox has `allow-pointer-lock`, and a game or a 3D view in an extension frame locks the pointer on a
//! click and reads its motion as `movementX` and `movementY` until Esc or `exitPointerLock()`.
//!
//! WebKitGTK's own lock cannot hold an offscreen view. PointerLockManagerX11.cpp `lock` grabs the pointer for the
//! view's GDK window, which has no X window here: GDK gives the grab `None`, and X's BadWindow ended the app on the
//! first `requestPointerLock()` from a click (WebKitWebView's default `permission-request` allows the lock). On
//! Wayland the lock needs the view's `wl_surface`, which a view in GPUI's window has neither. So `follow` refuses
//! WebKit's lock, and `pointer_lock.js` stands in for the API in the extension frames: it asks the view here, which
//! grabs the pointer on GPUI's X window from GTK's connection, as GLFW's `disableCursor` (x11_window.c) grabs its own
//! window: confined to the window, a blank cursor, and the events the grab brings read by a GDK filter (`filter`)
//! before GDK sees them. The pointer is warped to the view's middle, as Chromium (render_widget_host_view_aura.cc
//! `LockPointer`, `ShouldMoveToCenter`) moves the cursor there, and back where it was at the end. Each motion's change
//! from the last one is the movement; once the pointer is far from the middle it is warped back, and the motion the
//! warp makes counts for nothing: an event X made after the warp has its serial or a later one, so the motion queued
//! before it still counts once (a warp by each motion's offset, as PointerLockManagerX11.cpp `didReceiveMotionEvent`
//! warps, counted queued motion twice). A press during the lock goes to the page where the lock began.
//!
//! The lock is GPUI's X11 window's. A view without an anchor (GPUI on Wayland) refuses it: GPUI has neither pointer
//! constraints nor relative motion there, and the page gets `pointerlockerror`, as from a browser without the API.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gpui::{App, Pixels, point, px};
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use webkit2gtk::{PermissionRequestExt, UserContentManager, UserContentManagerExt, WebViewExt};
use x11::xlib;

use super::{GdkPointer, Offscreen, OffscreenState, pump};

/// The script message handler `pointer_lock.js` asks for the lock with, in the pages' own world: the frame's
/// `requestPointerLock` runs there.
pub(super) const HANDLER: &str = "rscodePointerLock";

/// The Pointer Lock API in the extension frames, for the host page's top frame (`install`).
pub(super) const SCRIPT: &str = include_str!("../pointer_lock.js");

/// How long after a press or a key a page may still take the pointer: HTML's transient activation, which Chromium
/// keeps for 5 s (user_activation_state.cc `kActivationLifespan`). The page's own check (`navigator.userActivation`)
/// runs in the page; this one keeps a page that posts to `HANDLER` itself from taking the pointer with no input.
const TRANSIENT_ACTIVATION: Duration = Duration::from_secs(5);

thread_local! {
    /// The view holding the pointer: the grab is the X server's one, so one view at a time.
    static LOCKED: RefCell<Option<Weak<Offscreen>>> = const { RefCell::new(None) };
}

/// A view's lock on the pointer, all X positions in GPUI's window.
pub(super) struct Lock {
    gpui_window: xlib::Window,
    /// Where the pointer is held: the middle of the view's shown part.
    center: (i32, i32),
    /// How far from `center` the pointer goes before it is warped back: a quarter of the shown part.
    reach: (i32, i32),
    /// Where the last motion left the pointer.
    last: (i32, i32),
    /// The serial of the warp whose motion is still to come: the first event from it on is that motion.
    warp: Option<u64>,
    /// Where the pointer was when the lock began, and goes back to when it ends.
    restore: (i32, i32),
    /// The same place in the view, in GPUI pixels: a press during the lock goes there.
    position: gpui::Point<Pixels>,
    /// X pixels per page pixel.
    scale: f64,
    /// The motion not yet sent to the page, in page pixels (`send_moved`).
    moved: (f64, f64),
    /// X's modifier and button state of the last event.
    state: u32,
}

/// Adds the API and its handler to a view's content: before the view loads the host page.
pub(super) fn install(content: &UserContentManager) {
    content.register_script_message_handler(HANDLER);
    content.add_script(&webkit2gtk::UserScript::new(SCRIPT, webkit2gtk::UserContentInjectedFrames::TopFrame, webkit2gtk::UserScriptInjectionTime::Start, &[], &[]));
}

/// Answers the lock requests of `view`'s page, while `committed` says the host page is its document, and refuses WebKit's
/// own lock (see the module header).
pub(super) fn follow(view: &Rc<Offscreen>, content: &UserContentManager, committed: Rc<Cell<bool>>) {
    view.web.connect_permission_request(|_, request| {
        if !request.is::<webkit2gtk::PointerLockPermissionRequest>() {
            return false;
        }
        request.deny();
        true
    });
    // A new document, or a web process gone with its page, ends the lock: no `pagehide` posts it.
    let weak = Rc::downgrade(view);
    view.web.connect_load_changed(move |_, event| {
        if event == webkit2gtk::LoadEvent::Started
            && let Some(view) = weak.upgrade()
        {
            view.unlock_pointer(false);
        }
    });
    let weak = Rc::downgrade(view);
    view.web.connect_web_process_terminated(move |_, _| {
        if let Some(view) = weak.upgrade() {
            view.unlock_pointer(false);
        }
    });
    let weak = Rc::downgrade(view);
    content.connect_script_message_received(Some(HANDLER), move |_, result| {
        let Some(view) = weak.upgrade().filter(|_| committed.get()) else { return };
        match result.js_value().map(|value| value.to_string()).as_deref() {
            // Any frame can post here, a frame of another origin inside the extension's too; only a frame of the host's
            // origin reaches `globalThis.__rscodePointerLock` of the top frame, and the lock is granted while one of them
            // asks there, past `pointer_lock.js`'s checks (user activation, the frame's `allow-pointer-lock`).
            Some("lock") => {
                let weak = Rc::downgrade(&view);
                view.web.evaluate_javascript("globalThis.__rscodePointerLock?.asks() === true", None, None, None::<&gio::Cancellable>, move |asks| {
                    let Some(view) = weak.upgrade() else { return };
                    if !(asks.is_ok_and(|asks| asks.to_string() == "true") && view.lock_pointer()) {
                        view.answer("refused");
                        return;
                    }
                    // The frame that asked may have gone meanwhile: a lock no frame took is let go at once.
                    let weak = Rc::downgrade(&view);
                    view.web.evaluate_javascript("globalThis.__rscodePointerLock?.locked() === true", None, None, None::<&gio::Cancellable>, move |taken| {
                        if let Some(view) = weak.upgrade()
                            && !taken.is_ok_and(|taken| taken.to_string() == "true")
                        {
                            view.unlock_pointer(false);
                        }
                    });
                    pump::nudge_pump();
                });
                pump::nudge_pump();
            }
            // Told back, as another frame may be the one that posts it.
            Some("unlock") => view.unlock_pointer(true),
            _ => {}
        }
    });
}

/// Whether a view in `state` may take the pointer at `now`: it has the keyboard, as the focused frame of a window does,
/// and its page had a press or a key within `TRANSIENT_ACTIVATION`.
fn may_lock(state: &OffscreenState, now: Instant) -> bool {
    state.keyboard && state.gesture.is_some_and(|at| now.saturating_duration_since(at) <= TRANSIENT_ACTIVATION)
}

fn locked_view() -> Option<Rc<Offscreen>> {
    LOCKED.with_borrow(|locked| locked.as_ref().and_then(Weak::upgrade))
}

/// Ends the lock of a view whose GPUI window lost the focus, as a browser's does when its window does; the grab keeps
/// the pointer, not the keyboard, so the window manager can still switch windows.
pub(super) fn release_in_inactive_window(cx: &mut App) {
    let Some(view) = locked_view() else { return };
    let Some(handle) = view.state.borrow().window else { return };
    if handle.update(cx, |_, window, _| window.is_window_active()) != Ok(true) {
        view.unlock_pointer(true);
    }
}

/// Hands the locked view's page the motion since the last call, once per GTK pump: as Chromium sends one coalesced move
/// per frame.
pub(super) fn send_moved() {
    let Some(view) = locked_view() else { return };
    let moved = view.state.borrow_mut().pointer_lock.as_mut().map(|lock| (std::mem::take(&mut lock.moved), lock.state));
    if let Some(((dx, dy), state)) = moved
        && (dx, dy) != (0., 0.)
    {
        view.evaluate_now(&format!("globalThis.__rscodePointerLock?.move({dx}, {dy}, {state})"));
    }
}

impl Offscreen {
    /// A press or a key reached the page: it may take the pointer for a while (`may_lock`).
    pub(super) fn user_gesture(&self) {
        self.state.borrow_mut().gesture = Some(Instant::now());
    }

    pub(super) fn has_pointer_lock(&self) -> bool {
        self.state.borrow().pointer_lock.is_some()
    }

    fn answer(&self, call: &str) {
        self.evaluate_now(&format!("globalThis.__rscodePointerLock?.{call}()"));
    }

    fn evaluate_now(&self, script: &str) {
        self.web.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
        pump::nudge_pump();
    }

    /// Takes the pointer for the page, if it may (`may_lock`) and X grants the grab.
    fn lock_pointer(self: &Rc<Self>) -> bool {
        if self.has_pointer_lock() {
            return true;
        }
        if !may_lock(&self.state.borrow(), Instant::now()) {
            return false;
        }
        if let Some(other) = locked_view() {
            other.unlock_pointer(true);
        }
        let Some(lock) = self.grab() else { return false };
        self.state.borrow_mut().pointer_lock = Some(lock);
        LOCKED.set(Some(Rc::downgrade(self)));
        // SAFETY: a filter for every window of GDK's display (a NULL window), removed in `ungrab` with the same function
        // and data; it reads only the X events GDK hands it.
        unsafe { gdk::ffi::gdk_window_add_filter(std::ptr::null_mut(), Some(filter), std::ptr::null_mut()) };
        true
    }

    /// The grab on GPUI's X window from GDK's connection, the pointer moved to the view's middle; `None` without an
    /// anchor (GPUI not on X11), with nothing of the view shown, or when X refuses it.
    fn grab(&self) -> Option<Lock> {
        let state = self.state.borrow();
        let anchor = state.anchor.as_ref()?;
        let shown = state.shown;
        if shown.is_empty() {
            return None;
        }
        let display = anchor.window.upcast_ref::<gdk::Window>().display().downcast::<gdkx11::X11Display>().ok()?;
        let cursor = gdk::Cursor::for_display(display.upcast_ref(), gdk::CursorType::BlankCursor)?.downcast::<gdkx11::X11Cursor>().ok()?;
        let gpui_window = anchor.parent;
        let center = (anchor.position.0 + shown.origin.x.0 + shown.size.width.0 / 2, anchor.position.1 + shown.origin.y.0 + shown.size.height.0 / 2);
        let scale = state.zoom * f64::from(self.window.scale_factor());
        // A press in GPUI's window holds the pointer for GPUI's connection until its release (`release_gpui_pointer`): a
        // page that locks on `mousedown` asks while it does.
        anchor.release_gpui_pointer();
        let reach = ((shown.size.width.0 / 4).max(1), (shown.size.height.0 / 4).max(1));
        let (mut restore, mut granted, mut warp) = (center, false, 0);
        // SAFETY: GDK's own Xlib connection and GPUI's live X window; X errors are trapped, and the trap's pop syncs.
        unsafe {
            let xdisplay = gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0) as *mut xlib::Display;
            display.error_trap_push();
            let (mut root, mut child, mut root_x, mut root_y, mut mask) = (0, 0, 0, 0, 0);
            if xlib::XQueryPointer(xdisplay, gpui_window, &mut root, &mut child, &mut root_x, &mut root_y, &mut restore.0, &mut restore.1, &mut mask) == xlib::False {
                restore = center;
            }
            let events = (xlib::PointerMotionMask | xlib::ButtonPressMask | xlib::ButtonReleaseMask) as u32;
            if xlib::XGrabPointer(xdisplay, gpui_window, xlib::False, events, xlib::GrabModeAsync, xlib::GrabModeAsync, gpui_window, cursor.xcursor(), xlib::CurrentTime) == xlib::GrabSuccess {
                granted = true;
                warp = xlib::XNextRequest(xdisplay);
                xlib::XWarpPointer(xdisplay, 0, gpui_window, 0, 0, 0, 0, center.0, center.1);
            }
            if display.error_trap_pop() != 0 {
                granted = false;
            }
        }
        if !granted {
            return None;
        }
        // The page's view of where the lock began, inside its shown part.
        let inside = |value: i32, origin: i32, length: i32| value.clamp(origin, origin + (length - 1).max(0));
        let at_x = inside(restore.0 - anchor.position.0, shown.origin.x.0, shown.size.width.0);
        let at_y = inside(restore.1 - anchor.position.1, shown.origin.y.0, shown.size.height.0);
        let position = point(px((f64::from(at_x) / scale) as f32), px((f64::from(at_y) / scale) as f32));
        Some(Lock { gpui_window, center, reach, last: restore, warp: Some(warp), restore, position, scale, moved: (0., 0.), state: 0 })
    }

    /// Ends the view's lock, if it has one: the pointer back where it was, and the page told unless it ended the lock
    /// itself (`tell_page`).
    pub(super) fn unlock_pointer(&self, tell_page: bool) {
        let Some(lock) = self.state.borrow_mut().pointer_lock.take() else { return };
        ungrab(&lock);
        LOCKED.with_borrow_mut(|locked| {
            if locked.as_ref().is_some_and(|view| std::ptr::eq(view.as_ptr(), self)) {
                *locked = None;
            }
        });
        if tell_page {
            self.answer("unlocked");
        }
    }

    /// The press or the release `lock` brought, at the place the lock began.
    fn locked_press(&self, kind: gdk::ffi::GdkEventType, button: u32, state: u32, position: gpui::Point<Pixels>) {
        if kind == gdk::ffi::GDK_BUTTON_RELEASE {
            self.state.borrow_mut().pressed = false;
        }
        if (4..=7).contains(&button) {
            // X presses and releases a wheel's buttons once per notch: one GDK notch for each press.
            if kind == gdk::ffi::GDK_BUTTON_PRESS {
                let (x, y) = match button {
                    4 => (0., -1.),
                    5 => (0., 1.),
                    6 => (-1., 0.),
                    _ => (1., 0.),
                };
                self.send_scroll(position, x, y, modifiers(state));
            }
            return;
        }
        self.send_pointer(GdkPointer { kind, button, state }, position);
    }
}

impl Lock {
    /// The movement of a motion to `at` that X made at `serial`: from where the last one left the pointer, or none for
    /// the motion of the pending warp, the first event X made after it. The pointer is warped only from beyond `reach`,
    /// so the warp always moves it and X always makes that motion.
    fn motion(&mut self, at: (i32, i32), serial: u64) -> (i32, i32) {
        let from = std::mem::replace(&mut self.last, at);
        if self.warp.is_some_and(|warp| serial >= warp) {
            self.warp = None;
            return (0, 0);
        }
        (at.0 - from.0, at.1 - from.1)
    }
}

/// Ends `lock`'s grab and puts the pointer back.
pub(super) fn ungrab(lock: &Lock) {
    let Some(display) = gdk::Display::default().and_then(|display| display.downcast::<gdkx11::X11Display>().ok()) else { return };
    // SAFETY: GDK's own Xlib connection; X errors (GPUI's window gone) are trapped. The filter is the one `lock_pointer`
    // added, with the same data.
    unsafe {
        let xdisplay = gdkx11::ffi::gdk_x11_display_get_xdisplay(display.to_glib_none().0) as *mut xlib::Display;
        display.error_trap_push();
        xlib::XUngrabPointer(xdisplay, xlib::CurrentTime);
        xlib::XWarpPointer(xdisplay, 0, lock.gpui_window, 0, 0, 0, 0, lock.restore.0, lock.restore.1);
        xlib::XFlush(xdisplay);
        display.error_trap_pop_ignored();
        gdk::ffi::gdk_window_remove_filter(std::ptr::null_mut(), Some(filter), std::ptr::null_mut());
    }
    pump::nudge_pump();
}

/// GPUI's modifiers in X's `state`, for a scroll during the lock.
fn modifiers(state: u32) -> gpui::Modifiers {
    gpui::Modifiers { shift: state & xlib::ShiftMask != 0, control: state & xlib::ControlMask != 0, alt: state & xlib::Mod1Mask != 0, platform: state & xlib::Mod4Mask != 0, function: false }
}

/// The motion and the presses the grab brings, on GPUI's window: the motion adds to the page's (`Lock::moved`) and is
/// warped back, a press goes to the page. GDK never sees them; it does not know GPUI's window.
unsafe extern "C" fn filter(xevent: *mut gdk::ffi::GdkXEvent, _event: *mut gdk::ffi::GdkEvent, _data: glib::ffi::gpointer) -> gdk::ffi::GdkFilterReturn {
    // SAFETY: GDK hands a filter the XEvent it read; `type_` is common to every member, and a member is read for its type.
    let event = unsafe { &*(xevent as *const xlib::XEvent) };
    let kind = event.get_type();
    if ![xlib::MotionNotify, xlib::ButtonPress, xlib::ButtonRelease].contains(&kind) {
        return gdk::ffi::GDK_FILTER_CONTINUE;
    }
    let Some(view) = locked_view() else { return gdk::ffi::GDK_FILTER_CONTINUE };
    // SAFETY: as above, the member of the event's type.
    let (window, x, y, state, button, serial) = unsafe {
        match kind {
            xlib::MotionNotify => (event.motion.window, event.motion.x, event.motion.y, event.motion.state, 0, event.motion.serial),
            _ => (event.button.window, event.button.x, event.button.y, event.button.state, event.button.button, event.button.serial),
        }
    };
    let press = {
        let mut state_ref = view.state.borrow_mut();
        let Some(lock) = state_ref.pointer_lock.as_mut().filter(|lock| lock.gpui_window == window) else { return gdk::ffi::GDK_FILTER_CONTINUE };
        lock.state = state;
        if kind == xlib::MotionNotify {
            let (dx, dy) = lock.motion((x, y), serial);
            lock.moved.0 += f64::from(dx) / lock.scale;
            lock.moved.1 += f64::from(dy) / lock.scale;
            if lock.warp.is_none() && ((x - lock.center.0).abs() > lock.reach.0 || (y - lock.center.1).abs() > lock.reach.1) {
                // SAFETY: the connection the event came on, GDK's, and GPUI's window the grab is on; an error (the window
                // gone) goes to GDK's handler as any request's.
                unsafe {
                    let xdisplay = event.motion.display;
                    lock.warp = Some(xlib::XNextRequest(xdisplay));
                    xlib::XWarpPointer(xdisplay, 0, lock.gpui_window, 0, 0, 0, 0, lock.center.0, lock.center.1);
                    xlib::XFlush(xdisplay);
                }
            }
            None
        } else {
            Some(lock.position)
        }
    };
    if let Some(position) = press {
        let kind = if kind == xlib::ButtonPress { gdk::ffi::GDK_BUTTON_PRESS } else { gdk::ffi::GDK_BUTTON_RELEASE };
        view.locked_press(kind, button, state, position);
    }
    // The motion goes to the page after this pump's GTK iteration (`send_moved`).
    gdk::ffi::GDK_FILTER_REMOVE
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{OffscreenState, TRANSIENT_ACTIVATION, may_lock};

    /// A page takes the pointer only from the focused view, within the transient activation of a press or a key.
    #[test]
    fn a_page_takes_the_pointer_only_from_the_focused_view_after_input() {
        let now = Instant::now();
        let state = |keyboard: bool, gesture: Option<Instant>| OffscreenState { keyboard, gesture, ..Default::default() };
        assert!(may_lock(&state(true, Some(now - Duration::from_millis(10))), now));
        assert!(may_lock(&state(true, Some(now - TRANSIENT_ACTIVATION)), now));
        assert!(!may_lock(&state(true, Some(now - TRANSIENT_ACTIVATION - Duration::from_millis(1))), now), "a gesture too long ago");
        assert!(!may_lock(&state(true, None), now), "no gesture");
        assert!(!may_lock(&state(false, Some(now)), now), "a view without the keyboard");
    }

    /// The motion queued before a warp counts once, and the warp's own motion not at all.
    #[test]
    fn a_warp_s_own_motion_is_no_movement() {
        let mut lock = super::Lock { gpui_window: 0, center: (100, 100), reach: (10, 10), last: (100, 100), warp: None, restore: (0, 0), position: Default::default(), scale: 1., moved: (0., 0.), state: 0 };
        assert_eq!(lock.motion((103, 100), 5), (3, 0));
        // The pointer is far out at 112: a warp goes out as request 9, while X has queued 115 (serial 8) behind it.
        assert_eq!(lock.motion((112, 98), 6), (9, -2));
        lock.warp = Some(9);
        assert_eq!(lock.motion((115, 98), 8), (3, 0), "motion queued before the warp");
        assert_eq!(lock.motion((100, 100), 9), (0, 0), "the warp's motion");
        assert_eq!(lock.motion((96, 101), 10), (-4, 1));
    }

    #[test]
    fn modifiers_follow_xs_state() {
        let modifiers = super::modifiers(x11::xlib::ShiftMask | x11::xlib::ControlMask | x11::xlib::Button1Mask);
        assert_eq!(modifiers, gpui::Modifiers { shift: true, control: true, ..Default::default() });
    }
}
