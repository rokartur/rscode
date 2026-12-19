use super::*;

// Explicitly opt in by naming a configured OAuth server. Only initialize and
// discover tools; never invoke a tool or print account-specific metadata.
#[test]
#[ignore = "requires a configured OAuth MCP server and interactive browser consent"]
fn live_oauth_discovery() -> Result<(), String> {
    let name = std::env::var("RSCODE_MCP_OAUTH_SERVER")
        .map_err(|_| "Set RSCODE_MCP_OAUTH_SERVER to a configured server name")?;
    let target = target(&name, None)?;
    if target.server.oauth.is_none() || !target.server.headers.is_empty() {
        return Err("Expected an OAuth-only server without custom headers".into());
    }
    let client = target.connect(
        &std::env::temp_dir(),
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    if client.tools().is_empty() {
        return Err("Authorized but no tools were advertised".into());
    }
    Ok(())
}

#[test]
fn filters_non_stdio_and_disabled_entries() {
    let servers = definitions(
        br#"{"mcpServers":{
        "remote":{"url":"https://example.invalid","command":"ignored"},
        "off":{"command":"ignored","disabled":true},
        "bad":{"command":42},"sse":{"type":"sse","command":"ignored"},
        "local":{"type":"stdio","command":"mock"},"implicit":{"command":"mock"}
    }}"#,
    );
    assert_eq!(
        servers.into_keys().collect::<Vec<_>>(),
        ["implicit", "local"]
    );
}

#[cfg(unix)]
fn mock(mode: &str, timeout: Duration) -> Result<Client, String> {
    // -I -S ignores project modules, user site packages and Python environment.
    let script = r#"
import sys, json, os, time
mode = sys.argv[1]
assert sys.argv[2] == '$(not-an-expansion) $HOME'
assert os.environ['MOCK'] == 'literal'
def read(): return json.loads(input())
def send(**msg): print(json.dumps(dict(jsonrpc='2.0', **msg)), flush=True)
r = read()
assert r['method'] == 'initialize'
if mode == 'stall': time.sleep(10)
if mode == 'oversize': print('a' * 1100000, flush=True); sys.exit()
if mode == 'wrong': send(id=42, result={}); sys.exit()
send(id=r['id'], result=dict(protocolVersion=r['params']['protocolVersion'], capabilities={'tools':{}}))
assert read()['method'] == 'notifications/initialized'
r = read()
assert r['method'] == 'tools/list'
send(method='notifications/message', params={})
send(method='ping', id='p')
assert read() == dict(jsonrpc='2.0', id='p', result={})
send(id=r['id'], result=dict(tools=[], nextCursor='next'))
r = read()
assert r['params']['cursor'] == 'next'
send(id=r['id'], result=dict(tools=[dict(name='echo', inputSchema=dict(type='object'), extra=123)]))
while True:
    r = read()
    assert r['method'] == 'tools/call' and r['params']['name'] == 'echo'
    text = r['params']['arguments']['text']
    if text == 'rpc': send(id=r['id'], error=dict(code=-1,message='private'))
    elif text == 'tool': send(id=r['id'], result=dict(isError=True, content=[dict(type='text',text='private')]))
    elif text == 'structured': send(id=r['id'], result=dict(structuredContent={'ok':True}))
    else: send(id=r['id'], result=dict(content=[dict(type='text', text=text)]))
"#;
    let server = Server {
        command: if Path::new("/usr/bin/python3").is_file() {
            "/usr/bin/python3"
        } else {
            "python3"
        }
        .into(),
        args: ["-I", "-S", "-c", script, mode, "$(not-an-expansion) $HOME"]
            .map(String::from)
            .into(),
        env: BTreeMap::from([("MOCK".into(), "literal".into())]),
        oauth: None,
        headers: Default::default(),
        disabled: false,
        kind: None,
        url: None,
    };
    Client::start(server, Path::new("/"), timeout)
}

#[cfg(unix)]
#[test]
fn mock_stdio_discovery_and_calls() {
    let mut client = mock("ok", Duration::from_secs(5)).unwrap();
    assert_eq!(client.tools()[0]["extra"], 123);
    assert!(client.call("unknown", &json!({})).is_err());
    for mode in ["rpc", "tool"] {
        let error = client.call("echo", &json!({"text": mode})).unwrap_err();
        assert!(!error.contains("private"));
    }
    assert_eq!(
        client
            .call("echo", &json!({"text":"hello\nworld"}))
            .unwrap(),
        "hello\nworld"
    );
    assert_eq!(
        client.call("echo", &json!({"text":"structured"})).unwrap(),
        r#"{"ok":true}"#
    );
    let result = client
        .call("echo", &json!({"text":"界".repeat(24000)}))
        .unwrap();
    assert!(result.len() <= OUTPUT && result.ends_with("[truncated]"));
    assert!(
        client
            .call("echo", &json!({"text":"x".repeat(FRAME)}))
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn mock_rejects_bad_frames_and_times_out() {
    assert_eq!(
        mock("wrong", Duration::from_secs(5)).err().unwrap(),
        INVALID
    );
    assert_eq!(
        mock("oversize", Duration::from_secs(5)).err().unwrap(),
        "MCP message too large"
    );
    let start = Instant::now();
    assert_eq!(
        mock("stall", Duration::from_millis(250)).err().unwrap(),
        "MCP request timed out"
    );
    assert!(start.elapsed() < Duration::from_secs(5));
}
