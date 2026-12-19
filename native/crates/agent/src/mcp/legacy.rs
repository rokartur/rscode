//! Legacy MCP HTTP+SSE: one persistent GET, separate POST acknowledgments.
use super::*;
use url::Url;

const TIMEOUT: &str = "MCP request timed out";

pub(super) struct Legacy {
    url: Url,
    headers: BTreeMap<String, String>,
    stream: Option<Stream>,
}

// Read only on demand. Dropping the sender releases an idle reader immediately;
// an in-flight read is also bounded independently of the caller's deadline.
struct Stream {
    post: Url,
    reads: SyncSender<Instant>,
    events: Receiver<Reply>,
}

impl Legacy {
    pub(super) fn new(raw: &str, headers: BTreeMap<String, String>) -> Result<Self, String> {
        if !http::valid_headers(&headers) {
            return Err("Unsupported MCP header".into());
        }
        Ok(Self {
            url: http::endpoint(raw).ok_or("Invalid MCP endpoint")?,
            headers,
            stream: None,
        })
    }

    pub(super) fn request(
        &mut self,
        id: u64,
        method: &str,
        params: &impl serde::Serialize,
        deadline: Instant,
    ) -> Result<Value, String> {
        if id == 1 {
            self.stream = Some(self.open(deadline)?);
        }
        let stream = self.stream.as_ref().ok_or(CLOSED)?;
        if id == 2 {
            self.post(
                &stream.post,
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                deadline,
            )?;
        }
        self.post(
            &stream.post,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            deadline,
        )?;
        stream.reads.try_send(deadline).map_err(|_| CLOSED)?;
        let reply = receive(&stream.events, deadline)?;
        if reply["jsonrpc"] != "2.0" || reply["id"] != id {
            return Err(INVALID.into());
        }
        if reply.get("error").is_some() {
            return Err("MCP request rejected".into());
        }
        reply.get("result").cloned().ok_or_else(|| INVALID.into())
    }

    fn open(&self, deadline: Instant) -> Result<Stream, String> {
        // A global timeout on GET would expire the session between tool calls.
        let timeout = remaining(deadline)?;
        let agent: ureq::Agent = agent_config()
            .timeout_resolve(Some(timeout))
            .timeout_connect(Some(timeout))
            .timeout_send_request(Some(timeout))
            .timeout_recv_response(Some(timeout))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .into();
        let mut get = agent
            .get(self.url.as_str())
            .header("Accept", "text/event-stream");
        for (key, value) in &self.headers {
            get = get.header(key.as_str(), value.as_str());
        }
        let (reads, pending) = mpsc::sync_channel::<Instant>(1);
        let (out, events) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("mcp-sse".into())
            .spawn(move || {
                let mut response = match get.call() {
                    Ok(r)
                        if r.status().is_success()
                            && r.headers()
                                .get("content-type")
                                .and_then(|v| v.to_str().ok())
                                .and_then(|v| v.split(';').next())
                                .is_some_and(|v| {
                                    v.trim().eq_ignore_ascii_case("text/event-stream")
                                }) =>
                    {
                        r
                    }
                    _ => {
                        let _ = out.send(Err("MCP SSE connection failed"));
                        return;
                    }
                };
                let mut reader = BufReader::new(response.body_mut().as_reader());
                let mut endpoint = true;
                for until in std::iter::once(deadline).chain(pending) {
                    let event = next_event(&mut reader, endpoint, until);
                    let failed = event.is_err();
                    if out.send(event).is_err() || failed {
                        break;
                    }
                    endpoint = false;
                }
            })
            .map_err(|_| "Cannot start MCP transport")?;
        let path = receive(&events, deadline)?;
        let post = post_url(&self.url, path.as_str().ok_or(INVALID)?)
            .ok_or("Invalid MCP POST endpoint")?;
        Ok(Stream {
            post,
            reads,
            events,
        })
    }

    fn post(&self, url: &Url, msg: &Value, deadline: Instant) -> Result<(), String> {
        let bytes = serde_json::to_vec(msg).map_err(|_| INVALID)?;
        if bytes.len() > FRAME {
            return Err("MCP request too large".into());
        }
        let agent: ureq::Agent = agent_config()
            .timeout_global(Some(remaining(deadline)?))
            .build()
            .into();
        let mut req = agent
            .post(url.as_str())
            .header("Content-Type", "application/json");
        for (key, value) in &self.headers {
            req = req.header(key.as_str(), value.as_str());
        }
        let response = req
            .send(bytes.as_slice())
            .map_err(|_| "MCP HTTP request failed")?;
        if !response.status().is_success() {
            return Err(format!("MCP HTTP status {}", response.status().as_u16()));
        }
        // The response body is not the RPC reply. Never drain it.
        Ok(())
    }
}

fn agent_config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
}

fn remaining(deadline: Instant) -> Result<Duration, &'static str> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(TIMEOUT)
}

