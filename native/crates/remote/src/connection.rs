//! remoteAgentConnection.ts for the management connection: the socket (nodeSocketFactory.ts and managedSocket.ts
//! `makeRawSocketHeaders`), the handshake, the five initial attempts and `ManagementPersistentConnection`, whose
//! `PersistentProtocol` a reader thread drives.
//!
//! Not ported: the reconnecting loop (`_runReconnectingLoop`). A lost socket is `ConnectionLost` followed by
//! `ReconnectionPermanentFailure`, as when upstream's loop gives up. Extension host and tunnel connections.

use crate::clock::Clock;
use crate::ipc::{IpcClient, MessagePassingProtocol, Value};
use crate::protocol::{PersistentProtocol, ProtocolEvent};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// `ConnectionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionType {
    Management = 1,
}

impl ConnectionType {
    fn name(self) -> &'static str {
        match self {
            Self::Management => "Management",
        }
    }
}

/// The auth upstream sends when the address has no connection token.
pub const DEFAULT_CONNECTION_TOKEN: &str = "00000000000000000000";
/// `connectToRemoteExtensionHostAgent` waits this long for the `sign` request.
pub const SIGN_REQUEST_TIMEOUT: Duration = Duration::from_millis(10000);
/// `createInitialConnection`'s `MAX_ATTEMPTS`.
pub const MAX_ATTEMPTS: u32 = 5;
/// How often the reader thread wakes without data to run the protocol's timers (design: `set_read_timeout(500ms)`).
pub const READ_POLL: Duration = Duration::from_millis(500);

/// A connected socket: the reader thread reads it, the protocol writes a clone of it.
pub trait Socket: Read + Write + Send + Sync {
    fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>>;
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()>;
    /// Both directions; a blocked read returns.
    fn shutdown(&self);
}

impl Socket for TcpStream {
    fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>> {
        Ok(Box::new(self.try_clone()?))
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }

    fn shutdown(&self) {
        drop(TcpStream::shutdown(self, Shutdown::Both));
    }
}

/// `IAddress` with a `WebSocketRemoteConnection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
    pub connection_token: Option<String>,
}

impl Address {
    /// `WebSocketRemoteConnection.toString`.
    pub fn connect_to(&self) -> String {
        format!("WebSocket({}:{})", self.host, self.port)
    }
}

/// An error of a connection attempt, with upstream's `code` where it sets one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionError {
    pub message: String,
    pub code: Option<&'static str>,
    /// `RemoteAuthorityResolverError.isHandled`: the resolver already told the user.
    pub handled: bool,
}

