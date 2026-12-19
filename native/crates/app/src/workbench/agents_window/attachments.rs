//! Local draft attachments for the composer. Never part of the persisted transcript.
use super::*;
use base64::Engine as _;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

const MAX_ATTACHMENTS: usize = 5;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENCODED_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
enum Content {
    Text(String),
    Image { mime: &'static str, bytes: Vec<u8> },
}

#[derive(Clone)]
struct Attachment {
    name: String,
    content: Content,
}

impl Attachment {
    fn bytes(&self) -> usize {
        match &self.content {
            Content::Text(text) => text.len(),
            Content::Image { bytes, .. } => bytes.len(),
        }
    }
}

#[derive(Default)]
pub(super) struct Attachments {
    drafts: HashMap<String, Vec<Attachment>>,
}

impl Attachments {
    pub(super) fn has(&self, id: &str) -> bool {
        self.drafts.get(id).is_some_and(|items| !items.is_empty())
    }

    pub(super) fn clear(&mut self, id: &str) {
        self.drafts.remove(id);
    }

    fn entries(&self, id: &str) -> &[Attachment] {
        self.drafts.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    fn add(&mut self, id: &str, attachment: Attachment) -> Result<(), String> {
        let items = self.drafts.entry(id.to_owned()).or_default();
        if items.len() >= MAX_ATTACHMENTS {
            return Err(format!("Attach at most {MAX_ATTACHMENTS} files."));
        }
        let total: usize = items.iter().map(Attachment::bytes).sum::<usize>() + attachment.bytes();
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "Attachments exceed the {} MiB draft limit.",
                MAX_TOTAL_BYTES / (1024 * 1024)
            ));
        }
        items.push(attachment);
        Ok(())
    }

    fn remove(&mut self, id: &str, index: usize) -> bool {
        let Some(items) = self.drafts.get_mut(id) else {
            return false;
        };
        if index >= items.len() {
            return false;
        }
        items.remove(index);
        if items.is_empty() {
            self.drafts.remove(id);
        }
        true
    }

    pub(super) fn content(&self, id: &str, text: &str) -> Result<serde_json::Value, String> {
        let items = self.entries(id);
        let mut parts = Vec::with_capacity(items.len() + 1);
        parts.push(json!({"type": "text", "text": text}));
        let mut encoded = 0usize;
        for item in items {
            match &item.content {
                Content::Text(body) => {
                    parts.push(json!({
                        "type": "text",
                        "text": format!("File: {}\n\n{}", item.name, body),
                    }));
                }
                Content::Image { mime, bytes } => {
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    encoded = encoded.saturating_add(data.len());
                    if encoded > MAX_ENCODED_BYTES {
                        return Err("Attached images exceed the 16 MiB encoded request limit.".into());
                    }
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {"url": format!("data:{mime};base64,{data}")},
                    }));
                }
            }
        }
        Ok(serde_json::Value::Array(parts))
    }
}

fn safe_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 160
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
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

fn sensitive_text(text: &str) -> bool {
    static SENSITIVE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)(?:password|passwd|api[_-]?key|access[_-]?key|auth[_-]?token|client[_-]?secret|private[_-]?key|refresh[_-]?token|access[_-]?token|secret|token)["']?\s*[:=]\s*[^\s]|(?:sk-(?:proj-|live-)?|xox[baprs]-|glpat-)[a-z0-9_\-]{16,}"#,
        )
        .unwrap()
    });
    if SENSITIVE.is_match(text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    [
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
}

fn image_mime(extension: &str) -> Option<&'static str> {
    match extension {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn matches_magic(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/webp" => {
            bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
        }
        _ => false,
    }
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > limit {
        return Err(format!("file exceeds the {} KiB limit.", limit / 1024));
    }
    Ok(bytes)
}

