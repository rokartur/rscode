//! Per-user `Software\Classes` protocol registration, with the previous handler saved for restoration.

use std::path::Path;

use futures::channel::oneshot;
use serde_json::Value;
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Type};

use super::{
    Registration, RegistryHandler, RegistryValue, WindowsAttachState, off_thread, windows_attach_state, windows_protocol_command, windows_protocol_name,
};

const URL_PROTOCOL_VALUE: &str = "URL Protocol";
const HRESULT_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
const HRESULT_PATH_NOT_FOUND: i32 = 0x8007_0003_u32 as i32;

pub(super) fn previous(scheme: &str, saved: Option<Registration>) -> oneshot::Receiver<Result<Value, String>> {
    let scheme = scheme.to_owned();
    off_thread(move || previous_now(&scheme, saved))
}

fn previous_now(scheme: &str, saved: Option<Registration>) -> Result<Value, String> {
    let base = key_path(scheme);
    let (captured, current_command) = capture(&base)?;
    let saved_previous = saved.as_ref().map_or(Value::Null, |registration| registration.previous.clone());
    let attached = saved.as_ref().and_then(|registration| registration.attached.as_deref()).and_then(Value::as_str);
    match windows_attach_state(&captured, current_command.as_deref().is_some_and(is_our_command), &saved_previous, attached, &windows_protocol_name()) {
        WindowsAttachState::Ours | WindowsAttachState::PreviousUnchanged => Ok(saved_previous),
        WindowsAttachState::Partial => {
            restore_registry(&base, &saved_previous)?;
            Ok(saved_previous)
        }
        WindowsAttachState::Other => serde_json::to_value(captured).map_err(|error| error.to_string()),
    }
}

pub(super) fn attached_identity(_scheme: &str) -> Option<Value> {
    std::env::current_exe().ok().map(|executable| Value::String(windows_protocol_command(&executable)))
}

pub(super) fn attach(scheme: &str) -> oneshot::Receiver<Result<(), String>> {
    let scheme = scheme.to_owned();
    off_thread(move || attach_now(&scheme))
}

fn attach_now(scheme: &str) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let command = windows_protocol_command(&executable);
    let base = key_path(scheme);
    let key = CURRENT_USER.create(&base).map_err(|error| format!("creating {base}: {error}"))?;
    key.set_string("", windows_protocol_name()).map_err(|error| format!("setting {base}: {error}"))?;
    key.set_string(URL_PROTOCOL_VALUE, "").map_err(|error| format!("setting {URL_PROTOCOL_VALUE}: {error}"))?;
    let command_key = CURRENT_USER.create(format!(r"{base}\shell\open\command")).map_err(|error| format!("creating {base}\\shell\\open\\command: {error}"))?;
    command_key.set_string("", command).map_err(|error| format!("setting {base}\\shell\\open\\command: {error}"))?;
    warn_if_user_choice_overrides(scheme);
    Ok(())
}

pub(super) fn detach(scheme: &str, saved: Registration) -> oneshot::Receiver<Result<(), String>> {
    let scheme = scheme.to_owned();
    off_thread(move || detach_now(&scheme, &saved))
}

fn detach_now(scheme: &str, saved: &Registration) -> Result<(), String> {
    let base = key_path(scheme);
    let (captured, current_command) = capture(&base)?;
    let attached = saved.attached.as_deref().and_then(Value::as_str);
    match windows_attach_state(&captured, current_command.as_deref().is_some_and(is_our_command), &saved.previous, attached, &windows_protocol_name()) {
        WindowsAttachState::Ours | WindowsAttachState::Partial => restore_registry(&base, &saved.previous),
        WindowsAttachState::PreviousUnchanged | WindowsAttachState::Other => Ok(()),
    }
}

fn restore_registry(base: &str, previous: &Value) -> Result<(), String> {
    if previous.is_null() {
        return remove_tree(CURRENT_USER, base);
    }
    let previous: RegistryHandler = serde_json::from_value(previous.clone()).map_err(|error| error.to_string())?;
    if !previous.key_existed {
        return remove_tree(CURRENT_USER, base);
    }
    let key = CURRENT_USER.create(base).map_err(|error| format!("opening {base} for restore: {error}"))?;
    restore_value(&key, "", previous.name.as_ref())?;
    restore_value(&key, URL_PROTOCOL_VALUE, previous.url_protocol.as_ref())?;
    match previous.command.as_ref() {
        Some(value) => {
            let command_key = CURRENT_USER.create(format!(r"{base}\shell\open\command")).map_err(|error| format!("creating {base}\\shell\\open\\command: {error}"))?;
            restore_value(&command_key, "", Some(value))?;
        }
        None => {
            match CURRENT_USER.options().read().write().open(format!(r"{base}\shell\open\command")) {
                Ok(command_key) => remove_value(&command_key, "")?,
                Err(error) if is_not_found(error.code().0) => {}
                Err(error) => return Err(format!(r"opening {base}\shell\open\command: {error}")),
            }
        }
    }
    Ok(())
}

