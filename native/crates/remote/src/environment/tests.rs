use super::*;
use crate::connection::{Address, AddressProvider, ConnectionError, ConnectionOptions, ManagementConnection, connect_remote_agent_management};
use crate::ipc::{EventSink, Reply, ServerChannel};
use crate::testing::{EnvironmentReply, FakeEnvironment, FakeServerConfig, FakeSocketFactory, TestClock};
use std::sync::Arc;
use std::time::Duration;

struct Localhost;

impl AddressProvider for Localhost {
    fn get_address(&self) -> Result<Address, ConnectionError> {
        Ok(Address { host: "localhost".into(), port: 4000, connection_token: None })
    }
}

/// Answers `getEnvironmentData` with a fixed value.
struct Fixed(Value);

impl ServerChannel for Fixed {
    fn call(&self, _ctx: &Value, _command: &str, _arg: Value, _token: CancellationToken, reply: Reply) {
        reply.resolve(self.0.clone());
    }

    fn listen(&self, _ctx: &Value, _event: &str, _arg: Value, _sink: EventSink) -> Box<dyn Send> {
        Box::new(())
    }
}

fn connect(channel: Arc<dyn ServerChannel>) -> ManagementConnection {
    let clock = Arc::new(TestClock::default());
    let config = FakeServerConfig { channels: vec![(CHANNEL.into(), channel)], ..FakeServerConfig::default() };
    let options = ConnectionOptions {
        commit: None,
        quality: None,
        address_provider: Arc::new(Localhost),
        socket_factory: Arc::new(FakeSocketFactory::new(config, clock.clone())),
        clock,
        log: Arc::new(|_, _| {}),
        read_poll: Duration::from_millis(2),
    };
    connect_remote_agent_management(options, "ssh-remote+box", "renderer", Arc::new(|_: &_| {})).unwrap()
}

fn fetch(connection: &ManagementConnection, profile: Option<&str>) -> Result<RemoteEnvironment, CallError> {
    let reply = get_environment_data(&connection.client().channel(CHANNEL), "ssh-remote+box", profile);
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || drop(done.send(futures::executor::block_on(reply))));
    result.recv_timeout(Duration::from_secs(5)).expect("the call settles within 5 s")
}

#[test]
fn the_call_sends_its_arguments_and_revives_the_reply() {
    let fake = Arc::new(FakeEnvironment::new("/home/dev"));
    let connection = connect(fake.clone());
    let environment = fetch(&connection, Some("abc")).unwrap();
    assert_eq!(environment, RemoteEnvironment::revive(&fake.dto("ssh-remote+box")));
    assert_eq!(*fake.requests.lock().unwrap(), [json!({ "remoteAuthority": "ssh-remote+box", "profile": "abc" })]);
}

#[test]
fn a_rejected_call_is_its_error() {
    let fake = Arc::new(FakeEnvironment::new("/home/dev"));
    *fake.reply.lock().unwrap() = EnvironmentReply::Reject("no environment".into());
    let connection = connect(fake);
    assert_eq!(fetch(&connection, None), Err(CallError::Error(ErrorData { message: "no environment".into(), name: Some("Error".into()), stack: None })));
}

#[test]
fn an_undefined_or_null_reply_fails_as_reading_it_throws() {
    for (reply, of) in [(Value::Undefined, "undefined"), (Value::Object(serde_json::Value::Null), "null")] {
        let connection = connect(Arc::new(Fixed(reply)));
        let message = format!("Cannot read properties of {of} (reading 'reconnectionGraceTime')");
        assert_eq!(fetch(&connection, None), Err(CallError::Error(ErrorData { message, name: Some("TypeError".into()), stack: None })));
    }
}

#[test]
fn another_reply_revives_as_empty() {
    let connection = connect(Arc::new(Fixed(Value::Object(json!("text")))));
    assert_eq!(fetch(&connection, None), Ok(RemoteEnvironment::revive(&serde_json::Value::Null)));
    assert_eq!(RemoteEnvironment::revive(&serde_json::Value::Null).reconnection_grace_time, 10_800_000.0);
}

