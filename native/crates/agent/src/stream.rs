//! Incremental SSE decoder for OpenAI Chat Completions streaming chunks.

use serde_json::Value;

const MAX_LINE: usize = 1 << 20;
const MAX_DATA: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Text(String),
    ToolDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    Done,
}

#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
    data: String,
    done: bool,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Event>, String> {
        if self.done {
            if !bytes.iter().all(|b| b.is_ascii_whitespace()) {
                return Err("unexpected data after [DONE]".into());
            }
            return Ok(Vec::new());
        }
        self.buf.extend_from_slice(bytes);
        let (mut events, mut start) = (Vec::new(), 0);
        while let Some(off) = self.buf[start..].iter().position(|&b| b == b'\n') {
            let end = start + off;
            if end - start > MAX_LINE {
                return Err("sse line exceeds buffer limit".into());
            }
            let line = std::str::from_utf8(&self.buf[start..end])
                .map_err(|e| format!("invalid utf-8 in stream: {e}"))?;
            let line = line.strip_suffix('\r').unwrap_or(line);
            process_line(&mut self.data, &mut self.done, line, &mut events)?;
            start = end + 1;
            if self.done {
                break;
            }
        }
        if start > 0 {
            self.buf.drain(..start);
        }
        if self.done {
            let trailing_ok = self.buf.iter().all(|b| b.is_ascii_whitespace());
            self.buf.clear();
            if !trailing_ok {
                return Err("unexpected data after [DONE]".into());
            }
            return Ok(events);
        }
        if self.buf.len() > MAX_LINE {
            return Err("sse line exceeds buffer limit".into());
        }
        Ok(events)
    }

    pub fn finish(&mut self) -> Result<Vec<Event>, String> {
        if self.done {
            Ok(Vec::new())
        } else {
            Err("truncated stream: missing [DONE]".into())
        }
    }
}

fn process_line(
    data: &mut String,
    done: &mut bool,
    line: &str,
    out: &mut Vec<Event>,
) -> Result<(), String> {
    if line.is_empty() {
        let payload = std::mem::take(data);
        if !payload.trim().is_empty() {
            dispatch(done, payload.trim(), out)?;
        }
    } else if let Some(rest) = line.strip_prefix("data:") {
        let value = rest.strip_prefix(' ').unwrap_or(rest);
        if value.trim() == "[DONE]" {
            data.clear();
            *done = true;
            out.push(Event::Done);
        } else {
            if data.len() + value.len() + 1 > MAX_DATA {
                return Err("sse event data exceeds buffer limit".into());
            }
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value);
        }
    }
    Ok(())
}

fn dispatch(done: &mut bool, payload: &str, out: &mut Vec<Event>) -> Result<(), String> {
    if payload == "[DONE]" {
        *done = true;
        out.push(Event::Done);
        return Ok(());
    }
    let value: Value =
        serde_json::from_str(payload).map_err(|e| format!("invalid json in sse data: {e}"))?;
    if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown api error");
        return Err(format!("stream error: {msg}"));
    }
    let Some(choices) = value.get("choices").and_then(Value::as_array) else {
        return Ok(());
    };
    for choice in choices {
        let Some(delta) = choice.get("delta") else {
            continue;
        };
        if let Some(text) = delta
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(Event::Text(text.to_string()));
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let f = call.get("function");
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let name = f
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let arguments = f
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                out.push(Event::ToolDelta {
                    index,
                    id,
                    name,
                    arguments,
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> Result<Vec<Event>, String> {
        let mut d = Decoder::default();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(d.push(c)?);
        }
        out.extend(d.finish()?);
        Ok(out)
    }

    #[test]
    fn text_multiline_crlf_and_split_utf8() {
        let raw = "data: {\"choices\":[{\"delta\":\r\ndata: {\"content\":\"héllo 🌍\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n";
        let chunks: Vec<&[u8]> = raw.as_bytes().chunks(1).collect();
        assert_eq!(
            run(&chunks).unwrap(),
            vec![Event::Text("héllo 🌍".into()), Event::Done]
        );
    }

    #[test]
    fn tool_call_deltas_by_index() {
        let a = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"get\",\"arguments\":\"{\\\"a\\\":\"}}]}}]}\n\n";
        let b = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]}}]}\n\n";
        let c = "data: [DONE]\n\n";
        let ev = run(&[a.as_bytes(), b.as_bytes(), c.as_bytes()]).unwrap();
        assert_eq!(
            ev,
            vec![
                Event::ToolDelta {
                    index: 0,
                    id: Some("call_1".into()),
                    name: Some("get".into()),
                    arguments: "{\"a\":".into()
                },
                Event::ToolDelta {
                    index: 0,
                    id: None,
                    name: None,
                    arguments: "1}".into()
                },
                Event::Done,
            ]
        );
    }

    #[test]
    fn error_truncation_and_done_once() {
        let err = run(&[b"data: {\"error\":{\"message\":\"rate limited\"}}\n\n"]).unwrap_err();
        assert!(err.contains("rate limited"), "{err}");
        let mut d = Decoder::default();
        assert_eq!(
            d.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n")
                .unwrap(),
            vec![Event::Text("hi".into())]
        );
        assert!(d.finish().is_err());
        let mut d = Decoder::default();
        assert_eq!(d.push(b"data: [DONE]\n\n").unwrap(), vec![Event::Done]);
        assert!(d.finish().unwrap().is_empty());
        assert!(d.push(b"data: [DONE]\n\n").is_err());
    }
}
