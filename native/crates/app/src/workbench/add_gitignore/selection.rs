//! Explorer rules belong to the deepest registered Git repository containing the selection.
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use crate::nls::localize_key;

pub(super) fn root_for<'a>(roots: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
    let root = roots.iter().filter(|root| files::path_is_equal_or_parent(path, root)).max_by_key(|root| root.components().count())?;
    let relative = files::strip_prefix_platform(path, root)?;
    if relative.as_os_str().is_empty() || relative.file_name()?.eq_ignore_ascii_case(".gitignore") || relative.components().any(|part| !matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git"))) {
        return None;
    }
    Some(root)
}

pub(super) fn append(root: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let mut rules = Vec::new();
    for path in paths {
        let mut rule = String::new();
        let relative = files::strip_prefix_platform(path, root).ok_or(io::ErrorKind::InvalidInput)?;
        for component in &relative {
            let name = component.to_str().filter(|name| !name.contains(['\r', '\n'])).ok_or_else(|| io::Error::other(localize_key(Some("rscode/workbench/addGitignore#invalidName"), "Cannot represent this file name in .gitignore").into_owned()))?;
            rule.push('/');
            for ch in name.chars() {
                if "\\*?[]!# ".contains(ch) {
                    rule.push('\\');
                }
                rule.push(ch);
            }
        }
        if path.symlink_metadata()?.is_dir() {
            rule.push('/');
        }
        rules.push((relative, rule));
    }
    let path = root.join(".gitignore");
    if path.symlink_metadata().is_ok_and(|file| !file.is_file()) {
        return Err(io::Error::other(localize_key(Some("rscode/workbench/addGitignore#unsafeTarget"), "Refusing to write a link or non-file .gitignore").into_owned()));
    }
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    let mut file = options.read(true).append(true).create(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(localize_key(Some("rscode/workbench/addGitignore#regularFile"), "Expected a regular .gitignore file").into_owned()));
    }
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    if text.contains(&0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let start = text.len();
    let newline: &[u8] = if text.windows(2).any(|pair| pair == b"\r\n") { b"\r\n" } else { b"\n" };
    for (relative, rule) in rules {
        let rule = rule.as_bytes();
        let mut later_negation = false;
        if text.rsplit(|&byte| byte == b'\n').any(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            later_negation |= line.starts_with(b"!");
            line == rule || line == &rule[1..]
        }) && (!later_negation || still_ignored(root, &relative)?) {
            continue;
        }
        if !text.is_empty() && !text.ends_with(b"\n") {
            text.extend_from_slice(newline);
        }
        text.extend_from_slice(rule);
        text.extend_from_slice(newline);
    }
    file.write_all(&text[start..])
}

// A later negation can be a glob. Ask Git only when an existing rule might have been overridden.
fn still_ignored(root: &Path, relative: &Path) -> io::Result<bool> {
    use std::process::{Command, Stdio};

    let mut git = Command::new("git");
    git.arg("-C").arg(root).args(["check-ignore", "--quiet", "--no-index", "--"]).arg(relative).stdin(Stdio::null());
    #[cfg(windows)]
    exthost::detach_console(&mut git);
    let result = git.output()?;
    match result.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(io::Error::other(String::from_utf8_lossy(&result.stderr).into_owned())),
    }
}

#[cfg(windows)]
#[test]
fn explorer_matches_the_registered_git_root_across_directory_casing() {
    let root = PathBuf::from(r"C:\Work\Repo");
    assert_eq!(root_for(std::slice::from_ref(&root), Path::new(r"c:\work\repo\a.txt")), Some(root.as_path()));
}

#[test]
fn a_later_negation_overrides_only_the_matching_rule() {
    use std::fs;
    use std::process::Command;

    let root = std::env::temp_dir().join(format!("rscode-ignore-rules-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    assert!(Command::new("git").args(["init", "--quiet"]).arg(&root).status().unwrap().success());
    let ignore = root.join(".gitignore");
    fs::write(&ignore, b"# caf\xe9\n/a.txt\n/b.txt\n!a.*").unwrap();
    let paths = [root.join("a.txt"), root.join("b.txt")];
    for path in &paths {
        fs::write(path, "").unwrap();
    }
    for _ in 0..2 {
        append(&root, &paths).unwrap();
        assert_eq!(fs::read(&ignore).unwrap(), b"# caf\xe9\n/a.txt\n/b.txt\n!a.*\n/a.txt\n");
    }
    fs::remove_dir_all(root).unwrap();
}