impl ConnectionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), code: None, handled: false }
    }

    fn with_code(message: impl Into<String>, code: &'static str) -> Self {
        Self { message: message.into(), code: Some(code), handled: false }
    }

    fn io(error: &io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl std::fmt::Display for ConnectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

const VSCODE_CONNECTION_ERROR: &str = "VSCODE_CONNECTION_ERROR";
const ETIMEDOUT: &str = "ETIMEDOUT";

/// `IAddressProvider`: asked again for every attempt (each one resolves the authority again, review #2).
pub trait AddressProvider: Send + Sync {
    fn get_address(&self) -> Result<Address, ConnectionError>;
}

/// `IRemoteSocketFactoryService.connect` for a WebSocket address: a TCP connection.
pub trait SocketFactory: Send + Sync {
    fn connect(&self, address: &Address) -> io::Result<Box<dyn Socket>>;
}

/// nodeSocketFactory.ts: TCP with Nagle off.
pub struct TcpSocketFactory;

impl SocketFactory for TcpSocketFactory {
    fn connect(&self, address: &Address) -> io::Result<Box<dyn Socket>> {
        let stream = TcpStream::connect((address.host.as_str(), address.port))?;
        stream.set_nodelay(true)?;
        Ok(Box::new(stream))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Trace,
    Info,
    Error,
}

pub type Log = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

/// `PersistentConnectionEvent`, the states this port reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionEvent {
    ConnectionGain,
    ConnectionLost { millis_since_last_incoming_data: u128 },
    ReconnectionPermanentFailure { millis_since_last_incoming_data: u128, attempt: u32, handled: bool },
}

pub type OnStateChange = Arc<dyn Fn(&ConnectionEvent) + Send + Sync>;

/// `IConnectionOptions`.
#[derive(Clone)]
pub struct ConnectionOptions {
    pub commit: Option<String>,
    pub quality: Option<String>,
    pub address_provider: Arc<dyn AddressProvider>,
    pub socket_factory: Arc<dyn SocketFactory>,
    pub clock: Arc<dyn Clock>,
    pub log: Log,
    /// The reader's wake-up without data; `READ_POLL` outside tests.
    pub read_poll: Duration,
}

impl ConnectionOptions {
    fn info(&self, message: &str) {
        (self.log)(LogLevel::Info, message);
    }

    fn error(&self, message: &str) {
        (self.log)(LogLevel::Error, message);
    }

    fn trace(&self, message: &str) {
        (self.log)(LogLevel::Trace, message);
    }

    /// `RemoteAuthorities.getServerRootPath()` on the desktop: `/` joined with `getServerProductSegment`.
    pub fn server_root_path(&self) -> String {
        format!("/{}-{}", self.quality.as_deref().unwrap_or("oss"), self.commit.as_deref().unwrap_or("dev"))
    }
}

/// managedSocket.ts `makeRawSocketHeaders`: the upgrade request with the server's raw (unframed) mode asked for.
pub fn make_raw_socket_headers(path: &str, query: &str, nonce: &[u8; 16]) -> String {
    let nonce = STANDARD.encode(nonce);
    let headers = [
        format!("GET ws://localhost{path}?{query}&skipWebSocketFrames=true HTTP/1.1"),
        "Connection: Upgrade".to_owned(),
        "Upgrade: websocket".to_owned(),
        format!("Sec-WebSocket-Key: {nonce}"),
    ];
    headers.join("\r\n") + "\r\n\r\n"
}

/// `socketRawEndHeaderSequence`.
const END_OF_HEADERS: &[u8] = b"\r\n\r\n";

/// Reads the server's upgrade response up to the end of its headers and returns what came after them in the same
/// reads: the start of the protocol's data, which managedSocket.ts hands on (nodeSocketFactory.ts would drop it).
/// Like both, the status line is not looked at: a refusal shows as the socket closing.
fn read_upgrade_response(socket: &mut dyn Socket, deadline_poll: Duration) -> Result<Vec<u8>, ConnectionError> {
    socket.set_read_timeout(Some(deadline_poll)).map_err(|error| ConnectionError::io(&error))?;
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match socket.read(&mut buf) {
            Ok(0) => return Err(ConnectionError::new("socket ended")),
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if let Some(index) = data.windows(END_OF_HEADERS.len()).position(|window| window == END_OF_HEADERS) {
                    return Ok(data.split_off(index + END_OF_HEADERS.len()));
                }
            }
            Err(error) if is_timeout(&error) => {}
            Err(error) => return Err(ConnectionError::io(&error)),
        }
    }
}

/// One socket read into the protocol (`onData`, or `onClose` with `hadError`), then its timers. A read timeout is only
/// the poll waking up.
pub(crate) fn accept_read(protocol: &mut PersistentProtocol, read: io::Result<usize>, buf: &[u8]) {
    match read {
        Ok(0) => protocol.accept_close(false),
        Ok(n) => protocol.accept_chunk(&buf[..n]),
        Err(error) if is_timeout(&error) => {}
        Err(_) => protocol.accept_close(true),
    }
    protocol.tick();
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

/// `generateUuid()`.
fn generate_uuid() -> String {
    exthost::main_thread_storage::generate_uuid()
}

fn random_nonce() -> [u8; 16] {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).expect("the OS random source is readable");
    nonce
}

fn common_log_prefix(connection_type: ConnectionType, reconnection_token: &str, is_reconnect: bool) -> String {
    let short: String = reconnection_token.chars().take(5).collect();
    format!("[remote-connection][{:<13}][{short}…][{}]", connection_type.name(), if is_reconnect { "reconnect" } else { "initial" })
}

/// A socket after the upgrade and the protocol on it, while the handshake reads control messages.
struct Link {
    protocol: PersistentProtocol,
    reader: Box<dyn Socket>,
    clock: Arc<dyn Clock>,
    read_poll: Duration,
    /// Events that are not the handshake's, for the connection after it.
    pending: Vec<ProtocolEvent>,
}

impl Link {
    /// One read (or a wake-up after `read_poll`), then the protocol's timers.
    fn pump(&mut self) {
        let mut buf = [0u8; 65536];
        let read = self.reader.read(&mut buf);
        accept_read(&mut self.protocol, read, &buf);
    }

