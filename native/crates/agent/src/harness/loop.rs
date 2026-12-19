use super::Update;
use super::approval::{Gate, ask};
use super::telemetry::{Event, RunLog};
use crate::hooks::Hooks;
use crate::permission_rules::PermissionRules;
use crate::policy::{Approval, Decision, Policy};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::thread;

const CONTEXT_LIMIT: usize = 400_000;

pub(super) fn run_inner(
    chat: super::run::Chat,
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
    mcp_servers: Vec<String>,
    plan_path: Option<PathBuf>,
) -> Result<Vec<Value>, String> {
    let plan_for_filter = plan_path.clone();
    let mut access = ToolAccess {
        log: RunLog::new(),
        chat,
        policy,
        gate,
        tx,
        cancel,
        rules: PermissionRules::default(),
        hooks: Hooks::default(),
        plan_path,
        approval_serial: None,
    };
    let mut tools = match &root {
        Some(root) => {
            access.rules = PermissionRules::load(root)?;
            access.hooks = Hooks::load(root)?;
            let context = access.hooks.session_start(cancel);
            if !context.is_empty() {
                let end = messages
                    .iter()
                    .take_while(|m| matches!(m["role"].as_str(), Some("system" | "developer")))
                    .count();
                messages.insert(end, json!({"role":"system", "content":context}));
            }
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
                "description":"Ask an independent read-only agent to investigate a focused workspace question. Send only the assignment, not conversation history. File access follows the session approval policy. Set untrusted to true only when the user explicitly asks for an untrusted subagent. When a team mission is active, workers pin the current board revision unless pin_generation is set.",
                "parameters":{"type":"object","properties":{"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean","description":"Route this subagent through the untrusted provider when the user explicitly asks for it."},"pin_generation":{"type":"integer","minimum":0,"description":"Pinned team board generation for this worker."}},"required":["task"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"delegate_edit", "description":"Delegate a focused implementation task to an isolated coding agent. Reads and edits follow the session approval policy. No shell or recursive delegation. Set untrusted to true only when the user explicitly asks for an untrusted subagent. When a team mission is active, workers pin the current board revision unless pin_generation is set.",
                "parameters":{"type":"object","properties":{"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean","description":"Route this subagent through the untrusted provider when the user explicitly asks for it."},"pin_generation":{"type":"integer","minimum":0,"description":"Pinned team board generation for this worker."}},"required":["task"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"delegate_explore", "description":"Ask a read-only exploration subagent to map files, trace code, or answer a focused workspace question. Send only the assignment, not conversation history. No edits, shell, web, or recursive delegation. Set untrusted to true only when the user explicitly asks for an untrusted subagent. When a team mission is active, workers pin the current board revision unless pin_generation is set.",
                "parameters":{"type":"object","properties":{"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean","description":"Route this subagent through the untrusted provider when the user explicitly asks for it."},"pin_generation":{"type":"integer","minimum":0,"description":"Pinned team board generation for this worker."}},"required":["task"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"delegate_swarm", "description":"Run several subagents against the same pinned team board (arranger maintains the board with team_append). Explore and review run in parallel. For parallel edits, start a mission and set worktree to true with a unique worker_id per edit. Main workspace edits run sequentially. Each worker may set untrusted for the secondary provider group. Up to four workers per call.",
                "parameters":{"type":"object","properties":{"workers":{"type":"array","minItems":1,"maxItems":4,"items":{"type":"object","properties":{"kind":{"type":"string","enum":["explore","review","edit"]},"task":{"type":"string","minLength":1,"maxLength":16000},"untrusted":{"type":"boolean"},"worktree":{"type":"boolean"},"worker_id":{"type":"string","minLength":1,"maxLength":48,"pattern":"^[A-Za-z0-9_-]+$"}},"required":["kind","task"],"additionalProperties":false}},"pin_generation":{"type":"integer","minimum":0}},"required":["workers"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"team_begin", "description":"Start a team mission board (arranger). Creates .rustcoderagent/teams/<mission_id>/ with append-only board.jsonl.",
                "parameters":{"type":"object","properties":{"mission_id":{"type":"string","minLength":1,"maxLength":64},"title":{"type":"string","maxLength":200}},"required":["mission_id"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"team_append", "description":"Append one event to the active team board (arranger only). Returns the new board generation.",
                "parameters":{"type":"object","properties":{"kind":{"type":"string","minLength":1,"maxLength":40},"body":{"type":"string","minLength":1,"maxLength":8000}},"required":["kind","body"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"team_claim", "description":"Record file ownership globs on the active team board (arranger only).",
                "parameters":{"type":"object","properties":{"globs":{"type":"string","minLength":1,"maxLength":8000}},"required":["globs"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"team_read", "description":"Read team board events newer than since_generation from the active mission (or pass mission_id to read without activating).",
                "parameters":{"type":"object","properties":{"since_generation":{"type":"integer","minimum":0},"mission_id":{"type":"string","maxLength":64}},"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_set", "description":"Start goal mode for circular execution: objective plus acceptance criteria with an iteration budget. Stores goal.json in the active team mission or a standalone goal id.",
                "parameters":{"type":"object","properties":{"objective":{"type":"string","minLength":1,"maxLength":4000},"criteria":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string","minLength":1,"maxLength":500}},"mode":{"type":"string","enum":["verify_loop","implement_then_stabilize"]},"max_iterations":{"type":"integer","minimum":1,"maximum":128},"goal_id":{"type":"string","maxLength":64}},"required":["objective","criteria"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_status", "description":"Report goal progress, remaining criteria, iterations left, and whether the goal looks complete.",
                "parameters":{"type":"object","properties":{},"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_record_iteration", "description":"Record one goal loop iteration with notes and optional verification command result.",
                "parameters":{"type":"object","properties":{"note":{"type":"string","minLength":1,"maxLength":4000},"command":{"type":"string","maxLength":500},"exit_ok":{"type":"boolean"}},"required":["note"],"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_advance_phase", "description":"For implement_then_stabilize mode, move from implement phase to stabilize after functional work is done.",
                "parameters":{"type":"object","properties":{},"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_complete", "description":"Mark the active goal complete after verification.",
                "parameters":{"type":"object","properties":{},"additionalProperties":false}
            }}));
            schemas.push(json!({"type":"function","function":{
                "name":"goal_autopilot", "description":"Run bounded edits or verification on an active goal without parent model calls.",
                "parameters":{"type":"object","properties":{"untrusted":{"type":"boolean"},"verify_command":{"type":"string","minLength":1,"maxLength":500},"max_steps":{"type":"integer","minimum":1,"maximum":16,"default":8}},"additionalProperties":false}
            }}));
            filter_schemas(&mut schemas, policy, plan_for_filter.as_deref());
            schemas
        }
        None => Vec::new(),
    };

    struct McpSlot {
        server: String,
        client: Option<crate::mcp::Client>,
        names: HashMap<String, String>,
    }

    enum ApprovedMcp {
        Cached {
            server: String,
            tools: Vec<Value>,
        },
        Connect {
            server: String,
            target: Option<crate::mcp::Target>,
        },
    }

    let mut external: Vec<McpSlot> = Vec::new();
    if let Some(root) = root
        .as_deref()
        .filter(|_| matches!(policy.mode, crate::policy::Mode::Agent | crate::policy::Mode::Plan))
    {
        const MAX_MCP: usize = 4;
        let mut approved: Vec<ApprovedMcp> = Vec::new();
        for server in mcp_servers.into_iter().take(MAX_MCP) {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            let target = crate::mcp::target(&server, Some(root))?;
            let request = json!({"server":server,"config":"~/.cursor/mcp.json","action":target.description(),"sharing":"Send tool descriptions to this model for this turn"});
            if policy.approval == crate::policy::Approval::Bypass
                || ask(gate, tx, cancel, "Connect MCP server".into(), &request)?
            {
                if let Some(tools) = crate::mcp::cached_tools(&server, root) {
                    approved.push(ApprovedMcp::Cached { server, tools });
                } else {
                    approved.push(ApprovedMcp::Connect {
                        server,
                        target: Some(target),
                    });
                }
            }
        }

        let pending: Vec<(usize, String, crate::mcp::Target)> = approved
            .iter_mut()
            .enumerate()
            .filter_map(|(idx, entry)| match entry {
                ApprovedMcp::Connect { server, target } => {
                    target.take().map(|target| (idx, server.clone(), target))
                }
                ApprovedMcp::Cached { .. } => None,
            })
            .collect();
        let mut outcomes: Vec<Option<Result<crate::mcp::Client, String>>> =
            (0..approved.len()).map(|_| None).collect();
        if !pending.is_empty() {
            let connected = thread::scope(|scope| {
                let handles: Vec<_> = pending
                    .into_iter()
                    .map(|(idx, server, target)| {
                        let log = &access.log;
                        scope.spawn(move || {
                            let span = log.span(Event::McpConnect(&server));
                            let result = target.connect(root, cancel);
                            drop(span);
                            (idx, result)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| {
                        handle
                            .join()
                            .unwrap_or_else(|_| (usize::MAX, Err("MCP connect failed".into())))
                    })
                    .collect::<Vec<_>>()
            });
            for (idx, result) in connected {
                if let Some(slot) = outcomes.get_mut(idx) {
                    *slot = Some(result);
                } else {
                    return Err("MCP connect failed".into());
                }
            }
        }

        let mut next_alias = 0usize;
        for (idx, entry) in approved.into_iter().enumerate() {
            match entry {
                ApprovedMcp::Cached { server, tools: cached } => {
                    let names = add_mcp_tools(&mut tools, cached, next_alias);
                    next_alias += names.len();
                    if !names.is_empty() {
                        access.log.event(format_args!(
                            "mcp cache hit {server:?} ({} tools)",
                            names.len()
                        ));
                        external.push(McpSlot {
                            server,
                            client: None,
                            names,
                        });
                    }
                }
                ApprovedMcp::Connect { server, .. } => {
                    let client = outcomes[idx]
                        .take()
                        .ok_or_else(|| "MCP connect did not complete".to_string())??;
                    let names = add_mcp_tools(&mut tools, client.tools(), next_alias);
                    next_alias += names.len();
                    if !names.is_empty() {
                        external.push(McpSlot {
                            server,
                            client: Some(client),
                            names,
                        });
                    }
                }
            }
        }
    }
    let mut reviews_left = 6;
    let mut active_team: Option<PathBuf> = None;
    let mut active_goal: Option<PathBuf> = None;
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

        let model = access.log.span(Event::ModelRound(round + 1));
        let response = chat(
            &provider,
            &fitted,
            &tools,
            bearer.as_deref(),
            cancel,
            &mut |piece: &str| {
                send_update(tx, cancel, Update::Text(piece.to_string()));
            },
        )?;
        drop(model);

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

        let parsed: Vec<(String, String, Value)> = calls
            .iter()
            .enumerate()
            .map(|(idx, call)| parse_call(call, round, idx))
            .collect();
        let readonly: Vec<usize> = parsed
            .iter()
            .enumerate()
            .filter(|(_, (_, name, _))| is_readonly_tool(name))
            .map(|(idx, _)| idx)
            .collect();

        if !readonly.is_empty() {
            let root = root.as_deref().ok_or("tools disabled")?;
            let mut approvals = Vec::with_capacity(readonly.len());
            for &idx in &readonly {
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                let (_, name, args) = &parsed[idx];
                approvals.push(access.authorize(&tools, Origin::Builtin, name, args)?);
            }
            access.log.event(format_args!(
                "parallel readonly tools x{}",
                readonly.len()
            ));
            let jobs: Vec<(&str, &Value, bool)> = readonly
                .iter()
                .zip(&approvals)
                .map(|(&idx, &approved)| {
                    let (_, name, args) = &parsed[idx];
                    (name.as_str(), args, approved)
                })
                .collect();
            let log = &access.log;
            let outcomes = parallel_readonly_batch(&jobs, |(name, args, approved)| {
                if !*approved {
                    return Err("denied".into());
                }
                let _tool = log.span(Event::Tool(name));
                crate::tools::execute(root, name, args, cancel)
            });
            for ((&idx, result), approved) in readonly.iter().zip(outcomes).zip(approvals) {
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                let (id, name, args) = &parsed[idx];
                let content = access.finish(approved, name, args, result);
                let tool_message = json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": content,
                });
                appended.lock().unwrap().push(tool_message.clone());
                messages.push(tool_message);
            }
        }

        for (idx, call) in calls.iter().enumerate() {
            if readonly.contains(&idx) {
                continue;
            }
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }

            let (id, name, args) = parse_call(call, round, idx);

            let root = root.as_deref().ok_or("tools disabled")?;
            let mcp = external.iter_mut().find_map(|slot| {
                slot.names
                    .get(&name)
                    .map(|tool| (slot.server.as_str(), &mut slot.client, tool.as_str()))
            });
            let origin = match &mcp {
                Some((server, _, tool)) => Origin::Mcp { server, tool },
                None => Origin::Builtin,
            };
            let approved = access.authorize(&tools, origin, &name, &args)?;
            let tool_span = access.log.span(Event::Tool(&name));
            let result = if !approved {
                Err("denied".into())
            } else if let Some((server, client_slot, tool)) = mcp {
                let client = ensure_mcp_client(server, client_slot, root, cancel, &access.log)?;
                client.call(tool, &args).inspect(|value| {
                    if let Some(url) = crate::browser::mirror_url(tool, &args, value) {
                        let _ = send_update(tx, cancel, Update::Browse(url));
                    }
                })
            } else if name == "bing_web_search" {
                crate::web::bing(args["query"].as_str().unwrap_or_default())
            } else if name == "stack_overflow_search" {
                crate::web::stack_overflow(args["query"].as_str().unwrap_or_default())
            } else if name == "web_search" {
                match args.get("query").and_then(Value::as_str) {
                    Some(query) => crate::web::search(query),
                    None => Err("web_search missing query".to_string()),
                }
            } else if matches!(
                name.as_str(),
                "delegate_review" | "delegate_edit" | "delegate_explore"
            ) {
                if reviews_left == 0 {
                    Err("delegation limit reached".into())
                } else {
                    reviews_left -= 1;
                    let (target, key) =
                        select_delegate_route(&args, reviewer.as_ref(), untrusted_reviewer.as_ref(), &provider, bearer.as_deref())?;
                    let kind = match name.as_str() {
                        "delegate_edit" => DelegateKind::Edit,
                        "delegate_explore" => DelegateKind::Explore,
                        _ => DelegateKind::Review,
                    };
                    let team_pin = team_pin_for_delegate(&active_team, &args)?;
                    delegate(
                        &access,
                        kind,
                        target,
                        key,
                        root,
                        args["task"].as_str().unwrap_or_default(),
                        team_pin,
                    )
                }
            } else if name == "delegate_swarm" {
                delegate_swarm(
                    &access,
                    &args,
                    &mut reviews_left,
                    &active_team,
                    reviewer.as_ref(),
                    untrusted_reviewer.as_ref(),
                    &provider,
                    bearer.as_deref(),
                    root,
                )
            } else if name == "team_begin" {
                let mission_id = args["mission_id"]
                    .as_str()
                    .ok_or("team_begin missing mission_id")?;
                let title = args.get("title").and_then(Value::as_str).unwrap_or("");
                let dir = crate::team::begin(root, mission_id, title)?;
                active_team = Some(dir.clone());
                active_goal = None;
                Ok(json!({"mission_dir":dir.display().to_string(),"generation":0}).to_string())
            } else if name == "team_append" || name == "team_claim" {
                let team = active_team
                    .as_deref()
                    .ok_or("no active team mission; call team_begin first")?;
                let (kind, body) = if name == "team_claim" {
                    ("ownership", args["globs"].as_str().ok_or("team_claim missing globs")?)
                } else {
                    (
                        args["kind"].as_str().ok_or("team_append missing kind")?,
                        args["body"].as_str().ok_or("team_append missing body")?,
                    )
                };
                let generation = crate::team::append(team, "arranger", kind, body)?;
                Ok(json!({"generation":generation}).to_string())
            } else if name == "team_read" {
                let (team, since) = if let Some(id) = args.get("mission_id").and_then(Value::as_str)
                {
                    (
                        crate::team::mission_dir(root, id),
                        args.get("since_generation")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    )
                } else {
                    let team = active_team
                        .as_deref()
                        .ok_or("no active team; pass mission_id or call team_begin")?;
                    (
                        team.to_path_buf(),
                        args.get("since_generation")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    )
                };
                let text = crate::team::read_since(&team, since)?;
                let generation = crate::team::generation(&team)?;
                Ok(json!({"generation":generation,"board":text}).to_string())
            } else if name == "goal_set" {
                let objective = args["objective"]
                    .as_str()
                    .ok_or("goal_set missing objective")?;
                let criteria: Vec<String> = args
                    .get("criteria")
                    .and_then(Value::as_array)
                    .ok_or("goal_set missing criteria")?
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                let mode = match args.get("mode").and_then(Value::as_str) {
                    Some("implement_then_stabilize") => crate::goal::GoalMode::ImplementThenStabilize,
                    _ => crate::goal::GoalMode::VerifyLoop,
                };
                let max_it = args
                    .get("max_iterations")
                    .and_then(Value::as_u64)
                    .map(|n| n as u32);
                let dir = if let Some(team) = active_team.clone() {
                    team
                } else if let Some(id) = args.get("goal_id").and_then(Value::as_str) {
                    crate::goal::goal_dir(root, id)
                } else {
                    crate::goal::goal_dir(root, "default")
                };
                crate::goal::start(&dir, objective, criteria, mode, max_it)?;
                active_goal = Some(dir.clone());
                crate::goal::status(&dir).map(|v| v.to_string())
            } else if name == "goal_status" {
                let dir = active_goal
                    .as_deref()
                    .ok_or("no active goal; call goal_set first")?;
                crate::goal::status(dir).map(|v| v.to_string())
            } else if name == "goal_autopilot" {
                let dir = active_goal.as_deref().ok_or("no active goal; call goal_set first")?;
                goal_autopilot(&access, &tools, root, dir, &args, |task| {
                    if reviews_left == 0 { return Ok(None); }
                    let (target, key) = select_delegate_route(
                        &args, reviewer.as_ref(), untrusted_reviewer.as_ref(), &provider, bearer.as_deref(),
                    )?;
                    let pin = team_pin_for_delegate(&active_team, &args)?;
                    reviews_left -= 1;
                    delegate(&access, DelegateKind::Edit, target, key, root, task, pin).map(Some)
                })
            } else if name == "goal_record_iteration" {
                let dir = active_goal
                    .as_deref()
                    .ok_or("no active goal; call goal_set first")?;
                let note = args["note"].as_str().ok_or("goal_record_iteration missing note")?;
                let command = args.get("command").and_then(Value::as_str);
                let exit_ok = args.get("exit_ok").and_then(Value::as_bool);
                crate::goal::record_iteration(dir, note, command, exit_ok)?;
                crate::goal::status(dir).map(|v| v.to_string())
            } else if name == "goal_advance_phase" {
                let dir = active_goal
                    .as_deref()
                    .ok_or("no active goal; call goal_set first")?;
                crate::goal::advance_phase(dir)?;
                crate::goal::status(dir).map(|v| v.to_string())
            } else if name == "goal_complete" {
                let dir = active_goal
                    .as_deref()
                    .ok_or("no active goal; call goal_set first")?;
                crate::goal::mark_complete(dir)?;
                crate::goal::status(dir).map(|v| v.to_string())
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
            };

            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }

            drop(tool_span);
            let content = access.finish(approved, &name, &args, result);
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

fn ensure_mcp_client<'a>(
    server: &str,
    client: &'a mut Option<crate::mcp::Client>,
    root: &Path,
    cancel: &AtomicBool,
    log: &RunLog,
) -> Result<&'a mut crate::mcp::Client, String> {
    if client.is_none() {
        let target = crate::mcp::target(server, Some(root))?;
        let connect = log.span(Event::McpConnect(server));
        let connected = target.connect(root, cancel)?;
        drop(connect);
        *client = Some(connected);
    }
    Ok(client.as_mut().expect("client slot"))
}

// Never let a server shadow a built-in or dispatch a tool not advertised this turn.
fn add_mcp_tools(
    schemas: &mut Vec<Value>,
    entries: Vec<Value>,
    start: usize,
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
            start + names.len(),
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
        0,
    );
    assert_eq!(names.len(), 3);
    assert_eq!(names["mcp_0_terminal"], "terminal");
    assert!(!names.contains_key("terminal"));
    assert_eq!(names["mcp_1_a_b"], "a.b");
    assert_eq!(names["mcp_2_a_b"], "a_b");
}

#[test]
fn multiple_servers_keep_distinct_tool_aliases() {
    let mut schemas = Vec::new();
    let tool = |name: &str| json!({"name":name,"inputSchema":{"type":"object"}});
    let first = add_mcp_tools(&mut schemas, vec![tool("browser_navigate")], 0);
    let second = add_mcp_tools(&mut schemas, vec![tool("browser_navigate")], first.len());
    assert_eq!(first["mcp_0_browser_navigate"], "browser_navigate");
    assert_eq!(second["mcp_1_browser_navigate"], "browser_navigate");
    assert_eq!(schemas.len(), 2);
    assert_ne!(schemas[0]["function"]["name"], schemas[1]["function"]["name"]);
}

fn filter_schemas(
    schemas: &mut Vec<Value>,
    policy: crate::policy::Policy,
    plan_path: Option<&Path>,
) {
    schemas.retain(|schema| {
        schema["function"]["name"].as_str().is_some_and(|name| {
            if name == "edit_file" && policy.mode == crate::policy::Mode::Plan {
                plan_path.is_some()
            } else {
                policy.decision(name) != crate::policy::Decision::Deny
            }
        })
    });
}

enum Origin<'a> {
    Builtin,
    Delegate(&'a str),
    Mcp { server: &'a str, tool: &'a str },
}

struct ToolAccess<'a> {
    log: RunLog,
    chat: super::run::Chat,
    policy: Policy,
    rules: PermissionRules,
    hooks: Hooks,
    gate: &'a Gate,
    tx: &'a SyncSender<Update>,
    cancel: &'a AtomicBool,
    plan_path: Option<PathBuf>,
    approval_serial: Option<&'a Mutex<()>>,
}

impl<'a> ToolAccess<'a> {
    fn with_approval_serial(&self, serial: &'a Mutex<()>) -> ToolAccess<'a> {
        ToolAccess {
            log: RunLog::new(),
            chat: self.chat,
            policy: self.policy,
            rules: self.rules.clone(),
            hooks: self.hooks.clone(),
            gate: self.gate,
            tx: self.tx,
            cancel: self.cancel,
            plan_path: self.plan_path.clone(),
            approval_serial: Some(serial),
        }
    }
}

impl ToolAccess<'_> {
    // Only an advertised tool in the current mode can reach rules or hooks.
    // External rules use the advertised alias so server names cannot shadow builtins.
    fn authorize(
        &self,
        schemas: &[Value],
        origin: Origin<'_>,
        name: &str,
        args: &Value,
    ) -> Result<bool, String> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        if !schemas
            .iter()
            .any(|s| s["function"]["name"].as_str() == Some(name))
        {
            return Ok(false);
        }
        let default = match origin {
            Origin::Mcp { .. } if !args.is_object() => Decision::Deny,
            Origin::Mcp { tool, .. } if self.policy.mode == crate::policy::Mode::Plan => {
                if crate::browser::is_plan_safe_tool(tool) {
                    if self.policy.approval == Approval::Bypass {
                        Decision::Allow
                    } else {
                        Decision::Ask
                    }
                } else {
                    Decision::Deny
                }
            }
            Origin::Mcp { .. } if self.policy.mode != crate::policy::Mode::Agent => Decision::Deny,
            Origin::Mcp { .. } if self.policy.approval == Approval::Bypass => Decision::Allow,
            Origin::Mcp { .. } => Decision::Ask,
            _ => self.policy.decision_with_plan(
                name,
                args,
                self.plan_path.as_deref(),
            ),
        };
        if default == Decision::Deny {
            return Ok(false);
        }
        let decision = self.rules.decision(name, args).unwrap_or(default);
        if decision == Decision::Deny || !self.hooks.pre_tool_use(name, args, self.cancel) {
            return Ok(false);
        }
        if decision == Decision::Ask {
            let request;
            let (label, prompt) = match origin {
                Origin::Builtin => (name.to_owned(), args),
                Origin::Delegate(label) => (format!("{label}: {name}"), args),
                Origin::Mcp { server, tool } => {
                    request = json!({"server":server,"tool":tool,"arguments":args});
                    ("Call MCP tool".into(), &request)
                }
            };
            let _approval_guard = self.approval_serial.map(|lock| lock.lock().unwrap());
            if !ask(self.gate, self.tx, self.cancel, label, prompt)? {
                return Ok(false);
            }
        }
        if self.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        Ok(true)
    }

    fn finish(
        &self,
        approved: bool,
        name: &str,
        args: &Value,
        result: Result<String, String>,
    ) -> String {
        let mut content = result.unwrap_or_else(|err| err);
        if approved {
            let output = self.hooks.post_tool_use(name, args, self.cancel);
            if !output.is_empty() {
                content.push('\n');
                content.push_str(&output);
            }
        }
        content
    }
}

// Reviews share cancellation and the approval gate, but never the parent transcript.
#[derive(Clone, Copy)]
enum DelegateKind {
    Review,
    Edit,
    Explore,
}

fn select_delegate_route<'a>(
    args: &Value,
    reviewer: Option<&'a crate::settings::Route>,
    untrusted_reviewer: Option<&'a crate::settings::Route>,
    provider: &'a crate::provider::Provider,
    bearer: Option<&'a str>,
) -> Result<(&'a crate::provider::Provider, Option<&'a str>), String> {
    let requested_untrusted = args
        .get("untrusted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let selected = if requested_untrusted {
        Some(
            untrusted_reviewer
                .ok_or("Requested second provider group is unavailable")?,
        )
    } else {
        reviewer
    };
    match selected {
        Some((p, key, _)) => Ok((p, key.as_deref())),
        None => Ok((provider, bearer)),
    }
}

fn team_pin_for_delegate(
    active_team: &Option<PathBuf>,
    args: &Value,
) -> Result<Option<(PathBuf, u64)>, String> {
    let Some(dir) = active_team.clone() else {
        return Ok(None);
    };
    let pin = match args.get("pin_generation").and_then(Value::as_u64) {
        Some(revision) => revision,
        None => crate::team::generation(&dir)?,
    };
    Ok(Some((dir, pin)))
}

fn goal_autopilot(
    access: &ToolAccess<'_>,
    tools: &[Value],
    root: &Path,
    dir: &Path,
    args: &Value,
    mut edit: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<String, String> {
    let steps = match args.get("max_steps") {
        None => 8,
        Some(n) => n.as_u64().filter(|n| (1..=16).contains(n)).ok_or("max_steps must be 1 to 16")?,
    };
    let command = args.get("verify_command").map(|v| {
        v.as_str().filter(|s| !s.trim().is_empty()).ok_or("invalid verify_command")
    }).transpose()?;
    if args.get("untrusted").is_some_and(|v| !v.is_boolean()) {
        return Err("untrusted must be boolean".into());
    }
    let mut status = crate::goal::status(dir)?;
    for _ in 0..steps {
        if access.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        if status["complete"] == true || status["iterations_left"] == 0 {
            break;
        }
        let staged = status["mode"] == "implement_then_stabilize";
        let implementing = staged && status["phase"] == "implement";
        let verify = command.filter(|_| !implementing);
        let (name, input) = if let Some(command) = verify {
            ("terminal", json!({"command":command}))
        } else {
            let task = format!("{}\nRemaining criteria: {}\nPhase: {}. Report satisfied criteria verbatim with evidence, omitting unmet criteria.",
                status["objective"].as_str().unwrap_or_default(), status["remaining_criteria"], status["phase"]);
            ("delegate_edit", json!({"task":task,"untrusted":args["untrusted"].as_bool().unwrap_or(false)}))
        };
        if !access.authorize(tools, Origin::Builtin, name, &input)? {
            return Err(format!("{name} denied"));
        }
        let report = if verify.is_some() {
            crate::tools::tool_terminal(root, &input, access.cancel, |stderr, chunk| {
                let _ = access.tx.try_send(Update::Terminal { stderr, chunk });
            })?
        } else {
            let Some(report) = edit(input["task"].as_str().unwrap_or_default())? else { break };
            report
        };
        let value: Value = serde_json::from_str(&report).map_err(|e| e.to_string())?;
        access.finish(true, name, &input, Ok(report));
        let exit_ok = verify.map(|_| value["exit_code"] == 0);
        let note = match exit_ok {
            Some(true) => format!("{}\n{}", value["stdout"].as_str().unwrap_or_default(), value["stderr"].as_str().unwrap_or_default()),
            Some(false) => format!("Verification failed (exit {})", value["exit_code"]),
            None => value["implementation"].as_str().ok_or("missing implementation report")?.to_owned(),
        };
        if access.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        crate::goal::record_iteration(dir, &note, verify, exit_ok)?;
        status = crate::goal::status(dir)?;
        if staged && status["remaining_criteria"] == json!([]) && exit_ok != Some(false) {
            crate::goal::advance_phase(dir)?;
            status = crate::goal::status(dir)?;
        }
    }
    Ok(status.to_string())
}

/// Run a headless swarm against a caller-selected, trusted workspace.
pub fn run_swarm_from_file(
    root: &Path,
    mission: &str,
    file: &Path,
    untrusted: bool,
) -> Result<String, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut args: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if args.is_array() {
        args = json!({"workers":args});
    }
    let workers = args.get_mut("workers").and_then(Value::as_array_mut)
        .filter(|w| (1..=4).contains(&w.len())).ok_or("expected 1 to 4 workers")?;
    let mut needs_second = false;
    for worker in workers {
        if !worker.is_object() || worker.get("untrusted").is_some_and(|v| !v.is_boolean()) {
            return Err("invalid worker".into());
        }
        if untrusted && worker.get("untrusted").is_none() {
            worker["untrusted"] = json!(true);
        }
        needs_second |= worker["untrusted"] == true;
    }
    let (provider, bearer, _) = crate::settings::resolve()?;
    let second = needs_second.then(|| crate::settings::Profiles::load()?.route(true)).transpose()?;
    let dir = crate::team::mission_dir(root, mission);
    if !dir.exists() {
        crate::team::begin(root, mission, "")?;
    }
    // Four delegates with eight calls each can emit at most 32 checkpoints.
    let (tx, _rx) = std::sync::mpsc::sync_channel(32);
    let access = ToolAccess {
        log: RunLog::new(),
        chat: |p, messages, tools, key, cancel, emit| crate::transport::chat(p, messages, tools, key, cancel, emit),
        policy: Policy { mode: crate::policy::Mode::Agent, approval: Approval::Bypass },
        gate: &Gate::new(),
        tx: &tx,
        cancel: &AtomicBool::new(false),
        rules: PermissionRules::default(),
        hooks: Hooks::default(),
        plan_path: None,
        approval_serial: None,
    };
    let mut budget = 4;
    delegate_swarm(&access, &args, &mut budget, &Some(dir), None, second.as_ref(), &provider, bearer.as_deref(), root)
}

fn delegate_swarm(
    access: &ToolAccess<'_>,
    args: &Value,
    reviews_left: &mut usize,
    active_team: &Option<PathBuf>,
    reviewer: Option<&crate::settings::Route>,
    untrusted_reviewer: Option<&crate::settings::Route>,
    provider: &crate::provider::Provider,
    bearer: Option<&str>,
    root: &Path,
) -> Result<String, String> {
    let workers = args
        .get("workers")
        .and_then(Value::as_array)
        .ok_or("delegate_swarm missing workers")?;
    if workers.is_empty() || workers.len() > 4 {
        return Err("delegate_swarm requires 1 to 4 workers".into());
    }
    let default_pin = team_pin_for_delegate(active_team, args)?;
    let serial = Mutex::new(());
    let access = &access.with_approval_serial(&serial);
    let mut parallel = Vec::new();
    let mut main_edits = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut reports = Vec::new();
    for (idx, worker) in workers.iter().enumerate() {
        if *reviews_left == 0 {
            reports.push(json!({"index":idx,"error":"delegation limit reached"}));
            break;
        }
        *reviews_left -= 1;
        let kind_str = worker["kind"].as_str().unwrap_or("");
        let task = worker["task"].as_str().unwrap_or("");
        if task.trim().is_empty() {
            reports.push(json!({"index":idx,"error":"empty task"}));
            continue;
        }
        let kind = match kind_str {
            "edit" => DelegateKind::Edit,
            "explore" => DelegateKind::Explore,
            "review" => DelegateKind::Review,
            _ => {
                reports.push(json!({"index":idx,"error":"invalid kind"}));
                continue;
            }
        };
        let (target, key) = select_delegate_route(worker, reviewer, untrusted_reviewer, provider, bearer)?;
        let team_pin = if worker.get("pin_generation").is_some() {
            team_pin_for_delegate(active_team, worker)?
        } else {
            default_pin.clone()
        };
        let edit = matches!(kind, DelegateKind::Edit);
        if worker.get("worktree").is_some_and(|v| !v.is_boolean()) {
            return Err("worktree must be a boolean".into());
        }
        let isolation = if edit && worker["worktree"] == true {
            let dir = active_team.as_deref().ok_or("worktree edits require an active team")?;
            let id = worker["worker_id"].as_str().filter(|id| {
                (1..=48).contains(&id.len())
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            }).ok_or("worktree edits require a valid worker_id")?;
            if !ids.insert(id.to_ascii_lowercase()) {
                return Err("duplicate worktree worker_id".into());
            }
            Some((crate::team::mission_id(dir)?, id))
        } else {
            None
        };
        let sequential = edit && isolation.is_none();
        let run = move || {
            let result = (|| {
                if access.cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                let tree = isolation.map(|(mission, id)| crate::worktree::ensure(root, &mission, id)).transpose()?;
                delegate(access, kind, target, key, tree.as_deref().unwrap_or(root), task, team_pin)
            })();
            match result {
                Ok(report) => json!({"index":idx,"kind":kind_str,"report":serde_json::from_str::<Value>(&report).unwrap_or(json!(report))}),
                Err(error) => json!({"index":idx,"kind":kind_str,"error":error}),
            }
        };
        if sequential {
            main_edits.push(run);
        } else {
            parallel.push(run);
        }
    }
    thread::scope(|scope| {
        let handles: Vec<_> = parallel.into_iter().map(|run| scope.spawn(run)).collect();
        for handle in handles {
            reports.push(handle.join().expect("swarm worker"));
        }
    });
    reports.extend(main_edits.into_iter().map(|run| run()));
    reports.sort_by_key(|report| report["index"].as_u64());
    Ok(json!({"workers":reports}).to_string())
}

fn inject_team_board(messages: &mut Vec<Value>, dir: &Path, pinned_gen: u64) -> Result<(), String> {
    let block = crate::team::pin_prompt(dir, pinned_gen)?;
  if block.trim().is_empty() {
        return Ok(());
    }
    let Some(user) = messages
        .iter_mut()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
    else {
        return Ok(());
    };
    let prior = user.get("content").and_then(Value::as_str).unwrap_or("");
    user["content"] = json!(format!("{prior}\n\n{block}"));
    Ok(())
}

fn delegate(
    access: &ToolAccess<'_>,
    kind: DelegateKind,
    provider: &crate::provider::Provider,
    bearer: Option<&str>,
    root: &std::path::Path,
    task: &str,
    team_pin: Option<(PathBuf, u64)>,
) -> Result<String, String> {
    let (cancel, tx) = (access.cancel, access.tx);
    let (mut messages, mut schemas, label) = match kind {
        DelegateKind::Edit => (
            crate::implementation::messages(task)?,
            crate::implementation::schemas(),
            "implementation",
        ),
        DelegateKind::Explore => (
            crate::delegate::explore::messages(task)?,
            crate::delegate::explore::schemas(),
            "explore",
        ),
        DelegateKind::Review => (
            crate::delegation::messages(task)?,
            crate::delegation::schemas(),
            "review",
        ),
    };
    filter_schemas(
        &mut schemas,
        access.policy,
        access.plan_path.as_deref(),
    );
    if let Some((dir, pin)) = team_pin.as_ref() {
        inject_team_board(&mut messages, dir, *pin)?;
    }
    let mut remaining = 8;
    let mut board_seen = team_pin.as_ref().map(|(_, pin)| *pin).unwrap_or(0);
    let team_dir = team_pin.as_ref().map(|(dir, _)| dir.clone());
    for round in 0..=8 {
        let fitted = crate::context::fit(&messages, CONTEXT_LIMIT)?;
        let model = access.log.span(Event::ModelRound(round + 1));
        let response = (access.chat)(provider, &fitted, &schemas, bearer, cancel, &mut |_| {})?;
        drop(model);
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
            let allowed = match kind {
                DelegateKind::Edit => crate::implementation::allowed(&name),
                DelegateKind::Explore => crate::delegate::explore::allowed(&name),
                DelegateKind::Review => crate::delegation::allowed(&name),
            };
            if !allowed {
                return Err("reviewer requested a forbidden tool".into());
            }
            if remaining == 0 {
                return Err("review tool limit reached".into());
            }
            remaining -= 1;
            let approved = access.authorize(&schemas, Origin::Delegate(label), &name, &args)?;
            let tool_span = access.log.span(Event::Tool(&name));
            let result = if approved && matches!(kind, DelegateKind::Edit) && name == "edit_file" {
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                crate::tools::edit_with_checkpoint(root, &args).map(|(output, checkpoint)| {
                    if let Some(checkpoint) = checkpoint {
                        send_update(tx, cancel, Update::Checkpoint(checkpoint));
                    }
                    output
                })
            } else if approved {
                crate::tools::execute(root, &name, &args, cancel)
            } else {
                Err("denied".into())
            };
            drop(tool_span);
            let content = access.finish(approved, &name, &args, result);
            messages.push(json!({"role":"tool","tool_call_id":id,"content":content}));
            if let Some(dir) = team_dir.as_deref() {
                if let Ok((delta, revision)) = crate::team::checkpoint_delta(dir, board_seen) {
                    if !delta.trim().is_empty() {
                        messages.push(json!({
                            "role":"system",
                            "content": format!("Team board updates since revision {board_seen}:\n{delta}")
                        }));
                    }
                    board_seen = revision;
                }
            }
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

const MAX_PARALLEL_READONLY: usize = 4;

fn is_readonly_tool(name: &str) -> bool {
    matches!(
        name,
        "list_files" | "read_file" | "search_workspace" | "git_status" | "git_diff"
    )
}

fn parallel_readonly_batch<T, R, F>(jobs: &[T], run: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if jobs.is_empty() {
        return Vec::new();
    }
    let workers = jobs.len().min(MAX_PARALLEL_READONLY);
    let run = &run;
    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    (worker..jobs.len())
                        .step_by(workers)
                        .map(|idx| (idx, run(&jobs[idx])))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut indexed = Vec::with_capacity(jobs.len());
        for handle in handles {
            indexed.extend(handle.join().unwrap_or_else(|_| panic!("readonly worker")));
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        indexed.into_iter().map(|(_, result)| result).collect()
    })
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

pub(super) fn send_update(
    tx: &SyncSender<Update>,
    cancel: &AtomicBool,
    mut update: Update,
) -> bool {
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

pub(super) fn send_final(tx: &SyncSender<Update>, cancel: &AtomicBool, mut update: Update) -> bool {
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
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    #[test]
    fn swarm_overlaps_readers_and_preserves_input_order() {
        static STARTED: Mutex<usize> = Mutex::new(0);
        static READY: std::sync::Condvar = std::sync::Condvar::new();
        let (tx, _rx) = sync_channel(4);
        let access = ToolAccess {
            log: RunLog::default(),
            chat: |_, _, _, _, _, _| {
                let mut count = STARTED.lock().unwrap();
                *count += 1;
                READY.notify_all();
                let (count, _) = READY
                    .wait_timeout_while(count, Duration::from_secs(3), |n| *n < 2)
                    .unwrap();
                if *count < 2 {
                    return Err("workers did not overlap".into());
                }
                Ok(json!({"content":"done"}))
            },
            policy: Policy { mode: crate::policy::Mode::Agent, approval: Approval::Bypass },
            gate: &Gate::new(),
            tx: &tx,
            cancel: &AtomicBool::new(false),
            rules: PermissionRules::default(),
            hooks: Hooks::default(),
            plan_path: None,
            approval_serial: None,
        };
        let args = json!({"workers":[
            {"kind":"edit","task":"change"},
            {"kind":"review","task":"check"},
            {"kind":"explore","task":"map"}
        ]});
        let provider = crate::provider::Provider::new("https://example.org", "fake").unwrap();
        let mut budget = 3;
        let output = delegate_swarm(
            &access, &args, &mut budget, &None, None, None, &provider, None, Path::new("."),
        ).unwrap();
        let output: Value = serde_json::from_str(&output).unwrap();
        for (idx, worker) in output["workers"].as_array().unwrap().iter().enumerate() {
            assert_eq!(worker["index"], idx);
            assert!(worker["report"].is_object(), "{worker}");
        }
        assert_eq!(budget, 0);
    }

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
            ToolAccess {
                log: RunLog::default(),
                chat: |_, _, _, _, _, _| unreachable!(),
                policy,
                gate: &gate,
                tx: &tx,
                cancel: &cancel,
                rules: PermissionRules::default(),
                hooks: Hooks::default(),
                plan_path: None,
                approval_serial: None,
            }
            .authorize(schemas, Origin::Delegate("worker"), name, &Value::Null)
        };
        assert_eq!(check(auto, &edit, "edit_file"), Ok(true));
        assert_eq!(check(auto, &review, "edit_file"), Ok(false));
        assert_eq!(check(plan, &edit, "edit_file"), Ok(false));
        assert_eq!(check(plan, &review, "read_file"), Ok(true));
        assert_eq!(check(plan, &[], "read_file"), Ok(false));
        assert_eq!(check(auto, &edit, "terminal"), Ok(false));
        let mut filtered = edit.clone();
        filter_schemas(&mut filtered, plan, None);
        assert_eq!(filtered, review);
        cancel.store(true, Ordering::SeqCst);
        assert!(check(auto, &edit, "edit_file").is_err());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn plan_mode_allows_only_read_only_browser_mcp_tools() {
        use crate::policy::{Approval, Mode, Policy};
        let (tx, rx) = sync_channel(4);
        let gate = Gate::new();
        let cancel = AtomicBool::new(false);
        let schemas = vec![
            json!({"type":"function","function":{"name":"mcp_0_browser_navigate"}}),
            json!({"type":"function","function":{"name":"mcp_1_browser_click"}}),
            json!({"type":"function","function":{"name":"mcp_2_other"}}),
        ];
        let plan = Policy {
            mode: Mode::Plan,
            approval: Approval::Bypass,
        };
        let check = |name, tool| {
            ToolAccess {
                log: RunLog::default(),
                chat: |_, _, _, _, _, _| unreachable!(),
                policy: plan,
                gate: &gate,
                tx: &tx,
                cancel: &cancel,
                rules: PermissionRules::default(),
                hooks: Hooks::default(),
                plan_path: None,
                approval_serial: None,
            }
            .authorize(&schemas, Origin::Mcp { server: "pw", tool }, name, &json!({}))
        };
        assert_eq!(check("mcp_0_browser_navigate", "browser_navigate"), Ok(true));
        assert_eq!(check("mcp_1_browser_click", "browser_click"), Ok(false));
        assert_eq!(check("mcp_2_other", "other"), Ok(false));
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

    #[test]
    fn readonly_classification_and_parallel_batch_preserve_order() {
        for name in ["list_files", "read_file", "search_workspace", "git_status", "git_diff"] {
            assert!(is_readonly_tool(name), "{name}");
        }
        for name in ["edit_file", "terminal", "git_stage_file", "web_search", "mcp_0_x"] {
            assert!(!is_readonly_tool(name), "{name}");
        }

        use std::sync::atomic::AtomicUsize;
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let jobs: Vec<usize> = (0..10).collect();
        let results = parallel_readonly_batch(&jobs, |&idx| {
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            if idx % 3 == 0 {
                thread::sleep(Duration::from_millis(5));
            }
            active.fetch_sub(1, Ordering::SeqCst);
            format!("result-{idx}")
        });
        let expected: Vec<String> = (0..10).map(|idx| format!("result-{idx}")).collect();
        assert_eq!(results, expected);
        assert!(peak.load(Ordering::SeqCst) <= MAX_PARALLEL_READONLY);
    }
}
