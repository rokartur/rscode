pub fn label(
    queued: bool,
    approval: Option<&str>,
    last_tool: Option<&str>,
    elapsed_secs: u64,
) -> String {
    let status = if queued {
        "Queued"
    } else if approval.is_some() {
        "Approval pending"
    } else {
        tool_status(last_tool)
    };

    format!("{status} · {}", clock(elapsed_secs))
}

fn tool_status(last_tool: Option<&str>) -> &'static str {
    let tool=last_tool.map(|name|name.strip_prefix("implementation: ").or_else(||name.strip_prefix("review: ")).unwrap_or(name));
    match tool {
        Some("delegate_review") | Some("delegate_explore") => "Reviewing",
        Some("delegate_swarm") => "Coordinating team",
        Some("delegate_edit") => "Implementing",
        Some("team_begin") | Some("team_append") | Some("team_claim") => "Updating team board",
        Some("team_read") => "Reading team board",
        Some(
            "goal_set" | "goal_status" | "goal_record_iteration" | "goal_advance_phase"
            | "goal_complete",
        ) => "Checking goals",
        Some("bing_web_search"|"stack_overflow_search")=>"Searching web",
        Some("edit_file") | Some("child_implementation") => "Implementing",
        Some("read_file") | Some("review") => "Reviewing",
        Some("terminal") => "Running command",
        Some("web_search") => "Searching web",
        _ => "Working",
    }
}

fn clock(elapsed_secs: u64) -> String {
    let minutes = elapsed_secs / 60;
    let seconds = elapsed_secs % 60;
    format!("{minutes:02}:{seconds:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_wins_and_formats_time() {
        assert_eq!(
            label(true, Some("edit_file"), Some("terminal"), 125),
            "Queued · 02:05"
        );
    }

    #[test]
    fn approval_is_generic_and_never_leaks_input() {
        let out = label(
            false,
            Some("secret /home/user/token"),
            Some("terminal"),
            7,
        );
        assert_eq!(out, "Approval pending · 00:07");
        assert!(!out.contains("secret"));
    }

    #[test]
    fn working_when_no_tool() {
        assert_eq!(label(false, None, None, 0), "Working · 00:00");
    }

    #[test]
    fn known_tools_map_to_safe_labels() {
        assert_eq!(
            label(false, None, Some("edit_file"), 1),
            "Implementing · 00:01"
        );
        assert_eq!(
            label(false, None, Some("read_file"), 1),
            "Reviewing · 00:01"
        );
        assert_eq!(
            label(false, None, Some("terminal"), 1),
            "Running command · 00:01"
        );
        assert_eq!(
            label(false, None, Some("web_search"), 1),
            "Searching web · 00:01"
        );
    }

    #[test]
    fn unknown_tool_and_user_data_are_not_echoed() {
        let out = label(
            false,
            None,
            Some("/home/user/private_project/edit_file"),
            61,
        );
        assert_eq!(out, "Working · 01:01");
        assert!(!out.contains("private"));
        assert!(!out.contains("edit_file"));
    }

    #[test]
    fn time_format_rolls_over() {
        assert_eq!(label(false, None, None, 59), "Working · 00:59");
        assert_eq!(label(false, None, None, 60), "Working · 01:00");
        assert_eq!(label(false, None, None, 3599), "Working · 59:59");
        assert_eq!(label(false, None, None, 3600), "Working · 60:00");
    }
}
