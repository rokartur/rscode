use serde_json::{Value, json};
use std::collections::HashSet;

const MISSING: &str = "interrupted, outcome unknown; inspect workspace before retrying";

pub fn recover(messages: &[Value]) -> Vec<Value> {
    let mut known: HashSet<&str> = HashSet::new();
    for m in messages {
        if m.get("role").and_then(Value::as_str) == Some("tool") {
            if let Some(id) = m.get("tool_call_id").and_then(Value::as_str) {
                known.insert(id);
            }
        }
    }

    let mut pending: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for m in messages {
        if m.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(calls) = m.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    if !known.contains(id) && seen.insert(id) {
                        pending.push(id);
                    }
                }
            }
        }
    }

    let mut out = messages.to_vec();
    for id in pending {
        out.push(json!({
            "role": "tool",
            "tool_call_id": id,
            "content": MISSING
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str) -> Value {
        json!({"id": id, "type": "function", "function": {"name": "x", "arguments": "{}"}})
    }

    fn tool(id: &str, content: &str) -> Value {
        json!({"role": "tool", "tool_call_id": id, "content": content})
    }

    #[test]
    fn no_calls_and_no_mutation() {
        let input = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "hello"}),
        ];
        let snapshot = input.clone();
        let out = recover(&input);
        assert_eq!(out, snapshot);
        assert_eq!(input, snapshot);
    }

    #[test]
    fn multiple_calls_mixed_outcomes() {
        let input = vec![
            json!({"role": "assistant", "content": null, "tool_calls": [
                call("a"), call("b"), call("c")
            ]}),
            tool("b", "known"),
            json!({"role": "assistant", "content": "working"}),
        ];
        let snapshot = input.clone();
        let out = recover(&input);
        assert_eq!(&out[..input.len()], &input[..]);
        assert_eq!(out.len(), input.len() + 2);
        assert_eq!(
            out[input.len()],
            json!({
                "role": "tool",
                "tool_call_id": "a",
                "content": MISSING
            })
        );
        assert_eq!(
            out[input.len() + 1],
            json!({
                "role": "tool",
                "tool_call_id": "c",
                "content": MISSING
            })
        );
        assert_eq!(input, snapshot);
    }

    #[test]
    fn multiple_rounds() {
        let input = vec![
            json!({"role": "assistant", "tool_calls": [call("a"), call("b")]}),
            tool("a", "ok a"),
            tool("b", "ok b"),
            json!({"role": "assistant", "tool_calls": [call("c"), call("d")]}),
            tool("c", "ok c"),
        ];
        let out = recover(&input);
        assert_eq!(out.len(), input.len() + 1);
        assert_eq!(out.last().unwrap()["tool_call_id"], "d");
        assert_eq!(out.last().unwrap()["content"], MISSING);
    }

    #[test]
    fn all_known_preserves_input() {
        let input = vec![
            json!({"role": "assistant", "tool_calls": [call("a"), call("b")]}),
            tool("a", "one"),
            tool("b", "two"),
        ];
        let snapshot = input.clone();
        let out = recover(&input);
        assert_eq!(out, snapshot);
        assert_eq!(input, snapshot);
    }
}
