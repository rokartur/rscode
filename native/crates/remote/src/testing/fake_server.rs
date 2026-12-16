//! S2: the server half of a management connection, written against remoteExtensionHostAgentServer.ts
//! (`handleUpgrade`, `_handleWebSocketConnection`, `_handleConnectionType` for a fresh management connection),
//! ipc.net.ts `upgradeToISocket` (raw mode only) and remoteExtensionManagement.ts `ManagementConnection` (a graceful
//! Disconnect ends it), with an ipc `IpcServerConnection` for its channels. Its observable is what it received.

use super::PipeEnd;
use crate::clock::Clock;
use crate::connection::{Address, Socket, SocketFactory, accept_read};
use crate::ipc::{IpcServerConnection, MessagePassingProtocol, ServerChannel, UNKNOWN_CHANNEL_TIMEOUT, Value};
use crate::protocol::{PersistentProtocol, ProtocolEvent};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

impl Socket for PipeEnd {
    fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>> {
        Ok(Box::new(self.clone()))
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        PipeEnd::set_read_timeout(self, timeout);
        Ok(())
    }

    fn shutdown(&self) {
        self.close();
    }
}

/// How the fake server is set up (the server's `--connection-token`, product commit, channels) and what it does.
#[derive(Clone, Default)]
pub struct FakeServerConfig {
    /// `ServerConnectionTokenType.Mandatory` with this token; `None` is `--without-connection-token`.
    pub connection_token: Option<String>,
    pub commit: Option<String>,
    pub channels: Vec<(String, Arc<dyn ServerChannel>)>,
    /// Never answers the auth request (a server that hangs in the handshake).
    pub silent: bool,
}

/// What the server received and did, for the test to assert.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FakeServerLog {
    pub upgrade_request: String,
    pub control_messages: Vec<serde_json::Value>,
    /// The ipc `ctx` of the client.
    pub ctx: Option<Value>,
    /// Upstream's log lines for a refusal (`_rejectWebSocketConnection`) and the management connection's end.
    pub lines: Vec<String>,
}

