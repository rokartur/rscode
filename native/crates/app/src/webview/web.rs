//! Webviews in the browser: there is no native web view to lay over the canvas (an iframe over GPUI's canvas is not
//! built), so `supported` is false and a `Webview` made anyway loads nothing, shows nothing and never has the keyboard.
//! The media previews show their file in a `DomPreview` instead.

pub use std::rc::Rc as Retained;
use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window};

use super::{Resources, Webview};

/// Stands in for the native view `place` positions.
#[derive(Clone)]
pub struct View;

pub fn supported() -> bool {
    false
}

pub(super) struct Native {
    /// Kept as the native views keep it; nothing asks it for a resource.
    _resources: Rc<Resources>,
}

impl Native {
    pub(super) fn new(_window: &Window, resources: Rc<Resources>, _url: String) -> Self {
        Native { _resources: resources }
    }

    pub(super) fn view(&self) -> View {
        View
    }

    pub(super) fn hide(&self) {}

    pub(super) fn edit_command(&self, _command: &str) {}

    pub(super) fn take_keyboard(&self) {}

    pub(super) fn release_keyboard(&self) {}

    pub(super) fn has_keyboard(&self) -> bool {
        false
    }

    pub(super) fn open_inspector(&self) {}

    pub(super) fn evaluate(&self, _script: &str) {}
}

pub fn place(_view: &View, _window: &mut Window, _bounds: Bounds<Pixels>, _cx: &mut App) {}

pub struct ClipView;

impl ClipView {
    pub fn hide(&self) {}

    pub fn remove(&self) {}

    pub fn new(_window: &Window, _webview: &Webview) -> Retained<Self> {
        Rc::new(ClipView)
    }

    #[allow(clippy::too_many_arguments, reason = "the signature of the native clip views")]
    pub fn place(&self, _webview: &View, _window: &mut Window, _bounds: Bounds<Pixels>, _webview_frame: Bounds<Pixels>, _hit_rects: Vec<Bounds<Pixels>>, _hole: Option<Bounds<Pixels>>, _cx: &mut App) {}
}

mod preview {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(module = "/src/webview/preview.js")]
    extern "C" {
        pub fn create(id: u32, mime: &str, bytes: &[u8]);
        pub fn place(id: u32, x: f32, y: f32, width: f32, height: f32);
        pub fn hide(id: u32);
        pub fn remove(id: u32);
        pub fn page(id: u32, number: u32);
        pub fn keep_holes(quick: bool, toasts: bool, menus: u32);
        pub fn hole(key: u32, x: f32, y: f32, width: f32, height: f32);
    }
}

/// A file the browser itself draws (an image, a PDF, a video or a sound) in an element of the page over the canvas:
/// what the media previews show in place of a webview, which the browser build does not have.
pub struct DomPreview(u32);

impl DomPreview {
    /// Hidden until placed.
    pub fn new(mime: &str, bytes: &[u8]) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        preview::create(id, mime, bytes);
        DomPreview(id)
    }

    /// Shows the element over `bounds` of the window.
    pub fn place(&self, bounds: Bounds<Pixels>) {
        preview::place(self.0, bounds.origin.x.into(), bounds.origin.y.into(), bounds.size.width.into(), bounds.size.height.into());
    }

    pub fn hide(&self) {
        preview::hide(self.0);
    }

    /// Shows a PDF at its page `number`, from 1.
    pub fn show_page(&self, number: u32) {
        preview::page(self.0, number);
    }
}


/// What is open over the window this render: the holes of what is not are closed.
pub fn keep_preview_holes(quick: bool, toasts: bool, menus: usize) {
    preview::keep_holes(quick, toasts, menus as u32);
}

/// GPUI draws the overlay `key` over `bounds` of the window: the previews show the canvas there.
pub fn preview_hole(key: u32, bounds: Bounds<Pixels>) {
    preview::hole(key, bounds.origin.x.into(), bounds.origin.y.into(), bounds.size.width.into(), bounds.size.height.into());
}

impl Drop for DomPreview {
    fn drop(&mut self) {
        preview::remove(self.0);
    }
}
