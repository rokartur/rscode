//! Goal mode: persisted acceptance criteria and iteration budget for circular runs.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_MAX_ITERATIONS: u32 = 32;
const GOAL_FILE: &str = "goal.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GoalMode {
    #[default]
    VerifyLoop,
    ImplementThenStabilize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GoalPhase {
    #[default]
    Implement,
    Stabilize,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub iteration: u32,
    pub note: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub exit_ok: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    pub objective: String,
    pub criteria: Vec<String>,
    pub mode: GoalMode,
    pub phase: GoalPhase,
    pub iteration: u32,
    pub max_iterations: u32,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
}

fn goal_path(dir: &Path) -> PathBuf {
    dir.join(GOAL_FILE)
}

pub fn goal_dir(workspace: &Path, goal_id: &str) -> PathBuf {
    let id = goal_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
        .take(64)
        .collect::<String>();
    let id = if id.is_empty() { "goal".into() } else { id };
    workspace.join(".rustcoderagent").join("goals").join(id)
}

pub fn start(
    dir: &Path,
    objective: &str,
    criteria: Vec<String>,
    mode: GoalMode,
    max_iterations: Option<u32>,
) -> Result<State, String> {
    let objective = objective.trim();
    if objective.is_empty() {
        return Err("objective must not be blank".into());
    }
    let criteria: Vec<String> = criteria
        .into_iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .take(32)
        .collect();
    if criteria.is_empty() {
        return Err("at least one acceptance criterion is required".into());
    }
    let state = State {
        objective: objective.chars().take(4_000).collect(),
        criteria,
        mode,
        phase: GoalPhase::Implement,
        iteration: 0,
        max_iterations: max_iterations
            .unwrap_or(DEFAULT_MAX_ITERATIONS)
            .clamp(1, 128),
        evidence: Vec::new(),
    };
    save(dir, &state)?;
    Ok(state)
}

pub fn load(dir: &Path) -> Result<State, String> {
    let bytes = fs::read(goal_path(dir)).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

pub fn save(dir: &Path, state: &State) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(".goal.json.tmp");
    let json = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(tmp, goal_path(dir)).map_err(|e| e.to_string())
}

pub fn record_iteration(
    dir: &Path,
    note: &str,
    command: Option<&str>,
    exit_ok: Option<bool>,
) -> Result<State, String> {
    let mut state = load(dir)?;
    if state.phase == GoalPhase::Done {
        return Err("goal already complete".into());
    }
    if state.iteration >= state.max_iterations {
        return Err("goal iteration budget exhausted".into());
    }
    state.iteration += 1;
    state.evidence.push(Evidence {
        iteration: state.iteration,
        note: note.chars().take(4_000).collect(),
        command: command.map(|c| c.chars().take(500).collect()),
        exit_ok,
    });
    save(dir, &state)?;
    Ok(state)
}

pub fn advance_phase(dir: &Path) -> Result<State, String> {
    let mut state = load(dir)?;
    state.phase = match (state.mode, state.phase) {
        (_, GoalPhase::Done) => return Err("goal already complete".into()),
        (GoalMode::ImplementThenStabilize, GoalPhase::Implement) => GoalPhase::Stabilize,
        _ => return finish(dir, state),
    };
    save(dir, &state)?;
    Ok(state)
}

pub fn mark_complete(dir: &Path) -> Result<State, String> {
    finish(dir, load(dir)?)
}

fn finish(dir: &Path, mut state: State) -> Result<State, String> {
    if state.mode == GoalMode::ImplementThenStabilize && state.phase == GoalPhase::Implement {
        return Err("advance to stabilize before completing the goal".into());
    }
    if !remaining_criteria(&state).is_empty() {
        return Err("record evidence for all criteria before completing the goal".into());
    }
    state.phase = GoalPhase::Done;
    save(dir, &state)?;
    Ok(state)
}

pub fn remaining_criteria(state: &State) -> Vec<&str> {
    let notes: Vec<_> = state
        .evidence
        .iter()
        .map(|ev| ev.note.to_ascii_lowercase())
        .collect();
    state
        .criteria
        .iter()
        .map(String::as_str)
        .filter(|criterion| {
            let needle = criterion.to_ascii_lowercase();
            !notes.iter().any(|note| note.contains(&needle))
        })
        .collect()
}

