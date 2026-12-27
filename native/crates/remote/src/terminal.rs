//! The terminals of a remote window (remoteTerminalBackend.ts and remoteTerminalChannel.ts over the server's
//! `remoteterminal` channel): the shell runs in the server's pty host, its output comes as `$onProcessDataEvent`, and
//! this side acknowledges every `CHAR_COUNT_ACK_SIZE` characters so the pty host's flow control lets it go on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::ipc::IpcValue;
use crate::management::{Management, RemoteError, Subscription};

/// remoteTerminalChannel.ts `REMOTE_TERMINAL_CHANNEL_NAME`.
pub const CHANNEL: &str = "remoteterminal";
/// terminal.ts `FlowControlConstants.CharCountAckSize`.
pub const CHAR_COUNT_ACK_SIZE: usize = 5000;

/// What a remote process reports.
#[derive(Debug, PartialEq)]
pub enum ProcessEvent {
    /// `onProcessReady`: the shell's pid and cwd on the server.
    Ready { pid: i64, cwd: String },
    /// `onProcessData`, and the replay of a reattached process.
    Data(String),
    /// `onProcessExit`.
    Exit(Option<i32>),
    Disconnected(RemoteError),
}

type Listener = Arc<dyn Fn(ProcessEvent) + Send + Sync>;

/// `IRequestResolveVariablesEvent`: the server's pty host asks the windows to resolve the variables of terminal
/// profile paths (terminalProfiles.ts `getValidatedProfile`, `RequestStore` with a 15 s timeout).
#[derive(Debug, PartialEq)]
pub struct ResolveVariablesRequest {
    pub id: i64,
    pub workspace_id: String,
    pub texts: Vec<String>,
}

type Resolver = Box<dyn Fn(ResolveVariablesRequest) + Send>;

/// The window's terminal backend on the server: its event listens, shared by every remote terminal.
pub struct RemoteTerminals {
    management: Management,
    starting: Mutex<HashMap<i64, i32>>,
    listeners: Arc<Mutex<HashMap<i64, Listener>>>,
    resolver: Arc<Mutex<Option<Resolver>>>,
    _subscriptions: Vec<Subscription>,
}

fn dispatch(listeners: &Mutex<HashMap<i64, Listener>>, id: i64, event: ProcessEvent) {
    // ptyService.ts PersistentTerminalProcess starts (or replays) only on $start, after listen.
    // Ignore late events for disposed terminals and events from other windows.
    let listener = {
        let mut listeners = listeners.lock().unwrap();
        match event {
            ProcessEvent::Exit(_) => listeners.remove(&id),
            _ => listeners.get(&id).cloned(),
        }
    };
    if let Some(listener) = listener {
        listener(event);
    }
}

fn accept_resolved_variables(management: &Management, id: i64, resolved: Vec<String>) {
    management.call_with(CHANNEL, "$acceptPtyHostResolvedVariables", IpcValue::Array(vec![IpcValue::Int(id as i32), IpcValue::Json(Value::from(resolved))]), |result| {
        if let Err(error) = result {
            eprintln!("[remote terminal] {error}");
        }
    });
}

