//! Working copy backups on disk: workingCopyBackupService.ts (the backup files under `Backups/<workspace id>`, one per
//! working copy, a `<resource> <meta>\n` preamble before the content) and backupMainService.ts (`Backups/workspaces.json`,
//! the folders, workspaces and empty windows that have a backup folder).

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::main_thread_status_bar::string_hash;
use crate::uri::Uri;

const PREAMBLE_MAX_LENGTH: usize = 10000;
/// How far `read_header` looks for the preamble's end: more than the longest resource `write` takes (32767 UTF-16
/// units of a path, each at most 9 bytes percent encoded), which it keeps when it drops the meta.
const HEADER_MAX_BYTES: u64 = 1 << 20;
/// `WORKING_COPY_BACKUP_TEMP_FILE_SUFFIX`: written first, then renamed over the backup.
const TEMP_SUFFIX: &str = ".vsctmp";

/// A resolved backup: the working copy's resource and type id, its meta (without `typeId`) and the backed up bytes.
#[derive(Debug, PartialEq)]
pub struct Backup {
    pub resource: Uri,
    pub type_id: String,
    pub meta: Option<Value>,
    pub content: Vec<u8>,
}

/// `hashIdentifier`: the hash of the file system path for `file` and `untitled` resources, of the URI for the
/// others; a type id (empty for text files and untitled editors) joins its own hash to the resource path first.
pub fn hash_identifier(resource: &Uri, type_id: &str) -> String {
    let typed;
    let resource = match type_id.is_empty() {
        true => resource,
        false => {
            let type_hash = hash_string(type_id);
            typed = resource
                .with(|uri| {
                    uri.path = match uri.path.is_empty() {
                        true => type_hash,
                        false => format!("{}/{type_hash}", uri.path.trim_end_matches('/')),
                    }
                })
                .expect("a path segment keeps the URI valid");
            &typed
        }
    };
    hash_string(&match resource.scheme.as_str() {
        "file" | "untitled" => {
            // `fsPath` lowercases the drive letter, as the resource of a restored draft has it (the preamble).
            let mut path = resource.path.clone();
            if cfg!(windows) && matches!(path.as_bytes(), [b'/', b'A'..=b'Z', b':', ..]) {
                path[1..2].make_ascii_lowercase();
            }
            path
        }
        _ => resource.to_string(false),
    })
}

/// `hash(str).toString(16)`: hex as JavaScript writes an int32.
fn hash_string(text: &str) -> String {
    let hash = string_hash(text);
    match hash < 0 {
        true => format!("-{:x}", hash.unsigned_abs()),
        false => format!("{hash:x}"),
    }
}

/// `toBackupResource`: `<home>/<scheme>/<hash>`.
pub fn backup_path(home: &Path, resource: &Uri, type_id: &str) -> PathBuf {
    home.join(&resource.scheme).join(hash_identifier(resource, type_id))
}

/// `backup`: the preamble with the meta (left out when the preamble would get too long), then the content,
/// written to a temporary file that replaces the backup.
pub fn write(home: &Path, resource: &Uri, type_id: &str, meta: Option<&Value>, content: &[u8]) -> std::io::Result<()> {
    write_cancellable(home, resource, type_id, meta, content, None).map(|_| ())
}

/// Serialize only the final rename with cancellation. Once cancelled, the tracker can
/// remove the previous backup without waiting for the temporary file to finish writing.
pub fn write_cancellable(home: &Path, resource: &Uri, type_id: &str, meta: Option<&Value>, content: &[u8], cancelled: Option<&Mutex<bool>>) -> std::io::Result<bool> {
    let path = backup_path(home, resource, type_id);
    let mut preamble = preamble(resource, type_id, meta);
    if preamble.encode_utf16().count() >= PREAMBLE_MAX_LENGTH {
        preamble = self::preamble(resource, type_id, None);
    }
    std::fs::create_dir_all(path.parent().expect("a backup has a scheme folder"))?;
    static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}-{sequence}{TEMP_SUFFIX}", std::process::id()));
    let mut file = std::fs::File::create(&temporary)?;
    let written = file.write_all(preamble.as_bytes()).and_then(|()| file.write_all(content));
    drop(file);
    let written = written.and_then(|()| {
        let cancelled = cancelled.map(|flag| flag.lock().unwrap());
        if cancelled.as_deref() == Some(&true) {
            return Ok(false);
        }
        std::fs::rename(&temporary, &path)?;
        Ok(true)
    });
    if !matches!(written, Ok(true)) {
        let _ = std::fs::remove_file(temporary);
    }
    written
}

