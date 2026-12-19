//! Attachments are local draft state, never part of the persisted transcript.
#![forbid(unsafe_code)]
use super::*;
fn trusted_root(w: &Workbench, untrusted: bool) -> Option<PathBuf> {
    if untrusted {
        return None;
    }
    interaction::trusted_root(w)
}
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Component, Path},
};

const MAX_CHIPS: usize = 5;
const MAX_FILE: usize = 256 * 1024;
const EXCERPT: usize = 4096;
const MAX_ROWS: usize = 5000;

#[derive(Default)]
pub(super) struct State {
    drafts: HashMap<String, Attachments>,
    picker: Option<Picker>,
    generation: u64,
}

struct Attachments {
    root: PathBuf,
    items: Vec<Chip>,
}
struct Chip {
    item: Item,
    include: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct Item {
    path: String,
    symbol: Option<(String, usize)>,
}
impl Item {
    fn label(&self) -> String {
        match &self.symbol {
            Some((name, line)) => format!("{name} · {}:{line}", self.path),
            None => self.path.clone(),
        }
    }
}
struct Picker {
    id: String,
    root: PathBuf,
    symbols: bool,
    query: String,
    rows: Option<Vec<Item>>,
    selected: usize,
}
impl Picker {
    fn matches(&self) -> Vec<&Item> {
        let needle = self.query.to_lowercase();
        self.rows
            .iter()
            .flatten()
            .filter(|row| row.label().to_lowercase().contains(&needle))
            .collect()
    }
}

fn safe_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.starts_with('.')
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && !matches!(
            name.as_str(),
            "target"
                | "node_modules"
                | "dist"
                | "build"
                | "vendor"
                | "env"
                | "venv"
                | "ssh"
                | "aws"
        )
        && ![
            "secret",
            "credential",
            "password",
            "passwd",
            "token",
            "private",
            "id_rsa",
            "id_ed",
            "id_dsa",
            "id_ecdsa",
            "apikey",
            "api_key",
            "api-key",
            "keystore",
            "keyring",
            "auth.",
            "service-account",
            "service_account",
            "serviceaccount",
            ".env",
            "env.",
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            "kubeconfig",
        ]
        .iter()
        .any(|s| name.contains(s))
}

fn allowed(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|s| s.len() <= 240 && !s.contains("//"))
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(n) if n.to_str().is_some_and(safe_name)))
        && matches!(
            path.extension().and_then(|s| s.to_str()),
            Some(
                "rs" | "js"
                    | "jsx"
                    | "ts"
                    | "tsx"
                    | "py"
                    | "go"
                    | "java"
                    | "kt"
                    | "cs"
                    | "cpp"
                    | "h"
                    | "c"
                    | "hpp"
                    | "rb"
                    | "swift"
                    | "php"
                    | "md"
                    | "txt"
                    | "css"
                    | "html"
                    | "toml"
                    | "json"
                    | "yaml"
                    | "yml"
                    | "gd"
                    | "sh"
                    | "lua"
            )
        )
}

// Require a canonical root and reject symlinks at every component, including
// aliases of sensitive files inside the workspace. Recheck at send time.
fn checked(root: &Path, relative: &Path) -> Option<PathBuf> {
    if !allowed(relative) {
        return None;
    }
    let path = root.join(relative);
    if path.canonicalize().ok()? != path {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    (meta.is_file() && meta.len() <= MAX_FILE as u64).then_some(path)
}

fn read_text(path: &Path) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > MAX_FILE || text.contains('\0') {
        return None;
    }
    static SENSITIVE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:password|passwd|api[_-]?key|access[_-]?key|auth[_-]?token|client[_-]?secret|private[_-]?key|refresh[_-]?token|access[_-]?token|secret|token)["']?\s*[:=]\s*[^\s]|(?:sk-(?:proj-|live-)?|xox[baprs]-|glpat-)[a-z0-9_\-]{16,}"#).unwrap()
    });
    if SENSITIVE.is_match(&text) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "private key-----",
        "password=",
        "api_key=",
        "ghp_",
        "github_pat_",
        "sk-live-",
        "akia",
        "bearer ",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return None;
    }
    Some(text)
}