impl RemoteTerminals {
    pub fn new(management: Management) -> Arc<Self> {
        let listeners: Arc<Mutex<HashMap<i64, Listener>>> = Arc::default();
        let waiting = Arc::downgrade(&listeners);
        management.on_failure(move |error| {
            if let Some(listeners) = waiting.upgrade() {
                let pending = std::mem::take(&mut *listeners.lock().unwrap());
                for listener in pending.into_values() {
                    listener(ProcessEvent::Disconnected(error.clone()));
                }
            }
        });
        let listen = |event: &str, parse: fn(&Value) -> Option<ProcessEvent>| {
            let listeners = listeners.clone();
            management.listen(CHANNEL, event, IpcValue::Undefined, move |value| {
                let value = value.into_json();
                let Some(id) = value["id"].as_i64() else { return };
                if let Some(event) = parse(&value["event"]) {
                    dispatch(&listeners, id, event);
                }
            })
        };
        // baseTerminalBackend.ts `onPtyHostRequestResolveVariables`: the window answers; without one yet, the texts as
        // they are, rather than leave the profiles waiting for the timeout.
        let resolver: Arc<Mutex<Option<Resolver>>> = Arc::default();
        let resolve = {
            let (resolver, answering) = (resolver.clone(), management.clone());
            management.listen(CHANNEL, "$onPtyHostRequestResolveVariablesEvent", IpcValue::Undefined, move |value| {
                let value = value.into_json();
                let Some(id) = value["requestId"].as_i64() else { return };
                let texts: Vec<String> = value["originalText"].as_array().into_iter().flatten().map(|text| text.as_str().unwrap_or_default().to_owned()).collect();
                let request = ResolveVariablesRequest { id, workspace_id: value["workspaceId"].as_str().unwrap_or_default().to_owned(), texts };
                match resolver.lock().unwrap().as_ref() {
                    Some(resolver) => resolver(request),
                    None => accept_resolved_variables(&answering, request.id, request.texts),
                }
            })
        };
        let subscriptions = vec![
            resolve,
            listen("$onProcessDataEvent", |event| {
                let data = event.as_str().or_else(|| event["data"].as_str())?;
                Some(ProcessEvent::Data(data.to_owned()))
            }),
            listen("$onProcessReadyEvent", |event| Some(ProcessEvent::Ready { pid: event["pid"].as_i64().unwrap_or_default(), cwd: event["cwd"].as_str().unwrap_or_default().to_owned() })),
            listen("$onProcessExitEvent", |event| Some(ProcessEvent::Exit(event.as_i64().map(|code| code as i32)))),
            listen("$onProcessReplayEvent", |event| {
                let data: String = event["events"].as_array().into_iter().flatten().filter_map(|chunk| chunk["data"].as_str()).collect();
                Some(ProcessEvent::Data(data))
            }),
        ];
        Arc::new(RemoteTerminals { management, starting: Mutex::default(), listeners, resolver, _subscriptions: subscriptions })
    }

    /// The window's answer to the pty host's variable requests; it calls `accept_resolved_variables`.
    pub fn on_resolve_variables(&self, resolver: impl Fn(ResolveVariablesRequest) + Send + 'static) {
        *self.resolver.lock().unwrap() = Some(Box::new(resolver));
    }

    /// Release the window's variable request sender when its backend is replaced.
    pub fn clear_variable_resolver(&self) {
        drop(self.resolver.lock().unwrap().take());
    }

    /// `$acceptPtyHostResolvedVariables(requestId, resolved)`.
    pub fn accept_resolved_variables(&self, id: i64, resolved: Vec<String>) {
        accept_resolved_variables(&self.management, id, resolved);
    }

    fn call(&self, command: &str, args: Vec<IpcValue>) -> Result<Value, RemoteError> {
        Ok(self.management.call(CHANNEL, command, IpcValue::Array(args))?.into_json())
    }

    fn notify(&self, command: &str, args: Vec<IpcValue>) {
        self.management.call_with(CHANNEL, command, IpcValue::Array(args), |result| {
            if let Err(error) = result {
                eprintln!("[remote terminal] {error}");
            }
        });
    }

    /// `$getDefaultSystemShell(os)`.
    pub fn default_system_shell(&self, os: u64) -> Result<String, RemoteError> {
        Ok(self.call("$getDefaultSystemShell", vec![IpcValue::Int(os as i32)])?.as_str().unwrap_or("/bin/sh").to_owned())
    }

