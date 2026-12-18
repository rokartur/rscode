//! Streaming turn accumulator for OpenAI Chat Completions deltas.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::stream::Event;

const MAX_TEXT_BYTES: usize = 1 << 20;
const MAX_TOOL_CALLS: usize = 128;
const MAX_TOOL_INDEX: usize = 1024;
const MAX_ID_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 256;
const MAX_ARGUMENTS_BYTES: usize = 1 << 20;
const MAX_TOTAL_ARGUMENTS_BYTES: usize = 4 << 20;

#[derive(Debug, Default)]
pub struct Turn {
    text: String,
    calls: BTreeMap<usize, PendingCall>,
    total_arguments: usize,
    done: bool,
}

#[derive(Debug, Default)]
struct PendingCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

impl Turn {
    pub fn accept(&mut self, event: Event) -> Result<(), String> {
        if self.done {
            return Err("event received after Done".into());
        }
        match event {
            Event::Text(text) => self.accept_text(&text),
            Event::ToolDelta {
                index,
                id,
                name,
                arguments,
            } => self.accept_tool_delta(index, id, name, &arguments),
            Event::Done => {
                self.done = true;
                Ok(())
            }
        }
    }

    fn accept_text(&mut self, text: &str) -> Result<(), String> {
        let new_len = self
            .text
            .len()
            .checked_add(text.len())
            .ok_or_else(|| "assistant text size overflow".to_string())?;
        if new_len > MAX_TEXT_BYTES {
            return Err(format!(
                "assistant text exceeds size limit of {MAX_TEXT_BYTES} bytes"
            ));
        }
        self.text.push_str(text);
        Ok(())
    }

    fn accept_tool_delta(
        &mut self,
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: &str,
    ) -> Result<(), String> {
        if index >= MAX_TOOL_INDEX {
            return Err(format!(
                "tool call index {index} exceeds limit {}",
                MAX_TOOL_INDEX - 1
            ));
        }

        let existing = self.calls.get(&index);
        let existing_id = existing.and_then(|call| call.id.as_deref());
        let existing_name_len = existing.map_or(0, |call| call.name.len());
        let existing_args_len = existing.map_or(0, |call| call.arguments.len());

        if let Some(id) = id.as_deref() {
            if id.trim().is_empty() {
                return Err("tool call id is empty".into());
            }
            if id.len() > MAX_ID_BYTES {
                return Err(format!(
                    "tool call id exceeds size limit of {MAX_ID_BYTES} bytes"
                ));
            }
            if existing_id.is_some()
                || self.calls.iter().any(|(other_index, call)| {
                    *other_index != index && call.id.as_deref() == Some(id)
                })
            {
                return Err(format!("duplicate tool call id: {id}"));
            }
        }

        if let Some(name) = name.as_deref() {
            if name.is_empty() {
                return Err("tool call name is empty".into());
            }
            let new_len = existing_name_len
                .checked_add(name.len())
                .ok_or_else(|| "tool call name size overflow".to_string())?;
            if new_len > MAX_NAME_BYTES {
                return Err(format!(
                    "tool call name exceeds size limit of {MAX_NAME_BYTES} bytes"
                ));
            }
        }

        let new_args_len = existing_args_len
            .checked_add(arguments.len())
            .ok_or_else(|| "tool call arguments size overflow".to_string())?;
        if new_args_len > MAX_ARGUMENTS_BYTES {
            return Err(format!(
                "tool call arguments at index {index} exceed size limit of {MAX_ARGUMENTS_BYTES} bytes"
            ));
        }
        let new_total = self
            .total_arguments
            .checked_add(arguments.len())
            .ok_or_else(|| "total tool call arguments size overflow".to_string())?;
        if new_total > MAX_TOTAL_ARGUMENTS_BYTES {
            return Err(format!(
                "total tool call arguments exceed size limit of {MAX_TOTAL_ARGUMENTS_BYTES} bytes"
            ));
        }
        if existing.is_none() && self.calls.len() >= MAX_TOOL_CALLS {
            return Err(format!("too many tool calls: limit is {MAX_TOOL_CALLS}"));
        }

        let call = self.calls.entry(index).or_default();
        if let Some(id) = id {
            call.id = Some(id);
        }
        if let Some(name) = name {
            call.name.push_str(&name);
        }
        if !arguments.is_empty() {
            call.arguments.push_str(arguments);
        }
        self.total_arguments = new_total;
        Ok(())
    }

