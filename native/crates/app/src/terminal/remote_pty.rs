//! A terminal process on the server of a remote window (remoteTerminalBackend.ts `RemotePty`): created and started off
//! the window's thread, its output and exit sent as the local pty's events, input and resizes queued until the server
//! named the process.

use std::sync::{Arc, Mutex};

use futures::channel::mpsc::UnboundedSender;
use remote::terminal::{ProcessEvent, RemoteTerminals};
use super::flow_control::{FlowControl, Input};
use serde_json::{Value, json};

use super::ShellLaunchConfig;
use super::pty::PtyEvent;

/// What every remote terminal of a window shares: the backend and the workspace the server resolves the launch in
/// (`ICreateTerminalProcessArguments` without the process's own fields).
pub struct RemoteTerminalContext {
    pub terminals: Arc<RemoteTerminals>,
    /// The server's `OperatingSystem`, for `$getDefaultSystemShell`.
    pub os: u64,
    pub workspace_id: String,
    pub workspace_name: String,
    /// `IWorkspaceFolderData[]` with `vscode-remote` uris.
    pub workspace_folders: Vec<Value>,
    /// `ICompleteTerminalConfiguration`.
    pub configuration: Value,
    pub shell_integration: bool,
}

#[derive(Default)]
struct State {
    id: Option<i64>,
    started: bool,
    disposed: bool,
    pending_input: String,
    pending_cost: usize,
    pending_resize: Option<(u16, u16)>,
    exited: bool,
}

pub struct RemotePty {
    context: Arc<RemoteTerminalContext>,
    state: Arc<Mutex<State>>,
}

/// Keeps remote POSIX cwd strings formatted with forward slashes and free of Windows drive prefixes.
fn remote_posix_cwd(cwd: &std::path::Path) -> String {
    let raw = cwd.to_string_lossy();
    let bytes = raw.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\') {
        return raw[2..].replace('\\', "/");
    }
    // A rooted Windows path can lack a drive. Backslashes inside POSIX paths are literal.
    if raw.starts_with('\\') {
        return raw.replace('\\', "/");
    }
    raw.into_owned()
}

impl RemotePty {
    /// remoteTerminalBackend.ts `createProcess` then `RemotePty.start`. An empty executable is the server's default
    /// shell (terminalProfileResolverService.ts `getDefaultShell` of the remote OS).
    pub fn spawn(context: Arc<RemoteTerminalContext>, launch: &ShellLaunchConfig, cols: u16, rows: u16, events: UnboundedSender<PtyEvent>, flow: Arc<FlowControl>) -> RemotePty {
        let state = Arc::new(Mutex::new(State::default()));
        let pty = RemotePty { context: context.clone(), state: state.clone() };
        let executable = launch.executable.to_string_lossy().into_owned();
        let args = launch.args.clone();
        let cwd = remote_posix_cwd(&launch.cwd);
        let name = launch.name.clone();
        let strict_env = launch.strict_env;
        // terminalProcess.ts adds VSCODE_NONCE even without injection when a nonce is supplied.
        let nonce = if strict_env { String::new() } else { launch.nonce.clone() };
        let env = launch.env.clone();
        let launch_arguments = launch.remote_arguments.clone();
        std::thread::Builder::new()
            .name("remote-pty".into())
            .spawn(move || {
                let failed = |message: String| {
                    let mut state = state.lock().unwrap();
                    if state.exited || state.disposed {
                        return;
                    }
                    state.exited = true;
                    drop(state);
                    let _ = events.unbounded_send(PtyEvent::Data(format!("\x1b[31m{message}\x1b[0m\r\n").into_bytes()));
                    let _ = events.unbounded_send(PtyEvent::Exit(Some(1)));
                };
                let terminals = &context.terminals;
                let executable = match executable.is_empty() {
                    true => match terminals.default_system_shell(context.os) {
                        Ok(shell) => shell,
                        Err(error) => return failed(format!("The terminal process failed to launch: {error}")),
                    },
                    false => executable,
                };
                if state.lock().unwrap().disposed {
                    return;
                }
                let active = context.workspace_folders.first().cloned().unwrap_or(Value::Null);
                let arguments = json!({
                    "configuration": if launch_arguments["configuration"].is_object() { &launch_arguments["configuration"] } else { &context.configuration },
                    "resolvedVariables": {},
                    "envVariableCollections": if launch_arguments["envVariableCollections"].is_array() { launch_arguments["envVariableCollections"].clone() } else { json!([]) },
                    "shellLaunchConfig": { "name": name, "executable": executable, "args": args, "env": env, "strictEnv": strict_env, "useShellEnvironment": !strict_env },
                    "workspaceId": context.workspace_id,
                    "workspaceName": context.workspace_name,
                    "workspaceFolders": context.workspace_folders,
                    "activeWorkspaceFolder": active,
                    "shouldPersistTerminal": false,
                    "options": { "shellIntegration": { "enabled": context.shell_integration && !strict_env, "suggestEnabled": false, "nonce": nonce }, "windowsEnableConpty": false, "windowsUseConptyDll": false },
                    "cols": cols,
                    "rows": rows,
                    "unicodeVersion": "11",
                });
                let mut arguments = arguments;
                // remoteTerminalChannel.ts revives a cwd that is not a string or undefined: no cwd is left out.
                if !cwd.is_empty() {
                    arguments["shellLaunchConfig"]["cwd"] = json!(cwd);
                }
                let id = match terminals.create_process(arguments) {
                    Ok(id) => id,
                    Err(error) => return failed(format!("The terminal process failed to launch: {error}")),
                };
                // Publish the id before $start so disposal can interrupt even a stalled startup.
                let mut startup = state.lock().unwrap();
                if startup.disposed {
                    drop(startup);
                    terminals.shutdown(id, true);
                    return;
                }
                startup.id = Some(id);
                flow.remote_process(terminals, id);
                let output = flow.clone();
                let backend = Arc::downgrade(terminals);
                let listener_events = events.clone();
                let listener_state = state.clone();
                terminals.listen(id, move |event| match event {
                    ProcessEvent::Data(data) => {
                        if !output.send_remote(&listener_events, data.into_bytes()) {
                            listener_state.lock().unwrap().exited = true;
                            let _ = listener_events.unbounded_send(PtyEvent::Exit(Some(1)));
                            if let Some(backend) = backend.upgrade() {
                                backend.shutdown(id, true);
                            }
                        }
                    }
                    ProcessEvent::Ready { pid, .. } => drop(listener_events.unbounded_send(PtyEvent::Ready(pid as i32))),
                    ProcessEvent::Exit(code) => {
                        listener_state.lock().unwrap().exited = true;
                        let _ = listener_events.unbounded_send(PtyEvent::Exit(code));
                    }
                    ProcessEvent::Disconnected(_) => {
                        listener_state.lock().unwrap().exited = true;
                        let _ = listener_events.unbounded_send(PtyEvent::Exit(Some(1)));
                    }
                });
                match terminals.start(id, || drop(startup)) {
                    Ok(None) => {}
                    Ok(Some(message)) => return failed(message),
                    Err(error) => return failed(format!("The terminal process failed to launch: {error}")),
                }
                let mut state = state.lock().unwrap();
                if state.disposed || state.exited {
                    return;
                }
                state.started = true;
                if !state.pending_input.is_empty() {
                    let cost = std::mem::take(&mut state.pending_cost);
                    terminals.input(id, std::mem::take(&mut state.pending_input), move || flow.finish_remote_input(cost));
                }
                if let Some((cols, rows)) = state.pending_resize.take() {
                    terminals.resize(id, cols, rows);
                }
            })
            .expect("spawn the remote pty thread");
        pty
    }

