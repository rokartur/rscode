//! `std::fs`'s names over a tree of folders and files held in memory: what `vfs::fs` is in the browser.
//!
//! [`Tree`] is the filesystem; the free functions and the `open` of [`File`] and [`OpenOptions`] ask the one tree
//! of the process. It compiles on every target, so its tests run natively.
//!
//! A path is absolute and normalised before it is looked up: a relative one resolves against `/`, `.` is dropped
//! and `..` leaves a folder without asking whether the folder exists. There are no symbolic links. The error kinds
//! are the ones `std::fs` returns on Linux, because callers branch on them.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use web_time::SystemTime;

#[cfg(test)]
mod tests;

/// The bytes of a file with its times. A handle and every hard link share one, so a file that is renamed or
/// removed stays readable through the handles already open on it, as on a disk.
#[derive(Debug)]
struct FileData {
    bytes: Vec<u8>,
    created: SystemTime,
    modified: SystemTime,
    readonly: bool,
}

type FileNode = Arc<Mutex<FileData>>;

#[derive(Debug)]
struct Dir {
    children: BTreeMap<OsString, Node>,
    created: SystemTime,
    modified: SystemTime,
    readonly: bool,
}

#[derive(Debug)]
enum Node {
    File(FileNode),
    Dir(Dir),
}

impl Dir {
    fn new() -> Self {
        let now = changed_now();
        Self { children: BTreeMap::new(), created: now, modified: now, readonly: false }
    }

    fn metadata(&self) -> Metadata {
        Metadata { file_type: FileType { dir: true }, len: 0, created: self.created, modified: self.modified, readonly: self.readonly }
    }
}

impl Node {
    fn file(bytes: Vec<u8>) -> (Self, FileNode) {
        let now = changed_now();
        let node = Arc::new(Mutex::new(FileData { bytes, created: now, modified: now, readonly: false }));
        (Self::File(node.clone()), node)
    }

    fn metadata(&self) -> Metadata {
        match self {
            Self::File(file) => file_metadata(file),
            Self::Dir(dir) => dir.metadata(),
        }
    }
}

fn file_metadata(file: &FileNode) -> Metadata {
    let data = lock(file);
    Metadata { file_type: FileType { dir: false }, len: data.bytes.len() as u64, created: data.created, modified: data.modified, readonly: data.readonly }
}

/// A poisoned lock is taken anyway: the tree's own code does not panic while it holds one half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn error(kind: ErrorKind, message: &'static str) -> io::Error {
    io::Error::new(kind, message)
}

fn not_found() -> io::Error {
    error(ErrorKind::NotFound, "No such file or directory")
}

fn not_a_directory() -> io::Error {
    error(ErrorKind::NotADirectory, "Not a directory")
}

fn is_a_directory() -> io::Error {
    error(ErrorKind::IsADirectory, "Is a directory")
}

fn already_exists() -> io::Error {
    error(ErrorKind::AlreadyExists, "File exists")
}

fn permission_denied() -> io::Error {
    error(ErrorKind::PermissionDenied, "Permission denied")
}

/// The names from the root to `path`. The empty path names nothing, as for `std::fs`.
fn parts(path: &Path) -> io::Result<Vec<OsString>> {
    if path.as_os_str().is_empty() {
        return Err(not_found());
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => drop(parts.pop()),
            Component::Normal(name) => parts.push(name.to_owned()),
        }
    }
    Ok(parts)
}

fn path_of(parts: &[OsString]) -> PathBuf {
    let mut path = PathBuf::from("/");
    path.extend(parts);
    path
}

fn find<'a>(root: &'a Node, parts: &[OsString]) -> io::Result<&'a Node> {
    let mut node = root;
    for part in parts {
        let Node::Dir(dir) = node else { return Err(not_a_directory()) };
        node = dir.children.get(part).ok_or_else(not_found)?;
    }
    Ok(node)
}

fn find_dir_mut<'a>(root: &'a mut Node, parts: &[OsString]) -> io::Result<&'a mut Dir> {
    let mut node = root;
    for part in parts {
        let Node::Dir(dir) = node else { return Err(not_a_directory()) };
        node = dir.children.get_mut(part).ok_or_else(not_found)?;
    }
    match node {
        Node::Dir(dir) => Ok(dir),
        Node::File(_) => Err(not_a_directory()),
    }
}