    /// `$getProfiles(workspaceId, profiles, defaultProfile, includeDetectedProfiles)`: terminalProfiles.ts
    /// `detectAvailableProfiles` on the server, over the window's `terminal.integrated.profiles.<server os>`.
    pub fn profiles(&self, workspace_id: &str, profiles: &Value, default_profile: &Value, include_detected: bool) -> Result<Vec<Value>, RemoteError> {
        let optional = |value: &Value| if value.is_null() { IpcValue::Undefined } else { IpcValue::Json(value.clone()) };
        let args = vec![IpcValue::String(workspace_id.to_owned()), optional(profiles), optional(default_profile), IpcValue::Json(Value::Bool(include_detected))];
        Ok(self.call("$getProfiles", args)?.as_array().cloned().unwrap_or_default())
    }

    /// `$createProcess(ICreateTerminalProcessArguments)`: the persistent id of a process that has not started yet.
    pub fn create_process(&self, arguments: Value) -> Result<i64, RemoteError> {
        // remoteTerminalChannel.ts passes the arguments object itself, where the other calls take an array.
        let result = self.management.call(CHANNEL, "$createProcess", IpcValue::Json(arguments))?.into_json();
        result["persistentTerminalId"].as_i64().ok_or_else(|| RemoteError { name: "Error".into(), message: "The server created no terminal".into() })
    }

    /// Register before starting the process, including before a replay.
    pub fn listen(&self, id: i64, listener: impl Fn(ProcessEvent) + Send + Sync + 'static) {
        self.listeners.lock().unwrap().insert(id, Arc::new(listener));
    }

    /// Release the caller's startup guard once $start is queued. A concurrent disposal must queue
    /// $shutdown after $start, without waiting for a potentially stalled response.
    pub fn start(&self, id: i64, queued: impl FnOnce()) -> Result<Option<String>, RemoteError> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let request = self.management.call_with(CHANNEL, "$start", IpcValue::Array(vec![IpcValue::Int(id as i32)]), move |result| {
            let _ = sender.send(result);
        });
        self.starting.lock().unwrap().insert(id, request);
        queued();
        let result = receiver.recv().unwrap_or_else(|_| Err(RemoteError { name: "Error".into(), message: "Remote terminal closed".into() }))
            .map(|value| value.into_json()["message"].as_str().map(str::to_owned));
        // A launch error means there may never be an exit event to release the listener.
        let active = self.starting.lock().unwrap().remove(&id).is_some();
        if active && !matches!(result, Ok(None)) {
            self.shutdown(id, true);
        }
        result
    }

    /// Keep the input's reply reservation until the server has processed the request.
    pub fn input(&self, id: i64, data: String, complete: impl FnOnce() + Send + 'static) {
        let args = IpcValue::Array(vec![IpcValue::Int(id as i32), IpcValue::String(data)]);
        self.management.call_with(CHANNEL, "$input", args, move |result| {
            complete();
            if let Err(error) = result {
                eprintln!("[remote terminal] {error}");
            }
        });
    }

    pub fn resize(&self, id: i64, cols: u16, rows: u16) {
        self.notify("$resize", vec![IpcValue::Int(id as i32), IpcValue::Int(cols as i32), IpcValue::Int(rows as i32)]);
    }

    pub fn acknowledge(&self, id: i64, chars: usize) {
        self.notify("$acknowledgeDataEvent", vec![IpcValue::Int(id as i32), IpcValue::Int(chars as i32)]);
    }

    pub fn send_signal(&self, id: i64, signal: &str) {
        self.notify("$sendSignal", vec![IpcValue::Int(id as i32), IpcValue::String(signal.to_owned())]);
    }

    /// `$shutdown(id, immediate)`.
    pub fn shutdown(&self, id: i64, immediate: bool) {
        self.listeners.lock().unwrap().remove(&id);
        let starting = self.starting.lock().unwrap().remove(&id);
        if let Some(request) = starting {
            // Wake the startup worker even if the server never answers $start.
            self.management.cancel(request);
        }
        self.notify("$shutdown", vec![IpcValue::Int(id as i32), IpcValue::Json(json!(immediate))]);
    }

    /// `$getInitialCwd(id)` and `$getCwd(id)`.
    pub fn cwd(&self, id: i64) -> Option<String> {
        self.call("$getCwd", vec![IpcValue::Int(id as i32)]).ok()?.as_str().map(str::to_owned)
    }
}