fn load_path(path: &Path) -> Result<Attachment, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Cannot attach a file with an unsupported name.".to_owned())?
        .to_owned();
    if !safe_name(&name) {
        return Err(format!(
            "Cannot attach {name}: hidden, sensitive or unsupported file names are not allowed."
        ));
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|error| format!("Cannot attach {name}: {error}"))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "Cannot attach {name}: only regular files are supported."
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(format!(
                "Cannot attach {name}: linked files are not supported."
            ));
        }
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if let Some(mime) = image_mime(&extension) {
        if meta.len() > MAX_IMAGE_BYTES as u64 {
            return Err(format!(
                "Cannot attach {name}: image exceeds the {} MiB limit.",
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
        }
        let bytes = read_bounded(path, MAX_IMAGE_BYTES)
            .map_err(|error| format!("Cannot attach {name}: {error}"))?;
        if !matches_magic(mime, &bytes) {
            return Err(format!(
                "Cannot attach {name}: file contents do not match its image format."
            ));
        }
        Ok(Attachment {
            name,
            content: Content::Image { mime, bytes },
        })
    } else {
        if meta.len() > MAX_TEXT_BYTES as u64 {
            return Err(format!(
                "Cannot attach {name}: text file exceeds the {} KiB limit.",
                MAX_TEXT_BYTES / 1024
            ));
        }
        let bytes = read_bounded(path, MAX_TEXT_BYTES)
            .map_err(|error| format!("Cannot attach {name}: {error}"))?;
        let text = String::from_utf8(bytes).map_err(|_| {
            format!("Cannot attach {name}: only PNG, JPEG, WebP images and UTF-8 text files are supported.")
        })?;
        if text.contains('\0') {
            return Err(format!(
                "Cannot attach {name}: only UTF-8 text files are supported."
            ));
        }
        if sensitive_text(&text) {
            return Err(format!(
                "Cannot attach {name}: the file appears to contain credentials or secrets."
            ));
        }
        Ok(Attachment {
            name,
            content: Content::Text(text),
        })
    }
}

fn clipboard_image(image: gpui::Image) -> Result<Attachment, String> {
    let format = image.format();
    let (mime, extension) = match format {
        gpui::ImageFormat::Png => ("image/png", "png"),
        gpui::ImageFormat::Jpeg => ("image/jpeg", "jpg"),
        gpui::ImageFormat::Webp => ("image/webp", "webp"),
        _ => return Err("Only PNG, JPEG and WebP images can be attached.".into()),
    };
    let bytes = image.bytes().to_vec();
    if bytes.is_empty() {
        return Err("Cannot attach an empty image.".into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "Cannot attach pasted image: image exceeds the {} MiB limit.",
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    if !matches_magic(mime, &bytes) {
        return Err("Cannot attach pasted image: contents do not match its format.".into());
    }
    Ok(Attachment {
        name: format!("pasted-image.{extension}"),
        content: Content::Image { mime, bytes },
    })
}

impl AgentsWindow {
    fn accept_attachments(
        &mut self,
        key: String,
        results: Vec<Result<Attachment, String>>,
        cx: &mut Context<Self>,
    ) {
        let mut added = 0usize;
        let mut first_error = None;
        for result in results {
            match result {
                Ok(attachment) => match self.attachments.add(&key, attachment) {
                    Ok(()) => added += 1,
                    Err(message) => {
                        first_error.get_or_insert(message);
                    }
                },
                Err(message) => {
                    first_error.get_or_insert(message);
                }
            }
        }
        if let Some(message) = first_error {
            self.errors.insert(key, message);
        } else if added > 0 {
            self.errors.remove(&key);
        }
        cx.notify();
    }

    pub(super) fn pick_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let key = self.routes.active.clone();
        let picked = crate::file_dialog::show_open_dialog(
            crate::file_dialog::FileDialog {
                title: Some("Attach files".into()),
                files: true,
                multiple: true,
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |weak, cx| {
            let Ok(paths) = picked.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| load_path(&path))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.accept_attachments(key, loaded, cx);
            });
        })
        .detach();
    }

    pub(super) fn drop_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let key = self.routes.active.clone();
        let results = paths
            .iter()
            .take(MAX_ATTACHMENTS + 1)
            .map(|path| load_path(path))
            .collect();
        self.accept_attachments(key, results, cx);
    }

    pub(super) fn paste_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let _ = window;
        let mut files = crate::clipboard::read_resources(cx);
        #[cfg(target_os = "linux")]
        if files.is_empty() {
            for mime in ["text/uri-list", "x-special/gnome-copied-files"] {
                if let Some(bytes) = cx.read_clipboard_format(mime) {
                    files.extend(String::from_utf8_lossy(&bytes).lines()
                        .filter_map(|line| url::Url::parse(line.trim()).ok())
                        .filter(|uri| uri.scheme() == "file" && uri.host_str().is_none())
                        .filter_map(|uri| uri.to_file_path().ok()).take(MAX_ATTACHMENTS + 1));
                    if !files.is_empty() { break; }
                }
            }
        }
        if !files.is_empty() {
            let key = self.routes.active.clone();
            let results = files.iter().take(MAX_ATTACHMENTS + 1).map(|path| load_path(path)).collect();
            self.accept_attachments(key, results, cx);
            return true;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let mut images = Vec::new();
        let mut paths = Vec::new();
        let mut has_attachment = false;
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(image) => {
                    has_attachment = true;
                    images.push(image.clone());
                }
                gpui::ClipboardEntry::ExternalPaths(external) => {
                    has_attachment = true;
                    paths.extend(external.paths().iter().cloned());
                }
                gpui::ClipboardEntry::String(_) => {}
            }
        }
        if !has_attachment {
            return false;
        }
        let key = self.routes.active.clone();
        let mut results = Vec::with_capacity(images.len() + paths.len());
        for image in images {
            results.push(clipboard_image(image));
        }
        for path in paths {
            results.push(load_path(&path));
        }
        self.accept_attachments(key, results, cx);
        true
    }

    pub(super) fn attachment_chips(&self, c: AgentsColors, cx: &Context<Self>) -> AnyElement {
        let id = self.routes.active.clone();
        let items = self.attachments.entries(&id);
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.));
        for (index, attachment) in items.iter().enumerate() {
            let key = id.clone();
            let name = attachment.name.clone();
            let kind = match attachment.content {
                Content::Image { .. } => "image",
                Content::Text(_) => "text",
            };
            row = row.child(
                div()
                    .id(("agent-attachment-chip", index))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .max_w_full()
                    .rounded(px(5.))
                    .px(px(6.))
                    .py(px(2.))
                    .bg(c.hover)
                    .text_color(c.foreground)
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(c.description)
                            .child(kind),
                    )
                    .child(
                        div()
                            .id(("agent-attachment-remove", index))
                            .role(Role::Button)
                            .aria_label("Remove attachment")
                            .cursor_pointer()
                            .flex_none()
                            .rounded(px(3.))
                            .px(px(3.))
                            .text_color(c.foreground)
                            .hover(move |d| d.bg(c.hover))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.attachments.remove(&key, index) {
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        row.into_any_element()
    }
}
