//! Context-window fitting for JSON chat transcripts.
//!
//! The fitting algorithm keeps the leading system/developer instructions and as
//! many complete conversation turns as fit. A turn always starts at a `user`
//! message and includes every following message up through just before the
//! next `user` message. This keeps assistant tool calls and their tool results
//! together with the user request that produced them.
//!
//! If even the newest complete turn (plus all initial system/developer
//! messages) cannot fit, an error is returned instead of silently dropping the
//! latest turn.

use serde_json::Value;

/// Fit a message sequence into `max_bytes` of compact serialized JSON.
///
/// Leading `system` and `developer` messages are always retained. Remaining
/// messages are split into turns beginning at each `user` message; complete
/// turns are retained from newest to oldest while they fit. Any leading
/// non-user messages before the first turn are retained as part of the
/// persistent prefix.
///
/// Returns an owned `Vec` because the retained subset is not necessarily a
/// contiguous prefix/suffix of `messages`.
pub fn fit(messages: &[Value], max_bytes: usize) -> Result<Vec<Value>, String> {
    let mut split = 0;
    while split < messages.len() && is_initial_instruction(&messages[split]) {
        split += 1;
    }

    let turn_starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .skip(split)
        .filter(|(_, message)| role(message) == Some("user"))
        .map(|(idx, _)| idx)
        .collect();

    // Messages before the first user turn (leading instructions plus any
    // non-user material) are mandatory prefix material.
    let prefix_end = turn_starts.first().copied().unwrap_or(messages.len());
    let prefix = &messages[..prefix_end];

    if turn_starts.is_empty() {
        let bytes = serialized_len(messages)?;
        if bytes <= max_bytes {
            return Ok(messages.to_vec());
        }
        return Err(format!(
            "context budget {max_bytes} bytes is too small for mandatory messages ({bytes} bytes)"
        ));
    }

    // The newest turn is mandatory: it starts at the last user message and
    // extends through the end of the transcript, keeping all assistant tool
    // calls and tool results attached to it.
    let newest_start = *turn_starts.last().unwrap();
    let mandatory = assemble(prefix, &messages[newest_start..]);
    let mandatory_len = serialized_len(&mandatory)?;

    if mandatory_len > max_bytes {
        return Err(format!(
            "context budget {max_bytes} bytes cannot fit mandatory prefix and latest turn ({mandatory_len} bytes)"
        ));
    }

    // Add older turns newest-to-oldest, checking the exact serialized length of
    // the complete output array (including JSON commas and brackets).
    let mut selected_start = newest_start;
    for &start in turn_starts[..turn_starts.len() - 1].iter().rev() {
        let candidate = assemble(prefix, &messages[start..]);
        if serialized_len(&candidate)? <= max_bytes {
            selected_start = start;
        } else {
            break;
        }
    }

    let output = if selected_start == newest_start {
        mandatory
    } else {
        assemble(prefix, &messages[selected_start..])
    };

    Ok(output)
}

pub(crate) fn request_budget(messages: &[Value], text_budget: usize) -> Result<usize, String> {
    let mut extra = 0usize;
    for part in messages.iter().filter(|m| role(m) == Some("user"))
        .filter_map(|m| m["content"].as_array()).flatten() {
        if part["type"] == "image_url" && let Some(url) = part["image_url"]["url"].as_str()
            && url.starts_with("data:image/") {
            extra = extra.saturating_add(url.len());
        }
    }
    if extra > 16 * 1024 * 1024 { return Err("Attached images exceed the 16 MiB encoded request limit".into()); }
    Ok(text_budget.saturating_add(extra))
}

#[test]
fn inline_images_have_a_separate_wire_budget() {
    let url = format!("data:image/png;base64,{}", "A".repeat(500_000));
    let messages = [serde_json::json!({"role":"user","content":[{"type":"image_url","image_url":{"url":url}}]})];
    assert!(fit(&messages, request_budget(&messages, 400_000).unwrap()).is_ok());
    assert!(fit(&messages, request_budget(&messages, 1).unwrap()).is_err());
}

/// Approximate context-window token budget corresponding to the runner's 400 KB fit budget.
pub const CONTEXT_TOKEN_BUDGET: usize = 100_000;

/// Rough token estimate for a transcript: about four serialized bytes per token plus a small
/// per-message overhead. Used only for the UI context-usage indicator, never for fitting.
pub fn estimate_tokens(messages: &[Value]) -> usize {
    let bytes = serialized_len(messages).unwrap_or(0);
    bytes / 4 + messages.len() * 4
}

fn assemble(prefix: &[Value], tail: &[Value]) -> Vec<Value> {
    let mut output = Vec::with_capacity(prefix.len() + tail.len());
    output.extend_from_slice(prefix);
    output.extend_from_slice(tail);
    output
}

