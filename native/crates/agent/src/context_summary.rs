use serde_json::Value;

fn floor_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn compact_content(s: &str) -> Option<String> {
    let n = s.len();
    for cap in [64usize, 32, 16, 8, 4] {
        let keep = cap.min(n / 4);
        if keep == 0 {
            continue;
        }
        let head_end = floor_boundary(s, keep);
        let tail_start = ceil_boundary(s, n - keep);
        if head_end >= tail_start {
            continue;
        }
        let omitted = tail_start - head_end;
        let mut out = String::with_capacity(n);
        out.push_str(&s[..head_end]);
        out.push_str(&format!("[... omitted {omitted} bytes ...]"));
        out.push_str(&s[tail_start..]);
        if out.len() < n {
            return Some(out);
        }
    }
    None
}

pub fn compact_tool_outputs(messages: &[Value], max_bytes: usize) -> Vec<Value> {
    let mut out = messages.to_vec();
    let lens: Vec<usize> = messages
        .iter()
        .map(|m| serde_json::to_vec(m).unwrap().len())
        .collect();
    let mut total = if messages.is_empty() {
        2
    } else {
        lens.iter().sum::<usize>() + messages.len() + 1
    };
    if total <= max_bytes {
        return out;
    }

    let last_user = messages
        .iter()
        .rposition(|m| m.get("role").and_then(Value::as_str) == Some("user"));

    let mut candidates: Vec<(usize, usize)> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            if last_user.is_some_and(|u| i >= u) {
                return None;
            }
            if m.get("role").and_then(Value::as_str) != Some("tool") {
                return None;
            }
            let c = m.get("content").and_then(Value::as_str)?;
            Some((i, c.len()))
        })
        .collect();

    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    for (idx, _) in candidates {
        if total <= max_bytes {
            break;
        }
        let orig = messages[idx]
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(content) = compact_content(orig) else {
            continue;
        };
        let mut nm = messages[idx].clone();
        let Some(obj) = nm.as_object_mut() else {
            continue;
        };
        obj.insert("content".to_string(), Value::String(content));
        let new_len = serde_json::to_vec(&nm).unwrap().len();
        let old_len = lens[idx];
        if new_len < old_len {
            out[idx] = nm;
            total = total - old_len + new_len;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(id: &str, content: &str) -> Value {
        json!({"role": "tool", "tool_call_id": id, "content": content})
    }
    fn ser_len(v: &[Value]) -> usize {
        serde_json::to_vec(v).unwrap().len()
    }

    #[test]
    fn compacts_largest_old_tool_and_preserves_everything_else() {
        let big = format!("HEAD{}TAIL", "x".repeat(500));
        let small = "small old tool output that stays";
        let recent = "recent tool output after latest user must stay";
        let msgs = vec![
            json!({"role":"system","content":"sys"}),
            json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]}),
            tool("t1", &big),
            tool("t2", small),
            json!({"role":"user","content":"latest question"}),
            json!({"role":"assistant","content":"ok"}),
            tool("t3", recent),
        ];
        let max = ser_len(&msgs) - 100;
        let out = compact_tool_outputs(&msgs, max);
        assert!(ser_len(&out) <= max);
        assert_eq!(out.len(), msgs.len());
        assert_eq!(out[0], msgs[0]);
        assert_eq!(out[1], msgs[1]);
        assert_eq!(out[2]["role"].as_str(), Some("tool"));
        assert_eq!(out[2]["tool_call_id"].as_str(), Some("t1"));
        let c = out[2]["content"].as_str().unwrap();
        assert!(c.starts_with("HEAD"));
        assert!(c.ends_with("TAIL"));
        assert!(c.contains(&format!("omitted {} bytes", big.len() - 128)));
        assert_eq!(out[3], msgs[3]);
        assert_eq!(out[4], msgs[4]);
        assert_eq!(out[5], msgs[5]);
        assert_eq!(out[6], msgs[6]);
    }

    #[test]
    fn utf8_safe_and_protects_latest_user_descendants() {
        let emoji = "😀".repeat(100);
        let msgs = vec![
            tool("old", &emoji),
            json!({"role":"user","content":"u"}),
            tool("new", &emoji),
        ];
        let out = compact_tool_outputs(&msgs, 1);
        let c = out[0]["content"].as_str().unwrap();
        assert!(c.contains("omitted 272 bytes"));
        assert!(c.starts_with(&"😀".repeat(16)));
        assert!(c.ends_with(&"😀".repeat(16)));
        assert_eq!(out[1], msgs[1]);
        assert_eq!(out[2], msgs[2]);
    }

    #[test]
    fn never_increases_or_changes_protected_content() {
        let msgs = vec![
            tool("old", "short old"),
            json!({"role":"user","content":"latest"}),
            tool("new", &"z".repeat(500)),
        ];
        assert_eq!(compact_tool_outputs(&msgs, 1), msgs);
        let big = vec![
            tool("old", &"a".repeat(500)),
            json!({"role":"user","content":"u"}),
        ];
        let max = ser_len(&big);
        assert_eq!(compact_tool_outputs(&big, max), big);
    }
}
