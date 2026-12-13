//! System-wide keybindings: `"systemWide": true` in keybindings.json registers the key as an OS global shortcut that
//! runs its command while another application is active. systemWideKeybindings.ts selects the bindings,
//! globalKeybindingsMainService.ts keeps the OS registrations in step with them, and `HotKeys` registers with
//! Carbon's RegisterEventHotKey on macOS, X11 key grabs or the GlobalShortcuts portal on Linux and RegisterHotKey on
//! Windows, as Electron's globalShortcut does. As in upstream's main process, one `GlobalShortcuts` and one
//! `HotKeys` serve every window of the process.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use serde_json::Value;

use crate::keybindings::{self, Chord, Item};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
pub use linux::HotKeys;
#[cfg(target_os = "macos")]
pub use macos::HotKeys;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::HotKeys;

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub accelerator: String,
    pub chord: Chord,
    pub command: String,
    pub args: Option<Value>,
    pub user_settings_label: String,
    pub has_when: bool,
}

#[derive(Debug, PartialEq)]
pub struct Rejection {
    pub command: String,
    pub user_settings_label: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Selection {
    pub candidates: Vec<Candidate>,
    pub unsupported: Vec<Rejection>,
    pub duplicates: Vec<Rejection>,
}

/// `selectSystemWideKeybindings` without a window context: the user's system-wide keybindings with an Electron
/// accelerator, the first one winning an accelerator. Only chat's screenshot action marks a default rule
/// system-wide, so the defaults branch selects nothing in the port.
pub fn select(items: &[Item]) -> Selection {
    let mut selection = Selection::default();
    let mut seen = HashSet::new();
    for item in items {
        if !item.system_wide || item.is_default || item.command.is_empty() || item.keybinding.is_empty() {
            continue;
        }
        let user_settings_label = keybindings::user_settings_label(&item.keybinding);
        let Some(accelerator) = keybindings::electron_accelerator(&item.keybinding) else {
            selection.unsupported.push(Rejection { command: item.command.clone(), user_settings_label });
            continue;
        };
        if !seen.insert(accelerator.clone()) {
            selection.duplicates.push(Rejection { command: item.command.clone(), user_settings_label });
            continue;
        }
        let chord = item.keybinding[0];
        selection.candidates.push(Candidate { accelerator, chord, command: item.command.clone(), args: item.args.clone(), user_settings_label, has_when: item.when.is_some() });
    }
    selection
}

/// Electron's `globalShortcut`: `register` is false when the OS or another application holds the accelerator.
pub trait ShortcutRegistry {
    fn register(&mut self, binding: &Candidate) -> bool;
    fn unregister(&mut self, accelerator: &str);
}

/// `GlobalKeybindingsMainService`: one per process, the OS registrations for the union of every window's
/// bindings, and the window a press runs in.
pub struct GlobalShortcuts<R> {
    pub registry: R,
    /// Each window's bindings by its id, in the order the windows first sent them.
    windows: Vec<(u64, Vec<Candidate>)>,
    registered: HashSet<String>,
    failed: HashSet<String>,
}

impl<R: ShortcutRegistry> GlobalShortcuts<R> {
    pub fn new(registry: R) -> Self {
        GlobalShortcuts { registry, windows: Vec::new(), registered: HashSet::new(), failed: HashSet::new() }
    }

    /// `updateKeybindings`: replaces the window's bindings, reconciles the OS registrations and returns the
    /// labels of the window's bindings that failed.
    pub fn update(&mut self, window: u64, candidates: Vec<Candidate>) -> Vec<String> {
        let mut bindings: Vec<Candidate> = Vec::new();
        for candidate in candidates {
            if bindings.iter().any(|binding| binding.accelerator == candidate.accelerator) {
                eprintln!("[GlobalKeybindings] duplicate accelerator '{}' in window {window}, keeping first", candidate.accelerator);
                continue;
            }
            bindings.push(candidate);
        }
        let position = self.windows.iter().position(|(id, _)| *id == window);
        match (position, bindings.is_empty()) {
            (Some(position), true) => {
                self.windows.remove(position);
            }
            (Some(position), false) => self.windows[position].1 = bindings,
            (None, true) => {}
            (None, false) => self.windows.push((window, bindings)),
        }
        self.reconcile();
        self.bindings(window).iter().filter(|binding| self.failed.contains(&binding.accelerator)).map(|binding| binding.user_settings_label.clone()).collect()
    }

    /// `removeWindowKeybindings`: a closed window's accelerators are unregistered once no other window wants them.
    pub fn remove_window(&mut self, window: u64) {
        if let Some(position) = self.windows.iter().position(|(id, _)| *id == window) {
            self.windows.remove(position);
            self.reconcile();
        }
    }

