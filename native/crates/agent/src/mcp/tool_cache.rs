//! In-process cache of MCP tool descriptors to avoid reconnect + list on every run.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

const TTL: Duration = Duration::from_secs(5 * 60);

struct Entry {
    fingerprint: [u8; 32],
    tools: Vec<Value>,
    stored: Instant,
}

static CACHE: LazyLock<Mutex<HashMap<(String, PathBuf), Entry>>> = LazyLock::new(Mutex::default);

fn get_at(server: &str, root: &Path, fingerprint: [u8; 32], now: Instant) -> Option<Vec<Value>> {
    let key = (server.to_owned(), root.canonicalize().ok()?);
    let guard = CACHE.lock().unwrap();
    let entry = guard.get(&key)?;
    (entry.fingerprint == fingerprint && now.saturating_duration_since(entry.stored) < TTL)
        .then(|| entry.tools.clone())
}

fn store_at(server: &str, root: &Path, fingerprint: [u8; 32], tools: &[Value], now: Instant) {
    let Ok(root) = root.canonicalize() else {
        return;
    };
    let entry = Entry {
        fingerprint,
        tools: tools.to_vec(),
        stored: now,
    };
    let mut cache = CACHE.lock().unwrap();
    cache.retain(|_, e| now.saturating_duration_since(e.stored) < TTL);
    cache.insert((server.to_owned(), root), entry);
}

pub(super) fn get(server: &str, root: &Path, fingerprint: [u8; 32]) -> Option<Vec<Value>> {
    get_at(server, root, fingerprint, Instant::now())
}

pub(super) fn store(server: &str, root: &Path, fingerprint: [u8; 32], tools: &[Value]) {
    store_at(server, root, fingerprint, tools, Instant::now());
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
        store("srv", &root, [1; 32], &tools());
        let hit = get("srv", &root, [1; 32]).expect("cache hit");
        assert_eq!(hit[0]["name"], "demo");
        assert!(get("srv", &root, [2; 32]).is_none());
        assert!(get("other", &root, [1; 32]).is_none());
        assert!(get("srv", &other_root, [1; 32]).is_none());
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(other_root);
    }

    #[test]
    fn cache_miss_on_unknown_entry_and_missing_workspace() {
        let root = tmp();
        assert!(get("srv", &root, [1; 32]).is_none());
        let missing = root.join("does-not-exist");
        assert!(get("srv", &missing, [1; 32]).is_none());
        store("srv", &missing, [1; 32], &tools());
        assert!(get("srv", &missing, [1; 32]).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cache_entry_expires_after_ttl() {
        let root = tmp();
        let stored = Instant::now();
        store_at("ttl", &root, [1; 32], &tools(), stored);
        assert!(get_at("ttl", &root, [1; 32], stored).is_some());
        assert!(
            get_at(
                "ttl",
                &root,
                [1; 32],
                stored + TTL - Duration::from_millis(1)
            )
            .is_some()
        );
        assert!(get_at("ttl", &root, [1; 32], stored + TTL).is_none());
        assert!(get_at("ttl", &root, [1; 32], stored + TTL + Duration::from_secs(1)).is_none());

        let refreshed = stored + TTL;
        store_at("ttl", &root, [1; 32], &tools(), refreshed);
        assert!(
            get_at(
                "ttl",
                &root,
                [1; 32],
                refreshed + TTL - Duration::from_millis(1)
            )
            .is_some()
        );
        assert!(get_at("ttl", &root, [1; 32], refreshed + TTL).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