    /// `readOneControlMessage`, also for the message after `connectionType`: the next control message as JSON, a
    /// `{type:'error'}` one as `Connection error: <reason>`. Upstream waits for a control message even when the socket
    /// closes (until its timeout, forever for the last one); here a close ends the wait.
    fn read_one_control_message(&mut self, timeout: Option<Duration>) -> Result<serde_json::Value, ConnectionError> {
        let deadline = timeout.map(|timeout| self.clock.now() + timeout);
        loop {
            for event in self.protocol.take_events() {
                match event {
                    ProtocolEvent::ControlMessage(raw) => {
                        let message: serde_json::Value = serde_json::from_slice(&raw)
                            .map_err(|_| ConnectionError::with_code("Unexpected handshake message", VSCODE_CONNECTION_ERROR))?;
                        if message["type"] == "error" {
                            let reason = message["reason"].as_str().map_or_else(|| message["reason"].to_string(), str::to_owned);
                            return Err(ConnectionError::with_code(format!("Connection error: {reason}"), VSCODE_CONNECTION_ERROR));
                        }
                        return Ok(message);
                    }
                    ProtocolEvent::SocketClose { .. } => return Err(ConnectionError::new("socket closed")),
                    other => self.pending.push(other),
                }
            }
            if deadline.is_some_and(|deadline| self.clock.now() >= deadline) {
                return Err(ConnectionError::with_code("Time limit reached", ETIMEDOUT));
            }
            self.pump();
        }
    }
}

/// `ISimpleConnectionOptions`: one attempt's address and token.
struct SimpleOptions<'a> {
    options: &'a ConnectionOptions,
    address: Address,
    reconnection_token: String,
}

impl SimpleOptions<'_> {
    fn log_prefix(&self, connection_type: ConnectionType) -> String {
        format!("{}[{}]", common_log_prefix(connection_type, &self.reconnection_token, false), self.address.connect_to())
    }
}

/// `createSocket` + the raw upgrade.
fn create_socket(simple: &SimpleOptions, connection_type: ConnectionType) -> Result<(Box<dyn Socket>, Vec<u8>), ConnectionError> {
    let options = simple.options;
    let label = format!("renderer-{}-{}", connection_type.name(), simple.reconnection_token);
    let start = options.clock.now();
    let elapsed = || (options.clock.now() - start).as_millis();
    options.info(&format!("Creating a socket ({label})..."));
    let upgraded = options.socket_factory.connect(&simple.address).map_err(|error| ConnectionError::io(&error)).and_then(|mut socket| {
        let query = format!("reconnectionToken={}&reconnection=false", simple.reconnection_token);
        socket.write_all(make_raw_socket_headers(&options.server_root_path(), &query, &random_nonce()).as_bytes()).map_err(|error| ConnectionError::io(&error))?;
        let rest = read_upgrade_response(socket.as_mut(), options.read_poll)?;
        Ok((socket, rest))
    });
    match &upgraded {
        Ok(_) => options.info(&format!("Creating a socket ({label}) was successful after {} ms.", elapsed())),
        Err(error) => {
            options.info(&format!("Creating a socket ({label}) returned an error after {} ms.", elapsed()));
            options.error(&error.message);
        }
    }
    upgraded
}

/// `connectToRemoteExtensionHostAgentAndReadOneMessage`: socket, auth, sign, connectionType, then the server's answer.
fn connect_to_remote_extension_host_agent(simple: &SimpleOptions, connection_type: ConnectionType) -> Result<Link, ConnectionError> {
    let options = simple.options;
    let start = options.clock.now();
    let log_prefix = simple.log_prefix(connection_type);
    options.trace(&format!("{log_prefix} 1/6. invoking socketFactory.connect()."));
    let (reader, rest) = create_socket(simple, connection_type).inspect_err(|error| {
        options.error(&format!("{log_prefix} socketFactory.connect() failed or timed out. Error:"));
        options.error(&error.message);
    })?;
    options.trace(&format!("{log_prefix} 2/6. socketFactory.connect() was successful."));

    let writer = reader.try_clone_socket().map_err(|error| ConnectionError::io(&error))?;
    let protocol = PersistentProtocol::new(Box::new(writer), options.clock.clone(), &rest, true);
    let mut link = Link { protocol, reader, clock: options.clock.clone(), read_poll: options.read_poll, pending: Vec::new() };
    link.reader.set_read_timeout(Some(link.read_poll)).map_err(|error| ConnectionError::io(&error))?;

    let result = handshake(simple, connection_type, &log_prefix, &mut link);
    match result {
        Ok(()) => {
            let elapsed = (options.clock.now() - start).as_millis();
            options.trace(&format!("{log_prefix} 6/6. handshake finished, connection is up and running after {elapsed} ms!"));
            Ok(link)
        }
        Err(error) => {
            if error.code == Some(ETIMEDOUT) {
                options.error(&format!("{log_prefix} the handshake timed out. Error:"));
                options.error(&error.message);
            }
            if error.code == Some(VSCODE_CONNECTION_ERROR) {
                options.error(&format!("{log_prefix} received error control message when negotiating connection. Error:"));
                options.error(&error.message);
            }
            safe_dispose_protocol_and_socket(&mut link.protocol, link.reader.as_ref());
            Err(error)
        }
    }
}