fn key_path(scheme: &str) -> String {
    format!(r"Software\Classes\{scheme}")
}

fn warn_if_user_choice_overrides(scheme: &str) {
    let path = format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}\UserChoice");
    let Ok(key) = CURRENT_USER.open(path) else { return };
    let Ok(prog_id) = key.get_string("ProgId") else { return };
    if prog_id.eq_ignore_ascii_case(scheme) {
        return;
    }
    let command_path = format!(r"Software\Classes\{prog_id}\shell\open\command");
    let command = CURRENT_USER
        .open(&command_path)
        .or_else(|_| LOCAL_MACHINE.open(&command_path))
        .ok()
        .and_then(|key| key.get_string("").ok());
    if command.as_deref().is_some_and(is_our_command) {
        return;
    }
    eprintln!("[uriScheme] Windows UserChoice for {scheme} is {prog_id}; change the default app for this protocol in Windows Settings");
}

fn capture(base: &str) -> Result<(RegistryHandler, Option<String>), String> {
    let key = match CURRENT_USER.open(base) {
        Ok(key) => key,
        Err(error) if is_not_found(error.code().0) => return Ok((RegistryHandler::default(), None)),
        Err(error) => return Err(format!("opening {base}: {error}")),
    };
    let command_key = match CURRENT_USER.open(format!(r"{base}\shell\open\command")) {
        Ok(key) => Some(key),
        Err(error) if is_not_found(error.code().0) => None,
        Err(error) => return Err(format!("opening {base}\\shell\\open\\command: {error}")),
    };
    let (command, current_command) = match command_key {
        Some(command_key) => match read_value(&command_key, "")? {
            Some((value, text)) => (Some(value), text),
            None => (None, None),
        },
        None => (None, None),
    };
    Ok((
        RegistryHandler {
            key_existed: true,
            name: read_value(&key, "")?.map(|(value, _)| value),
            url_protocol: read_value(&key, URL_PROTOCOL_VALUE)?.map(|(value, _)| value),
            command,
        },
        current_command,
    ))
}

fn read_value(key: &Key, name: &str) -> Result<Option<(RegistryValue, Option<String>)>, String> {
    let value = match key.get_value(name) {
        Ok(value) => value,
        Err(error) if is_not_found(error.code().0) => return Ok(None),
        Err(error) => return Err(format!("reading {name}: {error}")),
    };
    let text = String::try_from(value.clone()).ok();
    Ok(Some((RegistryValue { kind: u32::from(value.ty()), bytes: value.to_vec() }, text)))
}

fn restore_value(key: &Key, name: &str, value: Option<&RegistryValue>) -> Result<(), String> {
    match value {
        Some(value) => key.set_bytes(name, Type::from(value.kind), &value.bytes).map_err(|error| format!("restoring {name}: {error}")),
        None => remove_value(key, name),
    }
}

fn remove_value(key: &Key, name: &str) -> Result<(), String> {
    match key.remove_value(name) {
        Ok(()) => Ok(()),
        Err(error) if is_not_found(error.code().0) => Ok(()),
        Err(error) => Err(format!("removing {name}: {error}")),
    }
}

fn remove_tree(key: &Key, path: &str) -> Result<(), String> {
    match key.remove_tree(path) {
        Ok(()) => Ok(()),
        Err(error) if is_not_found(error.code().0) => Ok(()),
        Err(error) => Err(format!("removing {path}: {error}")),
    }
}

fn is_not_found(code: i32) -> bool {
    matches!(code, HRESULT_FILE_NOT_FOUND | HRESULT_PATH_NOT_FOUND)
}

fn is_our_command(command: &str) -> bool {
    let Some((registered, arguments)) = command.strip_prefix('"').and_then(|command| command.split_once('"')) else { return false };
    if !arguments.split_whitespace().next().is_some_and(|argument| argument == "--open-url") {
        return false;
    }
    let Ok(executable) = std::env::current_exe() else { return false };
    if executable.as_path() == Path::new(registered) {
        return true;
    }
    same_file::Handle::from_path(registered)
        .ok()
        .zip(same_file::Handle::from_path(executable).ok())
        .is_some_and(|(registered, executable)| registered == executable)
}