    pub fn into_message(self) -> Result<Value, String> {
        let Turn {
            text,
            calls,
            total_arguments,
            done,
        } = self;
        if !done {
            return Err("truncated turn: missing Done event".into());
        }
        if calls.len() > MAX_TOOL_CALLS {
            return Err(format!("too many tool calls: limit is {MAX_TOOL_CALLS}"));
        }
        if total_arguments > MAX_TOTAL_ARGUMENTS_BYTES {
            return Err(format!(
                "total tool call arguments exceed size limit of {MAX_TOTAL_ARGUMENTS_BYTES} bytes"
            ));
        }

        let mut ids = BTreeSet::new();
        let mut tool_calls = Vec::with_capacity(calls.len());
        for (index, call) in calls {
            let id = call
                .id
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| format!("tool call at index {index} is missing id"))?;
            if id.len() > MAX_ID_BYTES {
                return Err(format!("tool call id at index {index} exceeds size limit"));
            }
            if !ids.insert(id.clone()) {
                return Err(format!("duplicate tool call id: {id}"));
            }

            let name = call.name;
            if name.trim().is_empty() {
                return Err(format!("tool call at index {index} is missing name"));
            }
            if name.len() > MAX_NAME_BYTES {
                return Err(format!(
                    "tool call name at index {index} exceeds size limit"
                ));
            }

            let arguments = call.arguments;
            if arguments.len() > MAX_ARGUMENTS_BYTES {
                return Err(format!(
                    "tool call arguments at index {index} exceed size limit"
                ));
            }
            let parsed: Value = serde_json::from_str(&arguments).map_err(|e| {
                format!("tool call at index {index} has invalid arguments JSON: {e}")
            })?;
            if !parsed.is_object() {
                return Err(format!(
                    "tool call at index {index} arguments must be a JSON object"
                ));
            }

            tool_calls.push(json!({
                "id": id,
                "type": "function",
                "function": {
                    "name": name,
                    "arguments": arguments,
                }
            }));
        }

