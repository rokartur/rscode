//! The disk file watcher: FSEvents through `notify` the way upstream's parcel watcher delivers it, events batched
//! for 75 ms (`FILE_CHANGES_HANDLER_DELAY`), coalesced by watcher.ts `EventCoalescer`, matched against each
//! watch's excludes, and reported with the path the watch was asked for (not its realpath, as `normalizePath`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind};

use crate::glob::{self, Glob};
use notify::{RecursiveMode, Watcher as _};

/// `FileChangeType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeType {
    Updated = 0,
    Added = 1,
    Deleted = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub kind: ChangeType,
}

/// `EventCoalescer.processEvent` and `coalesce`: one event per path (keyed ignoring case, as on macOS), CREATE then
/// DELETE dropped, DELETE then CREATE turned into CHANGE, and no DELETE below a deleted folder.
pub fn coalesce(events: impl IntoIterator<Item = Change>) -> Vec<Change> {
    let mut coalesced: Vec<Option<Change>> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for event in events {
        let key = event.path.to_string_lossy().to_lowercase();
        let Some(&index) = by_key.get(&key) else {
            by_key.insert(key, coalesced.len());
            coalesced.push(Some(event));
            continue;
        };
        let existing = coalesced[index].as_mut().expect("a mapped event is kept");
        let renamed_case = existing.path != event.path && event.kind != ChangeType::Updated;
        match (existing.kind, event.kind) {
            _ if renamed_case => {
                by_key.insert(key, coalesced.len());
                coalesced.push(Some(event));
            }
            (ChangeType::Added, ChangeType::Deleted) => {
                coalesced[index] = None;
                by_key.remove(&key);
            }
            (ChangeType::Deleted, ChangeType::Added) => existing.kind = ChangeType::Updated,
            (ChangeType::Added, ChangeType::Updated) => {}
            (_, kind) => existing.kind = kind,
        }
    }
    let events: Vec<Change> = coalesced.into_iter().flatten().collect();
    let mut deleted: Vec<&Change> = events.iter().filter(|event| event.kind == ChangeType::Deleted).collect();
    deleted.sort_by_key(|event| event.path.as_os_str().len());
    let mut deleted_roots: Vec<&Path> = Vec::new();
    for event in deleted {
        if !deleted_roots.iter().any(|root| event.path.starts_with(root)) {
            deleted_roots.push(&event.path);
        }
    }
    let kept_deletes: HashSet<&Path> = deleted_roots.into_iter().collect();
    let mut result: Vec<Change> = events.iter().filter(|event| event.kind == ChangeType::Deleted && kept_deletes.contains(event.path.as_path())).cloned().collect();
    result.extend(events.iter().filter(|event| event.kind != ChangeType::Deleted).cloned());
    result
}

struct Watch {
    root: PathBuf,
    real_root: PathBuf,
    recursive: bool,
    excludes: Vec<Glob>,
    /// Whether the FSEvents stream has the path; a path below a recursive watch's gets its events from that one.
    registered: bool,
    /// The path did not exist when asked for (baseWatcher.ts `suspendWatchRequest`): `poll_suspended` watches it once it does.
    suspended: bool,
}

impl Watch {
    /// The event path as seen below `root`, or `None` when the watch does not cover it.
    fn covers(&self, path: &Path) -> Option<PathBuf> {
        let relative = path.strip_prefix(&self.real_root).or_else(|_| path.strip_prefix(&self.root)).ok()?;
        if !self.recursive && relative.components().count() > 1 {
            return None;
        }
        let relative_path = relative.to_string_lossy();
        if !relative_path.is_empty() && self.excludes.iter().any(|exclude| exclude.is_match(&relative_path)) {
            return None;
        }
        Some(self.root.join(relative))
    }
}

type Callback = Mutex<Option<Box<dyn Fn(Vec<Change>) + Send>>>;
type OnChanges = Arc<Callback>;

