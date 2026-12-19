//! Project instruction files appended to the agent system prompt.
//!
//! Reads root instruction files (`AGENTS.md`, `CLAUDE.md`, `.cursorrules`) and Cursor rules
//! (`.cursor/rules/**/*.mdc`). `.mdc` front matter supports `description`, `globs` and
//! `alwaysApply`; only matching rules contribute their body.

use std::fs;
use std::path::Path;

const MAX_INSTRUCTION_BYTES: usize = 16_000;
const MAX_TOTAL_BYTES: usize = 32_000;
const ROOT_FILES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", ".cursorrules"];

/// Parsed `.mdc` front matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdcMeta {
    pub description: Option<String>,
    pub globs: Vec<String>,
    pub always_apply: bool,
}

/// A parsed `.mdc` rule: metadata, description and body without front matter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdcRule {
    pub meta: MdcMeta,
    pub body: String,
}

/// Parse an `.mdc` document into front matter metadata and its body.
///
/// A document without a valid `---` front matter block is treated as a body-only rule with
/// no globs and `alwaysApply` false (the caller decides how to treat it). Front matter keys
/// are case-sensitive as in Cursor's format, with a few tolerated spellings.
pub fn parse_mdc(source: &str) -> MdcRule {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let Some(after_open) = strip_front_matter_open(source) else {
        return MdcRule { meta: MdcMeta::default(), body: source.to_owned() };
    };

    let mut meta = MdcMeta::default();
    let mut lines = after_open.split_inclusive('\n');
    let mut consumed = 0usize;
    let mut closed = false;
    let mut current_list_key: Option<&'static str> = None;
    while let Some(line) = lines.next() {
        consumed += line.len();
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim() == "---" {
            closed = true;
            break;
        }
        if trimmed.trim().is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.trim_start().strip_prefix("- ") {
            let value = clean_scalar(item);
            match current_list_key {
                Some("globs") => push_glob(&mut meta.globs, &value),
                Some("description") => append_description(&mut meta.description, &value),
                _ => {}
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let lower = key.to_ascii_lowercase();
        match lower.as_str() {
            "alwaysapply" | "always_apply" => {
                meta.always_apply = value.eq_ignore_ascii_case("true");
                current_list_key = None;
            }
            "globs" | "glob" => {
                current_list_key = Some("globs");
                if !value.is_empty() {
                    for item in split_globs(value) {
                        push_glob(&mut meta.globs, &item);
                    }
                }
            }
            "description" | "desc" => {
                current_list_key = Some("description");
                let value = clean_scalar(value);
                if !value.is_empty() {
                    meta.description = Some(value);
                }
            }
            _ => current_list_key = None,
        }
    }
    if !closed {
        return MdcRule { meta: MdcMeta::default(), body: source.to_owned() };
    }
    let body = after_open[consumed..].trim_start_matches(['\r', '\n']).to_owned();
    MdcRule { meta, body }
}

fn strip_front_matter_open(source: &str) -> Option<&str> {
    let rest = source.strip_prefix("---")?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    Some(rest)
}

fn clean_scalar(raw: &str) -> String {
    let raw = raw.trim();
    let raw = if raw.len() >= 2 {
        let bytes = raw.as_bytes();
        if (bytes[0] == b'"' && bytes[raw.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[raw.len() - 1] == b'\'')
        {
            &raw[1..raw.len() - 1]
        } else {
            raw
        }
    } else {
        raw
    };
    raw.trim().to_owned()
}

fn split_globs(raw: &str) -> Vec<String> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(raw);
    raw.split(',')
        .map(clean_scalar)
        .filter(|glob| !glob.is_empty())
        .collect()
}

fn push_glob(globs: &mut Vec<String>, raw: &str) {
    let glob = clean_scalar(raw).trim_start_matches("./").to_owned();
    if !glob.is_empty() && !globs.contains(&glob) {
        globs.push(glob);
    }
}

fn append_description(description: &mut Option<String>, line: &str) {
    if line.is_empty() {
        return;
    }
    match description {
        Some(existing) => {
            existing.push(' ');
            existing.push_str(line);
        }
        None => *description = Some(line.to_owned()),
    }
}

/// Simple v1 glob matching against workspace-relative file paths.
///
/// Universal globs (`**`, `**/*`, `**/*.*`) always match. A `prefix/**` glob matches any
/// path under `prefix/`. Other patterns are skipped in v1. When `paths` is empty, a
/// `prefix/**` glob still applies (there is no open-file list to narrow it).
pub fn glob_matches(glob: &str, paths: &[String]) -> bool {
    let glob = glob.trim().trim_start_matches("./");
    if matches!(glob, "**" | "**/*" | "**/*.*") {
        return true;
    }
    let Some(prefix) = glob.strip_suffix("/**") else {
        return false;
    };
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() || paths.is_empty() {
        return true;
    }
    let needle = format!("{prefix}/");
    paths.iter().any(|path| {
        let path = path.trim_start_matches("./");
        path.strip_prefix(&needle).is_some() || path == prefix
    })
}

/// Whether a rule body applies given optional workspace-relative paths.
pub fn rule_applies(rule: &MdcRule, paths: &[String]) -> bool {
    rule.meta.always_apply
        || rule
            .meta
            .globs
            .iter()
            .any(|glob| glob_matches(glob, paths))
}

fn collect_mdc(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_mdc(&path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mdc"))
        {
            out.push(path);
        }
    }
}

fn truncate_utf8(mut text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let mut cut = max_bytes;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text
}

/// Collect instruction sections from `root` with a byte cap.
fn load_sections(root: &Path, paths: &[String]) -> Vec<String> {
    let mut sections = Vec::new();

    for name in ROOT_FILES {
        let path = root.join(name);
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let content = truncate_utf8(content.trim().to_owned(), MAX_INSTRUCTION_BYTES);
        if !content.is_empty() {
            sections.push(format!("Project instructions ({name}):\n{content}"));
        }
    }

    let mut rules = Vec::new();
    collect_mdc(&root.join(".cursor/rules"), 0, &mut rules);
    for path in rules {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let rule = parse_mdc(&raw);
        if !rule_applies(&rule, paths) {
            continue;
        }
        let body = truncate_utf8(rule.body.trim().to_owned(), MAX_INSTRUCTION_BYTES);
        if body.is_empty() {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mut header = format!("Project rule ({relative}");
        if let Some(description) = rule.meta.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            header.push_str(&format!(" — {description}"));
        }
        header.push_str("):");
        sections.push(format!("{header}\n{body}"));
    }

    sections
}

/// Build the project instructions block for `root`, matching optional relative paths.
pub fn instructions_for(root: &Path, paths: &[String]) -> String {
    let mut output = String::new();
    for section in load_sections(root, paths) {
        let separator = if output.is_empty() { 0 } else { 2 };
        if output.len() + separator + section.len() > MAX_TOTAL_BYTES {
            break;
        }
        if separator == 2 {
            output.push_str("\n\n");
        }
        output.push_str(&section);
    }
    output
}

/// All applicable project instructions for `root` (no open-file path list).
pub fn instructions(root: &Path) -> String {
    instructions_for(root, &[])
}

/// Append project instructions to an existing system prompt.
pub fn append_instructions(system: &str, root: &Path) -> String {
    let instructions = instructions(root);
    if instructions.is_empty() {
        return system.to_owned();
    }
    format!("{system}\n\n{instructions}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rscode-project-context-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_mdc_front_matter_description_globs_and_always_apply() {
        let raw = "---\ndescription: Rust style\nglobs: src/**, **/*\nalwaysApply: false\n---\nUse rustfmt.\n";
        let rule = parse_mdc(raw);
        assert_eq!(rule.meta.description.as_deref(), Some("Rust style"));
        assert_eq!(rule.meta.globs, vec!["src/**", "**/*"]);
        assert!(!rule.meta.always_apply);
        assert_eq!(rule.body.trim(), "Use rustfmt.");
    }

    #[test]
    fn parses_mdc_list_globs_and_crlf_front_matter() {
        let raw = "---\r\ndescription: \"Tests\"\r\nglobs:\r\n  - tests/**\r\n  - \"**/*.ts\"\r\nalwaysApply: true\r\n---\r\nBody\r\n";
        let rule = parse_mdc(raw);
        assert_eq!(rule.meta.description.as_deref(), Some("Tests"));
        assert_eq!(rule.meta.globs, vec!["tests/**", "**/*.ts"]);
        assert!(rule.meta.always_apply);
        assert_eq!(rule.body.trim(), "Body");
    }

    #[test]
    fn mdc_without_front_matter_is_body_only() {
        let rule = parse_mdc("Plain rule text");
        assert!(!rule.meta.always_apply);
        assert!(rule.meta.globs.is_empty());
        assert_eq!(rule.body, "Plain rule text");
    }

    #[test]
    fn globs_match_simple_v1_patterns() {
        let none: Vec<String> = Vec::new();
        for glob in ["**", "**/*", "**/*.*"] {
            assert!(glob_matches(glob, &none), "{glob}");
        }
        assert!(glob_matches("src/**", &none));
        assert!(!glob_matches("*.rs", &none));
        assert!(!glob_matches("README.md", &none));

        let paths = vec!["src/lib.rs".to_owned(), "docs/guide.md".to_owned()];
        assert!(glob_matches("src/**", &paths));
        assert!(!glob_matches("tests/**", &paths));
        assert!(glob_matches("**/*", &paths));
    }

    #[test]
    fn rule_applies_with_always_apply_or_matching_glob() {
        let scoped = parse_mdc("---\nglobs: src/**\n---\nbody");
        assert!(rule_applies(&scoped, &[]));
        assert!(rule_applies(&scoped, &["src/main.rs".into()]));
        assert!(!rule_applies(&scoped, &["docs/a.md".into()]));

        let always = parse_mdc("---\nalwaysApply: true\nglobs: docs/**\n---\nbody");
        assert!(rule_applies(&always, &["src/main.rs".into()]));
        assert!(rule_applies(&always, &[]));

        let skipped = parse_mdc("---\nglobs: *.md\n---\nbody");
        assert!(!rule_applies(&skipped, &[]));
        assert!(!rule_applies(&skipped, &["README.md".into()]));
    }

    #[test]
    fn instructions_include_root_files_and_matching_mdc_rules() {
        let dir = TempDir::new();
        let rules = dir.path().join(".cursor/rules");
        fs::create_dir_all(rules.join("sub")).unwrap();
        fs::write(dir.path().join("AGENTS.md"), "Agents body").unwrap();
        fs::write(dir.path().join("CLAUDE.md"), "Claude body").unwrap();
        fs::write(dir.path().join(".cursorrules"), "Cursorrules body").unwrap();
        fs::write(
            rules.join("always.mdc"),
            "---\ndescription: Always rule\nalwaysApply: true\n---\nAlways body",
        )
        .unwrap();
        fs::write(
            rules.join("universal.mdc"),
            "---\nglobs: **/*\n---\nUniversal body",
        )
        .unwrap();
        fs::write(
            rules.join("scoped.mdc"),
            "---\ndescription: Scoped rule\nglobs: src/**\n---\nScoped body",
        )
        .unwrap();
        fs::write(
            rules.join("skipped.mdc"),
            "---\nglobs: *.tsx\nalwaysApply: false\n---\nSkipped body",
        )
        .unwrap();
        fs::write(
            rules.join("sub/nested.mdc"),
            "---\ndescription: Nested rule\nglobs: **\n---\nNested body",
        )
        .unwrap();

        let text = instructions(dir.path());
        assert!(text.contains("Agents body"));
        assert!(text.contains("Claude body"));
        assert!(text.contains("Cursorrules body"));
        assert!(text.contains("Always body"));
        assert!(text.contains("Always rule"));
        assert!(text.contains("Universal body"));
        assert!(text.contains("Scoped body"));
        assert!(text.contains("Scoped rule"));
        assert!(text.contains("Nested body"));
        assert!(text.contains("Nested rule"));
        assert!(!text.contains("Skipped body"));
        assert!(!text.contains("globs:"));
    }

    #[test]
    fn instructions_respect_path_list_for_scoped_globs() {
        let dir = TempDir::new();
        let rules = dir.path().join(".cursor/rules");
        fs::create_dir_all(&rules).unwrap();
        fs::write(rules.join("src.mdc"), "---\nglobs: src/**\n---\nSource body").unwrap();
        fs::write(rules.join("tests.mdc"), "---\nglobs: tests/**\n---\nTest body").unwrap();
        let only_src = instructions_for(dir.path(), &["src/lib.rs".into()]);
        assert!(only_src.contains("Source body"));
        assert!(!only_src.contains("Test body"));
        let only_tests = instructions_for(dir.path(), &["tests/a.rs".into()]);
        assert!(!only_tests.contains("Source body"));
        assert!(only_tests.contains("Test body"));
    }

    #[test]
    fn append_instructions_is_a_noop_without_instructions() {
        let dir = TempDir::new();
        assert_eq!(append_instructions("base", dir.path()), "base");
        fs::write(dir.path().join("AGENTS.md"), "Rule one").unwrap();
        let out = append_instructions("base", dir.path());
        assert!(out.starts_with("base\n\n"));
        assert!(out.contains("Rule one"));
    }
}
