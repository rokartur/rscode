//! The detached window cannot use Workbench's editor focus and platform input handler.
//! Keep its buffer, selection, undo history and viewport local to this window.
use super::*;
use crate::input_box::{InputBox, Motion};
use gpui::{MouseButton, canvas, fill, point};
use rscode_agent::{
    checkpoint::Checkpoint,
    tools::{MAX_FILE_BYTES, undo_edit},
};
use std::{cell::RefCell, fs, io::Read, path::Path};

const LINE: f32 = 20.;

#[derive(Default)]
pub(super) struct State {
    focus: Option<FocusHandle>,
    workspace: Option<PathBuf>,
    root: PathBuf,
    directory: PathBuf,
    entries: Vec<(PathBuf, bool)>,
    browser: bool,
    list: UniformListScrollHandle,
    document: Option<Document>,
    message: String,
    confirm_discard: bool,
}

struct Document {
    path: PathBuf,
    original: String,
    input: InputBox,
    crlf: bool,
    view: Rc<RefCell<Viewport>>,
}

#[derive(Default)]
struct Viewport {
    x: f32,
    y: f32,
    max_x: f32,
    max_y: f32,
    reveal: bool,
    selecting: bool,
    lines: Vec<(usize, gpui::ShapedLine)>,
    left: f32,
    top: f32,
}

impl State {
    pub(super) fn dirty(&self) -> bool {
        self.document.as_ref().is_some_and(|d| d.input.value != d.original)
    }

    fn matches(&self, w: &Workbench) -> bool {
        self.workspace.is_some() && self.workspace == interaction::trusted_root(w)
    }

    fn checked(&self, relative: &Path) -> Result<PathBuf, String> {
        let workspace = self.workspace.as_ref().ok_or("Open a trusted local folder first.")?;
        if workspace.canonicalize().map_err(|e| e.to_string())? != self.root {
            return Err("Workspace moved. Reopen Files.".into());
        }
        let path = self.root.join(relative);
        if !path.starts_with(&self.root) || path.canonicalize().map_err(|e| e.to_string())? != path {
            return Err("Only regular workspace paths are supported.".into());
        }
        Ok(path)
    }

    fn list(&mut self, directory: PathBuf) -> Result<(), String> {
        let path = self.checked(&directory)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let Ok(name) = entry.file_name().into_string() else { continue };
            if matches!(name.as_str(), ".git" | ".env") {
                continue;
            }
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() || kind.is_file() {
                entries.push((directory.join(name), kind.is_dir()));
            }
        }
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.entries = entries;
        self.directory = directory;
        self.list = UniformListScrollHandle::new();
        self.browser = true;
        Ok(())
    }

    fn load(&mut self, relative: PathBuf) -> Result<(), String> {
        if self.dirty() {
            return Err("Save or discard your edits before opening another file.".into());
        }
        let path = self.checked(&relative)?;
        let meta = path.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return Err("Choose a text file up to 1 MiB.".into());
        }
        let mut text = String::new();
        fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(MAX_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        if text.contains('\0') || text.len() as u64 > MAX_FILE_BYTES {
            return Err("Choose a UTF-8 text file up to 1 MiB.".into());
        }
        let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
        if crlf {
            text = text.replace("\r\n", "\n");
        }
        self.document = Some(Document {
            path: relative,
            input: InputBox::new(text.clone()),
            original: text,
            crlf,
            view: Default::default(),
        });
        self.browser = false;
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        if !self.dirty() {
            return Ok(());
        }
        let path = self.checked(&self.document.as_ref().unwrap().path)?;
        if path.metadata().map_err(|e| e.to_string())?.permissions().readonly() {
            return Err("File is read-only.".into());
        }
        let doc = self.document.as_mut().unwrap();
        let disk = |s: &str| if doc.crlf { s.replace('\n', "\r\n") } else { s.to_owned() };
        let output = disk(&doc.input.value);
        if output.len() as u64 > MAX_FILE_BYTES {
            return Err("File exceeds 1 MiB. Edits retained.".into());
        }
        // The agent's compare-and-restore primitive holds the same edit lock as agent
        // writes. Restore the edited text only if disk still equals the opening snapshot.
        let replacement = Checkpoint::new(doc.path.to_string_lossy().into_owned(), Some(output), disk(&doc.original))?;
        undo_edit(&self.root, &replacement).map_err(|e| format!("Not saved: {e}. Edits retained."))?;
        doc.original.clone_from(&doc.input.value);
        Ok(())
    }
}

