use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

const MAX_MATCHES: usize = 50;
const MAX_CHARS: usize = 240;
const MAX_ENTRIES: usize = 5000;
const MAX_FILE: usize = 1 << 20;
const MAX_READS: usize = 32 << 20;

struct State<'a> {
    root: &'a Path,
    query: &'a str,
    cancel: &'a AtomicBool,
    matches: Vec<Value>,
    entries: usize,
    reads: usize,
    truncated: bool,
}

fn snippet(line: &str, query: &str) -> String {
    let total = line.chars().count();
    if total <= MAX_CHARS {
        return line.to_string();
    }
    let pos = line.find(query).unwrap_or(0);
    let start_char = line[..pos].chars().count();
    let query_chars = query.chars().count();
    let center = start_char + query_chars / 2;
    let mut start = center.saturating_sub(MAX_CHARS / 2);
    if start + MAX_CHARS > total {
        start = total - MAX_CHARS;
    }
    line.chars().skip(start).take(MAX_CHARS).collect()
}

impl<'a> State<'a> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("cancelled".to_string())
        } else {
            Ok(())
        }
    }

    fn file(&mut self, path: &Path) -> Result<(), String> {
        self.check()?;
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(_) => return Ok(()),
        };
        if !meta.is_file() {
            return Ok(());
        }
        let len = meta.len();
        if len > MAX_FILE as u64 {
            return Ok(());
        }
        if self.reads.saturating_add(len as usize) > MAX_READS {
            self.truncated = true;
            return Ok(());
        }
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(_) => return Ok(()),
        };
        if bytes.len() > MAX_FILE || self.reads.saturating_add(bytes.len()) > MAX_READS {
            self.truncated = true;
            return Ok(());
        }
        self.reads += bytes.len();
        if bytes.contains(&0) {
            return Ok(());
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(s) => s,
            Err(_) => return Ok(()),
        };
        let rel = match path.strip_prefix(self.root).ok().and_then(|p| p.to_str()) {
            Some(s) => s.replace('\\', "/"),
            None => return Ok(()),
        };
        for (index, line) in text.lines().enumerate() {
            self.check()?;
            if line.contains(self.query) {
                if self.matches.len() >= MAX_MATCHES {
                    self.truncated = true;
                    return Ok(());
                }
                let text = snippet(line, self.query);
                self.matches.push(json!({
                    "path": rel.as_str(),
                    "line": index + 1,
                    "text": text
                }));
            }
        }
        Ok(())
    }

    fn walk(&mut self, dir: &Path) -> Result<(), String> {
        self.check()?;
        if self.reads >= MAX_READS {
            self.truncated = true;
            return Ok(());
        }
        let rd = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(_) => return Ok(()),
        };
        let mut entries = Vec::new();
        for entry in rd.flatten() {
            self.check()?;
            if self.entries >= MAX_ENTRIES {
                self.truncated = true;
                break;
            }
            self.entries += 1;
            entries.push(entry);
        }
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            self.check()?;
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(_) => continue,
            };
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules" | "dist")
            {
                continue;
            }
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                self.walk(&path)?;
            } else if ft.is_file() {
                self.file(&path)?;
            }
            if self.truncated {
                return Ok(());
            }
        }
        Ok(())
    }
}