/// Replaces the bytes of the file at `parts`, or adds the file to its folder, which has to exist.
fn write_file(root: &mut Node, parts: &[OsString], bytes: Vec<u8>) -> io::Result<()> {
    let Some((name, parent)) = parts.split_last() else { return Err(is_a_directory()) };
    let dir = find_dir_mut(root, parent)?;
    match dir.children.get(name) {
        Some(Node::Dir(_)) => Err(is_a_directory()),
        Some(Node::File(file)) => {
            let mut data = lock(file);
            if data.readonly {
                return Err(permission_denied());
            }
            data.bytes = bytes;
            data.modified = changed_now();
            Ok(())
        }
        None => {
            dir.children.insert(name.clone(), Node::file(bytes).0);
            dir.modified = changed_now();
            Ok(())
        }
    }
}

fn create_dirs(root: &mut Node, parts: &[OsString]) -> io::Result<()> {
    let mut node = root;
    for (index, part) in parts.iter().enumerate() {
        let Node::Dir(dir) = node else { return Err(not_a_directory()) };
        if !dir.children.contains_key(part) {
            dir.modified = changed_now();
        }
        node = dir.children.entry(part.clone()).or_insert_with(|| Node::Dir(Dir::new()));
        if matches!(node, Node::File(_)) {
            return Err(if index + 1 == parts.len() { already_exists() } else { not_a_directory() });
        }
    }
    Ok(())
}

/// A filesystem in memory. [`Tree::new`] is one with an empty root folder.
#[derive(Debug)]
pub struct Tree {
    root: Mutex<Node>,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    pub fn new() -> Self {
        Self { root: Mutex::new(Node::Dir(Dir::new())) }
    }

