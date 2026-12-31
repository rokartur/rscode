//! XDG desktop-entry and `xdg-mime` registration for the current user.

use std::path::{Path, PathBuf};
use std::process::Command;

use futures::channel::oneshot;
use serde_json::Value;

use super::{
    HANDLER_ID, LinuxDetach, Registration, desktop_entry, linux_detach_plan, linux_previous, mimeapps_default, off_thread, remove_mimeapps_association,
    set_mimeapps_default,
};

pub(super) fn previous(scheme: &str, saved: Option<Registration>) -> oneshot::Receiver<Result<Value, String>> {
    let scheme = scheme.to_owned();
    off_thread(move || previous_now(&scheme, saved))
}

fn previous_now(scheme: &str, saved: Option<Registration>) -> Result<Value, String> {
    let mime_type = mime_type(scheme);
    Ok(linux_previous(current_default(&mime_type), saved.map(|registration| registration.previous)))
}

pub(super) fn attach(scheme: &str) -> oneshot::Receiver<Result<(), String>> {
    let scheme = scheme.to_owned();
    off_thread(move || attach_now(&scheme))
}

fn attach_now(scheme: &str) -> Result<(), String> {
    let mime_type = mime_type(scheme);
    let executable = current_executable()?;
    let directory = data_home()?.join("applications");
    std::fs::create_dir_all(&directory).map_err(|error| format!("creating {}: {error}", directory.display()))?;
    let desktop = directory.join(HANDLER_ID);
    let entry = desktop_entry(&executable, scheme, crate::product::name_long());
    let desktop_current = std::fs::read_to_string(&desktop).is_ok_and(|contents| contents == entry);
    let current = current_default(&mime_type);
    let current_is_ours = current.as_deref() == Some(HANDLER_ID);
    if current_is_ours && desktop_current {
        return Ok(());
    }
    std::fs::write(&desktop, entry).map_err(|error| format!("writing {}: {error}", desktop.display()))?;
    update_desktop_database(&directory);
    if let Err(error) = set_default(&mime_type, HANDLER_ID) {
        if let Err(remove_error) = std::fs::remove_file(&desktop) {
            eprintln!("[uriScheme] removing {} after registration failed: {remove_error}", desktop.display());
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn detach(scheme: &str, saved: Registration) -> oneshot::Receiver<Result<(), String>> {
    let scheme = scheme.to_owned();
    off_thread(move || detach_now(&scheme, &saved))
}

fn detach_now(scheme: &str, saved: &Registration) -> Result<(), String> {
    let mime_type = mime_type(scheme);
    let current = current_default(&mime_type);
    match linux_detach_plan(current.as_deref(), &saved.previous) {
        LinuxDetach::Nothing => return Ok(()),
        LinuxDetach::SetDefault(previous) => set_default(&mime_type, &previous)?,
        LinuxDetach::Remove => {
            let path = config_home()?.join("mimeapps.list");
            if let Ok(contents) = std::fs::read_to_string(&path)
                && let Some(contents) = remove_mimeapps_association(&contents, &mime_type, HANDLER_ID)
            {
                std::fs::write(&path, contents).map_err(|error| format!("writing {}: {error}", path.display()))?;
            }
        }
    }
    let directory = data_home()?.join("applications");
    let desktop = directory.join(HANDLER_ID);
    match std::fs::remove_file(&desktop) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("removing {}: {error}", desktop.display())),
    }
    update_desktop_database(&directory);
    Ok(())
}

fn mime_type(scheme: &str) -> String {
    format!("x-scheme-handler/{scheme}")
}

fn current_executable() -> Result<PathBuf, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|path| path.is_absolute()) {
        return Ok(appimage);
    }
    std::env::current_exe().map_err(|error| error.to_string())
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from).ok_or_else(|| "HOME is not set".to_owned())
}

fn data_home() -> Result<PathBuf, String> {
    xdg_home("XDG_DATA_HOME", ".local/share")
}

fn config_home() -> Result<PathBuf, String> {
    xdg_home("XDG_CONFIG_HOME", ".config")
}

fn xdg_home(variable: &str, fallback: &str) -> Result<PathBuf, String> {
    match std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute()) {
        Some(path) => Ok(path),
        None => Ok(home()?.join(fallback)),
    }
}

fn current_default(mime_type: &str) -> Option<String> {
    if let Ok(output) = Command::new("xdg-mime").args(["query", "default", mime_type]).output() {
        if output.status.success() {
            if let Some(handler) = String::from_utf8_lossy(&output.stdout).lines().next().map(str::trim).filter(|handler| !handler.is_empty()) {
                return Some(handler.to_owned());
            }
        } else if output.status.code() == Some(4) {
            return None;
        }
    }
    std::fs::read_to_string(config_home().ok()?.join("mimeapps.list")).ok().and_then(|contents| mimeapps_default(&contents, mime_type))
}

fn set_default(mime_type: &str, handler: &str) -> Result<(), String> {
    let command = Command::new("xdg-mime").args(["default", handler, mime_type]).status();
    if command.is_ok_and(|status| status.success()) {
        return Ok(());
    }
    let path = config_home()?.join("mimeapps.list");
    let contents = std::fs::read_to_string(&path).unwrap_or_default();
    let contents = set_mimeapps_default(&contents, mime_type, handler);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("creating {}: {error}", parent.display()))?;
    }
    std::fs::write(&path, contents).map_err(|error| format!("writing {}: {error}", path.display()))
}

fn update_desktop_database(directory: &Path) {
    let _ = Command::new("update-desktop-database").arg(directory).status();
}
