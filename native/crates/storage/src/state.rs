//! platform/state/node/stateService.ts: `FileStorage`, the `storage.json` of the user data folder that main
//! process services keep their state in (profiles and their associations, the telemetry machine id).
//! Saves are written at once, as `SaveStrategy.IMMEDIATE`; upstream's delayed strategy only batches them.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub struct FileStorage {
    path: PathBuf,
    storage: Map<String, Value>,
    last_saved_contents: String,
    initialized: bool,
    closed: bool,
}

impl FileStorage {
    pub fn new(path: &Path) -> FileStorage {
        FileStorage { path: path.to_owned(), storage: Map::new(), last_saved_contents: String::new(), initialized: false, closed: false }
    }

    /// `new` then `init`: the state service as main.ts creates it.
    pub fn open(path: &Path) -> FileStorage {
        let mut storage = FileStorage::new(path);
        storage.init();
        storage
    }

    /// Reads the file. A missing or unreadable file keeps the items set so far; one that is not a JSON object too,
    /// as `JSON.parse` throwing leaves `this.storage` alone.
    pub fn init(&mut self) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        match fs::read_to_string(&self.path) {
            Ok(contents) => {
                if let Ok(Value::Object(storage)) = serde_json::from_str(&contents) {
                    self.storage = storage;
                }
                self.last_saved_contents = contents;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("[state] reading {}: {error}", self.path.display()),
        }
    }

    /// `getItem`: `None` for a missing or null item.
    pub fn get_item(&self, key: &str) -> Option<&Value> {
        self.storage.get(key).filter(|value| !value.is_null())
    }

    pub fn set_item(&mut self, key: &str, data: Option<Value>) {
        self.set_items(vec![(key.to_owned(), data)]);
    }

    /// `setItems`: `None` or null removes an item.
    pub fn set_items(&mut self, items: Vec<(String, Option<Value>)>) {
        let mut save = false;
        for (key, data) in items {
            match data.filter(|data| !data.is_null()) {
                None => save |= self.storage.shift_remove(&key).is_some(),
                Some(data) if self.storage.get(&key) == Some(&data) => {}
                Some(data) => {
                    self.storage.insert(key, data);
                    save = true;
                }
            }
        }
        if save {
            self.save();
        }
    }

    pub fn remove_item(&mut self, key: &str) {
        if self.storage.shift_remove(key).is_some() {
            self.save();
        }
    }

    /// `close`: later changes stay in memory only.
    pub fn close(&mut self) {
        self.save();
        self.closed = true;
    }

    fn save(&mut self) {
        if self.closed || !self.initialized {
            return;
        }
        let serialized = to_json_4(&self.storage);
        if serialized == self.last_saved_contents {
            return;
        }
        // `writeFile` with `atomic: { postfix: '.vsctmp' }`: a temporary file renamed over the target.
        let temporary = PathBuf::from(format!("{}.vsctmp", self.path.display()));
        let written = fs::write(&temporary, &serialized).and_then(|()| rename_with_retry(&temporary, &self.path));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        match written {
            Ok(()) => self.last_saved_contents = serialized,
            Err(error) => eprintln!("[state] writing {}: {error}", self.path.display()),
        }
    }
}

/// Retries an atomic rename briefly on Windows when another process (antivirus, indexer, another window)
/// momentarily holds the target open (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION` / `ERROR_LOCK_VIOLATION`).
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u32;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if cfg!(windows) && attempt < 5 && is_transient_windows_lock(&error) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10 * u64::from(attempt)));
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_transient_windows_lock(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(32 | 33))
}

/// `JSON.stringify(value, null, 4)`.
fn to_json_4(value: &Map<String, Value>) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(value, &mut serializer).expect("a JSON map serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn failed_save_cleans_up_temporary_file() {
        let dir = std::env::temp_dir().join(format!("vsctests-state-cleanup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = dir.join("storage.json");
        fs::create_dir_all(&target).unwrap();
        // Target is a directory so `fs::rename` fails after writing `storage.json.vsctmp` inside `dir`.
        let mut storage = FileStorage::open(&target);
        storage.set_item("k", Some(serde_json::json!("v")));
        let leftover: Vec<_> = fs::read_dir(&dir).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().ends_with(".vsctmp")).collect();
        assert!(leftover.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_windows_lock_detects_sharing_and_permission_errors() {
        assert!(is_transient_windows_lock(&std::io::Error::from_raw_os_error(32)));
        assert!(is_transient_windows_lock(&std::io::Error::from_raw_os_error(33)));
        assert!(is_transient_windows_lock(&std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied")));
        assert!(!is_transient_windows_lock(&std::io::Error::new(std::io::ErrorKind::NotFound, "missing")));
    }
}
