use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const CHANNEL_CAP: usize = 64;
const CONTEXT_LIMIT: usize = 400_000;

#[derive(Debug)]
pub enum Update {
    Text(String),
    Terminal { stderr: bool, chunk: String },
    Approval(String, Value),
    Checkpoint(crate::checkpoint::Checkpoint),
    Finished(Result<Vec<Value>, String>),
}

pub struct Run {
    rx: Mutex<Receiver<Update>>,
    cancel: Arc<AtomicBool>,
    gate: Arc<Gate>,
    journal: Arc<Mutex<Vec<Value>>>,
}

impl Run {
    pub fn start(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
    ) -> Self {
        Self::start_routed(provider, messages, bearer, root, None)
    }

    pub fn start_routed(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
    ) -> Self {
        Self::start_with_policy(
            provider,
            messages,
            bearer,
            root,
            reviewer,
            Default::default(),
        )
    }

    /// `root` must be None unless the workspace is trusted.
    pub fn start_with_policy(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
    ) -> Self {
        Self::start_with_mcp(provider, messages, bearer, root, reviewer, policy, None)
    }

    pub fn start_with_mcp(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
        server: Option<String>,
    ) -> Self {
        Self::start_with_routes(provider, messages, bearer, root, reviewer, None, policy, server)
    }

    /// Like `start_with_mcp`, but also carries a separate route a delegated subagent may use
    /// when its tool call explicitly requests `untrusted: true`.
    pub fn start_with_routes(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        untrusted_reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
        server: Option<String>,
    ) -> Self {
        let (tx, rx) = sync_channel(CHANNEL_CAP);
        let cancel = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate::new());

        let c = Arc::clone(&cancel);
        let g = Arc::clone(&gate);
        let journal = Arc::new(Mutex::new(Vec::new()));
        let progress = Arc::clone(&journal);

        thread::spawn(move || {
            let result = run_inner(
                reviewer,
                untrusted_reviewer,
                provider,
                messages,
                bearer,
                root,
                c.as_ref(),
                g.as_ref(),
                &tx,
                &progress,
                policy,
                server,
            );
            send_final(&tx, c.as_ref(), Update::Finished(result));
        });

        Self {
            rx: Mutex::new(rx),
            cancel,
            gate,
            journal,
        }
    }

    pub fn interrupted_messages(&self) -> Vec<Value> {
        crate::turn_recovery::recover(&self.journal.lock().unwrap())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.gate.wake();
    }

    pub fn poll(&self) -> Option<Update> {
        self.rx.lock().unwrap().try_recv().ok()
    }

    pub fn approve(&self, allow: bool) {
        self.gate.decide(allow);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.gate.wake();
    }
}

struct Gate {
    decision: Mutex<Option<bool>>,
    cv: Condvar,
}