/// `fs.watchFile`'s default interval, which baseWatcher.ts `suspendedWatchRequestPollingInterval` uses.
const SUSPENDED_POLL: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_millis(5007) };

/// Watches folders and files by id; every batch of changes any watch covers goes to the callback, on the watcher's thread.
pub struct Watcher {
    fs_events: Arc<Mutex<notify::RecommendedWatcher>>,
    watches: Arc<Mutex<HashMap<u64, Watch>>>,
    on_changes: OnChanges,
}

/// The callback is dropped here, not on the watcher's thread: a channel sender in it, dropped there, would drop or wake
/// the GPUI foreground task that receives from it off the main thread.
impl Drop for Watcher {
    fn drop(&mut self) {
        self.on_changes.lock().unwrap().take();
    }
}

impl Watcher {
    pub fn new(on_changes: impl Fn(Vec<Change>) + Send + 'static) -> notify::Result<Watcher> {
        let (sender, receiver) = channel::<Change>();
        let watches: Arc<Mutex<HashMap<u64, Watch>>> = Arc::default();
        let fs_events = Arc::new(Mutex::new(notify::recommended_watcher(move |event: notify::Result<notify::Event>| forward(event, &sender))?));
        let batch_watches = watches.clone();
        let on_changes: OnChanges = Arc::new(Mutex::new(Some(Box::new(on_changes))));
        let batch_on_changes = on_changes.clone();
        let watcher = Watcher { fs_events, watches, on_changes };
        let polled = watcher.polled();
        std::thread::Builder::new().name("file-watcher".into()).spawn(move || deliver_batches(&receiver, &batch_watches, &batch_on_changes, &polled))?;
        Ok(watcher)
    }

    /// `excludes` are glob patterns relative to `path` (`files.watcherExclude`, `IWatchOptions.excludes`).
    pub fn watch(&mut self, id: u64, path: &Path, recursive: bool, excludes: &[String]) -> notify::Result<()> {
        // parseWatcherPatterns: relative to the watched path, ignoring case as macOS does.
        let excludes = excludes.iter().map(|pattern| glob::parse(pattern, glob::Options { ignore_case: true, ..glob::Options::default() })).collect();
        let real_root = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // nodejsWatcherLib.ts `doWatchWithExistingWatcher`: notify restarts its one FSEvents stream, resolving every
        // path again, on each watch, so a language server watching thousands of files kept a core busy (issue 116).
        let mut watches = self.watches.lock().unwrap();
        let uncovered = !covered_by_recursive(&watches, &real_root);
        let suspended = uncovered && matches!(path.try_exists(), Ok(false));
        let registered = uncovered && !suspended;
        if registered {
            let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
            self.fs_events.lock().unwrap().watch(path, mode)?;
        }
        watches.insert(id, Watch { root: path.to_path_buf(), real_root, recursive, excludes, registered, suspended });
        // POLLER is locked before a watcher's watches, never after.
        drop(watches);
        if suspended {
            poll_suspended(self.polled())?;
        }
        Ok(())
    }

    pub fn unwatch(&mut self, id: u64) {
        let mut watches = self.watches.lock().unwrap();
        let Some(watch) = watches.remove(&id) else { return };
        if !watch.registered || watches.values().any(|other| other.registered && other.root == watch.root) {
            return;
        }
        let mut fs_events = self.fs_events.lock().unwrap();
        let _ = fs_events.unwatch(&watch.root);
        // The watches below this one's path get their own place in the stream.
        let mut uncovered: Vec<u64> = watches.iter().filter(|(_, other)| !other.registered && !other.suspended).map(|(id, _)| *id).collect();
        uncovered.sort_by_key(|id| watches[id].real_root.as_os_str().len());
        for id in uncovered {
            if covered_by_recursive(&watches, &watches[&id].real_root) {
                continue;
            }
            let other = watches.get_mut(&id).expect("listed above");
            let mode = if other.recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
            other.registered = fs_events.watch(&other.root, mode).is_ok();
        }
    }

