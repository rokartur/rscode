//! launchMainService.ts and main.ts `claimInstance`: the first instance listens on a Unix socket scoped to the user data directory
//! (on Windows the pipe `\\.\pipe\<hash>-<version>-main-sock`); a later start with the same user data hands its
//! arguments and working directory to it and exits.

use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use exthost::pipe::{Listener, Stream};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::App;
use serde_json::{Value, json};

/// What a second instance sends: its command line, working directory and whether a terminal's `code` started it
/// (`isLaunchedFromCli` of its `userEnv`), or a `--status` request answered with the
/// main process diagnostics (main.ts asks the `diagnostics` channel of the same socket).
pub enum Launch {
    Open { args: Vec<String>, cwd: PathBuf, launched_from_cli: bool },
    Status(futures::channel::oneshot::Sender<crate::diagnostics::MainDiagnostics>),
}

/// environmentMainService.ts `mainIPCHandle`: ipc.net.ts `createStaticIPCHandle(userDataPath, 'main', version)`.
pub fn socket_path(user_data: &Path) -> PathBuf {
    if cfg!(windows) {
        return windows_pipe_name(user_data, &crate::VERSION);
    }
    let runtime = if cfg!(target_os = "linux") && std::env::var_os("VSCODE_PORTABLE").is_none_or(|value| value.is_empty()) {
        std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from)
    } else {
        None
    };
    unix_socket_path(user_data, &crate::VERSION, runtime.as_deref())
}

fn unix_socket_path(user_data: &Path, version: &str, runtime: Option<&Path>) -> PathBuf {
    let name = unix_socket_name(version);
    match runtime {
        Some(dir) => dir.join(format!("vscode-{}-{name}", socket_scope(user_data))),
        None => user_data.join(name),
    }
}

/// `createStaticIPCHandle` off Windows: `${version.substr(0, 4)}-main.sock`, so a long version never lengthens the path.
fn unix_socket_name(version: &str) -> String {
    let short: String = version.chars().take(4).collect();
    match version.split_once('-') {
        Some((_, quality)) => format!("{short}-{quality}-main.sock"),
        None => format!("{short}-main.sock"),
    }
}

/// ipc.net.ts `validateIPCHandleLength`: the longest socket path `sockaddr_un` holds (103 bytes on macOS, 107 on Linux).
fn handle_too_long(socket: &Path) -> bool {
    let limit = if cfg!(target_os = "macos") { 103 } else { 107 };
    !cfg!(windows) && socket.as_os_str().len() > limit
}

