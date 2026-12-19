use serde_json::Value;

pub fn summarize(name: &str, args: &Value, output: &str) -> String {
    let out = parse(output);
    let subj = subject(args, name);

    if is_denied(args, out.as_ref(), output) {
        return match (name, subj.as_deref()) {
            ("terminal" | "git_status", _) => format!("{name} denied"),
            (_, Some(s)) => format!("{name} {s} denied"),
            _ => format!("{name} denied"),
        };
    }

    match name {
        "read_file" => with_subject(
            name,
            subj.as_deref(),
            format!("{} lines", read_count(output, out.as_ref())),
        ),
        "list_files" => with_subject(
            name,
            subj.as_deref().or(Some(".")),
            format!(
                "{} entries",
                count_list(output, out.as_ref(), &["entries", "files", "items"])
            ),
        ),
        "search_workspace" => with_subject(
            name,
            subj.as_deref(),
            format!(
                "{} matches",
                count_list(output, out.as_ref(), &["matches", "results", "hits"])
            ),
        ),
        "terminal" => terminal_summary(out.as_ref(), output),
        "edit_file" => match subj {
            Some(s) => format!("edit_file {s}"),
            None => "edit_file".to_string(),
        },
        "git_status" => format!(
            "git_status ({} changed files)",
            count_list(output, out.as_ref(), &["changes", "files", "entries"])
        ),
        "web_search" => with_subject(
            name,
            subj.as_deref(),
            format!(
                "{} results",
                count_list(output, out.as_ref(), &["results", "items"])
            ),
        ),
        _ => "tool".to_string(),
    }
}

fn with_subject(name: &str, subj: Option<&str>, detail: String) -> String {
    match subj.filter(|s| !s.is_empty()) {
        Some(s) => format!("{name} {s} ({detail})"),
        None => format!("{name} ({detail})"),
    }
}

fn subject(args: &Value, name: &str) -> Option<String> {
    let keys: &[&str] = match name {
        "search_workspace" | "web_search" => &["query", "q"],
        "list_files" => &["path", "directory", "dir"],
        _ => &["path", "file", "file_path"],
    };
    keys.iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .map(clip)
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn clip(s: &str) -> String {
    let s = clean(s);
    if s.chars().count() <= 80 {
        s
    } else {
        let mut t: String = s.chars().take(79).collect();
        t.push('…');
        t
    }
}

fn parse(s: &str) -> Option<Value> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        serde_json::from_str(t).ok()
    }
}

fn is_denied(args: &Value, out: Option<&Value>, output: &str) -> bool {
    if args.get("denied").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(v) = out {
        if v.get("denied").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        if let Some(s) = v.get("status").and_then(Value::as_str) {
            if s.eq_ignore_ascii_case("denied") || s.eq_ignore_ascii_case("permission_denied") {
                return true;
            }
        }
    }
    let t = output.trim();
    t.eq_ignore_ascii_case("denied")
        || t.eq_ignore_ascii_case("permission denied")
        || t.eq_ignore_ascii_case("access denied")
}

fn line_count(s: &str) -> usize {
    if s.is_empty() { 0 } else { s.lines().count() }
}

fn nonempty_count(s: &str) -> usize {
    s.lines().filter(|l| !l.trim().is_empty()).count()
}

fn read_count(output: &str, out: Option<&Value>) -> usize {
    let s = out
        .and_then(|v| v.get("content"))
        .and_then(Value::as_str)
        .unwrap_or(output);
    line_count(s)
}

fn count_list(output: &str, out: Option<&Value>, keys: &[&str]) -> usize {
    if let Some(v) = out {
        if let Some(a) = v.as_array() {
            return a.len();
        }
        for k in keys {
            if let Some(a) = v.get(*k).and_then(Value::as_array) {
                return a.len();
            }
        }
        if v.is_object() {
            return 0;
        }
    }
    nonempty_count(output)
}

fn exit_code(v: &Value) -> Option<i64> {
    for k in ["exit_code", "exitCode", "code"] {
        match v.get(k) {
            Some(Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    return Some(i);
                }
                if let Some(f) = n.as_f64() {
                    return Some(f as i64);
                }
            }
            Some(Value::String(s)) => {
                if let Ok(i) = s.parse::<i64>() {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn terminal_summary(out: Option<&Value>, output: &str) -> String {
    if let Some(v) = out {
        if let Some(code) = exit_code(v) {
            return if code == 0 {
                "terminal (exit code 0)".to_string()
            } else {
                format!("terminal failed (exit code {code})")
            };
        }
    }
    let n = nonempty_count(output);
    if n == 0 {
        "terminal (no output)".to_string()
    } else {
        format!("terminal ({n} lines)")
    }
}

#[cfg(test)]
mod tests {
    use super::summarize;
    use serde_json::json;

    #[test]
    fn read_file_counts_and_sanitizes() {
        let s = summarize("read_file", &json!({"path": "/a/\u{0007}b\nc"}), "x\ny\n");
        assert_eq!(s, "read_file /a/bc (2 lines)");
    }

    #[test]
    fn truncates_paths_and_queries_by_unicode_chars() {
        let p = "é".repeat(100);
        let s = summarize("edit_file", &json!({"path": p}), "");
        assert!(s.starts_with("edit_file "));
        let rest = s.strip_prefix("edit_file ").unwrap();
        assert_eq!(rest.chars().count(), 80);
        assert!(rest.ends_with('…'));

        let q = "q".repeat(100);
        let s = summarize("search_workspace", &json!({"query": q}), "a\nb");
        assert!(s.contains(&format!("{}…", "q".repeat(79))));
        assert!(s.ends_with("(2 matches)"));
    }

    #[test]
    fn terminal_never_shows_command_and_reads_exit_code() {
        let s = summarize(
            "terminal",
            &json!({"command": "rm -rf /secret"}),
            r#"{"exit_code": 7}"#,
        );
        assert_eq!(s, "terminal failed (exit code 7)");
        assert!(!s.contains("/secret"));
        let s = summarize(
            "terminal",
            &json!({"command": "secret"}),
            r#"{"exit_code": 0}"#,
        );
        assert_eq!(s, "terminal (exit code 0)");
    }

    #[test]
    fn denied_is_respected() {
        let s = summarize(
            "read_file",
            &json!({"path": "/x", "denied": true}),
            "secret",
        );
        assert_eq!(s, "read_file /x denied");
        let s = summarize("terminal", &json!({"command": "x"}), r#"{"denied": true}"#);
        assert_eq!(s, "terminal denied");
    }

    #[test]
    fn list_git_web_and_edit_summaries() {
        assert_eq!(
            summarize("list_files", &json!({"path": "/d"}), "a\nb\n\n"),
            "list_files /d (2 entries)"
        );
        assert_eq!(
            summarize("git_status", &json!({}), " M a\n M b\n"),
            "git_status (2 changed files)"
        );
        assert_eq!(
            summarize(
                "web_search",
                &json!({"query": "rust"}),
                r#"{"results":[{},{}]}"#
            ),
            "web_search rust (2 results)"
        );
        assert_eq!(
            summarize("edit_file", &json!({"path": "/f"}), "raw secret"),
            "edit_file /f"
        );
    }
}
