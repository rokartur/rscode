//! The management connection of a remote window (remoteAgentConnection.ts `ManagementPersistentConnection`): the IPC
//! client of ipc.net.ts `Client` on a `PersistentProtocol` (its first message is the connection context, then both
//! sides' `ChannelServer` send `Initialize`), the calls and event listens of ipc.ts `ChannelClient`, and the reconnecting
//! loop of `PersistentConnection._runReconnectingLoop` with its state events. The calls of a lost connection wait for the
//! reconnection; a permanent failure fails them.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::connection::{self, Address, Client, ConnectionType, SharedAddress};
use crate::ipc::{self, Incoming, IpcValue};
use crate::protocol::{Event, Protocol};

/// An error a call ended with: the server's `Error` (`name`, `message`) or the connection's.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteError {
    pub name: String,
    pub message: String,
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RemoteError {}

impl RemoteError {
    fn connection(message: impl Into<String>) -> Self {
        RemoteError { name: "Error".into(), message: message.into() }
    }
}

/// `RSCODE_REMOTE_TRACE=1` logs every call and answer of the management connection (ipc.ts `IIPCLogger`).
fn tracing() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("RSCODE_REMOTE_TRACE").is_some())
}

/// `PersistentConnectionEvent`.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionEvent {
    ConnectionLost { millis_since_last_incoming_data: u64 },
    ReconnectionWait { seconds: u64 },
    ReconnectionRunning { attempt: u32 },
    ConnectionGain { attempt: u32 },
    ReconnectionPermanentFailure { message: String },
}

type Callback = Box<dyn FnOnce(Result<IpcValue, RemoteError>) + Send>;
type Listener = Arc<dyn Fn(IpcValue) + Send + Sync>;

#[derive(Default)]
struct ClientState {
    next_id: i32,
    /// `ChannelClient.state`: requests wait for the server's `Initialize`.
    initialized: bool,
    queued: Vec<Vec<u8>>,
    pending: HashMap<i32, Callback>,
    listeners: HashMap<i32, Listener>,
    failed: Option<String>,
    on_failure: Vec<Box<dyn FnOnce(RemoteError) + Send>>,
}

struct Inner {
    protocol: Protocol,
    state: Mutex<ClientState>,
    on_event: Mutex<Vec<Box<dyn Fn(&ConnectionEvent) + Send>>>,
}

/// A management connection; clones share it. Dropping the last clone does not close it: `close` does.
#[derive(Clone)]
pub struct Management {
    inner: Arc<Inner>,
    pub reconnection_token: Arc<str>,
    /// Where it reconnects to, which a new resolve of the authority replaces.
    pub address: SharedAddress,
}

/// `PersistentConnection._runReconnectingLoop`'s waits, in seconds, by attempt.
const RECONNECT_WAITS: [u64; 9] = [0, 5, 5, 10, 10, 10, 10, 10, 30];
/// `ProtocolConstants.ReconnectionGraceTime`.
const RECONNECTION_GRACE_TIME: Duration = Duration::from_secs(3 * 60 * 60);