fn handshake(simple: &SimpleOptions, connection_type: ConnectionType, log_prefix: &str, link: &mut Link) -> Result<(), ConnectionError> {
    let options = simple.options;
    options.trace(&format!("{log_prefix} 3/6. sending AuthRequest control message."));
    // abstractSignService.ts without vsda: `createNewMessage(value)` is `{ id: '', data: value }`.
    let message_data = generate_uuid();
    let auth = simple.address.connection_token.as_deref().filter(|token| !token.is_empty()).unwrap_or(DEFAULT_CONNECTION_TOKEN);
    link.protocol.send_control(json_bytes(&json!({ "type": "auth", "auth": auth, "data": message_data })));

    let message = link.read_one_control_message(Some(SIGN_REQUEST_TIMEOUT))?;
    let Some(data) = message["data"].as_str().filter(|_| message["type"] == "sign") else {
        return Err(ConnectionError::with_code("Unexpected handshake message", VSCODE_CONNECTION_ERROR));
    };
    options.trace(&format!("{log_prefix} 4/6. received SignRequest control message."));
    // Without vsda `validate` is true for a message with no id and `sign(value)` is the value.
    let signed = data.to_owned();
    let mut request = serde_json::Map::new();
    request.insert("type".into(), "connectionType".into());
    if let Some(commit) = &options.commit {
        request.insert("commit".into(), commit.as_str().into());
    }
    request.insert("signedData".into(), signed.into());
    request.insert("desiredConnectionType".into(), (connection_type as i32).into());
    options.trace(&format!("{log_prefix} 5/6. sending ConnectionTypeRequest control message."));
    link.protocol.send_control(json_bytes(&serde_json::Value::Object(request)));

    link.read_one_control_message(None).map(drop)
}

fn json_bytes(json: &serde_json::Value) -> Vec<u8> {
    crate::ipc::json_stringify(json).into_bytes()
}

/// `safeDisposeProtocolAndSocket`.
fn safe_dispose_protocol_and_socket(protocol: &mut PersistentProtocol, socket: &dyn Socket) {
    protocol.accept_disconnect();
    protocol.dispose();
    socket.shutdown();
}

/// `connectRemoteAgentManagement` (`createInitialConnection` + `ManagementPersistentConnection`): up to five
/// attempts, each with a new reconnection token and a fresh address; after the fifth the window's connection fails
/// for good.
pub fn connect_remote_agent_management(options: ConnectionOptions, remote_authority: &str, client_id: &str, on_state: OnStateChange) -> Result<ManagementConnection, ConnectionError> {
    let mut attempt = 1;
    loop {
        let reconnection_token = generate_uuid();
        let result = options.address_provider.get_address().and_then(|address| {
            let simple = SimpleOptions { options: &options, address, reconnection_token: reconnection_token.clone() };
            connect_to_remote_extension_host_agent(&simple, ConnectionType::Management)
        });
        match result {
            Ok(link) => return Ok(ManagementConnection::start(options, remote_authority, client_id, reconnection_token, link, on_state)),
            Err(error) if attempt < MAX_ATTEMPTS => {
                options.error(&format!("[remote-connection][attempt {attempt}] An error occurred in initial connection! Will retry... Error:"));
                options.error(&error.message);
            }
            Err(error) => {
                options.error(&format!("[remote-connection][attempt {attempt}]  An error occurred in initial connection! It will be treated as a permanent error. Error:"));
                options.error(&error.message);
                on_state(&ConnectionEvent::ReconnectionPermanentFailure { millis_since_last_incoming_data: 0, attempt: 0, handled: error.handled });
                return Err(error);
            }
        }
        attempt += 1;
    }
}