fn rg_available() -> bool {
    Command::new("rg")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn search_ripgrep(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let mut child = Command::new("rg")
        .current_dir(root)
        .args([
            "--json",
            "-F",
            "--max-count",
            "50",
            "--max-filesize",
            "1M",
            "--no-config",
            "--no-ignore",
            "--sort",
            "path",
            "--case-sensitive",
            "--glob",
            "!**/node_modules/**",
            "--glob",
            "!**/target/**",
            "--glob",
            "!**/dist/**",
            "-e",
            query,
            ".",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("rg spawn: {e}"))?;

    let stdout = child.stdout.take().ok_or_else(|| "rg stdout".to_string())?;
    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    let reader = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(Ok(line.clone())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    break;
                }
            }
        }
    });

    let mut matches = Vec::new();
    let mut truncated = false;
    let mut failed = false;
    let collect = |matches: &mut Vec<Value>,
                   truncated: &mut bool,
                   failed: &mut bool,
                   line: &str| {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            *failed = true;
            return;
        };
        if value["type"] != "match" {
            return;
        }
        let data = &value["data"];
        let path = data["path"]["text"]
            .as_str()
            .or_else(|| data["path"]["bytes"].as_str())
            .unwrap_or_default()
            .trim_start_matches("./")
            .replace('\\', "/");
        let line_no = data["line_number"].as_u64().unwrap_or_default();
        let text = data["lines"]["text"]
            .as_str()
            .unwrap_or_default()
            .trim_end_matches(['\n', '\r']);
        if matches.len() >= MAX_MATCHES {
            *truncated = true;
            return;
        }
        matches.push(json!({
            "path": path,
            "line": line_no,
            "text": snippet(text, query)
        }));
    };

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("cancelled".to_string());
        }
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(Ok(line)) => {
                collect(&mut matches, &mut truncated, &mut failed, &line);
                if truncated {
                    let _ = child.kill();
                    break;
                }
            }
            Ok(Err(_)) => {
                failed = true;
                let _ = child.kill();
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = reader.join();
    if failed {
        return Err("rg failed".to_string());
    }
    if !truncated && !matches!(status.code(), Some(0 | 1)) {
        return Err("rg failed".to_string());
    }
    Ok(json!({"matches": matches, "truncated": truncated}).to_string())
}

fn ctags_available() -> bool {
    Command::new("ctags")
        .args(["--output-format=json", "--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn valid_symbol_query(query: &str) -> bool {
    !query.is_empty()
        && query.len() <= 128
        && query
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':'))
}

