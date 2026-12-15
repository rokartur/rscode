//! SSH to a machine of the tailnet, over a stream of its tunnel. The protocol is russh's; this logs in, first the
//! way Tailscale SSH expects (the `none` method: the tailnet already knows who the node's owner is, and its access
//! rules decide), then with a password or a key for any other server, and runs a terminal's shell on a channel.

use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::future::Either;
use futures::{FutureExt, StreamExt, select};
use russh::ChannelMsg;
use russh::client::{self, AuthResult, Handle, Handler, Session};
use russh::keys::PublicKeyOrCertificate;

use crate::netmap::Machine;
use crate::tunnel::Tunnel;
use crate::web;

/// How long a machine has to accept the connection.
const CONNECT_TIMEOUT: u64 = 20_000;

struct Client {
    /// The host keys the tailnet lists for the machine.
    host_keys: Vec<String>,
    banners: UnboundedSender<String>,
}

/// The key of an authorized_keys line, without its comment.
fn key_of(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split_whitespace();
    Some((parts.next()?, parts.next()?))
}

impl Handler for Client {
    type Error = russh::Error;

    async fn auth_banner(&mut self, banner: &str, _: &mut Session) -> Result<(), russh::Error> {
        let _ = self.banners.unbounded_send(banner.to_owned());
        Ok(())
    }

    /// A machine with Tailscale SSH has its host keys in the netmap, and must show one of them. Any other SSH server
    /// is taken on the tunnel's word: only the machine that holds the node key the control plane listed can answer
    /// in it.
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, russh::Error> {
        if self.host_keys.is_empty() {
            return Ok(true);
        }
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else { return Ok(false) };
        let Ok(shown) = key.to_openssh() else { return Ok(false) };
        Ok(self.host_keys.iter().any(|known| key_of(known).is_some() && key_of(known) == key_of(&shown)))
    }
}

/// A session on a machine, logged in.
#[derive(Clone)]
pub struct Ssh {
    handle: Rc<Handle<Client>>,
}

/// A connection to a machine's SSH server that no user is logged in on yet.
pub struct Login {
    handle: Handle<Client>,
    banners: UnboundedReceiver<String>,
    machine: String,
}

/// A login's end: in, refused (the connection is there for another try), or the connection broke.
pub type Attempt = Result<Result<Ssh, Login>, String>;

/// A private key, read.
pub struct Key(Arc<russh::keys::PrivateKey>);

/// Reads a private key file's text (OpenSSH, PEM or PuTTY), with its passphrase when it has one.
pub fn read_key(text: &str, passphrase: Option<&str>) -> Result<Key, String> {
    russh::keys::decode_secret_key(text, passphrase).map(|key| Key(Arc::new(key))).map_err(|error| error.to_string())
}

impl Login {
    /// Connects to the SSH server of `machine`.
    pub async fn open(tunnel: &Tunnel, machine: &Machine) -> Result<Login, String> {
        let stream = tunnel.connect(22);
        select! {
            opened = stream.opened().fuse() => opened.map_err(|error| format!("{}: {error}", machine.name))?,
            () = web::sleep(CONNECT_TIMEOUT).fuse() => return Err(format!("{} did not answer", machine.name)),
        }
        let (sender, banners) = unbounded();
        let client = Client { host_keys: machine.ssh_host_keys.clone(), banners: sender };
        let handle = client::connect_stream(Arc::new(client::Config::default()), stream, client).await.map_err(|error| format!("{}: {error}", machine.name))?;
        Ok(Login { handle, banners, machine: machine.name.clone() })
    }

    fn settle(self, result: Result<AuthResult, russh::Error>) -> Attempt {
        match result {
            Ok(AuthResult::Success) => Ok(Ok(Ssh { handle: Rc::new(self.handle) })),
            Ok(AuthResult::Failure { .. }) => Ok(Err(self)),
            Err(error) => Err(format!("{}: {error}", self.machine)),
        }
    }