struct Shared {
    protocol: Mutex<PersistentProtocol>,
    socket: Box<dyn Socket>,
    stopped: AtomicBool,
}

/// The ipc client's `IMessagePassingProtocol`: the persistent protocol, from any thread.
struct Sender(Arc<Shared>);

impl MessagePassingProtocol for Sender {
    fn send(&self, message: Vec<u8>) {
        self.0.protocol.lock().unwrap().send(message);
    }
}

/// `ManagementPersistentConnection`: the ipc `Client` with `{ remoteAuthority, clientId }` on the protocol, the
/// connection state, and a `remote-<authority>` thread reading the socket.
pub struct ManagementConnection {
    shared: Arc<Shared>,
    client: Arc<IpcClient>,
    reader: Option<JoinHandle<()>>,
    reconnection_token: String,
    log: Log,
}

impl ManagementConnection {
    fn start(options: ConnectionOptions, remote_authority: &str, client_id: &str, reconnection_token: String, link: Link, on_state: OnStateChange) -> Self {
        let Link { protocol, reader, pending, .. } = link;
        let shared = Arc::new(Shared { protocol: Mutex::new(protocol), socket: reader, stopped: AtomicBool::new(false) });
        on_state(&ConnectionEvent::ConnectionGain);
        let ctx = Value::Object(json!({ "remoteAuthority": remote_authority, "clientId": client_id }));
        let client = Arc::new(IpcClient::new(Arc::new(Sender(shared.clone())), ctx, options.clock.clone()));
        let socket = shared.socket.try_clone_socket();
        let log = options.log.clone();
        let reader = match socket {
            Ok(socket) => {
                let run = Reader { shared: shared.clone(), client: client.clone(), options, on_state, reconnection_token: reconnection_token.clone(), socket };
                std::thread::Builder::new().name(format!("remote-{remote_authority}")).spawn(move || run.run(pending)).ok()
            }
            Err(error) => {
                options.error(&error.to_string());
                lose_connection(&shared, &client, &options, &on_state);
                None
            }
        };
        Self { shared, client, reader, reconnection_token, log }
    }

    /// `client`: the ipc channels to the server.
    pub fn client(&self) -> &IpcClient {
        &self.client
    }

    pub fn reconnection_token(&self) -> &str {
        &self.reconnection_token
    }

    /// `PersistentConnection.updateGraceTime`: the server's grace time, sanitized. Only the reconnecting loop (not
    /// ported, P6) waits for it, so it is logged and not kept.
    pub fn update_grace_time(&self, grace_time_ms: f64) {
        let sanitized = sanitize_grace_time(grace_time_ms, crate::protocol::RECONNECTION_GRACE_TIME_MS);
        let log_prefix = common_log_prefix(ConnectionType::Management, &self.reconnection_token, false);
        (self.log)(LogLevel::Trace, &format!("{log_prefix} Applying reconnection grace time: {sanitized}ms ({}s)", (sanitized / 1000.0).floor()));
    }

    /// `endConnection` on window close or reload: `sendDisconnect` and drain, so the server disposes the connection
    /// at once instead of after its reconnection grace time.
    pub fn end(mut self) {
        {
            let mut protocol = self.shared.protocol.lock().unwrap();
            protocol.send_disconnect();
            protocol.flush();
        }
        self.stop();
    }

    fn stop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        self.client.dispose();
        self.shared.protocol.lock().unwrap().dispose();
        self.shared.socket.shutdown();
        if let Some(reader) = self.reader.take() {
            drop(reader.join());
        }
    }
}

impl Drop for ManagementConnection {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The `remote-<authority>` thread: socket reads and the timers into the protocol, its messages into the ipc client.
struct Reader {
    shared: Arc<Shared>,
    client: Arc<IpcClient>,
    options: ConnectionOptions,
    on_state: OnStateChange,
    reconnection_token: String,
    socket: Box<dyn Socket>,
}

impl Reader {
    fn run(mut self, pending: Vec<ProtocolEvent>) {
        if !self.handle(pending) {
            return;
        }
        let mut buf = vec![0u8; 65536];
        while !self.shared.stopped.load(Ordering::SeqCst) {
            let next = self.shared.protocol.lock().unwrap().tick();
            let now = self.options.clock.now();
            let wait = next.map_or(self.options.read_poll, |at| at.saturating_sub(now).clamp(Duration::from_millis(1), self.options.read_poll));
            drop(self.socket.set_read_timeout(Some(wait)));
            let read = self.socket.read(&mut buf);
            if self.shared.stopped.load(Ordering::SeqCst) {
                return;
            }
            let events = {
                let mut protocol = self.shared.protocol.lock().unwrap();
                accept_read(&mut protocol, read, &buf);
                protocol.take_events()
            };
            self.client.tick();
            if !self.handle(events) {
                return;
            }
        }
    }

