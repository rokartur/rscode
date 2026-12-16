//! S3: a management connection to the real server (port/tools/build-reh in the remote fixture), recorded once into
//! port/fixtures/remote/transcript-management.bin (how: port/fixtures/remote/transcript.md) and replayed here, so the
//! server's bytes are the real ones, not this port's reading of remoteExtensionHostAgentServer.ts.

use super::*;
use crate::clock::SystemClock;
use crate::ipc::{BufferReader, deserialize, serialize};
use crate::testing::transcript::{Masks, RecordingSocketFactory, ReplaySocketFactory, Side, Transcript, Unit, control_json};

const RECORDED: &[u8] = include_bytes!("../../../../../../port/fixtures/remote/transcript-management.bin");
/// The authority the recording connected as (open-remote-ssh's `ssh-remote+<host>` for the fixture's `vsr-test`).
const AUTHORITY: &str = "ssh-remote+vsr-test";
/// The masked connection token (a uuid) and commit of the recording.
const CONNECTION_TOKEN: &str = "CONNECTION_TOKEN____________________";
const COMMIT: &str = "COMMIT__________________________________";
/// The recorded server's product quality (port/product.json).
const QUALITY: &str = "stable";

fn recorded() -> Transcript {
    Transcript::decode(RECORDED).expect("the recorded transcript decodes")
}

struct FixedAddress(Address);

impl AddressProvider for FixedAddress {
    fn get_address(&self) -> Result<Address, ConnectionError> {
        Ok(self.0.clone())
    }
}

/// remoteAgentEnvironmentChannel.ts `getEnvironmentData`'s args for the default profile (`profile: undefined` is
/// left out by JSON.stringify).
fn get_environment_data(connection: &ManagementConnection) -> crate::ipc::CallResult {
    let args = Value::Object(json!({ "remoteAuthority": AUTHORITY }));
    settle(connection.client().channel("remoteextensionsenvironment").call("getEnvironmentData", args, &CancellationToken::none()))
}

/// Units as escaped text, for a readable assertion failure.
fn text(units: &[Unit]) -> Vec<String> {
    units.iter().map(|unit| unit.bytes.escape_ascii().to_string()).collect()
}

fn server_units() -> Vec<Unit> {
    recorded().from(Side::Server).filter(|unit| !unit.is_timer_frame()).cloned().collect()
}