fn declarations() -> regex::Regex {
    regex::Regex::new(r"(?m)^\s*(?:(?:pub(?:\([^)]*\))?|async|export|default|public|private|static|abstract|unsafe)\s+)*(?:fn|struct|enum|trait|mod|type|class|interface|def|function|func|const|let|var|impl)\s+([\p{L}_$][\w$]{0,95})\b").unwrap()
}

fn scan(root: &Path, symbols: bool) -> Vec<Item> {
    let mut rows = Vec::new();
    let mut dirs = std::collections::VecDeque::from([PathBuf::new()]);
    let mut remaining = 10_000usize;
    let mut bytes = 8 * 1024 * 1024;
    let pattern = declarations();
    'walk: while let Some(dir) = dirs.pop_front() {
        let absolute = root.join(&dir);
        if absolute.canonicalize().ok().as_ref() != Some(&absolute) {
            continue;
        }
        let Ok(entries) = fs::read_dir(absolute) else {
            continue;
        };
        for entry in entries.take(remaining) {
            remaining -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !safe_name(&name) {
                continue;
            }
            let relative = dir.join(name);
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && relative.components().count() < 16 {
                dirs.push_back(relative);
                continue;
            }
            if !kind.is_file() || !allowed(&relative) {
                continue;
            }
            let path = relative.to_string_lossy().into_owned();
            if symbols {
                let Some(full) = checked(root, &relative) else {
                    continue;
                };
                let Ok(meta) = full.metadata() else { continue };
                let cost = (meta.len() as usize).max(1024);
                if cost > bytes {
                    continue;
                }
                bytes -= cost;
                let Some(text) = read_text(&full) else {
                    continue;
                };
                for (i, line) in text.lines().enumerate() {
                    if let Some(hit) = pattern.captures(line) {
                        rows.push(Item {
                            path: path.clone(),
                            symbol: Some((hit[1].to_owned(), i + 1)),
                        });
                        if rows.len() == MAX_ROWS {
                            break 'walk;
                        }
                    }
                }
            } else {
                rows.push(Item { path, symbol: None });
                if rows.len() == MAX_ROWS {
                    break;
                }
            }
        }
        if remaining == 0 || rows.len() == MAX_ROWS {
            break;
        }
    }
    rows.sort_by_cached_key(Item::label);
    rows
}

impl State {
    pub(super) fn payload(
        &self,
        id: &str,
        root: Option<&Path>,
        untrusted: bool,
    ) -> Result<Option<String>, &'static str> {
        let Some(draft) = self.drafts.get(id) else {
            return Ok(None);
        };
        if untrusted {
            return Err("Attachments require a trusted provider.");
        }
        let root = root
            .and_then(|p| p.canonicalize().ok())
            .filter(|p| *p == draft.root)
            .ok_or("Workspace or trust changed. Remove context and select it again.")?;
        let mut rows = Vec::new();
        for chip in &draft.items {
            let full = checked(&root, Path::new(&chip.item.path))
                .ok_or("Attachment unavailable, unsafe or over 256 KiB. Remove it and retry.")?;
            let mut row = serde_json::json!({"path":chip.item.path, "symbol":chip.item.symbol});
            if chip.include {
                let text = read_text(&full).ok_or("Cannot attach binary, sensitive or unreadable text. Remove the excerpt and retry.")?;
                let start = if let Some((name, line)) = &chip.item.symbol {
                    let mut lines = text.split_inclusive('\n');
                    let offset: usize = lines.by_ref().take(line - 1).map(str::len).sum();
                    if !lines
                        .next()
                        .and_then(|s| declarations().captures(s))
                        .is_some_and(|hit| &hit[1] == name)
                    {
                        return Err("Symbol moved. Select it again before sending.");
                    }
                    offset
                } else {
                    0
                };
                let end = text.floor_char_boundary((start + EXCERPT).min(text.len()));
                row["excerpt"] = serde_json::json!(&text[start..end]);
                row["truncated"] = serde_json::json!(end < text.len());
            }
            rows.push(row);
        }
        let payload = Value::Array(rows).to_string();
        if payload.len() > 32 * 1024 {
            return Err("Context exceeds 32 KiB. Remove an excerpt and retry.");
        }
        Ok(Some(payload))
    }

    pub(super) fn clear_sent(&mut self, id: &str) {
        self.drafts.remove(id);
        self.picker = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_hidden_secret_and_non_source_paths() {
        for path in [
            "../main.rs",
            "/outside.rs",
            ".git/config.json",
            "config/.env.local",
            "credentials.json",
            "keys/private.pem.rs",
            "secret/data.txt",
            "id_rsa.txt",
            "service-account.json",
            "image.png",
        ] {
            assert!(!allowed(Path::new(path)), "{path}");
        }
        assert!(allowed(Path::new("src/文.rs")));
    }

    #[test]
    fn detects_declarations_not_calls() {
        let pattern = declarations();
        assert_eq!(
            &pattern.captures(" pub(crate) async fn fetch() {").unwrap()[1],
            "fetch"
        );
        assert!(pattern.captures("fetch();").is_none());
    }

    #[test]
    fn context_is_scoped_and_fails_closed() {
        let mut state = State::default();
        state.drafts.insert(
            "manual".into(),
            Attachments {
                root: PathBuf::from("workspace"),
                items: vec![],
            },
        );
        assert_eq!(state.payload("automation", None, false), Ok(None));
        assert!(state.payload("manual", None, false).is_err());
        assert!(state.payload("manual", None, true).is_err());
        state.clear_sent("manual");
        assert_eq!(state.payload("manual", None, false), Ok(None));
    }
}

