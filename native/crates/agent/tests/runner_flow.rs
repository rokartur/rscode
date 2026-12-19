use rscode_agent::{
    provider::Provider,
    runner::{Run, Update},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
const USER: &str = "Please read sample.txt";
const CALL: &str = "call_read_1";
const SECRET: &str = "SECRET_FILE_BODY_9f3c";
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fx {
    base: String,
    root: PathBuf,
    rx: mpsc::Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Fx {
    fn new() -> Self {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = l.local_addr().unwrap();
        l.set_nonblocking(true).unwrap();
        let root = std::env::temp_dir().join(format!(
            "rscode_agent_flow_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("sample.txt"), SECRET).unwrap();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let join = thread::spawn(move || serve(l, tx, stop2));
        Self {
            base: format!("http://{addr}/v1"),
            root,
            rx,
            stop,
            join: Some(join),
        }
    }
    fn requests(&self) -> Vec<Value> {
        (0..2)
            .map(|_| {
                let bytes = self
                    .rx
                    .recv_timeout(Duration::from_secs(3))
                    .expect("server request");
                serde_json::from_slice(&bytes).expect("request json")
            })
            .collect()
    }
}
impl Drop for Fx {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn serve(l: TcpListener, tx: mpsc::Sender<Vec<u8>>, stop: Arc<AtomicBool>) {
    let mut served = 0;
    while !stop.load(Ordering::Relaxed) && served < 4 {
        match l.accept() {
            Ok((mut s, _)) => {
                served += 1;
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                let body = read_body(&mut s).unwrap_or_default();
                let fail_followup = served == 2
                    && String::from_utf8_lossy(&body).contains("simulate-provider-failure");
                let request: Value = serde_json::from_slice(&body).unwrap_or_default();
                let _ = tx.send(body);
                if let Some(action) = request["model"]
                    .as_str()
                    .and_then(|m| m.strip_prefix("review-test-"))
                {
                    let (name, args) = match served {
                        1 => ("delegate_review", json!({"task":"Inspect sample.txt"})),
                        2 if action != "routed" => (action, json!({"path":"sample.txt"})),
                        _ => {
                            let _ = write_sse(&mut s, false);
                            continue;
                        }
                    };
                    let delta = json!({"role":"assistant","tool_calls":[{"index":0,"id":format!("call_{served}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]});
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\ndata: [DONE]\n\n",
                        chunk(delta, json!("tool_calls"))
                    );
                } else if fail_followup {
                    let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                } else {
                    let _ = write_sse(&mut s, served == 1);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(_) => break,
        }
    }
}
fn read_body(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let (mut buf, mut tmp, mut head) = (Vec::new(), [0u8; 4096], None);
    while head.is_none() {
        let n = s.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        head = buf.windows(4).position(|w| w == b"\r\n\r\n");
    }
    let Some(h) = head else {
        return Ok(Vec::new());
    };
    let lower = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
    let len: usize = lower
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let need = h + 4 + len;
    while buf.len() < need {
        let n = s.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = buf[h + 4..need.min(buf.len())].to_vec();
    let request: Value = serde_json::from_slice(&body)?;
    let expected = match request["model"].as_str() {
        Some("review-test-routed") => "parent-fixture",
        Some("child-fixture") => "review-fixture",
        _ => return Ok(body),
    };
    assert!(
        lower
            .lines()
            .any(|line| line == format!("authorization: bearer {expected}"))
    );
    Ok(body)
}
fn write_sse(s: &mut TcpStream, tool: bool) -> io::Result<()> {
    s.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    )?;
    for e in if tool { tool_events() } else { text_events() } {
        s.write_all(b"data: ")?;
        s.write_all(e.as_bytes())?;
        s.write_all(b"\n\n")?;
    }
    s.write_all(b"data: [DONE]\n\n")?;
    s.flush()
}
fn chunk(delta: Value, finish: Value) -> String {
    json!({"id":"chatcmpl-test","object":"chat.completion.chunk","created":0,"model":"test-model",
        "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
    .to_string()
}
fn tool_events() -> Vec<String> {
    vec![
        chunk(
            json!({"role":"assistant","tool_calls":[{"index":0,"id":CALL,"type":"function","function":{"name":"read_file","arguments":""}}]}),
            Value::Null,
        ),
        chunk(
            json!({"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":\"sam"}}]}),
            Value::Null,
        ),
        chunk(
            json!({"tool_calls":[{"index":0,"function":{"arguments":"ple.txt\"}"}}]}),
            Value::Null,
        ),
        chunk(json!({}), json!("tool_calls")),
    ]
}
fn text_events() -> Vec<String> {
    vec![
        chunk(
            json!({"role":"assistant","content":"sample.txt read "}),
            Value::Null,
        ),
        chunk(json!({"content":"successfully"}), Value::Null),
        chunk(json!({}), json!("stop")),
    ]
}
#[test]
fn completed_tool_survives_followup_error() {
    let fx = Fx::new();
    let run = Run::start(
        Provider::new(&fx.base, "simulate-provider-failure").unwrap(),
        vec![json!({"role":"user","content":USER})],
        None,
        Some(fx.root.clone()),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline);
        match run.poll() {
            Some(Update::Approval(name, _)) => {
                assert_eq!(name, "read_file");
                run.approve(true);
            }
            Some(Update::Finished(result)) => {
                assert!(result.is_err());
                break;
            }
            _ => thread::sleep(Duration::from_millis(5)),
        }
    }
    let rows = run.interrupted_messages();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["tool_call_id"], CALL);
    assert!(rows[1]["content"].as_str().unwrap().contains(SECRET));
}
#[test]
fn stop_at_approval_records_unknown_outcome_without_reading_file() {
    let fx = Fx::new();
    let run = Run::start(
        Provider::new(&fx.base, "test-model").unwrap(),
        vec![json!({"role":"user","content":USER})],
        None,
        Some(fx.root.clone()),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(run.poll(), Some(Update::Approval(..))) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    run.cancel();
    let rows = run.interrupted_messages();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["tool_call_id"], CALL);
    assert!(
        rows[1]["content"]
            .as_str()
            .unwrap()
            .contains("outcome unknown")
    );
    assert!(!serde_json::to_string(&rows).unwrap().contains(SECRET));
}
fn drive(run: Run, approve: bool) -> (Vec<Value>, Vec<String>, Vec<(String, Value)>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut texts = Vec::new();
    let mut approvals = Vec::new();
    loop {
        if Instant::now() > deadline {
            run.cancel();
            panic!("run timed out");
        }
        match run.poll() {
            Some(Update::Text(t)) => texts.push(t),
            Some(Update::Checkpoint(_)) => panic!("unexpected edit"),
            Some(Update::Terminal { .. }) => panic!("unexpected terminal output in read-only flow"),
            Some(Update::Approval(n, a)) => {
                approvals.push((n, a));
                run.approve(approve);
            }
            Some(Update::Finished(r)) => {
                let rows = r.expect("finished ok");
                assert_eq!(run.interrupted_messages(), rows);
                return (rows, texts, approvals);
            }
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
}
fn review_flow(action: &str) -> (Vec<Value>, Vec<(String, Value)>, Vec<Value>) {
    let fx = Fx::new();
    let run = Run::start(
        Provider::new(&fx.base, &format!("review-test-{action}")).unwrap(),
        vec![json!({"role":"user","content":"private parent context"})],
        None,
        Some(fx.root.clone()),
    );
    let (rows, _, approvals) = drive(run, true);
    let requests = fx
        .rx
        .try_iter()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .collect();
    (rows, approvals, requests)
}
#[test]
fn review_uses_separate_server_model_and_bearer() {
    let parent = Fx::new();
    let child = Fx::new();
    let run = Run::start_routed(
        Provider::new(&parent.base, "review-test-routed").unwrap(),
        vec![json!({"role":"user","content":"private parent context"})],
        Some("parent-fixture".into()),
        Some(parent.root.clone()),
        Some((
            Provider::new(&child.base, "child-fixture").unwrap(),
            Some("review-fixture".into()),
            "child-fixture".into(),
        )),
    );
    let (_, _, approvals) = drive(run, true);
    assert_eq!(approvals.len(), 2);
    for body in parent.requests() {
        assert_eq!(body["model"], "review-test-routed");
    }
    for body in child.requests() {
        assert_eq!(body["model"], "child-fixture");
        assert!(!body.to_string().contains("private parent context"));
    }
}

#[test]
fn review_uses_isolated_context_and_returns_report() {
    let (rows, approvals, requests) = review_flow("read_file");
    assert_eq!(requests.len(), 4);
    assert_eq!(approvals.len(), 2);
    assert_eq!(approvals[0].0, "delegate_review");
    assert_eq!(approvals[1].0, "review: read_file");
    assert!(!requests[1].to_string().contains("private parent context"));
    assert_eq!(requests[1]["tools"].as_array().unwrap().len(), 3);
    assert!(requests[2].to_string().contains(SECRET));
    assert!(!requests[3].to_string().contains(SECRET));
    assert!(
        rows[1]["content"]
            .as_str()
            .unwrap()
            .contains("sample.txt read successfully")
    );
}
#[test]
fn review_rejects_forbidden_calls_before_approval() {
    for action in ["edit_file", "terminal", "delegate_review", "web_search"] {
        let (rows, approvals, requests) = review_flow(action);
        assert_eq!(requests.len(), 3);
        assert_eq!(approvals.len(), 1);
        assert_eq!(rows[1]["content"], "reviewer requested a forbidden tool");
    }
}
#[test]
#[ignore = "requires local Surplus inference"]
fn live_surplus_review() {
    let fx = Fx::new();
    fs::write(fx.root.join("sample.txt"), "REVIEW_FIXTURE_739").unwrap();
    let provider = Provider::new("http://127.0.0.1:4141/v1", "deepseek-v4.1-flash-1214").unwrap();
    let run = Run::start(
        provider,
        vec![
            json!({"role":"user","content":"Call delegate_review exactly once with task: Use read_file on sample.txt and report the exact file content. Do not access files yourself. Return the reviewer's answer."}),
        ],
        None,
        Some(fx.root.clone()),
    );
    let deadline = Instant::now() + Duration::from_secs(75);
    let mut step = 0;
    loop {
        assert!(Instant::now() < deadline);
        match run.poll() {
            Some(Update::Approval(name, args)) => {
                match step {
                    0 => assert_eq!(name, "delegate_review"),
                    1 => {
                        assert_eq!(name, "review: read_file");
                        assert_eq!(args["path"], "sample.txt");
                    }
                    _ => panic!("unexpected approval"),
                }
                step += 1;
                run.approve(true);
            }
            Some(Update::Finished(result)) => {
                let rows = result.unwrap();
                assert_eq!(step, 2);
                assert!(
                    rows[1]["content"]
                        .as_str()
                        .unwrap()
                        .contains("REVIEW_FIXTURE_739")
                );
                assert!(
                    rows.last().unwrap()["content"]
                        .as_str()
                        .unwrap()
                        .contains("REVIEW_FIXTURE_739")
                );
                break;
            }
            _ => thread::sleep(Duration::from_millis(10)),
        }
    }
}
fn exercise(approve: bool) {
    let fx = Fx::new();
    let provider = Provider::new(&fx.base, "test-model").expect("provider");
    let messages = vec![
        json!({"role":"system","content":"test system"}),
        json!({"role":"user","content":USER}),
    ];
    let run = Run::start(
        provider,
        messages,
        Some("test-bearer".into()),
        Some(fx.root.clone()),
    );
    let (appended, texts, approvals) = drive(run, approve);
    let reqs = fx.requests();
    let reqs_str = serde_json::to_string(&reqs).unwrap();
    let msgs = reqs[1]["messages"].as_array().expect("followup messages");
    assert!(
        msgs.iter()
            .any(|m| m["role"] == "user" && m["content"] == USER)
    );
    assert!(
        msgs.iter()
            .any(|m| m["role"] == "system" && m["content"] == "test system")
    );
    let assistant = msgs
        .iter()
        .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
        .expect("assistant tool call");
    let tc = &assistant["tool_calls"][0];
    assert_eq!(tc["id"], CALL);
    assert_eq!(tc["function"]["name"], "read_file");
    let args: Value = serde_json::from_str(tc["function"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["path"], "sample.txt");
    let tool = msgs
        .iter()
        .find(|m| m["role"] == "tool")
        .expect("tool result");
    assert_eq!(tool["tool_call_id"], CALL);
    let appended_str = serde_json::to_string(&appended).unwrap();
    assert!(
        appended_str.contains(CALL),
        "tool id preserved in appended messages"
    );
    if approve {
        assert!(tool["content"].as_str().unwrap().contains(SECRET));
        assert!(appended_str.contains(SECRET));
    } else {
        assert!(
            !reqs_str.contains(SECRET),
            "denied followup leaked file body"
        );
        assert!(
            !appended_str.contains(SECRET),
            "denied result leaked file body"
        );
    }
    assert!(texts.join("").contains("sample.txt read successfully"));
    assert!(!approvals.is_empty());
    assert!(approvals[0].1.to_string().contains("sample.txt"));
}
#[test]
fn approve_read_file_flow_preserves_id_and_user() {
    exercise(true);
}
#[test]
fn deny_read_file_flow_omits_file_contents() {
    exercise(false);
}