#[test]
fn revives_the_dto() {
    let fake = FakeEnvironment::new("/home/dev");
    let environment = RemoteEnvironment::revive(&fake.dto("ssh-remote+box"));
    let uri = |path: &str| Some(UriComponents { scheme: "vscode-remote".into(), authority: "ssh-remote+box".into(), path: path.into(), ..UriComponents::default() });
    assert_eq!(environment.pid, Some(4242));
    assert_eq!(environment.connection_token, "");
    assert_eq!(environment.app_root, uri("/home/dev/.vsrustium-server/bin/dev"));
    assert_eq!(environment.exec_path, "/home/dev/.vsrustium-server/bin/dev/node");
    assert_eq!(environment.tmp_dir, uri("/tmp"));
    assert_eq!(environment.settings_path, uri("/home/dev/.vsrustium-server/data/Machine/settings.json"));
    assert_eq!(environment.mcp_resource, uri("/home/dev/.vsrustium-server/data/Machine/mcp.json"));
    assert_eq!(environment.logs_path, uri("/home/dev/.vsrustium-server/data/logs/20261209T000000"));
    assert_eq!(environment.extension_host_logs_path, uri("/home/dev/.vsrustium-server/data/logs/20261209T000000/exthost1"));
    assert_eq!(environment.global_storage_home, uri("/home/dev/.vsrustium-server/data/User/globalStorage"));
    assert_eq!(environment.workspace_storage_home, uri("/home/dev/.vsrustium-server/data/User/workspaceStorage"));
    assert_eq!(environment.local_history_home, uri("/home/dev/.vsrustium-server/data/User/History"));
    assert_eq!(environment.user_home, uri("/home/dev"));
    assert_eq!(environment.os, Some(OperatingSystem::Linux));
    assert_eq!(environment.arch, "x64");
    assert_eq!(environment.marks, json!([]));
    assert!(!environment.use_host_proxy);
    assert_eq!(environment.profiles["all"], json!([]));
    assert!(!environment.is_unsupported_glibc);
    assert_eq!(environment.reconnection_grace_time, 10_800_000.0);
}

#[test]
fn revive_copies_components_verbatim_and_keeps_flags() {
    let data = json!({
        "userHome": { "scheme": "file", "path": "/h", "query": "q", "fragment": "f" },
        "tmpDir": null,
        "os": 1,
        "useHostProxy": true,
        "isUnsupportedGlibc": true,
        "reconnectionGraceTime": 5,
    });
    let environment = RemoteEnvironment::revive(&data);
    assert_eq!(environment.user_home, Some(UriComponents { scheme: "file".into(), authority: String::new(), path: "/h".into(), query: "q".into(), fragment: "f".into() }));
    assert_eq!(environment.tmp_dir, None);
    assert_eq!(environment.os, Some(OperatingSystem::Windows));
    assert_eq!(RemoteEnvironment::revive(&json!({ "os": 2 })).os, Some(OperatingSystem::Macintosh));
    assert_eq!(RemoteEnvironment::revive(&json!({ "os": 4 })).os, None);
    assert!(environment.use_host_proxy);
    assert!(environment.is_unsupported_glibc);
    assert_eq!(environment.reconnection_grace_time, 5.0);
}

#[test]
fn defaults_the_grace_time() {
    // remoteAgentEnvironmentChannel.ts `reviveEnvironment`: a number >= 0, else ProtocolConstants.ReconnectionGraceTime.
    for sent in [json!(null), json!("10"), json!(-1)] {
        assert_eq!(RemoteEnvironment::revive(&json!({ "reconnectionGraceTime": sent })).reconnection_grace_time, 10_800_000.0, "{sent}");
    }
    assert_eq!(RemoteEnvironment::revive(&json!({ "reconnectionGraceTime": 0 })).reconnection_grace_time, 0.0);
}

#[test]
fn the_arguments_leave_out_the_default_profile() {
    assert_eq!(environment_args("ssh-remote+box", None), Value::Object(json!({ "remoteAuthority": "ssh-remote+box" })));
    assert_eq!(environment_args("ssh-remote+box", Some("abc")), Value::Object(json!({ "remoteAuthority": "ssh-remote+box", "profile": "abc" })));
}

/// The fake's other answers, as the server's `ChannelServer` gives them: an unknown command, and arguments that are
/// not an object.
#[test]
fn the_fake_environment_refuses_other_commands_and_arguments() {
    let connection = connect(Arc::new(FakeEnvironment::new("/home/dev")));
    let channel = connection.client().channel(CHANNEL);
    for (command, arg, message) in [("getDiagnosticInfo", Value::Object(json!({})), "IPC Command getDiagnosticInfo not found"), ("getEnvironmentData", Value::Undefined, "invalid arguments")] {
        let reply = channel.call(command, arg, &CancellationToken::none());
        let result = futures::executor::block_on(reply).expect("the fake answers");
        assert_eq!(result, Err(CallError::Error(ErrorData { message: message.into(), ..ErrorData::default() })));
    }
}
