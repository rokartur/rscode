//! Ported from workingCopyBackupService.test.ts (electron-browser).

use super::*;

fn file(path: &str) -> Uri {
    Uri::new("file", "", path, "", "").unwrap()
}

fn untitled(name: &str) -> Uri {
    Uri::new("untitled", "", name, "", "").unwrap()
}

fn home(name: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("rscode-backups-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    home
}

#[test]
fn hash_identifier_matches_the_upstream_hashes() {
    // "If these hashes change people will lose their backed up files".
    assert_eq!(hash_identifier(&untitled("Untitled-1"), ""), "-7f9c1a2e");
    assert_eq!(hash_identifier(&file("/foo"), ""), "20eb3560");
    assert_eq!(hash_identifier(&Uri::new("vscode-custom", "", "somePath", "", "").unwrap(), ""), "-44972d98");
}

#[test]
fn typed_hash_identifiers_match_the_upstream_hashes() {
    assert_eq!(hash_identifier(&untitled("Untitled-1"), "hashTest"), "-8ad5f4f");
    assert_eq!(hash_identifier(&file("/foo"), "hashTest"), "51e56bf");
    assert_eq!(hash_identifier(&Uri::new("vscode-custom", "", "somePath", "", "").unwrap(), "hashTest"), "502149c7");
    assert_eq!(hash_identifier(&Uri::new("vscode-fragment", "", "", "", "frag").unwrap(), "hashTest"), "6e82ca57");
}

#[test]
fn a_typed_backup_keeps_its_type_id_and_bytes() {
    let home = home("typed");
    let bytes = [b'{', 0xff, b'\n', b'}'];
    write(&home, &file("/a.ipynb"), "notebook/jupyter-notebook/jupyter-notebook", None, &bytes).unwrap();
    let backup = resolve(&backup_path(&home, &file("/a.ipynb"), "notebook/jupyter-notebook/jupyter-notebook")).unwrap();
    assert_eq!(backup, Backup { resource: file("/a.ipynb"), type_id: "notebook/jupyter-notebook/jupyter-notebook".into(), meta: None, content: bytes.to_vec() });
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn backup_paths_are_home_scheme_hash() {
    let home = Path::new("/backups/ws");
    assert_eq!(backup_path(home, &file("/foo"), ""), home.join("file/20eb3560"));
    assert_eq!(backup_path(home, &untitled("Untitled-1"), ""), home.join("untitled/-7f9c1a2e"));
}

#[test]
fn a_backup_holds_the_preamble_then_the_text() {
    let home = home("write");
    let resource = file("/foo");
    write(&home, &resource, "", None, b"").unwrap();
    assert_eq!(std::fs::read_to_string(backup_path(&home, &resource, "")).unwrap(), "file:///foo {\"typeId\":\"\"}\n");
    write(&home, &resource, "", Some(&json!({ "etag": "678", "orphaned": true })), b"test").unwrap();
    assert_eq!(std::fs::read_to_string(backup_path(&home, &resource, "")).unwrap(), "file:///foo {\"etag\":\"678\",\"orphaned\":true,\"typeId\":\"\"}\ntest");
    assert_eq!(list(&home), vec![backup_path(&home, &resource, "")]);
    discard(&home, &resource, "");
    assert!(list(&home).is_empty());
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn resolve_gives_the_text_and_the_meta_back() {
    let home = home("resolve");
    let contents = "Lorem ipsum dolor öäü sit amet \nadipiscing ßß elit\nconsectetur ";
    let meta = json!({ "mtime": 1, "size": 888, "etag": "x", "orphaned": false });
    write(&home, &file("/foo bar.txt"), "", Some(&meta), contents.as_bytes()).unwrap();
    let backup = resolve(&backup_path(&home, &file("/foo bar.txt"), "")).unwrap();
    assert_eq!(backup, Backup { resource: file("/foo bar.txt"), type_id: String::new(), meta: Some(meta), content: contents.into() });
    write(&home, &untitled("Untitled-1"), "", None, b"").unwrap();
    assert_eq!(resolve(&backup_path(&home, &untitled("Untitled-1"), "")).unwrap().meta, None);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn too_large_meta_is_left_out() {
    let home = home("large");
    let meta = json!({ "etag": "Large String".repeat(100 * 1024), "size": 888 });
    write(&home, &file("/foo"), "", Some(&meta), b"text").unwrap();
    let backup = resolve(&backup_path(&home, &file("/foo"), "")).unwrap();
    assert_eq!((backup.meta, backup.content.as_slice()), (None, b"text".as_slice()));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn broken_meta_and_invalid_backups() {
    let home = home("broken");
    let path = backup_path(&home, &file("/foo"), "");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "file:///foo {broken\ntext").unwrap();
    assert_eq!(resolve(&path).unwrap(), Backup { resource: file("/foo"), type_id: String::new(), meta: None, content: "text".into() });
    std::fs::write(&path, "").unwrap();
    assert_eq!(resolve(&path), None, "empty file");
    std::fs::write(&path, "file:///foo").unwrap();
    assert_eq!(resolve(&path), None, "no preamble end");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn empty_window_backups_are_the_registered_folders_with_backups() {
    let user_data = home("workspaces");
    register(&user_data, "emptyWindows", json!({ "backupFolder": "1" }));
    register(&user_data, "emptyWindows", json!({ "backupFolder": "2" }));
    register(&user_data, "emptyWindows", json!({ "backupFolder": "2" }));
    write(&user_data.join("Backups/2"), &untitled("Untitled-1"), "", None, b"x").unwrap();
    assert_eq!(empty_window_backups(&user_data), vec!["2".to_owned()]);
    let workspaces: Value = serde_json::from_slice(&std::fs::read(workspaces_file(&user_data)).unwrap()).unwrap();
    assert_eq!(workspaces["emptyWindows"], json!([{ "backupFolder": "1" }, { "backupFolder": "2" }]));
    std::fs::remove_dir_all(&user_data).unwrap();
}

/// A draft whose file cannot get another hard link, as on exFAT, which has none: NTFS stops at 1023.
#[cfg(windows)]
#[test]
fn a_draft_is_adopted_where_no_hard_link_can_be_made() {
    let dir = home("no-hard-links");
    let (old, new) = (dir.join("old"), dir.join("new"));
    write(&old, &file("/c:/a.txt"), "", None, b"draft").unwrap();
    let draft = list(&old).remove(0);
    for link in 0..1023 {
        std::fs::hard_link(&draft, dir.join(format!("link-{link}"))).unwrap();
    }
    assert!(std::fs::hard_link(&draft, dir.join("one-more")).is_err());
    adopt(&new, Some(&old)).unwrap();
    assert_eq!(list(&old), [] as [PathBuf; 0]);
    assert_eq!(resolve(&backup_path(&new, &file("/c:/a.txt"), "")).unwrap().content, b"draft");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A draft is moved in one step: there is no moment with both names, after which the old one, by then perhaps another
/// process's newer draft, would be deleted.
#[cfg(windows)]
#[test]
fn a_draft_is_never_under_both_names() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = home("one-step");
    let (old, new) = (dir.join("old"), dir.join("new"));
    write(&old, &file("/c:/a.txt"), "", None, b"draft").unwrap();
    // Read and write shared but not delete: the old name cannot be removed.
    let held = std::fs::File::options().read(true).share_mode(3).open(list(&old).remove(0)).unwrap();
    adopt(&new, Some(&old)).unwrap_err();
    assert_eq!((list(&old).len(), list(&new).len()), (1, 0));
    drop(held);
    adopt(&new, Some(&old)).unwrap();
    assert_eq!((list(&old).len(), list(&new).len()), (0, 1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_move_never_replaces_an_existing_file() {
    let dir = home("no-replace");
    std::fs::create_dir_all(&dir).unwrap();
    let (from, to) = (dir.join("from"), dir.join("to"));
    std::fs::write(&from, "draft").unwrap();
    std::fs::write(&to, "another process's").unwrap();
    move_no_replace(&from, &to).unwrap_err();
    assert_eq!([&from, &to].map(|path| std::fs::read_to_string(path).unwrap()), ["draft", "another process's"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A resource too long for the meta still has its whole preamble read; a file without a preamble end keeps its name.
#[cfg(windows)]
#[test]
fn a_large_draft_and_a_cut_short_one_are_adopted() {
    let dir = home("large-draft");
    let (old, new) = (dir.join("old"), dir.join("new"));
    let resource = file(&format!("/c:/{}.txt", "a".repeat(3 * PREAMBLE_MAX_LENGTH)));
    let content = vec![b'x'; 1 << 22];
    write(&old, &resource, "", Some(&json!({ "mtime": 1 })), &content).unwrap();
    std::fs::rename(backup_path(&old, &resource, ""), old.join("file/legacy")).unwrap();
    std::fs::write(old.join("file/cut"), "file:///c%3A/b.txt {").unwrap();
    adopt(&new, Some(&old)).unwrap();
    assert_eq!(resolve(&backup_path(&new, &resource, "")).unwrap().content, content);
    assert_eq!(std::fs::read_to_string(new.join("file/cut")).unwrap(), "file:///c%3A/b.txt {");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_header_is_read_without_the_content() {
    struct Fails;
    impl Read for Fails {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::Other.into())
        }
    }
    let (resource, ..) = read_header(b"file:///a {\"typeId\":\"\"}\n".chain(Fails)).unwrap().unwrap();
    assert_eq!(resource, file("/a"));
    assert!(read_header(&b"file:///a {}"[..]).unwrap().is_none());
}

#[cfg(windows)]
#[test]
fn a_draft_that_cannot_be_read_stays_where_it_is() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = home("unreadable");
    std::fs::create_dir_all(dir.join("file")).unwrap();
    std::fs::write(dir.join("file/legacy"), "file:///c%3A/a.txt {\"typeId\":\"\"}\ndraft").unwrap();
    let held = std::fs::File::options().read(true).share_mode(0).open(dir.join("file/legacy")).unwrap();
    let error = adopt(&dir, None).unwrap_err().to_string();
    assert!(error.contains("legacy"), "{error}");
    assert_eq!(list(&dir), [dir.join("file").join("legacy")]);
    drop(held);
    adopt(&dir, None).unwrap();
    assert_eq!(list(&dir), [backup_path(&dir, &file("/c:/a.txt"), "")]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_draft_under_a_long_path_is_adopted() {
    let dir = home("long-path");
    let deep = dir.join("a".repeat(150)).join("b".repeat(150));
    let (old, new) = (deep.join("old"), deep.join("new"));
    write(&old, &file("/c:/a.txt"), "", None, b"draft").unwrap();
    adopt(&new, Some(&old)).unwrap();
    assert_eq!(resolve(&backup_path(&new, &file("/c:/a.txt"), "")).unwrap().content, b"draft");
    std::fs::remove_dir_all(dir).unwrap();
}