impl Management {
    /// `connectRemoteAgentManagement`: up to five attempts (`createInitialConnection`).
    pub fn connect(address: Address, client: Client, remote_authority: &str, client_id: &str) -> anyhow::Result<Management> {
        let mut last_error = None;
        let address = connection::AddressProvider::new(address);
        for attempt in 1..=5 {
            match Self::connect_once(&address, &client, remote_authority, client_id) {
                Ok(management) => return Ok(management),
                Err(error) => {
                    eprintln!("[remote-connection][attempt {attempt}] An error occurred in initial connection: {error:#}");
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no connection")))
    }

    fn connect_once(address: &SharedAddress, client: &Client, remote_authority: &str, client_id: &str) -> anyhow::Result<Management> {
        let current = address.current();
        let connected = connection::connect(&current, client, ConnectionType::Management, None)?;
        let protocol = connected.protocol;
        // ipc.net.ts `Client`: the context first, then this side's `ChannelServer` says `Initialize`.
        let mut context = Vec::new();
        ipc::serialize(&mut context, &IpcValue::Json(json!({ "remoteAuthority": remote_authority, "clientId": client_id })));
        protocol.send(context);
        protocol.send(ipc::message(vec![IpcValue::Int(ipc::RESPONSE_INITIALIZE)], &IpcValue::Undefined));
        let inner = Arc::new(Inner { protocol, state: Mutex::new(ClientState::default()), on_event: Mutex::new(Vec::new()) });
        let management = Management { inner: inner.clone(), reconnection_token: connected.reconnection_token.clone().into(), address: address.clone() };
        let reconnect = Reconnect { address: address.clone(), client: client.clone(), token: connected.reconnection_token };
        let events = connected.events;
        let buffered = connected.buffered;
        std::thread::Builder::new().name("remote-management".into()).spawn(move || dispatch(inner, events, buffered, reconnect))?;
        Ok(management)
    }

    /// Listens to `ConnectionEvent`s (`onDidStateChange`).
    pub fn on_event(&self, listener: impl Fn(&ConnectionEvent) + Send + 'static) {
        self.inner.on_event.lock().unwrap().push(Box::new(listener));
    }

    fn send_or_queue(&self, state: &mut ClientState, data: Vec<u8>) {
        if state.initialized {
            self.inner.protocol.send(data);
        } else {
            state.queued.push(data);
        }
    }

    /// `ChannelClient.requestPromise`, answered through `callback` on the connection's thread. Returns the request id,
    /// which `cancel` takes.
    pub fn call_with(&self, channel: &str, command: &str, arg: IpcValue, callback: impl FnOnce(Result<IpcValue, RemoteError>) + Send + 'static) -> i32 {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(failure) = state.failed.clone() {
            drop(state);
            callback(Err(RemoteError::connection(failure)));
            return -1;
        }
        let id = state.next_id;
        state.next_id += 1;
        if tracing() {
            eprintln!("[remote-ipc] -> {id} {channel}.{command}");
        }
        state.pending.insert(id, Box::new(callback));
        let data = ipc::message(vec![IpcValue::Int(ipc::REQUEST_PROMISE), IpcValue::Int(id), IpcValue::String(channel.into()), IpcValue::String(command.into())], &arg);
        self.send_or_queue(&mut state, data);
        id
    }

    /// A call that waits for its answer on this thread.
    pub fn call(&self, channel: &str, command: &str, arg: IpcValue) -> Result<IpcValue, RemoteError> {
        let (sender, receiver) = channel_pair();
        self.call_with(channel, command, arg, move |result| {
            let _ = sender.send(result);
        });
        receiver.recv().unwrap_or_else(|_| Err(RemoteError::connection("Connection closed")))
    }

    /// `PromiseCancel`: the server stops the request; its callback gets a `Canceled` error now.
    pub fn cancel(&self, id: i32) {
        let mut state = self.inner.state.lock().unwrap();
        let Some(callback) = state.pending.remove(&id) else { return };
        let data = ipc::message(vec![IpcValue::Int(ipc::REQUEST_PROMISE_CANCEL), IpcValue::Int(id)], &IpcValue::Undefined);
        self.send_or_queue(&mut state, data);
        drop(state);
        callback(Err(RemoteError { name: "Canceled".into(), message: "Canceled".into() }));
    }

    /// `ChannelClient.requestEvent`'s first listener: `EventListen`, and `EventDispose` when the subscription goes.
    pub fn listen(&self, channel: &str, event: &str, arg: IpcValue, listener: impl Fn(IpcValue) + Send + Sync + 'static) -> Subscription {
        let mut state = self.inner.state.lock().unwrap();
        let id = state.next_id;
        state.next_id += 1;
        state.listeners.insert(id, Arc::new(listener));
        let data = ipc::message(vec![IpcValue::Int(ipc::REQUEST_EVENT_LISTEN), IpcValue::Int(id), IpcValue::String(channel.into()), IpcValue::String(event.into())], &arg);
        self.send_or_queue(&mut state, data);
        Subscription { management: self.clone(), id }
    }

    fn unlisten(&self, id: i32) {
        let mut state = self.inner.state.lock().unwrap();
        if state.listeners.remove(&id).is_none() {
            return;
        }
        let data = ipc::message(vec![IpcValue::Int(ipc::REQUEST_EVENT_DISPOSE), IpcValue::Int(id)], &IpcValue::Undefined);
        self.send_or_queue(&mut state, data);
    }

    /// `PersistentConnection.dispose`: Disconnect, then the socket closes; calls in flight fail.
    pub fn close(&self) {
        self.inner.protocol.close();
        fail_all(&self.inner, "Connection closed");
    }

    /// Notify backends waiting for subscribed events when no more can arrive, including on local close.
    pub(crate) fn on_failure(&self, callback: impl FnOnce(RemoteError) + Send + 'static) {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(message) = state.failed.clone() {
            drop(state);
            callback(RemoteError::connection(message));
        } else {
            state.on_failure.push(Box::new(callback));
        }
    }

    pub fn is_failed(&self) -> bool {
        self.inner.state.lock().unwrap().failed.is_some()
    }

    /// Drops the socket as a network failure would, for the reconnection's checks.
    pub fn drop_socket_for_test(&self) {
        self.inner.protocol.drop_socket();
    }
}

fn channel_pair<T>() -> (Sender<T>, Receiver<T>) {
    channel()
}

/// An event listen; dropping it disposes it (`EventDispose`).
pub struct Subscription {
    management: Management,
    id: i32,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.management.unlisten(self.id);
    }
}

