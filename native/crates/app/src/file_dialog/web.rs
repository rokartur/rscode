//! The browser's dialogs: an `<input type="file">` whose picked files are copied into the in-memory tree under the home
//! folder, and `window.prompt` for the name to save under. The browser gives no path, so the tree's path is the file's.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use futures::channel::oneshot;
use wasm_bindgen::prelude::*;

use super::FileDialog;

#[wasm_bindgen(module = "/src/file_dialog/web.js")]
extern "C" {
    fn pick(multiple: bool, folders: bool, on_file: JsValue);
    fn ask(message: &str, suggestion: &str) -> Option<String>;
}

/// Where the picked files live in the tree.
fn home() -> PathBuf {
    PathBuf::from(crate::web_storage::FILES)
}

pub(super) fn show_open_dialog(dialog: FileDialog) -> oneshot::Receiver<Vec<PathBuf>> {
    let (sender, receiver) = oneshot::channel();
    let folders = dialog.folders && !dialog.files;
    let open = crate::dialog::OpenDialog::new();
    let state = Rc::new(RefCell::new((Vec::<PathBuf>::new(), Some((sender, open)))));
    let on_file = Closure::<dyn FnMut(Option<String>, Vec<u8>)>::new(move |path: Option<String>, bytes: Vec<u8>| {
        let mut state = state.borrow_mut();
        let Some(path) = path else {
            let picked = std::mem::take(&mut state.0);
            if let Some((sender, open)) = state.1.take() {
                drop(open);
                let _ = sender.send(if folders { folder_of(&picked) } else { picked });
            }
            return;
        };
        // Only the names: a relative path that climbs out of the home folder is not one the picker gives.
        let relative: PathBuf = Path::new(&path).components().filter(|part| matches!(part, Component::Normal(_))).collect();
        let path = home().join(relative);
        match vfs::mount(&path, bytes) {
            Ok(()) => state.0.push(path),
            Err(error) => eprintln!("[file dialog] {}: {error}", path.display()),
        }
    });
    // The page frees the closure with the input element.
    pick(dialog.multiple, folders, on_file.into_js_value());
    receiver
}

/// The picked folder: the first name of the files' relative paths, the home folder where the browser picked files.
fn folder_of(picked: &[PathBuf]) -> Vec<PathBuf> {
    let Some(first) = picked.first() else { return Vec::new() };
    let relative = first.strip_prefix(home()).unwrap_or(first);
    let mut parts = relative.components();
    match (parts.next(), parts.next()) {
        (Some(folder), Some(_)) => vec![home().join(folder)],
        _ => vec![home()],
    }
}

pub(super) fn show_save_dialog(dialog: FileDialog) -> oneshot::Receiver<Option<PathBuf>> {
    let (sender, receiver) = oneshot::channel();
    let (directory, name) = super::default_location(dialog.default_path.as_deref());
    let title = dialog.title.unwrap_or_else(|| "Save As".to_owned());
    let picked = ask(&title, name.as_deref().unwrap_or_default()).filter(|name| !name.trim().is_empty());
    // The app can only write inside its own tree: the saved file is kept in the browser's storage and handed to the
    // browser as a download, which is how it reaches the device's files.
    // Only the names, as for a picked file: `/x` or `../x` would name a file outside the home folder, which is neither
    // kept nor downloaded. A name with none left is no name.
    let picked = picked.map(|name| Path::new(name.trim()).components().filter(|part| matches!(part, Component::Normal(_))).collect::<PathBuf>()).filter(|name| !name.as_os_str().is_empty());
    let path = picked.map(|name| directory.filter(|directory| directory.starts_with(home())).unwrap_or_else(home).join(name));
    if let Some(path) = &path {
        crate::web_storage::export_when_saved(path.clone());
    }
    let _ = sender.send(path);
    receiver
}
