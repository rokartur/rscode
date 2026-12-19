//! Command hooks are a per-run snapshot, loaded only for a trusted workspace.
use crate::settings::read_agent_config;
use serde::Deserialize;
use serde_json::Value;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FILE: &str = ".rustcoderagent/hooks.json";
const ARGS: usize = 4096;
const OUTPUT: usize = 2048;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Hook {
    Command { command: String },
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
pub(crate) struct Hooks {
    #[serde(skip)]
    root: PathBuf,
    session_start: Vec<Hook>,
    pre_tool_use: Vec<Hook>,
    post_tool_use: Vec<Hook>,
}

impl Hooks {
    pub(crate) fn load(root: &Path) -> Result<Self, String> {
        let home = std::env::home_dir().filter(|p| p.is_absolute());
        Self::load_from(root, home.as_deref())
    }

    fn load_from(root: &Path, home: Option<&Path>) -> Result<Self, String> {
        let mut hooks = Self {
            root: root.to_owned(),
            ..Self::default()
        };
        for base in home.filter(|&p| p != root).into_iter().chain([root]) {
            let path = base.join(FILE);
            if let Some(data) = read_agent_config(&path)? {
                hooks
                    .merge(&data)
                    .map_err(|_| format!("Invalid command hooks in {}", path.display()))?;
            }
        }
        Ok(hooks)
    }

    fn merge(&mut self, data: &[u8]) -> Result<(), ()> {
        if !data.trim_ascii_start().starts_with(b"{") {
            return Err(());
        }
        let file: Self = serde_json::from_slice(data).map_err(|_| ())?;
        for (target, commands) in [
            (&mut self.session_start, file.session_start),
            (&mut self.pre_tool_use, file.pre_tool_use),
            (&mut self.post_tool_use, file.post_tool_use),
        ] {
            for Hook::Command { command } in commands {
                if command.trim().is_empty() || command.contains('\0') {
                    return Err(());
                }
                target.push(Hook::Command { command });
            }
        }
        Ok(())
    }

    pub(crate) fn session_start(&self, cancel: &AtomicBool) -> String {
        self.run(&self.session_start, "", &Value::Null, cancel, false)
            .unwrap_or_default()
    }

    pub(crate) fn pre_tool_use(&self, name: &str, args: &Value, cancel: &AtomicBool) -> bool {
        self.run(&self.pre_tool_use, name, args, cancel, true)
            .is_some()
    }

    pub(crate) fn post_tool_use(&self, name: &str, args: &Value, cancel: &AtomicBool) -> String {
        self.run(&self.post_tool_use, name, args, cancel, false)
            .unwrap_or_default()
    }

    fn run(
        &self,
        hooks: &[Hook],
        name: &str,
        args: &Value,
        cancel: &AtomicBool,
        veto: bool,
    ) -> Option<String> {
        let mut output = String::new();
        if hooks.is_empty() {
            return Some(output);
        }
        let json = hook_args(args);
        for Hook::Command { command } in hooks {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(command)
                .current_dir(&self.root)
                .env_clear();
            for key in ["HOME", "PATH", "LANG", "SYSTEMROOT"] {
                if let Some(value) = std::env::var_os(key) {
                    cmd.env(key, value);
                }
            }
            let name = &name[..name.floor_char_boundary(ARGS)];
            cmd.env("GROK_WORKSPACE_ROOT", &self.root)
                .env("RUSTCODER_TOOL_NAME", name)
                .env("RUSTCODER_TOOL_ARGS_JSON", &json)
                .stdin(Stdio::null())
                .stderr(Stdio::null());
            let Ok((status, text)) = execute(cmd, cancel, TIMEOUT) else {
                continue;
            };
            if veto && status.code() == Some(2) {
                return None;
            }
            if !veto && status.success() && !text.is_empty() && output.len() < OUTPUT {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&text[..text.floor_char_boundary(OUTPUT - output.len())]);
            }
        }
        Some(output)
    }
}

