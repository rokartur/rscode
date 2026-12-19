//! Heuristic classifier for [`crate::policy::Approval::Auto`]: local reads and
//! read-only shell prefixes auto-approve; everything else still prompts.

use crate::policy::{Approval, Decision, Mode, Policy};
use crate::shell_safety::terminal_read_only;
use serde_json::Value;

const LOCAL_READS: &[&str] = &[
    "list_files",
    "read_file",
    "search_workspace",
    "git_status",
    "git_diff",
];

/// When `policy.approval` is [`Approval::Auto`], returns whether the tool should
/// skip the approval gate. `None` means Auto does not apply (caller uses other rules).
pub(crate) fn auto_allows(policy: Policy, name: &str, args: &Value) -> Option<bool> {
    if policy.approval != Approval::Auto {
        return None;
    }
    let permitted = match name {
        "list_files" | "read_file" | "search_workspace" | "git_status" | "git_diff" => true,
        "edit_file" => policy.mode != Mode::Plan,
        "delegate_review"
        | "delegate_explore"
        | "web_search"
        | "bing_web_search"
        | "stack_overflow_search" => policy.mode != Mode::Edit,
        "delegate_edit" | "git_stage_file" | "terminal" => policy.mode == Mode::Agent,
        _ => false,
    };
    if !permitted {
        return Some(false);
    }
    if LOCAL_READS.contains(&name) {
        return Some(true);
    }
    if name == "terminal" {
        let command = args.get("command").and_then(Value::as_str).unwrap_or("");
        let words: Vec<&str> = command
            .split([' ', '\t'])
            .filter(|w| !w.is_empty())
            .collect();
        return Some(terminal_read_only(&words));
    }
    Some(false)
}

/// Merge Auto classification into the base [`Policy::decision`] outcome.
pub(crate) fn apply_auto(policy: Policy, name: &str, args: &Value, base: Decision) -> Decision {
    match auto_allows(policy, name, args) {
        Some(true) => Decision::Allow,
        Some(false) if base == Decision::Ask => Decision::Ask,
        None => base,
        Some(false) => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Approval::Auto, Decision::*, Mode::*};

    #[test]
    fn auto_allows_local_reads_in_every_mode() {
        let policy = Policy {
            mode: Edit,
            approval: Auto,
        };
        for name in LOCAL_READS {
            assert_eq!(auto_allows(policy, name, &Value::Null), Some(true));
        }
    }

    #[test]
    fn auto_denies_writes_and_network_without_prompt_shortcut() {
        let policy = Policy {
            mode: Agent,
            approval: Auto,
        };
        assert_eq!(auto_allows(policy, "edit_file", &Value::Null), Some(false));
        assert_eq!(auto_allows(policy, "web_search", &Value::Null), Some(false));
        assert_eq!(
            auto_allows(
                policy,
                "terminal",
                &serde_json::json!({"command":"rm -rf /"})
            ),
            Some(false)
        );
        assert_eq!(
            auto_allows(
                policy,
                "terminal",
                &serde_json::json!({"command":"git status -sb"})
            ),
            Some(true)
        );
    }

    #[test]
    fn auto_respects_mode_capabilities() {
        let auto = Policy {
            mode: Plan,
            approval: Auto,
        };
        assert_eq!(auto_allows(auto, "edit_file", &Value::Null), Some(false));
        assert_eq!(auto_allows(auto, "terminal", &Value::Null), Some(false));
    }
}