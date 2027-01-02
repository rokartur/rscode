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
