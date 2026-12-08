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

/// The error of a watch, for the crates that report it without depending on notify.
pub use notify::{Error as WatchError, ErrorKind as WatchErrorKind};

/// fileService.ts `onDidWatchError`: what a watcher of the window reports its errors to. Called on any thread under
/// the watcher's locks: it must not block or call back into the watcher.
pub type OnError = Arc<dyn Fn(&WatchError) + Send + Sync>;

/// Watches folders and files by id; every batch of changes any watch covers goes to the callback, on the watcher's thread.
pub struct Watcher {
    fs_events: Arc<Mutex<notify::RecommendedWatcher>>,
    watches: Arc<Mutex<HashMap<u64, Watch>>>,
    on_changes: OnChanges,
    errors: Arc<Errors>,
    /// The roots of the recursive watches, by id, apart from `watches`: the event handler reads them while `unwatch`
    /// holds `watches` and waits for notify's thread.
    recursive_roots: Arc<RecursiveRoots>,
}

/// A recursive watch's requested root and its realpath: notify names paths below the one it was given, as
/// `Watch::covers` matches both.
type RecursiveRoots = Mutex<HashMap<u64, (PathBuf, PathBuf)>>;

type Errors = Mutex<ErrorReport>;

#[derive(Default)]
struct ErrorReport {
    on_error: Option<OnError>,
    /// parcelWatcher.ts `enospcErrorLogged`.
    limit_reported: bool,
    /// An error without a path, the whole backend's: notify's inotify loop reports a failing read on every turn.
    backend_error_reported: bool,
}

/// The callback and the error handler are dropped here, not on the watcher's thread: a channel sender in them, dropped
/// there, would drop or wake the GPUI foreground task that receives from it off the main thread.
impl Drop for Watcher {
    fn drop(&mut self) {
        self.on_changes.lock().unwrap().take();
        self.errors.lock().unwrap().on_error.take();
    }
}

impl Watcher {
    pub fn new(on_changes: impl Fn(Vec<Change>) + Send + 'static) -> notify::Result<Watcher> {
        let (sender, receiver) = channel::<Change>();
        let watches: Arc<Mutex<HashMap<u64, Watch>>> = Arc::default();
        let errors: Arc<Errors> = Arc::default();
        let event_errors = errors.clone();
        let recursive_roots: Arc<RecursiveRoots> = Arc::default();
        let event_roots = recursive_roots.clone();
        let fs_events = Arc::new(Mutex::new(notify::recommended_watcher(move |event: notify::Result<notify::Event>| forward(event, &sender, &event_errors, &event_roots))?));
        let batch_watches = watches.clone();
        let on_changes: OnChanges = Arc::new(Mutex::new(Some(Box::new(on_changes))));
        let batch_on_changes = on_changes.clone();
        let watcher = Watcher { fs_events, watches, on_changes, errors, recursive_roots };
        let polled = watcher.polled();
        std::thread::Builder::new().name("file-watcher".into()).spawn(move || deliver_batches(&receiver, &batch_watches, &batch_on_changes, &polled))?;
        Ok(watcher)
    }

    /// fileService.ts `onDidWatchError`: every error of a watch: returned by `watch`, met when `unwatch` or the poller
    /// registers it again, and met later by notify.
    pub fn on_error(&self, on_error: OnError) {
        self.errors.lock().unwrap().on_error = Some(on_error);
    }

