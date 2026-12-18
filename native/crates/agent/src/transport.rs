//! Blocking streaming transport for OpenAI-compatible chat completions.
//!
//! [`chat`] performs network I/O and must be called off the UI thread.
//! Transport failures are reported generically so credentials and request
//! headers are never reflected in error strings.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::stream::{Decoder, Event};
use crate::turn::Turn;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const RECV_RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const RECV_BODY_TIMEOUT: Duration = Duration::from_secs(60);
const GLOBAL_TIMEOUT: Duration = Duration::from_secs(600);

/// POSTs `provider.request(messages, tools)` to `provider.chat_url()` and
/// streams the SSE response into a single assistant message.
///
/// This is a blocking function; run it off the UI thread. Text fragments are
/// forwarded to `on_text` as they arrive. Cancellation is checked before the
/// request and before and after every stream read.
pub fn chat(
    provider: &crate::provider::Provider,
    messages: &[serde_json::Value],
    tools: &[serde_json::Value],
    bearer: Option<&str>,
    cancel: &std::sync::atomic::AtomicBool,
    mut on_text: impl FnMut(&str),
) -> Result<serde_json::Value, String> {
    check_cancel(cancel)?;

    let authorization = match bearer {
        Some(token) if !token.is_empty() => {
            if token.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return Err("invalid bearer token".into());
            }
            Some(format!("Bearer {token}"))
        }
        _ => None,
    };

    let body = provider.request(messages, tools);
    let payload =
        serde_json::to_vec(&body).map_err(|_| "failed to encode request body".to_string())?;

    check_cancel(cancel)?;

    let config = ureq::Agent::config_builder()
        .timeout_global(Some(GLOBAL_TIMEOUT))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_send_request(Some(SEND_REQUEST_TIMEOUT))
        .timeout_recv_response(Some(RECV_RESPONSE_TIMEOUT))
        .timeout_recv_body(Some(RECV_BODY_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let agent: ureq::Agent = config.into();

    let url = provider.chat_url();
    let mut request = agent
        .post(url.as_str())
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream");
    if let Some(authorization) = authorization.as_deref() {
        request = request.header("Authorization", authorization);
    }

    check_cancel(cancel)?;
    let mut response = request
        .send(payload.as_slice())
        .map_err(|_| "request failed".to_string())?;
    check_cancel(cancel)?;

    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(format!("http status {status}"));
    }

    let mut reader = response.body_mut().as_reader();
    let mut decoder = Decoder::default();
    let mut turn = Turn::default();
    let mut buf = [0u8; 8192];

    'stream: loop {
        check_cancel(cancel)?;
        let read = reader
            .read(&mut buf)
            .map_err(|_| "failed to read response stream".to_string())?;
        check_cancel(cancel)?;
        if read == 0 {
            break;
        }

        for event in decoder.push(&buf[..read])? {
            check_cancel(cancel)?;
            match event {
                Event::Text(text) => {
                    turn.accept(Event::Text(text.clone()))?;
                    on_text(&text);
                }
                Event::Done => {
                    turn.accept(Event::Done)?;
                    break 'stream;
                }
                Event::ToolDelta { .. } => turn.accept(event)?,
            }
        }
    }

    check_cancel(cancel)?;
    decoder.finish()?;
    turn.into_message()
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("request cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::thread;

    fn test_provider(addr: SocketAddr) -> crate::provider::Provider {
        crate::provider::Provider::new(&format!("http://{addr}"), "test-model").unwrap()
    }

    fn read_request(stream: &mut TcpStream) -> (String, String) {
        let mut raw = Vec::new();
        let mut buf = [0u8; 1024];
        let header_end = loop {
            let n = stream.read(&mut buf).expect("read request headers");
            assert!(n > 0, "connection closed before headers");
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8(raw[..header_end].to_vec()).unwrap();
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while raw.len() < header_end + content_length {
            let n = stream.read(&mut buf).expect("read request body");
            assert!(n > 0, "connection closed before body");
            raw.extend_from_slice(&buf[..n]);
        }
        let body =
            String::from_utf8(raw[header_end..header_end + content_length].to_vec()).unwrap();
        (head, body)
    }

    fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    fn write_sse_head(stream: &mut TcpStream, status_line: &str) {
        let head = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.flush().unwrap();
    }

    fn sse(value: &Value) -> String {
        format!("data: {value}\n\n")
    }

    fn bind() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    }

    #[test]
    fn streams_text_and_tool_calls_live() {
        let (listener, addr) = bind();
        let (tx, rx) = mpsc::channel::<()>();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_nodelay(true).unwrap();
            let (head, body) = read_request(&mut stream);

            assert_eq!(
                head.lines().next().unwrap(),
                "POST /v1/chat/completions HTTP/1.1"
            );
            assert_eq!(
                header_value(&head, "authorization"),
                Some("Bearer test-token-123")
            );
            assert!(
                header_value(&head, "content-type")
                    .unwrap()
                    .starts_with("application/json")
            );
            let request: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(request["model"], "test-model");
            assert_eq!(request["stream"], true);
            assert_eq!(request["messages"][0]["content"], "hello");
            assert_eq!(request["tools"][0]["function"]["name"], "ping");

            write_sse_head(&mut stream, "200 OK");
            stream
                .write_all(sse(&json!({"choices":[{"delta":{"content":"Hel"}}]})).as_bytes())
                .unwrap();
            stream.flush().unwrap();

            rx.recv_timeout(Duration::from_secs(5))
                .expect("first text chunk should be delivered before the stream ends");

            stream
                .write_all(sse(&json!({"choices":[{"delta":{"content":"lo"}}]})).as_bytes())
                .unwrap();
            stream
                .write_all(
                    sse(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"ping","arguments":"{\"x\":"}}]}}]}))
                        .as_bytes(),
                )
                .unwrap();
            stream
                .write_all(
                    sse(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}))
                        .as_bytes(),
                )
                .unwrap();
            stream.write_all(b"data: [DONE]\n\n").unwrap();
            stream.flush().unwrap();
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hello"})];
        let tools = vec![json!({
            "type": "function",
            "function": {"name": "ping", "parameters": {"type": "object"}}
        })];
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();

        let message = chat(
            &provider,
            &messages,
            &tools,
            Some("test-token-123"),
            &cancel,
            |piece| {
                seen.push(piece.to_string());
                if seen.len() == 1 {
                    let _ = tx.send(());
                }
            },
        )
        .unwrap();

        server.join().unwrap();
        assert_eq!(seen, vec!["Hel", "lo"]);
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["content"], "Hello");
        let calls = message["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["id"], "call_1");
        assert_eq!(calls[0]["function"]["name"], "ping");
        assert_eq!(calls[0]["function"]["arguments"], "{\"x\":1}");
    }

    #[test]
    fn omits_authorization_and_tools_when_empty() {
        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (head, body) = read_request(&mut stream);
            assert!(header_value(&head, "authorization").is_none());
            let request: Value = serde_json::from_str(&body).unwrap();
            assert!(request.get("tools").is_none());

            write_sse_head(&mut stream, "200 OK");
            stream
                .write_all(sse(&json!({"choices":[{"delta":{"content":"ok"}}]})).as_bytes())
                .unwrap();
            stream.write_all(b"data: [DONE]\n\n").unwrap();
            stream.flush().unwrap();
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let mut seen = String::new();
        let message = chat(&provider, &messages, &[], None, &cancel, |piece| {
            seen.push_str(piece);
        })
        .unwrap();

        server.join().unwrap();
        assert_eq!(seen, "ok");
        assert_eq!(message["content"], "ok");
    }

    #[test]
    fn status_error_is_generic_and_hides_credentials() {
        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (head, _) = read_request(&mut stream);
            assert_eq!(
                header_value(&head, "authorization"),
                Some("Bearer super-secret-token")
            );
            let response = "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nX-Echo: Bearer super-secret-token\r\nConnection: close\r\n\r\n{\"error\":{\"message\":\"bad key super-secret-token\"}}";
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let err = chat(
            &provider,
            &messages,
            &[],
            Some("super-secret-token"),
            &cancel,
            |_| panic!("on_text must not run for an error response"),
        )
        .unwrap_err();

        server.join().unwrap();
        assert_eq!(err, "http status 401");
        assert!(!err.contains("super-secret-token"));
        assert!(!err.contains("Authorization"));
        assert!(!err.contains("Bearer"));
    }

    #[test]
    fn transport_error_is_generic_and_hides_credentials() {
        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (head, _) = read_request(&mut stream);
            assert_eq!(
                header_value(&head, "authorization"),
                Some("Bearer sk-secret-value")
            );
            drop(stream);
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let err = chat(
            &provider,
            &messages,
            &[],
            Some("sk-secret-value"),
            &cancel,
            |_| {},
        )
        .unwrap_err();

        server.join().unwrap();
        assert_eq!(err, "request failed");
        assert!(!err.contains("sk-secret-value"));
        assert!(!err.contains("Authorization"));
        assert!(!err.contains("Bearer"));
    }

    #[test]
    fn cancels_before_request() {
        let (listener, addr) = bind();
        listener.set_nonblocking(true).unwrap();
        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(true);
        let mut called = false;

        let err = chat(&provider, &messages, &[], Some("tok"), &cancel, |_| {
            called = true;
        })
        .unwrap_err();

        assert!(err.contains("cancel"), "{err}");
        assert!(!called);
        match listener.accept() {
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            Ok(_) => panic!("request was sent despite cancellation"),
        }
    }

    #[test]
    fn rejects_header_injection_without_connecting() {
        let (listener, addr) = bind();
        listener.set_nonblocking(true).unwrap();
        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let mut called = false;

        let err = chat(
            &provider,
            &messages,
            &[],
            Some("fake-secret-314\r\nInjected: yes"),
            &cancel,
            |_| called = true,
        )
        .unwrap_err();

        assert!(!err.contains("fake-secret-314"), "{err}");
        assert!(!err.contains("Injected"), "{err}");
        assert!(!called);
        match listener.accept() {
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            Ok(_) => panic!("request was sent with an invalid bearer token"),
        }
    }

    #[test]
    fn cancels_after_first_chunk() {
        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_nodelay(true).unwrap();
            let (_, _) = read_request(&mut stream);
            write_sse_head(&mut stream, "200 OK");
            stream
                .write_all(sse(&json!({"choices":[{"delta":{"content":"one"}}]})).as_bytes())
                .unwrap();
            stream.flush().unwrap();

            // Wait for the client to drop the connection after cancellation.
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut byte = [0u8; 1];
            let _ = stream.read(&mut byte);
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let err = chat(&provider, &messages, &[], None, &cancel, |piece| {
            seen.push(piece.to_string());
            cancel.store(true, Ordering::Relaxed);
        })
        .unwrap_err();

        server.join().unwrap();
        assert!(err.contains("cancel"), "{err}");
        assert_eq!(seen, vec!["one"]);
    }

    #[test]
    fn truncated_stream_is_rejected() {
        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (_, _) = read_request(&mut stream);
            write_sse_head(&mut stream, "200 OK");
            stream
                .write_all(sse(&json!({"choices":[{"delta":{"content":"partial"}}]})).as_bytes())
                .unwrap();
            stream.flush().unwrap();
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let err = chat(&provider, &messages, &[], None, &cancel, |piece| {
            seen.push(piece.to_string());
        })
        .unwrap_err();

        server.join().unwrap();
        assert_eq!(seen, vec!["partial"]);
        assert!(err.contains("truncated"), "{err}");
    }

    #[test]
    fn does_not_follow_redirects() {
        let (target_listener, target_addr) = bind();
        target_listener.set_nonblocking(true).unwrap();

        let (listener, addr) = bind();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (_, _) = read_request(&mut stream);
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let provider = test_provider(addr);
        let messages = vec![json!({"role": "user", "content": "hi"})];
        let cancel = AtomicBool::new(false);
        let err = chat(
            &provider,
            &messages,
            &[],
            Some("redirect-secret"),
            &cancel,
            |_| {},
        )
        .unwrap_err();

        server.join().unwrap();
        assert!(!err.contains("redirect-secret"), "{err}");
        match target_listener.accept() {
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            Ok(_) => panic!("redirect was followed"),
        }
    }
}
