//! launchMainService.ts and main.ts `claimInstance`: the first instance listens on a Unix socket scoped to the user data directory
//! (on Windows the pipe `\\.\pipe\<hash>-<version>-main-sock`); a later start with the same user data hands its
//! arguments and working directory to it and exits.

use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
use exthost::pipe::{Listener, Stream};
use futures::{FutureExt, StreamExt};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::App;
use serde_json::{Value, json};

/// What a second instance sends: its command line, working directory and whether a terminal's `code` started it
/// (`isLaunchedFromCli` of its `userEnv`), or a `--status` request answered with the
/// main process diagnostics (main.ts asks the `diagnostics` channel of the same socket).
pub enum Launch {
    Open { args: Vec<String>, cwd: PathBuf, launched_from_cli: bool, reply: futures::channel::oneshot::Sender<()> },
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

/// The first eight hex digits of the user data path's SHA-256, as in ipc.net.ts.
fn socket_scope(user_data: &Path) -> String {
    use sha2::Digest;
    #[cfg(unix)]
    let digest = sha2::Sha256::digest(user_data.as_os_str().as_encoded_bytes());
    #[cfg(windows)]
    let digest = sha2::Sha256::digest(user_data.to_string_lossy().as_bytes());
    digest[..4].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn windows_pipe_name(user_data: &Path, version: &str) -> PathBuf {
    let scope = socket_scope(user_data);
    PathBuf::from(format!(r"\\.\pipe\{scope}-{version}-main-sock"))
}

/// None when no peer is reachable; otherwise whether it acknowledged dispatch. A timeout must not trigger recovery.
pub fn send_to_running_instance(socket: &Path, args: &[String], cwd: &Path) -> io::Result<Option<bool>> {
    let stream = Stream::connect(socket);
    // WaitNamedPipeW timed out with every instance busy. The primary still owns the pipe.
    #[cfg(windows)]
    if stream.as_ref().is_err_and(|e| e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_SEM_TIMEOUT as i32)) {
        return Ok(Some(false));
    }
    #[cfg(unix)]
    if stream.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused) {
        let _ = std::fs::remove_file(socket);
    }
    let Ok(mut stream) = stream else { return Ok(None) };
    // main.ts `windowsAllowSetForegroundWindow`: the running instance may bring its window to the front.
    #[cfg(windows)]
    if let Ok(pid) = stream.server_process_id() {
        // SAFETY: takes a process id; no pointers pass.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
    let launched_from_cli = std::env::var("VSCODE_CLI").is_ok_and(|cli| cli == "1");
    let message = json!({ "args": args, "cwd": cwd, "launchedFromCli": launched_from_cli });
    if writeln!(stream, "{message}").is_err() {
        return Ok(Some(false));
    }
    // Startup can spend up to 120 s resolving the shell environment before it dispatches launches.
    launch_acknowledged(stream, Duration::from_secs(180)).map(Some)
}

fn launch_acknowledged(mut stream: Stream, timeout: Duration) -> io::Result<bool> {
    stream.set_read_timeout(Some(timeout))?;
    let mut answer = [0; 3];
    match stream.read_exact(&mut answer) {
        Ok(()) => Ok(&answer == b"ok\n"),
        // A slow instance can still open this request. Retrying it could open the same file twice.
        Err(error) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
            Err(io::Error::new(io::ErrorKind::TimedOut, "the running instance did not acknowledge the launch in time"))
        }
        Err(_) => Ok(false),
    }
}

/// A replacement may already own the retiring instance's socket. None means it accepted the launch.
pub fn retry_launch(socket: &Path, args: &[String], cwd: &Path) -> anyhow::Result<Option<UnboundedReceiver<Launch>>> {
    let peer = send_to_running_instance(socket, args, cwd)?;
    if peer == Some(true) {
        return Ok(None);
    }
    // The probe may just have removed a stale Unix socket. Only a successful bind permits local startup.
    if peer.is_none() && let Some(launches) = listen(socket) {
        return Ok(Some(launches));
    }
    anyhow::bail!("launch was not acknowledged by the replacement instance")
}

