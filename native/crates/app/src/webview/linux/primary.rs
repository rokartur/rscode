//! The Linux PRIMARY selection for offscreen Wayland webviews. Only GPUI has the Wayland seat's
//! keyboard focus. Keep the selection independent of the clipboard used by Copy and Paste.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{App, ClipboardItem};
use gtk::prelude::ObjectExt;
use gtk::{gio, glib};
use webkit2gtk::{UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt};

use super::pump;

pub(super) const HANDLER: &str = "rscodePrimary";
pub(super) const WORLD: &str = "rscode-primary";

thread_local! {
    static PENDING: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
}

enum Request {
    Select(String),
    Paste(glib::WeakRef<WebView>, String),
}

/// Install on the host. The script follows the same-origin extension frames as they load.
pub(super) fn install(content: &UserContentManager, web: &WebView, committed: Rc<Cell<bool>>) {
    let web = web.downgrade();
    content.connect_script_message_received(Some(HANDLER), move |_, result| {
        if !committed.get() {
            return;
        }
        let Some(message) = result.js_value().map(|value| value.to_string()) else { return };
        let request = match message.as_bytes().first() {
            Some(b's') => Request::Select(message[1..].to_owned()),
            Some(b'p') => Request::Paste(web.clone(), message[1..].to_owned()),
            _ => return,
        };
        PENDING.with(|pending| pending.borrow_mut().push(request));
        pump::nudge_pump();
    });
    content.register_script_message_handler_in_world(HANDLER, WORLD);
    content.add_script(&UserScript::for_world(include_str!("primary.js"), UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::Start, WORLD, &[], &[]));
}

pub(super) fn uninstall(content: &UserContentManager) {
    content.unregister_script_message_handler_in_world(HANDLER, WORLD);
}

/// The image fallback before WebKitGTK 2.54.1 sends a synthetic paste.
/// Cancel the pending selection before queueing any regular paste.
pub(super) fn cancel(web: &WebView) {
    web.evaluate_javascript("window.rscodeCancelPrimary?.()", Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
}

/// Run after GTK's events, with GPUI's App. Only the original document can accept a paste
/// and it drops the request on a focus change or the next press.
pub(super) fn sync(cx: &mut App) {
    for request in PENDING.with(RefCell::take) {
        match request {
            Request::Select(text) => cx.write_to_primary(ClipboardItem::new_string(text)),
            Request::Paste(web, id) => {
                let read = cx.read_primary_text_async();
                cx.spawn(async move |_| {
                    let text = read.await;
                    let Some(web) = web.upgrade() else { return };
                    let args = serde_json::json!([id, text]);
                    web.evaluate_javascript(&format!("window.rscodeDeliverPrimary?.(...{args})"), Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
                    pump::nudge_pump();
                }).detach();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::FutureExt;
    use gpui::{ClipboardEntry, Image, ImageFormat};

    use super::*;

    #[gpui::test]
    fn primary_text_ignores_missing_empty_and_image_offers(cx: &mut gpui::TestAppContext) {
        let image = ClipboardItem { entries: vec![ClipboardEntry::Image(Image::from_bytes(ImageFormat::Bmp, b"BM".to_vec()))] };
        for item in [None, Some(ClipboardItem::new_string(String::new())), Some(image)] {
            let read = cx.update(|cx| {
                if let Some(item) = item {
                    cx.write_to_primary(item);
                }
                cx.read_primary_text_async()
            });
            cx.run_until_parked();
            assert_eq!(read.now_or_never(), Some(None));
        }
    }

    #[gpui::test]
    fn a_gone_webview_drops_its_paste_and_the_next_selection_still_publishes(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.write_to_primary(ClipboardItem::new_string("old".into())));
        PENDING.with(|pending| pending.borrow_mut().extend([
            Request::Paste(glib::WeakRef::new(), "gone".into()),
            Request::Select("new".into()),
        ]));
        cx.update(sync);
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.read_from_primary().unwrap().text()).as_deref(), Some("new"));
        assert!(PENDING.with(|pending| pending.borrow().is_empty()));
    }
}
