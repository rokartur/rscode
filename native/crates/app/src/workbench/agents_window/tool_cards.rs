//! Grok-style labels for tool activity in the agents transcript.
use serde_json::Value;

fn mcp_tool_name(name: &str) -> &str {
    let Some(rest) = name.strip_prefix("mcp_") else {
        return name;
    };
    let Some((idx, tool)) = rest.split_once('_') else {
        return name;
    };
    if idx.chars().all(|c| c.is_ascii_digit()) {
        tool
    } else {
        name
    }
}

pub(super) fn transcript_summary(name: &str, args: &Value, output: &str) -> String {
    let real = mcp_tool_name(name);
    let base = rscode_agent::tool_history::summarize(real, args, output);
    if real.contains("browser") {
        return browser_label(real, args, &base, output);
    }
    if real != name && base == "tool" {
        if let Some(url) = args.get("url").and_then(Value::as_str) {
            return format!("{real} {url}");
        }
        return real.to_owned();
    }
    base
}

fn excerpt(output: &str) -> String {
    let line: String = output
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(output)
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    if output.len() > line.len() {
        format!("{line}…")
    } else {
        line
    }
}

fn browser_label(real: &str, args: &Value, fallback: &str, output: &str) -> String {
    let url = args.get("url").and_then(Value::as_str).unwrap_or("");
    match real {
        n if n.contains("navigate") => {
            if url.is_empty() {
                "Browsing".into()
            } else {
                format!("Browsing {url}")
            }
        }
        n if n.contains("snapshot") => {
            if output.trim().is_empty() {
                "Reading page".into()
            } else {
                format!("Reading page · {}", excerpt(output))
            }
        }
        n if n.contains("screenshot") => "Capturing page".into(),
        n if n.contains("click") => "Clicking in browser".into(),
        n if n.contains("type") || n.contains("fill") => "Typing in browser".into(),
        _ if fallback != "tool" => fallback.to_owned(),
        _ => "Browsing".into(),
    }
}