impl AgentsWindow {
    pub(super) fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.workbench.upgrade() else { return };
        let workspace = interaction::trusted_root(owner.read(cx));
        let f = &mut self.files;
        window.focus(f.focus.get_or_insert_with(|| cx.focus_handle()), cx);
        if f.workspace != workspace && !f.dirty() {
            *f = State {
                focus: f.focus.take(),
                workspace,
                ..Default::default()
            };
        }
        if !f.matches(owner.read(cx)) {
            f.message = "Open the original trusted folder to edit or save.".into();
        } else if let Some(workspace) = &f.workspace {
            if f.root.as_os_str().is_empty() {
                f.root = workspace.canonicalize().unwrap_or_default();
            }
            if f.document.is_none() || f.browser {
                f.message = f.list(f.directory.clone()).err().unwrap_or_default();
            }
        }
        cx.notify();
    }

    fn file_action(&mut self, cx: &mut Context<Self>, action: impl FnOnce(&mut State) -> Result<(), String>) {
        let f = &mut self.files;
        f.confirm_discard = false;
        f.message = if self.workbench.upgrade().is_some_and(|w| f.matches(w.read(cx))) {
            action(f).err().unwrap_or_default()
        } else {
            "Workspace or trust changed. Reopen Files.".into()
        };
        cx.notify();
    }

    fn file_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let k = &event.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let shift = k.modifiers.shift;
        if k.key == "escape" {
            if self.files.browser && self.files.document.is_some() {
                self.files.browser = false;
            } else {
                window.focus(&self.focus, cx);
            }
            cx.notify();
            return;
        }
        if ctrl && k.key == "s" {
            return self.file_action(cx, State::save);
        }
        if !self.workbench.upgrade().is_some_and(|w| self.files.matches(w.read(cx))) || self.files.browser {
            return;
        }
        let Some(doc) = &mut self.files.document else { return };
        let input = &mut doc.input;
        let left = if ctrl { Motion::WordLeft } else { Motion::Left };
        let right = if ctrl { Motion::WordRight } else { Motion::Right };
        match k.key.as_str() {
            "a" if ctrl => input.select_all(),
            "z" if ctrl => input.undo(shift),
            "y" if ctrl => input.undo(true),
            "c" | "x" if ctrl => {
                let text = input.selected_text();
                if text.is_empty() {
                    return;
                }
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                if k.key == "x" {
                    input.delete(Motion::Right);
                }
            }
            "v" if ctrl => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    if text.contains('\0') || text.len() as u64 > MAX_FILE_BYTES {
                        self.files.message = "Paste requires UTF-8 text up to 1 MiB.".into();
                        return cx.notify();
                    }
                    input.insert(None, &text.replace("\r\n", "\n"));
                }
            }
            "left" => input.move_caret(left, shift),
            "right" => input.move_caret(right, shift),
            "home" => input.move_caret(if ctrl { Motion::ValueStart } else { Motion::Home }, shift),
            "end" => input.move_caret(if ctrl { Motion::ValueEnd } else { Motion::End }, shift),
            "up" | "down" | "pageup" | "pagedown" => {
                let rows = if k.key.starts_with("page") { 20 } else { 1 };
                let starts = line_starts(&input.value);
                let (anchor, caret) = input.selection;
                let row = starts.partition_point(|&n| n <= caret) - 1;
                let target = if k.key.ends_with("up") {
                    row.saturating_sub(rows)
                } else {
                    (row + rows).min(starts.len() - 1)
                };
                let end = starts.get(target + 1).map_or_else(|| input.len(), |n| n - 1);
                let pos = (starts[target] + caret - starts[row]).min(end);
                input.select(if shift { anchor } else { pos }, pos);
            }
            "backspace" => input.delete(left),
            "delete" => input.delete(right),
            "enter" => input.insert(None, "\n"),
            "tab" => input.insert(None, "\t"),
            "space" if !ctrl => input.insert(None, " "),
            _ if !ctrl => {
                if let Some(text) = k.key_char.as_deref().filter(|s| !s.is_empty() && !s.chars().any(char::is_control)) {
                    input.insert(None, text);
                } else {
                    return;
                }
            }
            _ => return,
        }
        doc.view.borrow_mut().reveal = true;
        self.files.confirm_discard = false;
        self.files.message.clear();
        cx.notify();
    }

    pub(super) fn render_files(&self, w: &Workbench, c: AgentsColors, cx: &Context<Self>) -> AnyElement {
        let f = &self.files;
        let valid = f.matches(w);
        let mut panel = div()
            .id("agent-files")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.window_bg)
            .text_color(c.foreground)
            .text_size(px(12.));
        if let Some(focus) = f.focus.clone() {
            panel = panel.track_focus(&focus).on_key_down(cx.listener(Self::file_key)).on_mouse_down(
                MouseButton::Left,
                move |_, window, cx| {
                    window.focus(&focus, cx);
                    cx.stop_propagation();
                },
            );
        }
        let button = move |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .cursor_pointer()
                .flex_none()
                .px(px(7.))
                .py(px(4.))
                .rounded(px(4.))
                .hover(move |d| d.bg(c.hover))
                .child(label)
        };
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .flex_none()
            .bg(c.sidebar_bg)
            .border_b_1()
            .border_color(c.border)
            .p(px(4.))
            .child(
                button(
                    "file-browse",
                    if f.browser && f.document.is_some() {
                        "Back to editor"
                    } else {
                        "Files"
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.files.browser && this.files.document.is_some() {
                        this.files.browser = false;
                        cx.notify();
                    } else {
                        this.files.browser = true;
                        this.open_files(window, cx);
                    }
                })),
            );
        if valid && f.browser {
            if let Some(parent) = f.directory.parent().map(Path::to_owned) {
                bar = bar.child(
                    button("file-up", "Up").on_click(cx.listener(move |this, _, _, cx| this.file_action(cx, |f| f.list(parent.clone())))),
                );
            }
            bar = bar.child(button("file-refresh", "Refresh").on_click(cx.listener(|this, _, window, cx| this.open_files(window, cx))));
        }
        if f.dirty() {
            if valid {
                bar = bar.child(
                    button("file-save", "Save")
                        .bg(c.primary_bg)
                        .text_color(c.primary_fg)
                        .on_click(cx.listener(|this, _, _, cx| this.file_action(cx, State::save))),
                );
            }
            bar = bar.child(
                button("file-discard", if f.confirm_discard { "Confirm discard" } else { "Discard" }).on_click(cx.listener(
                    |this, _, window, cx| {
                        if this.files.confirm_discard {
                            this.files.document = None;
                            this.files.confirm_discard = false;
                            this.open_files(window, cx);
                        } else {
                            this.files.confirm_discard = true;
                            cx.notify();
                        }
                    },
                )),
            );
        }
        panel = panel.child(bar);
        if !valid {
            return panel
                .child(div().p(px(12.)).child(if f.dirty() {
                    "Unsaved changes retained. Restore the original trusted workspace to save, or discard."
                } else {
                    "Open a trusted local workspace, then choose Files."
                }))
                .into_any_element();
        }
        if !f.message.is_empty() {
            panel = panel.child(div().p(px(8.)).child(f.message.clone()));
        }
        if f.browser {
            let title = if f.directory.as_os_str().is_empty() {
                f.root.file_name().unwrap_or_default().to_string_lossy().into_owned()
            } else {
                f.directory.display().to_string()
            };
            panel = panel.child(div().p(px(8.)).text_color(c.description).child(title));
            if f.entries.is_empty() {
                panel = panel.child(div().p(px(8.)).child("No files here."));
            } else {
                let entity = cx.weak_entity();
                panel = panel.child(
                    uniform_list("agent-file-list", f.entries.len(), move |range: std::ops::Range<usize>, _, cx| {
                        let Some(owner) = entity.upgrade() else { return Vec::new() };
                        let state = &owner.read(cx).files;
                        range
                            .filter_map(|index| {
                                let (path, folder) = state.entries.get(index)?.clone();
                                let label = format!("{}{}", if folder { "▸ " } else { "    " }, path.file_name()?.to_string_lossy());
                                let weak = entity.clone();
                                Some(
                                    div()
                                        .id(("file-entry", index))
                                        .h(px(25.))
                                        .line_height(px(25.))
                                        .px(px(10.))
                                        .cursor_pointer()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .hover(move |d| d.bg(c.hover))
                                        .child(label)
                                        .on_click(move |_, _, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.file_action(cx, |f| if folder { f.list(path.clone()) } else { f.load(path.clone()) })
                                            });
                                        }),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .track_scroll(&f.list)
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                );
            }
        } else if let (Some(doc), Some(focus)) = (&f.document, &f.focus) {
            panel = panel
                .child(div().p(px(7.)).text_color(c.description).child(format!(
                    "{}{}",
                    if f.dirty() { "● " } else { "" },
                    doc.path.display()
                )))
                .child(editor(doc, focus.clone(), c, cx));
        }
        panel.into_any_element()
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.chars().enumerate().filter_map(|(i, ch)| (ch == '\n').then_some(i + 1)))
        .collect()
}