struct Reconnect {
    address: SharedAddress,
    client: Client,
    token: String,
}

fn emit(inner: &Inner, event: ConnectionEvent) {
    for listener in inner.on_event.lock().unwrap().iter() {
        listener(&event);
    }
}

fn fail_all(inner: &Inner, message: &str) {
    let mut state = inner.state.lock().unwrap();
    state.failed.get_or_insert_with(|| message.to_owned());
    let pending: Vec<Callback> = state.pending.drain().map(|(_, callback)| callback).collect();
    let listeners = std::mem::take(&mut state.listeners);
    let on_failure = std::mem::take(&mut state.on_failure);
    drop(state);
    drop(listeners);
    for callback in on_failure {
        callback(RemoteError::connection(message));
    }
    for callback in pending {
        callback(Err(RemoteError::connection(message)));
    }
}

fn dispatch(inner: Arc<Inner>, events: Receiver<Event>, buffered: Vec<Event>, reconnect: Reconnect) {
    let mut backlog: std::collections::VecDeque<Event> = buffered.into();
    loop {
        let event = match backlog.pop_front() {
            Some(event) => event,
            None => match events.recv() {
                Ok(event) => event,
                Err(_) => return,
            },
        };
        match event {
            Event::Message(data) => receive(&inner, &data),
            Event::Control(_) => {}
            Event::Disconnect => {
                emit(&inner, ConnectionEvent::ReconnectionPermanentFailure { message: "The remote server disconnected".into() });
                fail_all(&inner, "The remote server disconnected");
                inner.protocol.close();
                return;
            }
            Event::SocketClosed => {
                if inner.protocol.is_closed() {
                    return;
                }
                match reconnecting_loop(&inner, &events, &reconnect) {
                    Ok(more) => backlog.extend(more),
                    Err(message) => {
                        emit(&inner, ConnectionEvent::ReconnectionPermanentFailure { message: message.clone() });
                        fail_all(&inner, &message);
                        inner.protocol.close();
                        return;
                    }
                }
            }
        }
    }
}