impl RemoteTerminals {
    /// Runs `executable` with `args` on the server in a pty no one sees, and waits for its exit: its exit code and
    /// output. remoteTerminalChannel.ts has no exec; a feature terminal is how the workbench runs a command there.
    pub fn run(self: &Arc<Self>, executable: &str, args: &[String], cwd: Option<&str>, workspace_id: &str) -> Result<(Option<i32>, String), RemoteError> {
        let arguments = json!({
            "configuration": {},
            "resolvedVariables": {},
            "envVariableCollections": [],
            "shellLaunchConfig": { "executable": executable, "args": args, "env": {}, "useShellEnvironment": true, "isFeatureTerminal": true, "hideFromUser": true },
            "workspaceId": workspace_id,
            "workspaceName": "",
            "workspaceFolders": [],
            "activeWorkspaceFolder": null,
            "shouldPersistTerminal": false,
            "options": { "shellIntegration": { "enabled": false, "suggestEnabled": false, "nonce": "" }, "windowsEnableConpty": false, "windowsUseConptyDll": false },
            "cols": 200,
            "rows": 50,
            "unicodeVersion": "11",
        });
        let mut arguments = arguments;
        // remoteTerminalChannel.ts revives a cwd that is not a string or undefined: `null` is no cwd only when left out.
        if let Some(cwd) = cwd {
            arguments["shellLaunchConfig"]["cwd"] = json!(cwd);
        }
        let id = self.create_process(arguments)?;
        let (sender, receiver) = std::sync::mpsc::channel();
        let output = Arc::new(Mutex::new(String::new()));
        let collected = output.clone();
        let terminals = Arc::downgrade(self);
        self.listen(id, move |event| match event {
            ProcessEvent::Data(data) => {
                if let Some(terminals) = terminals.upgrade() {
                    terminals.acknowledge(id, data.encode_utf16().count());
                }
                collected.lock().unwrap().push_str(&data);
            }
            ProcessEvent::Exit(code) => drop(sender.send(Ok(code))),
            ProcessEvent::Disconnected(error) => drop(sender.send(Err(error))),
            ProcessEvent::Ready { .. } => {}
        });
        if let Some(message) = self.start(id, || {})? {
            return Err(RemoteError { name: "Error".into(), message });
        }
        let code = receiver.recv().map_err(|_| RemoteError { name: "Error".into(), message: "Remote terminal closed".into() })??;
        let output = std::mem::take(&mut *output.lock().unwrap());
        Ok((code, output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{Address, Client};
    use crate::ipc::{self, Incoming};
    use crate::protocol::{Event, Protocol};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    /// A server's side of a management connection: the handshake, then its `ChannelServer`'s `Initialize`.
    fn accept(listener: &TcpListener) -> (Protocol, Receiver<Event>) {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let n = socket.read(&mut chunk).unwrap();
            request.extend_from_slice(&chunk[..n]);
        }
        socket.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();
        let (protocol, events) = Protocol::new(socket, &[]).unwrap();
        let Event::Control(_) = events.recv().unwrap() else { panic!("auth") };
        protocol.send_control(json!({ "type": "sign", "data": "to-sign", "signedData": "x" }).to_string().into_bytes());
        let Event::Control(_) = events.recv().unwrap() else { panic!("connectionType") };
        protocol.send_control(json!({ "type": "ok" }).to_string().into_bytes());
        protocol.send(ipc::message(vec![IpcValue::Int(ipc::RESPONSE_INITIALIZE)], &IpcValue::Undefined));
        (protocol, events)
    }

    /// The next IPC message of the window that `matches`.
    fn next(events: &Receiver<Event>, matches: impl Fn(&Incoming) -> bool) -> Incoming {
        loop {
            let Event::Message(data) = events.recv_timeout(Duration::from_secs(5)).expect("a message from the window") else { continue };
            match Incoming::parse(&data) {
                Ok(message) if matches(&message) => return message,
                _ => {}
            }
        }
    }

    #[test]
    fn remote_disposal_can_shutdown_after_start_is_queued_before_the_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address { host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), connection_token: Some("test-token".into()) };
        let server = std::thread::spawn(move || {
            let (protocol, events) = accept(&listener);
            let start = next(&events, |message| message.int(0) == Some(ipc::REQUEST_PROMISE));
            assert_eq!(start.string(3), Some("$start"));
            let cancel = next(&events, |message| message.int(0) == Some(ipc::REQUEST_PROMISE_CANCEL));
            assert_eq!(cancel.int(1), start.int(1));
            let stop = next(&events, |message| message.int(0) == Some(ipc::REQUEST_PROMISE));
            assert_eq!(stop.string(3), Some("$shutdown"));
            let request = stop.int(1).unwrap();
            assert_eq!(stop.body.into_json(), json!([7, true]));
            protocol.send(ipc::message(vec![IpcValue::Int(ipc::RESPONSE_PROMISE_SUCCESS), IpcValue::Int(request)], &IpcValue::Undefined));
            protocol.close();
        });
        let management = Management::connect(address, Client::default(), "wsl+test", "client").unwrap();
        let terminals = RemoteTerminals::new(management.clone());
        terminals.listen(7, |_| {});
        assert_eq!(terminals.start(7, || terminals.shutdown(7, true)).unwrap_err().name, "Canceled");
        assert!(terminals.starting.lock().unwrap().is_empty());
        assert!(terminals.listeners.lock().unwrap().is_empty());
        server.join().unwrap();
        management.close();
    }

