//! Discover local agent skills (SKILL.md folders) and optional managed plugin
//! trees. File-based only — no marketplace or network install.

use std::fs;
use std::path::{Path, PathBuf};

const MAX_ENTRIES_PER_DIR: usize = 64;
const MAX_PLUGIN_CACHE_DEPTH: usize = 5;

/// One discovered skill reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRef {
    pub name: String,
    pub skill_md: PathBuf,
    pub source: String,
}

static PROJECT_DIRS: &[&str] = &[
    ".agents/skills",
    ".cursor/skills",
    ".cursor/skills-cursor",
    ".grok/skills",
    ".claude/skills",
    ".github/skills",
    ".codex/skills",
];

/// Managed plugin skill roots under the user's home directory (Grok/Cursor).
pub fn managed_roots(home: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (
            home.join(".grok").join("managed-skills"),
            "Plugins · ~/.grok/managed-skills",
        ),
        (
            home.join(".cursor").join("plugins").join("cache"),
            "Plugins · ~/.cursor/plugins/cache",
        ),
    ]
}

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 160
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@/._:+-".contains(&b))
}

fn safe_skill_md(path: &Path) -> Option<PathBuf> {
    if fs::symlink_metadata(path).ok()?.is_symlink() {
        return None;
    }
    path.is_file().then(|| path.to_owned())
}

fn scan_skills_dir(out: &mut Vec<SkillRef>, skills_dir: &Path, source: &str) {
    if !fs::symlink_metadata(skills_dir)
        .ok()
        .is_some_and(|m| m.is_dir() && !m.file_type().is_symlink())
    {
        return;
    }
    let Ok(entries) = fs::read_dir(skills_dir) else {
        return;
    };
    for entry in entries.take(MAX_ENTRIES_PER_DIR).flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !identifier(&name) {
            continue;
        }
        let skill_md = entry.path().join("SKILL.md");
        if let Some(path) = safe_skill_md(&skill_md) {
            out.push(SkillRef {
                name,
                skill_md: path,
                source: source.to_owned(),
            });
        }
    }
}

fn scan_managed_cache(
    out: &mut Vec<SkillRef>,
    cache_root: &Path,
    source_label: &str,
    depth: usize,
) {
    if depth > MAX_PLUGIN_CACHE_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(cache_root) else {
        return;
    };
    for entry in entries.take(MAX_ENTRIES_PER_DIR).flatten() {
        let path = entry.path();
        if fs::symlink_metadata(&path)
            .ok()
            .is_some_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            let skills = path.join("skills");
            if skills.is_dir() {
                scan_skills_dir(out, &skills, source_label);
            } else {
                scan_managed_cache(out, &path, source_label, depth + 1);
            }
        }
    }
}

const MAX_INDEX_SKILLS: usize = 24;
const MAX_INDEX_BYTES: usize = 6_000;

/// Compact skill index for the system prompt (paths only; model reads SKILL.md on demand).
pub fn system_suffix(home: Option<&Path>, workspace: Option<&Path>) -> String {
    let skills = discover(home, workspace);
    if skills.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "Available agent skills (use read_file on the SKILL.md path when a skill applies):\n",
    );
    for skill in skills.iter().take(MAX_INDEX_SKILLS) {
        let line = format!("- {} — {}\n", skill.name, skill.skill_md.display());
        if out.len() + line.len() > MAX_INDEX_BYTES {
            break;
        }
        out.push_str(&line);
    }
    out
}

/// Discover skills from project folders, user dot-directories and managed plugin trees.
pub fn discover(home: Option<&Path>, workspace: Option<&Path>) -> Vec<SkillRef> {
    let mut out = Vec::new();
    if let Some(home) = home {
        for dir in PROJECT_DIRS {
            let label = format!("User · {dir}");
            scan_skills_dir(&mut out, &home.join(dir), &label);
        }
        for (root, label) in managed_roots(home) {
            if root.ends_with("managed-skills") {
                scan_skills_dir(&mut out, &root, label);
            } else {
                scan_managed_cache(&mut out, &root, label, 0);
            }
        }
    }
    if let Some(workspace) = workspace {
        for dir in PROJECT_DIRS {
            let label = format!("Project · {dir}");
            scan_skills_dir(&mut out, &workspace.join(dir), &label);
        }
    }
    out.sort_by(|a, b| (&a.name, &a.source).cmp(&(&b.name, &b.source)));
    out.dedup_by(|a, b| a.skill_md == b.skill_md);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "rscode-skills-{label}-{}-{nanos}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, relative: &str, content: &str) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn skills_discover_project_and_managed_layout() {
        let home = TempDir::new("home");
        let project = TempDir::new("project");
        home.write(
            ".grok/managed-skills/deploy/SKILL.md",
            "# deploy\nDeploy steps.\n",
        );
        project.write(".agents/skills/port/SKILL.md", "# port\nPort notes.\n");
        let skills = discover(Some(home.0.as_path()), Some(project.0.as_path()));
        let names: Vec<_> = skills.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"deploy"));
        assert!(names.contains(&"port"));
        assert!(
            skills
                .iter()
                .any(|s| s.source.contains("managed-skills") && s.name == "deploy")
        );
    }
}