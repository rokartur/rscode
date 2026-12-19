use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const ENV: &str = "RUSTCODER_SEARXNG_URL";
const WAIT: Duration = Duration::from_secs(5);
const TITLE: &str = "Rust & URL";
const URL: &str = "https://example.test/path?q=1";

struct ChildOut {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn maybe_child(q: &str) -> bool {
    if std::env::var_os(ENV).is_none() {
        return false;
    }
    match rscode_agent::web::search(q) {
        Ok(s) => println!("OK:{s}"),
        Err(e) => println!("ERR:{e}"),
    }
    true
}

fn accept_timeout(l: &TcpListener, wait: Duration) -> Option<TcpStream> {
    l.set_nonblocking(true).unwrap();
    let end = Instant::now() + wait;
    loop {
        match l.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false).unwrap();
                return Some(s);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= end {
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("accept: {e}"),
        }
    }
}

fn read_request(s: &mut TcpStream) -> String {
    s.set_read_timeout(Some(WAIT)).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 8192 {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!("read timeout")
            }
            Err(e) => panic!("read: {e}"),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn serve(l: TcpListener, status: u16, headers: &str, body: String, expected_q: &str) {
    let mut s = accept_timeout(&l, WAIT).expect("no request");
    let req = read_request(&mut s);
    let first = req.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    assert_eq!(parts.next(), Some("GET"));
    let target = parts.next().expect("target");
    let parsed = url::Url::parse(&format!("http://localhost{target}")).unwrap();
    assert_eq!(parsed.path(), "/search");
    let pairs: Vec<_> = parsed.query_pairs().into_owned().collect();
    assert!(
        pairs.iter().any(|(k, v)| k == "q" && v == expected_q),
        "bad q: {target}"
    );
    assert!(
        pairs.iter().any(|(k, v)| k == "format" && v == "json"),
        "bad format: {target}"
    );
    assert!(!target.contains(' '), "raw space: {target}");
    if expected_q.contains('&') {
        assert!(target.contains("%26"), "raw &: {target}");
    }
    let reason = match status {
        200 => "OK",
        302 => "Found",
        _ => "Status",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.set_write_timeout(Some(WAIT)).unwrap();
    s.write_all(resp.as_bytes()).unwrap();
    s.flush().unwrap();
}

fn run_child(test: &str, url: &str) -> ChildOut {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(test)
        .arg("--nocapture")
        .env(ENV, url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + WAIT;
    let status = loop {
        match c.try_wait().unwrap() {
            Some(s) => break s,
            None if Instant::now() >= end => {
                let _ = c.kill();
                let _ = c.wait();
                panic!("child timeout");
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let Some(mut s) = c.stdout.take() {
        s.read_to_end(&mut out).unwrap();
    }
    if let Some(mut s) = c.stderr.take() {
        s.read_to_end(&mut err).unwrap();
    }
    ChildOut {
        status,
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn marker(s: &str) -> Option<String> {
    s.lines()
        .find(|l| l.starts_with("OK:") || l.starts_with("ERR:"))
        .map(str::to_string)
}

#[test]
fn search_encodes_query_and_parses_results() {
    let q = "rust & url encoding";
    if maybe_child(q) {
        return;
    }
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = l.local_addr().unwrap();
    let body = serde_json::json!({"results":[{"title": TITLE, "url": URL}]}).to_string();
    let srv = thread::spawn(move || serve(l, 200, "", body, q));
    let out = run_child(
        "search_encodes_query_and_parses_results",
        &format!("http://{addr}"),
    );
    srv.join().unwrap();
    assert!(
        out.status.success(),
        "child failed: {}\n{}",
        out.stdout,
        out.stderr
    );
    let line =
        marker(&out.stdout).unwrap_or_else(|| panic!("no marker\n{}\n{}", out.stdout, out.stderr));
    assert!(line.starts_with("OK:"), "{line}\n{}", out.stderr);
    assert!(out.stdout.contains(TITLE), "missing title: {}", out.stdout);
    assert!(out.stdout.contains(URL), "missing url: {}", out.stdout);
}

#[test]
fn search_rejects_redirect_without_following() {
    let q = "redirect";
    if maybe_child(q) {
        return;
    }
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = l.local_addr().unwrap();
    let second = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let second_addr = second.local_addr().unwrap();
    let (hit_tx, hit_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let guard = thread::spawn(move || {
        let end = Instant::now() + WAIT;
        let mut hit = false;
        loop {
            if stop_rx.try_recv().is_ok() {
                break;
            }
            if accept_timeout(&second, Duration::from_millis(20)).is_some() {
                hit = true;
                break;
            }
            if Instant::now() >= end {
                break;
            }
        }
        hit_tx.send(hit).unwrap();
    });
    let loc = format!("Location: http://{second_addr}/followed\r\n");
    let srv = thread::spawn(move || serve(l, 302, &loc, String::new(), q));
    let out = run_child(
        "search_rejects_redirect_without_following",
        &format!("http://{addr}"),
    );
    srv.join().unwrap();
    let _ = stop_tx.send(());
    let followed = hit_rx.recv_timeout(WAIT).unwrap();
    guard.join().unwrap();
    assert!(!followed, "client followed redirect");
    assert!(
        out.status.success(),
        "child failed: {}\n{}",
        out.stdout,
        out.stderr
    );
    let line =
        marker(&out.stdout).unwrap_or_else(|| panic!("no marker\n{}\n{}", out.stdout, out.stderr));
    assert!(
        line.starts_with("ERR:"),
        "expected rejection, got {line}\n{}",
        out.stderr
    );
}