    fn polled(&self) -> Polled {
        Polled { watches: Arc::downgrade(&self.watches), fs_events: Arc::downgrade(&self.fs_events), on_changes: Arc::downgrade(&self.on_changes) }
    }
}

/// A watcher with suspended watches, held weakly so a dropped watcher leaves the poller.
#[derive(Clone)]
struct Polled {
    watches: Weak<Mutex<HashMap<u64, Watch>>>,
    fs_events: Weak<Mutex<notify::RecommendedWatcher>>,
    on_changes: Weak<Callback>,
}

/// One thread polls the suspended watches of every watcher, as long as one has any.
struct Poller {
    watchers: Vec<Polled>,
    running: bool,
}

static POLLER: Mutex<Poller> = Mutex::new(Poller { watchers: Vec::new(), running: false });

fn poll_suspended(polled: Polled) -> std::io::Result<()> {
    let mut poller = POLLER.lock().unwrap();
    if !poller.watchers.iter().any(|other| other.watches.ptr_eq(&polled.watches)) {
        poller.watchers.push(polled);
    }
    if !poller.running {
        std::thread::Builder::new().name("file-watcher-poll".into()).spawn(run_poller)?;
        poller.running = true;
    }
    Ok(())
}

fn run_poller() {
    loop {
        std::thread::sleep(SUSPENDED_POLL);
        let mut poller = POLLER.lock().unwrap();
        poller.watchers.retain(resume_appeared);
        if poller.watchers.is_empty() {
            poller.running = false;
            return;
        }
    }
}

/// baseWatcher.ts `doMonitorWithNodeJS` and `onMonitoredPathAdded`: a suspended path that exists again is reported
/// added and watched. Returns whether the watcher is alive and still has suspended watches.
fn resume_appeared(polled: &Polled) -> bool {
    let (Some(watches), Some(fs_events), Some(on_changes)) = (polled.watches.upgrade(), polled.fs_events.upgrade(), polled.on_changes.upgrade()) else {
        return false;
    };
    let mut watches = watches.lock().unwrap();
    let appeared: Vec<u64> = watches.iter().filter(|(_, watch)| watch.suspended && watch.root.exists()).map(|(id, _)| *id).collect();
    let mut added = Vec::new();
    for id in appeared {
        let root = watches[&id].root.clone();
        let real_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let uncovered = !covered_by_recursive(&watches, &real_root);
        let watch = watches.get_mut(&id).expect("listed above");
        let mode = if watch.recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        watch.registered = uncovered && fs_events.lock().unwrap().watch(&root, mode).is_ok();
        watch.suspended = false;
        watch.real_root = real_root;
        added.push(Change { path: root, kind: ChangeType::Added });
    }
    let polling = watches.values().any(|watch| watch.suspended);
    drop(watches);
    if !added.is_empty()
        && let Some(on_changes) = &*on_changes.lock().unwrap()
    {
        on_changes(added);
    }
    polling
}

/// parcelWatcher.ts `onWatchedPathDeleted`: a watch whose own path is deleted is suspended until the path is back.
fn suspend_deleted_root(watches: &mut HashMap<u64, Watch>, path: &Path, fs_events: &Weak<Mutex<notify::RecommendedWatcher>>) -> bool {
    let is_root = |watch: &Watch| watch.registered && (watch.real_root == path || watch.root == path);
    if !watches.values().any(is_root) || !matches!(path.try_exists(), Ok(false)) {
        return false;
    }
    let mut suspended = false;
    for watch in watches.values_mut().filter(|watch| is_root(watch)) {
        if let Some(fs_events) = fs_events.upgrade() {
            let _ = fs_events.lock().unwrap().unwatch(&watch.root);
        }
        watch.registered = false;
        watch.suspended = true;
        suspended = true;
    }
    suspended
}

fn covered_by_recursive(watches: &HashMap<u64, Watch>, real_path: &Path) -> bool {
    watches.values().any(|watch| watch.registered && watch.recursive && real_path.starts_with(&watch.real_root))
}