fn preamble(resource: &Uri, type_id: &str, meta: Option<&Value>) -> String {
    let mut meta = meta.cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    meta["typeId"] = json!(type_id);
    format!("{} {meta}\n", resource.to_string(false))
}

/// `resolve`: `None` for a file without a preamble end (a write cut short) or with a resource that does not parse.
pub fn resolve(path: &Path) -> Option<Backup> {
    let bytes = std::fs::read(path).ok()?;
    let end = bytes.iter().position(|byte| *byte == b'\n')?;
    let (resource, type_id, meta) = parse_preamble(&bytes[..end])?;
    Some(Backup { resource, type_id, meta, content: bytes[end + 1..].to_vec() })
}

/// The preamble of a backup without its content: `None` where `resolve` gives none.
fn read_header(reader: impl Read) -> std::io::Result<Option<(Uri, String, Option<Value>)>> {
    let mut line = Vec::new();
    std::io::BufReader::new(reader.take(HEADER_MAX_BYTES)).read_until(b'\n', &mut line)?;
    Ok(line.strip_suffix(b"\n").and_then(parse_preamble))
}

fn parse_preamble(preamble: &[u8]) -> Option<(Uri, String, Option<Value>)> {
    let preamble = std::str::from_utf8(preamble).ok()?;
    let (resource, meta) = preamble.split_once(' ').unwrap_or((preamble, ""));
    let (type_id, meta) = parse_meta(meta);
    Some((Uri::parse(resource).ok()?, type_id, meta))
}

/// `parsePreambleMeta`: the type id (empty without one) and the JSON without it, `None` when that leaves nothing
/// or it does not parse.
fn parse_meta(raw: &str) -> (String, Option<Value>) {
    let Ok(Value::Object(mut meta)) = serde_json::from_str::<Value>(raw) else { return (String::new(), None) };
    let type_id = match meta.get("typeId") {
        Some(Value::String(type_id)) => type_id.clone(),
        _ => String::new(),
    };
    if meta["typeId"].is_string() {
        meta.remove("typeId");
    }
    (type_id, (!meta.is_empty()).then_some(Value::Object(meta)))
}

/// The backups in `home` (WorkingCopyBackupsModel `resolve`), without temporary files.
pub fn list(home: &Path) -> Vec<PathBuf> {
    let mut backups = Vec::new();
    for scheme in std::fs::read_dir(home).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()) {
        for backup in std::fs::read_dir(scheme.path()).into_iter().flatten().flatten() {
            if !backup.file_name().to_string_lossy().ends_with(TEMP_SUFFIX) {
                backups.push(backup.path());
            }
        }
    }
    backups.sort();
    backups
}