/// Preserve small arguments verbatim. A truncated prefix is data, never a
/// partial JSON object that the hook might mistake for complete arguments.
fn hook_args(args: &Value) -> String {
    let mut bytes = [0; ARGS];
    let mut remaining = &mut bytes[..];
    let complete = serde_json::to_writer(&mut remaining, args).is_ok();
    let len = ARGS - remaining.len();
    let prefix = std::str::from_utf8(&bytes[..len])
        .unwrap_or_else(|e| std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap());
    if complete {
        return prefix.to_owned();
    }
    // Compact JSON has no raw controls; only quotes and backslashes expand
    // when the prefix is encoded again as a string.
    let mut budget = ARGS - r#"{"truncated":true,"prefix":""}"#.len();
    let mut end = 0;
    for c in prefix.chars() {
        let cost = c.len_utf8() + usize::from(matches!(c, '"' | '\\'));
        if cost > budget {
            break;
        }
        budget -= cost;
        end += c.len_utf8();
    }
    serde_json::json!({"truncated": true, "prefix": &prefix[..end]}).to_string()
}

#[cfg(any(unix, windows))]
fn terminate_tree(pid: u32) {
    #[cfg(unix)]
    let mut cmd = {
        let mut cmd = Command::new("/bin/kill");
        cmd.env_clear().args(["-KILL", "--", &format!("-{pid}")]);
        cmd
    };
    #[cfg(windows)]
    let mut cmd = {
        let Some(system) = std::env::var_os("SystemRoot") else {
            return;
        };
        let mut cmd = Command::new(PathBuf::from(system).join(r"System32\taskkill.exe"));
        cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
        cmd
    };
    let Ok(mut killer) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    // A stalled cleanup utility must not hold up cancellation.
    let grace = Instant::now();
    while grace.elapsed() < Duration::from_secs(1) {
        if let Ok(Some(_)) = killer.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = killer.kill();
    let _ = killer.wait();
}

fn execute(
    mut cmd: Command,
    cancel: &AtomicBool,
    timeout: Duration,
) -> io::Result<(ExitStatus, String)> {
    // A descendant can retain stdout after the shell exits. A nonblocking socket
    // lets us drain only queued bytes at exit without stranding a reader thread.
    #[cfg(unix)]
    let mut reader = {
        use std::os::fd::OwnedFd;
        use std::os::unix::{net::UnixStream, process::CommandExt};
        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        cmd.process_group(0).stdout(OwnedFd::from(writer));
        reader
    };
    #[cfg(windows)]
    let mut reader = {
        let (mut reader, writer) = filedescriptor::socketpair().map_err(io::Error::other)?;
        reader.set_non_blocking(true).map_err(io::Error::other)?;
        cmd.stdout(writer.as_stdio().map_err(io::Error::other)?);
        reader
    };
    #[cfg(not(any(unix, windows)))]
    let mut reader = {
        cmd.stdout(Stdio::null());
        io::empty()
    };
    let mut output = Vec::new();
    let mut child = cmd.spawn()?;
    drop(cmd);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !cancel.load(Ordering::SeqCst) && start.elapsed() < timeout => {}
            _ => {
                #[cfg(any(unix, windows))]
                terminate_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
        };
        let mut buf = [0; 8192];
        if let Ok(n @ 1..) = reader.read(&mut buf) {
            output.extend_from_slice(&buf[..n.min(OUTPUT - output.len())]);
            continue;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let _ = reader
        .take((OUTPUT - output.len()) as u64)
        .read_to_end(&mut output);
    let (text, _) = crate::terminal_capture::capture(&output[..], OUTPUT, |_| {})?;
    Ok((status, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_or_unsupported_commands() {
        for invalid in [
            "[]",
            "{",
            r#"{"PreToolUse":{}}"#,
            r#"{"PreToolUse":[{"type":"prompt","command":"foo"}]}"#,
            r#"{"SessionStart":[{"type":"command","command":" "}]}"#,
            r#"{"PostToolUse":[{"type":"command","command":"foo\u0000"}]}"#,
            r#"{"PostToolUse":[{"command":"foo"}]}"#,
        ] {
            assert!(
                Hooks::default().merge(invalid.as_bytes()).is_err(),
                "{invalid}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn merges_home_before_workspace_and_passes_literal_tool_data() {
        use std::fs;
        let home = std::env::temp_dir().join(format!("rscode-hooks-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let root = home.canonicalize().unwrap().join("work space");
        fs::create_dir_all(root.join(".rustcoderagent")).unwrap();
        fs::create_dir(home.join(".rustcoderagent")).unwrap();
        let cancel = AtomicBool::new(false);
        let load = || Hooks::load_from(&root, Some(&home)).unwrap();
        assert_eq!(load().session_start(&cancel), "");
        fs::write(
            home.join(FILE),
            r#"{
            "SessionStart":[{"type":"command","command":"printf home"}],
            "PreToolUse":[{"type":"command","command":"exit 1"}]
        }"#,
        )
        .unwrap();
        assert!(load().pre_tool_use("read", &Value::Null, &cancel));
        fs::write(root.join(FILE), r#"{
            "SessionStart":[{"type":"command","command":"test \"$PWD\" = \"$GROK_WORKSPACE_ROOT\" && printf workspace"}],
            "PreToolUse":[{"type":"command","command":"exit 2"}],
            "PostToolUse":[{"type":"command","command":"printf '%s:%s' \"$RUSTCODER_TOOL_NAME\" \"$RUSTCODER_TOOL_ARGS_JSON\""}]
        }"#).unwrap();
        let hooks = load();
        let args = serde_json::json!({"path":"$(printf expanded)"});
        assert_eq!(hooks.session_start(&cancel), "home\nworkspace");
        assert!(!hooks.pre_tool_use("read", &args, &cancel));
        assert_eq!(
            hooks.post_tool_use("read", &args, &cancel),
            format!("read:{args}")
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn oversized_args_are_valid_bounded_json_even_with_escaping() {
        let exact = Value::String("x".repeat(ARGS - 2));
        assert_eq!(hook_args(&exact), exact.to_string());
        for pattern in ["é", "a\"\\\n", "四"] {
            let args = serde_json::json!({"text": pattern.repeat(ARGS)});
            let encoded = hook_args(&args);
            assert!(encoded.len() <= ARGS);
            let envelope: Value = serde_json::from_str(&encoded).unwrap();
            assert_eq!(envelope["truncated"], true);
            let prefix = envelope["prefix"].as_str().unwrap();
            assert!(!prefix.is_empty());
            assert!(args.to_string().starts_with(prefix));
        }
    }

    #[cfg(unix)]
    #[test]
    fn bounds_utf8_arguments_and_aggregate_output() {
        let mut hooks = Hooks {
            root: "/".into(),
            ..Hooks::default()
        };
        hooks.merge(br#"{
            "SessionStart":[{"type":"command","command":"printf abc"},
                            {"type":"command","command":"printf '%200000s' x"}],
            "PostToolUse":[{"type":"command","command":"printf '%s' \"$RUSTCODER_TOOL_ARGS_JSON\" | wc -c"}]
        }"#).unwrap();
        let cancel = AtomicBool::new(false);
        let out = hooks.session_start(&cancel);
        assert!(out.starts_with("abc\n"));
        assert_eq!(out.len(), OUTPUT);
        let args = Value::String("é".repeat(ARGS));
        assert_eq!(
            hooks.post_tool_use("edit", &args, &cancel).trim(),
            hook_args(&args).len().to_string()
        );
        cancel.store(true, Ordering::SeqCst);
        assert!(hooks.session_start(&cancel).is_empty());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn deadline_and_inherited_stdout_do_not_wait_for_descendants() {
        let cancel = AtomicBool::new(false);
        let shell = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            cmd
        };
        let start = Instant::now();
        assert!(execute(shell("sleep 3; :"), &cancel, Duration::from_millis(50)).is_err());
        let (_, out) = execute(shell("sleep 3 & printf ready"), &cancel, TIMEOUT).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                cancel.store(true, Ordering::SeqCst);
            });
            let err = execute(shell("sleep 3 & wait"), &cancel, TIMEOUT).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        });
        assert_eq!(out, "ready");
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