fn receive(events: &Receiver<Reply>, deadline: Instant) -> Reply {
    events
        .recv_timeout(remaining(deadline)?)
        .map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => TIMEOUT,
            mpsc::RecvTimeoutError::Disconnected => CLOSED,
        })?
}

fn post_url(base: &Url, path: &str) -> Option<Url> {
    if path.trim().is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let post = http::endpoint(base.join(path).ok()?.as_str())?;
    (post.origin() == base.origin()).then_some(post)
}

fn next_event(reader: &mut impl BufRead, endpoint: bool, deadline: Instant) -> Reply {
    // Bound the entire wait, including comments, ignored events and notifications.
    let mut input = reader.take((FRAME + 1) as u64);
    let mut kind = String::new();
    let mut data = String::new();
    let mut line = String::new();
    loop {
        remaining(deadline)?;
        line.clear();
        if input.read_line(&mut line).map_err(|_| CLOSED)? == 0 {
            return Err(CLOSED);
        }
        if input.limit() == 0 {
            return Err(INVALID);
        }
        let field = line.trim_end_matches(['\r', '\n']);
        if !field.is_empty() {
            let (name, value) = field.split_once(':').unwrap_or((field, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match name {
                "event" => kind = value.to_owned(),
                "data" => {
                    data.push_str(value);
                    data.push('\n');
                }
                _ => {}
            }
            continue;
        }
        if data.pop().is_some() {
            match kind.as_str() {
                "endpoint" if endpoint => return Ok(Value::String(data)),
                "endpoint" => return Err(INVALID),
                "" | "message" if !endpoint => {
                    let msg: Value = serde_json::from_str(&data).map_err(|_| INVALID)?;
                    if msg.get("id").is_some()
                        || !msg["method"].is_string()
                        || msg["jsonrpc"] != "2.0"
                    {
                        return Ok(msg);
                    }
                }
                _ => {}
            }
        }
        kind.clear();
        data.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    fn accept(listener: &TcpListener, target: &str) -> (TcpStream, Value) {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut input = BufReader::new(&stream);
        let mut lines = input.by_ref().lines();
        assert_eq!(lines.next().unwrap().unwrap(), format!("{target} HTTP/1.1"));
        let mut length = 0;
        let mut auth = false;
        for line in lines {
            let line = line.unwrap().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            auth |= line == "authorization: bearer fixture";
            if let Some(n) = line.strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
        }
        assert!(auth);
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes).unwrap();
        let msg = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (stream, msg)
    }

    #[test]
    fn local_legacy_handshake_and_call() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/sse", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut sse, _) = accept(&listener, "GET /api/sse");
            write!(sse, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n: ping\r\n\r\nevent: endpoint\r\ndata: rpc?sid=42\r\n\r\n").unwrap();
            for (method, id, result) in [
                ("initialize", 1, json!({"protocolVersion":"2024-11-05"})),
                ("notifications/initialized", 0, Value::Null),
                ("tools/list", 2, json!({"tools":[]})),
                ("tools/call", 3, json!({"ok":true})),
            ] {
                let (mut post, msg) = accept(&listener, "POST /api/rpc?sid=42");
                assert_eq!(msg["method"], method);
                write!(
                    post,
                    "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                if id == 0 {
                    assert!(msg.get("id").is_none());
                    continue;
                }
                assert_eq!(msg["id"], id);
                write!(sse, "data: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\n\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\ndata: \"id\":{id},\"result\":{result}}}\n\n").unwrap();
            }
        });
        let mut client = Legacy::new(
            &url,
            BTreeMap::from([("Authorization".into(), "Bearer fixture".into())]),
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            client.request(1, "initialize", &json!({}), until).unwrap()["protocolVersion"],
            "2024-11-05"
        );
        assert_eq!(
            client.request(2, "tools/list", &json!({}), until).unwrap(),
            json!({"tools":[]})
        );
        assert_eq!(
            client.request(3, "tools/call", &json!({}), until).unwrap(),
            json!({"ok":true})
        );
        server.join().unwrap();
    }

    #[test]
    fn rejects_unsafe_post_targets_and_bounds_events() {
        let base = Url::parse("https://example.invalid/sse").unwrap();
        for bad in [
            "//other.invalid/rpc",
            "https://example.invalid:444/",
            "https://user@example.invalid/",
            "/rpc#fragment",
            "",
            "http://example.invalid/",
        ] {
            assert!(post_url(&base, bad).is_none());
        }
        assert!(post_url(&base, "https://example.invalid/rpc").is_some());
        let bytes = vec![b'x'; FRAME + 1];
        assert_eq!(
            next_event(
                &mut bytes.as_slice(),
                true,
                Instant::now() + Duration::from_secs(5)
            ),
            Err(INVALID)
        );
        assert_eq!(
            next_event(&mut bytes.as_slice(), true, Instant::now()),
            Err(TIMEOUT)
        );
    }
}