    /// Hands the events on; false once the connection is lost.
    fn handle(&self, events: Vec<ProtocolEvent>) -> bool {
        let log_prefix = common_log_prefix(ConnectionType::Management, &self.reconnection_token, true);
        for event in events {
            match event {
                ProtocolEvent::Message(bytes) => {
                    if let Err(error) = self.client.on_message(&bytes) {
                        self.options.error(&format!("{log_prefix} unreadable ipc message: {error}"));
                    }
                }
                ProtocolEvent::SocketClose { had_error } => {
                    self.options.info(&format!("{log_prefix} received socket close event (hadError: {had_error})."));
                    return self.lose();
                }
                ProtocolEvent::SocketTimeout(timeout) => {
                    let oldest = timeout.time_since_oldest_unacknowledged_msg.map_or_else(|| "undefined".to_owned(), |time| time.as_millis().to_string());
                    self.options.info(&format!(
                        "{log_prefix} received socket timeout event (reason: {}, unacknowledgedMsgCount: {}, timeSinceOldestUnacknowledgedMsg: {oldest}, timeSinceLastReceivedSomeData: {}).",
                        timeout.reason.as_str(),
                        timeout.unacknowledged_msg_count,
                        timeout.time_since_last_received_some_data.as_millis()
                    ));
                    return self.lose();
                }
                // The server's Disconnect.
                ProtocolEvent::DidDispose => {
                    protocol_disposed(&self.shared, &self.client);
                    return false;
                }
                // The client does not listen to `onControlMessage` after the handshake.
                ProtocolEvent::ControlMessage(_) => {}
            }
        }
        true
    }

    fn lose(&self) -> bool {
        self.options.info(&format!("{} starting reconnecting loop. You can get more information with the trace log level.", common_log_prefix(ConnectionType::Management, &self.reconnection_token, true)));
        lose_connection(&self.shared, &self.client, &self.options, &self.on_state);
        false
    }
}

/// `sanitizeGraceTime`: a negative or non-finite time is `fallback`, a larger one than `Number.MAX_SAFE_INTEGER` is
/// capped, any other is floored.
fn sanitize_grace_time(candidate: f64, fallback: f64) -> f64 {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if !candidate.is_finite() || candidate < 0.0 {
        return fallback;
    }
    candidate.min(MAX_SAFE_INTEGER).floor()
}

/// `_beginReconnecting` up to where this port stops: `ConnectionLost`, then the permanent failure the loop would end
/// in (`_gotoPermanentFailure`: the protocol and socket disposed, whose `acceptDisconnect` fires `onDidDispose`).
fn lose_connection(shared: &Shared, client: &IpcClient, options: &ConnectionOptions, on_state: &OnStateChange) {
    let millis = shared.protocol.lock().unwrap().time_since_last_incoming_data().as_millis();
    on_state(&ConnectionEvent::ConnectionLost { millis_since_last_incoming_data: millis });
    options.error("[remote-connection] reconnecting is not supported yet: the connection failed permanently.");
    on_state(&ConnectionEvent::ReconnectionPermanentFailure { millis_since_last_incoming_data: millis, attempt: 0, handled: false });
    let events = {
        let mut protocol = shared.protocol.lock().unwrap();
        safe_dispose_protocol_and_socket(&mut protocol, shared.socket.as_ref());
        protocol.take_events()
    };
    if events.contains(&ProtocolEvent::DidDispose) {
        protocol_disposed(shared, client);
    }
}

/// abstractRemoteAgentService.ts L253-255 `connection.protocol.onDidDispose(() => connection.dispose())`: the ipc
/// client goes with the protocol, so its pending calls reject `Canceled`, and the reader stops. Runs on the reader
/// thread, so it does not join it (`ManagementConnection::stop` does); called without the protocol lock, which a
/// cancel's `PromiseCancel` takes.
fn protocol_disposed(shared: &Shared, client: &IpcClient) {
    shared.stopped.store(true, Ordering::SeqCst);
    client.dispose();
}

#[cfg(test)]
mod tests;
