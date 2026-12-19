//! Auto approval is narrower than an explicit user command selector.

pub fn terminal_read_only(words: &[&str]) -> bool {
    matches!(
        words,
        ["pwd"] | ["git", "status" | "diff" | "log", ..] | ["ls", ..]
    ) && matches_command_rule(words)
}

/// Validate the whole invocation, even when the user rule names only a prefix.
pub(crate) fn matches_command_rule(words: &[&str]) -> bool {
    let (args, flags): (&[&str], &[&str]) = match words {
        ["pwd"] => return true,
        ["git", "status", rest @ ..] => (
            rest,
            &["-s", "-b", "-sb", "--short", "--branch", "--porcelain"],
        ),
        ["git", "diff", rest @ ..] => (
            rest,
            &[
                "--stat",
                "--cached",
                "--staged",
                "--name-only",
                "--name-status",
                "--no-color",
            ],
        ),
        ["git", "log", rest @ ..] => (
            rest,
            &[
                "--oneline",
                "--stat",
                "--no-color",
                "--decorate",
                "--graph",
                "-n",
            ],
        ),
        ["ls", rest @ ..] => (rest, &["-a", "-l", "-la", "-al", "-lh", "-lah", "-1"]),
        ["rg", rest @ ..] => (
            rest,
            &[
                "-n",
                "-i",
                "-l",
                "-F",
                "--files",
                "--line-number",
                "--fixed-strings",
            ],
        ),
        ["cat", rest @ ..] => (rest, &["-n"]),
        ["cargo", "check", rest @ ..] => (rest, &["-p", "--locked", "--all-targets"]),
        ["cargo", "test", rest @ ..] => (
            rest,
            &[
                "-p", "--lib", "--bins", "--tests", "--doc", "--locked", "--no-run", "--",
            ],
        ),
        _ => return false,
    };
    args.iter().all(|&word| {
        word == "--"
            || flags.contains(&word)
            || (!word.starts_with(['-', '/'])
                && word
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._/+-".contains(&c))
                && !word.split('/').any(|p| matches!(p, ".." | ".git" | ".env")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_run_project_code_or_follow_paths_require_explicit_permission() {
        for command in [
            "cargo check -p app --locked",
            "cargo test -p agent --lib runner",
            "rg -n word src",
            "cat notes",
        ] {
            let words: Vec<_> = command.split_ascii_whitespace().collect();
            assert!(!terminal_read_only(&words));
            assert!(matches_command_rule(&words));
        }
        assert!(!terminal_read_only(&[
            "cargo",
            "test",
            "-p",
            "agent",
            "--",
            "--ignored"
        ]));
        assert!(!terminal_read_only(&["cargo", "publish"]));
    }
}
