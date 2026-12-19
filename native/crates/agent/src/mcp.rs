//! Blocking stdio and Streamable HTTP MCP. Only the user's explicit server definitions are trusted;
//! neither discovery nor error reporting exposes command lines or environment values.
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

const FRAME: usize = 1024 * 1024;
const OUTPUT: usize = 64 * 1024;
const VERSION: &str = "2025-06-18";
const INVALID: &str = "Invalid MCP response";
const CLOSED: &str = "MCP transport closed";

mod http;
mod legacy;
mod oauth;
mod tool_cache;

enum Transport {
    Http(http::Remote),
    Legacy(legacy::Legacy),
}

#[derive(Deserialize, serde::Serialize)]
struct Server {
    oauth: Option<oauth::Config>,
    #[serde(default)]
    command: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    disabled: bool,
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
}

fn definitions(data: &[u8]) -> BTreeMap<String, Server> {
    #[derive(Deserialize)]
    struct Config {
        #[serde(rename = "mcpServers")]
        servers: BTreeMap<String, Value>,
    }
    let Ok(config) = serde_json::from_slice::<Config>(data) else {
        return BTreeMap::new();
    };
    config
        .servers
        .into_iter()
        .filter_map(|(name, value)| {
            let server: Server = serde_json::from_value(value).ok()?;
            (!server.disabled
                && match server.url.as_deref() {
                    Some(url) => {
                        server.command.is_empty()
                            && matches!(
                                server.kind.as_deref(),
                                None | Some("http" | "streamable-http" | "sse")
                            )
                            && http::endpoint(url).is_some()
                            && http::valid_headers(&server.headers)
                            && server.oauth.as_ref().is_none_or(|config| {
                                config.valid()
                                    && !server
                                        .headers
                                        .keys()
                                        .any(|k| k.eq_ignore_ascii_case("authorization"))
                            })
                    }
                    None => {
                        server.oauth.is_none()
                            && matches!(server.kind.as_deref(), None | Some("stdio"))
                            && !server.command.trim().is_empty()
                    }
                }
                && !name.trim().is_empty()
                && !name.chars().any(char::is_control))
            .then_some((name, server))
        })
        .collect()
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    if !path.is_file() {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(FRAME as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= FRAME).then_some(data)
}

fn merge(into: &mut BTreeMap<String, Server>, from: BTreeMap<String, Server>) {
    for (name, server) in from {
        into.insert(name, server);
    }
}

/// User configs first (`.grok` then `.cursor`), then workspace (`.rscode` then `.vscode`).
/// Later files override earlier entries with the same server name.
fn configured(workspace: Option<&Path>) -> BTreeMap<String, Server> {
    let mut map = BTreeMap::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = Path::new(&home);
        if home.is_absolute() {
            for path in [home.join(".grok/mcp.json"), home.join(".cursor/mcp.json")] {
                if let Some(data) = read_file(&path) {
                    merge(&mut map, definitions(&data));
                }
            }
        }
    }
    if let Some(root) = workspace.filter(|p| p.is_dir()) {
        for path in [root.join(".rscode/mcp.json"), root.join(".vscode/mcp.json")] {
            if let Some(data) = read_file(&path) {
                merge(&mut map, definitions(&data));
            }
        }
    }
    map
}

/// Names only; listing does not start any processes.
pub fn servers() -> Vec<String> {
    servers_for(None)
}

pub fn servers_for(workspace: Option<&Path>) -> Vec<String> {
    configured(workspace).into_keys().collect()
}

pub(crate) struct Target {
    name: String,
    server: Server,
}
impl Target {
    // Hash before OAuth adds a per-connection bearer. Descriptions deliberately omit
    // command lines, path components and headers, so cannot identify a configuration.
    pub(crate) fn fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &self.server).expect("serializing an MCP definition");
        hash.finalize().into()
    }

    pub(crate) fn cached_tools(&self, root: &Path) -> Option<Vec<Value>> {
        tool_cache::get(&self.name, root, self.fingerprint())
    }

    pub(crate) fn description(&self) -> String {
        self.server
            .url
            .as_ref()
            .and_then(|s| http::endpoint(s))
            .map(|url| {
                let auth = self
                    .server
                    .oauth
                    .as_ref()
                    .map(|cfg| cfg.description())
                    .unwrap_or_default();
                format!("Connect to {}{auth}", url.origin().ascii_serialization())
            })
            .unwrap_or_else(|| "Start local stdio process".into())
    }
    pub(crate) fn connect(
        mut self,
        root: &Path,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Client, String> {
        let fingerprint = self.fingerprint();
        if let Some(config) = self.server.oauth.take() {
            let token = config.authorize(self.server.url.as_deref().ok_or(INVALID)?, cancel)?;
            self.server
                .headers
                .insert("Authorization".into(), format!("Bearer {token}"));
        }
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let client = Client::start(self.server, root, Duration::from_secs(15))?;
        tool_cache::store(&self.name, root, fingerprint, &client.tools);
        Ok(client)
    }
}
pub(crate) fn target(name: &str, workspace: Option<&Path>) -> Result<Target, String> {
    configured(workspace)
        .remove(name)
        .map(|server| Target {
            name: name.to_owned(),
            server,
        })
        .ok_or_else(|| "MCP server not configured".into())
}
pub fn connect(name: &str, root: &Path) -> Result<Client, String> {
    target(name, Some(root))?.connect(root, &std::sync::atomic::AtomicBool::new(false))
}

