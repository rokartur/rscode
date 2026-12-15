use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

fn kind<T: std::fmt::Debug>(result: io::Result<T>) -> ErrorKind {
    result.expect_err("an error").kind()
}

fn names(tree: &Tree, path: &str) -> Vec<String> {
    tree.read_dir(path).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
}

fn options() -> OpenOptions {
    OpenOptions::new()
}

#[test]
fn a_written_file_reads_back() {
    let tree = Tree::new();
    tree.write("/a.txt", "hello").unwrap();
    assert_eq!(tree.read("/a.txt").unwrap(), b"hello");
    assert_eq!(tree.read_to_string("/a.txt").unwrap(), "hello");
    tree.write("/a.txt", [0xff, 0xfe]).unwrap();
    assert_eq!(tree.read("/a.txt").unwrap(), [0xff, 0xfe]);
    assert_eq!(kind(tree.read_to_string("/a.txt")), ErrorKind::InvalidData);
}

#[test]
fn a_write_needs_its_folder() {
    let tree = Tree::new();
    assert_eq!(kind(tree.write("/missing/a.txt", "x")), ErrorKind::NotFound);
    assert_eq!(kind(tree.create_dir("/missing/child")), ErrorKind::NotFound);
    tree.write("/file", "x").unwrap();
    assert_eq!(kind(tree.write("/file/a.txt", "x")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.create_dir("/file/child")), ErrorKind::NotADirectory);
    assert!(!tree.exists("/missing").unwrap());
}

#[test]
fn a_read_names_what_is_wrong() {
    let tree = Tree::new();
    tree.create_dir("/dir").unwrap();
    tree.write("/file", "x").unwrap();
    assert_eq!(kind(tree.read("/none")), ErrorKind::NotFound);
    assert_eq!(kind(tree.read("/dir")), ErrorKind::IsADirectory);
    assert_eq!(kind(tree.read("/file/below")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.read("")), ErrorKind::NotFound);
    assert_eq!(kind(tree.write("/dir", "x")), ErrorKind::IsADirectory);
    assert_eq!(kind(tree.write("/", "x")), ErrorKind::IsADirectory);
    assert_eq!(kind(tree.metadata("/none")), ErrorKind::NotFound);
    assert_eq!(kind(tree.read_dir("/none")), ErrorKind::NotFound);
    assert_eq!(kind(tree.read_dir("/file")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.exists("/file/below")), ErrorKind::NotADirectory);
}

#[test]
fn create_dir_makes_one_folder() {
    let tree = Tree::new();
    tree.create_dir("/a").unwrap();
    assert!(tree.metadata("/a").unwrap().is_dir());
    assert_eq!(kind(tree.create_dir("/a")), ErrorKind::AlreadyExists);
    assert_eq!(kind(tree.create_dir("/")), ErrorKind::AlreadyExists);
    tree.write("/file", "x").unwrap();
    assert_eq!(kind(tree.create_dir("/file")), ErrorKind::AlreadyExists);
}

#[test]
fn create_dir_all_makes_every_folder() {
    let tree = Tree::new();
    tree.create_dir_all("/a/b/c").unwrap();
    assert!(tree.metadata("/a/b/c").unwrap().is_dir());
    tree.create_dir_all("/a/b/c").unwrap();
    tree.create_dir_all("/").unwrap();
    tree.write("/a/file", "x").unwrap();
    assert_eq!(kind(tree.create_dir_all("/a/file")), ErrorKind::AlreadyExists);
    assert_eq!(kind(tree.create_dir_all("/a/file/below")), ErrorKind::NotADirectory);
    assert_eq!(tree.read("/a/file").unwrap(), b"x");
}

#[test]
fn read_dir_lists_the_direct_children() {
    let tree = Tree::new();
    tree.create_dir_all("/root/sub/deep").unwrap();
    tree.write("/root/b.txt", "bb").unwrap();
    tree.write("/root/a.txt", "a").unwrap();
    tree.write("/root/sub/inner.txt", "").unwrap();
    tree.write("/rootless", "").unwrap();
    assert_eq!(names(&tree, "/root"), ["a.txt", "b.txt", "sub"]);
    assert_eq!(names(&tree, "/"), ["root", "rootless"]);
    assert_eq!(names(&tree, "/root/sub/deep"), [""; 0]);

    let entries: Vec<DirEntry> = tree.read_dir("/root").unwrap().map(Result::unwrap).collect();
    assert_eq!(entries[1].path(), Path::new("/root/b.txt"));
    assert!(entries[1].file_type().unwrap().is_file());
    assert_eq!(entries[1].metadata().unwrap().len(), 2);
    assert!(entries[2].file_type().unwrap().is_dir());
    assert!(entries[2].metadata().unwrap().is_dir());

    // An entry's path starts with the path that was asked for, as on a disk.
    let relative: Vec<PathBuf> = tree.read_dir("root/./sub").unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(relative, [Path::new("root/./sub/deep"), Path::new("root/./sub/inner.txt")]);
}