/// The first eight hex digits of `bytes`'s SHA-256, as in ipc.net.ts.
fn sha256_prefix(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    digest[..4].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The first eight hex digits of the user data path's SHA-256, as in ipc.net.ts.
fn socket_scope(user_data: &Path) -> String {
    sha256_prefix(user_data.as_os_str().as_encoded_bytes())
}

fn normalize_windows_user_data(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    while text.ends_with('\\') && text.len() > 1 && !(text.len() == 3 && text.as_bytes()[1] == b':') {
        text.pop();
    }
    text
}

fn windows_pipe_name(user_data: &Path, version: &str) -> PathBuf {
    let scope = sha256_prefix(normalize_windows_user_data(user_data).as_bytes());
    PathBuf::from(format!(r"\\.\pipe\{scope}-{version}-main-sock"))
}

const IPC_IO_TIMEOUT: Duration = Duration::from_secs(5);
const IPC_READ_SLICE: Duration = Duration::from_millis(200);
const IPC_BUSY_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const IPC_MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ACTIVE_CLIENTS: usize = 16;
const MAX_PENDING_STATUS_CLIENTS: usize = 16;

struct ActiveListener {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    active_streams: Arc<Mutex<Vec<(u64, Stream)>>>,
    client_threads: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

static ACTIVE_LISTENER: Mutex<Option<ActiveListener>> = Mutex::new(None);

#[cfg(test)]
pub(crate) static TEST_LISTENER_LOCK: Mutex<()> = Mutex::new(());

/// Releases the single-instance pipe/socket before exiting or relaunching so a new process claims it.
/// Returns the previously active socket path, if any.
pub fn shutdown() -> Option<PathBuf> {
    let mut active = ACTIVE_LISTENER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()?;
    active.stop.store(true, Ordering::SeqCst);
    #[cfg(unix)]
    for (_, stream) in active.active_streams.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    let _ = Stream::connect(&active.socket);
    if let Some(thread) = active.thread.take() {
        let _ = thread.join();
    }
    // Join all client workers after the accept thread exits so no server pipe/socket handle stays open on rebind.
    let workers: Vec<_> = active.client_threads.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..).collect();
    for worker in workers {
        let _ = worker.join();
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(&active.socket);
    Some(active.socket)
}

/// A second instance: true once the running one took the arguments. False when no instance listens (a stale socket is
/// removed then, as main.ts does on `ECONNREFUSED`).
pub fn send_to_running_instance(socket: &Path, args: &[String], cwd: &Path) -> bool {
    let launched_from_cli = std::env::var("VSCODE_CLI").is_ok_and(|cli| cli == "1");
    let message = json!({ "args": args, "cwd": cwd, "launchedFromCli": launched_from_cli });
    let payload = format!("{message}\n");
    let retry_deadline = Instant::now() + IPC_IO_TIMEOUT;
    loop {
        let Ok(mut stream) = Stream::connect(socket) else {
            #[cfg(unix)]
            let _ = std::fs::remove_file(socket);
            return false;
        };
        let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
        #[cfg(unix)]
        let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
        // main.ts `windowsAllowSetForegroundWindow`: the running instance may bring its window to the front.
        #[cfg(windows)]
        if let Ok(pid) = stream.server_process_id() {
            // SAFETY: takes a process id; no pointers pass.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
        }
        let write_ok = stream.write_all(payload.as_bytes()).is_ok();
        let mut answer = String::new();
        let read = BufReader::new(stream).read_line(&mut answer).unwrap_or(0);
        if read > 0 {
            match answer.trim() {
                "ok" if write_ok => return true,
                "too_large" => {
                    eprintln!("[launch] launch arguments exceed the maximum IPC message size; refusing to start a second instance");
                    return true;
                }
                "busy" if Instant::now() < retry_deadline => {
                    std::thread::sleep(IPC_BUSY_RETRY_INTERVAL);
                    continue;
                }
                _ => return false,
            }
        }
        return false;
    }
}

/// `diagnosticsMainService.getMainDiagnostics` of the instance listening on `socket`; None when none listens.
pub fn request_main_diagnostics(socket: &Path) -> Option<crate::diagnostics::MainDiagnostics> {
    let mut stream = Stream::connect(socket).ok()?;
    let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
    #[cfg(unix)]
    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
    writeln!(stream, "{}", json!({ "status": true })).ok()?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).ok()?;
    serde_json::from_str(&answer).ok()
}

fn bind_listener(socket: &Path) -> std::io::Result<Listener> {
    #[cfg(windows)]
    for attempt in 0..5 {
        match Listener::bind(socket) {
            Ok(listener) => return Ok(listener),
            Err(error) if attempt < 4 && matches!(error.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AddrInUse) => {
                // During relaunch the exiting instance may still be closing its pipe handle.
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(error) => return Err(error),
        }
    }
    Listener::bind(socket)
}

enum ReadLineOutcome {
    Line(String),
    TooLarge,
    Aborted,
}

/// Reads a single newline-delimited IPC message with a bounded total deadline, line length limit, and cancellation.
fn read_ipc_line(mut stream: &Stream, stop: &AtomicBool, deadline: Instant, max_bytes: usize) -> ReadLineOutcome {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            return ReadLineOutcome::Aborted;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let slice = &chunk[..read];
                if let Some(newline) = slice.iter().position(|&byte| byte == b'\n') {
                    if bytes.len() + newline + 1 > max_bytes {
                        return ReadLineOutcome::TooLarge;
                    }
                    bytes.extend_from_slice(&slice[..=newline]);
                    break;
                }
                if bytes.len() + read > max_bytes {
                    return ReadLineOutcome::TooLarge;
                }
                bytes.extend_from_slice(slice);
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => continue,
            Err(_) => return ReadLineOutcome::Aborted,
        }
    }
    if bytes.is_empty() || !bytes.ends_with(b"\n") {
        return ReadLineOutcome::Aborted;
    }
    match String::from_utf8(bytes) {
        Ok(line) => ReadLineOutcome::Line(line),
        Err(_) => ReadLineOutcome::Aborted,
    }
}