impl Gate {
    fn new() -> Self {
        Self {
            decision: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn prepare(&self) {
        *self.decision.lock().unwrap() = None;
    }

    fn decide(&self, allow: bool) {
        *self.decision.lock().unwrap() = Some(allow);
        self.cv.notify_all();
    }

    fn wait(&self, cancel: &AtomicBool) -> Option<bool> {
        let mut decision = self.decision.lock().unwrap();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(allow) = *decision {
                *decision = None;
                return Some(allow);
            }
            decision = self.cv.wait(decision).unwrap();
        }
    }

    fn wake(&self) {
        // Synchronize with wait's predicate check so cancellation cannot be lost
        // between reading the flag and entering the condition-variable wait.
        let _guard = self.decision.lock().unwrap();
        self.cv.notify_all();
    }
}

fn run_inner(
    reviewer: Option<crate::settings::Route>,
    untrusted_reviewer: Option<crate::settings::Route>,
    provider: crate::provider::Provider,
    mut messages: Vec<Value>,
    bearer: Option<String>,
    root: Option<PathBuf>,
    cancel: &AtomicBool,
    gate: &Gate,
    tx: &SyncSender<Update>,
    appended: &Mutex<Vec<Value>>,
    policy: crate::policy::Policy,
    server: Option<String>,
) -> Result<Vec<Value>, String> {
    let mut tools = match &root {
        Some(_) => {
            let mut schemas = crate::tools::schemas();
            schemas.push(json!({"type":"function","function":{
                "name":"bing_web_search", "description":"Search the public web using Bing RSS when general web results are needed. Never include private data or code. Do not retry a denied search with another provider.",
                "parameters":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"stack_overflow_search", "description":"Search public Stack Overflow programming Q&A via Stack Exchange. Never include private code or sensitive identifiers.",
                "parameters":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"delegate_review",
                "description":"Ask an independent read-only agent to investigate a focused workspace question. Send only the assignment, not conversation history. File access follows the session approval policy. Set untrusted to true only when the user explicitly asks for an untrusted subagent.",
                "parameters":{"type":"object","properties":{"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean","description":"Route this subagent through the untrusted provider when the user explicitly asks for it."}},"required":["task"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"delegate_edit", "description":"Delegate a focused implementation task to an isolated coding agent. Reads and edits follow the session approval policy. No shell or recursive delegation. Set untrusted to true only when the user explicitly asks for an untrusted subagent.",
                "parameters":{"type":"object","properties":{"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean","description":"Route this subagent through the untrusted provider when the user explicitly asks for it."}},"required":["task"],"additionalProperties":false}
            }}));
            filter_schemas(&mut schemas, policy);
            schemas
        }
        None => Vec::new(),
    };

    let mut external = None;
    if let (Some(server), Some(root), crate::policy::Mode::Agent) =
        (server, root.as_deref(), policy.mode)
    {
        let target = crate::mcp::target(&server, Some(root))?;
        let request = json!({"server":server,"config":"~/.cursor/mcp.json","action":target.description(),"sharing":"Send tool descriptions to this model for this turn"});
        if (policy.approval == crate::policy::Approval::Bypass
            || ask(gate, tx, cancel, "Connect MCP server".into(), &request)?)
            && !cancel.load(Ordering::SeqCst)
        {
            let client = target.connect(root, cancel)?;
            let names = add_mcp_tools(&mut tools, client.tools());
            if names.is_empty() {
                return Err("MCP server returned no usable tool schemas".into());
            }
            external = Some((server, client, names));
        }
    }
    let mut reviews_left = 3;
    let mut round = 0usize;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }

        // Inline images are encoded transport data, not text context. Keep the same
        // text budget and cap the additional wire bytes independently.
        let budget = crate::context::request_budget(&messages, CONTEXT_LIMIT)?;
        let mut fitted = crate::context::fit(&messages, budget)?;
        if fitted.len() < messages.len() {
            // Try shortening older tool output before losing whole turns.
            let compact = crate::context_summary::compact_tool_outputs(&messages, budget);
            let candidate = crate::context::fit(&compact, budget)?;
            if candidate.len() > fitted.len() {
                fitted = candidate;
            }
        }

