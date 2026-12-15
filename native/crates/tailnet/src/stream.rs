//! A TCP connection inside the tunnel, as the bytes of it: the engine moves them between this buffer and its TCP
//! socket, and the stream's owner reads and writes them from any task. Both sides hold the state behind a mutex and
//! wake each other, so the stream is `Send` though the engine that feeds it never leaves its thread.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The most bytes a stream holds each way before the side that fills it waits.
pub(crate) const CAPACITY: usize = 256 * 1024;

/// Wakes the task that drives the engine: a stream has bytes to send, took bytes, or was closed.
#[derive(Default)]
pub struct Notify {
    pending: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Notify {
    pub fn notify(&self) {
        self.pending.store(true, Ordering::Release);
        if let Some(waker) = self.waker.lock().unwrap().take() {
            waker.wake();
        }
    }

    /// True once per `notify`; else the task of `cx` wakes at the next one.
    pub fn poll_notified(&self, cx: &mut Context<'_>) -> bool {
        if self.pending.swap(false, Ordering::AcqRel) {
            return true;
        }
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        self.pending.swap(false, Ordering::AcqRel)
    }
}

pub(crate) enum Phase {
    Connecting,
    Open,
    /// With the reason when the connection failed.
    Closed(Option<String>),
}

pub(crate) struct State {
    /// Received and not yet read.
    pub incoming: VecDeque<u8>,
    /// Written and not yet handed to the socket.
    pub outgoing: VecDeque<u8>,
    pub phase: Phase,
    /// The other end sends no more: the reader gets the end of the stream after `incoming`.
    pub finished: bool,
    /// The owner sends no more: the socket closes once `outgoing` is out.
    pub shutdown: bool,
    /// The stream is gone: the socket is reset.
    pub dropped: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl State {
    pub fn wake_reader(&mut self) {
        if let Some(waker) = self.reader.take() {
            waker.wake();
        }
    }

    pub fn wake_writer(&mut self) {
        if let Some(waker) = self.writer.take() {
            waker.wake();
        }
    }

    pub fn close(&mut self, reason: Option<String>) {
        if !matches!(self.phase, Phase::Closed(_)) {
            self.phase = Phase::Closed(reason);
        }
        self.finished = true;
        self.wake_reader();
        self.wake_writer();
    }
}

pub(crate) struct Shared {
    pub state: Mutex<State>,
    notify: Arc<Notify>,
}

/// One TCP connection to a machine of the tailnet.
pub struct TcpStream {
    shared: Arc<Shared>,
}

impl TcpStream {
    pub(crate) fn new(notify: Arc<Notify>) -> (TcpStream, Arc<Shared>) {
        let state = State { incoming: VecDeque::new(), outgoing: VecDeque::new(), phase: Phase::Connecting, finished: false, shutdown: false, dropped: false, reader: None, writer: None };
        let shared = Arc::new(Shared { state: Mutex::new(state), notify });
        (TcpStream { shared: shared.clone() }, shared)
    }

    /// Resolves when the machine accepted the connection, or with why it did not.
    pub async fn opened(&self) -> io::Result<()> {
        poll_fn(|cx| {
            let mut state = self.shared.state.lock().unwrap();
            match &state.phase {
                Phase::Open => Poll::Ready(Ok(())),
                Phase::Closed(reason) => Poll::Ready(Err(closed(reason))),
                Phase::Connecting => {
                    state.writer = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }
}

fn closed(reason: &Option<String>) -> io::Error {
    match reason {
        Some(reason) => io::Error::new(io::ErrorKind::ConnectionAborted, reason.clone()),
        None => io::ErrorKind::BrokenPipe.into(),
    }
}

impl AsyncRead for TcpStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut state = self.shared.state.lock().unwrap();
        if !state.incoming.is_empty() {
            let count = buf.remaining().min(state.incoming.len());
            let (front, back) = state.incoming.as_slices();
            let from_front = count.min(front.len());
            buf.put_slice(&front[..from_front]);
            buf.put_slice(&back[..count - from_front]);
            state.incoming.drain(..count);
            drop(state);
            // The socket's window opens again.
            self.shared.notify.notify();
            return Poll::Ready(Ok(()));
        }
        if state.finished {
            return match &state.phase {
                Phase::Closed(Some(reason)) => Poll::Ready(Err(closed(&Some(reason.clone())))),
                _ => Poll::Ready(Ok(())),
            };
        }
        state.reader = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl AsyncWrite for TcpStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let mut state = self.shared.state.lock().unwrap();
        if let Phase::Closed(reason) = &state.phase {
            return Poll::Ready(Err(closed(reason)));
        }
        if state.shutdown {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        let room = CAPACITY.saturating_sub(state.outgoing.len());
        if room == 0 {
            state.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let count = room.min(buf.len());
        state.outgoing.extend(&buf[..count]);
        drop(state);
        self.shared.notify.notify();
        Poll::Ready(Ok(count))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.shared.state.lock().unwrap().shutdown = true;
        self.shared.notify.notify();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().dropped = true;
        self.shared.notify.notify();
    }
}

#[cfg(test)]
impl TcpStream {
    /// Why the connection failed, when it did.
    pub(crate) fn shared_phase(&self) -> Option<String> {
        match &self.shared.state.lock().unwrap().phase {
            Phase::Closed(reason) => reason.clone(),
            _ => None,
        }
    }
}
