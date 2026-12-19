//! Mirror agent browser MCP navigations into the workbench Simple Browser panel.
use super::*;
use serde_json::json;

pub(super) fn open_url(owner: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>, url: &str) {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    let uri = trimmed.to_owned();
    drop(owner.execute_command(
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
    ));
}