struct SlotGuard {
    counter: Arc<AtomicUsize>,
}

impl SlotGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        if counter.fetch_add(1, Ordering::AcqRel) >= limit {
            counter.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self { counter: counter.clone() })
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn reject_busy(stream: Stream) {
    #[cfg(unix)]
    let _ = stream.set_nonblocking(true);
    let _ = (&stream).write_all(b"busy\n");
}

fn reject_too_large(stream: Stream) {
    #[cfg(unix)]
    let _ = stream.set_nonblocking(true);
    let _ = (&stream).write_all(b"too_large\n");
}

fn handle_client(
    stream: Stream,
    sender: &futures::channel::mpsc::UnboundedSender<Launch>,
    stop: &AtomicBool,
    reader_slot: SlotGuard,
    status_clients: &Arc<AtomicUsize>,
    max_line_bytes: usize,
) {
    let _ = stream.set_read_timeout(Some(IPC_READ_SLICE));
    #[cfg(unix)]
    let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));
    let line = match read_ipc_line(&stream, stop, Instant::now() + IPC_IO_TIMEOUT, max_line_bytes) {
        ReadLineOutcome::Line(line) => line,
        ReadLineOutcome::TooLarge => {
            reject_too_large(stream);
            return;
        }
        ReadLineOutcome::Aborted => return,
    };
    let Ok(message) = serde_json::from_str::<Value>(&line) else { return };
    if message["status"] == true {
        // Release the reader slot before waiting on diagnostics so pending status requests cannot starve launches.
        drop(reader_slot);
        let Some(_status_slot) = SlotGuard::try_acquire(status_clients, MAX_PENDING_STATUS_CLIENTS) else {
            reject_busy(stream);
            return;
        };
        let (reply, mut answer) = futures::channel::oneshot::channel();
        if sender.unbounded_send(Launch::Status(reply)).is_err() {
            return;
        }
        let reply_deadline = Instant::now() + IPC_IO_TIMEOUT;
        let diagnostics = loop {
            match answer.try_recv() {
                Ok(Some(diagnostics)) => break Some(diagnostics),
                Ok(None) if !stop.load(Ordering::SeqCst) && Instant::now() < reply_deadline => std::thread::sleep(Duration::from_millis(10)),
                _ => break None,
            }
        };
        if let Some(diagnostics) = diagnostics {
            let _ = writeln!(&stream, "{}", json!(diagnostics));
        }
        return;
    }
    let args = message["args"].as_array().into_iter().flatten().filter_map(|arg| arg.as_str().map(str::to_owned)).collect();
    let cwd = PathBuf::from(message["cwd"].as_str().unwrap_or_default());
    let launched_from_cli = message["launchedFromCli"] == true;
    if sender.unbounded_send(Launch::Open { args, cwd, launched_from_cli }).is_err() {
        return;
    }
    let _ = (&stream).write_all(b"ok\n");
}

