//! Policies in the browser: a page reads no machine policy store, so no policy has a value and nothing is watched.

/// No file backs the policies; the empty path is never read.
pub const WATCHED_PATH: &str = "";

pub fn watch_policy_changes(_path: &str, _on_change: impl Fn() + Send + 'static) {}