#[test]
fn rename_moves_a_folder_with_its_children() {
    let tree = Tree::new();
    tree.create_dir_all("/from/sub").unwrap();
    tree.write("/from/a.txt", "a").unwrap();
    tree.write("/from/sub/b.txt", "b").unwrap();
    tree.create_dir("/to").unwrap();
    tree.rename("/from", "/to/moved").unwrap();
    assert!(!tree.exists("/from").unwrap());
    assert_eq!(tree.read("/to/moved/a.txt").unwrap(), b"a");
    assert_eq!(tree.read("/to/moved/sub/b.txt").unwrap(), b"b");
    assert_eq!(names(&tree, "/to/moved"), ["a.txt", "sub"]);
}

#[test]
fn rename_replaces_what_a_disk_lets_it_replace() {
    let tree = Tree::new();
    tree.write("/a", "a").unwrap();
    tree.write("/b", "b").unwrap();
    tree.create_dir_all("/full/child").unwrap();
    tree.create_dir("/empty").unwrap();
    tree.create_dir("/dir").unwrap();

    tree.rename("/a", "/b").unwrap();
    assert_eq!(tree.read("/b").unwrap(), b"a");
    assert_eq!(kind(tree.read("/a")), ErrorKind::NotFound);
    tree.rename("/b", "/b").unwrap();

    assert_eq!(kind(tree.rename("/none", "/x")), ErrorKind::NotFound);
    assert_eq!(kind(tree.rename("/b", "/none/x")), ErrorKind::NotFound);
    assert_eq!(kind(tree.rename("/b", "/dir")), ErrorKind::IsADirectory);
    assert_eq!(kind(tree.rename("/dir", "/b")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.rename("/dir", "/full")), ErrorKind::DirectoryNotEmpty);
    assert_eq!(kind(tree.rename("/full", "/full/child/inside")), ErrorKind::InvalidInput);
    tree.rename("/full", "/empty").unwrap();
    assert_eq!(names(&tree, "/empty"), ["child"]);
    assert_eq!(tree.read("/b").unwrap(), b"a");
}

#[test]
fn remove_file_takes_a_file_only() {
    let tree = Tree::new();
    tree.create_dir("/dir").unwrap();
    tree.write("/dir/file", "x").unwrap();
    assert_eq!(kind(tree.remove_file("/dir")), ErrorKind::IsADirectory);
    assert_eq!(kind(tree.remove_file("/dir/none")), ErrorKind::NotFound);
    tree.remove_file("/dir/file").unwrap();
    assert_eq!(kind(tree.remove_file("/dir/file")), ErrorKind::NotFound);
}

#[test]
fn remove_dir_refuses_a_folder_with_children() {
    let tree = Tree::new();
    tree.create_dir_all("/dir/sub").unwrap();
    tree.write("/file", "x").unwrap();
    assert_eq!(kind(tree.remove_dir("/dir")), ErrorKind::DirectoryNotEmpty);
    assert_eq!(kind(tree.remove_dir("/file")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.remove_dir("/none")), ErrorKind::NotFound);
    tree.remove_dir("/dir/sub").unwrap();
    tree.remove_dir("/dir").unwrap();
    assert!(!tree.exists("/dir").unwrap());
}

#[test]
fn remove_dir_all_takes_the_children() {
    let tree = Tree::new();
    tree.create_dir_all("/dir/sub/deep").unwrap();
    tree.write("/dir/sub/file", "x").unwrap();
    tree.write("/dirt", "stays").unwrap();
    tree.remove_dir_all("/dir").unwrap();
    assert!(!tree.exists("/dir").unwrap());
    assert!(!tree.exists("/dir/sub/file").unwrap());
    assert_eq!(names(&tree, "/"), ["dirt"]);
    assert_eq!(kind(tree.remove_dir_all("/dir")), ErrorKind::NotFound);
    assert_eq!(kind(tree.remove_dir_all("/dirt")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.remove_dir_all("/")), ErrorKind::PermissionDenied);
}