/// The first instance: each second instance's launch, answered once it is read.
pub fn listen(socket: &Path) -> Option<UnboundedReceiver<Launch>> {
    listen_with_max_line_bytes(socket, IPC_MAX_LINE_BYTES)
}

fn listen_with_max_line_bytes(socket: &Path, max_line_bytes: usize) -> Option<UnboundedReceiver<Launch>> {
    if handle_too_long(socket) {
        eprintln!("[launch] the main socket path is longer than a unix socket allows, try a shorter --user-data-dir: {}", socket.display());
    }
    #[cfg_attr(unix, expect(unused_mut, reason = "accept takes &mut on Windows"))]
    let mut listener = bind_listener(socket).inspect_err(|error| eprintln!("[launch] listening on {}: {error}", socket.display())).ok()?;
    let (sender, receiver) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    #[cfg(unix)]
    let active_streams: Arc<Mutex<Vec<(u64, Stream)>>> = Arc::new(Mutex::new(Vec::new()));
    #[cfg(unix)]
    let streams_for_thread = active_streams.clone();
    let client_threads: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
    let client_threads_for_thread = client_threads.clone();
    let thread = std::thread::Builder::new()
        .name("launch".into())
        .spawn(move || {
            let active_readers = Arc::new(AtomicUsize::new(0));
            let active_status = Arc::new(AtomicUsize::new(0));
            #[cfg(unix)]
            let next_client_id = AtomicU64::new(1);
            loop {
                if stop_flag.load(Ordering::SeqCst) || sender.is_closed() {
                    return;
                }
                #[cfg(unix)]
                let accepted = listener.accept().map(|(stream, _)| stream);
                #[cfg(windows)]
                let accepted = listener.accept(None);
                if stop_flag.load(Ordering::SeqCst) || sender.is_closed() {
                    return;
                }
                let Ok(stream) = accepted else { continue };
                let Some(reader_slot) = SlotGuard::try_acquire(&active_readers, MAX_ACTIVE_CLIENTS) else {
                    reject_busy(stream);
                    continue;
                };
                #[cfg(unix)]
                struct StreamGuard {
                    streams: Arc<Mutex<Vec<(u64, Stream)>>>,
                    id: u64,
                }
                #[cfg(unix)]
                impl Drop for StreamGuard {
                    fn drop(&mut self) {
                        self.streams.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|(id, _)| *id != self.id);
                    }
                }
                #[cfg(unix)]
                let stream_guard = {
                    let id = next_client_id.fetch_add(1, Ordering::Relaxed);
                    if let Ok(cloned) = stream.try_clone() {
                        streams_for_thread.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((id, cloned));
                    }
                    StreamGuard { streams: streams_for_thread.clone(), id }
                };
                let status_clients = active_status.clone();
                let stop = stop_flag.clone();
                let client_sender = sender.clone();
                let spawned = std::thread::Builder::new().name("launch-client".into()).spawn(move || {
                    #[cfg(unix)]
                    let _stream_guard = stream_guard;
                    handle_client(stream, &client_sender, &stop, reader_slot, &status_clients, max_line_bytes);
                });
                if let Ok(handle) = spawned {
                    let mut threads = client_threads_for_thread.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    let mut index = 0;
                    while index < threads.len() {
                        if threads[index].is_finished() {
                            let finished = threads.swap_remove(index);
                            let _ = finished.join();
                        } else {
                            index += 1;
                        }
                    }
                    threads.push(handle);
                }
            }
        })
        .expect("spawn the launch thread");
    *ACTIVE_LISTENER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveListener {
        socket: socket.to_path_buf(),
        stop,
        #[cfg(unix)]
        active_streams,
        client_threads,
        thread: Some(thread),
    });
    Some(receiver)
}

/// Opens each launch until the app quits.
pub fn handle_launches(mut launches: UnboundedReceiver<Launch>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(launch) = launches.next().await {
            let _ = cx.update(|cx| match launch {
                Launch::Open { args, cwd, launched_from_cli } => crate::workbench::host::start_open_window(args, cwd, false, launched_from_cli, cx),
                Launch::Status(reply) => drop(reply.send(main_diagnostics(cx))),
            });
        }
    })
    .detach();
}