    /// The login of Tailscale SSH: no secret, the tailnet knows the node's owner and its access rules decide.
    /// `banner` gets what the machine says meanwhile: check mode sends the page to approve the session at.
    pub async fn none(mut self, user: &str, mut banner: impl FnMut(String)) -> Attempt {
        let result = {
            let mut login = pin!(self.handle.authenticate_none(user).fuse());
            loop {
                select! {
                    result = login => break result,
                    text = self.banners.next() => banner(text.unwrap_or_default()),
                }
            }
        };
        self.settle(result)
    }

    pub async fn password(mut self, user: &str, password: &str) -> Attempt {
        let result = self.handle.authenticate_password(user, password).await;
        self.settle(result)
    }

    pub async fn key(mut self, user: &str, key: Key) -> Attempt {
        // An RSA key signs with the strongest hash the server takes.
        let hash = self.handle.best_supported_rsa_hash().await.ok().flatten().flatten();
        let result = self.handle.authenticate_publickey(user, russh::keys::PrivateKeyWithHashAlg::new(key.0, hash)).await;
        self.settle(result)
    }
}

pub enum ShellEvent {
    Data(Vec<u8>),
    /// The shell ended, with its exit status when it had one.
    Exit(Option<u32>),
}

enum Command {
    Write(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// A terminal's end of a shell on the machine. Dropping it closes the shell.
pub struct Shell {
    commands: UnboundedSender<Command>,
}

impl Shell {
    pub fn write(&self, bytes: &[u8]) {
        let _ = self.commands.unbounded_send(Command::Write(bytes.to_vec()));
    }

    pub fn resize(&self, columns: u16, rows: u16) {
        let _ = self.commands.unbounded_send(Command::Resize(columns, rows));
    }

    pub fn close(&self) {
        let _ = self.commands.unbounded_send(Command::Close);
    }
}

impl Ssh {
    /// Runs `command` on a terminal of `columns` by `rows`, the user's shell when there is none. `events` gets its
    /// output and its end.
    pub fn shell(&self, command: Option<String>, columns: u16, rows: u16, mut events: impl FnMut(ShellEvent) + 'static) -> Shell {
        let (commands, received) = unbounded();
        let handle = self.handle.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let status = match run(&handle, command, columns, rows, received, &mut events).await {
                Ok(status) => status,
                Err(error) => {
                    events(ShellEvent::Data(format!("{error}\r\n").into_bytes()));
                    None
                }
            };
            events(ShellEvent::Exit(status));
        });
        Shell { commands }
    }
}

async fn run(handle: &Handle<Client>, command: Option<String>, columns: u16, rows: u16, mut commands: UnboundedReceiver<Command>, events: &mut impl FnMut(ShellEvent)) -> Result<Option<u32>, russh::Error> {
    let mut channel = handle.channel_open_session().await?;
    channel.request_pty(false, "xterm-256color", columns.into(), rows.into(), 0, 0, &[]).await?;
    match command {
        Some(command) => channel.exec(true, command).await?,
        None => channel.request_shell(true).await?,
    }
    let mut status = None;
    loop {
        let next = {
            let mut message = pin!(channel.wait().fuse());
            select! {
                message = message => Either::Left(message),
                command = commands.next() => Either::Right(command),
            }
        };
        match next {
            Either::Left(Some(ChannelMsg::Data { data })) => events(ShellEvent::Data(data.to_vec())),
            Either::Left(Some(ChannelMsg::ExtendedData { data, .. })) => events(ShellEvent::Data(data.to_vec())),
            Either::Left(Some(ChannelMsg::ExitStatus { exit_status })) => status = Some(exit_status),
            Either::Left(Some(ChannelMsg::Close) | None) => return Ok(status),
            Either::Left(Some(_)) => {}
            Either::Right(Some(Command::Write(bytes))) => channel.data_bytes(bytes).await?,
            Either::Right(Some(Command::Resize(columns, rows))) => channel.window_change(columns.into(), rows.into(), 0, 0).await?,
            Either::Right(Some(Command::Close) | None) => {
                channel.close().await?;
                return Ok(status);
            }
        }
    }
}
