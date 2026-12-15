//! `Storage` in the browser, where SQLite does not build: the cache alone, as `InMemoryStorageDatabase` of
//! base/parts/storage/common/storage.ts. shortcut: nothing outlives the page; localStorage would keep it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Storage {
    items: BTreeMap<String, String>,
    path: Option<PathBuf>,
}

impl Storage {
    pub fn open(path: &Path) -> Storage {
        Storage { items: BTreeMap::new(), path: Some(path.to_owned()) }
    }

    pub fn in_memory() -> Storage {
        Storage { items: BTreeMap::new(), path: None }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.items.get(key).map(String::as_str)
    }

    pub fn items(&self) -> impl Iterator<Item = (&str, &String)> {
        self.items.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn items_with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a String)> {
        self.items.range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded)).take_while(move |(key, _)| key.starts_with(prefix)).map(|(key, value)| (key.as_str(), value))
    }

    pub fn set(&mut self, key: &str, value: String) {
        self.items.insert(key.to_owned(), value);
    }

    pub fn delete(&mut self, key: &str) {
        self.items.remove(key);
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn take_written(&mut self, key: &str, value: String) {
        self.items.insert(key.to_owned(), value);
    }

    pub fn refresh(&mut self) {}

    pub fn check_integrity(&mut self, _full: bool) -> String {
        "ok".into()
    }
}

/// No other app's database can be read from a page.
pub fn read_item(_path: &Path, _key: &str) -> Option<String> {
    None
}
