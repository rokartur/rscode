//! Port forwarding of a remote window (P5 of port/notes.md "Remote (proposal)"): tunnelService.ts's default tunnels,
//! remoteTunnelService's `connectRemoteAgentTunnel` (remoteAgentConnection.ts `doConnectRemoteAgentTunnel`). A local
//! listener on 127.0.0.1 (`remote.localPortHost` `localhost`, never all interfaces) opens a `Tunnel` connection per
//! accepted socket; after its handshake the server pipes the raw socket to `host:port` on its side
//! (remoteExtensionHostAgentServer.ts `_createTunnel`), and so does this side.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::connection::{self, Address, Client, ConnectionType, SharedAddress};
use crate::frame::{Frame, FrameReader, FrameType, encode_frame};

/// The Tunnel handshake on the raw socket, without a `PersistentProtocol`: the server stops speaking it after its
/// answer. Returns the socket and the tunnel bytes that came with the answer.
pub fn connect_tunnel(address: &Address, client: &Client, host: &str, port: u16) -> anyhow::Result<(TcpStream, Vec<u8>)> {
    let token = connection::require_connection_token(address)?.to_owned();
    let (mut socket, initial) = connection::create_socket(address, client, &connection::generate_uuid()?, false)?;
    let mut reader = FrameReader::default();
    reader.push(&initial);
    let send_control = |socket: &mut TcpStream, value: Value| -> std::io::Result<()> {
        let mut bytes = Vec::new();
        encode_frame(&Frame { kind: FrameType::Control, id: 0, ack: 0, data: value.to_string().into_bytes() }, &mut bytes);
        socket.write_all(&bytes)
    };
    socket.set_read_timeout(Some(Duration::from_secs(30)))?;
    let read_control = |socket: &mut TcpStream, reader: &mut FrameReader| -> anyhow::Result<Value> {
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if let Some(frame) = reader.next_frame()? {
                if frame.kind != FrameType::Control {
                    continue;
                }
                let message: Value = serde_json::from_slice(&frame.data)?;
                anyhow::ensure!(message["type"] != "error", "{}", message["reason"].as_str().unwrap_or("The tunnel was refused"));
                return Ok(message);
            }
            let n = socket.read(&mut chunk)?;
            anyhow::ensure!(n > 0, "The server closed the tunnel during its handshake");
            reader.push(&chunk[..n]);
        }
    };
    send_control(&mut socket, json!({ "type": "auth", "auth": token, "data": connection::generate_uuid()? }))?;
    let sign = read_control(&mut socket, &mut reader)?;
    let mut request = json!({ "type": "connectionType", "signedData": sign["data"], "desiredConnectionType": ConnectionType::Tunnel as u8, "args": { "host": host, "port": port } });
    if let Some(commit) = &client.commit {
        request["commit"] = json!(commit);
    }
    send_control(&mut socket, request)?;
    let answer = read_control(&mut socket, &mut reader)?;
    anyhow::ensure!(answer["type"] == "ok", "Unexpected tunnel answer {answer}");
    socket.set_read_timeout(None)?;
    Ok((socket, reader.take_rest()))
}

/// A forwarded port: `remote_host:remote_port` on the server is `127.0.0.1:local_port` here.
#[derive(Clone, Debug, PartialEq)]
pub struct Tunnel {
    pub remote_host: String,
    pub remote_port: u16,
    pub local_port: u16,
}

/// tunnelModel.ts `TunnelSource`. Only the session that opened an explicit extension tunnel may dispose it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TunnelSource {
    Window,
    User,
    Extension(u32),
}

