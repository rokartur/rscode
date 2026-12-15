//! The power queries in the browser: a page has no powerMonitor and no powerSaveBlocker, so nothing is idle, locked
//! or on battery, no blocker takes an assertion and no event is ever sent.

use futures::channel::mpsc::UnboundedSender;

use super::PowerEvent;

pub fn system_idle_time() -> u64 {
    0
}

pub(super) fn screen_locked() -> bool {
    false
}

pub fn thermal_state() -> &'static str {
    "unknown"
}

pub fn on_battery_power() -> bool {
    false
}

/// Nothing is held: the blocker id still counts as started, as Electron's map of ids does.
pub(super) type Assertion = ();

pub(super) fn create_assertion(_blocker_type: &str) -> Option<Assertion> {
    Some(())
}

pub(super) fn release_assertion(_assertion: Assertion) {}

/// Drops the sender: no suspend, resume or shutdown reaches a page.
pub fn watch(_events: UnboundedSender<PowerEvent>) {}

pub fn animations_disabled() -> bool {
    false
}

pub fn watch_accessibility_display(_changed: UnboundedSender<()>) {}
