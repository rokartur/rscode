//! What the page gives the tailnet: a WebSocket as a byte stream, a timer, the clock, and the storage the node's keys
//! live in. A page opens no TCP or UDP socket, so the control plane and the relay are both reached over WebSocket, as
//! Tailscale's own browser client (tsconnect) reaches them.

use std::cell::RefCell;
use std::future::poll_fn;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use tailscale_core::platform::AsyncByteStream;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

use crate::engine::Now;

#[derive(Default)]
struct Inbox {
    bytes: Vec<u8>,
    open: bool,
    closed: bool,
    waker: Option<Waker>,
}

impl Inbox {
    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

/// A WebSocket whose binary messages are one stream of bytes.
pub struct Socket {
    socket: web_sys::WebSocket,
    inbox: Rc<RefCell<Inbox>>,
    // The page calls these for as long as the socket lives.
    _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _open: Closure<dyn FnMut()>,
    _close: Closure<dyn FnMut()>,
}

impl Socket {
    pub async fn connect(url: &str, protocol: &str) -> Result<Socket, String> {
        let socket = web_sys::WebSocket::new_with_str(url, protocol).map_err(|_| "the page could not open a WebSocket".to_owned())?;
        socket.set_binary_type(web_sys::BinaryType::Arraybuffer);
        let inbox = Rc::new(RefCell::new(Inbox::default()));
        let message = Closure::<dyn FnMut(_)>::new({
            let inbox = inbox.clone();
            move |event: web_sys::MessageEvent| {
                if let Ok(buffer) = event.data().dyn_into::<js_sys::ArrayBuffer>() {
                    let mut inbox = inbox.borrow_mut();
                    inbox.bytes.extend(js_sys::Uint8Array::new(&buffer).to_vec());
                    inbox.wake();
                }
            }
        });
        let open = Closure::<dyn FnMut()>::new({
            let inbox = inbox.clone();
            move || {
                let mut inbox = inbox.borrow_mut();
                inbox.open = true;
                inbox.wake();
            }
        });
        let close = Closure::<dyn FnMut()>::new({
            let inbox = inbox.clone();
            move || {
                let mut inbox = inbox.borrow_mut();
                inbox.closed = true;
                inbox.wake();
            }
        });
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        socket.set_onerror(Some(close.as_ref().unchecked_ref()));
        let socket = Socket { socket, inbox, _message: message, _open: open, _close: close };
        poll_fn(|cx| {
            let mut inbox = socket.inbox.borrow_mut();
            if inbox.open {
                return Poll::Ready(Ok(()));
            }
            if inbox.closed {
                return Poll::Ready(Err(format!("{} did not accept the connection", url.split('?').next().unwrap_or(url))));
            }
            inbox.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await?;
        Ok(socket)
    }

    pub fn send(&self, bytes: &[u8]) -> Result<(), ()> {
        self.socket.send_with_u8_array(bytes).map_err(|_| ())
    }

    pub fn is_closed(&self) -> bool {
        self.inbox.borrow().closed
    }

    /// The bytes received since the last call.
    pub fn take(&self) -> Vec<u8> {
        std::mem::take(&mut self.inbox.borrow_mut().bytes)
    }

    /// True when there are bytes to take or the socket closed; else the task of `cx` wakes when there are.
    pub fn poll_readable(&self, cx: &mut Context<'_>) -> bool {
        let mut inbox = self.inbox.borrow_mut();
        if !inbox.bytes.is_empty() || inbox.closed {
            return true;
        }
        inbox.waker = Some(cx.waker().clone());
        false
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.socket.set_onmessage(None);
        self.socket.set_onopen(None);
        self.socket.set_onclose(None);
        self.socket.set_onerror(None);
        let _ = self.socket.close();
    }
}

impl AsyncByteStream for Socket {
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, ()> {
        poll_fn(|cx| {
            if !self.poll_readable(cx) {
                return Poll::Pending;
            }
            let mut inbox = self.inbox.borrow_mut();
            let count = buffer.len().min(inbox.bytes.len());
            buffer[..count].copy_from_slice(&inbox.bytes[..count]);
            inbox.bytes.drain(..count);
            // Zero bytes: the socket closed.
            Poll::Ready(Ok(count))
        })
        .await
    }

    async fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()> {
        self.send(bytes)
    }
}

fn window() -> web_sys::Window {
    web_sys::window().expect("the tailnet runs in a page")
}

pub async fn sleep(millis: u64) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, millis.min(i32::MAX as u64) as i32);
    });
    let _ = JsFuture::from(promise).await;
}

/// The page's clock; `millis` counts from the Unix epoch too, and never goes back.
pub fn now() -> Now {
    thread_local!(static LATEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    let wall = js_sys::Date::now() as u64;
    let millis = LATEST.with(|latest| {
        latest.set(latest.get().max(wall));
        latest.get()
    });
    Now { millis, unix_secs: wall / 1000, unix_nanos: (wall % 1000) as u32 * 1_000_000 }
}

/// The body of a GET of `url`, as text.
pub async fn fetch_text(url: &str) -> Result<String, String> {
    let failed = |_| format!("{url} could not be read");
    let response: web_sys::Response = JsFuture::from(window().fetch_with_str(url)).await.map_err(failed)?.dyn_into().map_err(failed)?;
    let text = JsFuture::from(response.text().map_err(failed)?).await.map_err(failed)?;
    text.as_string().ok_or_else(|| failed(text))
}

pub fn stored(key: &str) -> Option<String> {
    window().local_storage().ok()??.get_item(key).ok()?
}

pub fn store(key: &str, value: Option<&str>) {
    let Ok(Some(storage)) = window().local_storage() else { return };
    let _ = match value {
        Some(value) => storage.set_item(key, value),
        None => storage.remove_item(key),
    };
}
