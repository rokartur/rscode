//! Per-run rules for trusted workspaces. Workspace entries replace identical
//! selectors; distinct overlapping selectors resolve deny > ask > allow.
use crate::policy::Decision::{self, Allow, Ask, Deny};
use crate::settings::{read_agent_config, user_config_path};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const LIMIT: usize = 64;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileRules {
    allow: Vec<String>,
    ask: Vec<String>,
    deny: Vec<String>,
}

#[derive(Clone, Default)]
pub(crate) struct PermissionRules {
    tools: HashMap<String, Decision>,
    commands: HashMap<Vec<String>, Decision>,
}

impl PermissionRules {
    pub(crate) fn load(root: &Path) -> Result<Self, String> {
        let mut rules = Self::default();
        let workspace = root.join(".rustcoderagent/permissions.json");
        for path in user_config_path("permissions.json")
            .into_iter()
            .chain([workspace])
        {
            if let Some(data) = read_agent_config(&path)? {
                rules
                    .merge(&data)
                    .map_err(|reason| format!("Invalid {}: {reason}", path.display()))?;
            }
        }
        Ok(rules)
    }

    fn merge(&mut self, data: &[u8]) -> Result<(), &'static str> {
        if !data.trim_ascii_start().starts_with(b"{") {
            return Err("expected a JSON object");
        }
        let file: FileRules = serde_json::from_slice(data)
            .map_err(|_| "expected allow, ask and deny arrays of strings")?;
        // Stronger decisions overwrite weaker ones within this layer only.
        for (decision, entries) in [(Allow, file.allow), (Ask, file.ask), (Deny, file.deny)] {
            if entries.len() > LIMIT {
                return Err("maximum 64 rules per list");
            }
            for entry in entries {
                let prefix = entry
                    .strip_prefix("terminal:")
                    .or_else(|| entry.strip_prefix("Shell(")?.strip_suffix(')'));
                let words: Vec<_> = prefix.unwrap_or(&entry).split_ascii_whitespace().collect();
                if crate::shell_safety::matches_command_rule(&words) {
                    self.commands
                        .insert(words.into_iter().map(str::to_owned).collect(), decision);
                } else if prefix.is_none()
                    && !entry.is_empty()
                    && entry
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                {
                    self.tools.insert(entry, decision);
                } else {
                    return Err("expected a tool name or a supported command prefix");
                }
            }
        }
        for decision in [Allow, Ask, Deny] {
            let all = self.tools.values().chain(self.commands.values());
            if all.filter(|&&d| d == decision).count() > LIMIT {
                return Err("maximum 64 merged rules per list");
            }
        }
        Ok(())
    }

    pub(crate) fn decision(&self, name: &str, args: &Value) -> Option<Decision> {
        // An exact terminal rule covers the whole tool. Command rules only
        // match complete tokens, never e.g. ls in lsof or git log in git login.
        let mut result = self.tools.get(name).copied();
        if name != "terminal" || self.commands.is_empty() || result == Some(Deny) {
            return result;
        }
        let Some(command) = args["command"].as_str() else {
            return result;
        };
        let words: Vec<_> = command
            .split([' ', '\t'])
            .filter(|w| !w.is_empty())
            .collect();
        // Extra options cannot grant access or erase a matching restriction.
        let safe = crate::shell_safety::matches_command_rule(&words);
        for (prefix, &decision) in &self.commands {
            if words
                .get(..prefix.len())
                .is_some_and(|s| s == prefix.as_slice())
            {
                match decision {
                    Deny => return Some(Deny),
                    Ask => result = Some(Ask),
                    Allow if safe => {
                        result.get_or_insert(Allow);
                    }
                    Allow => {}
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn permission_layers_override_same_selector_and_resolve_conflicts() {
        let mut rules = PermissionRules::default();
        rules
            .merge(br#"{"deny":["read_file", "Shell(git status)"],"allow":["list_files"]}"#)
            .unwrap();
        rules
            .merge(
                br#"{
            "allow":["read_file", "terminal:git status", "edit_file"],
            "ask":["terminal", "edit_file"],"deny":["git diff", "edit_file"]
        }"#,
            )
            .unwrap();
        assert_eq!(rules.decision("read_file", &Value::Null), Some(Allow));
        assert_eq!(rules.decision("read_file_extra", &Value::Null), None);
        assert_eq!(rules.decision("list_files", &Value::Null), Some(Allow));
        assert_eq!(rules.decision("edit_file", &Value::Null), Some(Deny));
        assert_eq!(
            rules.decision("terminal", &json!({"command":"git status"})),
            Some(Ask)
        );
        assert_eq!(
            rules.decision("terminal", &json!({"command":"git diff"})),
            Some(Deny)
        );
    }

    #[test]
    fn permission_commands_check_tokens_and_the_whole_command() {
        let mut rules = PermissionRules::default();
        rules.merge(br#"{"allow":["Shell(git status)","Shell(cargo test)","terminal:git diff","git log","pwd","ls","rg","cat src/lib.rs"]}"#).unwrap();
        let check = |cmd: &str| rules.decision("terminal", &json!({"command":cmd}));
        for cmd in [
            "git  status -sb",
            "cargo test -p app --lib",
            "git diff --stat",
            "git log --oneline -n 4",
            "pwd",
            "ls -la",
            "rg -n word src",
            "cat src/lib.rs",
        ] {
            assert_eq!(check(cmd), Some(Allow), "{cmd}");
        }
        for cmd in [
            "git statusx",
            "cargo test --config other",
            "cargo check",
            "git log --output=file",
            "git diff --ext-diff",
            "git status && pwd",
            "pwd\nls",
            "ls >out",
            "ls $(pwd)",
            "lsof",
            "rg --pre=sh",
            "cat src/lib.rs.bak",
            "cat src/lib.rs ../file",
        ] {
            assert_eq!(check(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn permission_restrictive_prefix_still_applies_with_extra_flags() {
        let mut rules = PermissionRules::default();
        rules
            .merge(br#"{"allow":["terminal"],"deny":["Shell(git log)"],"ask":["terminal:rg"]}"#)
            .unwrap();
        let check = |cmd: &str| rules.decision("terminal", &json!({"command":cmd}));
        assert_eq!(check("git log --output=file"), Some(Deny));
        assert_eq!(check("rg --pre=filter"), Some(Ask));
        assert_eq!(check("pwd"), Some(Allow));
    }

    #[test]
    fn permission_schema_is_bounded_and_string_only() {
        for invalid in [
            json!([]),
            json!({"allow":"ls"}),
            json!({"deny":[1]}),
            json!({"ask":[{}]}),
            json!({"allow":["Shell(git push)"]}),
            json!({"allow":vec!["ls";65]}),
        ] {
            assert!(
                PermissionRules::default()
                    .merge(invalid.to_string().as_bytes())
                    .is_err()
            );
        }
        let mut rules = PermissionRules::default();
        let names: Vec<_> = (0..64).map(|i| format!("tool_{i}")).collect();
        rules
            .merge(json!({"ask":names}).to_string().as_bytes())
            .unwrap();
        assert!(rules.merge(br#"{"ask":["more"]}"#).is_err());
    }
}