    pub fn error_handler(&self) -> Option<OnError> {
        self.errors.lock().unwrap().on_error.clone()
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
        // Every recursive watch, before notify watches: it reports the limit of a folder created meanwhile to the event
        // handler, and a covered or suspended one may be registered later.
        if recursive {
            self.recursive_roots.lock().unwrap().insert(id, (path.to_path_buf(), real_root.clone()));
        }
        if registered {
            let nested = registered_below(&watches, path, recursive);
            if let Err(error) = register(&mut self.fs_events.lock().unwrap(), path, recursive, &nested, &self.errors) {
                self.recursive_roots.lock().unwrap().remove(&id);
                return Err(error);
            }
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
        // Under `watches`: `resume_appeared` inserts the root again while it holds them.
        self.recursive_roots.lock().unwrap().remove(&id);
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
            let nested = registered_below(&watches, &watches[&id].root, watches[&id].recursive);
            let other = watches.get_mut(&id).expect("listed above");
            other.registered = register(&mut fs_events, &other.root, other.recursive, &nested, &self.errors).inspect_err(|error| eprintln!("[File Watcher] {}: {error}", other.root.display())).is_ok();
        }
    }

    fn polled(&self) -> Polled {
        Polled {
            watches: Arc::downgrade(&self.watches),
            fs_events: Arc::downgrade(&self.fs_events),
            on_changes: Arc::downgrade(&self.on_changes),
            errors: Arc::downgrade(&self.errors),
            recursive_roots: Arc::downgrade(&self.recursive_roots),
        }
    }
}

