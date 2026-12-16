//! cancellation.ts: `CancellationTokenSource` and its token, for ipc.ts calls (`call(command, arg, token)`).

use std::sync::{Arc, Mutex, Weak};

type Listener = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct TokenState {
    cancelled: bool,
    next_key: u64,
    listeners: Vec<(u64, Listener)>,
}

/// cancellation.ts `CancellationToken`. `none()` is `CancellationToken.None`: never cancelled, holds no listener.
#[derive(Clone)]
pub struct CancellationToken {
    state: Option<Arc<Mutex<TokenState>>>,
}

impl CancellationToken {
    pub fn none() -> Self {
        Self { state: None }
    }

    /// `CancellationToken.Cancelled`.
    pub fn cancelled() -> Self {
        let source = CancellationTokenSource::new();
        source.cancel();
        source.token()
    }

    pub fn is_cancellation_requested(&self) -> bool {
        self.state.as_ref().is_some_and(|state| state.lock().unwrap().cancelled)
    }

    /// `onCancellationRequested`: `listener` runs once, on the thread that cancels; at once if the token is cancelled
    /// already (upstream's `shortcutEvent` defers that call to a timeout). Dropping the result removes the listener.
    pub fn on_cancellation_requested(&self, listener: impl FnOnce() + Send + 'static) -> CancellationListener {
        let Some(state) = &self.state else { return CancellationListener { state: Weak::new(), key: 0 } };
        let mut guard = state.lock().unwrap();
        if guard.cancelled {
            drop(guard);
            listener();
            return CancellationListener { state: Weak::new(), key: 0 };
        }
        guard.next_key += 1;
        let key = guard.next_key;
        guard.listeners.push((key, Box::new(listener)));
        CancellationListener { state: Arc::downgrade(state), key }
    }
}

/// A registered `onCancellationRequested` listener; dropping it is the listener's `dispose`.
pub struct CancellationListener {
    state: Weak<Mutex<TokenState>>,
    key: u64,
}

impl Drop for CancellationListener {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            state.lock().unwrap().listeners.retain(|(key, _)| *key != self.key);
        }
    }
}

/// cancellation.ts `CancellationTokenSource`.
pub struct CancellationTokenSource {
    token: CancellationToken,
}

impl CancellationTokenSource {
    pub fn new() -> Self {
        Self { token: CancellationToken { state: Some(Arc::default()) } }
    }

    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// `MutableToken.cancel`: the first call fires the listeners (outside the token's lock, so a listener may use the
    /// token), later calls do nothing.
    pub fn cancel(&self) {
        let Some(state) = &self.token.state else { return };
        let listeners = {
            let mut guard = state.lock().unwrap();
            if guard.cancelled {
                return;
            }
            guard.cancelled = true;
            std::mem::take(&mut guard.listeners)
        };
        for (_, listener) in listeners {
            listener();
        }
    }
}

impl Default for CancellationTokenSource {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counter() -> (Arc<AtomicUsize>, impl FnOnce() + Send + 'static) {
        let count = Arc::new(AtomicUsize::new(0));
        let inner = count.clone();
        (count, move || {
            inner.fetch_add(1, Ordering::SeqCst);
        })
    }

    #[test]
    fn cancel_fires_each_listener_once() {
        let source = CancellationTokenSource::new();
        let token = source.token();
        let (count, listener) = counter();
        let _kept = token.on_cancellation_requested(listener);
        assert!(!token.is_cancellation_requested());
        source.cancel();
        source.cancel();
        assert!(token.is_cancellation_requested());
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dropped_listener_is_not_called() {
        let source = CancellationTokenSource::new();
        let (count, listener) = counter();
        drop(source.token().on_cancellation_requested(listener));
        source.cancel();
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn dropping_one_listener_keeps_the_others() {
        let source = CancellationTokenSource::new();
        let token = source.token();
        let (first, first_listener) = counter();
        let (second, second_listener) = counter();
        let (third, third_listener) = counter();
        let dropped = token.on_cancellation_requested(first_listener);
        let _kept = token.on_cancellation_requested(second_listener);
        let _also_kept = token.on_cancellation_requested(third_listener);
        drop(dropped);
        source.cancel();
        assert_eq!([first, second, third].map(|count| count.load(Ordering::SeqCst)), [0, 1, 1]);
    }

    #[test]
    fn a_listener_on_a_cancelled_token_runs_at_once() {
        let (count, listener) = counter();
        let token = CancellationToken::cancelled();
        assert!(token.is_cancellation_requested());
        let _kept = token.on_cancellation_requested(listener);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn none_is_never_cancelled() {
        let (count, listener) = counter();
        let token = CancellationToken::none();
        let _kept = token.on_cancellation_requested(listener);
        assert!(!token.is_cancellation_requested());
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }
}
