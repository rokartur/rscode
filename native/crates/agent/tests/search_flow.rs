//! Integration fixture for `rscode_agent::web::search`.
//!
//! Every case runs in an isolated subprocess (`current_exe --exact <child>`)
//! pointed at an ephemeral loopback HTTP stub through `RUSTCODER_SEARXNG_URL`.
//! No in-process env mutation (each `Command` gets its own env), no `unsafe`,
//! and no socket ever leaves 127.0.0.1.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Fixture bound a stalled upstream must be rejected within.
const TIMEOUT_BOUND: Duration = Duration::from_secs(18);
/// Allow the 15-second global request deadline to fire before killing the fixture.
const CHILD_KILL: Duration = Duration::from_secs(20);
const ENV_URL: &str = "RUSTCODER_SEARXNG_URL";
const ENV_MODE: &str = "RUSTCODER_TEST_MODE";
const CHILD_TEST: &str = "child_rejects_faulty_upstream";

#[derive(Clone, Copy, Debug)]
enum Stub {
    Status503,
    MalformedJson,
    Stall,
}

impl Stub {
    fn mode(self) -> &'static str {
        match self {
            Stub::Status503 => "503",
            Stub::MalformedJson => "malformed",
            Stub::Stall => "stall",
        }
    }
}

// ---------------------------------------------------------------- child side

#[test]
fn child_rejects_faulty_upstream() {
    let Ok(raw_url) = std::env::var(ENV_URL) else {
        return; // ordinary `cargo test` run: not a fixture child
    };
    let mode = std::env::var(ENV_MODE).expect("parent sets fixture mode");
    assert!(
        matches!(mode.as_str(), "503" | "malformed" | "stall"),
        "unknown fixture mode {mode}"
    );
    let url = url::Url::parse(&raw_url).expect("fixture url parses");
    assert_eq!(url.host_str(), Some("127.0.0.1"), "fixture must stay on loopback");

    let started = Instant::now();
    let result = rscode_agent::web::search("rust integration fixture query");
    let elapsed = started.elapsed();

    let err = result.expect_err("search must reject the faulty upstream");
    assert!(!err.is_empty(), "error must carry a diagnostic");
    assert!(
        elapsed < TIMEOUT_BOUND,
        "{mode}: search took {elapsed:?}, exceeding fixture bound {TIMEOUT_BOUND:?}"
    );
    eprintln!("{mode}: rejected after {elapsed:?} with {err:?}");
}

// --------------------------------------------------------------- parent side

#[test]
fn rejects_http_503() {
    assert_fault(Stub::Status503);
}

#[test]
fn rejects_malformed_json() {
    assert_fault(Stub::MalformedJson);
}

#[test]
fn bounds_stalled_upstream() {
    assert_fault(Stub::Stall);
}

fn assert_fault(stub: Stub) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind loopback stub");
    let addr = listener.local_addr().expect("stub addr");
    let _ = std::thread::spawn(move || serve(listener, stub));

    let base = url::Url::parse(&format!("http://{addr}/search")).expect("fixture url");
    let exe = std::env::current_exe().expect("current_exe");
    let mut cmd = Command::new(exe);
    cmd.arg("--exact")
        .arg(CHILD_TEST)
        .args(["--nocapture", "--test-threads=1"])
        .env(ENV_URL, base.as_str())
        .env(ENV_MODE, stub.mode())
        .stdin(Stdio::null());
    let mut child = cmd.spawn().expect("spawn fixture child");

    let deadline = Instant::now() + CHILD_KILL;
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{stub:?}: child did not finish within {CHILD_KILL:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{stub:?}: fixture child failed ({status})");
}

// -------------------------------------------------------------------- stub

fn serve(listener: TcpListener, stub: Stub) {
    let Ok((mut stream, _)) = listener.accept() else {
        return;
    };
    drain_request(&mut stream);
    match stub {
        Stub::Status503 => respond(
            &mut stream,
            "503 Service Unavailable",
            "{\"error\":\"unavailable\"}",
        ),
        Stub::MalformedJson => respond(&mut stream, "200 OK", "{\"results\": [oops"),
        Stub::Stall => {
            // Hold the connection open without answering; the child must
            // still fail fast under TIMEOUT_BOUND.
            std::thread::sleep(Duration::from_secs(120));
        }
    }
}

fn drain_request(stream: &mut TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0u8; 512];
    let mut seen: Vec<u8> = Vec::new();
    while !seen.windows(4).any(|w| w == &b"\r\n\r\n"[..]) && seen.len() < 8192 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&buf[..n]),
        }
    }
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}
