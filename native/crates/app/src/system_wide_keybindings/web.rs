//! Electron's globalShortcut in the browser: a page cannot take a key outside its own tab, so every registration
//! fails and no press is ever sent.

use futures::channel::mpsc::UnboundedSender;

use super::{Candidate, ShortcutRegistry};

pub struct HotKeys;

impl HotKeys {
    pub fn new(_presses: UnboundedSender<u32>) -> HotKeys {
        HotKeys
    }

    pub fn accelerator(&self, _id: u32) -> Option<&str> {
        None
    }
}

impl ShortcutRegistry for HotKeys {
    fn register(&mut self, _binding: &Candidate) -> bool {
        false
    }

    fn unregister(&mut self, _accelerator: &str) {}
}