        let has_tool_calls = !tool_calls.is_empty();
        let content = if text.is_empty() && has_tool_calls {
            Value::Null
        } else {
            Value::String(text)
        };
        let mut message = Map::new();
        message.insert("role".into(), Value::String("assistant".into()));
        message.insert("content".into(), content);
        if has_tool_calls {
            message.insert("tool_calls".into(), Value::Array(tool_calls));
        }
        Ok(Value::Object(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Event;

    fn tool(index: usize, id: Option<&str>, name: Option<&str>, arguments: &str) -> Event {
        Event::ToolDelta {
            index,
            id: id.map(str::to_string),
            name: name.map(str::to_string),
            arguments: arguments.to_string(),
        }
    }

    #[test]
    fn assembles_two_interleaved_tool_calls() {
        let mut turn = Turn::default();
        turn.accept(Event::Text("Let me ".into())).unwrap();
        turn.accept(tool(1, Some("call_b"), Some("look_"), "{\"city\":"))
            .unwrap();
        turn.accept(Event::Text("check.".into())).unwrap();
        turn.accept(tool(0, Some("call_a"), Some("get_"), "{\"n\":"))
            .unwrap();
        turn.accept(tool(1, None, Some("up"), "\"Paris\"}"))
            .unwrap();
        turn.accept(tool(0, None, Some("weather"), "42}")).unwrap();
        turn.accept(tool(1, None, None, "")).unwrap();
        turn.accept(Event::Done).unwrap();

        let message = turn.into_message().unwrap();
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["content"], "Let me check.");
        let calls = message["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["id"], "call_a");
        assert_eq!(calls[0]["type"], "function");
        assert_eq!(calls[0]["function"]["name"], "get_weather");
        assert_eq!(calls[0]["function"]["arguments"], "{\"n\":42}");
        assert_eq!(calls[1]["id"], "call_b");
        assert_eq!(calls[1]["type"], "function");
        assert_eq!(calls[1]["function"]["name"], "look_up");
        assert_eq!(calls[1]["function"]["arguments"], "{\"city\":\"Paris\"}");
    }

    #[test]
    fn tool_only_message_uses_null_content() {
        let mut turn = Turn::default();
        turn.accept(tool(0, Some("call_1"), Some("ping"), "{}"))
            .unwrap();
        turn.accept(Event::Done).unwrap();

        let message = turn.into_message().unwrap();
        assert_eq!(message["role"], "assistant");
        assert!(message["content"].is_null());
        assert_eq!(message["tool_calls"][0]["id"], "call_1");
        assert_eq!(message["tool_calls"][0]["function"]["name"], "ping");
    }

    #[test]
    fn text_only_message_omits_tool_calls() {
        let mut turn = Turn::default();
        turn.accept(Event::Text("hello ".into())).unwrap();
        turn.accept(Event::Text("world".into())).unwrap();
        turn.accept(Event::Done).unwrap();

        let message = turn.into_message().unwrap();
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["content"], "hello world");
        assert!(message.get("tool_calls").is_none());
    }

    #[test]
    fn truncated_stream_is_rejected() {
        let mut missing_done = Turn::default();
        missing_done.accept(Event::Text("partial".into())).unwrap();
        missing_done
            .accept(tool(0, Some("call_1"), Some("get"), "{\"a\":"))
            .unwrap();
        let err = missing_done.into_message().unwrap_err();
        assert!(err.contains("Done"), "unexpected error: {err}");

        let mut truncated_args = Turn::default();
        truncated_args
            .accept(tool(0, Some("call_1"), Some("get"), "{\"a\":"))
            .unwrap();
        truncated_args.accept(Event::Done).unwrap();
        let err = truncated_args.into_message().unwrap_err();
        assert!(
            err.contains("invalid arguments JSON"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_duplicate_ids() {
        let mut turn = Turn::default();
        turn.accept(tool(0, Some("call_1"), Some("first"), "{}"))
            .unwrap();
        let err = turn
            .accept(tool(1, Some("call_1"), Some("second"), "{}"))
            .unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");

        let mut same_index = Turn::default();
        same_index
            .accept(tool(0, Some("call_1"), Some("first"), ""))
            .unwrap();
        let err = same_index
            .accept(tool(0, Some("call_1"), None, ""))
            .unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_invalid_or_incomplete_tool_calls() {
        let mut missing_id = Turn::default();
        missing_id.accept(tool(0, None, Some("f"), "{}")).unwrap();
        missing_id.accept(Event::Done).unwrap();
        let err = missing_id.into_message().unwrap_err();
        assert!(err.contains("missing id"), "unexpected error: {err}");

        let mut missing_name = Turn::default();
        missing_name
            .accept(tool(0, Some("id"), None, "{}"))
            .unwrap();
        missing_name.accept(Event::Done).unwrap();
        let err = missing_name.into_message().unwrap_err();
        assert!(err.contains("missing name"), "unexpected error: {err}");

        let mut non_object = Turn::default();
        non_object
            .accept(tool(0, Some("id"), Some("f"), "[1,2]"))
            .unwrap();
        non_object.accept(Event::Done).unwrap();
        let err = non_object.into_message().unwrap_err();
        assert!(err.contains("JSON object"), "unexpected error: {err}");

        let mut post_done = Turn::default();
        post_done.accept(Event::Done).unwrap();
        assert!(post_done.accept(Event::Text("late".into())).is_err());
        assert!(post_done.accept(Event::Done).is_err());
    }

    #[test]
    fn enforces_bounds() {
        let mut turn = Turn::default();
        assert!(
            turn.accept(tool(MAX_TOOL_INDEX, Some("x"), Some("f"), "{}"))
                .is_err()
        );

        let long_id = "a".repeat(MAX_ID_BYTES + 1);
        assert!(
            turn.accept(tool(0, Some(&long_id), Some("f"), "{}"))
                .is_err()
        );

        let long_name = "n".repeat(MAX_NAME_BYTES + 1);
        assert!(
            turn.accept(tool(0, Some("id"), Some(&long_name), "{}"))
                .is_err()
        );

        assert!(
            turn.accept(Event::Text("x".repeat(MAX_TEXT_BYTES + 1)))
                .is_err()
        );

        let huge_args = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_ARGUMENTS_BYTES));
        assert!(
            turn.accept(tool(0, Some("id"), Some("f"), &huge_args))
                .is_err()
        );

        turn.accept(tool(0, Some("id"), Some("f"), "{}")).unwrap();
        turn.accept(Event::Done).unwrap();
        assert!(turn.into_message().is_ok());

        let mut many = Turn::default();
        for i in 0..MAX_TOOL_CALLS {
            let id = format!("id_{i}");
            many.accept(tool(i, Some(&id), Some("f"), "")).unwrap();
        }
        let extra_id = "extra";
        assert!(
            many.accept(tool(MAX_TOOL_CALLS, Some(extra_id), Some("f"), ""))
                .is_err()
        );
    }
}