/// A watcher with suspended watches, held weakly so a dropped watcher leaves the poller.
#[derive(Clone)]
struct Polled {
    watches: Weak<Mutex<HashMap<u64, Watch>>>,
    fs_events: Weak<Mutex<notify::RecommendedWatcher>>,
    on_changes: Weak<Callback>,
    errors: Weak<Errors>,
    recursive_roots: Weak<RecursiveRoots>,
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
/// added and watched, its errors reported as `watch`'s are. Returns whether the watcher is alive and still has
/// suspended watches.
fn resume_appeared(polled: &Polled) -> bool {
    let (Some(watches), Some(fs_events), Some(on_changes), Some(errors), Some(recursive_roots)) =
        (polled.watches.upgrade(), polled.fs_events.upgrade(), polled.on_changes.upgrade(), polled.errors.upgrade(), polled.recursive_roots.upgrade())
    else {
        return false;
    };
    let mut watches = watches.lock().unwrap();
    let appeared: Vec<u64> = watches.iter().filter(|(_, watch)| watch.suspended && watch.root.exists()).map(|(id, _)| *id).collect();
    let mut added = Vec::new();
    for id in appeared {
        let root = watches[&id].root.clone();
        let real_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let uncovered = !covered_by_recursive(&watches, &real_root);
        let nested = registered_below(&watches, &root, watches[&id].recursive);
        let watch = watches.get_mut(&id).expect("listed above");
        // baseWatcher.ts `resumeWatchRequest` goes through `doWatch`.
        watch.registered = uncovered
            && register(&mut fs_events.lock().unwrap(), &root, watch.recursive, &nested, &errors).inspect_err(|error| eprintln!("[File Watcher] {}: {error}", root.display())).is_ok();
        watch.suspended = false;
        if watch.recursive {
            recursive_roots.lock().unwrap().insert(id, (root.clone(), real_root.clone()));
        }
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

/// parcelWatcher.ts `startWatching`: a recursive subscription that fails is `onUnexpectedError`; a path that is not a
/// folder it can stat is not (`isPathValid` fails the watch first, and baseWatcher.ts watches it until it is).
fn failed_watch(error: notify::Error, path: &Path, recursive: bool) -> notify::Error {
    if recursive && path.is_dir() { unexpected(error) } else { error }
}

/// parcelWatcher.ts `onUnexpectedError`: the watch limit becomes its `Inotify limit reached (ENOSPC)`, any other error
/// of the backend is tagged `(EUNKNOWN)` for workspaceWatcher.ts.
fn unexpected(mut error: notify::Error) -> notify::Error {
    // Taken before the message: `Display` of an error with paths appends them.
    let paths = std::mem::take(&mut error.paths);
    if is_watch_limit(&error) {
        return notify::Error::generic(RECURSIVE_WATCH_LIMIT).set_paths(paths);
    }
    notify::Error::generic(&format!("Unexpected error: {error} (EUNKNOWN)")).set_paths(paths)
}

/// parcelWatcher.ts `onUnexpectedError`'s message for the watch limit of a recursive watch.
pub const RECURSIVE_WATCH_LIMIT: &str = "Inotify limit reached (ENOSPC)";

/// parcelWatcher.ts `enospcErrorLogged`: the recursive watcher reports the watch limit once; nodejsWatcherLib.ts reports
/// a flat watch's each time.
pub fn is_recursive_watch_limit(error: &WatchError) -> bool {
    matches!(&error.kind, notify::ErrorKind::Generic(message) if message == RECURSIVE_WATCH_LIMIT)
}

/// workspaceWatcher.ts `msg.indexOf('EUNKNOWN') >= 0`.
pub fn is_unexpected(error: &WatchError) -> bool {
    matches!(&error.kind, notify::ErrorKind::Generic(message) if message.contains("(EUNKNOWN)"))
}

/// workspaceWatcher.ts `msg.indexOf('ENOSPC') >= 0`: notify reports inotify's ENOSPC as `MaxFilesWatch`, an io error
/// (`StorageFull`) elsewhere.
pub fn is_watch_limit(error: &WatchError) -> bool {
    match &error.kind {
        notify::ErrorKind::MaxFilesWatch => true,
        notify::ErrorKind::Generic(_) => is_recursive_watch_limit(error),
        notify::ErrorKind::Io(error) => error.kind() == std::io::ErrorKind::StorageFull,
        _ => false,
    }
}

/// Returns false for a recursive watch's limit after the first: notify reports it once per batch of folders created
/// past the limit, parcelWatcher.ts once (`enospcErrorLogged`).
fn report(errors: &Errors, error: &notify::Error) -> bool {
    let mut errors = errors.lock().unwrap();
    if is_recursive_watch_limit(error) && std::mem::replace(&mut errors.limit_reported, true) {
        return false;
    }
    if let Some(on_error) = &errors.on_error {
        on_error(error);
    }
    true
}

/// notify's watch of `root`. A failure is undone on Linux, tagged as parcelWatcher.ts `startWatching` does and
/// reported (fileService.ts `onDidWatchError` hears the returned errors too). `nested`: `registered_below`.
fn register(fs_events: &mut notify::RecommendedWatcher, root: &Path, recursive: bool, nested: &[(PathBuf, bool)], errors: &Errors) -> notify::Result<()> {
    let Err(error) = fs_events.watch(root, mode(recursive)) else { return Ok(()) };
    // notify's inotify walk keeps the folders it watched before the one that failed, against the limit, and its
    // `unwatch` also drops the registered watches below `root`, so those are watched again.
    if cfg!(target_os = "linux") && recursive {
        if let Err(error) = fs_events.unwatch(root)
            && !matches!(error.kind, notify::ErrorKind::WatchNotFound)
        {
            eprintln!("[File Watcher] {}: {error}", root.display());
        }
        for (below, below_recursive) in nested {
            if let Err(error) = fs_events.watch(below, mode(*below_recursive)) {
                eprintln!("[File Watcher] {}: {error}", below.display());
            }
        }
    }
    let error = failed_watch(error, root, recursive);
    report(errors, &error);
    Err(error)
}

/// The registered watches at or below a recursive `root`, which undoing its failed watch on Linux must keep; none
/// elsewhere, so a flat watch skips the scan (issue 116).
fn registered_below(watches: &HashMap<u64, Watch>, root: &Path, recursive: bool) -> Vec<(PathBuf, bool)> {
    if !cfg!(target_os = "linux") || !recursive {
        return Vec::new();
    }
    watches.values().filter(|watch| watch.registered && watch.root.starts_with(root)).map(|watch| (watch.root.clone(), watch.recursive)).collect()
}

fn mode(recursive: bool) -> RecursiveMode {
    if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive }
}

fn covered_by_recursive(watches: &HashMap<u64, Watch>, real_path: &Path) -> bool {
    watches.values().any(|watch| watch.registered && watch.recursive && real_path.starts_with(&watch.real_root))
}

/// parcel's FSEvents handling: a create, remove or rename is an add when the path exists afterwards, else a delete.
fn forward(event: notify::Result<notify::Event>, sender: &Sender<Change>, errors: &Errors, recursive_roots: &RecursiveRoots) {
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            if error.paths.is_empty() && !is_watch_limit(&error) && std::mem::replace(&mut errors.lock().unwrap().backend_error_reported, true) {
                return;
            }
            // parcelWatcher.ts `onUnexpectedError` is the recursive watcher's; nodejsWatcherLib.ts only logs the error
            // of a flat watch. An error without a path is the backend's, every watch's.
            let roots = recursive_roots.lock().unwrap();
            let below = |path: &PathBuf| roots.values().any(|(root, real_root)| path.starts_with(root) || path.starts_with(real_root));
            let recursive = !roots.is_empty() && (error.paths.is_empty() || error.paths.iter().any(below));
            drop(roots);
            let error = if recursive { unexpected(error) } else { error };
            if report(errors, &error) {
                eprintln!("[File Watcher] {error}");
            }
            return;
        }
    };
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