fn role(message: &Value) -> Option<&str> {
    message.get("role").and_then(Value::as_str)
}

fn is_initial_instruction(message: &Value) -> bool {
    matches!(role(message), Some("system" | "developer"))
}

fn serialized_len(messages: &[Value]) -> Result<usize, String> {
    serde_json::to_vec(messages)
        .map(|encoded| encoded.len())
        .map_err(|err| format!("failed to serialize context messages: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn len(messages: &[Value]) -> usize {
        serde_json::to_vec(messages).unwrap().len()
    }

    fn user(text: &str) -> Value {
        json!({"role": "user", "content": text})
    }

    fn assistant(text: &str) -> Value {
        json!({"role": "assistant", "content": text})
    }

    #[test]
    fn retains_system_and_latest_turn_under_budget() {
        let messages = vec![
            json!({"role": "system", "content": "be helpful"}),
            user("first"),
            assistant("first answer"),
            user("second"),
            assistant("second answer"),
        ];
        let max = len(&messages);
        let fitted = fit(&messages, max).unwrap();
        assert_eq!(fitted, messages);
    }

    #[test]
    fn drops_oldest_whole_turns_when_needed() {
        let all = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "developer", "content": "dev"}),
            user("old question"),
            assistant("old answer"),
            user("latest question"),
            assistant("latest answer"),
        ];
        let prefix_and_latest = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "developer", "content": "dev"}),
            user("latest question"),
            assistant("latest answer"),
        ];
        let budget = len(&prefix_and_latest) + 10;
        let fitted = fit(&all, budget).unwrap();
        assert_eq!(fitted, prefix_and_latest);
        assert!(len(&fitted) <= budget);
    }

    #[test]
    fn never_splits_a_turn_with_tool_calls_and_results() {
        let messages = vec![
            json!({"role": "user", "content": "old"}),
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_old", "type": "function", "function": {"name": "lookup", "arguments": "{}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_old", "content": "old result"}),
            json!({"role": "assistant", "content": "old final"}),
            json!({"role": "user", "content": "new"}),
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_new", "type": "function", "function": {"name": "lookup", "arguments": "{}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_new", "content": "new result"}),
            json!({"role": "assistant", "content": "new final"}),
        ];

        let latest_only = messages[4..].to_vec();
        let budget = len(&latest_only);
        let fitted = fit(&messages, budget).unwrap();
        assert_eq!(fitted, latest_only);
        assert_eq!(fitted[0]["role"], "user");
        assert_eq!(fitted[1]["tool_calls"][0]["id"], "call_new");
        assert_eq!(fitted[2]["role"], "tool");
        assert_eq!(fitted[3]["role"], "assistant");
    }

    #[test]
    fn includes_trailing_messages_after_latest_user_in_latest_turn() {
        let messages = vec![
            json!({"role": "system", "content": "sys"}),
            user("old"),
            assistant("old answer"),
            user("new"),
            assistant("new answer"),
            json!({"role": "tool", "tool_call_id": "c1", "content": "late result"}),
        ];
        let latest = vec![
            json!({"role": "system", "content": "sys"}),
            messages[3].clone(),
            messages[4].clone(),
            messages[5].clone(),
        ];
        let fitted = fit(&messages, len(&latest)).unwrap();
        assert_eq!(fitted, latest);
    }

    #[test]
    fn errors_when_mandatory_prefix_and_latest_turn_exceed_budget() {
        let messages = vec![
            json!({"role": "system", "content": "prefix"}),
            user("latest"),
            assistant("answer"),
        ];
        let err = fit(&messages, len(&messages) - 1).unwrap_err();
        assert!(err.contains("too small") || err.contains("cannot fit"));
    }

    #[test]
    fn errors_when_only_one_latest_turn_and_it_exceeds_budget() {
        let messages = vec![user("only turn"), assistant("answer")];
        let err = fit(&messages, 0).unwrap_err();
        assert!(err.contains("cannot fit") || err.contains("too small"));
    }

    #[test]
    fn handles_empty_message_list() {
        let fitted = fit(&[], 2).unwrap();
        assert!(fitted.is_empty());
        assert!(fit(&[], 1).is_err());
    }

    #[test]
    fn keeps_non_turn_material_before_first_user() {
        let messages = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "assistant", "content": "prelude"}),
            user("latest"),
            assistant("answer"),
        ];
        let fitted = fit(&messages, len(&messages)).unwrap();
        assert_eq!(fitted, messages);
    }

    #[test]
    fn handles_messages_without_user_role_as_mandatory() {
        let messages = vec![
            json!({"role": "system", "content": "sys"}),
            assistant("only assistant"),
        ];
        assert_eq!(fit(&messages, len(&messages)).unwrap(), messages);
        assert!(fit(&messages, len(&messages) - 1).is_err());
    }
}