/// `_runReconnectingLoop`: wait, try, until the server takes the token again, refuses it, or the grace time ends.
fn reconnecting_loop(inner: &Inner, events: &Receiver<Event>, reconnect: &Reconnect) -> Result<Vec<Event>, String> {
    let started = Instant::now();
    emit(inner, ConnectionEvent::ConnectionLost { millis_since_last_incoming_data: inner.protocol.millis_since_last_incoming_data() });
    let mut attempt: u32 = 0;
    loop {
        let wait = RECONNECT_WAITS[(attempt as usize).min(RECONNECT_WAITS.len() - 1)];
        attempt += 1;
        if wait > 0 {
            emit(inner, ConnectionEvent::ReconnectionWait { seconds: wait });
            std::thread::sleep(Duration::from_secs(wait));
        }
        if inner.protocol.is_closed() {
            return Err("Connection closed".into());
        }
        emit(inner, ConnectionEvent::ReconnectionRunning { attempt });
        // `getAddress`: the window resolves the authority again for each attempt.
        let address = reconnect.address.get_address_again(connection::CONNECT_TIMEOUT);
        match connection::reconnect(&inner.protocol, events, &address, &reconnect.client, &reconnect.token, ConnectionType::Management, None) {
            Ok(buffered) => {
                emit(inner, ConnectionEvent::ConnectionGain { attempt });
                return Ok(buffered);
            }
            Err(error) if error.permanent => return Err(error.message),
            Err(error) => {
                eprintln!("[remote-connection][Management][reconnect attempt {attempt}] {error}");
                if started.elapsed() > RECONNECTION_GRACE_TIME {
                    return Err(format!("The reconnection grace time ran out: {error}"));
                }
            }
        }
    }
}