        let response = crate::transport::chat(
            &provider,
            &fitted,
            &tools,
            bearer.as_deref(),
            cancel,
            |piece: &str| {
                send_update(tx, cancel, Update::Text(piece.to_string()));
            },
        )?;

        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }

        let assistant = assistant_message(response);
        appended.lock().unwrap().push(assistant.clone());
        messages.push(assistant.clone());

        let calls = tool_calls(&assistant);
        if calls.is_empty() {
            return Ok(appended.lock().unwrap().clone());
        }

        for (idx, call) in calls.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }

            let (id, name, args) = parse_call(call, round, idx);

            if root.is_none() {
                return Err("tools disabled".into());
            }
            let result = if let Some((server, client, names)) = &mut external
                && let Some(tool) = names.get(&name)
            {
                let request = json!({"server":server,"tool":tool,"arguments":args});
                if !args.is_object() {
                    Err("Invalid MCP arguments".into())
                } else if (policy.approval == crate::policy::Approval::Bypass
                    || ask(gate, tx, cancel, "Call MCP tool".into(), &request)?)
                    && !cancel.load(Ordering::SeqCst)
                {
                    client.call(tool, &args)
                } else {
                    Err("denied".into())
                }
            } else if !authorize(policy, &tools, gate, tx, cancel, None, &name, &args)? {
                Err("denied".to_string())
            } else if name == "bing_web_search" {
                crate::web::bing(args["query"].as_str().unwrap_or_default())
            } else if name == "stack_overflow_search" {
                crate::web::stack_overflow(args["query"].as_str().unwrap_or_default())
            } else if name == "web_search" {
                match args.get("query").and_then(Value::as_str) {
                    Some(query) => crate::web::search(query),
                    None => Err("web_search missing query".to_string()),
                }
            } else if let Some(root) = root.as_deref() {
                if matches!(name.as_str(), "delegate_review" | "delegate_edit") {
                    if reviews_left == 0 {
                        Err("review limit reached".into())
                    } else {
                        reviews_left -= 1;
                        let requested_untrusted = args
                            .get("untrusted")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let selected = if requested_untrusted {
                            Some(untrusted_reviewer.as_ref().ok_or("Requested second provider group is unavailable")?)
                        } else {
                            reviewer.as_ref()
                        };
                        let (target, key) = match selected {
                            Some((p, key, _)) => (p, key.as_deref()),
                            None => (&provider, bearer.as_deref()),
                        };
                        delegate(
                            policy,
                            name == "delegate_edit",
                            target,
                            key,
                            root,
                            args["task"].as_str().unwrap_or_default(),
                            cancel,
                            gate,
                            tx,
                        )
                    }
                } else if name == "edit_file" {
                    crate::tools::edit_with_checkpoint(root, &args).map(|(output, checkpoint)| {
                        if let Some(checkpoint) = checkpoint {
                            send_update(tx, cancel, Update::Checkpoint(checkpoint));
                        }
                        output
                    })
                } else if name == "terminal" {
                    crate::tools::tool_terminal(root, &args, cancel, |stderr, chunk| {
                        let _ = tx.try_send(Update::Terminal { stderr, chunk });
                    })
                } else {
                    crate::tools::execute(root, &name, &args, cancel)
                }
            } else {
                Err("tools disabled".to_string())
            };

            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }

            let content = result.unwrap_or_else(|err| err);
            let tool_message = json!({
                "role": "tool",
                "tool_call_id": id,
                "content": content,
            });

            appended.lock().unwrap().push(tool_message.clone());
            messages.push(tool_message);
        }

        round += 1;
    }
}

