//! OpenCode integration model and Agent Client Protocol (ACP) v1 JSON-RPC stdio client.
//!
//! Port addition (port/notes.md, "OpenCode integration"): spawns `opencode acp` on a background thread
//! and exchanges newline-delimited JSON-RPC messages over stdin/stdout without blocking the GPUI main thread.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};

/// A file or editor selection reference attached to an OpenCode prompt (`@path#Lstart-end`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextChip {
    pub path: String,
    pub uri: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub text: Option<String>,
}

impl ContextChip {
    pub fn label(&self) -> String {
        format_file_reference(&self.path, self.start_line, self.end_line)
    }
}

/// Formats a workspace-relative path and optional 1-based line range as `@path#Lstart-end`.
pub fn format_file_reference(path: &str, start_line: Option<usize>, end_line: Option<usize>) -> String {
    match (start_line, end_line) {
        (Some(start), Some(end)) if end > start => format!("@{path}#L{start}-{end}"),
        (Some(start), _) => format!("@{path}#L{start}"),
        (None, _) => format!("@{path}"),
    }
}

/// Builds ACP `session/prompt` content blocks from user text and attached context chips.
pub fn build_prompt_blocks(text: &str, chips: &[ContextChip]) -> Vec<Value> {
    let mut blocks = Vec::with_capacity(chips.len() * 2 + 1);
    for chip in chips {
        let label = chip.label();
        if let Some(snippet) = &chip.text {
            blocks.push(json!({
                "type": "text",
                "text": format!("Context reference: {label}"),
                "annotations": { "audience": ["assistant"] }
            }));
            blocks.push(json!({
                "type": "resource",
                "resource": {
                    "uri": chip.uri,
                    "text": snippet,
                }
            }));
        } else {
            blocks.push(json!({
                "type": "resource_link",
                "uri": chip.uri,
                "name": label,
            }));
        }
    }
    if !text.is_empty() || blocks.is_empty() {
        blocks.push(json!({
            "type": "text",
            "text": text,
        }));
    }
    blocks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    Thought,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenCodeMessage {
    pub role: MessageRole,
    pub text: String,
    pub chips: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenCodeToolCall {
    pub id: String,
    pub title: String,
    pub kind: Option<String>,
    pub status: String,
    pub output: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOption {
    pub option_id: String,
    pub kind: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingPermission {
    pub request_id: Value,
    pub tool_call_id: String,
    pub title: String,
    pub options: Vec<PermissionOption>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableCommand {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigValue {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigOption {
    pub id: String,
    pub category: String,
    pub current_value: String,
    pub values: Vec<ConfigValue>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageInfo {
    pub used: u64,
    pub size: u64,
    pub cost_usd: Option<f64>,
}

/// Pure UI/session state for the OpenCode integration.
#[derive(Default)]
pub struct OpenCodeModel {
    pub state: ConnectionState,
    pub status_detail: Option<String>,
    pub session_id: Option<String>,
    pub session_title: Option<String>,
    pub streaming: bool,
    pub messages: Vec<OpenCodeMessage>,
    pub tool_calls: Vec<OpenCodeToolCall>,
    pub pending_permissions: Vec<PendingPermission>,
    pub chips: Vec<ContextChip>,
    pub available_commands: Vec<AvailableCommand>,
    pub config_options: Vec<ConfigOption>,
    pub usage: Option<UsageInfo>,
    pub retry_status: Option<String>,
    pub last_stderr: Vec<String>,
}

impl Default for ConnectionState {
    fn default() -> Self {
        Self::Disconnected
    }
}

impl OpenCodeModel {
    pub fn add_chip(&mut self, chip: ContextChip) {
        if let Some(existing) = self.chips.iter_mut().find(|existing| existing.uri == chip.uri && existing.start_line == chip.start_line && existing.end_line == chip.end_line) {
            existing.text = chip.text;
            return;
        }
        self.chips.push(chip);
    }

    pub fn remove_chip(&mut self, index: usize) {
        if index < self.chips.len() {
            self.chips.remove(index);
        }
    }

    pub fn clear_conversation(&mut self) {
        self.messages.clear();
        self.tool_calls.clear();
        self.pending_permissions.clear();
        self.usage = None;
        self.retry_status = None;
        self.streaming = false;
    }

    pub fn push_user_message(&mut self, text: String, chips: Vec<String>) {
        self.messages.push(OpenCodeMessage { role: MessageRole::User, text, chips });
        self.streaming = true;
    }

    pub fn append_chunk(&mut self, role: MessageRole, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        if let Some(last) = self.messages.last_mut()
            && last.role == role
            && last.chips.is_empty()
        {
            last.text.push_str(chunk);
            return;
        }
        self.messages.push(OpenCodeMessage {
            role,
            text: chunk.to_owned(),
            chips: Vec::new(),
        });
    }

    pub fn upsert_tool_call(&mut self, id: String, title: Option<String>, kind: Option<String>, status: Option<String>, output: Option<String>) {
        if let Some(existing) = self.tool_calls.iter_mut().find(|call| call.id == id) {
            if let Some(title) = title {
                existing.title = title;
            }
            if let Some(kind) = kind {
                existing.kind = Some(kind);
            }
            if let Some(status) = status {
                existing.status = status;
            }
            if let Some(output) = output {
                existing.output = Some(output);
            }
            return;
        }
        self.tool_calls.push(OpenCodeToolCall {
            id,
            title: title.unwrap_or_else(|| "Tool call".to_owned()),
            kind,
            status: status.unwrap_or_else(|| "pending".to_owned()),
            output,
        });
    }

    pub fn current_model_label(&self) -> Option<&str> {
        let model = self.config_options.iter().find(|opt| opt.id == "model" || opt.category == "model")?;
        model
            .values
            .iter()
            .find(|val| val.value == model.current_value)
            .map(|val| val.label.as_str())
            .or(Some(model.current_value.as_str()))
    }
}

/// Events emitted by the background ACP process reader/writer to the workbench.
#[derive(Debug)]
pub enum OpenCodeEvent {
    Initialized,
    SessionReady {
        session_id: String,
        config_options: Vec<ConfigOption>,
    },
    Update(SessionUpdate),
    PermissionRequest(PendingPermission),
    PromptFinished {
        stop_reason: String,
        error: Option<String>,
    },
    RpcError {
        message: String,
        auth_required: bool,
    },
    StderrLine(String),
    Exited {
        code: Option<i32>,
        error: Option<String>,
    },
}

#[derive(Debug, PartialEq)]
pub enum SessionUpdate {
    AgentMessageChunk(String),
    AgentThoughtChunk(String),
    UserMessageChunk(String),
    ToolCall {
        id: String,
        title: Option<String>,
        kind: Option<String>,
        status: Option<String>,
        output: Option<String>,
    },
    AvailableCommands(Vec<AvailableCommand>),
    ConfigOptions(Vec<ConfigOption>),
    SessionTitle(String),
    RetryStatus(Option<String>),
    Usage(UsageInfo),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingRequestKind {
    Initialize,
    NewSession,
    Prompt,
    Other,
}

#[derive(Debug, PartialEq)]
pub enum AcpIncoming {
    Response { id: u64, result: Option<Value>, error: Option<Value> },
    SessionUpdate(SessionUpdate),
    PermissionRequest(PendingPermission),
    Ignored,
}

/// Parses a single newline-delimited JSON-RPC message from `opencode acp`.
pub fn parse_acp_line(line: &str) -> Option<AcpIncoming> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let method = value.get("method").and_then(Value::as_str);
    let id = value.get("id");

    match (method, id) {
        // Incoming request from agent -> client (e.g. session/request_permission)
        (Some("session/request_permission"), Some(req_id)) => {
            let params = value.get("params")?;
            let tool_call = params.get("toolCall");
            let tool_call_id = tool_call.and_then(|tc| tc.get("toolCallId")).and_then(Value::as_str).unwrap_or_default().to_owned();
            let title = tool_call.and_then(|tc| tc.get("title")).and_then(Value::as_str).unwrap_or("Permission requested").to_owned();
            let options = params
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|opt| {
                            Some(PermissionOption {
                                option_id: opt.get("optionId")?.as_str()?.to_owned(),
                                kind: opt.get("kind").and_then(Value::as_str).unwrap_or("allow_once").to_owned(),
                                name: opt.get("name").and_then(Value::as_str).unwrap_or("Allow").to_owned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(AcpIncoming::PermissionRequest(PendingPermission {
                request_id: req_id.clone(),
                tool_call_id,
                title,
                options,
            }))
        }
        // Notification from agent -> client
        (Some("session/update"), None) => {
            let update = value.get("params")?.get("update")?;
            parse_session_update(update).map(AcpIncoming::SessionUpdate)
        }
        (Some(_), Some(_)) => Some(AcpIncoming::Ignored),
        (Some(_), None) => Some(AcpIncoming::Ignored),
        // Response to our request
        (None, Some(req_id)) => {
            let id_num = req_id.as_u64()?;
            Some(AcpIncoming::Response {
                id: id_num,
                result: value.get("result").cloned(),
                error: value.get("error").cloned(),
            })
        }
        (None, None) => None,
    }
}

fn parse_session_update(update: &Value) -> Option<SessionUpdate> {
    let kind = update.get("sessionUpdate").and_then(Value::as_str)?;
    match kind {
        "agent_message_chunk" => {
            let text = extract_chunk_text(update)?;
            Some(SessionUpdate::AgentMessageChunk(text))
        }
        "agent_thought_chunk" => {
            let text = extract_chunk_text(update)?;
            Some(SessionUpdate::AgentThoughtChunk(text))
        }
        "user_message_chunk" => {
            let text = extract_chunk_text(update)?;
            Some(SessionUpdate::UserMessageChunk(text))
        }
        "tool_call" | "tool_call_update" => {
            let id = update.get("toolCallId").and_then(Value::as_str)?.to_owned();
            let title = update.get("title").and_then(Value::as_str).map(str::to_owned);
            let tool_kind = update.get("kind").and_then(Value::as_str).map(str::to_owned);
            let status = update.get("status").and_then(Value::as_str).map(str::to_owned);
            let output = extract_tool_output(update);
            Some(SessionUpdate::ToolCall { id, title, kind: tool_kind, status, output })
        }
        "available_commands_update" => {
            let commands = update
                .get("availableCommands")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            Some(AvailableCommand {
                                name: item.get("name")?.as_str()?.to_owned(),
                                description: item.get("description").and_then(Value::as_str).unwrap_or_default().to_owned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(SessionUpdate::AvailableCommands(commands))
        }
        "config_option_update" => {
            let options = parse_config_options(update.get("configOptions"));
            Some(SessionUpdate::ConfigOptions(options))
        }
        "session_info_update" => {
            if let Some(title) = update.get("title").and_then(Value::as_str) {
                return Some(SessionUpdate::SessionTitle(title.to_owned()));
            }
            if let Some(retry) = update.get("_meta").and_then(|m| m.get("opencode/retry")) {
                if retry.is_null() {
                    return Some(SessionUpdate::RetryStatus(None));
                }
                let attempt = retry.get("attempt").and_then(Value::as_u64).unwrap_or(1);
                let msg = retry.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("Retrying");
                return Some(SessionUpdate::RetryStatus(Some(format!("Retry #{attempt}: {msg}"))));
            }
            None
        }
        "usage_update" => {
            let used = update.get("used").and_then(Value::as_u64).unwrap_or(0);
            let size = update.get("size").and_then(Value::as_u64).unwrap_or(0);
            let cost_usd = update.get("cost").and_then(|c| c.get("amount")).and_then(Value::as_f64);
            Some(SessionUpdate::Usage(UsageInfo { used, size, cost_usd }))
        }
        _ => None,
    }
}

fn extract_chunk_text(update: &Value) -> Option<String> {
    if let Some(text) = update.get("content").and_then(|c| c.get("text")).and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        let mut combined = String::new();
        for item in arr {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                combined.push_str(text);
            }
        }
        if !combined.is_empty() {
            return Some(combined);
        }
    }
    None
}

fn extract_tool_output(update: &Value) -> Option<String> {
    if let Some(raw) = update.get("rawOutput").and_then(Value::as_str) {
        return Some(raw.to_owned());
    }
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        let mut combined = String::new();
        for item in arr {
            if let Some(text) = item.get("content").and_then(|c| c.get("text")).and_then(Value::as_str).or_else(|| item.get("text").and_then(Value::as_str)) {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(text);
            }
        }
        if !combined.is_empty() {
            return Some(combined);
        }
    }
    None
}

fn parse_config_options(value: Option<&Value>) -> Vec<ConfigOption> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|opt| {
            let id = opt.get("id")?.as_str()?.to_owned();
            let category = opt.get("category").and_then(Value::as_str).unwrap_or(&id).to_owned();
            let current_value = opt.get("currentValue").and_then(Value::as_str).unwrap_or_default().to_owned();
            let values = opt
                .get("options")
                .and_then(Value::as_array)
                .map(|vals| {
                    vals.iter()
                        .filter_map(|val| {
                            Some(ConfigValue {
                                value: val.get("value")?.as_str()?.to_owned(),
                                label: val.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ConfigOption { id, category, current_value, values })
        })
        .collect()
}

/// Live handle to a spawned `opencode acp` child process.
pub struct OpenCodeClient {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pending: Arc<Mutex<HashMap<u64, PendingRequestKind>>>,
    next_id: Mutex<u64>,
    child: Mutex<Option<Child>>,
}

impl OpenCodeClient {
    pub fn spawn(command: &str, extra_args: &[String], cwd: &Path, events: UnboundedSender<OpenCodeEvent>) -> Result<Self, String> {
        let mut cmd = Command::new(command);
        cmd.args(extra_args);
        cmd.arg("acp");
        cmd.current_dir(cwd);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| format!("Failed to start `{command} acp`: {err}"))?;
        let stdin = child.stdin.take().ok_or_else(|| "Missing stdin on opencode acp process".to_owned())?;
        let stdout = child.stdout.take().ok_or_else(|| "Missing stdout on opencode acp process".to_owned())?;
        let stderr = child.stderr.take();

        let pending = Arc::new(Mutex::new(HashMap::new()));
        let stdin = Arc::new(Mutex::new(Some(stdin)));

        if let Some(stderr) = stderr {
            let err_events = events.clone();
            let _ = std::thread::Builder::new().name("opencode-stderr".into()).spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let _ = err_events.unbounded_send(OpenCodeEvent::StderrLine(line));
                }
            });
        }

        let out_pending = Arc::clone(&pending);
        let out_events = events.clone();
        let _ = std::thread::Builder::new().name("opencode-stdout".into()).spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                match parse_acp_line(&line) {
                    Some(AcpIncoming::SessionUpdate(update)) => {
                        let _ = out_events.unbounded_send(OpenCodeEvent::Update(update));
                    }
                    Some(AcpIncoming::PermissionRequest(req)) => {
                        let _ = out_events.unbounded_send(OpenCodeEvent::PermissionRequest(req));
                    }
                    Some(AcpIncoming::Response { id, result, error }) => {
                        let kind = out_pending.lock().ok().and_then(|mut map| map.remove(&id)).unwrap_or(PendingRequestKind::Other);
                        if let Some(err) = error {
                            let message = err.get("message").and_then(Value::as_str).unwrap_or("OpenCode RPC error").to_owned();
                            let code = err.get("code").and_then(Value::as_i64);
                            let auth_required = code == Some(-32000) || message.to_ascii_lowercase().contains("auth");
                            match kind {
                                PendingRequestKind::Prompt => {
                                    let _ = out_events.unbounded_send(OpenCodeEvent::PromptFinished {
                                        stop_reason: "error".to_owned(),
                                        error: Some(message),
                                    });
                                }
                                _ => {
                                    let _ = out_events.unbounded_send(OpenCodeEvent::RpcError { message, auth_required });
                                }
                            }
                            continue;
                        }
                        if let Some(res) = result {
                            match kind {
                                PendingRequestKind::Initialize => {
                                    let _ = out_events.unbounded_send(OpenCodeEvent::Initialized);
                                }
                                PendingRequestKind::NewSession => {
                                    let session_id = res.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
                                    let config_options = parse_config_options(res.get("configOptions"));
                                    let _ = out_events.unbounded_send(OpenCodeEvent::SessionReady { session_id, config_options });
                                }
                                PendingRequestKind::Prompt => {
                                    let stop_reason = res.get("stopReason").and_then(Value::as_str).unwrap_or("end_turn").to_owned();
                                    let _ = out_events.unbounded_send(OpenCodeEvent::PromptFinished { stop_reason, error: None });
                                }
                                PendingRequestKind::Other => {}
                            }
                        }
                    }
                    Some(AcpIncoming::Ignored) | None => {}
                }
            }
            let _ = out_events.unbounded_send(OpenCodeEvent::Exited { code: None, error: None });
        });

        Ok(Self {
            stdin,
            pending,
            next_id: Mutex::new(1),
            child: Mutex::new(Some(child)),
        })
    }

    fn send_request(&self, method: &str, params: Value, kind: PendingRequestKind) -> Result<u64, String> {
        let id = {
            let mut next = self.next_id.lock().map_err(|_| "OpenCode lock poisoned".to_owned())?;
            let id = *next;
            *next += 1;
            id
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id, kind);
        }
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.write_json(&msg) {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            return Err(err);
        }
        Ok(id)
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.write_json(&msg)
    }

    fn write_json(&self, value: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(value).map_err(|err| err.to_string())?;
        line.push('\n');
        let mut guard = self.stdin.lock().map_err(|_| "OpenCode stdin lock poisoned".to_owned())?;
        let Some(stdin) = guard.as_mut() else {
            return Err("OpenCode process is closed".to_owned());
        };
        stdin.write_all(line.as_bytes()).map_err(|err| format!("Failed writing to opencode acp: {err}"))?;
        stdin.flush().map_err(|err| format!("Failed flushing opencode acp: {err}"))
    }

    pub fn initialize(&self) -> Result<u64, String> {
        self.send_request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "auth": { "terminal": true },
                    "session": { "compaction": true }
                },
                "clientInfo": {
                    "name": "rscode",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            PendingRequestKind::Initialize,
        )
    }

    pub fn new_session(&self, cwd: &Path) -> Result<u64, String> {
        self.send_request(
            "session/new",
            json!({
                "cwd": cwd.to_string_lossy(),
                "mcpServers": []
            }),
            PendingRequestKind::NewSession,
        )
    }

    pub fn send_prompt(&self, session_id: &str, blocks: Vec<Value>) -> Result<u64, String> {
        self.send_request(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "prompt": blocks
            }),
            PendingRequestKind::Prompt,
        )
    }

    pub fn cancel(&self, session_id: &str) -> Result<(), String> {
        self.send_notification("session/cancel", json!({ "sessionId": session_id }))
    }

    pub fn set_config_option(&self, session_id: &str, config_id: &str, value: &str) -> Result<u64, String> {
        self.send_request(
            "session/set_config_option",
            json!({
                "sessionId": session_id,
                "configId": config_id,
                "value": value
            }),
            PendingRequestKind::Other,
        )
    }

    pub fn respond_permission(&self, request_id: Value, option_id: Option<&str>) -> Result<(), String> {
        let outcome = match option_id {
            Some(id) => json!({ "outcome": "selected", "optionId": id }),
            None => json!({ "outcome": "cancelled" }),
        };
        let msg = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": { "outcome": outcome }
        });
        self.write_json(&msg)
    }
}

