fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

pub fn rename(title: &str) -> Result<String, String> {
    if title.chars().any(|c| c.is_control() || is_bidi(c)) {
        return Err("title contains control or bidi character".to_string());
    }
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("title is empty".to_string());
    }
    if trimmed.chars().count() > 100 {
        return Err("title exceeds 100 characters".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn after_delete(ids: &[String], active: Option<&str>, deleted: &str) -> Option<String> {
    if active != Some(deleted) {
        return active.map(str::to_owned);
    }
    let pos = ids.iter().position(|id| id.as_str() == deleted)?;
    if pos + 1 < ids.len() {
        Some(ids[pos + 1].clone())
    } else if pos > 0 {
        Some(ids[pos - 1].clone())
    } else {
        None
    }
}

/// Export only visible conversation text, never system prompts or raw tool calls/results.
pub fn markdown(title: &str, messages: &[serde_json::Value]) -> String {
    let mut out = format!("# {}\n", title.lines().collect::<Vec<_>>().join(" "));
    for msg in messages {
        let role = match msg["role"].as_str() {
            Some("user") => "You",
            Some("assistant") => "Agent",
            _ => continue,
        };
        if let Some(text) = msg["content"].as_str().filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("\n## {role}\n\n{text}\n"));
        }
    }
    out
}

#[test]
fn export_skips_internal_messages() {
    let messages = serde_json::json!([
        {"role":"system","content":"internal"}, {"role":"user","content":"Hello"},
        {"role":"tool","content":"private"}, {"role":"assistant","content":"World","tool_calls":["private"]}
    ]);
    assert_eq!(
        markdown("Chat", messages.as_array().unwrap()),
        "# Chat\n\n## You\n\nHello\n\n## Agent\n\nWorld\n"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_trims_and_accepts_100_chars() {
        assert_eq!(rename("  hi  ").unwrap(), "hi");
        let s = "a".repeat(100);
        assert_eq!(rename(&s).unwrap(), s);
    }

    #[test]
    fn rename_rejects_invalid_titles() {
        assert!(rename("").is_err());
        assert!(rename("   ").is_err());
        assert!(rename("a\nb").is_err());
        assert!(rename("\u{202E}x").is_err());
        assert!(rename(&"a".repeat(101)).is_err());
    }

    #[test]
    fn after_delete_selects_next_then_previous() {
        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(after_delete(&ids, Some("a"), "a").as_deref(), Some("b"));
        assert_eq!(after_delete(&ids, Some("b"), "b").as_deref(), Some("c"));
        assert_eq!(after_delete(&ids, Some("c"), "c").as_deref(), Some("b"));
    }

    #[test]
    fn after_delete_keeps_unrelated_and_handles_edge_cases() {
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(after_delete(&ids, Some("b"), "a").as_deref(), Some("b"));
        assert_eq!(after_delete(&ids, None, "a"), None);
        assert_eq!(after_delete(&ids, Some("z"), "y").as_deref(), Some("z"));

        let one = vec!["a".to_string()];
        assert_eq!(after_delete(&one, Some("a"), "a"), None);
    }
}
