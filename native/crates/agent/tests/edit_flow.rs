mod support;

use rscode_agent::{
    provider::Provider,
    runner::{Run, Update},
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn temp_root(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("rscode_it_{}_{}_{}", std::process::id(), tag, n));
    fs::create_dir_all(&p).unwrap();
    p
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn read_request(s: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        let n = match s.read(&mut tmp) {
            Ok(n) => n,
            Err(_) => return buf,
        };
        if n == 0 {
            return buf;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]);
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let need = pos + 4 + len;
            while buf.len() < need {
                let n = match s.read(&mut tmp) {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            return buf;
        }
    }
}

fn chunk(choice: Value) -> Value {
    json!({"id":"chatcmpl-mock","object":"chat.completion.chunk","created":0,"model":"mock-model","choices":[choice]})
}

fn sse(round: usize) -> String {
    let first = match round {
        0 => json!({"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_parent","type":"function","function":{"name":"delegate_edit","arguments":"{\"task\":\"edit the file\"}"}}]},"finish_reason":null}),
        1 => json!({"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_child","type":"function","function":{"name":"edit_file","arguments":"{\"path\":\"file.txt\",\"old_text\":\"old\",\"new_text\":\"new\"}"}}]},"finish_reason":null}),
        2 => json!({"index":0,"delta":{"role":"assistant","content":"child done"},"finish_reason":null}),
        _ => json!({"index":0,"delta":{"role":"assistant","content":"parent done"},"finish_reason":null}),
    };
    let fr = if round < 2 { "tool_calls" } else { "stop" };
    let last = json!({"index":0,"delta":{},"finish_reason":fr});
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        chunk(first),
        chunk(last)
    )
}

fn serve(mut s: TcpStream, round: usize) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = read_request(&mut s);
    let body = sse(round);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body.as_bytes());
    let _ = s.flush();
}

fn spawn_mock(rounds: usize) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut served = 0;
        while served < rounds && Instant::now() < deadline {
            match l.accept() {
                Ok((s, _)) => {
                    h.fetch_add(1, Ordering::SeqCst);
                    serve(s, served);
                    served += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://127.0.0.1:{}/v1", port), hits)
}

fn run_case(approve: bool) {
    let root = temp_root(if approve { "approve" } else { "deny" });
    fs::write(root.join("file.txt"), "old").unwrap();
    let (base, hits) = spawn_mock(4);
    let provider = Provider::new(&base, "mock-model").expect("provider");
    let run = Run::start(
        provider,
        vec![json!({"role":"user","content":"please edit file.txt"})],
        None,
        Some(root.clone()),
    );
    let mut approvals = 0usize;
    let mut checkpoint_after = 0usize;
    let mut finished: Option<Result<Vec<Value>, String>> = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && finished.is_none() {
        match run.poll() {
            Some(Update::Approval(id, arg)) => {
                let _ = (id, arg);
                approvals += 1;
                run.approve(approvals == 1 || approve);
            }
            Some(Update::Checkpoint(_)) => {
                if approvals == 2 {
                    checkpoint_after += 1;
                }
            }
            Some(Update::Finished(r)) => finished = Some(r),
            Some(_) => {}
            None => thread::sleep(Duration::from_millis(10)),
        }
    }
    assert_eq!(approvals, 2, "expected two Approval updates");
    assert_eq!(checkpoint_after, usize::from(approve), "only approved edits create checkpoints");
    let result = finished.expect("timed out waiting for Finished");
    let msgs = result.expect("Finished returned Err");
    assert!(!msgs.is_empty());
    assert_eq!(hits.load(Ordering::SeqCst), 4, "expected four mock rounds");
    let got = fs::read_to_string(root.join("file.txt")).unwrap();
    assert_eq!(got.as_str(), if approve { "new" } else { "old" });
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delegate_approve_deny_edit_and_finish() {
    if !support::isolated() {
        return;
    }
    run_case(true);
    run_case(false);
}