/// `getMainDiagnostics`: the open windows with their titles and folders, and the extension hosts by name.
fn main_diagnostics(cx: &mut App) -> crate::diagnostics::MainDiagnostics {
    let main_pid = std::process::id();
    let mut windows = Vec::new();
    for handle in cx.windows().into_iter().filter_map(|handle| handle.downcast::<crate::workbench::Workbench>()) {
        let _ = handle.update(cx, |workbench, _, _| {
            let folders = workbench.workspace().map(|workspace| workspace.folders.iter().map(Into::into).collect()).unwrap_or_default();
            windows.push(crate::diagnostics::WindowDiagnostics { id: handle.window_id().as_u64(), pid: main_pid, title: workbench.window_title(), folders });
        });
    }
    // utilityProcess.ts names a window's host `extension-host [<window id>]`; the port does not keep the host's pid
    // per window, so the hosts are numbered in start (pid) order.
    let hosts = crate::ps::list_processes(main_pid, 0.).map(|root| root.children).unwrap_or_default();
    let pid_to_names = hosts.iter().filter(|child| child.cmd.contains("bootstrap-exthost.js")).enumerate().map(|(index, host)| (host.pid, format!("extension-host [{}]", index + 1))).collect();
    let screen_reader = crate::workbench::accessibility::screen_reader_running();
    crate::diagnostics::MainDiagnostics { main_pid, main_arguments: std::env::args().skip(1).collect(), windows, pid_to_names, screen_reader }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_pipe_is_named_from_the_user_data_hash_as_create_static_ipc_handle() {
        // Node: createHash('sha256').update('C:\\Users\\Ann\\AppData\\Roaming\\RSCode').digest('hex').substr(0, 8)
        let name = windows_pipe_name(Path::new(r"C:\Users\Ann\AppData\Roaming\RSCode"), "1.147.0");
        assert_eq!(name, PathBuf::from(r"\\.\pipe\bce52311-1.147.0-main-sock"));
        assert_eq!(windows_pipe_name(Path::new("C:/Users/Ann/AppData/Roaming/RSCode/"), "1.147.0"), name);
        assert_eq!(normalize_windows_user_data(Path::new(r"C:\")), r"C:\");
    }

    #[test]
    fn the_unix_socket_name_keeps_four_characters_of_the_version_as_create_static_ipc_handle() {
        assert_eq!(unix_socket_name("1.151.0"), "1.15-main.sock");
        assert_eq!(unix_socket_name("1.151.0-insider"), "1.15-insider-main.sock");
        assert_eq!(unix_socket_name("1.9"), "1.9-main.sock");
    }

    #[test]
    fn runtime_sockets_fit_long_user_paths_and_distinguish_profiles() {
        let runtime = Path::new("/run/user/1000");
        let profile = PathBuf::from(format!("/profile/{}", "a".repeat(120)));
        let socket = unix_socket_path(&profile, "1.151.0", Some(runtime));
        assert_eq!(socket.parent(), Some(runtime));
        assert!(socket.as_os_str().len() < 107);
        assert_ne!(socket, unix_socket_path(&profile.join("other"), "1.151.0", Some(runtime)));
        assert_eq!(unix_socket_path(&profile, "1.151.0", None), profile.join("1.15-main.sock"));
    }

    #[cfg(unix)]
    #[test]
    fn runtime_socket_scope_uses_the_original_profile_path_bytes() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let profile = |byte: &'static [u8]| Path::new(OsStr::from_bytes(byte));
        assert_ne!(socket_scope(profile(&[0xfe])), socket_scope(profile(&[0xff])));
    }

    #[test]
    #[cfg(unix)]
    fn a_socket_path_over_the_sockaddr_limit_is_reported() {
        assert!(!handle_too_long(Path::new("/tmp/1.15-main.sock")));
        assert!(handle_too_long(&PathBuf::from(format!("/{}/1.15-main.sock", "a".repeat(120)))));
    }

    #[test]
    fn a_second_instance_hands_its_arguments_to_the_first() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        assert!(!send_to_running_instance(&socket, &[], &dir), "nothing listens yet");
        #[cfg(unix)]
        {
            std::fs::write(&socket, "").unwrap();
            assert!(!send_to_running_instance(&socket, &[], &dir));
            assert!(!socket.exists(), "a stale socket file is removed");
        }
        let mut launches = listen(&socket).unwrap();
        let args = vec!["rscode".to_owned(), "folder".to_owned()];
        assert!(send_to_running_instance(&socket, &args, Path::new("/tmp")));
        let Some(Launch::Open { args: sent, cwd, .. }) = futures::executor::block_on(launches.next()) else { panic!("an open launch") };
        assert_eq!((sent, cwd), (args, PathBuf::from("/tmp")));
        let request = std::thread::spawn({
            let socket = socket.clone();
            move || request_main_diagnostics(&socket)
        });
        let Some(Launch::Status(reply)) = futures::executor::block_on(launches.next()) else { panic!("a status request") };
        reply.send(crate::diagnostics::MainDiagnostics { main_pid: 7, ..Default::default() }).unwrap();
        assert_eq!(request.join().unwrap().map(|info| info.main_pid), Some(7));
        shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shutdown_does_not_wait_for_a_client_holding_a_partial_line() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let _launches = listen(&socket).unwrap();
        let mut stalled = Stream::connect(&socket).unwrap();
        // Hold a partial line open without a trailing newline so shutdown must not wait for a client read timeout.
        stalled.write_all(b"{\"args\":[\"partial\"").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let started = Instant::now();
        let released = shutdown();
        assert_eq!(released.as_deref(), Some(socket.as_path()));
        assert!(started.elapsed() < Duration::from_secs(1), "shutdown waited {:?} on a stalled client", started.elapsed());
        // The client worker must already have exited and closed its server end before shutdown returned.
        stalled.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(stalled.read(&mut byte).unwrap(), 0, "shutdown must join client workers before returning");
        drop(stalled);
        let _rebound = bind_listener(&socket).expect("bind_listener must succeed immediately after shutdown");
        #[cfg(unix)]
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ordinary_launch_succeeds_while_sixteen_diagnostics_requests_are_pending() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-diag-sat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let mut launches = listen(&socket).unwrap();

        let requests: Vec<_> = (0..MAX_ACTIVE_CLIENTS)
            .map(|_| {
                let socket = socket.clone();
                std::thread::spawn(move || request_main_diagnostics(&socket))
            })
            .collect();

        // Hold all 16 diagnostics replies open so every status worker is waiting before the launch arrives.
        let mut pending_replies = Vec::with_capacity(MAX_ACTIVE_CLIENTS);
        for _ in 0..MAX_ACTIVE_CLIENTS {
            let Some(Launch::Status(reply)) = futures::executor::block_on(launches.next()) else {
                panic!("expected pending status request");
            };
            pending_replies.push(reply);
        }

        let args = vec!["rscode".to_owned(), "after-status".to_owned()];
        assert!(send_to_running_instance(&socket, &args, &dir), "ordinary launch must not be dropped while 16 diagnostics requests are pending");
        let Some(Launch::Open { args: sent, cwd, .. }) = futures::executor::block_on(launches.next()) else {
            panic!("expected open launch");
        };
        assert_eq!((sent, cwd), (args, dir.clone()));

        for reply in pending_replies {
            reply.send(crate::diagnostics::MainDiagnostics { main_pid: 42, ..Default::default() }).unwrap();
        }
        for request in requests {
            assert_eq!(request.join().unwrap().map(|info| info.main_pid), Some(42));
        }

        shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saturated_reader_slots_reply_busy_and_client_retries_until_queued() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-busy-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let mut launches = listen(&socket).unwrap();

        let mut held = Vec::with_capacity(MAX_ACTIVE_CLIENTS);
        for _ in 0..MAX_ACTIVE_CLIENTS {
            let mut stream = Stream::connect(&socket).unwrap();
            stream.write_all(b"{\"args\":[\"hold\"").unwrap();
            held.push(stream);
        }
        std::thread::sleep(Duration::from_millis(50));

        let args = vec!["rscode".to_owned(), "retried".to_owned()];
        let launch_socket = socket.clone();
        let launch_args = args.clone();
        let launch_dir = dir.clone();
        let launcher = std::thread::spawn(move || send_to_running_instance(&launch_socket, &launch_args, &launch_dir));

        // Release one stalled client after a short pause so the retrying launcher acquires the freed slot.
        std::thread::sleep(Duration::from_millis(100));
        held.pop();

        assert!(launcher.join().unwrap(), "client should retry on busy until a slot opens");
        let Some(Launch::Open { args: sent, cwd, .. }) = futures::executor::block_on(launches.next()) else {
            panic!("expected retried open launch");
        };
        assert_eq!((sent, cwd), (args, dir.clone()));

        shutdown();
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launch_over_one_mib_reaches_the_running_instance() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-large-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let mut launches = listen(&socket).unwrap();

        let item = "p".repeat(100);
        let mut args = Vec::with_capacity(12_001);
        args.push("rscode".to_owned());
        args.extend((0..12_000).map(|_| item.clone()));
        assert!(send_to_running_instance(&socket, &args, &dir), "launch payload above 1 MiB should reach the running instance");
        let Some(Launch::Open { args: sent, cwd, .. }) = futures::executor::block_on(launches.next()) else {
            panic!("expected large open launch");
        };
        assert_eq!((sent, cwd), (args, dir.clone()));

        shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_launch_is_rejected_without_falling_back_to_a_second_instance() {
        let _guard = TEST_LISTENER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("rscode-launch-too-large-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let mut launches = listen_with_max_line_bytes(&socket, 1024).unwrap();

        let oversized = vec!["rscode".to_owned(), "a".repeat(128 * 1024)];
        assert!(
            send_to_running_instance(&socket, &oversized, &dir),
            "an oversized launch must not be treated as an absent instance"
        );

        // A follow-up valid launch arrives as the next message, proving the oversized one was rejected and the slot freed.
        let small = vec!["rscode".to_owned(), "after-too-large".to_owned()];
        assert!(send_to_running_instance(&socket, &small, &dir));
        let Some(Launch::Open { args: sent, cwd, .. }) = futures::executor::block_on(launches.next()) else {
            panic!("expected follow-up open launch");
        };
        assert_eq!((sent, cwd), (small, dir.clone()));

        shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// diagnosticsMainService.ts `getMainDiagnostics`: each window with its title and folders.
    #[gpui::test]
    fn the_main_diagnostics_list_each_window_with_its_folders(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = crate::theme::load_theme(&[exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let folder = std::env::temp_dir().join(format!("rscode-launch-diagnostics-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let workspace = config::workspace::Workspace::folder(folder.clone());
        let (workbench, cx) = cx.add_window_view(|_, cx| crate::workbench::Workbench::new(theme, app_root.clone(), Some(workspace), crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let title = workbench.read_with(cx, |workbench, _| workbench.window_title());
        let windows: Vec<_> = cx.cx.update(main_diagnostics).windows.into_iter().map(|window| (window.pid, window.title, window.folders)).collect();
        assert_eq!(windows, [(std::process::id(), title, vec![crate::diagnostics::DiagnosticsFolder::Local(folder.clone())])]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
