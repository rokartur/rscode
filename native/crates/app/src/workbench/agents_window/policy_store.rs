//! Persist per-session agent policy in workspace storage (embedded ↔ standalone sync).
use super::Workbench;
use rscode_agent::policy::{Approval, Mode, Policy};
use std::path::{Path, PathBuf};

const PREFIX: &str = "agents.policy.v1.";

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    mode: String,
    approval: String,
    root: Option<String>,
}

fn root_key(root: &Option<PathBuf>) -> Option<String> {
    root.as_ref().map(|p| p.to_string_lossy().into_owned())
}

pub(super) fn session_directory(w: &Workbench, session: &str) -> Option<PathBuf> {
    let key = format!("{PREFIX}{session}");
    let storage = w.workspace_storage.lock().unwrap();
    let stored: Stored = serde_json::from_str(storage.get(&key)?).ok()?;
    stored.root.map(PathBuf::from)
}

pub(super) fn load(w: &Workbench, session: &str, root: &Option<PathBuf>) -> Option<Policy> {
    let key = format!("{PREFIX}{session}");
    let storage = w.workspace_storage.lock().unwrap();
    let raw = storage.get(&key)?.to_owned();
    drop(storage);
    let stored: Stored = serde_json::from_str(&raw).ok()?;
    if stored.root != root_key(root) {
        return None;
    }
    Some(Policy {
        mode: parse_mode(&stored.mode)?,
        approval: parse_approval(&stored.approval)?,
    })
}

pub(super) fn save(w: &Workbench, session: &str, root: &Option<PathBuf>, policy: Policy) {
    let key = format!("{PREFIX}{session}");
    let stored = Stored {
        mode: mode_name(policy.mode).into(),
        approval: approval_name(policy.approval).into(),
        root: root_key(root),
    };
    if let Ok(json) = serde_json::to_string(&stored) {
        w.workspace_storage.lock().unwrap().set(&key, json);
    }
}

pub(super) fn clear(w: &Workbench, session: &str) {
    w.workspace_storage
        .lock()
        .unwrap()
        .delete(&format!("{PREFIX}{session}"));
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Agent => "agent",
        Mode::Edit => "edit",
        Mode::Plan => "plan",
    }
}

fn approval_name(approval: Approval) -> &'static str {
    match approval {
        Approval::Ask => "ask",
        Approval::AutoEdits => "auto_edits",
        Approval::Auto => "auto",
        Approval::Bypass => "bypass",
    }
}

fn parse_mode(name: &str) -> Option<Mode> {
    match name {
        "agent" => Some(Mode::Agent),
        "edit" => Some(Mode::Edit),
        "plan" => Some(Mode::Plan),
        _ => None,
    }
}

fn parse_approval(name: &str) -> Option<Approval> {
    match name {
        "ask" => Some(Approval::Ask),
        "auto_edits" => Some(Approval::AutoEdits),
        "auto" => Some(Approval::Auto),
        "bypass" => Some(Approval::Bypass),
        _ => None,
    }
}

#[allow(dead_code)]
pub(super) fn plan_path(w: &Workbench, session: &str, root: &Path) -> PathBuf {
    let key = format!("agents.plan_path.{session}");
    if let Some(path) = w.workspace_storage.lock().unwrap().get(&key) {
        let p = PathBuf::from(path);
        if p.is_absolute() {
            return p;
        }
        return root.join(p);
    }
    root.join(".rscode/agents/plan.md")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mode_roundtrip() {
        for mode in [Mode::Agent, Mode::Edit, Mode::Plan] {
            assert_eq!(parse_mode(mode_name(mode)), Some(mode));
        }
        assert_eq!(parse_mode("unknown"), None);
    }

    #[test]
    fn parse_approval_roundtrip() {
        for approval in [Approval::Ask, Approval::AutoEdits, Approval::Bypass, Approval::Auto] {
            assert_eq!(parse_approval(approval_name(approval)), Some(approval));
        }
        assert_eq!(parse_approval("unknown"), None);
    }
}