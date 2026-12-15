//! The browser's file storage: the in-memory tree is gone with the page, so the files under `FILES` are copied to
//! IndexedDB (web_storage.js) as they change and the page mounts them again before the app starts (`restored`).
//! `sync` compares the folder with what was last stored, when the tree changed at all; the workbench runs it on a timer
//! and the page as it hides. A write the browser refuses is tried again and told to the user (`take_failure`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/web_storage.js")]
extern "C" {
    fn put(path: &str, bytes: &[u8]);
    fn remove(path: &str);
    fn watch(on_stored: JsValue);
    fn download(name: &str, bytes: &[u8]);
    fn share(name: &str, bytes: &[u8]);
    fn narrow() -> bool;
    fn apple() -> bool;
    fn keep_open(paths: &str);
    fn take_open() -> String;
}

/// The page runs on an Apple device, asked once.
pub fn is_apple() -> bool {
    static APPLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *APPLE.get_or_init(apple)
}

/// The page is as narrow as a phone's.
pub fn is_narrow() -> bool {
    narrow()
}

/// The folder the browser build keeps the user's files in, and opens as its workspace.
pub const FILES: &str = "/files";

/// What tells a stored file from a changed one: its length and its modification time, as text.
type Stamp = (u64, String);

thread_local! {
    /// The stored files: the modification time and length each had when it was stored.
    static STORED: RefCell<HashMap<PathBuf, Stamp>> = RefCell::new(HashMap::new());
    /// The tree's change count (`vfs::fs::changes`) at the last comparison: nothing is walked while it stands.
    static SEEN: RefCell<Option<u64>> = const { RefCell::new(None) };
    /// The files whose last write the browser refused, and the message of the first one not yet shown.
    static FAILING: RefCell<HashSet<PathBuf>> = RefCell::new(HashSet::new());
    static FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The calls of `sync` left before the refused writes are tried again.
    static RETRY_IN: RefCell<u32> = const { RefCell::new(0) };
    /// The path a save dialog gave: handed to the browser as a download once the file is written.
    static EXPORT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = vfs::metadata(path).ok()?;
    Some((metadata.len(), format!("{:?}", metadata.modified().ok())))
}

/// A file the page read back from the storage and mounted: it is not stored again until it changes.
pub fn restored(path: &Path) {
    if let Some(stamp) = stamp(path) {
        STORED.with_borrow_mut(|stored| stored.insert(path.to_path_buf(), stamp));
    }
}

/// The file a save dialog named is downloaded when it has been written (`sync`).
pub fn export_when_saved(path: PathBuf) {
    EXPORT.with_borrow_mut(|export| *export = Some(path));
}

/// Offers the file to the system's share sheet or as a download; inside the tap that asked for it.
pub fn share_file(path: &Path) -> std::io::Result<()> {
    let bytes = vfs::fs::read(path)?;
    share(&path.file_name().unwrap_or_default().to_string_lossy(), &bytes);
    Ok(())
}

fn files_under(folder: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = vfs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match vfs::is_dir(&path) {
            true => files_under(&path, files),
            false => files.push(path),
        }
    }
}

/// Keeps the open files' paths over a reload of the page (the display language's restart).
pub fn keep_open_files(paths: &[PathBuf]) {
    keep_open(&paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>().join("\n"));
}

/// The files the last page kept open, those still stored; asked once.
pub fn take_open_files() -> Vec<String> {
    take_open().lines().filter(|path| Path::new(path).starts_with(FILES) && vfs::exists(path)).map(str::to_owned).collect()
}

/// The calls of `sync` between two tries of a write the browser refused: a full quota stays full for a while.
const RETRY_CALLS: u32 = 15;

/// How a write to the storage ended. A refused one loses its stamp, so the file is stored again (a removal that was
/// refused is a stored file again), and the first refusal is kept for `take_failure`.
fn stored(path: String, error: Option<String>) {
    let path = PathBuf::from(path);
    let Some(error) = error else {
        FAILING.with_borrow_mut(|failing| failing.remove(&path));
        return;
    };
    STORED.with_borrow_mut(|stored| match vfs::exists(&path) {
        true => stored.remove(&path),
        false => stored.insert(path.clone(), (u64::MAX, String::new())),
    });
    RETRY_IN.with_borrow_mut(|calls| *calls = RETRY_CALLS);
    let first = FAILING.with_borrow_mut(|failing| {
        let first = failing.is_empty();
        failing.insert(path.clone());
        first
    });
    if first {
        FAILURE.with_borrow_mut(|failure| *failure = Some(format!("{} is not kept in this browser's storage ({error}). Use Save to Device, or it is gone when the page closes.", path.file_name().unwrap_or_default().to_string_lossy())));
    }
}

/// Listens for the outcome of every write; once, before the first `sync`.
pub fn watch_storage() {
    watch(Closure::<dyn FnMut(String, Option<String>)>::new(stored).into_js_value());
}

/// The message of a refused write, once per run of refusals.
pub fn take_failure() -> Option<String> {
    FAILURE.with_borrow_mut(Option::take)
}

/// Stores the files that changed since the last call and forgets those that are gone; true when any did. Walks the
/// folder only when the tree changed or a refused write is due again.
pub fn sync() -> bool {
    let changes = vfs::fs::changes();
    let retry = RETRY_IN.with_borrow_mut(|calls| {
        *calls = calls.saturating_sub(1);
        *calls == 0 && FAILING.with_borrow(|failing| !failing.is_empty())
    });
    if SEEN.with_borrow_mut(|seen| seen.replace(changes)) == Some(changes) && !retry {
        return false;
    }
    let mut files = Vec::new();
    files_under(Path::new(FILES), &mut files);
    let export = EXPORT.with_borrow(Clone::clone);
    // Taken out for the loop: a write's outcome may come back into `stored` only later, never inside this call.
    let mut stored = STORED.with_borrow_mut(std::mem::take);
    let mut changed = false;
    for path in &files {
        let Some(stamp) = stamp(path) else { continue };
        if stored.get(path) == Some(&stamp) {
            continue;
        }
        let Ok(bytes) = vfs::fs::read(path) else { continue };
        put(&path.to_string_lossy(), &bytes);
        if export.as_ref() == Some(path) {
            download(&path.file_name().unwrap_or_default().to_string_lossy(), &bytes);
            EXPORT.with_borrow_mut(|export| *export = None);
        }
        stored.insert(path.clone(), stamp);
        changed = true;
    }
    let present: HashSet<&PathBuf> = files.iter().collect();
    let gone: Vec<PathBuf> = stored.keys().filter(|path| !present.contains(path)).cloned().collect();
    for path in gone {
        remove(&path.to_string_lossy());
        stored.remove(&path);
        changed = true;
    }
    STORED.with_borrow_mut(|kept| *kept = stored);
    changed
}