/// parcel's FSEvents handling: a create, remove or rename is an add when the path exists afterwards, else a delete.
fn forward(event: notify::Result<notify::Event>, sender: &Sender<Change>) {
    let Ok(event) = event else { return };
    for path in event.paths {
        let kind = match event.kind {
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => match path.symlink_metadata().is_ok() {
                true => ChangeType::Added,
                false => ChangeType::Deleted,
            },
            EventKind::Modify(_) => ChangeType::Updated,
            _ => continue,
        };
        let _ = sender.send(Change { path, kind });
    }
}

fn deliver_batches(receiver: &Receiver<Change>, watches: &Mutex<HashMap<u64, Watch>>, on_changes: &OnChanges, polled: &Polled) {
    const DELAY: Duration = Duration::from_millis(75);
    while let Ok(first) = receiver.recv() {
        let mut batch = vec![first];
        let deadline = Instant::now() + DELAY;
        loop {
            match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(change) => batch.push(change),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let mut covered = Vec::new();
        let mut deleted_roots: Vec<PathBuf> = Vec::new();
        {
            let mut watches = watches.lock().unwrap();
            for mut change in batch {
                if suspend_deleted_root(&mut watches, &change.path, &polled.fs_events) {
                    deleted_roots.push(change.path.clone());
                }
                // FSEvents follows a deleted root's removal with a metadata change of it, which would coalesce to a change.
                if deleted_roots.contains(&change.path) {
                    change.kind = ChangeType::Deleted;
                }
                if let Some(path) = watches.values().find_map(|watch| watch.covers(&change.path)) {
                    covered.push(Change { path, kind: change.kind });
                }
            }
        }
        if !deleted_roots.is_empty() && let Err(error) = poll_suspended(polled.clone()) {
            eprintln!("[File Watcher] {error}");
        }
        let changes = coalesce(covered);
        if !changes.is_empty()
            && let Some(on_changes) = &*on_changes.lock().unwrap()
        {
            on_changes(changes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChangeType::*;

    fn change(path: &str, kind: ChangeType) -> Change {
        Change { path: PathBuf::from(path), kind }
    }

    /// Cases from src/vs/platform/files/test/common/watcher.test.ts `EventCoalescer`.
    #[test]
    fn coalesces_like_the_event_coalescer() {
        assert_eq!(
            coalesce([change("/a/b.txt", Added), change("/a/b.txt", Deleted), change("/a/c.txt", Deleted), change("/a/c.txt", Added)]),
            [change("/a/c.txt", Updated)]
        );
        assert_eq!(coalesce([change("/a/d.txt", Added), change("/a/d.txt", Updated)]), [change("/a/d.txt", Added)]);
        assert_eq!(
            coalesce([change("/a/f/g.txt", Deleted), change("/a/f", Deleted), change("/a/x.txt", Updated)]),
            [change("/a/f", Deleted), change("/a/x.txt", Updated)]
        );
        assert_eq!(coalesce([change("/a/B.txt", Deleted), change("/a/b.txt", Added)]), [change("/a/B.txt", Deleted), change("/a/b.txt", Added)]);
    }

    #[test]
    fn reports_changes_below_the_requested_path_minus_excludes() {
        let dir = std::env::temp_dir().join(format!("files-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
        let (sender, receiver) = channel();
        let mut watcher = Watcher::new(move |changes| sender.send(changes).unwrap()).unwrap();
        watcher.watch(1, &dir, true, &[".git/objects/**".to_string()]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join(".git/objects/ignored"), "").unwrap();
        std::fs::write(dir.join("seen.txt"), "").unwrap();
        let mut seen = Vec::new();
        while let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3)) {
            seen.extend(changes);
            if seen.iter().any(|change| change.path == dir.join("seen.txt")) {
                break;
            }
        }
        // /var/folders is a link to /private/var/folders; the path comes back as requested.
        assert!(seen.contains(&change(dir.join("seen.txt").to_str().unwrap(), Added)), "{seen:?}");
        // FSEvents may still report the folders made just before the watch; only `.git/objects/**` is excluded.
        assert!(!seen.iter().any(|change| change.path.starts_with(dir.join(".git/objects"))), "{seen:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    // tsserver watches each file it reads: 2000 watches below a workspace folder took seconds of a core.
    #[test]
    fn files_below_a_recursive_watch_do_not_restart_the_stream() {
        let dir = std::env::temp_dir().join(format!("files-watch-many-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for id in 1..=2000 {
            std::fs::write(dir.join(format!("{id}.ts")), "").unwrap();
        }
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.watch(0, &dir, true, &[]).unwrap();
        let start = Instant::now();
        for id in 1..=2000 {
            watcher.watch(id, &dir.join(format!("{id}.ts")), false, &[]).unwrap();
        }
        assert!(start.elapsed() < Duration::from_millis(500), "{:?}", start.elapsed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_below_a_recursive_watch_keeps_its_events_when_that_watch_goes() {
        let dir = std::env::temp_dir().join(format!("files-watch-covered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("watched.txt");
        std::fs::write(&file, "").unwrap();
        let (sender, receiver) = channel();
        let mut watcher = Watcher::new(move |changes| sender.send(changes).unwrap()).unwrap();
        watcher.watch(1, &dir, true, &[]).unwrap();
        watcher.watch(2, &file, false, &[]).unwrap();
        assert!(!watcher.watches.lock().unwrap()[&2].registered, "the folder's stream covers the file");
        watcher.unwatch(1);
        assert!(watcher.watches.lock().unwrap()[&2].registered);
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&file, "changed").unwrap();
        let mut seen = Vec::new();
        while let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3)) {
            seen.extend(changes);
            if seen.iter().any(|change| change.path == file) {
                break;
            }
        }
        assert!(seen.iter().any(|change| change.path == file), "{seen:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// baseWatcher.ts `onMonitoredPathAdded`: a folder missing when watched is reported added once it exists, then watched.
    #[test]
    fn a_missing_folder_is_watched_once_it_exists() {
        let dir = std::env::temp_dir().join(format!("files-watch-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (sender, receiver) = channel();
        let mut watcher = Watcher::new(move |changes| sender.send(changes).unwrap()).unwrap();
        watcher.watch(1, &dir, true, &[]).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut seen = Vec::new();
        while let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3)) {
            seen.extend(changes);
            if seen.contains(&change(dir.to_str().unwrap(), Added)) {
                break;
            }
        }
        assert!(seen.contains(&change(dir.to_str().unwrap(), Added)), "{seen:?}");
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("later.txt"), "").unwrap();
        while let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3)) {
            seen.extend(changes);
            if seen.iter().any(|change| change.path == dir.join("later.txt")) {
                break;
            }
        }
        assert!(seen.iter().any(|change| change.path == dir.join("later.txt")), "{seen:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// parcelWatcher.test.ts 'deleting watched path without correlation restarts watching'.
    #[test]
    fn a_deleted_folder_is_watched_again_once_it_is_back() {
        let dir = std::env::temp_dir().join(format!("files-watch-deleted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (sender, receiver) = channel();
        let mut watcher = Watcher::new(move |changes| sender.send(changes).unwrap()).unwrap();
        watcher.watch(1, &dir, true, &[]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let wait_for = |seen: &mut Vec<Change>, wanted: &Change| {
            while !seen.contains(wanted)
                && let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3))
            {
                seen.extend(changes);
            }
            assert!(seen.contains(wanted), "{seen:?}");
        };
        let mut seen = Vec::new();
        std::fs::remove_dir(&dir).unwrap();
        wait_for(&mut seen, &change(dir.to_str().unwrap(), Deleted));
        std::fs::create_dir(&dir).unwrap();
        wait_for(&mut seen, &change(dir.to_str().unwrap(), Added));
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("back.txt"), "").unwrap();
        wait_for(&mut seen, &change(dir.join("back.txt").to_str().unwrap(), Added));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