/// Records the transcript from a running server. Not a test of this tree: run by hand as transcript.md says, with
/// REMOTE_RECORD=<output file>, REMOTE_RECORD_PORT (the forwarded server port on 127.0.0.1), REMOTE_RECORD_TOKEN (the
/// server's connection token) and REMOTE_RECORD_COMMIT (its product commit, the app's).
#[test]
#[ignore = "needs a running server; REMOTE_RECORD=<file>, see port/fixtures/remote/transcript.md"]
fn record_a_management_connection_to_a_real_server() {
    let Ok(path) = std::env::var("REMOTE_RECORD") else { return };
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let (port, token, commit) = (var("REMOTE_RECORD_PORT").parse().expect("a port"), var("REMOTE_RECORD_TOKEN"), var("REMOTE_RECORD_COMMIT"));
    let factory = Arc::new(RecordingSocketFactory::new(Arc::new(TcpSocketFactory)));
    let options = ConnectionOptions {
        commit: Some(commit.clone()),
        quality: Some(QUALITY.into()),
        address_provider: Arc::new(FixedAddress(Address { host: "127.0.0.1".into(), port, connection_token: Some(token.clone()) })),
        socket_factory: factory.clone(),
        clock: Arc::new(SystemClock::new()),
        log: Arc::new(|level, line| eprintln!("{level:?} {line}")),
        read_poll: READ_POLL,
    };
    let connection = connect_remote_agent_management(options, AUTHORITY, "renderer", Arc::new(|_: &ConnectionEvent| {})).expect("the server accepts the connection");
    let environment = get_environment_data(&connection);
    assert!(matches!(environment, Ok(Value::Object(_))), "{environment:?}");
    connection.end();

    let [transcript] = factory.transcripts().try_into().expect("one connection");
    // The fake server's Sec-WebSocket-Accept is the real one's.
    let accept = |key: &str| STANDARD.encode(sha1_smol::Sha1::from(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")).digest().bytes());
    let header = |side| String::from_utf8(transcript.from(side).next().expect("an upgrade").bytes.clone()).expect("text");
    let (request, response) = (header(Side::Client), header(Side::Server));
    let key = crate::testing::transcript::header(&request, "Sec-WebSocket-Key").expect("a nonce");
    assert_eq!(crate::testing::transcript::header(&response, "Sec-WebSocket-Accept"), Some(accept(key).as_str()));

    let mut masks = Masks::default();
    masks.add("CONNECTION_TOKEN", &token);
    masks.add("COMMIT", &commit);
    for unit in &transcript.units {
        match unit.from {
            Side::Client => masks.learn_client(unit),
            Side::Server => masks.learn_server(unit),
        }
    }
    let bytes = transcript.masked(&masks).encode();
    let home = std::env::var("HOME").unwrap_or_default();
    for secret in [token.as_str(), commit.as_str(), home.as_str()].into_iter().filter(|secret| !secret.is_empty()) {
        assert!(!bytes.windows(secret.len()).any(|window| window == secret.as_bytes()), "{secret} is masked");
    }
    std::fs::write(&path, bytes).expect("the transcript is written");
}

/// Replays the recording to the port's client: every unit the client sends (acks and keepalives aside) is the one the
/// real server was sent, up to the Disconnect of `end`, and it reads the server's answers.
#[test]
fn the_client_sends_the_recorded_bytes_and_reads_the_real_servers() {
    let factory = Arc::new(ReplaySocketFactory::new(recorded()));
    let options = ConnectionOptions {
        commit: Some(COMMIT.into()),
        quality: Some(QUALITY.into()),
        address_provider: Arc::new(FixedAddress(Address { host: "127.0.0.1".into(), port: 4000, connection_token: Some(CONNECTION_TOKEN.into()) })),
        socket_factory: factory.clone(),
        clock: Arc::new(TestClock::default()),
        log: Arc::new(|_, _| {}),
        read_poll: Duration::from_millis(2),
    };
    let connection = connect_within_5_s(options, AUTHORITY, Arc::new(|_: &ConnectionEvent| {})).expect("the recorded server accepts the client");
    let environment = get_environment_data(&connection);
    connection.end();
    let expected: Vec<Unit> = recorded().from(Side::Client).filter(|unit| !unit.is_timer_frame()).cloned().collect();
    assert_eq!(text(&factory.join()), text(&expected));

    // The recorded getEnvironmentData answer, revived by the codec: the paths are vscode-remote uris of the authority
    // (the server's uriTransformer), the token is the server's.
    let Ok(Value::Object(environment)) = environment else { panic!("{environment:?}") };
    assert_eq!(environment["connectionToken"], CONNECTION_TOKEN);
    assert_eq!(environment["userHome"], json!({ "$mid": 1, "path": "/home/test", "scheme": "vscode-remote", "authority": AUTHORITY }));
    assert_eq!(environment["os"], 3, "OperatingSystem.Linux");
    assert_eq!(environment["arch"], "x64");
}

/// The real server's side of the handshake, byte for byte (masked values aside).
#[test]
fn the_real_server_upgrades_signs_accepts_and_initializes() {
    let units = server_units();
    assert_eq!(
        units[0].bytes.escape_ascii().to_string(),
        "HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\nSec-WebSocket-Accept: ACCEPT______________________\\r\\n\\r\\n"
    );
    // Control frames carry id 0 and ack 0.
    let control = |unit: &Unit| (unit.bytes[..9].to_vec(), String::from_utf8(unit.data().to_vec()).expect("json"));
    assert_eq!(control(&units[1]), (vec![2, 0, 0, 0, 0, 0, 0, 0, 0], r#"{"type":"sign","data":"SERVER_SIGN_DATA____________________","signedData":"SERVER_SIGNED_DATA__________________"}"#.to_owned()));
    assert_eq!(control(&units[2]), (vec![2, 0, 0, 0, 0, 0, 0, 0, 0], r#"{"type":"ok"}"#.to_owned()));
    // ipc.ts `ChannelServer`'s first message: `[ResponseType.Initialize]` and no body, the server's first regular
    // message (id 1), acking the client's ctx (id 1).
    let mut initialize = Vec::new();
    serialize(&mut initialize, &Value::Array(vec![Value::Int(200)]));
    serialize(&mut initialize, &Value::Undefined);
    assert_eq!(units[3].bytes[..9], [1, 0, 0, 0, 1, 0, 0, 0, 1]);
    assert_eq!(units[3].data(), initialize);
}

/// The client's side as the real server read it: the upgrade request and the two handshake messages.
#[test]
fn the_real_server_was_sent_the_raw_upgrade_auth_and_connection_type() {
    let units: Vec<Unit> = recorded().from(Side::Client).cloned().collect();
    assert_eq!(
        units[0].bytes.escape_ascii().to_string(),
        format!(
            "GET ws://localhost/{QUALITY}-{COMMIT}?reconnectionToken=RECONNECTION_TOKEN__________________&reconnection=false&skipWebSocketFrames=true HTTP/1.1\\r\\n\
             Connection: Upgrade\\r\\nUpgrade: websocket\\r\\nSec-WebSocket-Key: NONCE___________________\\r\\n\\r\\n"
        )
    );
    assert_eq!(control_json(&units[1]), Some(json!({ "type": "auth", "auth": CONNECTION_TOKEN, "data": "CLIENT_SIGN_DATA____________________" })));
    // The signed data is the sign request's `data`, echoed (no vsda).
    assert_eq!(control_json(&units[2]), Some(json!({ "type": "connectionType", "commit": COMMIT, "signedData": "SERVER_SIGN_DATA____________________", "desiredConnectionType": 1 })));
}

/// The getEnvironmentData DTO the real server sent, as ipc.ts serialized it: `[ResponseType.PromiseSuccess, id]` and
/// the DTO as JSON, every key of IRemoteAgentEnvironmentDTO in the server's order.
#[test]
fn the_real_servers_environment_data() {
    let response = server_units().into_iter().find(|unit| unit.frame_type() == Some(1) && unit.data().windows(9).any(|window| window == b"userHome\"")).expect("the getEnvironmentData response");
    let mut reader = BufferReader::new(response.data());
    assert_eq!(deserialize(&mut reader).unwrap(), Value::Array(vec![Value::Int(201), Value::Int(0)]));
    let Value::Object(dto) = deserialize(&mut reader).unwrap() else { panic!("a JSON body") };
    let keys: Vec<&str> = dto.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "pid", "connectionToken", "appRoot", "execPath", "tmpDir", "settingsPath", "mcpResource", "logsPath", "extensionHostLogsPath", "globalStorageHome", "workspaceStorageHome", "localHistoryHome",
            "userHome", "os", "arch", "marks", "useHostProxy", "profiles", "isUnsupportedGlibc", "reconnectionGraceTime"
        ]
    );
    let remote = |path: &str| json!({ "$mid": 1, "path": path, "scheme": "vscode-remote", "authority": AUTHORITY });
    assert_eq!(dto["appRoot"], remote(&format!("/home/test/.vsrustium-server/bin/{COMMIT}")));
    assert_eq!(dto["settingsPath"], remote("/home/test/.vsrustium-server/data/Machine/settings.json"));
    assert_eq!(dto["reconnectionGraceTime"], 10_800_000);
}

/// S2's fake server answers the handshake with the real server's bytes (masked values aside).
#[test]
fn the_fake_server_answers_the_handshake_like_the_real_one() {
    let config = FakeServerConfig { connection_token: Some(CONNECTION_TOKEN.into()), commit: Some(COMMIT.into()), ..FakeServerConfig::default() };
    let mut setup = Setup::new(config, Some(CONNECTION_TOKEN));
    setup.commit = Some(COMMIT.into());
    let recorder = Arc::new(RecordingSocketFactory::new(setup.factory.clone()));
    let options = ConnectionOptions { socket_factory: recorder.clone(), quality: Some(QUALITY.into()), ..setup.options() };
    let connection = connect_within_5_s(options, AUTHORITY, Arc::new(|_: &ConnectionEvent| {})).unwrap();
    drop(connection);
    let [transcript] = recorder.transcripts().try_into().expect("one connection");
    let mut masks = Masks::default();
    for unit in &transcript.units {
        masks.learn_server(unit);
    }
    let fake: Vec<Unit> = transcript.masked(&masks).from(Side::Server).take(3).cloned().collect();
    assert_eq!(text(&fake), text(&server_units()[..3]));
}