/// `diagnosticsMainService.getMainDiagnostics` of the instance listening on `socket`; None when none listens.
pub fn request_main_diagnostics(socket: &Path) -> Option<crate::diagnostics::MainDiagnostics> {
    let mut stream = Stream::connect(socket).ok()?;
    writeln!(stream, "{}", json!({ "status": true })).ok()?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).ok()?;
    serde_json::from_str(&answer).ok()
}

/// Acknowledge dispatch by the main-thread consumer, not enqueueing or eventual window creation.
pub fn listen(socket: &Path) -> Option<UnboundedReceiver<Launch>> {
    if handle_too_long(socket) {
        eprintln!("[launch] the main socket path is longer than a unix socket allows, try a shorter --user-data-dir: {}", socket.display());
    }
    #[cfg_attr(unix, expect(unused_mut, reason = "accept takes &mut on Windows"))]
    let mut listener = Listener::bind(socket).inspect_err(|error| eprintln!("[launch] listening on {}: {error}", socket.display())).ok()?;
    let (sender, receiver) = unbounded();
    std::thread::Builder::new()
        .name("launch".into())
        .spawn(move || {
            let mut pending = std::collections::VecDeque::<(Stream, futures::future::LocalBoxFuture<'static, Option<String>>)>::new();
            loop {
                // A later status request or a closed receiver must not lose an earlier dispatch acknowledgement.
                while let Some((stream, answer)) = pending.front_mut() {
                    #[cfg(unix)]
                    let line = futures::executor::block_on(answer);
                    #[cfg(windows)]
                    let Some(line) = answer.now_or_never() else { break };
                    if let Some(line) = line {
                        let _ = writeln!(stream, "{line}");
                    } else if sender.is_closed() {
                        drop(listener); // Release the pipe name before EOF lets the caller claim it.
                        return;
                    }
                    pending.pop_front();
                }
                #[cfg(unix)]
                let accepted = listener.accept().map(|(stream, _)| stream);
                // Each accept creates the next Windows pipe instance. Keep accepting during startup,
                // checking for replies only while the main thread has outstanding work.
                #[cfg(windows)]
                let accepted = listener.accept((!pending.is_empty()).then_some(std::time::Duration::from_millis(10)));
                let Ok(stream) = accepted else { continue };
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                // A send to a closed receiver drops the reply. Process that cancellation in order too.
                if message["status"] == true {
                    let (reply, answer) = futures::channel::oneshot::channel();
                    let _ = sender.unbounded_send(Launch::Status(reply));
                    pending.push_back((stream, async move { answer.await.ok().map(|value| json!(value).to_string()) }.boxed_local()));
                    continue;
                }
                let args = message["args"].as_array().into_iter().flatten().filter_map(|arg| arg.as_str().map(str::to_owned)).collect();
                let cwd = PathBuf::from(message["cwd"].as_str().unwrap_or_default());
                let launched_from_cli = message["launchedFromCli"] == true;
                let (reply, handled) = futures::channel::oneshot::channel();
                let _ = sender.unbounded_send(Launch::Open { args, cwd, launched_from_cli, reply });
                pending.push_back((stream, async move { handled.await.ok().map(|()| "ok".to_owned()) }.boxed_local()));
            }
        })
        .expect("spawn the launch thread");
    Some(receiver)
}

/// Opens each launch until the app quits.
pub fn handle_launches(mut launches: UnboundedReceiver<Launch>, cx: &mut App) -> gpui::Task<()> {
    cx.spawn(async move |cx| {
        while let Some(launch) = launches.next().await {
            match launch {
                Launch::Open { args, cwd, launched_from_cli, reply } => {
                    cx.update(|cx| crate::workbench::host::start_open_window(args, cwd, false, launched_from_cli, cx));
                    let _ = reply.send(());
                }
                Launch::Status(reply) => drop(reply.send(cx.update(main_diagnostics))),
            }
        }
    })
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
    fn a_stalled_launch_is_not_a_rejection_to_retry() {
        let (client, peer) = Stream::pair().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || send.send(launch_acknowledged(client, Duration::from_millis(50))).unwrap());
        let reply = receive.recv_timeout(Duration::from_secs(5));
        drop(peer);
        reader.join().unwrap();
        assert_eq!(reply.unwrap().unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_second_instance_hands_its_arguments_to_the_first() {
        let dir = std::env::temp_dir().join(format!("rscode-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        assert_eq!(send_to_running_instance(&socket, &[], &dir).unwrap(), None, "nothing listens yet");
        #[cfg(unix)]
        {
            drop(Listener::bind(&socket).unwrap());
            assert_eq!(send_to_running_instance(&socket, &[], &dir).unwrap(), None);
            assert!(!socket.exists(), "a stale socket file is removed");
        }
        let mut launches = listen(&socket).unwrap();
        let request = std::thread::spawn({
            let socket = socket.clone();
            move || request_main_diagnostics(&socket)
        });
        let Some(Launch::Status(reply)) = futures::executor::block_on(launches.next()) else { panic!("a status request") };
        reply.send(crate::diagnostics::MainDiagnostics { main_pid: 7, ..Default::default() }).unwrap();
        assert_eq!(request.join().unwrap().map(|info| info.main_pid), Some(7));
        let args = vec!["rscode".to_owned(), "folder".to_owned()];
        #[cfg(windows)]
        {
            // A slow startup can delay dispatch beyond WaitNamedPipeW's timeout for a third client.
            let connect = |message: Value| {
                let mut stream = Stream::connect(&socket).unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                writeln!(stream, "{message}").unwrap();
                BufReader::new(stream).lines()
            };
            let mut first = connect(json!({ "args": ["first"] }));
            let mut status = connect(json!({ "status": true }));
            let mut last = connect(json!({ "args": ["last"] }));
            let Some(Launch::Open { reply, .. }) = futures::executor::block_on(launches.next()) else { panic!("first launch") };
            let Some(Launch::Status(diagnostics)) = futures::executor::block_on(launches.next()) else { panic!("status") };
            reply.send(()).unwrap();
            assert_eq!(first.next().unwrap().unwrap(), "ok", "status cannot delay an earlier acknowledgement");
            diagnostics.send(crate::diagnostics::MainDiagnostics { main_pid: 7, ..Default::default() }).unwrap();
            assert_eq!(serde_json::from_str::<crate::diagnostics::MainDiagnostics>(&status.next().unwrap().unwrap()).unwrap().main_pid, 7);
            let Some(Launch::Open { args, reply, .. }) = futures::executor::block_on(launches.next()) else { panic!("last launch") };
            assert_eq!(args, ["last"]);
            reply.send(()).unwrap();
            assert_eq!(last.next().unwrap().unwrap(), "ok");
        }
        std::thread::scope(|scope| {
            for handled in [true, false] {
                let client = scope.spawn(|| send_to_running_instance(&socket, &args, Path::new("/tmp")).unwrap());
                let Some(Launch::Open { args: sent, cwd, reply, .. }) = futures::executor::block_on(launches.next()) else { panic!("an open launch") };
                assert_eq!((&sent, cwd), (&args, PathBuf::from("/tmp")));
                if handled {
                    reply.send(()).unwrap();
                } else {
                    #[cfg(unix)]
                    std::fs::remove_file(&socket).unwrap();
                    launches.close();
                    drop(reply);
                }
                assert_eq!(client.join().unwrap(), Some(handled), "a discarded launch is not acknowledged");
            }
        });
        drop(Listener::bind(&socket).expect("the caller can take over the retired listener"));
        #[cfg(unix)]
        {
            // A primary that exits before acknowledging can leave its socket file behind.
            assert!(listen(&socket).is_none());
            drop(retry_launch(&socket, &args, &dir).unwrap().expect("claim the stale socket"));
            assert_eq!(send_to_running_instance(&socket, &args, &dir).unwrap(), Some(false));
            std::fs::remove_file(&socket).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
