//! In-process cache of MCP tool descriptors to avoid reconnect + list on every run.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

const TTL: Duration = Duration::from_secs(5 * 60);

struct Entry {
    tools: Vec<Value>,
    stored: Instant,
}

static CACHE: Mutex<Option<HashMap<(String, PathBuf), Entry>>> = Mutex::new(None);

fn map() -> std::sync::MutexGuard<'static, Option<HashMap<(String, PathBuf), Entry>>> {
    let mut guard = CACHE.lock().unwrap();
    if guard.is_none() {
        *guard = Some(HashMap::new());
    }
    guard
}

fn get_at(server: &str, root: &Path, now: Instant) -> Option<Vec<Value>> {
    let root = root.canonicalize().ok()?;
    let guard = map();
    let entry = guard.as_ref()?.get(&(server.to_owned(), root))?;
    (now.saturating_duration_since(entry.stored) < TTL).then(|| entry.tools.clone())
}

fn store_at(server: &str, root: &Path, tools: &[Value], now: Instant) {
    let Ok(root) = root.canonicalize() else {
        return;
    };
    let mut guard = map();
    if let Some(map) = guard.as_mut() {
        map.insert(
            (server.to_owned(), root),
            Entry {
                tools: tools.to_vec(),
                stored: now,
            },
        );
    }
}

pub(crate) fn get(server: &str, root: &Path) -> Option<Vec<Value>> {
    get_at(server, root, Instant::now())
}

pub(crate) fn store(server: &str, root: &Path, tools: &[Value]) {
    store_at(server, root, tools, Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static N: AtomicUsize = AtomicUsize::new(0);

    fn tmp() -> PathBuf {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("mcp-cache-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn tools() -> Vec<Value> {
        vec![json!({"name": "demo", "inputSchema": {"type": "object"}})]
    }

    #[test]
    fn cache_hit_is_scoped_by_server_and_workspace() {
        let root = tmp();
        let other_root = tmp();
        store("srv", &root, &tools());
        let hit = get("srv", &root).expect("cache hit");
        assert_eq!(hit[0]["name"], "demo");
        assert!(get("other", &root).is_none());
        assert!(get("srv", &other_root).is_none());
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(other_root);
    }

    #[test]
    fn cache_miss_on_unknown_entry_and_missing_workspace() {
        let root = tmp();
        assert!(get("srv", &root).is_none());
        let missing = root.join("does-not-exist");
        assert!(get("srv", &missing).is_none());
        store("srv", &missing, &tools());
        assert!(get("srv", &missing).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cache_entry_expires_after_ttl() {
        let root = tmp();
        let stored = Instant::now();
        store_at("ttl", &root, &tools(), stored);
        assert!(get_at("ttl", &root, stored).is_some());
        assert!(
            get_at("ttl", &root, stored + TTL - Duration::from_millis(1)).is_some()
        );
        assert!(get_at("ttl", &root, stored + TTL).is_none());
        assert!(get_at("ttl", &root, stored + TTL + Duration::from_secs(1)).is_none());

        let refreshed = stored + TTL;
        store_at("ttl", &root, &tools(), refreshed);
        assert!(
            get_at("ttl", &root, refreshed + TTL - Duration::from_millis(1)).is_some()
        );
        assert!(get_at("ttl", &root, refreshed + TTL).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
