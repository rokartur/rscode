//! Grok-style labels for tool activity in the agents transcript.
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ToolKind {
    Read,
    Edit,
    Shell,
    Browser,
    Search,
    Git,
    Delegate,
    Mcp,
    Other,
}

pub(super) fn tool_kind(name: &str) -> ToolKind {
    let real = mcp_tool_name(name);
    let lower = real.to_ascii_lowercase();
    if real != name || name.starts_with("mcp_") {
        if lower.contains("browser") {
            return ToolKind::Browser;
        }
        return ToolKind::Mcp;
    }
    match real {
        "read_file" | "list_files" => ToolKind::Read,
        "edit_file" => ToolKind::Edit,
        "terminal" => ToolKind::Shell,
        "search_workspace" | "web_search" | "bing_web_search" | "stack_overflow_search" => {
            ToolKind::Search
        }
        "git_status" | "git_diff" | "git_stage_file" => ToolKind::Git,
        n if n.starts_with("delegate_") => ToolKind::Delegate,
        n if n.contains("browser") => ToolKind::Browser,
        _ => ToolKind::Other,
    }
}

pub(super) fn badge(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "Read",
        ToolKind::Edit => "Edit",
        ToolKind::Shell => "Shell",
        ToolKind::Browser => "Browser",
        ToolKind::Search => "Search",
        ToolKind::Git => "Git",
        ToolKind::Delegate => "Delegate",
        ToolKind::Mcp => "MCP",
        ToolKind::Other => "Tool",
    }
}

pub(super) fn header_label(name: &str, args: &Value, output: &str, plan_turn: bool) -> String {
    let summary = transcript_summary(name, args, output);
    let tag = badge(tool_kind(name));
    let plan = if plan_turn { " [Plan]" } else { "" };
    format!("{summary}  [{tag}]{plan}")
}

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