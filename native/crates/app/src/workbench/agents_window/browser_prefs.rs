//! Workspace-persisted default browser MCP server and user-config bootstrap.
use super::interaction::trusted_root;
use super::Workbench;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) const DEFAULT_MCP_KEY: &str = "agents.mcp.default_server";
const EXTRA_MCP_KEY: &str = "agents.mcp.extra_servers";
const MAX_MCP_SERVERS: usize = 4;

const BROWSER_TEMPLATE: &str = r#"{
  "mcpServers": {
    "fast-playwright": {
      "command": "npx",
      "args": [
        "-y",
        "@tontoko/fast-playwright-mcp@latest",
        "--tool-profile=adaptive"
      ]
    }
  }
}"#;

pub(super) fn read_default(w: &Workbench) -> Option<String> {
    let name = w.workspace_storage.lock().unwrap().get(DEFAULT_MCP_KEY)?.to_owned();
    let root = trusted_root(w)?;
    let servers = rscode_agent::mcp::servers_for(Some(&root));
    servers.iter().any(|s| s == &name).then_some(name)
}

pub(super) fn read_extra(w: &Workbench) -> Vec<String> {
    let root = match trusted_root(w) {
        Some(r) => r,
        None => return Vec::new(),
    };
    let all: std::collections::BTreeSet<_> = rscode_agent::mcp::servers_for(Some(&root)).into_iter().collect();
    let default = read_default(w);
    let extra = {
        let storage = w.workspace_storage.lock().unwrap();
        storage.get(EXTRA_MCP_KEY).map(|s| s.to_owned())
    };
    let Some(extra) = extra else {
        return Vec::new();
    };
    extra
        .split(',')
        .filter_map(|part| {
            let name = part.trim().to_owned();
            (!name.is_empty() && all.contains(&name) && default.as_deref() != Some(name.as_str()))
                .then_some(name)
        })
        .take(MAX_MCP_SERVERS.saturating_sub(1))
        .collect()
}

pub(super) fn set_extra(w: &Workbench, names: &[String]) {
    let root = match trusted_root(w) {
        Some(r) => r,
        None => return,
    };
    let all: std::collections::BTreeSet<_> = rscode_agent::mcp::servers_for(Some(&root)).into_iter().collect();
    let default = read_default(w);
    let joined: String = names
        .iter()
        .filter(|name| all.contains(*name) && default.as_deref() != Some(name.as_str()))
        .take(MAX_MCP_SERVERS.saturating_sub(1))
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let mut storage = w.workspace_storage.lock().unwrap();
    if joined.is_empty() {
        storage.delete(EXTRA_MCP_KEY);
    } else {
        storage.set(EXTRA_MCP_KEY, joined);
    }
}

pub(super) fn toggle_extra(w: &Workbench, server: &str, on: bool) {
    let mut extra = read_extra(w);
    if on {
        if !extra.iter().any(|s| s == server) && extra.len() < MAX_MCP_SERVERS.saturating_sub(1) {
            extra.push(server.to_owned());
        }
    } else {
        extra.retain(|s| s != server);
    }
    set_extra(w, &extra);
}

pub(super) fn set_default(w: &Workbench, server: Option<&str>) {
    let mut storage = w.workspace_storage.lock().unwrap();
    match server {
        Some(name) => {
            storage.set(DEFAULT_MCP_KEY, name.into());
        }
        None => {
            storage.delete(DEFAULT_MCP_KEY);
        }
    }
}

/// Primary default plus optional comma-separated extras from workspace storage.
pub(super) fn read_enabled_servers(w: &Workbench) -> Vec<String> {
    let root = match trusted_root(w) {
        Some(r) => r,
        None => return Vec::new(),
    };
    let all: std::collections::BTreeSet<_> = rscode_agent::mcp::servers_for(Some(&root))
        .into_iter()
        .collect();
    let mut out = Vec::new();
    let mut push = |name: String| {
        if all.contains(&name) && !out.contains(&name) && out.len() < MAX_MCP_SERVERS {
            out.push(name);
        }
    };
    if let Some(name) = read_default(w) {
        push(name);
    }
    if let Some(extra) = w.workspace_storage.lock().unwrap().get(EXTRA_MCP_KEY) {
        for part in extra.split(',') {
            let name = part.trim().to_owned();
            if !name.is_empty() {
                push(name);
            }
        }
    }
    out
}

pub(super) fn pick_browser_server(servers: &[String]) -> Option<String> {
    servers
        .iter()
        .find(|name| name.eq_ignore_ascii_case("fast-playwright"))
        .or_else(|| servers.iter().find(|name| name.to_ascii_lowercase().contains("playwright")))
        .cloned()
}

fn grok_mcp_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".grok/mcp.json"))
}

fn merge_mcp_file(path: &Path, patch: &Value) -> Result<(), String> {
    let mut doc: Value = if path.is_file() {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|_| "Invalid existing mcp.json".to_string())?
    } else {
        json!({ "mcpServers": {} })
    };
    if !doc.get("mcpServers").and_then(Value::as_object).is_some() {
        doc["mcpServers"] = json!({});
    }
    let target = doc["mcpServers"].as_object_mut().ok_or("Invalid mcp.json")?;
    let Some(patch_servers) = patch.get("mcpServers").and_then(Value::as_object) else {
        return Err("Invalid browser template".into());
    };
    for (key, value) in patch_servers {
        target.insert(key.clone(), value.clone());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn enable_browser_automation() -> Result<PathBuf, String> {
    let path = grok_mcp_path().ok_or_else(|| "HOME not set".to_string())?;
    let template: Value = serde_json::from_str(BROWSER_TEMPLATE).map_err(|e| e.to_string())?;
    merge_mcp_file(&path, &template)?;
    Ok(path)
}