#[test]
fn copy_writes_the_bytes_of_a_file() {
    let tree = Tree::new();
    tree.create_dir("/dir").unwrap();
    tree.write("/a", "abc").unwrap();
    tree.write("/b", "longer than a").unwrap();
    assert_eq!(tree.copy("/a", "/b").unwrap(), 3);
    assert_eq!(tree.copy("/a", "/dir/c").unwrap(), 3);
    assert_eq!(tree.read("/b").unwrap(), b"abc");
    assert_eq!(tree.read("/dir/c").unwrap(), b"abc");
    tree.write("/a", "changed").unwrap();
    assert_eq!(tree.read("/b").unwrap(), b"abc");
    assert_eq!(kind(tree.copy("/none", "/x")), ErrorKind::NotFound);
    assert_eq!(kind(tree.copy("/dir", "/x")), ErrorKind::InvalidInput);
    assert_eq!(kind(tree.copy("/a", "/none/x")), ErrorKind::NotFound);
}

#[test]
fn a_hard_link_shares_the_bytes() {
    let tree = Tree::new();
    tree.write("/a", "one").unwrap();
    tree.hard_link("/a", "/b").unwrap();
    tree.write("/a", "two").unwrap();
    assert_eq!(tree.read("/b").unwrap(), b"two");
    tree.remove_file("/a").unwrap();
    assert_eq!(tree.read("/b").unwrap(), b"two");
    assert_eq!(kind(tree.hard_link("/b", "/b")), ErrorKind::AlreadyExists);
    assert_eq!(kind(tree.hard_link("/none", "/c")), ErrorKind::NotFound);
}

#[test]
fn open_options_choose_how_a_file_opens() {
    let tree = Tree::new();
    tree.write("/log", "one").unwrap();

    let mut file = tree.open("/log", options().append(true)).unwrap();
    file.write_all(b" two").unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(b" three").unwrap();
    assert_eq!(tree.read("/log").unwrap(), b"one two three");

    tree.open("/log", options().write(true)).unwrap().write_all(b"ONE").unwrap();
    assert_eq!(tree.read("/log").unwrap(), b"ONE two three");

    tree.open("/log", options().write(true).truncate(true)).unwrap().write_all(b"cut").unwrap();
    assert_eq!(tree.read("/log").unwrap(), b"cut");

    assert_eq!(kind(tree.open("/log", options().write(true).create_new(true))), ErrorKind::AlreadyExists);
    tree.open("/new", options().write(true).create_new(true)).unwrap().write_all(b"new").unwrap();
    assert_eq!(tree.read("/new").unwrap(), b"new");

    assert_eq!(kind(tree.open("/none", options().write(true))), ErrorKind::NotFound);
    tree.open("/made", options().write(true).create(true)).unwrap();
    assert_eq!(tree.read("/made").unwrap(), b"");
    tree.open("/log", options().write(true).create(true)).unwrap();
    assert_eq!(tree.read("/log").unwrap(), b"cut");
    assert_eq!(kind(tree.open("/none/file", options().write(true).create(true))), ErrorKind::NotFound);

    assert_eq!(kind(tree.open("/log", &options())), ErrorKind::InvalidInput);
    assert_eq!(kind(tree.open("/log", options().read(true).create(true))), ErrorKind::InvalidInput);
    assert_eq!(kind(tree.open("/log", options().read(true).truncate(true))), ErrorKind::InvalidInput);
    assert_eq!(kind(tree.open("/log", options().append(true).truncate(true))), ErrorKind::InvalidInput);
}

#[test]
fn a_handle_reads_and_writes_what_it_was_opened_for() {
    let tree = Tree::new();
    tree.create_dir("/dir").unwrap();
    tree.write("/file", "abc").unwrap();

    let mut reader = tree.open("/file", options().read(true)).unwrap();
    assert_eq!(kind(reader.write(b"x")), ErrorKind::PermissionDenied);
    assert_eq!(kind(reader.set_len(0)), ErrorKind::PermissionDenied);
    let mut writer = tree.open("/file", options().write(true)).unwrap();
    assert_eq!(kind(writer.read(&mut [0; 4])), ErrorKind::PermissionDenied);

    assert_eq!(kind(tree.open("/dir", options().write(true))), ErrorKind::IsADirectory);
    let mut folder = tree.open("/dir", options().read(true)).unwrap();
    assert!(folder.metadata().unwrap().is_dir());
    assert_eq!(kind(folder.read(&mut [0; 4])), ErrorKind::IsADirectory);
}