fn receive(inner: &Inner, data: &[u8]) {
    let Ok(message) = Incoming::parse(data) else { return };
    match message.int(0) {
        Some(ipc::RESPONSE_INITIALIZE) => {
            let mut state = inner.state.lock().unwrap();
            if state.initialized {
                return;
            }
            state.initialized = true;
            for data in std::mem::take(&mut state.queued) {
                inner.protocol.send(data);
            }
        }
        Some(kind @ (ipc::RESPONSE_PROMISE_SUCCESS | ipc::RESPONSE_PROMISE_ERROR | ipc::RESPONSE_PROMISE_ERROR_OBJ)) => {
            let Some(id) = message.int(1) else { return };
            let Some(callback) = inner.state.lock().unwrap().pending.remove(&id) else { return };
            if tracing() {
                match kind {
                    ipc::RESPONSE_PROMISE_SUCCESS => eprintln!("[remote-ipc] <- {id} ok"),
                    _ => {
                        let body = message.body.clone().into_json();
                        let name = body["name"].as_str().unwrap_or("Error");
                        let msg = body["message"].as_str().unwrap_or_default();
                        eprintln!("[remote-ipc] <- {id} error {name}: {msg}");
                    }
                }
            }
            let result = match kind {
                ipc::RESPONSE_PROMISE_SUCCESS => Ok(message.body),
                ipc::RESPONSE_PROMISE_ERROR => {
                    let error = message.body.into_json();
                    Err(RemoteError { name: error["name"].as_str().unwrap_or("Error").to_owned(), message: error["message"].as_str().unwrap_or_default().to_owned() })
                }
                _ => Err(RemoteError { name: "Error".into(), message: match message.body.into_json() {
                    Value::String(text) => text,
                    other => other.to_string(),
                } }),
            };
            callback(result);
        }
        Some(ipc::RESPONSE_EVENT_FIRE) => {
            let Some(id) = message.int(1) else { return };
            let listener = inner.state.lock().unwrap().listeners.get(&id).cloned();
            if let Some(listener) = listener {
                listener(message.body);
            }
        }
        // The server's `ChannelClient` asks this side's channels, which serve none: `Unknown channel`, as an unknown
        // one ends after `ChannelServer`'s timeout.
        Some(ipc::REQUEST_PROMISE) => {
            let Some(id) = message.int(1) else { return };
            let error = IpcValue::Json(json!({ "message": format!("Unknown channel: {}", message.string(2).unwrap_or_default()), "name": "Unknown channel", "stack": Value::Null }));
            inner.protocol.send(ipc::message(vec![IpcValue::Int(ipc::RESPONSE_PROMISE_ERROR), IpcValue::Int(id)], &error));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, FrameReader, FrameType, encode_frame};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Deterministic offline replay of a full management wire transcript (adapted from PR #277's transcript concept):
    /// HTTP upgrade -> auth/sign/connectionType/ok -> IPC context + Initialize both ways ->
    /// `remoteextensionsenvironment.getEnvironmentData` with Unicode POSIX paths -> Disconnect.
    #[test]
    fn replays_management_wire_transcript_offline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut req_buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                req_buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let request = String::from_utf8_lossy(&req_buf[..header_end]).into_owned();
            assert!(request.starts_with("GET ws://localhost/stable-deadbeef?reconnectionToken="));
            assert!(request.contains("skipWebSocketFrames=true"));
            socket.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();

            let mut reader = FrameReader::default();
            reader.push(&req_buf[header_end..]);
            let mut read_frame = |socket: &mut std::net::TcpStream, reader: &mut FrameReader| -> Frame {
                loop {
                    if let Some(frame) = reader.next_frame().unwrap() {
                        if frame.kind == FrameType::Ack || frame.kind == FrameType::KeepAlive {
                            continue;
                        }
                        return frame;
                    }
                    let n = socket.read(&mut chunk).unwrap();
                    assert!(n > 0, "unexpected EOF waiting for frame");
                    reader.push(&chunk[..n]);
                }
            };
            let send_frame = |socket: &mut std::net::TcpStream, kind: FrameType, id: u32, ack: u32, data: Vec<u8>| {
                let mut out = Vec::new();
                encode_frame(&Frame { kind, id, ack, data }, &mut out);
                socket.write_all(&out).unwrap();
            };

            let auth_frame = read_frame(&mut socket, &mut reader);
            assert_eq!(auth_frame.kind, FrameType::Control);
            let auth: Value = serde_json::from_slice(&auth_frame.data).unwrap();
            assert_eq!((auth["type"].as_str(), auth["auth"].as_str()), (Some("auth"), Some("transcript-token")));

            send_frame(&mut socket, FrameType::Control, 0, 0, json!({ "type": "sign", "data": "srv-nonce", "signedData": "srv-signed" }).to_string().into_bytes());
            let ct_frame = read_frame(&mut socket, &mut reader);
            assert_eq!(ct_frame.kind, FrameType::Control);
            let ct: Value = serde_json::from_slice(&ct_frame.data).unwrap();
            assert_eq!(ct, json!({ "type": "connectionType", "signedData": "srv-nonce", "desiredConnectionType": 1, "commit": "deadbeef" }));
            send_frame(&mut socket, FrameType::Control, 0, 0, json!({ "type": "ok" }).to_string().into_bytes());

            // IPC context + client Initialize + server Initialize
            let ctx_frame = read_frame(&mut socket, &mut reader);
            assert_eq!(ctx_frame.kind, FrameType::Regular);
            let mut at = 0;
            let ctx = ipc::deserialize(&ctx_frame.data, &mut at).unwrap().into_json();
            assert_eq!(ctx, json!({ "remoteAuthority": "ssh-remote+ubuntu", "clientId": "cid-1" }));

            let init_frame = read_frame(&mut socket, &mut reader);
            let init = Incoming::parse(&init_frame.data).unwrap();
            assert_eq!(init.int(0), Some(ipc::RESPONSE_INITIALIZE));
            send_frame(&mut socket, FrameType::Regular, 1, init_frame.id, ipc::message(vec![IpcValue::Int(ipc::RESPONSE_INITIALIZE)], &IpcValue::Undefined));

            // Receive queued getEnvironmentData request and reply with Unicode POSIX userHome
            let call_frame = read_frame(&mut socket, &mut reader);
            let call = Incoming::parse(&call_frame.data).unwrap();
            assert_eq!((call.int(0), call.string(2), call.string(3)), (Some(ipc::REQUEST_PROMISE), Some("remoteextensionsenvironment"), Some("getEnvironmentData")));
            let call_id = call.int(1).unwrap();
            let dto = json!({
                "os": crate::environment::OS_LINUX,
                "arch": "x64",
                "pid": 4242,
                "userHome": { "$mid": 1, "scheme": "vscode-remote", "authority": "ssh-remote+ubuntu", "path": "/home/사용자/작업 공간" },
            });
            send_frame(&mut socket, FrameType::Regular, 2, call_frame.id, ipc::message(vec![IpcValue::Int(ipc::RESPONSE_PROMISE_SUCCESS), IpcValue::Int(call_id)], &IpcValue::Json(dto)));

            // Expect clean Disconnect
            let disconnect = read_frame(&mut socket, &mut reader);
            assert_eq!(disconnect.kind, FrameType::Disconnect);
        });

        let address = Address { host: "127.0.0.1".into(), port, connection_token: Some("transcript-token".into()) };
        let client = Client { commit: Some("deadbeef".into()), quality: Some("stable".into()) };
        let management = Management::connect(address, client, "ssh-remote+ubuntu", "cid-1").unwrap();
        let env = crate::environment::environment_data(&management, "ssh-remote+ubuntu").unwrap();
        assert_eq!(env.os(), crate::environment::OS_LINUX);
        assert_eq!(env.arch(), "x64");
        assert_eq!(env.pid(), 4242);
        assert_eq!(env.path("userHome"), "/home/사용자/작업 공간");
        management.close();
        server.join().unwrap();
    }

    /// Replays the real masked server frames from PR #277's `port/fixtures/remote/transcript-management.bin`
    /// through `Management::connect` and `environment::environment_data` offline on Windows.
    #[test]
    fn replays_recorded_pr277_server_transcript() {
        let path = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../port/fixtures/remote/transcript-management.bin"));
        let raw = std::fs::read(&path).expect("read transcript-management.bin");
        let mut cursor = raw.as_slice();
        let mut units: Vec<(u8, Vec<u8>)> = Vec::new();
        while !cursor.is_empty() {
            let side = cursor[0];
            let len = u32::from_be_bytes(cursor[1..5].try_into().unwrap()) as usize;
            units.push((side, cursor[5..5 + len].to_vec()));
            cursor = &cursor[5 + len..];
        }
        assert!(!units.is_empty());

        let server_units: Vec<Vec<u8>> = units.into_iter().filter(|(side, _)| *side == b'S').map(|(_, data)| data).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            // Unit 0 is the real server HTTP 101 upgrade response.
            socket.write_all(&server_units[0]).unwrap();
            let mut reader = FrameReader::default();
            reader.push(&buf[header_end..]);
            let mut read_non_timer = |socket: &mut std::net::TcpStream, reader: &mut FrameReader| -> Frame {
                loop {
                    if let Some(frame) = reader.next_frame().unwrap() {
                        if frame.kind == FrameType::Ack || frame.kind == FrameType::KeepAlive {
                            continue;
                        }
                        return frame;
                    }
                    let n = socket.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    reader.push(&chunk[..n]);
                }
            };
            // auth -> recorded sign
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Control);
            let mut idx = 1;
            socket.write_all(&server_units[idx]).unwrap();
            idx += 1;
            // connectionType -> recorded ok
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Control);
            socket.write_all(&server_units[idx]).unwrap();
            idx += 1;
            // context + client Initialize
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Regular);
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Regular);
            // Send server Initialize so the client flushes its queued getEnvironmentData request.
            let mut next_server_unit = || {
                while idx < server_units.len() {
                    let frame_bytes = &server_units[idx];
                    idx += 1;
                    let kind = frame_bytes[0];
                    if kind == FrameType::Ack as u8 || kind == FrameType::KeepAlive as u8 {
                        continue;
                    }
                    return frame_bytes;
                }
                panic!("ran out of recorded server frames");
            };
            socket.write_all(next_server_unit()).unwrap();
            // Now receive getEnvironmentData and send the recorded response DTO.
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Regular);
            socket.write_all(next_server_unit()).unwrap();
            assert_eq!(read_non_timer(&mut socket, &mut reader).kind, FrameType::Disconnect);
        });

        let address = Address { host: "127.0.0.1".into(), port, connection_token: Some("CONNECTION_TOKEN_____________________".into()) };
        let client = Client { commit: Some("COMMIT__________________________________".into()), quality: Some("stable".into()) };
        let management = Management::connect(address, client, "ssh-remote+vsr-test", "cid").unwrap();
        let env = crate::environment::environment_data(&management, "ssh-remote+vsr-test").unwrap();
        assert_eq!(env.0["os"].as_u64(), Some(crate::environment::OS_LINUX));
        assert!(env.pid() > 0);
        assert!(!env.path("userHome").is_empty());
        management.close();
        server.join().unwrap();
    }
}
