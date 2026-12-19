//! Mirror agent browser MCP navigations into the workbench Simple Browser panel.
//!
//! AgentRust is decoupling from RSCode's Workbench chrome and will drop this
//! Simple Browser mirror. The MCP browser tools themselves stay; only the
//! in-app panel forwarding below is gated by [`is_mirror_enabled`].
//!
//! Set `AGENTRUST_NO_BROWSER_MIRROR=1` for AgentRust development to turn
//! navigate/extract mirroring into no-ops. Unset keeps the legacy mirror on
//! for backward compatibility.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use serde_json::json;

static DISABLED_LOGGED: AtomicBool = AtomicBool::new(false);

fn env_disables_mirror(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// Whether browser MCP navigations should still be mirrored into the
/// workbench Simple Browser. Off when `AGENTRUST_NO_BROWSER_MIRROR` is set,
/// on by default for backward compatibility.
pub(super) fn is_mirror_enabled() -> bool {
    let disabled = env_disables_mirror(std::env::var("AGENTRUST_NO_BROWSER_MIRROR").ok().as_deref());
    if disabled && !DISABLED_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("[agents] browser mirror disabled (AGENTRUST_NO_BROWSER_MIRROR=1)");
    }
    !disabled
}

pub(super) fn open_url(owner: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>, url: &str) {
    if !is_mirror_enabled() {
        return;
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    let uri = trimmed.to_owned();
    owner.agents.editor_open = true;
    // Prefer show so the Simple Browser panel reuses one webview when possible.
    let _ = owner.execute_command("simpleBrowser.show", vec![json!(uri)], window, cx);
    let _ = owner.execute_command(
        "simpleBrowser.api.open",
        vec![
            json!(uri),
            json!({
                "viewColumn": 2,
                "preserveFocus": true,
            }),
        ],
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_disabled_only_by_explicit_env() {
        assert!(!env_disables_mirror(None));
        assert!(!env_disables_mirror(Some("")));
        assert!(!env_disables_mirror(Some("0")));
        assert!(env_disables_mirror(Some("1")));
        assert!(env_disables_mirror(Some("true")));
        assert!(env_disables_mirror(Some(" TRUE ")));
    }
}