    /// Run a hidden terminal through the real IPC client. Once $start succeeds there is no outstanding
    /// call to fail, so only disposing the listener can release the worker on disconnect.
    #[test]
    fn remote_run_releases_listeners_after_exit_launch_errors_and_disconnect() {
        for outcome in ["exit", "launch error", "rpc error", "disconnect"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = Address { host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), connection_token: Some("test-token".into()) };
            let server = std::thread::spawn(move || {
                let (protocol, events) = accept(&listener);
                let exit = next(&events, |message| message.string(3) == Some("$onProcessExitEvent"));
                let create = next(&events, |message| message.string(3) == Some("$createProcess"));
                let reply = |kind, id, value| protocol.send(ipc::message(vec![IpcValue::Int(kind), IpcValue::Int(id)], &IpcValue::Json(value)));
                reply(ipc::RESPONSE_PROMISE_SUCCESS, create.int(1).unwrap(), json!({ "persistentTerminalId": 7 }));
                let start = next(&events, |message| message.string(3) == Some("$start"));
                let id = start.int(1).unwrap();
                match outcome {
                    "launch error" => reply(ipc::RESPONSE_PROMISE_SUCCESS, id, json!({ "message": outcome })),
                    "rpc error" => reply(ipc::RESPONSE_PROMISE_ERROR, id, json!({ "message": outcome })),
                    _ => reply(ipc::RESPONSE_PROMISE_SUCCESS, id, Value::Null),
                }
                if outcome == "exit" {
                    reply(ipc::RESPONSE_EVENT_FIRE, exit.int(1).unwrap(), json!({ "id": 7, "event": 42 }));
                }
                if outcome == "disconnect" {
                    protocol.close();
                } else {
                    // Keep the connection open until the caller checks listener cleanup.
                    while !matches!(events.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Disconnect | Event::SocketClosed) {}
                    protocol.close();
                }
            });
            let management = Management::connect(address, Client::default(), "wsl+test", "client").unwrap();
            let terminals = RemoteTerminals::new(management.clone());
            let (sender, result) = channel();
            let worker = terminals.clone();
            std::thread::spawn(move || drop(sender.send(worker.run("sh", &[], None, "workspace"))));
            let result = result.recv_timeout(Duration::from_secs(5)).expect("hidden terminal completed");
            match outcome {
                "exit" => assert_eq!(result.unwrap(), (Some(42), String::new())),
                "disconnect" => assert!(result.is_err()),
                _ => assert_eq!(result.unwrap_err().message, outcome),
            }
            assert!(terminals.listeners.lock().unwrap().is_empty(), "{outcome}");
            management.close();
            server.join().unwrap();
        }
    }

    /// The pty host asks for the variables of profile paths, and reads the window's answer.
    fn ask_to_resolve(answer_after: Receiver<()>) -> (std::thread::JoinHandle<(String, Value)>, Address) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address { host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), connection_token: Some("test-token".into()) };
        let server = std::thread::spawn(move || {
            let (protocol, events) = accept(&listener);
            let listen = next(&events, |message| message.int(0) == Some(ipc::REQUEST_EVENT_LISTEN) && message.string(3) == Some("$onPtyHostRequestResolveVariablesEvent"));
            assert_eq!(listen.string(2), Some(CHANNEL));
            answer_after.recv().unwrap();
            let request = json!({ "requestId": 7, "workspaceId": "ssh-remote+host", "originalText": ["${env:HOME}/bin/fish", "bash"] });
            protocol.send(ipc::message(vec![IpcValue::Int(ipc::RESPONSE_EVENT_FIRE), IpcValue::Int(listen.int(1).unwrap())], &IpcValue::Json(request)));
            let accept = next(&events, |message| message.int(0) == Some(ipc::REQUEST_PROMISE));
            (accept.string(3).unwrap_or_default().to_owned(), accept.body.into_json())
        });
        (server, address)
    }

    /// baseTerminalBackend.ts `onPtyHostRequestResolveVariables`: the window resolves what the pty host asks and
    /// answers with `$acceptPtyHostResolvedVariables`, so `$getProfiles` does not wait for the 15 s timeout.
    #[test]
    fn the_window_answers_the_pty_hosts_variable_requests() {
        let (go, answer_after) = channel();
        let (server, address) = ask_to_resolve(answer_after);
        let management = Management::connect(address, Client::default(), "ssh-remote+host", "client").unwrap();
        let terminals = RemoteTerminals::new(management);
        let (asked, requests) = channel();
        let answering = terminals.clone();
        terminals.on_resolve_variables(move |request| {
            let resolved = request.texts.iter().map(|text| text.replace("${env:HOME}", "/home/me")).collect();
            answering.accept_resolved_variables(request.id, resolved);
            drop(asked.send(request));
        });
        go.send(()).unwrap();
        let (command, args) = server.join().unwrap();
        assert_eq!(command, "$acceptPtyHostResolvedVariables");
        assert_eq!(args, json!([7, ["/home/me/bin/fish", "bash"]]));
        let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(request, ResolveVariablesRequest { id: 7, workspace_id: "ssh-remote+host".into(), texts: vec!["${env:HOME}/bin/fish".into(), "bash".into()] });
    }

    /// Before the window listens, the texts go back as they are.
    #[test]
    fn without_a_window_the_variables_go_back_unresolved() {
        let (go, answer_after) = channel();
        let (server, address) = ask_to_resolve(answer_after);
        let management = Management::connect(address, Client::default(), "ssh-remote+host", "client").unwrap();
        let _terminals = RemoteTerminals::new(management);
        go.send(()).unwrap();
        let (command, args) = server.join().unwrap();
        assert_eq!(command, "$acceptPtyHostResolvedVariables");
        assert_eq!(args, json!([7, ["${env:HOME}/bin/fish", "bash"]]));
    }
}
