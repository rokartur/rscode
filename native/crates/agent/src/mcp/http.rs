//! MCP Streamable HTTP: one bounded POST per JSON-RPC message, JSON or SSE replies.
use super::*;
use url::{Host, Url};

pub(super) fn endpoint(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let local = match url.host()? {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(s) => s == "localhost",
    };
    (url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && (url.scheme() == "https" || (local && url.scheme() == "http")))
        .then_some(url)
}

pub(super) fn valid_headers(headers: &BTreeMap<String, String>) -> bool {
    headers.iter().all(|(key, value)| {
        let k = key.to_ascii_lowercase();
        (k == "authorization" || k.starts_with("x-"))
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && value.bytes().all(|b| (32..127).contains(&b))
            && value.len() <= 8192
    })
}

pub(super) struct Remote {
    url: Url,
    headers: BTreeMap<String, String>,
    session: Option<String>,
    version: Option<String>,
}
impl Remote {
    pub(super) fn new(raw: &str, headers: BTreeMap<String, String>) -> Result<Self, String> {
        if !valid_headers(&headers) {
            return Err("Unsupported MCP header".into());
        }
        Ok(Self {
            url: endpoint(raw).ok_or("Invalid MCP endpoint")?,
            headers,
            session: None,
            version: None,
        })
    }
    pub(super) fn request(
        &mut self,
        id: u64,
        method: &str,
        params: &impl serde::Serialize,
        deadline: Instant,
    ) -> Result<Value, String> {
        if id == 2 {
            self.post(
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                None,
                deadline,
            )?;
        }
        let result = self.post(
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            Some(id),
            deadline,
        )?;
        if id == 1 {
            self.version = Some(
                result["protocolVersion"]
                    .as_str()
                    .ok_or(INVALID)?
                    .to_owned(),
            );
        }
        Ok(result)
    }
    fn post(&mut self, msg: &Value, id: Option<u64>, deadline: Instant) -> Result<Value, String> {
        let bytes = serde_json::to_vec(msg).map_err(|_| INVALID)?;
        if bytes.len() > FRAME {
            return Err("MCP request too large".into());
        }
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .ok_or("MCP request timed out")?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();
        let mut req = agent
            .post(self.url.as_str())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (key, value) in &self.headers {
            req = req.header(key.as_str(), value.as_str());
        }
        if let Some(session) = &self.session {
            req = req.header("Mcp-Session-Id", session.as_str());
        }
        if let Some(version) = &self.version {
            req = req.header("MCP-Protocol-Version", version.as_str());
        }
        let mut response = req
            .send(bytes.as_slice())
            .map_err(|_| "MCP HTTP request failed")?;
        if !response.status().is_success() {
            return Err(format!("MCP HTTP status {}", response.status().as_u16()));
        }
        let Some(id) = id else { return Ok(Value::Null) };
        if id == 1
            && let Some(header) = response.headers().get("mcp-session-id")
        {
            let token = header.to_str().map_err(|_| INVALID)?;
            if token.is_empty()
                || token.len() > 1024
                || !token.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(INVALID.into());
            }
            self.session = Some(token.to_owned());
        }
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let reader = response.body_mut().as_reader().take((FRAME + 1) as u64);
        decode(reader, &mime, id).map_err(String::from)
    }
}
fn decode(mut reader: impl Read, mime: &str, id: u64) -> Reply {
    let check = |v: Value| -> Reply {
        if v["jsonrpc"] != "2.0" || v["id"] != id {
            return Err(INVALID);
        }
        if v.get("error").is_some() {
            return Err("MCP request rejected");
        }
        v.get("result").cloned().ok_or(INVALID)
    };
    match mime {
        "application/json" => {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).map_err(|_| CLOSED)?;
            if bytes.len() > FRAME {
                return Err(INVALID);
            }
            check(serde_json::from_slice(&bytes).map_err(|_| INVALID)?)
        }
        "text/event-stream" => {
            let mut payload = String::new();
            for line in BufReader::new(reader).lines() {
                let line = line.map_err(|_| CLOSED)?;
                if let Some(data) = line.strip_prefix("data:") {
                    payload.push_str(data.trim_start());
                    payload.push('\n');
                }
                if line.is_empty() && !payload.is_empty() {
                    let v: Value = serde_json::from_str(&payload).map_err(|_| INVALID)?;
                    payload.clear();
                    if v.get("id").is_none() && v["method"].is_string() {
                        continue;
                    }
                    return check(v);
                }
            }
            Err(CLOSED)
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_tls_or_loopback() {
        for bad in [
            "http://example.org/mcp",
            "https://u:p@example.org",
            "file:///tmp/mcp",
            "http://localhost.example.org",
        ] {
            assert!(endpoint(bad).is_none());
        }
        assert!(endpoint("http://[::1]:4141/mcp").is_some());
        assert!(endpoint("https://example.org/mcp").is_some());
        assert!(!valid_headers(&BTreeMap::from([(
            "Host".into(),
            "other".into()
        )])));
        assert!(
            decode(
                br#"{"jsonrpc":"2.0","id":4,"result":{}}"#.as_slice(),
                "application/json",
                3
            )
            .is_err()
        );
    }
    #[test]
    fn local_streamable_round_trip() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (i, method) in [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call",
            ]
            .iter()
            .enumerate()
            {
                let (mut stream, _) = listener.accept().unwrap();
                let mut input = BufReader::new(&stream);
                let mut len = 0;
                let mut session = false;
                let mut version = false;
                for line in input.by_ref().lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap();
                    }
                    session |= line == "mcp-session-id: fixture";
                    version |= line == format!("mcp-protocol-version: {VERSION}");
                }
                assert_eq!((session, version), (i > 0, i > 0));
                let mut body = vec![0; len];
                input.read_exact(&mut body).unwrap();
                let msg: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(msg["method"], *method);
                let result = match i {
                    0 => json!({"protocolVersion":VERSION}),
                    1 => Value::Null,
                    2 => json!({"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}),
                    _ => json!({"content":[{"type":"text","text":"hello"}]}),
                };
                let reply = json!({"jsonrpc":"2.0","id":msg["id"],"result":result});
                let (status, mime, data) = match i {
                    1 => ("202 Accepted", "application/json", String::new()),
                    3 => (
                        "200 OK",
                        "text/event-stream",
                        format!(": comment\n\ndata: {reply}\n\n"),
                    ),
                    _ => ("200 OK", "application/json", reply.to_string()),
                };
                write!(stream,"HTTP/1.1 {status}\r\nMcp-Session-Id: fixture\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{data}",data.len()).unwrap();
            }
        });
        let config = json!({"mcpServers":{"test":{"url":url}}});
        let mut client = Client::start(
            definitions(config.to_string().as_bytes())
                .remove("test")
                .unwrap(),
            Path::new("."),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(client.tools()[0]["name"], "echo");
        assert!(client.call("echo", &json!({})).unwrap().contains("hello"));
        server.join().unwrap();
    }
}
