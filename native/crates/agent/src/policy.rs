//! Immutable per-turn permissions. A trusted root is separately required by the runner.
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Agent,
    Edit,
    Plan,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Approval {
    #[default]
    Ask,
    AutoEdits,
    Bypass,
    /// Auto-review: local reads and read-only shell prefixes skip approval.
    /// Edits, network, delegation and other shell commands still prompt.
    Auto,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Policy {
    pub mode: Mode,
    pub approval: Approval,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    Deny,
    Ask,
    Allow,
}

impl Policy {
    pub(crate) fn decision(self, name: &str) -> Decision {
        self.decision_with_args(name, &serde_json::Value::Null)
    }

    /// Tool arguments matter for Auto terminal classification.
    pub(crate) fn decision_with_args(self, name: &str, args: &serde_json::Value) -> Decision {
        self.decision_with_plan(name, args, None)
    }

    pub(crate) fn decision_with_plan(
        self,
        name: &str,
        args: &serde_json::Value,
        plan_path: Option<&Path>,
    ) -> Decision {
        use Decision::*;
        let permitted = match name {
            "list_files" | "read_file" | "search_workspace" | "git_status" | "git_diff" => true,
            "edit_file" => match self.mode {
                Mode::Plan => plan_path.is_some_and(|plan| edit_targets_plan(args, plan)),
                _ => true,
            },
            "delegate_review"
            | "delegate_explore"
            | "delegate_swarm"
            | "web_search"
            | "bing_web_search"
            | "stack_overflow_search" => self.mode != Mode::Edit,
            "delegate_edit" | "git_stage_file" | "terminal" => self.mode == Mode::Agent,
            "team_begin" | "team_append" | "team_claim" | "goal_set" | "goal_record_iteration" | "goal_advance_phase"
            | "goal_complete" | "goal_autopilot" => self.mode == Mode::Agent,
            "team_read" | "goal_status" => self.mode != Mode::Edit,
            _ => false,
        };
        if !permitted {
            return Deny;
        }
        let base = match (self.approval, name) {
            (Approval::Bypass, _) | (Approval::AutoEdits, "edit_file") => Allow,
            _ => Ask,
        };
        crate::auto_review::apply_auto(self, name, args, base)
    }
}

fn edit_targets_plan(args: &serde_json::Value, plan: &Path) -> bool {
    let Some(raw) = args.get("path").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let edit = Path::new(raw);
    !edit.is_absolute() && edit.strip_prefix(".").unwrap_or(edit) == plan
}

#[cfg(test)]
mod tests {
    use super::{Approval::{AutoEdits, Bypass}, Decision::*, Mode::*, Policy};

    #[test]
    fn plan_permission_requires_the_full_workspace_relative_path() {
        let policy = Policy { mode: Plan, approval: Bypass };
        let plan = std::path::Path::new(".rscode/agents/plan.md");
        for (path, expected) in [(".rscode/agents/plan.md", Allow), ("./.rscode/agents/plan.md", Allow),
            ("plan.md", Deny), ("agents/plan.md", Deny), ("other/plan.md", Deny)] {
            assert_eq!(policy.decision_with_plan("edit_file", &serde_json::json!({"path":path}), Some(plan)), expected);
        }
    }

    #[test]
    fn defaults_ask_and_auto_only_accepts_edits() {
        for schema in crate::tools::schemas() {
            let name = schema["function"]["name"].as_str().unwrap();
            assert_eq!(Policy::default().decision(name), Ask);
            let auto = Policy { mode: Agent, approval: AutoEdits };
            assert_eq!(auto.decision(name), if name == "edit_file" { Allow } else { Ask });
        }
    }

    #[test]
    fn permission_auto_only_skips_local_reads_within_each_mode() {
        for mode in [Agent, Edit, Plan] {
            let policy = Policy { mode, approval: super::Approval::Auto };
            for name in ["list_files", "read_file", "search_workspace", "git_status", "git_diff"] {
                assert_eq!(policy.decision(name), Allow);
            }
            let plan = std::path::Path::new("plan.md");
            let on_plan = serde_json::json!({"path": "plan.md"});
            assert_eq!(
                policy.decision_with_plan("edit_file", &on_plan, Some(plan)),
                if mode == Plan { Ask } else { Ask }
            );
            assert_eq!(policy.decision("edit_file"), if mode == Plan { Deny } else { Ask });
            for name in ["terminal", "git_stage_file", "delegate_edit"] {
                assert_eq!(policy.decision(name), if mode == Agent { Ask } else { Deny });
            }
            for name in [
                "delegate_review",
                "delegate_explore",
                "delegate_swarm",
                "team_read",
                "goal_status",
                "web_search",
                "bing_web_search",
                "stack_overflow_search",
            ] {
                assert_eq!(policy.decision(name), if mode == Edit { Deny } else { Ask });
            }
            for name in [
                "team_begin",
                "team_append",
                "team_claim",
                "goal_set",
                "goal_record_iteration",
                "goal_advance_phase",
                "goal_complete",
            ] {
                assert_eq!(policy.decision(name), if mode == Agent { Ask } else { Deny });
            }
            assert_eq!(policy.decision("unknown"), Deny);
        }
    }

    #[test]
    fn auto_allows_read_only_terminal_commands() {
        let policy = Policy {
            mode: Agent,
            approval: super::Approval::Auto,
        };
        assert_eq!(
            policy.decision_with_args(
                "terminal",
                &serde_json::json!({"command":"git status -sb"})
            ),
            Allow
        );
        for command in ["cargo check -p agent", "cargo test", "cat notes", "rg -n query notes"] {
            assert_eq!(policy.decision_with_args("terminal", &serde_json::json!({"command":command})), Ask);
        }
        assert_eq!(
            policy.decision_with_args(
                "terminal",
                &serde_json::json!({"command":"curl example.com"})
            ),
            Ask
        );
    }

    #[test]
    fn agent_bypass_skips_prompts_for_all_builtin_tools() {
        let policy = Policy { mode: Agent, approval: Bypass };
        for schema in crate::tools::schemas() {
            let name = schema["function"]["name"].as_str().unwrap();
            assert_eq!(policy.decision(name), Allow, "{name}");
        }
    }

    #[test]
    fn bypass_never_expands_capabilities() {
        for mode in [Plan, Edit, Agent] {
            let policy = Policy { mode, approval: Bypass };
            assert_eq!(policy.decision("read_file"), Allow);
            assert_eq!(policy.decision("shell"), Deny);
            assert_eq!(policy.decision("edit_file"), if mode == Plan { Deny } else { Allow });
            for name in ["terminal", "delegate_edit", "git_stage_file"] {
                assert_eq!(policy.decision(name), if mode == Agent { Allow } else { Deny }, "{mode:?}: {name}");
            }
            for name in [
                "delegate_review",
                "delegate_explore",
                "delegate_swarm",
                "team_read",
                "goal_status",
                "web_search",
                "bing_web_search",
                "stack_overflow_search",
            ] {
                assert_eq!(policy.decision(name), if mode == Edit { Deny } else { Allow }, "{mode:?}: {name}");
            }
            for name in [
                "team_begin",
                "team_append",
                "team_claim",
                "goal_set",
                "goal_record_iteration",
                "goal_advance_phase",
                "goal_complete",
            ] {
                assert_eq!(policy.decision(name), if mode == Agent { Allow } else { Deny }, "{mode:?}: {name}");
            }
        }
    }
}