struct Forward {
    tunnel: Arc<Tunnel>,
    source: TunnelSource,
    local_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Forward {
    fn shutdown(&mut self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        // Self-connect wakes the blocking `accept()` immediately with zero idle polling.
        let _ = TcpStream::connect_timeout(&self.local_addr, Duration::from_millis(200));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The forwarded ports of a remote window.
pub struct PortForwarder {
    address: SharedAddress,
    client: Client,
    forwards: Mutex<Vec<Forward>>,
}

fn pipe(mut from: TcpStream, mut to: TcpStream) {
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if to.write_all(&chunk[..n]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

impl PortForwarder {
    pub fn new(address: SharedAddress, client: Client) -> Arc<Self> {
        Arc::new(PortForwarder { address, client, forwards: Mutex::new(Vec::new()) })
    }

    /// Each listener has its own descriptor. A pending picker retains only the descriptor, never the listener.
    pub fn tunnels(&self) -> Vec<Arc<Tunnel>> {
        self.forwards.lock().unwrap().iter().map(|forward| forward.tunnel.clone()).collect()
    }

    /// tunnelService.ts `openTunnel`: the local port of `remote_host:remote_port`, forwarded now unless it is already.
    /// The local port is the remote one when it is free (`local_port` asks for another), else any free one.
    pub fn forward(&self, remote_host: &str, remote_port: u16, local_port: Option<u16>) -> std::io::Result<Arc<Tunnel>> {
        self.forward_from(TunnelSource::Window, remote_host, remote_port, local_port)
    }

    pub fn forward_from(&self, source: TunnelSource, remote_host: &str, remote_port: u16, local_port: Option<u16>) -> std::io::Result<Arc<Tunnel>> {
        let mut forwards = self.forwards.lock().unwrap();
        if let Some(forward) = forwards.iter_mut().find(|forward| forward.tunnel.remote_port == remote_port && forward.tunnel.remote_host == remote_host) {
            // A manual forward takes precedence in either order. Reuse by an extension cannot claim the listener.
            if source == TunnelSource::User {
                forward.source = source;
            }
            return Ok(forward.tunnel.clone());
        }
        let wanted = local_port.unwrap_or(remote_port);
        let listener = TcpListener::bind(("127.0.0.1", wanted)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
        let local_addr = listener.local_addr()?;
        debug_assert!(local_addr.ip().is_loopback());
        let tunnel = Arc::new(Tunnel { remote_host: remote_host.to_owned(), remote_port, local_port: local_addr.port() });
        let stop = Arc::new(AtomicBool::new(false));
        let (address, client, host, accept_stop) = (self.address.clone(), self.client.clone(), remote_host.to_owned(), stop.clone());
        let thread = std::thread::Builder::new().name(format!("remote-forward-{remote_port}")).spawn(move || {
            loop {
                if accept_stop.load(Ordering::Acquire) {
                    break;
                }
                let (local, _) = match listener.accept() {
                    Ok(accepted) => accepted,
                    Err(_) => break,
                };
                if accept_stop.load(Ordering::Acquire) {
                    drop(local);
                    break;
                }
                let (address, client, host) = (address.current(), client.clone(), host.clone());
                let _ = std::thread::Builder::new().name("remote-tunnel".into()).spawn(move || {
                    let _ = local.set_nodelay(true);
                    let (remote, rest) = match connect_tunnel(&address, &client, &host, remote_port) {
                        Ok(connected) => connected,
                        Err(error) => {
                            eprintln!("[remote] tunnel to {host}:{remote_port} failed: {error:#}");
                            return;
                        }
                    };
                    let mut to_local = match local.try_clone() {
                        Ok(local) => local,
                        Err(_) => return,
                    };
                    if !rest.is_empty() && to_local.write_all(&rest).is_err() {
                        return;
                    }
                    let (Ok(from_remote), Ok(to_remote)) = (remote.try_clone(), remote.try_clone()) else { return };
                    let downstream = std::thread::spawn(move || pipe(from_remote, to_local));
                    pipe(local, to_remote);
                    let _ = downstream.join();
                    let _ = remote.shutdown(Shutdown::Both);
                });
            }
        })?;
        forwards.push(Forward { tunnel: tunnel.clone(), source, local_addr, stop, thread: Some(thread) });
        Ok(tunnel)
    }

    pub fn is_current(&self, tunnel: &Arc<Tunnel>) -> bool {
        self.forwards.lock().unwrap().iter().any(|forward| Arc::ptr_eq(&forward.tunnel, tunnel))
    }

    pub fn close_selected(&self, tunnel: &Arc<Tunnel>) -> bool {
        self.close_matching(|forward| Arc::ptr_eq(&forward.tunnel, tunnel))
    }

    pub fn close_for_host(&self, start: u32, remote_host: &str, remote_port: u16) -> bool {
        self.close_matching(|forward| forward.source == TunnelSource::Extension(start) && forward.tunnel.remote_port == remote_port && forward.tunnel.remote_host == remote_host)
    }

    /// Check ownership or identity and remove the listener under one lock. Existing streams finish on their own.
    fn close_matching(&self, matches: impl Fn(&Forward) -> bool) -> bool {
        let mut forward = {
            let mut forwards = self.forwards.lock().unwrap();
            let Some(index) = forwards.iter().position(matches) else { return false };
            forwards.swap_remove(index)
        };
        forward.shutdown();
        true
    }

    pub fn close_all(&self) {
        let to_stop: Vec<_> = self.forwards.lock().unwrap().drain(..).collect();
        for mut forward in to_stop {
            forward.shutdown();
        }
    }
}

impl Drop for PortForwarder {
    fn drop(&mut self) {
        self.close_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn connect_tunnel_rejects_missing_or_empty_token() {
        let client = Client::default();
        for token in [None, Some(String::new()), Some("  ".into())] {
            let addr = Address { host: "127.0.0.1".into(), port: 1, connection_token: token.clone() };
            let err = connect_tunnel(&addr, &client, "127.0.0.1", 8080).unwrap_err();
            assert!(err.to_string().contains("Connection token is required"), "unexpected error for {token:?}: {err}");
        }
    }

    #[test]
    fn listener_identity_and_ownership_survive_reuse_but_not_replacement() {
        let addr = connection::AddressProvider::new(Address { host: "127.0.0.1".into(), port: 1, connection_token: None });
        let ports = PortForwarder::new(addr, Client::default());
        let first = ports.forward_from(TunnelSource::Extension(1), "localhost", 8080, Some(0)).unwrap();
        assert!(!ports.close_for_host(2, "localhost", 8080));
        let manual = ports.forward_from(TunnelSource::User, "localhost", 8080, None).unwrap();
        assert!(Arc::ptr_eq(&manual, &first));
        assert!(!ports.close_for_host(1, "localhost", 8080));
        assert!(ports.close_selected(&manual));
        let next = ports.forward("localhost", 8080, Some(first.local_port)).unwrap();
        assert!(!ports.is_current(&first));
        assert!(!ports.close_selected(&first));
        assert!(ports.is_current(&next));
    }

    #[test]
    fn forwarder_binds_loopback_only_and_closes_without_polling_delay() {
        let addr = connection::AddressProvider::new(Address { host: "127.0.0.1".into(), port: 1, connection_token: Some("tok".into()) });
        let forwarder = PortForwarder::new(addr, Client::default());
        let tunnel = forwarder.forward("127.0.0.1", 59123, Some(0)).unwrap();
        let stored_addr = forwarder.forwards.lock().unwrap()[0].local_addr;
        assert_eq!(stored_addr.ip(), std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        assert_eq!(stored_addr.port(), tunnel.local_port);
        assert!(TcpStream::connect_timeout(&stored_addr, Duration::from_millis(200)).is_ok());

        let started = Instant::now();
        assert!(forwarder.close_selected(&tunnel));
        assert!(started.elapsed() < Duration::from_millis(500), "close should wake accept immediately, took {:?}", started.elapsed());
        assert!(forwarder.tunnels().is_empty());
        // The bound port must be released once close returns.
        assert!(TcpListener::bind(("127.0.0.1", tunnel.local_port)).is_ok());
    }
}
