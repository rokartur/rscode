use super::*;
use crate::cancellation::CancellationToken;
use crate::ipc::{CallError, EventSink, Reply, ServerChannel};
use crate::testing::{FakeServerConfig, FakeSocketFactory, PipeEnd, TestClock, pipe};
use exthost::frame::{Frame, FrameType, encode_frame};
use std::sync::atomic::AtomicUsize;

struct Addresses {
    token: Option<String>,
    asked: AtomicUsize,
}

impl AddressProvider for Addresses {
    fn get_address(&self) -> Result<Address, ConnectionError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok(Address { host: "localhost".into(), port: 4000, connection_token: self.token.clone() })
    }
}

struct Echo;

impl ServerChannel for Echo {
    fn call(&self, ctx: &Value, command: &str, arg: Value, _token: CancellationToken, reply: Reply) {
        reply.resolve(Value::Array(vec![ctx.clone(), command.into(), arg]));
    }

    fn listen(&self, _ctx: &Value, _event: &str, _arg: Value, _sink: EventSink) -> Box<dyn Send> {
        Box::new(())
    }
}

struct Setup {
    clock: Arc<TestClock>,
    factory: Arc<FakeSocketFactory>,
    addresses: Arc<Addresses>,
    lines: Arc<Mutex<Vec<(LogLevel, String)>>>,
    states: Arc<Mutex<Vec<ConnectionEvent>>>,
    commit: Option<String>,
}

impl Setup {
    fn new(config: FakeServerConfig, token: Option<&str>) -> Self {
        let clock = Arc::new(TestClock::default());
        let factory = Arc::new(FakeSocketFactory::new(config, clock.clone()));
        let addresses = Arc::new(Addresses { token: token.map(str::to_owned), asked: AtomicUsize::new(0) });
        Self { clock, factory, addresses, lines: Arc::default(), states: Arc::default(), commit: None }
    }

    fn options(&self) -> ConnectionOptions {
        let lines = self.lines.clone();
        ConnectionOptions {
            commit: self.commit.clone(),
            quality: None,
            address_provider: self.addresses.clone(),
            socket_factory: self.factory.clone(),
            clock: self.clock.clone(),
            log: Arc::new(move |level, line| lines.lock().unwrap().push((level, line.to_owned()))),
            read_poll: Duration::from_millis(2),
        }
    }

    fn connect(&self) -> Result<ManagementConnection, ConnectionError> {
        let states = self.states.clone();
        connect_within_5_s(self.options(), "ssh-remote+test", Arc::new(move |event: &ConnectionEvent| states.lock().unwrap().push(event.clone())))
    }

    fn states(&self) -> Vec<ConnectionEvent> {
        self.states.lock().unwrap().clone()
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().iter().map(|(_, line)| line.clone()).collect()
    }

    fn server_log(&self, index: usize) -> crate::testing::FakeServerLog {
        self.factory.servers.lock().unwrap()[index].log.lock().unwrap().clone()
    }

