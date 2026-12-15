//! The PTY in the browser. A page starts no process and opens no terminal device: a terminal runs on one of the
//! user's machines, over SSH through their tailnet (tailnet_remote.rs), once the page is connected to one. Until then
//! `spawn` fails and the terminal shows the launch error, as it does for a shell that is not found.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use futures::channel::mpsc::UnboundedSender;

use super::PtyEvent;

pub struct Pty {
    pub pid: i32,
    #[cfg(feature = "tailnet")]
    shell: tailnet::ssh::Shell,
}

impl Pty {
    /// The launch's executable, arguments, directory and environment are this machine's, and it has none: the
    /// machine runs its user's own shell.
    #[allow(clippy::too_many_arguments, reason = "node-pty's spawn options, as the native PTYs take them")]
    pub fn spawn(_executable: &Path, _args: &[String], _cwd: &Path, _env: &HashMap<String, String>, cols: u16, rows: u16, _conpty_inherit_cursor: bool, events: UnboundedSender<PtyEvent>) -> io::Result<Pty> {
        #[cfg(feature = "tailnet")]
        {
            use tailnet::ssh::ShellEvent;
            let shell = crate::tailnet_remote::shell(cols, rows, move |event| {
                let _ = events.unbounded_send(match event {
                    ShellEvent::Data(bytes) => PtyEvent::Data(bytes),
                    ShellEvent::Exit(status) => PtyEvent::Exit(status.map(|status| status as i32)),
                });
            });
            // The process is the machine's: there is no id of it here.
            return shell.map(|shell| Pty { pid: 0, shell }).ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "the browser starts no process: File > Connect to Machine over Tailscale opens a terminal on one of your machines"));
        }
        #[cfg(not(feature = "tailnet"))]
        {
            let _ = (cols, rows, events);
            Err(io::Error::new(io::ErrorKind::Unsupported, "a terminal process cannot be started in the browser"))
        }
    }

    pub fn write(&mut self, data: &[u8]) {
        #[cfg(feature = "tailnet")]
        self.shell.write(data);
        #[cfg(not(feature = "tailnet"))]
        let _ = data;
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        #[cfg(feature = "tailnet")]
        self.shell.resize(cols, rows);
        #[cfg(not(feature = "tailnet"))]
        let _ = (cols, rows);
    }

    pub fn kill(&self, _signal: i32) {
        #[cfg(feature = "tailnet")]
        self.shell.close();
    }

    pub fn has_child_processes(&self) -> bool {
        false
    }

    pub fn foreground_process(&self) -> Option<String> {
        None
    }

    pub fn cwd(&self) -> Option<String> {
        None
    }
}
