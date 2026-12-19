//! Shared heuristics for read-only shell invocations used by permission rules
//! and Auto approval classification.

/// Returns true when a tokenized shell command matches the built-in read-only
/// prefix list (no shell metacharacters, bounded flags and relative operands).
pub fn terminal_read_only(words: &[&str]) -> bool {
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
                "-p",
                "--lib",
                "--bins",
                "--tests",
                "--doc",
                "--locked",
                "--no-run",
                "--",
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
    fn cargo_check_and_test_are_classified_read_only() {
        let words = |cmd: &str| {
            cmd.split([' ', '\t'])
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        };
        assert!(terminal_read_only(&words("cargo check -p app --locked")));
        assert!(terminal_read_only(&words("cargo test -p agent --lib runner")));
        assert!(!terminal_read_only(&words("cargo test -p agent -- --ignored")));
        assert!(!terminal_read_only(&words("cargo publish")));
    }
}