    pub(super) fn write(&mut self, data: &[u8], source: Input, flow: &Arc<FlowControl>) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.disposed || state.exited {
            return false;
        }
        let text = String::from_utf8_lossy(data);
        let Some(cost) = flow.reserve_remote_input(text.len(), source) else { return false };
        if let Some(id) = state.id.filter(|_| state.started) {
            drop(state);
            let flow = flow.clone();
            self.context.terminals.input(id, text.into_owned(), move || flow.finish_remote_input(cost));
        } else {
            state.pending_input.push_str(&text);
            state.pending_cost += cost;
        }
        true
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let mut state = self.state.lock().unwrap();
        match state.id.filter(|_| state.started) {
            Some(id) => self.context.terminals.resize(id, cols, rows),
            None => state.pending_resize = Some((cols, rows)),
        }
    }

    /// node-pty `kill(signal)` of the remote shell: `$sendSignal` with the signal's name, SIGHUP as a shutdown.
    pub fn kill(&self, signal: i32) {
        let Some(id) = self.state.lock().unwrap().id else { return };
        let name = match signal {
            2 => "SIGINT",
            15 => "SIGTERM",
            9 => "SIGKILL",
            _ => return self.context.terminals.shutdown(id, true),
        };
        self.context.terminals.send_signal(id, name);
    }
}

impl Drop for RemotePty {
    fn drop(&mut self) {
        let shutdown = {
            let mut state = self.state.lock().unwrap();
            state.disposed = true;
            state.id.filter(|_| !state.exited)
        };
        if let Some(id) = shutdown {
            self.context.terminals.shutdown(id, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::remote_posix_cwd;
    use std::path::Path;

    #[test]
    fn remote_cwd_stays_posix_on_windows() {
        assert_eq!(remote_posix_cwd(Path::new("/home/rscode/workspace/sample-project")), "/home/rscode/workspace/sample-project");
        assert_eq!(remote_posix_cwd(Path::new(r"\home\rscode\workspace\한글 테스트 폴더")), "/home/rscode/workspace/한글 테스트 폴더");
        assert_eq!(remote_posix_cwd(Path::new("C:/home/rscode/workspace")), "/home/rscode/workspace");
        assert_eq!(remote_posix_cwd(Path::new(r"/home/user/a\b")), r"/home/user/a\b");
        assert_eq!(remote_posix_cwd(Path::new(r"relative\name")), r"relative\name");
        assert_eq!(remote_posix_cwd(Path::new("")), "");
    }
}
