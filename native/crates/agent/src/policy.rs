//! Immutable per-turn permissions. A trusted root is separately required by the runner.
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
        use Decision::*;
        let permitted = match name {
            "list_files" | "read_file" | "search_workspace" | "git_status" | "git_diff" => true,
            "edit_file" => self.mode != Mode::Plan,
            "delegate_review" | "web_search" | "bing_web_search" | "stack_overflow_search" => self.mode != Mode::Edit,
            "delegate_edit" | "git_stage_file" | "terminal" => self.mode == Mode::Agent,
            _ => false,
        };
        if !permitted {
            return Deny;
        }
        match (self.approval, name) {
            (Approval::Bypass, _) | (Approval::AutoEdits, "edit_file") => Allow,
            _ => Ask,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Approval::{AutoEdits, Bypass}, Decision::*, Mode::*, Policy};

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
            for name in ["delegate_review", "web_search", "bing_web_search", "stack_overflow_search"] {
                assert_eq!(policy.decision(name), if mode == Edit { Deny } else { Allow }, "{mode:?}: {name}");
            }
        }
    }
}