impl AgentsWindow {
    fn open_context(&mut self, symbols: bool, cx: &mut Context<Self>) {
        let Some(owner) = self.workbench.upgrade() else {
            return;
        };
        let w = owner.read(cx);
        if self.drafts.current() != w.agents.active_id() {
            return;
        }
        let id = self.drafts.current().unwrap_or_default().to_owned();
        let Some(root) = trusted_root(w, self.routes.untrusted_session(&id))
            .and_then(|p| p.canonicalize().ok())
        else {
            return;
        };
        self.context
            .drafts
            .retain(|key, _| *key == id || self.drafts.contains(key));
        self.model_picker = None;
        self.modes.dismiss();
        self.context.generation += 1;
        let generation = self.context.generation;
        self.context.picker = Some(Picker {
            id,
            root: root.clone(),
            symbols,
            query: String::new(),
            rows: None,
            selected: 0,
        });
        let task = cx
            .background_executor()
            .spawn(async move { scan(&root, symbols) });
        cx.spawn(async move |weak, cx| {
            let rows = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.context.generation == generation
                    && let Some(p) = &mut this.context.picker
                {
                    p.rows = Some(rows);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_context(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(p) = &self.context.picker else {
            return;
        };
        if p.id != self.drafts.current().unwrap_or_default() {
            return;
        }
        let Some(item) = p.matches().get(index).copied().cloned() else {
            return;
        };
        let draft = self
            .context
            .drafts
            .entry(p.id.clone())
            .or_insert_with(|| Attachments {
                root: p.root.clone(),
                items: Vec::new(),
            });
        if draft.root == p.root
            && draft.items.len() < MAX_CHIPS
            && !draft.items.iter().any(|c| c.item == item)
        {
            draft.items.push(Chip {
                item,
                include: false,
            });
        }
        self.context.picker = None;
        cx.notify();
    }

    pub(super) fn context_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &event.keystroke;
        let Some(owner) = self.workbench.upgrade() else {
            return false;
        };
        let w = owner.read(cx);
        let id = self.drafts.current().unwrap_or_default();
        if self.automations.open
            || self.routes.busy
            || self.drafts.current() != w.agents.active_id()
            || trusted_root(w, self.routes.untrusted_session(id)).is_none()
        {
            return false;
        }
        if self.context.picker.as_ref().is_none_or(|p| p.id != id) {
            if k.key_char.as_deref() != Some("@") || !self.at_context_boundary() {
                return false;
            }
            self.open_context(false, cx);
            return true;
        }
        let p = self.context.picker.as_mut().unwrap();
        match k.key.as_str() {
            "escape" => self.context.picker = None,
            "tab" => {
                let symbols = !p.symbols;
                self.open_context(symbols, cx);
            }
            "enter" => {
                let selected = p.selected;
                self.choose_context(selected, cx);
            }
            "up" => p.selected = p.selected.saturating_sub(1),
            "down" => p.selected = (p.selected + 1).min(p.matches().len().saturating_sub(1)),
            "backspace" if p.query.is_empty() => self.context.picker = None,
            "backspace" => {
                p.query.pop();
                p.selected = 0;
            }
            _ => {
                if let Some(text) = &k.key_char
                    && !k.modifiers.control
                    && !k.modifiers.platform
                    && !text.chars().any(char::is_control)
                    && p.query.len() < 100
                {
                    p.query.push_str(text);
                    p.selected = 0;
                }
            }
        }
        cx.notify();
        true
    }

    pub(super) fn context_bar(&self, w: &Workbench, c: AgentsColors, cx: &Context<Self>) -> Div {
        let id = w.agents.active_id().unwrap_or_default();
        let mut bar = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(c.description);
        let mut chips = div().flex().flex_wrap().gap(px(6.)).items_center();
        let trusted = trusted_root(w, self.routes.untrusted_session(id)).is_some();
        if trusted {
            chips = chips.child(
                div()
                    .id("agent-context-open")
                    .role(Role::Button)
                    .cursor_pointer()
                    .child("@ Context")
                    .on_click(cx.listener(|this, _, _, cx| this.open_context(false, cx))),
            );
        }
        if let Some(draft) = self.context.drafts.get(id) {
            for (i, chip) in draft.items.iter().enumerate() {
                let key = id.to_owned();
                let remove = key.clone();
                chips = chips.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .max_w_full()
                        .rounded(px(5.))
                        .px(px(6.))
                        .bg(c.hover)
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(chip.item.label()),
                        )
                        .child(
                            div()
                                .id(("agent-context-content", i))
                                .role(Role::Button)
                                .cursor_pointer()
                                .flex_none()
                                .text_color(c.foreground)
                                .child(if chip.include {
                                    "✓ Send 4 KiB"
                                } else {
                                    "+ Send 4 KiB"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(chip) = this
                                        .context
                                        .drafts
                                        .get_mut(&key)
                                        .and_then(|d| d.items.get_mut(i))
                                    {
                                        chip.include = !chip.include;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            div()
                                .id(("agent-context-remove", i))
                                .role(Role::Button)
                                .aria_label("Remove attachment")
                                .cursor_pointer()
                                .px(px(3.))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(d) = this.context.drafts.get_mut(&remove)
                                        && i < d.items.len()
                                    {
                                        d.items.remove(i);
                                        if d.items.is_empty() {
                                            this.context.drafts.remove(&remove);
                                        }
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
        }
        bar = bar.child(chips);
        if trusted && let Some(p) = self.context.picker.as_ref().filter(|p| p.id == id) {
            let matches = p.matches();
            let mode = if p.symbols { "Symbols" } else { "Files" };
            let toggle = !p.symbols;
            bar = bar.child(
                div()
                    .flex()
                    .justify_between()
                    .child(format!("{mode} · @{}", p.query))
                    .child(
                        div()
                            .id("agent-context-tab")
                            .role(Role::Button)
                            .cursor_pointer()
                            .child(if toggle {
                                "Tab: scan symbols"
                            } else {
                                "Tab: files"
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_context(toggle, cx)),
                            ),
                    ),
            );
            if self
                .context
                .drafts
                .get(id)
                .is_some_and(|d| d.items.len() >= MAX_CHIPS)
            {
                return bar.child("Remove an attachment first (maximum 5). Esc to close.");
            }
            if matches.is_empty() {
                return bar.child(if p.rows.is_none() {
                    "Scanning…"
                } else {
                    "No matches · Esc to close"
                });
            }
            let start = p.selected.saturating_sub(4);
            for (i, item) in matches.into_iter().enumerate().skip(start).take(5) {
                bar = bar.child(
                    div()
                        .id(("agent-context-result", i))
                        .role(Role::Button)
                        .cursor_pointer()
                        .px(px(6.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .when(i == p.selected, |d| {
                            d.bg(c.primary_bg).text_color(c.primary_fg)
                        })
                        .child(item.label())
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_context(i, cx))),
                );
            }
            bar = bar.child("Enter: attach reference only · Esc: cancel");
        }
        bar
    }
}
