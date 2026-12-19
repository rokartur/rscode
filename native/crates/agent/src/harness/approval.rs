use super::Update;
use super::r#loop::send_update;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Condvar, Mutex};

pub(super) struct Gate {
    decision: Mutex<Option<bool>>,
    cv: Condvar,
}

impl Gate {
    pub(super) fn new() -> Self {
        Self {
            decision: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    pub(super) fn prepare(&self) {
        *self.decision.lock().unwrap() = None;
    }

    pub(super) fn decide(&self, allow: bool) {
        *self.decision.lock().unwrap() = Some(allow);
        self.cv.notify_all();
    }

    pub(super) fn wait(&self, cancel: &AtomicBool) -> Option<bool> {
        let mut decision = self.decision.lock().unwrap();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(allow) = *decision {
                *decision = None;
                return Some(allow);
            }
            decision = self.cv.wait(decision).unwrap();
        }
    }

    pub(super) fn wake(&self) {
        // Synchronize with wait's predicate check so cancellation cannot be lost
        // between reading the flag and entering the condition-variable wait.
        let _guard = self.decision.lock().unwrap();
        self.cv.notify_all();
    }
}

pub(super) fn ask(
    gate: &Gate,
    tx: &SyncSender<Update>,
    cancel: &AtomicBool,
    name: String,
    args: &Value,
) -> Result<bool, String> {
    gate.prepare();
    if !send_update(tx, cancel, Update::Approval(name, args.clone())) {
        return Err("cancelled".into());
    }
    gate.wait(cancel).ok_or_else(|| "cancelled".into())
}