    /// Writes a file and creates the folders above it: how the page loads the files the app reads.
    pub fn mount(&self, path: impl AsRef<Path>, contents: impl Into<Vec<u8>>) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        let mut root = lock(&self.root);
        // A file where a folder has to be is not a folder, whether it is the last one above the file or not.
        create_dirs(&mut root, &parts[..parts.len().saturating_sub(1)]).map_err(|_| not_a_directory())?;
        write_file(&mut root, &parts, contents.into())
    }

    pub fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let parts = parts(path.as_ref())?;
        let root = lock(&self.root);
        match find(&root, &parts)? {
            Node::File(file) => Ok(lock(file).bytes.clone()),
            Node::Dir(_) => Err(is_a_directory()),
        }
    }

    pub fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|_| error(ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
    }

    pub fn write(&self, path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        write_file(&mut lock(&self.root), &parts, contents.as_ref().to_vec())
    }

    pub fn create_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        let Some((name, parent)) = parts.split_last() else { return Err(already_exists()) };
        let mut root = lock(&self.root);
        let dir = find_dir_mut(&mut root, parent)?;
        if dir.children.contains_key(name) {
            return Err(already_exists());
        }
        dir.children.insert(name.clone(), Node::Dir(Dir::new()));
        dir.modified = changed_now();
        Ok(())
    }

    pub fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        create_dirs(&mut lock(&self.root), &parts)
    }

    pub fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        let Some((name, parent)) = parts.split_last() else { return Err(is_a_directory()) };
        let mut root = lock(&self.root);
        let dir = find_dir_mut(&mut root, parent)?;
        match dir.children.get(name) {
            None => Err(not_found()),
            Some(Node::Dir(_)) => Err(is_a_directory()),
            Some(Node::File(_)) => {
                dir.children.remove(name);
                dir.modified = changed_now();
                Ok(())
            }
        }
    }

    pub fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.remove_folder(path.as_ref(), false)
    }

    pub fn remove_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.remove_folder(path.as_ref(), true)
    }

    fn remove_folder(&self, path: &Path, with_children: bool) -> io::Result<()> {
        let parts = parts(path)?;
        // The root stays: every path resolves against it.
        let Some((name, parent)) = parts.split_last() else { return Err(permission_denied()) };
        let mut root = lock(&self.root);
        let dir = find_dir_mut(&mut root, parent)?;
        match dir.children.get(name) {
            None => Err(not_found()),
            Some(Node::File(_)) => Err(not_a_directory()),
            Some(Node::Dir(child)) if !with_children && !child.children.is_empty() => Err(error(ErrorKind::DirectoryNotEmpty, "Directory not empty")),
            Some(Node::Dir(_)) => {
                dir.children.remove(name);
                dir.modified = changed_now();
                Ok(())
            }
        }
    }

    /// Moves a file or a folder with all it holds. It replaces a file with a file and an empty folder with a folder.
    pub fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (from, to) = (parts(from.as_ref())?, parts(to.as_ref())?);
        let mut root = lock(&self.root);
        let from_is_dir = matches!(find(&root, &from)?, Node::Dir(_));
        if from == to {
            return Ok(());
        }
        let (Some((from_name, from_parent)), Some((to_name, to_parent))) = (from.split_last(), to.split_last()) else {
            return Err(error(ErrorKind::ResourceBusy, "Resource busy"));
        };
        if from_is_dir && to.starts_with(&from) {
            return Err(error(ErrorKind::InvalidInput, "Invalid argument"));
        }
        match find_dir_mut(&mut root, to_parent)?.children.get(to_name) {
            Some(Node::Dir(_)) if !from_is_dir => return Err(is_a_directory()),
            Some(Node::Dir(target)) if !target.children.is_empty() => return Err(error(ErrorKind::DirectoryNotEmpty, "Directory not empty")),
            Some(Node::File(_)) if from_is_dir => return Err(not_a_directory()),
            _ => {}
        }
        let now = changed_now();
        let source = find_dir_mut(&mut root, from_parent)?;
        let node = source.children.remove(from_name).ok_or_else(not_found)?;
        source.modified = now;
        let target = find_dir_mut(&mut root, to_parent)?;
        target.children.insert(to_name.clone(), node);
        target.modified = now;
        Ok(())
    }

    /// Copies the bytes of a file, over the file at `to` if there is one, and returns how many.
    pub fn copy(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
        let (from, to) = (parts(from.as_ref())?, parts(to.as_ref())?);
        let mut root = lock(&self.root);
        let bytes = match find(&root, &from)? {
            Node::File(file) => lock(file).bytes.clone(),
            Node::Dir(_) => return Err(error(ErrorKind::InvalidInput, "the source path is neither a regular file nor a symlink to a regular file")),
        };
        let len = bytes.len() as u64;
        if from != to {
            write_file(&mut root, &to, bytes)?;
        }
        Ok(len)
    }

    /// A second name for the file at `original`: both names share its bytes from then on.
    pub fn hard_link(&self, original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
        let (original, link) = (parts(original.as_ref())?, parts(link.as_ref())?);
        let mut root = lock(&self.root);
        let file = match find(&root, &original)? {
            Node::File(file) => file.clone(),
            Node::Dir(_) => return Err(permission_denied()),
        };
        let Some((name, parent)) = link.split_last() else { return Err(already_exists()) };
        let dir = find_dir_mut(&mut root, parent)?;
        if dir.children.contains_key(name) {
            return Err(already_exists());
        }
        dir.children.insert(name.clone(), Node::File(file));
        dir.modified = changed_now();
        Ok(())
    }

    /// The direct children of a folder, in the order of their names. An entry's path is `path` joined with its name.
    pub fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<ReadDir> {
        let path = path.as_ref();
        let parts = parts(path)?;
        let root = lock(&self.root);
        let Node::Dir(dir) = find(&root, &parts)? else { return Err(not_a_directory()) };
        let entries: Vec<DirEntry> = dir.children.iter().map(|(name, node)| DirEntry { path: path.join(name), name: name.clone(), metadata: node.metadata() }).collect();
        Ok(ReadDir { entries: entries.into_iter() })
    }

    pub fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let parts = parts(path.as_ref())?;
        Ok(find(&lock(&self.root), &parts)?.metadata())
    }

    /// The same as [`Tree::metadata`]: the tree has no symbolic links.
    pub fn symlink_metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        self.metadata(path)
    }

    /// Whether the path names a file or a folder; a path through a file is an error, as for `std::fs::exists`.
    pub fn exists(&self, path: impl AsRef<Path>) -> io::Result<bool> {
        match self.metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The absolute path without `.` and `..`, of a file or a folder that exists.
    pub fn canonicalize(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        let parts = parts(path.as_ref())?;
        find(&lock(&self.root), &parts)?;
        Ok(path_of(&parts))
    }

    /// Always an error: nothing in the tree is a symbolic link.
    pub fn read_link(&self, path: impl AsRef<Path>) -> io::Result<PathBuf> {
        self.metadata(path)?;
        Err(error(ErrorKind::InvalidInput, "Invalid argument"))
    }

    pub fn set_permissions(&self, path: impl AsRef<Path>, permissions: Permissions) -> io::Result<()> {
        let parts = parts(path.as_ref())?;
        let mut root = lock(&self.root);
        match parts.split_last() {
            None => find_dir_mut(&mut root, &[])?.readonly = permissions.readonly,
            Some((name, parent)) => match find_dir_mut(&mut root, parent)?.children.get_mut(name).ok_or_else(not_found)? {
                Node::File(file) => lock(file).readonly = permissions.readonly,
                Node::Dir(dir) => dir.readonly = permissions.readonly,
            },
        }
        Ok(())
    }

    /// Opens the file at `path` as `options` ask. A folder opens for reading only, and only its metadata can be read.
    pub fn open(&self, path: impl AsRef<Path>, options: &OpenOptions) -> io::Result<File> {
        let writing = options.write || options.append;
        let creating = options.create || options.create_new;
        if (!options.read && !writing) || ((options.truncate || creating) && !writing) || (options.truncate && options.append && !options.create_new) {
            return Err(error(ErrorKind::InvalidInput, "Invalid argument"));
        }
        let parts = parts(path.as_ref())?;
        let mut root = lock(&self.root);
        let handle = match parts.split_last() {
            None if options.create_new => return Err(already_exists()),
            None if writing => return Err(is_a_directory()),
            None => Handle::Dir(root.metadata()),
            Some((name, parent)) => {
                let dir = find_dir_mut(&mut root, parent)?;
                match dir.children.get(name) {
                    Some(_) if options.create_new => return Err(already_exists()),
                    Some(Node::Dir(_)) if writing => return Err(is_a_directory()),
                    Some(Node::Dir(found)) => Handle::Dir(found.metadata()),
                    Some(Node::File(file)) => {
                        let mut data = lock(file);
                        if writing && data.readonly {
                            return Err(permission_denied());
                        }
                        if options.truncate {
                            data.bytes.clear();
                            data.modified = changed_now();
                        }
                        Handle::File(file.clone())
                    }
                    None if creating => {
                        let (node, file) = Node::file(Vec::new());
                        dir.children.insert(name.clone(), node);
                        dir.modified = changed_now();
                        Handle::File(file)
                    }
                    None => return Err(not_found()),
                }
            }
        };
        Ok(File { handle, cursor: Arc::new(AtomicU64::new(0)), read: options.read, write: options.write, append: options.append })
    }
}