// Never let a server shadow a built-in or dispatch a tool not advertised this turn.
fn add_mcp_tools(
    schemas: &mut Vec<Value>,
    entries: Vec<Value>,
) -> std::collections::HashMap<String, String> {
    let mut names = std::collections::HashMap::new();
    let mut budget = 48 * 1024;
    for entry in entries {
        if names.len() >= 48 {
            break;
        }
        let Some(name) = entry["name"].as_str() else {
            continue;
        };
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || entry["inputSchema"]["type"] != "object"
        {
            continue;
        }
        let alias = format!(
            "mcp_{}_{}",
            names.len(),
            name.replace('.', "_").chars().take(54).collect::<String>()
        );
        let description = entry["description"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(800)
            .collect::<String>();
        let schema = json!({"type":"function","function":{"name":alias,"description":format!("External MCP tool {name}: {description}"),"parameters":entry["inputSchema"]}});
        let bytes = schema.to_string().len();
        if bytes > budget {
            continue;
        }
        budget -= bytes;
        schemas.push(schema);
        names.insert(alias, name.to_owned());
    }
    names
}

#[test]
fn external_tools_are_namespaced_and_bounded() {
    let mut schemas = Vec::new();
    let tool = |name: &str| json!({"name":name,"inputSchema":{"type":"object"}});
    let names = add_mcp_tools(
        &mut schemas,
        vec![
            tool("terminal"),
            tool("a.b"),
            tool("a_b"),
            tool("bad\nname"),
            Value::Null,
        ],
    );
    assert_eq!(names.len(), 3);
    assert_eq!(names["mcp_0_terminal"], "terminal");
    assert!(!names.contains_key("terminal"));
    assert_eq!(names["mcp_1_a_b"], "a.b");
    assert_eq!(names["mcp_2_a_b"], "a_b");
}

fn filter_schemas(schemas: &mut Vec<Value>, policy: crate::policy::Policy) {
    schemas.retain(|schema| {
        schema["function"]["name"]
            .as_str()
            .is_some_and(|name| policy.decision(name) != crate::policy::Decision::Deny)
    });
}

// Require both the mode and the caller's actual capability set, including for
// forged calls and auto-approved edits. Labels are presentation only.
fn authorize(
    policy: crate::policy::Policy,
    schemas: &[Value],
    gate: &Gate,
    tx: &SyncSender<Update>,
    cancel: &AtomicBool,
    label: Option<&str>,
    name: &str,
    args: &Value,
) -> Result<bool, String> {
    use crate::policy::Decision;
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    if !schemas
        .iter()
        .any(|s| s["function"]["name"].as_str() == Some(name))
    {
        return Ok(false);
    }
    match policy.decision(name) {
        Decision::Deny => return Ok(false),
        Decision::Allow => return Ok(true),
        Decision::Ask => {}
    }
    let name = label.map_or_else(|| name.to_owned(), |label| format!("{label}: {name}"));
    ask(gate, tx, cancel, name, args)
}

fn ask(
    gate: &Gate,
    tx: &SyncSender<Update>,
    cancel: &AtomicBool,
    name: String,
    args: &Value,
) -> Result<bool, String> {
    gate.prepare();
    if !send_update(tx, cancel, Update::Approval(name, args.clone())) {
        return Err("cancelled".into());
    }
    gate.wait(cancel).ok_or_else(|| "cancelled".into())
}

// Reviews share cancellation and the approval gate, but never the parent transcript.
fn delegate(
    policy: crate::policy::Policy,
    editing: bool,
    provider: &crate::provider::Provider,
    bearer: Option<&str>,
    root: &std::path::Path,
    task: &str,
    cancel: &AtomicBool,
    gate: &Gate,
    tx: &SyncSender<Update>,
) -> Result<String, String> {
    let (mut messages, mut schemas, label) = if editing {
        (
            crate::implementation::messages(task)?,
            crate::implementation::schemas(),
            "implementation",
        )
    } else {
        (
            crate::delegation::messages(task)?,
            crate::delegation::schemas(),
            "review",
        )
    };
    filter_schemas(&mut schemas, policy);
    let mut remaining = 8;
    for round in 0..=8 {
        let fitted = crate::context::fit(&messages, CONTEXT_LIMIT)?;
        let response = crate::transport::chat(provider, &fitted, &schemas, bearer, cancel, |_| {})?;
        let assistant = assistant_message(response);
        let calls = tool_calls(&assistant);
        if calls.is_empty() {
            let report = assistant["content"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("empty review")?;
            return Ok(json!({(label):report.chars().take(16000).collect::<String>(),"truncated":report.chars().nth(16000).is_some()}).to_string());
        }
        messages.push(assistant);
        for (idx, call) in calls.iter().enumerate() {
            let (id, name, args) = parse_call(call, round, idx);
            let allowed = if editing {
                crate::implementation::allowed(&name)
            } else {
                crate::delegation::allowed(&name)
            };
            if !allowed {
                return Err("reviewer requested a forbidden tool".into());
            }
            if remaining == 0 {
                return Err("review tool limit reached".into());
            }
            remaining -= 1;
            let approved = authorize(
                policy,
                &schemas,
                gate,
                tx,
                cancel,
                Some(label),
                &name,
                &args,
            )?;
            let content = if approved && editing && name == "edit_file" {
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                crate::tools::edit_with_checkpoint(root, &args)
                    .map(|(output, checkpoint)| {
                        if let Some(checkpoint) = checkpoint {
                            send_update(tx, cancel, Update::Checkpoint(checkpoint));
                        }
                        output
                    })
                    .unwrap_or_else(|e| e)
            } else if approved {
                crate::tools::execute(root, &name, &args, cancel).unwrap_or_else(|e| e)
            } else {
                "denied".into()
            };
            messages.push(json!({"role":"tool","tool_call_id":id,"content":content}));
        }
    }
    Err("review round limit reached".into())
}

fn assistant_message(mut value: Value) -> Value {
    if let Some(msg) = value.pointer("/choices/0/message").cloned() {
        value = msg;
    } else if let Some(msg) = value.get("message").cloned() {
        value = msg;
    }

    if let Some(obj) = value.as_object_mut() {
        obj.entry("role").or_insert_with(|| json!("assistant"));
    }

    value
}

fn tool_calls(message: &Value) -> Vec<Value> {
    message
        .get("tool_calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn parse_call(call: &Value, round: usize, idx: usize) -> (String, String, Value) {
    let id = call
        .get("id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("call_{round}_{idx}"));

    let function = call.get("function");
    let name = function
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .or_else(|| call.get("name").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();

    let raw_args = function
        .and_then(|f| f.get("arguments"))
        .or_else(|| call.get("arguments"));

    let args = match raw_args {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                json!({})
            } else {
                serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| Value::String(s.clone()))
            }
        }
        Some(Value::Null) | None => json!({}),
        Some(value) => value.clone(),
    };

    (id, name, args)
}

fn send_update(tx: &SyncSender<Update>, cancel: &AtomicBool, mut update: Update) -> bool {
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }

        match tx.try_send(update) {
            Ok(()) => return true,
            Err(TrySendError::Full(value)) => {
                update = value;
                thread::park_timeout(std::time::Duration::from_millis(2));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
}

fn send_final(tx: &SyncSender<Update>, cancel: &AtomicBool, mut update: Update) -> bool {
    loop {
        match tx.try_send(update) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(value)) => {
                update = value;
                if cancel.load(Ordering::SeqCst) {
                    return false;
                }
                thread::park_timeout(std::time::Duration::from_millis(2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    #[test]
    fn worker_policy_intersects_schema_and_honors_cancellation() {
        use crate::policy::{Approval, Mode, Policy};
        let (tx, rx) = sync_channel(4);
        let gate = Gate::new();
        let cancel = AtomicBool::new(false);
        let edit = crate::implementation::schemas();
        let review = crate::delegation::schemas();
        let auto = Policy {
            mode: Mode::Agent,
            approval: Approval::AutoEdits,
        };
        let plan = Policy {
            mode: Mode::Plan,
            approval: Approval::Bypass,
        };
        let check = |policy, schemas: &[Value], name| {
            authorize(
                policy,
                schemas,
                &gate,
                &tx,
                &cancel,
                Some("worker"),
                name,
                &Value::Null,
            )
        };
        assert_eq!(check(auto, &edit, "edit_file"), Ok(true));
        assert_eq!(check(auto, &review, "edit_file"), Ok(false));
        assert_eq!(check(plan, &edit, "edit_file"), Ok(false));
        assert_eq!(check(plan, &review, "read_file"), Ok(true));
        assert_eq!(check(plan, &[], "read_file"), Ok(false));
        assert_eq!(check(auto, &edit, "terminal"), Ok(false));
        let mut filtered = edit.clone();
        filter_schemas(&mut filtered, plan);
        assert_eq!(filtered, review);
        cancel.store(true, Ordering::SeqCst);
        assert!(check(auto, &edit, "edit_file").is_err());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn parses_openai_tool_call() {
        let call = json!({
            "id": "call_1",
            "type": "function",
            "function": {
                "name": "read_file",
                "arguments": "{\"path\":\"a.txt\"}"
            }
        });

        let (id, name, args) = parse_call(&call, 0, 0);
        assert_eq!(id, "call_1");
        assert_eq!(name, "read_file");
        assert_eq!(args["path"], "a.txt");
    }

    #[test]
    fn parses_missing_id_and_empty_args() {
        let call = json!({
            "function": {
                "name": "ping",
                "arguments": ""
            }
        });

        let (id, name, args) = parse_call(&call, 2, 3);
        assert_eq!(id, "call_2_3");
        assert_eq!(name, "ping");
        assert_eq!(args, json!({}));
    }

    #[test]
    fn extracts_assistant_message_from_choices() {
        let value = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "hello"
                }
            }]
        });

        let message = assistant_message(value);
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["content"], "hello");
    }

    #[test]
    fn gate_wakes_on_decision() {
        let gate = Gate::new();
        gate.prepare();
        gate.decide(false);
        assert_eq!(gate.wait(&AtomicBool::new(false)), Some(false));
    }

    #[test]
    fn gate_cancel_unblocks() {
        let gate = Arc::new(Gate::new());
        let cancel = Arc::new(AtomicBool::new(false));
        let g = Arc::clone(&gate);
        let c = Arc::clone(&cancel);

        let handle = thread::spawn(move || {
            g.prepare();
            g.wait(c.as_ref())
        });

        thread::sleep(Duration::from_millis(10));
        cancel.store(true, Ordering::SeqCst);
        gate.wake();
        assert_eq!(handle.join().unwrap(), None);
    }

    #[test]
    fn bounded_send_unblocks_on_cancel() {
        let (tx, _rx) = sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let c = Arc::clone(&cancel);

        assert!(send_update(&tx, cancel.as_ref(), Update::Text("a".into())));

        let handle = thread::spawn(move || send_update(&tx, c.as_ref(), Update::Text("b".into())));

        thread::sleep(Duration::from_millis(10));
        cancel.store(true, Ordering::SeqCst);
        assert!(!handle.join().unwrap());
    }
}
