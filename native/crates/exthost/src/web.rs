//! The socket to the extension host in the browser: there is no host process, so nothing ever connects.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::Path;
use std::time::Duration;

pub struct Listener;

impl Listener {
    pub fn bind(_path: &Path) -> Result<Listener> {
        Err(Error::new(ErrorKind::Unsupported, "no extension host in the browser"))
    }
}

pub struct Stream;

impl Stream {
    pub fn try_clone(&self) -> Result<Stream> {
        Ok(Stream)
    }
}

impl Read for Stream {
    fn read(&mut self, _buffer: &mut [u8]) -> Result<usize> {
        Ok(0)
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> Result<usize> {
        Ok(buffer.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

pub fn accept_with_timeout(_listener: &mut Listener, _timeout: Duration) -> anyhow::Result<Stream> {
    anyhow::bail!("no extension host in the browser")
}