/// `std::fs::Metadata`.
#[derive(Clone, Debug)]
pub struct Metadata {
    file_type: FileType,
    len: u64,
    created: SystemTime,
    modified: SystemTime,
    readonly: bool,
}

impl Metadata {
    pub fn file_type(&self) -> FileType {
        self.file_type
    }

    pub fn is_dir(&self) -> bool {
        self.file_type.dir
    }

    pub fn is_file(&self) -> bool {
        !self.file_type.dir
    }

    pub fn is_symlink(&self) -> bool {
        false
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn permissions(&self) -> Permissions {
        Permissions { readonly: self.readonly }
    }

    pub fn modified(&self) -> io::Result<SystemTime> {
        Ok(self.modified)
    }

    /// The time of the last change: the tree does not record reads.
    pub fn accessed(&self) -> io::Result<SystemTime> {
        Ok(self.modified)
    }

    pub fn created(&self) -> io::Result<SystemTime> {
        Ok(self.created)
    }
}

/// `std::fs::FileType`: a file or a folder.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FileType {
    dir: bool,
}

impl FileType {
    pub fn is_dir(&self) -> bool {
        self.dir
    }

    pub fn is_file(&self) -> bool {
        !self.dir
    }

    pub fn is_symlink(&self) -> bool {
        false
    }
}

/// `std::fs::Permissions`: whether the file refuses a write.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Permissions {
    readonly: bool,
}

impl Permissions {
    pub fn readonly(&self) -> bool {
        self.readonly
    }