pub use advance_phase as goal_advance_phase;
pub use load as goal_load;
pub use record_iteration as goal_record_iteration;
pub use save as goal_save;
pub use start as goal_start;

pub fn goal_status(dir: &Path) -> Result<String, String> {
    status(dir).map(|value| value.to_string())
}

pub fn status(dir: &Path) -> Result<serde_json::Value, String> {
    let state = load(dir)?;
    let remaining = remaining_criteria(&state);
    let complete = remaining.is_empty()
        && (state.mode == GoalMode::VerifyLoop || state.phase == GoalPhase::Done);
    let iterations_left = state.max_iterations.saturating_sub(state.iteration);
    Ok(serde_json::json!({
        "objective": state.objective,
        "mode": state.mode,
        "phase": state.phase,
        "iteration": state.iteration,
        "max_iterations": state.max_iterations,
        "iterations_left": iterations_left,
        "remaining_criteria": remaining,
        "complete": complete,
        "suggest": if complete {
            "Call goal_complete or finish the turn."
        } else if iterations_left == 0 {
            "Iteration budget exhausted; revise goal or report blockers."
        } else if state.mode == GoalMode::ImplementThenStabilize && state.phase == GoalPhase::Implement {
            "Implement against remaining criteria, then goal_advance_phase when functional work is done."
        } else {
            "Implement or test, record_iteration with evidence, re-check goal_status."
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_root() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("rscode_agent_goal_test_{n}"))
    }

    #[test]
    fn team_goal_requires_stabilization_and_note_evidence() {
        let team = temp_root();
        let _ = std::fs::remove_dir_all(&team);
        let dir = team.as_path();
        let initial = goal_start(
            dir,
            "Test",
            vec!["checks pass".into()],
            GoalMode::ImplementThenStabilize,
            None,
        )
        .unwrap();
        assert_eq!(initial.max_iterations, 32);
        assert_eq!(goal_load(dir).unwrap(), initial);
        assert!(dir.join("goal.json").is_file());
        assert_eq!(goal_advance_phase(dir).unwrap().phase, GoalPhase::Stabilize);
        goal_record_iteration(dir, "retry", Some("checks pass"), Some(false)).unwrap();
        assert!(goal_advance_phase(dir).is_err());
        let status: serde_json::Value = serde_json::from_str(&goal_status(dir).unwrap()).unwrap();
        assert_eq!(
            status["remaining_criteria"],
            serde_json::json!(["checks pass"])
        );
        assert_eq!(status["iterations_left"], 31);
        goal_record_iteration(dir, "checks pass", None, None).unwrap();
        assert_eq!(goal_advance_phase(dir).unwrap().phase, GoalPhase::Done);
        assert_eq!(super::status(dir).unwrap()["complete"], true);
        assert!(goal_record_iteration(dir, "extra", None, None).is_err());
    }

    #[test]
    fn budget_exhaustion_preserves_evidence() {
        let root = temp_root();
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.as_path();
        goal_start(
            dir,
            "Test",
            vec!["passed".into()],
            GoalMode::VerifyLoop,
            Some(1),
        )
        .unwrap();
        let last = goal_record_iteration(dir, "failed", Some("test"), Some(false)).unwrap();
        assert!(goal_record_iteration(dir, "passed", None, None).is_err());
        assert_eq!(goal_load(dir).unwrap(), last);
        assert_eq!(status(dir).unwrap()["iterations_left"], 0);
        assert_eq!(status(dir).unwrap()["complete"], false);
    }

    #[test]
    fn goal_lifecycle() {
        let root = temp_root();
        let _ = std::fs::remove_dir_all(&root);
        let dir = goal_dir(&root, "g1");
        assert_eq!(dir, root.join(".rustcoderagent/goals/g1"));
        start(
            &dir,
            "Add team tools",
            vec!["team.rs exists".into(), "tests pass".into()],
            GoalMode::VerifyLoop,
            Some(5),
        )
        .unwrap();
        record_iteration(&dir, "added team.rs", None, None).unwrap();
        let st = status(&dir).unwrap();
        assert!(!st["complete"].as_bool().unwrap());
        record_iteration(
            &dir,
            "team.rs exists and tests pass",
            Some("cargo test team"),
            Some(true),
        )
        .unwrap();
        mark_complete(&dir).unwrap();
        let st = status(&dir).unwrap();
        assert!(st["complete"].as_bool().unwrap());
    }
}