impl Drop for OpenCodeClient {
    fn drop(&mut self) {
        if let Ok(mut stdin) = self.stdin.lock() {
            *stdin = None;
        }
        if let Ok(mut child) = self.child.lock()
            && let Some(mut process) = child.take()
        {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_file_reference_handles_file_single_line_and_range() {
        assert_eq!(format_file_reference("src/main.rs", None, None), "@src/main.rs");
        assert_eq!(format_file_reference("src/main.rs", Some(42), None), "@src/main.rs#L42");
        assert_eq!(format_file_reference("src/main.rs", Some(42), Some(42)), "@src/main.rs#L42");
        assert_eq!(format_file_reference("src/main.rs", Some(10), Some(25)), "@src/main.rs#L10-25");
    }

    #[test]
    fn build_prompt_blocks_includes_embedded_resource_and_user_text() {
        let chips = vec![
            ContextChip {
                path: "src/lib.rs".into(),
                uri: "file:///repo/src/lib.rs".into(),
                start_line: Some(12),
                end_line: Some(18),
                text: Some("fn hello() {}".into()),
            },
            ContextChip {
                path: "README.md".into(),
                uri: "file:///repo/README.md".into(),
                start_line: None,
                end_line: None,
                text: None,
            },
        ];
        let blocks = build_prompt_blocks("Explain this function", &chips);
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0]["annotations"]["audience"][0], "assistant");
        assert_eq!(blocks[1]["type"], "resource");
        assert_eq!(blocks[1]["resource"]["text"], "fn hello() {}");
        assert_eq!(blocks[2]["type"], "resource_link");
        assert_eq!(blocks[2]["name"], "@README.md");
        assert_eq!(blocks[3]["type"], "text");
        assert_eq!(blocks[3]["text"], "Explain this function");
    }