    pub fn set_readonly(&mut self, readonly: bool) {
        self.readonly = readonly;
    }
}

/// `std::fs::ReadDir`.
#[derive(Debug)]
pub struct ReadDir {
    entries: std::vec::IntoIter<DirEntry>,
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().map(Ok)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

/// `std::fs::DirEntry`, with the metadata of the moment the folder was read.
#[derive(Debug)]
pub struct DirEntry {
    path: PathBuf,
    name: OsString,
    metadata: Metadata,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn file_name(&self) -> OsString {
        self.name.clone()
    }

    pub fn file_type(&self) -> io::Result<FileType> {
        Ok(self.metadata.file_type)
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        Ok(self.metadata.clone())
    }
}

/// `std::fs::OpenOptions`.
#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(&mut self, read: bool) -> &mut Self {
        self.read = read;
        self
    }

    pub fn write(&mut self, write: bool) -> &mut Self {
        self.write = write;
        self
    }

    pub fn append(&mut self, append: bool) -> &mut Self {
        self.append = append;
        self
    }

    pub fn truncate(&mut self, truncate: bool) -> &mut Self {
        self.truncate = truncate;
        self
    }

    pub fn create(&mut self, create: bool) -> &mut Self {
        self.create = create;
        self
    }

    pub fn create_new(&mut self, create_new: bool) -> &mut Self {
        self.create_new = create_new;
        self
    }

    /// Opens a file of the process's tree.
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        TREE.open(path, self)
    }
}

#[derive(Clone, Debug)]
enum Handle {
    File(FileNode),
    Dir(Metadata),
}

/// `std::fs::File`: an open file with a cursor, which [`File::try_clone`] shares.
#[derive(Debug)]
pub struct File {
    handle: Handle,
    cursor: Arc<AtomicU64>,
    read: bool,
    write: bool,
    append: bool,
}

impl File {
    /// Opens a file of the process's tree for reading.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new().read(true).open(path)
    }

    /// Opens a file of the process's tree for writing: an empty one, whether it existed or not.
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new().write(true).create(true).truncate(true).open(path)
    }

    /// Creates a file of the process's tree for reading and writing; one that exists is an error.
    pub fn create_new(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new().read(true).write(true).create_new(true).open(path)
    }

    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        Ok(match &self.handle {
            Handle::File(file) => file_metadata(file),
            Handle::Dir(metadata) => metadata.clone(),
        })
    }

    /// Cuts the file to `size` bytes, or fills it with zeros up to there. The cursor stays.
    pub fn set_len(&self, size: u64) -> io::Result<()> {
        let mut data = lock(self.writable()?);
        let size = usize::try_from(size).map_err(|_| error(ErrorKind::InvalidInput, "Invalid argument"))?;
        data.bytes.resize(size, 0);
        data.modified = changed_now();
        Ok(())
    }

    pub fn set_permissions(&self, permissions: Permissions) -> io::Result<()> {
        if let Handle::File(file) = &self.handle {
            lock(file).readonly = permissions.readonly;
        }
        Ok(())
    }

    pub fn set_modified(&self, time: SystemTime) -> io::Result<()> {
        lock(self.writable()?).modified = time;
        Ok(())
    }

    /// Nothing to do: a write is in the tree when it returns.
    pub fn sync_all(&self) -> io::Result<()> {
        Ok(())
    }

    /// Nothing to do: a write is in the tree when it returns.
    pub fn sync_data(&self) -> io::Result<()> {
        Ok(())
    }

    /// A second handle on the same file, with the same cursor.
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self { handle: self.handle.clone(), cursor: self.cursor.clone(), read: self.read, write: self.write, append: self.append })
    }

    fn file(&self) -> io::Result<&FileNode> {
        match &self.handle {
            Handle::File(file) => Ok(file),
            Handle::Dir(_) => Err(is_a_directory()),
        }
    }

    fn writable(&self) -> io::Result<&FileNode> {
        match self.write || self.append {
            true => self.file(),
            false => Err(error(ErrorKind::PermissionDenied, "the file is not open for writing")),
        }
    }

    fn read_bytes(&self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.read {
            return Err(error(ErrorKind::PermissionDenied, "the file is not open for reading"));
        }
        let data = lock(self.file()?);
        let position = self.cursor.load(Ordering::Relaxed);
        let start = usize::try_from(position).unwrap_or(usize::MAX).min(data.bytes.len());
        let count = buffer.len().min(data.bytes.len() - start);
        buffer[..count].copy_from_slice(&data.bytes[start..start + count]);
        self.cursor.store(position + count as u64, Ordering::Relaxed);
        Ok(count)
    }

    fn write_bytes(&self, buffer: &[u8]) -> io::Result<usize> {
        let mut data = lock(self.writable()?);
        let start = match self.append {
            true => data.bytes.len(),
            false => usize::try_from(self.cursor.load(Ordering::Relaxed)).map_err(|_| error(ErrorKind::FileTooLarge, "File too large"))?,
        };
        let end = start.checked_add(buffer.len()).ok_or_else(|| error(ErrorKind::FileTooLarge, "File too large"))?;
        // A write past the end leaves zeros between the old end and its first byte.
        if data.bytes.len() < end {
            data.bytes.resize(end, 0);
        }
        data.bytes[start..end].copy_from_slice(buffer);
        data.modified = changed_now();
        self.cursor.store(end as u64, Ordering::Relaxed);
        Ok(buffer.len())
    }

    fn seek_to(&self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(offset) => self.cursor.load(Ordering::Relaxed).checked_add_signed(offset),
            SeekFrom::End(offset) => (lock(self.file()?).bytes.len() as u64).checked_add_signed(offset),
        };
        let target = target.ok_or_else(|| error(ErrorKind::InvalidInput, "invalid seek to a negative or overflowing position"))?;
        self.cursor.store(target, Ordering::Relaxed);
        Ok(target)
    }
}

