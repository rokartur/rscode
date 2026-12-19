//! Detect browser-automation MCP tool calls and extract a navigable URL.
use serde_json::Value;

fn allowed_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn url_from_args(args: &Value) -> Option<String> {
    ["url", "uri", "href"]
        .iter()
        .find_map(|key| args.get(*key).and_then(Value::as_str))
        .and_then(allowed_url)
}

pub fn navigate_url(tool: &str, args: &Value) -> Option<String> {
    let lower = tool.to_ascii_lowercase();
    let navigates = lower.contains("browser_navigate")
        || lower.ends_with("_navigate")
        || lower.contains("goto")
        || lower.contains("open_url")
        || lower.contains("browser_execute")
        || (lower.contains("browser") && lower.contains("navigate"));
    if !navigates {
        return None;
    }
    url_from_args(args)
}

pub fn url_from_output(text: &str) -> Option<String> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        for key in ["url", "pageUrl", "page_url"] {
            if let Some(url) = value.get(key).and_then(Value::as_str).and_then(allowed_url) {
                return Some(url);
            }
        }
    }
    let lower = text.to_ascii_lowercase();
    let start = lower.find("https://").or_else(|| lower.find("http://"))?;
    let bytes = text.as_bytes();
    let mut end = start;
    while end < bytes.len() {
        let ch = bytes[end] as char;
        if ch.is_whitespace() || matches!(ch, '"' | ')' | ']' | ',' | '<' | '>' | '\'') {
            break;
        }
        end += 1;
    }
    allowed_url(&text[start..end])
}

/// Plan mode may call read-only browser MCP tools (navigate / snapshot / screenshot).
pub fn is_plan_safe_tool(tool: &str) -> bool {
    let lower = tool.to_ascii_lowercase();
    if !lower.contains("browser") {
        return false;
    }
    if lower.contains("execute")
        || lower.contains("click")
        || lower.contains("type")
        || lower.contains("fill")
        || lower.contains("press")
        || lower.contains("drag")
        || lower.contains("batch")
    {
        return false;
    }
    lower.contains("navigate")
        || lower.contains("snapshot")
        || lower.contains("screenshot")
        || lower.ends_with("_goto")
        || lower.contains("open_url")
}

pub fn mirror_url(tool: &str, args: &Value, output: &str) -> Option<String> {
    navigate_url(tool, args).or_else(|| {
        let lower = tool.to_ascii_lowercase();
        if lower.contains("browser") {
            url_from_args(args).or_else(|| url_from_output(output))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_safe_browser_tools() {
        assert!(is_plan_safe_tool("browser_snapshot"));
        assert!(is_plan_safe_tool("browser_navigate"));
        assert!(!is_plan_safe_tool("browser_click"));
        assert!(!is_plan_safe_tool("browser_execute"));
    }

    #[test]
    fn finds_navigate_url() {
        assert_eq!(
            navigate_url("browser_navigate", &json!({"url": "https://example.com"})),
            Some("https://example.com".into())
        );
        assert!(navigate_url("browser_navigate", &json!({"url": "file:///etc/passwd"})).is_none());
    }

    #[test]
    fn empty_snapshot_after_failed_navigation_has_no_mirror_url() {
        assert!(mirror_url("browser_snapshot", &json!({}), "").is_none());
    }
}