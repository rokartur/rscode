//! Ephemeral git worktrees for parallel edit workers.

use std::path::{Path, PathBuf};
use std::process::Command;

const WORKTREES: &str = "worktrees";

pub fn worktrees_root(workspace: &Path, mission_id: &str) -> PathBuf {
    workspace
        .join(".rustcoderagent")
        .join(WORKTREES)
        .join(crate::team::mission_slug(mission_id))
}

pub fn worker_path(workspace: &Path, mission_id: &str, worker_id: &str) -> PathBuf {
    worktrees_root(workspace, mission_id).join(worker_slug(worker_id))
}

fn worker_slug(raw: &str) -> String {
    let slug: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
        .take(48)
        .collect();
    if slug.is_empty() {
        "worker".into()
    } else {
        slug
    }
}

fn git(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(workspace)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Create or reuse a detached worktree for a swarm worker. Requires a git repo.
pub fn ensure(workspace: &Path, mission_id: &str, worker_id: &str) -> Result<PathBuf, String> {
    git(workspace, &["rev-parse", "--is-inside-work-tree"])?;
    let root = workspace.canonicalize().map_err(|e| e.to_string())?;
    let path = worker_path(&root, mission_id, worker_id);
    let parent = path.parent().expect("worker directory has a parent");
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if parent.canonicalize().map_err(|e| e.to_string())? != parent || path.is_symlink() {
        return Err("worktree path must not contain symlinks".into());
    }
    if path.is_dir() {
        let top = git(&path, &["rev-parse", "--show-toplevel"])?;
        if Path::new(&top) != path || !path.join(".git").is_file() {
            return Err("worker directory is not a linked worktree".into());
        }
        return Ok(path);
    }
    let path_arg = path.display().to_string();
    git(
        workspace,
        &["worktree", "add", "--detach", path_arg.as_str(), "HEAD"],
    )?;
    Ok(path)
}

pub fn remove(workspace: &Path, mission_id: &str, worker_id: &str) -> Result<(), String> {
    let path = worker_path(workspace, mission_id, worker_id);
    if !path.is_dir() {
        return Ok(());
    }
    let path_arg = path.display().to_string();
    git(
        workspace,
        &["worktree", "remove", "--force", path_arg.as_str()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn setup_repo() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("rscode_wt_{n}"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&base)
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.email", "t@test"])
            .current_dir(&base)
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.name", "t"])
            .current_dir(&base)
            .status()
            .unwrap();
        std::fs::write(base.join("README"), "hi").unwrap();
        Command::new("git")
            .args(["add", "README"])
            .current_dir(&base)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-qm", "init"])
            .current_dir(&base)
            .status()
            .unwrap();
        base
    }

    #[test]
    fn create_worktree_for_worker() {
        let repo = setup_repo();
        let wt = ensure(&repo, "m1", "a").expect("worktree");
        assert!(wt.join("README").is_file());
        let wt2 = ensure(&repo, "m1", "a").expect("reuse");
        assert_eq!(wt, wt2);
        remove(&repo, "m1", "a").expect("remove");
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn concurrent_workers_have_independent_files() {
        let repo = setup_repo();
        std::thread::scope(|scope| {
            for id in ["first", "second"] {
                let root = &repo;
                scope.spawn(move || {
                    let tree = ensure(root, "mission", id).unwrap();
                    std::fs::write(tree.join("README"), id).unwrap();
                });
            }
        });
        for id in ["first", "second"] {
            let tree = ensure(&repo, "mission", id).unwrap();
            assert_eq!(std::fs::read_to_string(tree.join("README")).unwrap(), id);
            remove(&repo, "mission", id).unwrap();
        }
        assert_eq!(std::fs::read_to_string(repo.join("README")).unwrap(), "hi");
        std::fs::remove_dir_all(repo).unwrap();
    }
}