/// One server-side connection, running on its own thread.
pub struct FakeServer {
    pub log: Arc<Mutex<FakeServerLog>>,
    socket: PipeEnd,
    stalled: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeServer {
    /// Serves `socket` (the server's end of a `pipe()`).
    pub fn serve(socket: PipeEnd, config: FakeServerConfig, clock: Arc<dyn Clock>) -> Self {
        let log = Arc::new(Mutex::new(FakeServerLog::default()));
        let (stalled, disconnect) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (thread_log, thread_socket, thread_stalled, thread_disconnect) = (log.clone(), socket.clone(), stalled.clone(), disconnect.clone());
        let thread = std::thread::Builder::new()
            .name("fake-remote-server".into())
            .spawn(move || Connection { socket: thread_socket, config, clock, log: thread_log, stalled: thread_stalled, disconnect: thread_disconnect }.run())
            .expect("a test thread starts");
        Self { log, socket, stalled, disconnect, thread: Some(thread) }
    }

    /// Stops reading and writing with the socket left open, as a link that dies without a close.
    pub fn stall(&self) {
        self.stalled.store(true, Ordering::SeqCst);
    }

    /// Ends the connection from the server's side: a Disconnect, then the socket closed (`_cleanResources`, as when the
    /// reconnection grace time runs out).
    pub fn disconnect(&self) {
        self.disconnect.store(true, Ordering::SeqCst);
    }

    /// Closes the socket, as a server process that dies.
    pub fn kill(&self) {
        self.socket.close();
    }

    /// Waits until the connection ended (the client disconnected or the socket closed).
    pub fn join(mut self) -> FakeServerLog {
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the fake server does not panic");
        }
        self.log.lock().unwrap().clone()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.socket.close();
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

/// A `SocketFactory` whose every `connect` gets a fresh `pipe()` with a `FakeServer` on the other end, and that can
/// refuse the first connections.
pub struct FakeSocketFactory {
    pub config: FakeServerConfig,
    pub clock: Arc<dyn Clock>,
    pub refuse_first: usize,
    pub connects: AtomicUsize,
    pub servers: Mutex<Vec<FakeServer>>,
    /// The client's end of each connection, so a test can cut it.
    pub client_ends: Mutex<Vec<PipeEnd>>,
}

impl FakeSocketFactory {
    pub fn new(config: FakeServerConfig, clock: Arc<dyn Clock>) -> Self {
        Self { config, clock, refuse_first: 0, connects: AtomicUsize::new(0), servers: Mutex::new(Vec::new()), client_ends: Mutex::new(Vec::new()) }
    }
}

impl SocketFactory for FakeSocketFactory {
    fn connect(&self, _address: &Address) -> io::Result<Box<dyn Socket>> {
        let attempt = self.connects.fetch_add(1, Ordering::SeqCst);
        if attempt < self.refuse_first {
            return Err(io::Error::new(io::ErrorKind::ConnectionRefused, "connect ECONNREFUSED"));
        }
        let (client, server) = super::pipe();
        self.servers.lock().unwrap().push(FakeServer::serve(server, self.config.clone(), self.clock.clone()));
        self.client_ends.lock().unwrap().push(client.clone());
        Ok(Box::new(client))
    }
}

/// The server's protocol as the ipc layer's `IMessagePassingProtocol`.
struct ServerSender(Arc<Mutex<PersistentProtocol>>);

impl MessagePassingProtocol for ServerSender {
    fn send(&self, message: Vec<u8>) {
        self.0.lock().unwrap().send(message);
    }
}

#[derive(PartialEq)]
enum State {
    WaitingForAuth,
    WaitingForConnectionType,
    Done,
}

struct Connection {
    socket: PipeEnd,
    config: FakeServerConfig,
    clock: Arc<dyn Clock>,
    log: Arc<Mutex<FakeServerLog>>,
    stalled: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
}

impl Connection {
    fn run(mut self) {
        let Some((request, rest)) = self.read_request() else { return };
        self.log.lock().unwrap().upgrade_request = request.clone();
        let query = request.split_whitespace().nth(1).and_then(|url| url.split_once('?')).map(|(_, query)| query.to_owned()).unwrap_or_default();
        let params: Vec<(&str, &str)> = query.split('&').filter_map(|pair| pair.split_once('=')).collect();
        let only = |name: &str| {
            let values: Vec<&str> = params.iter().filter(|(key, _)| *key == name).map(|(_, value)| *value).collect();
            (values.len() == 1).then(|| values[0].to_owned())
        };
        let is_reconnection = only("reconnection").as_deref() == Some("true");
        let skip_web_socket_frames = only("skipWebSocketFrames").as_deref() == Some("true");

        // `upgradeToISocket`.
        let header = |name: &str| super::transcript::header(&request, name).map(str::to_owned);
        if !header("upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket")) {
            drop(self.socket.write_all(b"HTTP/1.1 400 Bad Request"));
            self.socket.close();
            return;
        }
        assert!(skip_web_socket_frames, "the fake server speaks the raw mode only");
        let key = header("sec-websocket-key").unwrap_or_default();
        let accept = STANDARD.encode(sha1_smol::Sha1::from(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")).digest().bytes());
        let response = ["HTTP/1.1 101 Switching Protocols".to_owned(), "Upgrade: websocket".into(), "Connection: Upgrade".into(), format!("Sec-WebSocket-Accept: {accept}")];
        drop(self.socket.write_all((response.join("\r\n") + "\r\n\r\n").as_bytes()));

        let protocol = Arc::new(Mutex::new(PersistentProtocol::new(Box::new(self.socket.clone()), self.clock.clone(), &[], true)));
        protocol.lock().unwrap().accept_chunk(&rest);
        let mut state = State::WaitingForAuth;
        let mut ipc: Option<IpcServerConnection> = None;
        let mut buf = vec![0u8; 65536];
        self.socket.set_read_timeout(Some(Duration::from_millis(5)));
        loop {
            if self.stalled.load(Ordering::SeqCst) {
                if self.socket.is_closed() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            if self.disconnect.load(Ordering::SeqCst) {
                // `ManagementConnection._cleanResources`.
                let mut protocol = protocol.lock().unwrap();
                protocol.send_disconnect();
                protocol.dispose();
                self.socket.close();
                return;
            }
            let events = protocol.lock().unwrap().take_events();
            for event in events {
                match event {
                    ProtocolEvent::ControlMessage(raw) if state != State::Done => {
                        if let Err(reason) = self.on_control_message(&raw, &mut state, is_reconnection, &protocol) {
                            self.reject(&protocol, &reason);
                            return;
                        }
                    }
                    // The handshake is done before the client sends a regular message: the first one is its ctx.
                    ProtocolEvent::Message(bytes) => {
                        let ipc = ipc.get_or_insert_with(|| IpcServerConnection::new(Arc::new(ServerSender(protocol.clone())), self.config.channels.clone(), self.clock.clone(), UNKNOWN_CHANNEL_TIMEOUT));
                        ipc.on_message(&bytes).expect("the client's ipc messages deserialize");
                        self.log.lock().unwrap().ctx = ipc.ctx();
                    }
                    ProtocolEvent::DidDispose => {
                        // `ManagementConnection._cleanResources`.
                        self.log_line("The client has disconnected gracefully, so the connection will be disposed.");
                        let mut protocol = protocol.lock().unwrap();
                        protocol.send_disconnect();
                        protocol.dispose();
                        self.socket.close();
                        return;
                    }
                    ProtocolEvent::SocketClose { .. } => {
                        self.log_line("The client has disconnected, will wait for reconnection before disposing...");
                        return;
                    }
                    ProtocolEvent::ControlMessage(_) | ProtocolEvent::SocketTimeout(_) => {}
                }
            }
            if let Some(ipc) = &ipc {
                ipc.tick();
            }
            let read = self.socket.read(&mut buf);
            accept_read(&mut protocol.lock().unwrap(), read, &buf);
        }
    }

    fn log_line(&self, line: &str) {
        self.log.lock().unwrap().lines.push(line.to_owned());
    }

    /// The request up to the end of its headers, and what followed in the same reads.
    fn read_request(&mut self) -> Option<(String, Vec<u8>)> {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = self.socket.read(&mut buf).ok().filter(|n| *n != 0)?;
            data.extend_from_slice(&buf[..n]);
            if let Some(index) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                let rest = data.split_off(index + 4);
                return Some((String::from_utf8_lossy(&data).into_owned(), rest));
            }
        }
    }

    /// `_handleWebSocketConnection`'s control message listener, then `_handleConnectionType` for a management
    /// connection. Without vsda: the sign request's `data` and `signedData` are fresh uuids and any `signedData` passes.
    fn on_control_message(&self, raw: &[u8], state: &mut State, is_reconnection: bool, protocol: &Mutex<PersistentProtocol>) -> Result<(), String> {
        let first = *state == State::WaitingForAuth;
        let Ok(message) = serde_json::from_slice::<serde_json::Value>(raw) else {
            return Err(if first { "Malformed first message" } else { "Malformed second message" }.into());
        };
        self.log.lock().unwrap().control_messages.push(message.clone());
        if first {
            if message["type"] != "auth" {
                return Err("Invalid first message".into());
            }
            if let Some(token) = &self.config.connection_token
                && message["auth"].as_str() != Some(token)
            {
                return Err("Unauthorized client refused: auth mismatch".into());
            }
            if self.config.silent {
                return Ok(());
            }
            let sign_request = json!({ "type": "sign", "data": exthost::main_thread_storage::generate_uuid(), "signedData": exthost::main_thread_storage::generate_uuid() });
            protocol.lock().unwrap().send_control(sign_request.to_string().into_bytes());
            *state = State::WaitingForConnectionType;
            return Ok(());
        }
        if message["type"] != "connectionType" {
            return Err("Invalid second message".into());
        }
        if !message["signedData"].is_string() {
            return Err("Invalid second message field type".into());
        }
        if let (Some(renderer), Some(mine)) = (message["commit"].as_str().filter(|commit| !commit.is_empty()), self.config.commit.as_deref())
            && renderer != mine
        {
            return Err("Client refused: version mismatch".into());
        }
        *state = State::Done;
        if message["desiredConnectionType"] != 1 {
            return Err("Unknown initial data received".into());
        }
        if is_reconnection {
            return Err("Unknown reconnection token (never seen)".into());
        }
        protocol.lock().unwrap().send_control(json!({ "type": "ok" }).to_string().into_bytes());
        Ok(())
    }

    /// `_rejectWebSocketConnection`.
    fn reject(&self, protocol: &Mutex<PersistentProtocol>, reason: &str) {
        self.log_line(&format!("{reason}."));
        let mut protocol = protocol.lock().unwrap();
        protocol.send_control(json!({ "type": "error", "reason": reason }).to_string().into_bytes());
        protocol.dispose();
        self.socket.close();
    }
}