    /// Waits (in real time) until `done`, moving the test clock by `step` each time.
    fn wait(&self, step: Duration, done: impl Fn() -> bool) {
        for _ in 0..5000 {
            if done() {
                return;
            }
            self.clock.advance(step);
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("timed out waiting");
    }
}

/// Connects on its own thread and waits at most 5 s of real time: the handshake's timeouts run on the test clock,
/// which only `Setup::wait` moves, so a connect that cannot finish fails the test instead of hanging it.
fn connect_within_5_s(options: ConnectionOptions, remote_authority: &str, on_state: OnStateChange) -> Result<ManagementConnection, ConnectionError> {
    let (done, result) = std::sync::mpsc::channel();
    let remote_authority = remote_authority.to_owned();
    std::thread::spawn(move || drop(done.send(connect_remote_agent_management(options, &remote_authority, "renderer", on_state))));
    result.recv_timeout(Duration::from_secs(5)).expect("the connect settles within 5 s")
}

/// A call's result, waited for in real time (the server answers on its own thread).
fn settle(mut reply: futures::channel::oneshot::Receiver<crate::ipc::CallResult>) -> crate::ipc::CallResult {
    for _ in 0..5000 {
        if let Some(result) = reply.try_recv().expect("the call is not dropped") {
            return result;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("no reply within 5 s");
}

/// How many log lines are exactly `line`.
fn count(lines: &[String], line: &str) -> usize {
    lines.iter().filter(|candidate| *candidate == line).count()
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36 && text.chars().enumerate().all(|(at, c)| if [8, 13, 18, 23].contains(&at) { c == '-' } else { c.is_ascii_hexdigit() })
}

#[test]
fn the_raw_upgrade_request() {
    let headers = make_raw_socket_headers("/oss-dev", "reconnectionToken=abc&reconnection=false", &[0xfb; 16]);
    assert_eq!(
        headers,
        "GET ws://localhost/oss-dev?reconnectionToken=abc&reconnection=false&skipWebSocketFrames=true HTTP/1.1\r\n\
         Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: +/v7+/v7+/v7+/v7+/v7+w==\r\n\r\n"
    );
}

#[test]
fn the_server_root_path_is_quality_dash_commit() {
    let setup = Setup::new(FakeServerConfig::default(), None);
    let mut options = setup.options();
    assert_eq!(options.server_root_path(), "/oss-dev");
    options.quality = Some("stable".into());
    options.commit = Some("0123abc".into());
    assert_eq!(options.server_root_path(), "/stable-0123abc");
}

fn upgrade_response(rest: &[u8], split_at: usize) -> Result<Vec<u8>, ConnectionError> {
    let (mut client, mut server) = pipe();
    let bytes = [b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n".as_slice(), rest].concat();
    server.write_all(&bytes[..split_at]).unwrap();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        server.write_all(&bytes[split_at..]).unwrap();
        server
    });
    let result = read_upgrade_response(&mut client, Duration::from_millis(1));
    drop(writer.join().unwrap());
    result
}

#[test]
fn data_in_the_same_read_as_the_end_of_the_headers_is_kept() {
    let mut frame = Vec::new();
    encode_frame(&Frame { kind: FrameType::Control, id: 0, ack: 0, data: b"{\"type\":\"sign\"}".to_vec() }, &mut frame);
    let headers = 56;
    assert_eq!(upgrade_response(&frame, headers + frame.len()).unwrap(), frame);
    // The end of the headers split over two reads.
    assert_eq!(upgrade_response(&frame, headers - 2).unwrap(), frame);
    assert_eq!(upgrade_response(b"", 10).unwrap(), b"");
}

#[test]
fn a_socket_that_ends_before_the_headers_do_is_an_error() {
    let (mut client, mut server) = pipe();
    server.write_all(b"HTTP/1.1 400 Bad Request").unwrap();
    server.close();
    assert_eq!(read_upgrade_response(&mut client, Duration::from_millis(1)).unwrap_err().message, "socket ended");
    let (mut client, server) = pipe();
    drop(server);
    client.close();
    let mut writer = client.clone();
    assert_eq!(writer.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(read_upgrade_response(&mut client, Duration::from_millis(1)).unwrap_err().message, "socket ended");
}

#[test]
fn a_management_connection_handshakes_sends_its_ctx_and_calls_a_channel() {
    let config = FakeServerConfig { channels: vec![("echo".into(), Arc::new(Echo))], ..FakeServerConfig::default() };
    let setup = Setup::new(config, None);
    // Not at 0, so the elapsed times below are differences.
    setup.clock.advance(Duration::from_secs(7));
    let connection = setup.connect().unwrap();
    assert!(is_uuid(connection.reconnection_token()));
    assert_eq!(setup.states(), [ConnectionEvent::ConnectionGain]);

    let reply = connection.client().channel("echo").call("ping", "arg".into(), &CancellationToken::none());
    let ctx = Value::Object(json!({ "remoteAuthority": "ssh-remote+test", "clientId": "renderer" }));
    assert_eq!(settle(reply), Ok(Value::Array(vec![ctx.clone(), "ping".into(), "arg".into()])));
    let server = setup.server_log(0);
    assert_eq!(server.ctx, Some(ctx));

    let token = connection.reconnection_token().to_owned();
    assert_eq!(
        server.upgrade_request.lines().next().unwrap(),
        format!("GET ws://localhost/oss-dev?reconnectionToken={token}&reconnection=false&skipWebSocketFrames=true HTTP/1.1")
    );
    let [auth, connection_type] = server.control_messages.as_slice() else { panic!("{:?}", server.control_messages) };
    assert_eq!(auth["type"], "auth");
    assert_eq!(auth["auth"], DEFAULT_CONNECTION_TOKEN);
    assert!(is_uuid(auth["data"].as_str().unwrap()), "{auth}");
    assert_eq!(auth.as_object().unwrap().keys().collect::<Vec<_>>(), ["type", "auth", "data"]);
    // The signed data is the sign request's data (no vsda), and a null commit is left out.
    assert!(is_uuid(connection_type["signedData"].as_str().unwrap()), "{connection_type}");
    assert_eq!(connection_type.as_object().unwrap().keys().collect::<Vec<_>>(), ["type", "signedData", "desiredConnectionType"]);
    assert_eq!(connection_type["type"], "connectionType");
    assert_eq!(connection_type["desiredConnectionType"], 1);

    let lines = setup.lines();
    let prefix = format!("[remote-connection][Management   ][{}…][initial][WebSocket(localhost:4000)]", &token[..5]);
    for step in ["1/6. invoking socketFactory.connect().", "2/6. socketFactory.connect() was successful.", "3/6. sending AuthRequest control message.", "4/6. received SignRequest control message.", "5/6. sending ConnectionTypeRequest control message."] {
        assert_eq!(count(&lines, &format!("{prefix} {step}")), 1, "{step} in {lines:#?}");
    }
    assert_eq!(count(&lines, &format!("{prefix} 6/6. handshake finished, connection is up and running after 0 ms!")), 1, "{lines:#?}");
    assert_eq!(count(&lines, &format!("Creating a socket (renderer-Management-{token})...")), 1, "{lines:#?}");
    assert_eq!(count(&lines, &format!("Creating a socket (renderer-Management-{token}) was successful after 0 ms.")), 1, "{lines:#?}");

    // Closing the window: a Disconnect, and the server disposes the connection at once.
    connection.end();
    let server = setup.factory.servers.lock().unwrap().remove(0).join();
    assert_eq!(server.lines, ["The client has disconnected gracefully, so the connection will be disposed."]);
    assert_eq!(setup.states(), [ConnectionEvent::ConnectionGain]);
}

#[test]
fn the_connection_token_and_commit_are_sent() {
    let config = FakeServerConfig { connection_token: Some("secret".into()), commit: Some("c0ffee".into()), ..FakeServerConfig::default() };
    let mut setup = Setup::new(config, Some("secret"));
    setup.commit = Some("c0ffee".into());
    let connection = setup.connect().unwrap();
    let server = setup.server_log(0);
    assert_eq!(server.control_messages[0]["auth"], "secret");
    assert_eq!(server.control_messages[1]["commit"], "c0ffee");
    assert_eq!(server.control_messages[1].as_object().unwrap().keys().collect::<Vec<_>>(), ["type", "commit", "signedData", "desiredConnectionType"]);
    assert!(server.upgrade_request.starts_with("GET ws://localhost/oss-c0ffee?"), "{}", server.upgrade_request);
    let client_end = setup.factory.client_ends.lock().unwrap()[0].clone();
    assert!(!client_end.is_closed());
    drop(connection);
    assert!(client_end.is_closed(), "dropping the connection closes its socket");
}

#[test]
fn an_empty_connection_token_sends_the_default() {
    let setup = Setup::new(FakeServerConfig::default(), Some(""));
    let connection = setup.connect().unwrap();
    assert_eq!(setup.server_log(0).control_messages[0]["auth"], DEFAULT_CONNECTION_TOKEN);
    drop(connection);
}

#[test]
fn a_refusal_is_a_connection_error_and_five_attempts_each_ask_for_the_address_again() {
    let config = FakeServerConfig { connection_token: Some("secret".into()), ..FakeServerConfig::default() };
    let setup = Setup::new(config, Some("wrong"));
    let error = setup.connect().err().unwrap();
    assert_eq!(error.message, "Connection error: Unauthorized client refused: auth mismatch");
    assert_eq!(error.code, Some(VSCODE_CONNECTION_ERROR));
    assert_eq!(setup.addresses.asked.load(Ordering::SeqCst), 5);
    assert_eq!(setup.factory.connects.load(Ordering::SeqCst), 5);
    assert_eq!(setup.states(), [ConnectionEvent::ReconnectionPermanentFailure { millis_since_last_incoming_data: 0, attempt: 0, handled: false }]);
    let lines = setup.lines();
    for attempt in 1..5 {
        assert_eq!(count(&lines, &format!("[remote-connection][attempt {attempt}] An error occurred in initial connection! Will retry... Error:")), 1, "{lines:#?}");
    }
    assert_eq!(count(&lines, &"[remote-connection][attempt 5]  An error occurred in initial connection! It will be treated as a permanent error. Error:".to_owned()), 1, "{lines:#?}");
    assert_eq!(lines.iter().filter(|line| line.ends_with("received error control message when negotiating connection. Error:")).count(), 5);
    assert_eq!(setup.server_log(4).lines, ["Unauthorized client refused: auth mismatch."]);
}

#[test]
fn a_version_mismatch_is_refused() {
    let config = FakeServerConfig { commit: Some("server".into()), ..FakeServerConfig::default() };
    let mut setup = Setup::new(config, None);
    setup.commit = Some("client".into());
    assert_eq!(setup.connect().err().unwrap().message, "Connection error: Client refused: version mismatch");
}

#[test]
fn a_failed_connect_is_retried_with_a_new_token() {
    let mut setup = Setup::new(FakeServerConfig::default(), None);
    Arc::get_mut(&mut setup.factory).unwrap().refuse_first = 2;
    let connection = setup.connect().unwrap();
    assert_eq!(setup.addresses.asked.load(Ordering::SeqCst), 3);
    let lines = setup.lines();
    let tokens: Vec<&String> = lines.iter().filter(|line| line.starts_with("Creating a socket (") && line.ends_with("...")).collect();
    assert_eq!(tokens.len(), 3);
    assert_ne!(tokens[0], tokens[1]);
    assert_eq!(lines.iter().filter(|line| line.ends_with(") returned an error after 0 ms.")).count(), 2, "{lines:#?}");
    // Each failure is logged by createSocket, connectToRemoteExtensionHostAgent and createInitialConnection.
    assert_eq!(count(&lines, "connect ECONNREFUSED"), 6, "{lines:#?}");
    assert_eq!(lines.iter().filter(|line| line.ends_with(" socketFactory.connect() failed or timed out. Error:")).count(), 2, "{lines:#?}");
    assert_eq!(setup.states(), [ConnectionEvent::ConnectionGain]);
    drop(connection);
}

#[test]
fn no_sign_request_within_10_s_times_out() {
    let setup = Arc::new(Setup::new(FakeServerConfig { silent: true, ..FakeServerConfig::default() }, None));
    let connecting = {
        let setup = setup.clone();
        std::thread::spawn(move || setup.connect().err().unwrap())
    };
    setup.wait(Duration::from_millis(500), || connecting.is_finished());
    let error = connecting.join().unwrap();
    assert_eq!((error.message.as_str(), error.code), ("Time limit reached", Some(ETIMEDOUT)));
    assert_eq!(setup.factory.connects.load(Ordering::SeqCst), 5);
    // `safeDisposeProtocolAndSocket`: each failed attempt closes its socket; the silent server never does.
    assert!(setup.factory.client_ends.lock().unwrap().iter().all(PipeEnd::is_closed));
    assert_eq!(setup.lines().iter().filter(|line| line.ends_with("the handshake timed out. Error:")).count(), 5);
    // Each attempt waited the full 10 s of its clock.
    assert!(setup.clock.now() >= SIGN_REQUEST_TIMEOUT * 5, "{:?}", setup.clock.now());
}

/// A socket whose first read fails with `error`, then ends.
struct FailingRead(Option<io::ErrorKind>);

impl Read for FailingRead {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        match self.0.take() {
            Some(kind) => Err(kind.into()),
            None => Ok(0),
        }
    }
}

impl Write for FailingRead {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Socket for FailingRead {
    fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>> {
        Ok(Box::new(FailingRead(self.0)))
    }

    fn set_read_timeout(&mut self, _timeout: Option<Duration>) -> io::Result<()> {
        Ok(())
    }

    fn shutdown(&self) {}
}

/// A read error fails the upgrade at once; a read timeout is only the poll (`net.Socket` has no read timeout).
#[test]
fn a_read_error_fails_the_upgrade_and_a_timeout_does_not() {
    let error = read_upgrade_response(&mut FailingRead(Some(io::ErrorKind::ConnectionReset)), Duration::from_millis(1)).err().unwrap();
    assert_eq!(error.message, io::Error::from(io::ErrorKind::ConnectionReset).to_string());
    let error = read_upgrade_response(&mut FailingRead(Some(io::ErrorKind::TimedOut)), Duration::from_millis(1)).err().unwrap();
    assert_eq!(error.message, "socket ended");
}

/// A read error is the socket closing with `hadError`; a read timeout or a would-block is not a close.
#[test]
fn a_read_error_closes_the_protocol_with_an_error() {
    let clock = Arc::new(TestClock::default());
    let (socket, _wire) = pipe();
    let mut protocol = PersistentProtocol::new(Box::new(socket), clock, &[], false);
    accept_read(&mut protocol, Err(io::ErrorKind::TimedOut.into()), &[]);
    accept_read(&mut protocol, Err(io::ErrorKind::WouldBlock.into()), &[]);
    accept_read(&mut protocol, Err(io::ErrorKind::Interrupted.into()), &[]);
    assert_eq!(protocol.take_events(), []);
    accept_read(&mut protocol, Err(io::ErrorKind::ConnectionReset.into()), &[]);
    assert_eq!(protocol.take_events(), [ProtocolEvent::SocketClose { had_error: true }]);
}

/// managedSocket.ts `makeRawSocketHeaders`: a new random `Sec-WebSocket-Key` for every socket.
#[test]
fn every_upgrade_has_its_own_nonce() {
    assert_ne!(random_nonce(), random_nonce());
}

#[test]
fn a_connection_error_displays_its_message() {
    assert_eq!(ConnectionError::new("socket ended").to_string(), "socket ended");
}

/// The real socket: the read timeout reaches the stream, and shutdown ends a read on it.
#[test]
fn a_tcp_stream_is_a_socket() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _server = listener.accept().unwrap();
    Socket::set_read_timeout(&mut stream, Some(Duration::from_millis(10))).unwrap();
    assert_eq!(stream.read_timeout().unwrap(), Some(Duration::from_millis(10)));
    let mut clone = stream.try_clone_socket().unwrap();
    Socket::shutdown(&stream);
    assert_eq!(clone.read(&mut [0u8; 4]).unwrap(), 0);
}

/// Dropping a fake server closes its connection, so no test leaves a server thread behind.
#[test]
fn a_dropped_fake_server_closes_its_socket() {
    let setup = Setup::new(FakeServerConfig::default(), None);
    let connection = setup.connect().unwrap();
    let client_end = setup.factory.client_ends.lock().unwrap()[0].clone();
    drop(setup.factory.servers.lock().unwrap().remove(0));
    assert!(client_end.is_closed());
    drop(connection);
}

#[test]
fn the_server_going_away_loses_the_connection_for_good() {
    let setup = Setup::new(FakeServerConfig::default(), None);
    let connection = setup.connect().unwrap();
    setup.factory.servers.lock().unwrap()[0].kill();
    setup.wait(Duration::ZERO, || setup.states().len() == 3);
    assert_eq!(
        setup.states(),
        [
            ConnectionEvent::ConnectionGain,
            ConnectionEvent::ConnectionLost { millis_since_last_incoming_data: 0 },
            ConnectionEvent::ReconnectionPermanentFailure { millis_since_last_incoming_data: 0, attempt: 0, handled: false },
        ]
    );
    let token = connection.reconnection_token().to_owned();
    let prefix = format!("[remote-connection][Management   ][{}…][reconnect]", &token[..5]);
    let lines = setup.lines();
    assert_eq!(count(&lines, &format!("{prefix} received socket close event (hadError: false).")), 1, "{lines:#?}");
    assert_eq!(count(&lines, &format!("{prefix} starting reconnecting loop. You can get more information with the trace log level.")), 1, "{lines:#?}");
    drop(connection);
}

/// A channel that never answers a call.
#[derive(Default)]
struct Unanswered(Mutex<Vec<Reply>>);

impl ServerChannel for Unanswered {
    fn call(&self, _ctx: &Value, _command: &str, _arg: Value, _token: CancellationToken, reply: Reply) {
        self.0.lock().unwrap().push(reply);
    }

    fn listen(&self, _ctx: &Value, _event: &str, _arg: Value, _sink: EventSink) -> Box<dyn Send> {
        Box::new(())
    }
}

fn unanswered_setup() -> Setup {
    Setup::new(FakeServerConfig { channels: vec![("unanswered".into(), Arc::new(Unanswered::default()))], ..FakeServerConfig::default() }, None)
}

/// abstractRemoteAgentService.ts L253-255: the permanent failure's `acceptDisconnect` fires `onDidDispose`, which
/// disposes the connection and its ipc client, so a call still waiting for its reply rejects `Canceled`.
#[test]
fn a_permanent_failure_cancels_a_pending_call() {
    let setup = unanswered_setup();
    let connection = setup.connect().unwrap();
    let reply = connection.client().channel("unanswered").call("wait", Value::Undefined, &CancellationToken::none());
    setup.factory.servers.lock().unwrap()[0].kill();
    assert_eq!(settle(reply), Err(CallError::Canceled));
    assert_eq!(setup.states().len(), 3, "{:?}", setup.states());
    drop(connection);
}

/// The server's Disconnect (`_cleanResources`) is `onDidDispose` too: the pending call rejects `Canceled`, and the
/// disposed connection reports no loss for the socket that closes after it.
#[test]
fn a_disconnect_from_the_server_cancels_a_pending_call() {
    let setup = unanswered_setup();
    let connection = setup.connect().unwrap();
    let reply = connection.client().channel("unanswered").call("wait", Value::Undefined, &CancellationToken::none());
    setup.factory.servers.lock().unwrap()[0].disconnect();
    assert_eq!(settle(reply), Err(CallError::Canceled));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(setup.states(), [ConnectionEvent::ConnectionGain]);
    drop(connection);
}

#[test]
fn a_silent_link_times_out() {
    let setup = Setup::new(FakeServerConfig::default(), None);
    let connection = setup.connect().unwrap();
    let client_end: PipeEnd = setup.factory.client_ends.lock().unwrap()[0].clone();
    // The server stops reading and writing, its socket open: a link that died without a close.
    setup.factory.servers.lock().unwrap()[0].stall();
    setup.wait(Duration::from_millis(500), || setup.states().len() == 3);
    let lines = setup.lines();
    // The messages the server never acked (the ctx) time out in the same tick as the keepalive check;
    // either reason is the 20 s without data.
    let timeouts = lines.iter().filter(|line| {
        let event = line.split_once("] received socket timeout event (reason: ").map(|(_, rest)| rest);
        event.is_some_and(|rest| rest.starts_with("unacknowledgedMessage, unacknowledgedMsgCount: ") || rest.starts_with("keepAlive, "))
    });
    assert_eq!(timeouts.count(), 1, "{lines:#?}");
    let states = setup.states();
    assert!(matches!(states[1], ConnectionEvent::ConnectionLost { millis_since_last_incoming_data } if millis_since_last_incoming_data >= 20000), "{states:?}");
    drop(client_end);
    drop(connection);
}

#[test]
fn grace_time_is_sanitized() {
    // remoteAgentConnection.ts `sanitizeGraceTime`.
    for (candidate, sanitized) in [(f64::NAN, 7.0), (f64::INFINITY, 7.0), (-1.0, 7.0), (0.0, 0.0), (1500.9, 1500.0), (1e300, 9_007_199_254_740_991.0)] {
        assert_eq!(sanitize_grace_time(candidate, 7.0), sanitized, "{candidate}");
    }
}

#[test]
fn applying_the_grace_time_logs_it() {
    let setup = Setup::new(FakeServerConfig::default(), None);
    let connection = setup.connect().unwrap();
    connection.update_grace_time(10_800_500.7);
    let token = connection.reconnection_token().to_owned();
    let line = format!("[remote-connection][Management   ][{}…][initial] Applying reconnection grace time: 10800500ms (10800s)", &token[..5]);
    assert_eq!(count(&setup.lines(), &line), 1, "{:#?}", setup.lines());
}

mod transcript;