impl Read for &File {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.read_bytes(buffer)
    }
}

impl Write for &File {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.write_bytes(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for &File {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.seek_to(position)
    }
}

impl Read for File {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.read_bytes(buffer)
    }
}

impl Write for File {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.write_bytes(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for File {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.seek_to(position)
    }
}

/// The tree of the process: the one the free functions below, [`File`] and [`OpenOptions`] open.
/// Counts the changes to every tree: a file or folder made, written, moved or removed.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The time of a change, which it counts.
fn changed_now() -> SystemTime {
    CHANGES.fetch_add(1, Ordering::Relaxed);
    SystemTime::now()
}

/// A number that differs after any change to a tree, so a reader that keeps a copy of the files (the browser build's
/// storage) knows when nothing changed without walking them.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

static TREE: LazyLock<Tree> = LazyLock::new(Tree::new);

/// [`Tree::mount`] on the process's tree.
pub fn mount(path: impl AsRef<Path>, contents: impl Into<Vec<u8>>) -> io::Result<()> {
    TREE.mount(path, contents)
}

/// `std::fs::read`.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    TREE.read(path)
}

/// `std::fs::read_to_string`.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    TREE.read_to_string(path)
}

/// `std::fs::write`.
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    TREE.write(path, contents)
}

/// `std::fs::create_dir`.
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    TREE.create_dir(path)
}

/// `std::fs::create_dir_all`.
pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    TREE.create_dir_all(path)
}

/// `std::fs::remove_file`.
pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    TREE.remove_file(path)
}

/// `std::fs::remove_dir`.
pub fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    TREE.remove_dir(path)
}

/// `std::fs::remove_dir_all`.
pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    TREE.remove_dir_all(path)
}

/// `std::fs::rename`.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    TREE.rename(from, to)
}

/// `std::fs::copy`.
pub fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    TREE.copy(from, to)
}

/// `std::fs::hard_link`.
pub fn hard_link(original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    TREE.hard_link(original, link)
}

/// `std::fs::read_dir`.
pub fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
    TREE.read_dir(path)
}

/// `std::fs::metadata`.
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    TREE.metadata(path)
}

/// `std::fs::symlink_metadata`.
pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    TREE.symlink_metadata(path)
}

/// `std::fs::exists`.
pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
    TREE.exists(path)
}

/// `std::fs::canonicalize`.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    TREE.canonicalize(path)
}

/// `std::fs::read_link`.
pub fn read_link(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    TREE.read_link(path)
}

/// `std::fs::set_permissions`.
pub fn set_permissions(path: impl AsRef<Path>, permissions: Permissions) -> io::Result<()> {
    TREE.set_permissions(path, permissions)
}