    /// `reconcile`: unregisters what no window wants any more and registers the rest, retrying earlier failures.
    fn reconcile(&mut self) {
        let mut desired: Vec<&Candidate> = Vec::new();
        for binding in self.windows.iter().flat_map(|(_, bindings)| bindings) {
            if !desired.iter().any(|desired| desired.accelerator == binding.accelerator) {
                desired.push(binding);
            }
        }
        let unwanted: Vec<String> = self.registered.iter().filter(|accelerator| !desired.iter().any(|binding| binding.accelerator == **accelerator)).cloned().collect();
        for accelerator in unwanted {
            self.registry.unregister(&accelerator);
            self.registered.remove(&accelerator);
            self.failed.remove(&accelerator);
        }
        for binding in desired {
            if self.registered.contains(&binding.accelerator) {
                continue;
            }
            if self.registry.register(binding) {
                self.registered.insert(binding.accelerator.clone());
                self.failed.remove(&binding.accelerator);
            } else {
                self.failed.insert(binding.accelerator.clone());
                eprintln!("[GlobalKeybindings] failed to register accelerator '{}' (already taken by the OS or another application)", binding.accelerator);
            }
        }
    }

    fn bindings(&self, window: u64) -> &[Candidate] {
        self.windows.iter().find(|(id, _)| *id == window).map_or(&[], |(_, bindings)| bindings.as_slice())
    }

    /// The window's binding of the accelerator.
    pub fn binding(&self, window: u64, accelerator: &str) -> Option<&Candidate> {
        self.bindings(window).iter().find(|binding| binding.accelerator == accelerator)
    }

    /// `onTrigger`: the window a press of the accelerator runs in, with its current binding: the focused window if
    /// it has one, else the window active last if it has one, else the open window with the lowest id that has
    /// one. The window is not focused, as upstream's is not.
    pub fn target(&self, accelerator: &str, focused: Option<u64>, last_active: Option<u64>, open: impl Fn(u64) -> bool) -> Option<(u64, &Candidate)> {
        let owned = |window: u64| self.binding(window, accelerator).map(|binding| (window, binding));
        if let Some(target) = focused.and_then(owned).or_else(|| last_active.and_then(owned)) {
            return Some(target);
        }
        let window = self.windows.iter().map(|(id, _)| *id).filter(|id| open(*id) && self.binding(*id, accelerator).is_some()).min()?;
        owned(window)
    }
}

/// The process's `GlobalShortcuts`, which every window's `SystemWide` updates. GPUI's main thread owns it.
pub type SharedShortcuts = Rc<RefCell<GlobalShortcuts<HotKeys>>>;

/// SystemWideKeybindingsContribution: the window's registrations once started, and the warnings each sync
/// returns for the workbench to notify.
#[derive(Default)]
pub struct SystemWide {
    /// The process's service and this window's id in it.
    shortcuts: Option<(SharedShortcuts, u64)>,
    candidates: Vec<Candidate>,
    warned_when_labels: HashSet<String>,
    reported_failures: Vec<String>,
}

impl SystemWide {
    pub fn set_keybindings(&mut self, items: &[Item]) -> Vec<String> {
        let selection = select(items);
        for rejection in &selection.unsupported {
            eprintln!("[SystemWideKeybindings] '{}' cannot be registered as a system-wide shortcut (only single key combinations are supported).", rejection.user_settings_label);
        }
        for rejection in &selection.duplicates {
            eprintln!("[SystemWideKeybindings] duplicate system-wide accelerator for '{}', keeping the first binding.", rejection.user_settings_label);
        }
        let mut newly_warned = Vec::new();
        for candidate in &selection.candidates {
            if candidate.has_when && self.warned_when_labels.insert(candidate.user_settings_label.clone()) {
                newly_warned.push(candidate.user_settings_label.clone());
            }
        }
        let mut warnings = Vec::new();
        if !newly_warned.is_empty() {
            warnings.push(format!("The \"when\" clause is ignored for system-wide keybindings ({}); they are always active while {} is running.", newly_warned.join(", "), crate::product::name_long()));
        }
        self.candidates = selection.candidates;
        warnings.extend(self.sync());
        warnings
    }

    /// Joins the process's service as the window with the id `window`.
    pub fn start(&mut self, shortcuts: SharedShortcuts, window: u64) -> Option<String> {
        self.shortcuts = Some((shortcuts, window));
        self.sync()
    }

    fn sync(&mut self) -> Option<String> {
        let (shortcuts, window) = self.shortcuts.as_ref()?;
        let mut failed = shortcuts.borrow_mut().update(*window, self.candidates.clone());
        failed.sort();
        if failed == self.reported_failures {
            return None;
        }
        let warning = (!failed.is_empty()).then(|| {
            format!("Some system-wide keybindings could not be registered ({}); the key combination may already be taken by the operating system or another application.", failed.join(", "))
        });
        self.reported_failures = failed;
        warning
    }
}

/// The window's workbench is gone: upstream's `onBeforeCloseWindow` and `onDidDestroyWindow` remove its bindings.
impl Drop for SystemWide {
    fn drop(&mut self) {
        if let Some((shortcuts, window)) = &self.shortcuts {
            shortcuts.borrow_mut().remove_window(*window);
        }
    }
}

#[cfg(test)]
mod tests;
