//! Where an archive entry is written beneath the folder it unpacks into. The entry's path is checked lexically when
//! the archive is read; on the disk a folder on the way may be a symbolic link, left by an earlier download or an
//! earlier entry, so each existing part is resolved and has to stay inside the target, as the tar crate's `unpack`
//! checks it.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};

/// The folder `relative` beneath `target`, made where it is missing. A part that is a symbolic link is followed
/// only when it leads to a folder inside `target`.
pub(crate) fn folder(target: &Path, relative: &Path) -> anyhow::Result<PathBuf> {
    let root = target.canonicalize().with_context(|| format!("reading {}", target.display()))?;
    let mut current = root.clone();
    for component in relative.components() {
        let Component::Normal(part) = component else { continue };
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let resolved = current.canonicalize().ok().filter(|resolved| resolved.starts_with(&root) && resolved.is_dir());
                let Some(resolved) = resolved else { bail!("{} leads outside {}.", current.display(), target.display()) };
                current = resolved;
            }
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => bail!("{} is not a folder.", current.display()),
            Err(error) if error.kind() == ErrorKind::NotFound => std::fs::create_dir(&current).with_context(|| format!("creating {}", current.display()))?,
            Err(error) => return Err(error).with_context(|| format!("reading {}", current.display())),
        }
    }
    Ok(current)
}

/// The path to write the file `relative` beneath `target` at: its folder made as `folder` makes it, a symbolic link
/// in its place removed, so writing replaces the link instead of following it.
pub(crate) fn file(target: &Path, relative: &Path) -> anyhow::Result<PathBuf> {
    let name = relative.file_name().with_context(|| format!("{} names no file", relative.display()))?;
    let path = folder(target, relative.parent().unwrap_or(Path::new("")))?.join(name);
    if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    }
    Ok(path)
}

#[cfg(all(test, unix))]
mod tests;
