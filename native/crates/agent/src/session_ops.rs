//! In-place session lifecycle operations: context compaction and turn rewind.
//!
//! These edit a persisted transcript (`Session::messages`) without touching files on disk.

use serde_json::{json, Value};

/// Prefix of the synthetic system stub inserted when a transcript is compacted.
pub const SUMMARY_PREFIX: &str = "[Session compacted:";

fn role(message: &Value) -> Option<&str> {
    message.get("role").and_then(Value::as_str)
}

fn is_instruction(message: &Value) -> bool {
    matches!(role(message), Some("system" | "developer"))
}

fn is_summary_stub(message: &Value) -> bool {
    role(message) == Some("system")
        && message
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|text| text.starts_with(SUMMARY_PREFIX))
}

fn user_turns(messages: &[Value], prefix_end: usize) -> Vec<usize> {
    messages
        .iter()
        .enumerate()
        .skip(prefix_end)
        .filter(|(_, message)| role(message) == Some("user"))
        .map(|(index, _)| index)
        .collect()
}

/// Compact a transcript in place until its estimated token count fits `max_tokens`.
///
/// The leading `system`/`developer` prefix is preserved. Conversation turns start at each
/// `user` message and include the assistant/tool messages that follow. The oldest complete
/// turns are removed one at a time until the estimate fits or only the newest turn remains.
/// When anything was dropped, a single system summary stub (starting with [`SUMMARY_PREFIX`])
/// is inserted after the instruction prefix.
///
/// Returns the number of dropped messages (excluding the inserted stub).
pub fn compact_messages(messages: &mut Vec<Value>, max_tokens: usize) -> usize {
    // A stub from an earlier compaction must not count as a real turn.
    if let Some(index) = messages.iter().position(is_summary_stub) {
        messages.remove(index);
    }
    let prefix_end = messages.iter().take_while(|m| is_instruction(m)).count();
    if crate::context::estimate_tokens(messages) <= max_tokens {
        return 0;
    }

    let mut dropped = 0usize;
    loop {
        let turns = user_turns(messages, prefix_end);
        if turns.len() <= 1 || crate::context::estimate_tokens(messages) <= max_tokens {
            break;
        }
        let start = turns[0];
        let end = turns[1];
        dropped += end - start;
        messages.drain(start..end);
    }

    if dropped > 0 {
        let stub = json!({
            "role": "system",
            "content": format!(
                "{SUMMARY_PREFIX} {dropped} earlier messages were omitted to fit the context window.]"
            ),
        });
        messages.insert(prefix_end, stub);
    }
    dropped
}

/// Rewind a transcript in place to its last `turns` user turns.
///
/// Leading `system`/`developer` messages are preserved; everything between that prefix and
/// the start of the retained turn is removed, including any trailing tool rows of dropped
/// turns. `turns` is clamped to at least 1. Returns the number of removed messages.
pub fn rewind_to_turn(messages: &mut Vec<Value>, turns: usize) -> usize {
    let keep = turns.max(1);
    let prefix_end = messages.iter().take_while(|m| is_instruction(m)).count();
    let starts = user_turns(messages, prefix_end);
    if starts.len() <= keep {
        return 0;
    }
    let cut = starts[starts.len() - keep];
    if cut <= prefix_end {
        return 0;
    }
    let removed = cut - prefix_end;
    messages.drain(prefix_end..cut);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> Value {
        json!({"role": "user", "content": text})
    }

    fn assistant(text: &str) -> Value {
        json!({"role": "assistant", "content": text})
    }

    fn long_assistant(prefix: &str) -> Value {
        assistant(&format!("{prefix} {}", "x".repeat(400)))
    }

    #[test]
    fn compact_drops_oldest_turns_and_inserts_summary_stub() {
        let mut messages = vec![
            json!({"role": "system", "content": "sys"}),
            user("first"),
            long_assistant("answer one"),
            user("second"),
            long_assistant("answer two"),
            user("latest"),
            assistant("latest answer"),
        ];
        let budget = crate::context::estimate_tokens(&[
            json!({"role": "system", "content": "sys"}),
            user("latest"),
            assistant("latest answer"),
        ]) + 32;
        let dropped = compact_messages(&mut messages, budget);
        assert!(dropped >= 4);
        assert_eq!(messages[0], json!({"role": "system", "content": "sys"}));
        assert!(is_summary_stub(&messages[1]));
        assert_eq!(messages[2], user("latest"));
        assert_eq!(messages[3], assistant("latest answer"));
        assert!(crate::context::estimate_tokens(&messages) <= budget);
        assert!(!messages.iter().any(|m| m["content"] == "first"));
    }

    #[test]
    fn compact_keeps_newest_turn_when_it_alone_exceeds_budget() {
        let mut messages = vec![
            json!({"role": "system", "content": "sys"}),
            user("old"),
            assistant("old answer"),
            user("latest"),
            long_assistant("huge answer"),
        ];
        let dropped = compact_messages(&mut messages, 1);
        assert_eq!(dropped, 2);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0], json!({"role": "system", "content": "sys"}));
        assert_eq!(messages[1]["role"], "system");
        assert!(is_summary_stub(&messages[1]));
        assert_eq!(messages[2], user("latest"));
        assert_eq!(messages[3]["role"], "assistant");
    }

    #[test]
    fn compact_is_a_noop_when_already_under_budget() {
        let original = vec![
            json!({"role": "system", "content": "sys"}),
            user("hello"),
            assistant("hi"),
        ];
        let mut messages = original.clone();
        assert_eq!(compact_messages(&mut messages, 100_000), 0);
        assert_eq!(messages, original);
    }

    #[test]
    fn compact_replaces_previous_summary_stub_and_handles_single_turn() {
        let mut messages = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "system", "content": format!("{SUMMARY_PREFIX} 2 earlier messages were omitted.]")}),
            user("latest"),
            long_assistant("answer"),
        ];
        assert_eq!(compact_messages(&mut messages, 1), 0);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1], user("latest"));
    }

    #[test]
    fn rewind_keeps_last_turn_by_default() {
        let mut messages = vec![
            json!({"role": "system", "content": "sys"}),
            user("one"),
            assistant("a1"),
            user("two"),
            assistant("a2"),
            user("three"),
            assistant("a3"),
        ];
        let removed = rewind_to_turn(&mut messages, 1);
        assert_eq!(removed, 4);
        assert_eq!(
            messages,
            vec![
                json!({"role": "system", "content": "sys"}),
                user("three"),
                assistant("a3"),
            ]
        );
    }

    #[test]
    fn rewind_keeps_last_n_turns_including_tool_rows() {
        let mut messages = vec![
            user("one"),
            assistant("a1"),
            user("two"),
            assistant("a2"),
            user("three"),
            json!({"role": "assistant", "tool_calls": [{"id": "call_1"}]}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "result"}),
        ];
        let removed = rewind_to_turn(&mut messages, 2);
        assert_eq!(removed, 2);
        assert_eq!(messages[0], user("two"));
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[4]["role"], "tool");
    }

    #[test]
    fn rewind_is_a_noop_when_fewer_turns_exist() {
        let original = vec![user("only"), assistant("reply")];
        let mut messages = original.clone();
        assert_eq!(rewind_to_turn(&mut messages, 1), 0);
        assert_eq!(rewind_to_turn(&mut messages, 5), 0);
        assert_eq!(messages, original);
    }
}