#[test]
fn a_file_seeks_and_reads() {
    let tree = Tree::new();
    tree.write("/file", "0123456789").unwrap();
    let mut file = tree.open("/file", options().read(true).write(true)).unwrap();

    let mut buffer = [0; 4];
    file.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"0123");
    assert_eq!(file.stream_position().unwrap(), 4);
    assert_eq!(file.seek(SeekFrom::Current(2)).unwrap(), 6);
    file.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"6789");
    assert_eq!(file.read(&mut buffer).unwrap(), 0);

    assert_eq!(file.seek(SeekFrom::End(-3)).unwrap(), 7);
    let mut rest = String::new();
    file.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "789");
    assert_eq!(kind(file.seek(SeekFrom::Current(-11))), ErrorKind::InvalidInput);

    // A write past the end fills the gap with zeros.
    file.seek(SeekFrom::Start(12)).unwrap();
    file.write_all(b"!").unwrap();
    assert_eq!(tree.read("/file").unwrap(), b"0123456789\0\0!");
    file.set_len(2).unwrap();
    assert_eq!(tree.read("/file").unwrap(), b"01");
    assert_eq!(file.read(&mut buffer).unwrap(), 0);

    // A clone and a shared reference move the one cursor.
    let clone = file.try_clone().unwrap();
    (&clone).seek(SeekFrom::Start(1)).unwrap();
    assert_eq!((&file).read(&mut buffer).unwrap(), 1);
    assert_eq!(buffer[0], b'1');
    file.sync_all().unwrap();
    file.sync_data().unwrap();
    file.flush().unwrap();
}

#[test]
fn an_open_file_outlives_its_name() {
    let tree = Tree::new();
    tree.write("/a", "kept").unwrap();
    let mut file = tree.open("/a", options().read(true)).unwrap();
    tree.rename("/a", "/b").unwrap();
    tree.remove_file("/b").unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    assert_eq!(text, "kept");
}

#[test]
fn metadata_tells_the_kind_the_length_and_the_times() {
    let tree = Tree::new();
    let before = SystemTime::now();
    tree.create_dir("/dir").unwrap();
    tree.write("/dir/file", "12345").unwrap();

    let file = tree.metadata("/dir/file").unwrap();
    assert!(file.is_file() && !file.is_dir() && !file.is_symlink());
    assert!(file.file_type().is_file() && !file.file_type().is_dir() && !file.file_type().is_symlink());
    assert_eq!(file.len(), 5);
    assert!(file.modified().unwrap() >= before);
    assert!(file.created().unwrap() >= before);
    assert!(file.accessed().unwrap() >= before);

    let dir = tree.metadata("/dir").unwrap();
    assert!(dir.is_dir() && !dir.is_file());
    assert!(tree.metadata("/").unwrap().is_dir());
    assert!(tree.symlink_metadata("/dir/file").unwrap().is_file());

    // A write moves the time of the file, and a new child the time of its folder.
    let handle = tree.open("/dir/file", options().write(true)).unwrap();
    let old = before - Duration::from_secs(60);
    handle.set_modified(old).unwrap();
    assert_eq!(tree.metadata("/dir/file").unwrap().modified().unwrap(), old);
    tree.write("/dir/file", "1").unwrap();
    let written = tree.metadata("/dir/file").unwrap();
    assert!(written.modified().unwrap() >= before);
    assert_eq!(written.len(), 1);
    assert_eq!(handle.metadata().unwrap().len(), 1);
    assert_eq!(written.created().unwrap(), file.created().unwrap());
}

#[test]
fn a_readonly_file_refuses_a_write() {
    let tree = Tree::new();
    tree.write("/file", "x").unwrap();
    let mut permissions = tree.metadata("/file").unwrap().permissions();
    assert!(!permissions.readonly());
    permissions.set_readonly(true);
    tree.set_permissions("/file", permissions.clone()).unwrap();
    assert!(tree.metadata("/file").unwrap().permissions().readonly());
    assert_eq!(kind(tree.write("/file", "y")), ErrorKind::PermissionDenied);
    assert_eq!(kind(tree.open("/file", options().append(true))), ErrorKind::PermissionDenied);
    assert_eq!(tree.read("/file").unwrap(), b"x");
    permissions.set_readonly(false);
    tree.set_permissions("/file", permissions.clone()).unwrap();
    tree.write("/file", "y").unwrap();
    assert_eq!(kind(tree.set_permissions("/none", permissions)), ErrorKind::NotFound);
}

#[test]
fn canonicalize_normalises_a_path_that_exists() {
    let tree = Tree::new();
    tree.create_dir_all("/a/b").unwrap();
    tree.write("/a/b/file", "x").unwrap();
    assert_eq!(tree.canonicalize("/a/./b/../b/file").unwrap(), Path::new("/a/b/file"));
    assert_eq!(tree.canonicalize("a/b").unwrap(), Path::new("/a/b"));
    assert_eq!(tree.canonicalize("/../..").unwrap(), Path::new("/"));
    assert_eq!(kind(tree.canonicalize("/a/none")), ErrorKind::NotFound);
    assert_eq!(kind(tree.canonicalize("/a/b/file/below")), ErrorKind::NotADirectory);
}