struct Exchange {
    bytes: Vec<u8>,
    id: u64,
}

type Reply = Result<Value, &'static str>;

pub struct Client {
    child: Option<Child>,
    remote: Option<Transport>,
    requests: SyncSender<Exchange>,
    replies: Receiver<Reply>,
    next_id: u64,
    tools: Vec<Value>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Client {
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Kill wrappers' descendants too, before reaping the group leader.
            #[cfg(unix)]
            let _ = Command::new("/bin/kill")
                .env_clear()
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn start(server: Server, root: &Path, timeout: Duration) -> Result<Self, String> {
        if let Some(url) = server.url {
            let (requests, _) = mpsc::sync_channel(1);
            let (_, replies) = mpsc::sync_channel(1);
            let mut client = Self {
                child: None,
                remote: Some(if server.kind.as_deref() == Some("sse") {
                    Transport::Legacy(legacy::Legacy::new(&url, server.headers)?)
                } else {
                    Transport::Http(http::Remote::new(&url, server.headers)?)
                }),
                requests,
                replies,
                next_id: 1,
                tools: Vec::new(),
            };
            client.discover(Instant::now() + timeout)?;
            return Ok(client);
        }
        let mut command = Command::new(server.command);
        command.current_dir(root).args(server.args).env_clear();
        for key in ["HOME", "PATH", "LANG", "SYSTEMROOT"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let child = command
            .envs(server.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot start MCP server")?;
        let (requests, incoming) = mpsc::sync_channel::<Exchange>(1);
        let (outgoing, replies) = mpsc::sync_channel(1);
        let mut client = Self {
            child: Some(child),
            remote: None,
            requests,
            replies,
            next_id: 1,
            tools: Vec::new(),
        };
        let process = client.child.as_mut().ok_or(CLOSED)?;
        let mut writer = process.stdin.take().ok_or(CLOSED)?;
        let mut reader = BufReader::new(process.stdout.take().ok_or(CLOSED)?);
        // Both writes and reads can block. Keep both off the deadline-owning thread.
        std::thread::Builder::new()
            .name("mcp-stdio".into())
            .spawn(move || {
                for request in incoming {
                    let reply = exchange(&mut reader, &mut writer, request);
                    if outgoing.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "Cannot start MCP transport")?;
        client.discover(Instant::now() + timeout)?;
        Ok(client)
    }

    fn discover(&mut self, deadline: Instant) -> Result<(), String> {
        let init = self.request(
            "initialize",
            &json!({"protocolVersion":VERSION,"capabilities":{},
            "clientInfo":{"name":"rscode-agent","version":env!("CARGO_PKG_VERSION")}}),
            deadline,
        )?;
        if !matches!(
            init["protocolVersion"].as_str(),
            Some(VERSION | "2024-11-05" | "2025-03-26" | "2025-11-25")
        ) {
            return Err("Unsupported MCP protocol version".into());
        }
        let mut params = json!({});
        let mut remaining = 2 * FRAME;
        for _ in 0..16 {
            let mut page = self.request("tools/list", &params, deadline)?;
            remaining = remaining
                .checked_sub(page.to_string().len())
                .ok_or("MCP catalog too large")?;
            let entries = page
                .get_mut("tools")
                .and_then(Value::as_array_mut)
                .ok_or(INVALID)?;
            if self.tools.len() + entries.len() > 512 {
                return Err("Too many MCP tools".into());
            }
            for tool in entries.drain(..) {
                let name = tool["name"].as_str().ok_or(INVALID)?;
                if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                    return Err(INVALID.into());
                }
                self.tools.push(tool);
            }
            match page.get("nextCursor") {
                None | Some(Value::Null) => return Ok(()),
                Some(Value::String(cursor)) => params = json!({"cursor":cursor}),
                _ => return Err(INVALID.into()),
            }
        }
        Err("Too many MCP catalog pages".into())
    }

    fn request(
        &mut self,
        method: &str,
        params: &impl serde::Serialize,
        deadline: Instant,
    ) -> Result<Value, String> {
        if let Some(remote) = &mut self.remote {
            let id = self.next_id;
            self.next_id += 1;
            return match remote {
                Transport::Http(client) => client.request(id, method, params, deadline),
                Transport::Legacy(client) => client.request(id, method, params, deadline),
            };
        }
        if self.child.is_none() {
            return Err(CLOSED.into());
        }
        let id = self.next_id;
        let mut bytes = Vec::new();
        if method == "tools/list" && id == 2 {
            bytes.extend_from_slice(
                b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            );
        }
        let mut frame = vec![0; FRAME];
        let mut dest = &mut frame[..];
        #[derive(serde::Serialize)]
        struct Request<'a, T> {
            jsonrpc: &'static str,
            id: u64,
            method: &'a str,
            params: T,
        }
        serde_json::to_writer(
            &mut dest,
            &Request {
                jsonrpc: "2.0",
                id,
                method,
                params,
            },
        )
        .map_err(|_| "MCP request too large")?;
        let used = FRAME - dest.len();
        bytes.extend_from_slice(&frame[..used]);
        bytes.push(b'\n');
        self.next_id += 1;
        self.requests
            .try_send(Exchange { bytes, id })
            .map_err(|_| CLOSED)?;
        match self
            .replies
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(reply) => reply.map_err(String::from),
            Err(error) => {
                self.stop();
                Err(match error {
                    mpsc::RecvTimeoutError::Timeout => "MCP request timed out",
                    mpsc::RecvTimeoutError::Disconnected => CLOSED,
                }
                .into())
            }
        }
    }

    pub fn tools(&self) -> Vec<Value> {
        self.tools.clone()
    }

    /// Returns text blocks, or JSON for structured results. Tool output is untrusted.
    pub fn call(&mut self, name: &str, arguments: &Value) -> Result<String, String> {
        if !self.tools.iter().any(|tool| tool["name"] == name) {
            return Err("Unknown MCP tool".into());
        }
        if !arguments.is_object() {
            return Err("MCP arguments must be an object".into());
        }
        #[derive(serde::Serialize)]
        struct Call<'a> {
            name: &'a str,
            arguments: &'a Value,
        }
        let result = self.request(
            "tools/call",
            &Call { name, arguments },
            Instant::now() + Duration::from_secs(30),
        )?;
        if result["isError"] == true {
            return Err("MCP tool reported an error".into());
        }
        let mut output = if let Some(data) = result.get("structuredContent") {
            data.to_string()
        } else {
            let content = result["content"].as_array().ok_or(INVALID)?;
            content
                .iter()
                .map(|block| match block["type"].as_str() {
                    Some("text") => block["text"].as_str().map(str::to_owned).ok_or(INVALID),
                    Some("image") => Ok(match block["text"].as_str() {
                        Some(data) => format!("[MCP image omitted, {} bytes]", data.len()),
                        None => "[non-text MCP content omitted]".into(),
                    }),
                    _ => Ok("[non-text MCP content omitted]".into()),
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("\n")
        };
        if output.len() > OUTPUT {
            let marker = "\n[truncated]";
            let mut end = OUTPUT - marker.len();
            while !output.is_char_boundary(end) {
                end -= 1;
            }
            output.truncate(end);
            output.push_str(marker);
        }
        Ok(output)
    }
}

fn exchange(reader: &mut impl BufRead, writer: &mut impl Write, request: Exchange) -> Reply {
    writer
        .write_all(&request.bytes)
        .and_then(|_| writer.flush())
        .map_err(|_| CLOSED)?;
    let mut line = Vec::new();
    for _ in 0..128 {
        line.clear();
        reader
            .by_ref()
            .take(FRAME as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| CLOSED)?;
        if line.len() > FRAME {
            return Err("MCP message too large");
        }
        if line.last() != Some(&b'\n') {
            return Err(CLOSED);
        }
        let mut msg: Value = serde_json::from_slice(&line).map_err(|_| INVALID)?;
        if msg["jsonrpc"] != "2.0" {
            return Err(INVALID);
        }
        if let Some(method) = msg["method"].as_str() {
            if let Some(id) = msg.get("id") {
                let response = if method == "ping" {
                    json!({"jsonrpc":"2.0","id":id,"result":{}})
                } else {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                };
                serde_json::to_writer(&mut *writer, &response).map_err(|_| CLOSED)?;
                writer
                    .write_all(b"\n")
                    .and_then(|_| writer.flush())
                    .map_err(|_| CLOSED)?;
            }
            continue;
        }
        if msg["id"].as_u64() != Some(request.id) {
            return Err(INVALID);
        }
        if msg.get("error").is_some() {
            return Err("MCP request failed");
        }
        if !msg["result"].is_object() {
            return Err(INVALID);
        }
        return Ok(msg["result"].take());
    }
    Err("Too many MCP messages")
}

#[cfg(test)]
mod tests;