    #[test]
    fn the_watch_limit_is_enospc() {
        assert!(is_watch_limit(&notify::Error::new(notify::ErrorKind::MaxFilesWatch)));
        assert!(is_watch_limit(&notify::Error::io(std::io::Error::from(std::io::ErrorKind::StorageFull))));
        assert!(!is_watch_limit(&notify::Error::path_not_found()));
        // parcelWatcher.ts `onUnexpectedError`: a recursive watch's limit is still the limit, reported once.
        let recursive = unexpected(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
        assert!(is_watch_limit(&recursive) && is_recursive_watch_limit(&recursive) && !is_unexpected(&recursive));
        assert!(!is_recursive_watch_limit(&notify::Error::new(notify::ErrorKind::MaxFilesWatch)), "a flat watch's");
    }

    #[test]
    fn a_watch_that_fails_reaches_on_error() {
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| errors.send(error.to_string()).unwrap()));
        // A missing folder is suspended, not an error; a NUL byte is refused.
        assert!(watcher.watch(1, Path::new("/nonexistent/fol\0der"), true, &[]).is_err());
        assert_eq!(seen.try_iter().count(), 1);
    }

    /// The watch limit for real, through the handler `Watcher::new` gives notify: a folder created below a recursive
    /// watch once the limit is reached. Run again inside a user namespace (`unshare -r`), whose
    /// `/proc/sys/user/max_inotify_watches` the test may lower without touching the machine's; skipped where
    /// unprivileged user namespaces are off.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_created_past_the_watch_limit_reaches_on_error() {
        if !std::process::Command::new("unshare").args(["-r", "true"]).status().is_ok_and(|status| status.success()) {
            return eprintln!("skipped: no unprivileged user namespace");
        }
        let output = std::process::Command::new("unshare")
            .arg("-r")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "watcher::tests::a_folder_created_past_the_watch_limit_reaches_on_error_in_a_user_namespace", "--ignored"])
            .env(UNSHARED, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by a_folder_created_past_the_watch_limit_reaches_on_error inside a user namespace"]
    fn a_folder_created_past_the_watch_limit_reaches_on_error_in_a_user_namespace() {
        assert!(std::env::var_os(UNSHARED).is_some(), "run only by the test above: it would lower the limit of this user namespace");
        let dir = std::env::temp_dir().join(format!("files-watch-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| _ = errors.send(is_watch_limit(error))));
        watcher.watch(1, &dir, true, &[]).unwrap();
        std::fs::write("/proc/sys/user/max_inotify_watches", "1").unwrap();
        std::fs::create_dir(dir.join("new")).unwrap();
        let limit = seen.recv_timeout(Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(limit, Ok(true));
    }

    /// A watch that the recursive one covered, and that cannot be watched once that one ends, reaches `on_error`.
    #[test]
    fn a_covered_watch_that_cannot_be_watched_after_unwatch_reaches_on_error() {
        let dir = std::env::temp_dir().join(format!("files-unwatch-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| errors.send(error.to_string()).unwrap()));
        watcher.watch(1, &dir, true, &[]).unwrap();
        watcher.watch(2, &dir.join("sub"), false, &[]).unwrap();
        // Only the covered folder goes, so the recursive root is not suspended before `unwatch`.
        std::fs::remove_dir(dir.join("sub")).unwrap();
        assert_eq!(seen.try_iter().count(), 0);
        watcher.unwatch(1);
        assert_eq!(seen.try_iter().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// parcelWatcher.ts `startWatching`: a covered recursive watch that cannot be watched once the one covering it
    /// ends is `onUnexpectedError`, as at its first subscription.
    #[cfg(unix)]
    #[test]
    fn a_covered_recursive_watch_that_fails_after_unwatch_reaches_on_error_as_unexpected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("files-unwatch-denied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| errors.send(is_unexpected(error)).unwrap()));
        watcher.watch(1, &dir, true, &[]).unwrap();
        watcher.watch(2, &dir.join("sub"), true, &[]).unwrap();
        std::fs::set_permissions(dir.join("sub"), std::fs::Permissions::from_mode(0o000)).unwrap();
        watcher.unwatch(1);
        std::fs::set_permissions(dir.join("sub"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let unexpected: Vec<bool> = seen.try_iter().collect();
        if unexpected.is_empty() && watcher.watches.lock().unwrap()[&2].registered {
            return eprintln!("skipped: a folder without read permission can be watched (root, or FSEvents on macOS)");
        }
        assert_eq!(unexpected, [true]);
    }

    /// notify's inotify backend hands the watch limit of a folder added below a recursive watch to the event handler.
    #[test]
    fn an_error_after_the_watch_reaches_on_error() {
        let (sender, _receiver) = channel();
        let (errors, seen) = channel();
        let slot = reporting_to(Arc::new(move |error: &notify::Error| errors.send(is_watch_limit(error)).unwrap()));
        forward(Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch)), &sender, &slot, &Mutex::default());
        assert_eq!(seen.try_recv(), Ok(true));
        // notify's inotify loop reports a failing read on every turn: the first only, also for flat watches.
        forward(Err(notify::Error::io(std::io::Error::other("read failed"))), &sender, &slot, &Mutex::default());
        forward(Err(notify::Error::io(std::io::Error::other("read failed"))), &sender, &slot, &Mutex::default());
        assert_eq!(seen.try_iter().count(), 1);
    }

    /// parcelWatcher.ts `onUnexpectedError`: another error of the backend below a recursive watch, or of the whole
    /// backend, reaches `on_error` as EUNKNOWN; nodejsWatcherLib.ts only logs a flat watch's.
    #[test]
    fn another_error_after_a_recursive_watch_reaches_on_error_as_unexpected() {
        let (sender, _receiver) = channel();
        let (errors, seen) = channel();
        let slot = reporting_to(Arc::new(move |error: &notify::Error| errors.send((is_unexpected(error), error.to_string())).unwrap()));
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("files-watch-unexpected-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.watch(1, &dir, true, &[]).unwrap();
        let roots = watcher.recursive_roots.clone();
        let failed = |path: &Path| notify::Error::io(std::io::Error::other("read failed")).add_path(path.into());
        forward(Err(failed(&dir.join("b"))), &sender, &slot, &roots);
        let (unexpected, message) = seen.try_recv().unwrap();
        assert!(unexpected, "{message}");
        assert_eq!(message, format!("Unexpected error: read failed (EUNKNOWN) about {:?}", [dir.join("b")]));
        forward(Err(notify::Error::io(std::io::Error::other("read failed"))), &sender, &slot, &roots);
        assert!(seen.try_recv().unwrap().0, "the backend's error");
        forward(Err(notify::Error::io(std::io::Error::other("read failed"))), &sender, &slot, &roots);
        assert!(seen.try_recv().is_err(), "the backend's error is reported once");
        forward(Err(failed(Path::new("/c"))), &sender, &slot, &roots);
        assert!(!seen.try_recv().unwrap().0, "a flat watch's error");
        forward(Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch).add_path(dir.join("b"))), &sender, &slot, &roots);
        let (unexpected, message) = seen.try_recv().unwrap();
        assert!(!unexpected && message.contains(RECURSIVE_WATCH_LIMIT), "the limit: {message}");
        forward(Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch).add_path(dir.join("c"))), &sender, &slot, &roots);
        assert!(seen.try_recv().is_err(), "the limit is reported once (parcelWatcher.ts `enospcErrorLogged`)");
        watcher.unwatch(1);
        forward(Err(failed(&dir.join("b"))), &sender, &slot, &roots);
        assert!(!seen.try_recv().unwrap().0, "no recursive watch");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!is_unexpected(&notify::Error::new(notify::ErrorKind::MaxFilesWatch)));
    }

    /// A recursive watch the unwatched one covered is still a recursive watch for the errors below it.
    #[test]
    fn an_error_below_a_covered_recursive_watch_is_unexpected_after_unwatch() {
        let (sender, _receiver) = channel();
        let (errors, seen) = channel();
        let slot = reporting_to(Arc::new(move |error: &notify::Error| errors.send(is_unexpected(error)).unwrap()));
        let dir = std::env::temp_dir().join(format!("files-watch-covered-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.watch(1, &dir, true, &[]).unwrap();
        watcher.watch(2, &dir.join("sub"), true, &[]).unwrap();
        watcher.unwatch(1);
        forward(Err(notify::Error::io(std::io::Error::other("read failed")).add_path(dir.join("sub/b"))), &sender, &slot, &watcher.recursive_roots);
        drop(watcher);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(seen.try_recv(), Ok(true));
    }

    /// An error below a recursive watch asked for through a symlink is EUNKNOWN under either root: notify names the
    /// paths below the one it was given, `canonicalize` the realpath.
    #[cfg(unix)]
    #[test]
    fn an_error_below_a_symlinked_recursive_root_reaches_on_error_as_unexpected() {
        let (sender, _receiver) = channel();
        let (errors, seen) = channel();
        let slot = reporting_to(Arc::new(move |error: &notify::Error| errors.send(is_unexpected(error)).unwrap()));
        let dir = std::env::temp_dir().join(format!("files-watch-symlinked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.watch(1, &dir.join("link"), true, &[]).unwrap();
        let failed = |path: PathBuf| Err(notify::Error::io(std::io::Error::other("read failed")).add_path(path));
        forward(failed(dir.join("link/b")), &sender, &slot, &watcher.recursive_roots);
        forward(failed(std::fs::canonicalize(dir.join("real")).unwrap().join("b")), &sender, &slot, &watcher.recursive_roots);
        drop(watcher);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [true, true]);
    }

    /// parcelWatcher.ts `startWatching`: a recursive subscription that fails is `onUnexpectedError`, a flat one is
    /// only logged (nodejsWatcherLib.ts), and so is a path `isPathValid` cannot stat: below a file (ENOTDIR) or below a
    /// folder without access (EACCES). A missing one is suspended (baseWatcher.ts `suspendWatchRequest`), no error.
    #[cfg(unix)]
    #[test]
    fn a_recursive_watch_that_fails_reaches_on_error_as_unexpected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("files-watch-denied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let denied = dir.join("denied");
        std::fs::create_dir_all(denied.join("inner")).unwrap();
        std::fs::write(dir.join("file"), "").unwrap();
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| errors.send(is_unexpected(error)).unwrap()));
        let recursive = watcher.watch(1, &denied, true, &[]);
        let flat = watcher.watch(2, &denied, false, &[]);
        let missing = watcher.watch(3, Path::new("/nonexistent/folder"), true, &[]);
        let below_a_file = watcher.watch(4, &dir.join("file/sub"), true, &[]);
        let below_denied = watcher.watch(5, &denied.join("inner"), true, &[]);
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        if recursive.is_ok() {
            return eprintln!("skipped: a folder without read permission can be watched (root, or FSEvents on macOS)");
        }
        assert!(flat.is_err() && missing.is_ok() && below_a_file.is_err() && below_denied.is_err());
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [true, false, false, false]);
    }

    /// baseWatcher.ts `resumeWatchRequest`: a suspended recursive watch whose folder appears and cannot be watched
    /// is `onUnexpectedError`, as at its first subscription.
    #[cfg(unix)]
    #[test]
    fn a_suspended_watch_that_fails_once_its_folder_appears_reaches_on_error_as_unexpected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("files-watch-resume-denied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (errors, seen) = channel();
        let mut watcher = Watcher::new(|_| {}).unwrap();
        watcher.on_error(Arc::new(move |error: &notify::Error| errors.send(is_unexpected(error)).unwrap()));
        watcher.watch(1, &dir, true, &[]).unwrap();
        // The folder appears without read permission at once, before the poller can see it readable.
        let staged = dir.with_extension("staged");
        let _ = std::fs::remove_dir(&staged);
        std::fs::create_dir(&staged).unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::rename(&staged, &dir).unwrap();
        let unexpected = seen.recv_timeout(Duration::from_secs(3));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        if unexpected.is_err() && watcher.watches.lock().unwrap()[&1].registered {
            return eprintln!("skipped: a folder without read permission can be watched (root, or FSEvents on macOS)");
        }
        assert_eq!(unexpected, Ok(true));
    }

    fn reporting_to(on_error: OnError) -> Errors {
        Mutex::new(ErrorReport { on_error: Some(on_error), ..Default::default() })
    }

    /// Set by the test that runs the ignored one in a user namespace it made: run directly, also in a rootless
    /// container, it would lower that namespace's `/proc/sys/user/max_inotify_watches`.
    #[cfg(target_os = "linux")]
    const UNSHARED: &str = "VSRUSTIUM_TEST_IN_NEW_USER_NAMESPACE";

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

    /// A recursive watch that fails partway through notify's inotify walk is undone, and a registered watch below its
    /// root keeps its events.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_watch_below_a_failed_recursive_watch_keeps_its_events() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("files-watch-undone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("denied")).unwrap();
        let (sender, receiver) = channel();
        let mut watcher = Watcher::new(move |changes| sender.send(changes).unwrap()).unwrap();
        watcher.watch(1, &dir.join("a"), false, &[]).unwrap();
        std::fs::set_permissions(dir.join("denied"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let failed = watcher.watch(2, &dir, true, &[]);
        std::fs::set_permissions(dir.join("denied"), std::fs::Permissions::from_mode(0o755)).unwrap();
        if failed.is_ok() {
            std::fs::remove_dir_all(&dir).unwrap();
            return eprintln!("skipped: a folder without read permission can be watched (root)");
        }
        std::thread::sleep(Duration::from_millis(200));
        let file = dir.join("a/file.txt");
        std::fs::write(&file, "").unwrap();
        let mut seen = Vec::new();
        while let Ok(changes) = receiver.recv_timeout(Duration::from_secs(3)) {
            seen.extend(changes);
            if seen.iter().any(|change| change.path == file) {
                break;
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(seen.iter().any(|change| change.path == file), "{seen:?}");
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