#[test]
fn a_relative_path_resolves_against_the_root() {
    let tree = Tree::new();
    tree.create_dir("dir").unwrap();
    tree.write("dir/file", "x").unwrap();
    assert_eq!(tree.read("/dir/file").unwrap(), b"x");
    assert_eq!(tree.read("./dir/../dir/file").unwrap(), b"x");
}

#[test]
fn nothing_is_a_symbolic_link() {
    let tree = Tree::new();
    tree.write("/file", "x").unwrap();
    assert_eq!(kind(tree.read_link("/file")), ErrorKind::InvalidInput);
    assert_eq!(kind(tree.read_link("/none")), ErrorKind::NotFound);
}

#[test]
fn mount_creates_the_folders_above_a_file() {
    let tree = Tree::new();
    tree.mount("/app/themes/dark.json", "{}").unwrap();
    tree.mount("/app/themes/dark.json", b"[]".to_vec()).unwrap();
    tree.mount("/app/product.json", "{}").unwrap();
    assert_eq!(tree.read("/app/themes/dark.json").unwrap(), b"[]");
    assert_eq!(names(&tree, "/app"), ["product.json", "themes"]);
    assert_eq!(kind(tree.mount("/app/product.json/below", "x")), ErrorKind::NotADirectory);
    assert_eq!(kind(tree.mount("/app", "x")), ErrorKind::IsADirectory);
}

#[test]
fn the_free_functions_share_one_tree() {
    // The only test on the process's tree, under a folder of its own.
    mount("/vfs-tests/global/seed.txt", "seed").unwrap();
    create_dir_all("/vfs-tests/global/dir").unwrap();
    write("/vfs-tests/global/dir/a", "a").unwrap();
    assert_eq!(read_to_string("/vfs-tests/global/seed.txt").unwrap(), "seed");
    assert_eq!(read("/vfs-tests/global/dir/a").unwrap(), b"a");
    assert!(exists("/vfs-tests/global/dir").unwrap());
    assert!(metadata("/vfs-tests/global/dir").unwrap().is_dir());
    assert!(symlink_metadata("/vfs-tests/global/seed.txt").unwrap().is_file());
    assert_eq!(canonicalize("/vfs-tests/./global").unwrap(), Path::new("/vfs-tests/global"));

    let mut file = File::create("/vfs-tests/global/made").unwrap();
    file.write_all(b"made").unwrap();
    assert_eq!(kind(File::create_new("/vfs-tests/global/made")), ErrorKind::AlreadyExists);
    File::options().append(true).open("/vfs-tests/global/made").unwrap().write_all(b"!").unwrap();
    let mut text = String::new();
    File::open("/vfs-tests/global/made").unwrap().read_to_string(&mut text).unwrap();
    assert_eq!(text, "made!");

    copy("/vfs-tests/global/made", "/vfs-tests/global/copy").unwrap();
    hard_link("/vfs-tests/global/copy", "/vfs-tests/global/link").unwrap();
    rename("/vfs-tests/global/copy", "/vfs-tests/global/moved").unwrap();
    let mut permissions = metadata("/vfs-tests/global/moved").unwrap().permissions();
    permissions.set_readonly(true);
    set_permissions("/vfs-tests/global/moved", permissions).unwrap();
    assert_eq!(kind(read_link("/vfs-tests/global/moved")), ErrorKind::InvalidInput);
    let listed: Vec<_> = read_dir("/vfs-tests/global").unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(listed, ["dir", "link", "made", "moved", "seed.txt"]);

    remove_file("/vfs-tests/global/made").unwrap();
    create_dir("/vfs-tests/global/empty").unwrap();
    remove_dir("/vfs-tests/global/empty").unwrap();
    remove_dir_all("/vfs-tests").unwrap();
    assert!(!exists("/vfs-tests").unwrap());
}

#[test]
fn every_change_is_counted() {
    let tree = Tree::new();
    let before = changes();
    tree.create_dir_all("/files/a").unwrap();
    tree.write("/files/a/one.txt", "1").unwrap();
    let written = changes();
    assert!(written > before);
    tree.rename("/files/a/one.txt", "/files/a/two.txt").unwrap();
    let renamed = changes();
    assert!(renamed > written);
    tree.remove_file("/files/a/two.txt").unwrap();
    assert!(changes() > renamed);
}
