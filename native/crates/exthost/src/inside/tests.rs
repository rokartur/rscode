use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::{file, folder};

fn temp(name: &str) -> PathBuf {
    let path = vfs::env::temp_dir().join(format!("inside-{name}-{}", vfs::process::id()));
    let _ = vfs::fs::remove_dir_all(&path);
    vfs::fs::create_dir_all(path.join("target")).unwrap();
    vfs::fs::create_dir_all(path.join("outside")).unwrap();
    vfs::canonicalize(&path).unwrap()
}

#[test]
fn a_link_inside_the_target_is_followed_and_one_leading_out_refused() {
    let root = temp("folder");
    let target = root.join("target");
    vfs::fs::create_dir_all(target.join("real")).unwrap();
    symlink("real", target.join("near")).unwrap();
    symlink(root.join("outside"), target.join("far")).unwrap();
    assert_eq!(folder(&target, Path::new("near/made")).unwrap(), target.join("real/made"));
    assert!(vfs::is_dir(target.join("real/made")));
    let error = folder(&target, Path::new("far/made")).unwrap_err().to_string();
    assert_eq!(error, format!("{} leads outside {}.", target.join("far").display(), target.display()));
    assert!(file(&target, Path::new("far/file")).is_err());
    assert!(!vfs::exists(root.join("outside/made")));
    vfs::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_link_in_a_file_s_place_is_removed_not_followed() {
    let root = temp("file");
    let target = root.join("target");
    vfs::fs::write(root.join("outside/victim"), "kept").unwrap();
    symlink(root.join("outside/victim"), target.join("server")).unwrap();
    let path = file(&target, Path::new("server")).unwrap();
    assert_eq!(path, target.join("server"));
    assert!(vfs::fs::symlink_metadata(&path).is_err());
    vfs::fs::write(&path, "written").unwrap();
    assert_eq!(vfs::fs::read_to_string(root.join("outside/victim")).unwrap(), "kept");
    vfs::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_hard_link_in_a_file_s_place_is_removed_not_written_through() {
    let root = temp("hard");
    let target = root.join("target");
    vfs::fs::write(root.join("outside/victim"), "kept").unwrap();
    vfs::fs::hard_link(root.join("outside/victim"), target.join("server")).unwrap();
    vfs::fs::write(file(&target, Path::new("server")).unwrap(), "written").unwrap();
    assert_eq!(vfs::fs::read_to_string(root.join("outside/victim")).unwrap(), "kept");
    assert_eq!(vfs::fs::read_to_string(target.join("server")).unwrap(), "written");
    vfs::fs::remove_dir_all(&root).unwrap();
}

/// APFS and NTFS find `Far` for `far`: the link is refused there, and on a disk that keeps case `far` is a new folder.
#[test]
fn a_link_named_in_another_letter_case_leads_nowhere_outside() {
    let root = temp("case");
    let target = root.join("target");
    symlink(root.join("outside"), target.join("Far")).unwrap();
    vfs::fs::write(root.join("outside/victim"), "kept").unwrap();
    symlink(root.join("outside/victim"), target.join("Server")).unwrap();
    let ignores_case = vfs::exists(root.join("TARGET"));
    assert_eq!(folder(&target, Path::new("far/made")).is_err(), ignores_case);
    vfs::fs::write(file(&target, Path::new("server")).unwrap(), "written").unwrap();
    assert!(!vfs::exists(root.join("outside/made")));
    assert_eq!(vfs::fs::read_to_string(root.join("outside/victim")).unwrap(), "kept");
    vfs::fs::remove_dir_all(&root).unwrap();
}