/// Windows: puts the drafts of `home`, and of `from` (another id's folder for the same window), under the names in
/// `home` that a discard removes; a draft written before `hash_identifier` lowercased the drive has another one. Of two
/// drafts of one file the newer is used and the older is kept in `<its folder>.kept`. Every draft is tried; one that
/// cannot be read or moved stays where it is and the first such error is returned.
pub fn adopt(home: &Path, from: Option<&Path>) -> std::io::Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let mut failed = None;
    let mut fail = |what: String, error: std::io::Error| {
        eprintln!("[backups] {what}: {error}");
        failed.get_or_insert_with(|| std::io::Error::new(error.kind(), format!("{what}: {error}")));
    };
    let mut drafts = Vec::new();
    for source in std::iter::once(home).chain(from) {
        for draft in list(source) {
            match std::fs::File::open(&draft).and_then(read_header) {
                Ok(header) => drafts.push((source, header, draft)),
                Err(error) => fail(format!("reading {}", draft.display()), error),
            }
        }
    }
    // A draft that reads beats one cut short, then the newer one; stable, so `home`'s wins a tie.
    drafts.sort_by_cached_key(|(_, backup, draft)| std::cmp::Reverse((backup.is_some(), std::fs::metadata(draft).and_then(|metadata| metadata.modified()).ok())));
    let mut targets = std::collections::HashSet::new();
    let (mut used, mut moves) = (Vec::new(), Vec::new());
    for (source, backup, draft) in drafts {
        let Ok(relative) = draft.strip_prefix(source) else { continue };
        let target = backup.map_or_else(|| home.join(relative), |(resource, type_id, _)| backup_path(home, &resource, &type_id));
        if targets.insert(target.clone()) {
            if draft != target {
                used.push((draft, target));
            }
            continue;
        }
        let kept = source.with_extension("kept").join(relative);
        let mut free = kept.clone();
        let mut copy = 0;
        while free.symlink_metadata().is_ok() {
            copy += 1;
            free = kept.with_extension(copy.to_string());
        }
        eprintln!("[backups] {} has a newer backup, keeping the older one in {}", draft.display(), free.display());
        moves.push((draft, free));
    }
    // The older drafts first: one of them may have the name a used one takes.
    moves.append(&mut used);
    for (draft, target) in moves {
        let moved = std::fs::create_dir_all(target.parent().expect("a backup has a scheme folder"))
            .and_then(|()| move_no_replace(&draft, &target));
        if let Err(error) = moved {
            fail(format!("moving {} to {}", draft.display(), target.display()), error);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Moves a file in one step that fails when `to` exists, so a file another process wrote meanwhile is never replaced
/// or deleted. Unlike a hard link it works on exFAT.
#[cfg(windows)]
fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    // The canonical folder is a verbatim path, which may be longer than `MAX_PATH`.
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let folder = path.parent().expect("a file in a folder").canonicalize()?;
        Ok(folder.join(path.file_name().expect("a file")).as_os_str().encode_wide().chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both are NUL-terminated UTF-16 buffers that live through the call, which keeps no pointer.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(not(windows))]
fn move_no_replace(_: &Path, _: &Path) -> std::io::Result<()> {
    unreachable!("`adopt` moves drafts on Windows only")
}

/// `discardBackup`.
pub fn discard(home: &Path, resource: &Uri, type_id: &str) {
    let _ = std::fs::remove_file(backup_path(home, resource, type_id));
}

/// `Backups/workspaces.json` (backupMainService.ts `ISerializedBackupWorkspaces`).
pub fn workspaces_file(user_data: &Path) -> PathBuf {
    user_data.join("Backups/workspaces.json")
}

/// backupMainService.ts `registerEmptyWindowBackup`, `registerFolderBackup` and `registerWorkspaceBackup`: adds the
/// entry under `key` unless it is there.
pub fn register(user_data: &Path, key: &str, entry: Value) {
    let file = workspaces_file(user_data);
    let mut workspaces = read_workspaces(&file);
    let list = workspaces[key].as_array_mut().expect("read_workspaces gives arrays");
    if !list.contains(&entry) {
        list.push(entry);
        let _ = std::fs::create_dir_all(file.parent().expect("in Backups"));
        let _ = std::fs::write(&file, workspaces.to_string());
    }
}

/// backupMainService.ts `getEmptyWindowBackups`: the backup folders of empty windows that still hold backups.
pub fn empty_window_backups(user_data: &Path) -> Vec<String> {
    let workspaces = read_workspaces(&workspaces_file(user_data));
    let folders = workspaces["emptyWindows"].as_array().into_iter().flatten().filter_map(|entry| entry["backupFolder"].as_str());
    folders.filter(|folder| !list(&user_data.join("Backups").join(folder)).is_empty()).map(str::to_owned).collect()
}

fn read_workspaces(file: &Path) -> Value {
    let mut workspaces: Value = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    for key in ["rootURIWorkspaces", "folders", "emptyWindows"] {
        if !workspaces[key].is_array() {
            workspaces[key] = json!([]);
        }
    }
    workspaces
}

#[cfg(test)]
mod tests;