    #[test]
    fn parse_acp_line_decodes_chunks_tool_calls_and_permissions() {
        let chunk = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello"}}}}"#;
        assert_eq!(parse_acp_line(chunk), Some(AcpIncoming::SessionUpdate(SessionUpdate::AgentMessageChunk("Hello".into()))));

        let tool = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Read src/main.rs","kind":"read","status":"in_progress"}}}"#;
        assert_eq!(
            parse_acp_line(tool),
            Some(AcpIncoming::SessionUpdate(SessionUpdate::ToolCall {
                id: "c1".into(),
                title: Some("Read src/main.rs".into()),
                kind: Some("read".into()),
                status: Some("in_progress".into()),
                output: None,
            }))
        );

        let perm = r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"c2","title":"Edit Cargo.toml"},"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},{"optionId":"reject","kind":"reject_once","name":"Reject"}]}}"#;
        assert_eq!(
            parse_acp_line(perm),
            Some(AcpIncoming::PermissionRequest(PendingPermission {
                request_id: json!(7),
                tool_call_id: "c2".into(),
                title: "Edit Cargo.toml".into(),
                options: vec![
                    PermissionOption { option_id: "once".into(), kind: "allow_once".into(), name: "Allow once".into() },
                    PermissionOption { option_id: "reject".into(), kind: "reject_once".into(), name: "Reject".into() },
                ],
            }))
        );
    }

    #[test]
    fn model_merges_streaming_chunks_and_deduplicates_chips() {
        let mut model = OpenCodeModel::default();
        model.append_chunk(MessageRole::Assistant, "Hello ");
        model.append_chunk(MessageRole::Assistant, "world!");
        assert_eq!(model.messages.len(), 1);
        assert_eq!(model.messages[0].text, "Hello world!");

        model.add_chip(ContextChip {
            path: "a.rs".into(),
            uri: "file:///a.rs".into(),
            start_line: Some(1),
            end_line: Some(5),
            text: Some("old".into()),
        });
        model.add_chip(ContextChip {
            path: "a.rs".into(),
            uri: "file:///a.rs".into(),
            start_line: Some(1),
            end_line: Some(5),
            text: Some("new".into()),
        });
        assert_eq!(model.chips.len(), 1);
        assert_eq!(model.chips[0].text.as_deref(), Some("new"));
    }
}