impl Document {
    fn hit(&mut self, position: gpui::Point<gpui::Pixels>, extend: bool) {
        let view = self.view.borrow();
        let row = ((f32::from(position.y) - view.top) / LINE).floor() as usize;
        let Some((start, line)) = view.lines.get(row.min(view.lines.len().saturating_sub(1))) else {
            return;
        };
        let byte = line.closest_index_for_x(position.x - px(view.left));
        let pos = start + line.text[..byte.min(line.text.len())].chars().count();
        self.input.select(if extend { self.input.selection.0 } else { pos }, pos);
    }
}

fn editor(doc: &Document, focus: FocusHandle, c: AgentsColors, cx: &Context<AgentsWindow>) -> AnyElement {
    let view = doc.view.clone();
    let text = doc.input.value.clone();
    let selection = doc.input.selected_range();
    let caret = doc.input.selection.1;
    let release = |this: &mut AgentsWindow, _: &gpui::MouseUpEvent, _: &mut Window, _: &mut Context<AgentsWindow>| {
        if let Some(doc) = &this.files.document {
            doc.view.borrow_mut().selecting = false;
        }
    };
    div()
        .id("agent-file-text")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .cursor_text()
        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
            if let Some(doc) = &this.files.document {
                let delta = event.delta.pixel_delta(px(LINE));
                let mut v = doc.view.borrow_mut();
                v.y = (v.y - f32::from(delta.y)).clamp(0., v.max_y);
                v.x = (v.x - f32::from(delta.x)).clamp(0., v.max_x);
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if let Some(doc) = &mut this.files.document {
                    doc.hit(event.position, event.modifiers.shift);
                    doc.view.borrow_mut().selecting = true;
                    if event.click_count == 2 {
                        doc.input.select_word_at(doc.input.selection.1);
                    }
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            if let Some(doc) = &mut this.files.document {
                if doc.view.borrow().selecting {
                    doc.hit(event.position, true);
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(release))
        .on_mouse_up_out(MouseButton::Left, cx.listener(release))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let mut v = view.borrow_mut();
                    let starts = line_starts(&text);
                    let row = starts.partition_point(|&n| n <= caret) - 1;
                    let height = f32::from(bounds.size.height);
                    let width = (f32::from(bounds.size.width) - 16.).max(1.);
                    v.max_y = (starts.len() as f32 * LINE - height).max(0.);
                    if v.reveal {
                        v.y = v.y.max((row + 1) as f32 * LINE - height).min(row as f32 * LINE);
                    }
                    v.y = v.y.min(v.max_y);
                    let first = (v.y / LINE) as usize;
                    v.top = f32::from(bounds.origin.y) + first as f32 * LINE - v.y;
                    v.lines.clear();
                    let mut max_width = 0_f32;
                    for (i, s) in text.split('\n').enumerate().skip(first).take((height / LINE).ceil() as usize + 1) {
                        let run = gpui::TextRun {
                            len: s.len(),
                            font: gpui::font("monospace"),
                            color: c.foreground.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = window.text_system().shape_line(s.to_owned().into(), px(13.), &[run], None);
                        max_width = max_width.max(f32::from(line.width));
                        if v.reveal && i == row {
                            let x = f32::from(line.x_for_index(byte_at(s, caret - starts[i])));
                            v.x = v.x.max(x - width).min(x);
                        }
                        v.lines.push((starts[i], line));
                    }
                    v.max_x = (max_width - width).max(0.);
                    v.x = v.x.min(v.max_x);
                    v.reveal = false;
                    v.left = f32::from(bounds.origin.x) + 8. - v.x;
                    for (i, (start, line)) in v.lines.iter().enumerate() {
                        let origin = point(px(v.left), px(v.top + i as f32 * LINE));
                        let x = |pos: usize| origin.x + line.x_for_index(byte_at(&line.text, pos.saturating_sub(*start)));
                        if !selection.is_empty()
                            && selection.end > *start
                            && selection.start < starts.get(first + i + 1).copied().unwrap_or(usize::MAX)
                        {
                            let from = x(selection.start);
                            window.paint_quad(fill(
                                Bounds::new(point(from, origin.y), size((x(selection.end) - from).max(px(2.)), px(LINE))),
                                c.active_selection_bg,
                            ));
                        }
                        let _ = line.paint(origin, px(LINE), gpui::TextAlign::Left, None, window, cx);
                        if row == first + i && focus.is_focused(window) {
                            window.paint_quad(fill(Bounds::new(point(x(caret), origin.y), size(px(1.), px(LINE))), c.foreground));
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn byte_at(text: &str, pos: usize) -> usize {
    text.char_indices().nth(pos).map_or(text.len(), |(byte, _)| byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_survive_conflicts_and_cannot_be_replaced_by_open() {
        let root = std::env::temp_dir().join(format!(
            "agent-files-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.join("example.txt");
        fs::write(&file, "one\r\n").unwrap();
        let mut state = State {
            workspace: Some(root.clone()),
            root: root.canonicalize().unwrap(),
            ..Default::default()
        };
        state.load("example.txt".into()).unwrap();
        state.document.as_mut().unwrap().input.insert(None, "two\n");
        assert!(state.dirty());
        assert!(state.load("example.txt".into()).is_err());
        fs::write(&file, "external").unwrap();
        assert!(state.save().is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "external");
        assert!(state.dirty());
        fs::write(&file, "one\r\n").unwrap();
        state.save().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two\r\none\r\n");
        assert!(!state.dirty());
        fs::remove_dir_all(root).unwrap();
    }
}
