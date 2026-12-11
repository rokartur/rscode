use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::{file, folder};

fn temp(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("inside-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(path.join("target")).unwrap();
    std::fs::create_dir_all(path.join("outside")).unwrap();
    path.canonicalize().unwrap()
}

#[test]
fn a_link_inside_the_target_is_followed_and_one_leading_out_refused() {
    let root = temp("folder");
    let target = root.join("target");
    std::fs::create_dir_all(target.join("real")).unwrap();
    symlink("real", target.join("near")).unwrap();
    symlink(root.join("outside"), target.join("far")).unwrap();
    assert_eq!(folder(&target, Path::new("near/made")).unwrap(), target.join("real/made"));
    assert!(target.join("real/made").is_dir());
    let error = folder(&target, Path::new("far/made")).unwrap_err().to_string();
    assert_eq!(error, format!("{} leads outside {}.", target.join("far").display(), target.display()));
    assert!(file(&target, Path::new("far/file")).is_err());
    assert!(!root.join("outside/made").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_link_in_a_file_s_place_is_removed_not_followed() {
    let root = temp("file");
    let target = root.join("target");
    std::fs::write(root.join("outside/victim"), "kept").unwrap();
    symlink(root.join("outside/victim"), target.join("server")).unwrap();
    let path = file(&target, Path::new("server")).unwrap();
    assert_eq!(path, target.join("server"));
    assert!(std::fs::symlink_metadata(&path).is_err());
    std::fs::write(&path, "written").unwrap();
    assert_eq!(std::fs::read_to_string(root.join("outside/victim")).unwrap(), "kept");
    std::fs::remove_dir_all(&root).unwrap();
}