fn search_symbols_ctags(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let mut child = Command::new("ctags")
        .current_dir(root)
        .args([
            "--recurse",
            "--fields=+nK",
            "--output-format=json",
            "-f",
            "-",
            "--exclude=node_modules",
            "--exclude=target",
            "--exclude=dist",
            "--exclude=.git",
            ".",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ctags spawn: {e}"))?;
    let stdout = child.stdout.take().ok_or_else(|| "ctags stdout".to_string())?;
    let reader = BufReader::new(stdout);
    let query_lower = query.to_ascii_lowercase();
    let mut matches = Vec::new();
    let mut truncated = false;
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            return Err("cancelled".to_string());
        }
        let line = line.map_err(|e| e.to_string())?;
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value["_type"].as_str() == Some("ptag") {
            continue;
        }
        let Some(name) = value["name"].as_str() else {
            continue;
        };
        if !name.eq_ignore_ascii_case(query)
            && !name.to_ascii_lowercase().contains(&query_lower)
        {
            continue;
        }
        if matches.len() >= MAX_MATCHES {
            truncated = true;
            break;
        }
        let path = value["path"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches("./")
            .replace('\\', "/");
        let line_no = value["line"].as_u64().or_else(|| value["lineNumber"].as_u64());
        let kind = value["kind"].as_str().unwrap_or("symbol");
        let text = value["signature"]
            .as_str()
            .or_else(|| value["pattern"].as_str())
            .unwrap_or(name)
            .to_string();
        matches.push(json!({
            "path": path,
            "line": line_no,
            "kind": kind,
            "name": name,
            "text": snippet(&text, name),
        }));
    }
    let _ = child.wait();
    Ok(json!({"matches": matches, "truncated": truncated, "mode": "symbol"}).to_string())
}

fn rg_symbol_patterns(query: &str) -> Vec<String> {
    vec![
        format!(r"^\s*(pub\s+)?(async\s+)?fn\s+{query}\b"),
        format!(r"^\s*(pub\s+)?(struct|enum|trait|impl|mod|type|const|static|macro)\s+{query}\b"),
        format!(r"^\s*(export\s+)?(async\s+)?function\s+{query}\b"),
        format!(r"^\s*(export\s+)?(class|interface|type|enum)\s+{query}\b"),
        format!(r"^\s*(def|class)\s+{query}\b"),
    ]
}

fn search_symbols_rg(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let mut cmd = Command::new("rg");
    cmd.current_dir(root)
        .arg("--line-number")
        .arg("--no-heading")
        .arg("--color=never")
        .arg("--max-count")
        .arg(MAX_MATCHES.to_string())
        .args([
            "--glob", "!.git/**",
            "--glob", "!**/node_modules/**",
            "--glob", "!**/target/**",
            "--glob", "!**/.*/**",
        ]);
    for pattern in rg_symbol_patterns(query) {
        cmd.arg("-e").arg(pattern);
    }
    cmd.arg(".");
    let output = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("rg spawn: {e}"))?;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err("rg symbol search failed".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut matches = Vec::new();
    let mut truncated = false;
    for line in text.lines() {
        let Some((path_part, rest)) = line.split_once(':') else {
            continue;
        };
        let Some((line_no, body)) = rest.split_once(':') else {
            continue;
        };
        let Ok(line_no) = line_no.parse::<u64>() else {
            continue;
        };
        if matches.len() >= MAX_MATCHES {
            truncated = true;
            break;
        }
        let path = path_part.trim_start_matches("./").replace('\\', "/");
        matches.push(json!({
            "path": path,
            "line": line_no,
            "kind": "definition",
            "name": query,
            "text": snippet(body.trim(), query),
        }));
    }
    Ok(json!({"matches": matches, "truncated": truncated, "mode": "symbol"}).to_string())
}

pub fn search_symbols(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    if !valid_symbol_query(query) {
        return Err(
            "symbol query must be an identifier (letters, digits, _, ., :); max 128 chars".into(),
        );
    }
    if ctags_available() {
        match search_symbols_ctags(root, query, cancel) {
            Ok(out) if serde_json::from_str::<Value>(&out)
                .ok()
                .and_then(|v| v["matches"].as_array().map(|a| !a.is_empty()))
                .unwrap_or(false) =>
            {
                return Ok(out);
            }
            Err(e) if e == "cancelled" => return Err(e),
            _ => {}
        }
    }
    if rg_available() {
        search_symbols_rg(root, query, cancel)
    } else {
        Err("symbol search needs ctags or rg on PATH".into())
    }
}

fn search_walk(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    let mut state = State {
        root,
        query,
        cancel,
        matches: Vec::new(),
        entries: 0,
        reads: 0,
        truncated: false,
    };
    state.walk(root)?;
    Ok(json!({"matches": state.matches, "truncated": state.truncated}).to_string())
}

fn search_text(root: &Path, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    if rg_available() {
        match search_ripgrep(root, query, cancel) {
            Ok(out) => return Ok(out),
            Err(e) if e == "cancelled" => return Err(e),
            _ => {}
        }
    }
    search_walk(root, query, cancel)
}

pub fn search(root: &Path, args: &Value, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let root = root.canonicalize().map_err(|e| format!("bad root: {e}"))?;
    if !root.is_dir() {
        return Err("root is not a directory".to_string());
    }
    let (query, mode) = match args {
        Value::String(s) => (s.as_str(), "text"),
        Value::Object(o) => {
            let query = o
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing query".to_string())?;
            let mode = o.get("mode").and_then(Value::as_str).unwrap_or("text");
            (query, mode)
        }
        _ => return Err("missing query".to_string()),
    };
    if query.is_empty() {
        return Err("query empty".to_string());
    }
    if query.len() > 256 {
        return Err("query too long".to_string());
    }
    match mode {
        "symbol" | "symbols" => search_symbols(root.as_path(), query, cancel),
        "text" => search_text(root.as_path(), query, cancel),
        other => Err(format!("unknown search mode: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p =
            std::env::temp_dir().join(format!("ws_search_{}_{}_{}", std::process::id(), n, tag));
        fs::create_dir(&p).unwrap();
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn finds_and_skips() {
        let root = tmp("a");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::write(
            root.join("a.txt"),
            "alpha\nbeta needle here\ngamma needle\n",
        )
        .unwrap();
        fs::write(root.join(".hidden.txt"), "needle").unwrap();
        fs::write(root.join("node_modules/x.txt"), "needle").unwrap();
        fs::write(root.join("sub/b.txt"), "needle in sub").unwrap();
        fs::write(root.join("bin.dat"), b"\0needle").unwrap();
        fs::write(root.join("bad.txt"), [0xff, 0xfe, b'n']).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let _ = symlink(root.join("a.txt"), root.join("link.txt"));
        }
        let out = search(&root, &json!({"query": "needle"}), &AtomicBool::new(false)).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let arr = v["matches"].as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["path"].as_str(), Some("a.txt"));
        assert_eq!(arr[0]["line"].as_u64(), Some(2));
        assert_eq!(arr[0]["text"].as_str(), Some("beta needle here"));
        assert_eq!(arr[1]["path"].as_str(), Some("a.txt"));
        assert_eq!(arr[1]["line"].as_u64(), Some(3));
        assert_eq!(arr[2]["path"].as_str(), Some("sub/b.txt"));
        assert_eq!(v["truncated"].as_bool(), Some(false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ripgrep_json_path_parses_literal_matches() {
        if !rg_available() {
            return;
        }
        let root = tmp("rg");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(
            root.join("a.txt"),
            "alpha\na.b [literal] here\nplain line\n",
        )
        .unwrap();
        fs::write(root.join("sub/c.txt"), "nested a.b [literal]\n").unwrap();
        fs::write(root.join("target/x.txt"), "a.b [literal]\n").unwrap();
        fs::write(root.join(".hidden.txt"), "a.b [literal]\n").unwrap();
        let out = search(
            &root,
            &json!({"query": "a.b [literal]"}),
            &AtomicBool::new(false),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let arr = v["matches"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["path"].as_str(), Some("a.txt"));
        assert_eq!(arr[0]["line"].as_u64(), Some(2));
        assert_eq!(arr[0]["text"].as_str(), Some("a.b [literal] here"));
        assert_eq!(arr[1]["path"].as_str(), Some("sub/c.txt"));
        assert_eq!(v["truncated"].as_bool(), Some(false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snippet_and_cancel() {
        let root = tmp("b");
        let line = format!("{}needle{}", "a".repeat(200), "b".repeat(200));
        fs::write(root.join("long.txt"), &line).unwrap();
        let out = search(&root, &json!({"query": "needle"}), &AtomicBool::new(false)).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let text = v["matches"][0]["text"].as_str().unwrap();
        assert_eq!(text.chars().count(), 240);
        assert!(text.contains("needle"));
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            search(&root, &json!({"query": "needle"}), &cancelled).unwrap_err(),
            "cancelled"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn symbol_mode_finds_rust_definition() {
        if !rg_available() {
            return;
        }
        let root = tmp("sym");
        fs::write(root.join("lib.rs"), "pub fn needle_fn() {}\nstruct Other;\n").unwrap();
        let out = search(
            &root,
            &json!({"query": "needle_fn", "mode": "symbol"}),
            &AtomicBool::new(false),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mode"].as_str(), Some("symbol"));
        let arr = v["matches"].as_array().unwrap();
        assert!(!arr.is_empty());
        assert_eq!(arr[0]["path"].as_str(), Some("lib.rs"));
        assert!(arr[0]["text"].as_str().unwrap().contains("needle_fn"));
        let _ = fs::remove_dir_all(&root);
    }
}
