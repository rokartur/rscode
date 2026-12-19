use super::*;
mod split;
use std::{
    io::Read,
    path::{Component, Path},
    process::{Command, Stdio},
    time::Duration,
};

const FILE_LIMIT: usize = 500;
const BYTE_LIMIT: usize = 512 * 1024;

#[derive(Clone, PartialEq)]
struct File {
    path: String,
    group: &'static str,
    status: char,
}

#[derive(Default)]
pub(super) struct State {
    root: Option<PathBuf>,
    generation: usize,
    files: Vec<File>,
    selected: usize,
    limited: bool,
    message: &'static str,
    lines: Rc<Vec<String>>,
    split: bool,
    paired: std::cell::OnceCell<Rc<Vec<split::Row>>>,
    files_scroll: ScrollHandle,
    diff_scroll: UniformListScrollHandle,
    pub(super) review: Option<(std::sync::Arc<review::Preview>, usize)>,
}

impl State {
    pub(super) fn show_hunk(&mut self, review: std::sync::Arc<review::Preview>, index: usize) {
        *self = Self {
            split: self.split,
            generation: self.generation.wrapping_add(1),
            files: vec![File {
                path: review.path().into(),
                group: "Agent edit",
                status: 'M',
            }],
            lines: Rc::new(review.lines(index)),
            review: Some((review, index)),
            ..Default::default()
        };
    }

    pub(super) fn preview(&mut self, path: String, before: String, after: String) {
        *self = Self {
            split: self.split,
            generation: self.generation.wrapping_add(1),
            files: vec![File {
                path,
                group: "Proposal",
                status: 'M',
            }],
            lines: Rc::new(proposal(&before, &after)),
            ..Default::default()
        };
    }
}

// Preserve all unchanged lines and make final-newline changes visible too.
fn proposal(before: &str, after: &str) -> Vec<String> {
    let split = |s: &str| {
        s.split_inclusive('\n')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (old, new) = (split(before), split(after));
    let mut lines = Vec::new();
    let mut append = |prefix: char, slice: &[String]| {
        for line in slice {
            lines.push(format!(
                "{prefix}{}",
                line.trim_end_matches('\n').replace('\r', "\\r")
            ));
            if !line.ends_with('\n') {
                lines.push("\\ No newline at end of file".into());
            }
        }
    };
    // Avoid expensive character refinement on large proposals. The fallback
    // still shows the entire edit, rather than truncating approval content.
    if old.is_empty() || new.is_empty() || before.len() + after.len() > BYTE_LIMIT {
        append('-', &old);
        append('+', &new);
    } else {
        let result = diff::compute_diff(
            &old,
            &new,
            diff::DiffOptions {
                max_computation_time_ms: 50,
                ..Default::default()
            },
        );
        let mut cursor = 0;
        for change in result.changes {
            let (a, b) = (change.original, change.modified);
            append(' ', &old[cursor..a.start - 1]);
            append('-', &old[a.start - 1..a.end - 1]);
            append('+', &new[b.start - 1..b.end - 1]);
            cursor = a.end - 1;
        }
        append(' ', &old[cursor..]);
    }
    lines
}

type ReadResult<T> = Result<T, &'static str>;

// Drain only a bounded prefix, and never wait indefinitely on Git or its pipe.
fn git(root: &Path, args: &[&str], no_index: bool) -> ReadResult<Vec<u8>> {
    if !root.join(".git").exists() {
        return Err("Open a Git repository root to inspect changes.");
    }
    let mut cmd = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_EXTERNAL_DIFF",
    ] {
        cmd.env_remove(key);
    }
    let mut child = cmd
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--no-pager",
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Unable to start Git.")?;
    let pipe = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = pipe.take(BYTE_LIMIT as u64 + 1).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let output = rx.recv_timeout(Duration::from_secs(5));
    if let Ok(Ok(bytes)) = output {
        if bytes.len() > BYTE_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(bytes);
        }
        while std::time::Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) if status.success() || (no_index && status.code() == Some(1)) => {
                    return Ok(bytes);
                }
                Ok(Some(_)) => return Err("Git could not read changes. Try Refresh."),
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Git read timed out or failed.")
}

fn status(bytes: &[u8]) -> (Vec<File>, bool) {
    let mut files = Vec::new();
    let mut limited = bytes.len() > BYTE_LIMIT;
    for entry in bytes.split_inclusive(|&b| b == 0) {
        if entry.len() < 5 || entry.last() != Some(&0) {
            continue;
        }
        let Ok(path) = std::str::from_utf8(&entry[3..entry.len() - 1]) else {
            limited = true;
            continue;
        };
        if !Path::new(path)
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
        {
            continue;
        }
        let mut push = |group, status| {
            files.push(File {
                path: path.into(),
                group,
                status,
            })
        };
        if &entry[..2] == b"??" {
            push("Untracked", '?');
        } else {
            if entry[0] != b' ' {
                push("Staged", entry[0] as char);
            }
            if entry[1] != b' ' {
                push("Unstaged", entry[1] as char);
            }
        }
        if files.len() > FILE_LIMIT {
            files.truncate(FILE_LIMIT);
            limited = true;
            break;
        }
    }
    files.sort_by_key(|file| file.group);
    (files, limited)
}

fn patch(root: &Path, file: &File) -> ReadResult<Vec<String>> {
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--ignore-submodules=all",
    ];
    let untracked = file.group == "Untracked";
    if untracked {
        let path = root.join(&file.path);
        let base = root.canonicalize().map_err(|_| "Workspace unavailable.")?;
        if !path.symlink_metadata().is_ok_and(|m| m.is_file())
            || !path.canonicalize().is_ok_and(|p| p.starts_with(base))
        {
            return Err("Only local regular files can be previewed.");
        }
        args.extend(["--no-index", "--", "/dev/null"]);
    } else {
        if file.group == "Staged" {
            args.push("--cached");
        }
        args.push("--");
    }
    args.push(&file.path);
    let bytes = git(root, &args, untracked)?;
    let mut lines: Vec<_> = String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_owned)
        .collect();
    if bytes.len() > BYTE_LIMIT {
        lines.push("… Diff truncated at 512 KiB".into());
    }
    if lines.is_empty() {
        lines.push("No diff available. Try Refresh.".into());
    }
    Ok(lines)
}

impl AgentsWindow {
    pub(super) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let root = self
            .workbench
            .upgrade()
            .and_then(|w| interaction::trusted_root(w.read(cx)));
        let generation = self.changes.generation.wrapping_add(1);
        let previous = self.changes.files.get(self.changes.selected).cloned();
        self.changes = State {
            root: root.clone(),
            generation,
            split: self.changes.split,
            message: "Reading changes…",
            ..Default::default()
        };
        cx.notify();
        let Some(root) = root else { return };
        let task = cx.background_executor().spawn(async move {
            git(
                &root,
                &[
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--no-renames",
                    "--untracked-files=all",
                    "--ignore-submodules=all",
                    "--",
                    ".",
                ],
                false,
            )
            .map(|bytes| status(&bytes))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.changes.generation != generation
                    || this
                        .workbench
                        .upgrade()
                        .and_then(|w| interaction::trusted_root(w.read(cx)))
                        != this.changes.root
                {
                    return;
                }
                match result {
                    Ok((files, limited)) => {
                        let index = files
                            .iter()
                            .position(|f| Some(f) == previous.as_ref())
                            .unwrap_or(0);
                        this.changes.files = files;
                        this.changes.limited = limited;
                        this.changes.message = if limited {
                            "Some paths could not be displayed."
                        } else {
                            "Working tree clean."
                        };
                        this.select_change(index, cx);
                    }
                    Err(message) => this.changes.message = message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_change(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(root) = self
            .workbench
            .upgrade()
            .and_then(|w| interaction::trusted_root(w.read(cx)))
        else {
            return;
        };
        let state = &mut self.changes;
        if state.root.as_ref() != Some(&root) {
            return;
        }
        let Some(file) = state.files.get(index).cloned() else {
            return;
        };
        state.selected = index;
        state.files_scroll.scroll_to_item(index);
        state.diff_scroll = Default::default();
        state.message = "Reading diff…";
        state.lines = Rc::default();
        state.paired.take();
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { patch(&root, &file) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.changes.generation != generation
                    || this
                        .workbench
                        .upgrade()
                        .and_then(|w| interaction::trusted_root(w.read(cx)))
                        != this.changes.root
                {
                    return;
                }
                match result {
                    Ok(lines) => this.changes.lines = Rc::new(lines),
                    Err(message) => this.changes.message = message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_changes(
        &self,
        pane_width: f32,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &self.changes;
        let root = interaction::trusted_root(w);
        let visible =
            root.is_some() && (s.root == root || (s.root.is_none() && !s.files.is_empty()));
        let count = if visible { s.files.len() } else { 0 };
        let button = |name: &'static str| {
            div()
                .id(name)
                .role(Role::Button)
                .cursor_pointer()
                .px(px(7.))
                .py(px(4.))
                .rounded(px(4.))
                .hover(move |d| d.bg(c.hover))
                .child(name)
        };
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(4.))
            .p(px(6.))
            .border_b_1()
            .border_color(c.border);
        let title = if count == 0 {
            "Changes".into()
        } else {
            let file = &s.files[s.selected];
            format!(
                "{} · {} / {}{} · {}",
                file.group,
                s.selected + 1,
                count,
                if s.limited { " (partial)" } else { "" },
                file.path.escape_debug()
            )
        };
        bar = bar.child(div().flex_1().min_w_0().truncate().child(title));
        if visible
            && let Some((preview, index)) = &s.review
            && preview.count() > 0
        {
            let n = *index;
            bar = bar
                .flex_wrap()
                .child(format!("Hunk {} / {}", n + 1, preview.count()));
            if preview.count() > 1 {
                let p = preview.clone();
                bar = bar.child(button("Next hunk").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.changes.show_hunk(p.clone(), (n + 1) % p.count());
                        cx.notify();
                    },
                )));
            }
            for (label, keep) in [("Keep hunk", true), ("Reject hunk", false)] {
                let p = preview.clone();
                bar = bar.child(button(label).on_click(
                    cx.listener(move |this, _, _, cx| this.review_decision(&p, n, keep, cx)),
                ));
            }
        }
        if count > 1 {
            for (label, offset) in [("Previous", count - 1), ("Next", 1)] {
                let index = (s.selected + offset) % count;
                bar = bar
                    .child(button(label).on_click(
                        cx.listener(move |this, _, _, cx| this.select_change(index, cx)),
                    ));
            }
        }
        if visible && !s.lines.is_empty() {
            bar =
                bar.flex_wrap()
                    .child(button(if s.split { "Unified" } else { "Split" }).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.changes.split = !this.changes.split;
                            this.changes.diff_scroll = Default::default();
                            cx.notify();
                        }),
                    ));
        }
        bar = bar.child(
            button("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh_changes(cx))),
        );
        let mut body = div().flex().flex_1().min_h_0().min_w_0();
        // Keep Previous/Next available when the file list would crowd out code.
        if count > 0 && s.root.is_some() && pane_width >= if s.split { 940. } else { 600. } {
            let mut list = div()
                .id("changes-files")
                .w(px(210.))
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&s.files_scroll)
                .border_r_1()
                .border_color(c.border);
            for (i, file) in s.files.iter().enumerate() {
                let selected = i == s.selected;
                list = list.child(
                    div()
                        .id(("changes-file", i))
                        .role(Role::Button)
                        .cursor_pointer()
                        .p(px(6.))
                        .when(selected, |d| {
                            d.bg(c.active_selection_bg)
                                .text_color(c.active_selection_fg)
                        })
                        .when(!selected, |d| d.hover(move |d| d.bg(c.hover)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .child(format!("{} · {}", file.group, file.status)),
                        )
                        .child(div().truncate().child(file.path.escape_debug().to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| this.select_change(i, cx))),
                );
            }
            body = body.child(list);
        }
        if !visible || s.lines.is_empty() {
            let message = if root.is_none() {
                "Open a trusted local workspace to view changes."
            } else if !visible {
                "Refresh to load changes for this workspace."
            } else if s.message.is_empty() {
                "No content."
            } else {
                s.message
            };
            body = body.child(div().p(px(12.)).text_color(c.description).child(message));
        } else {
            let lines = Rc::clone(&s.lines);
            let paired = s.split.then(|| {
                s.paired
                    .get_or_init(|| Rc::new(split::rows(&lines, s.root.is_some())))
                    .clone()
            });
            let width = (lines
                .iter()
                .map(|line| line.len() + 3 * line.matches('\t').count())
                .max()
                .unwrap_or(0) as f32
                * 9.
                + 30.)
                * if s.split { 2. } else { 1. };
            let diff = uniform_list(
                (
                    if s.split {
                        "changes-split"
                    } else {
                        "changes-lines"
                    },
                    s.generation,
                ),
                paired.as_ref().map_or(lines.len(), |rows| rows.len()),
                move |range, _, _| {
                    range
                        .map(|i| {
                            let cell = |idx: Option<usize>| {
                                let line = idx.map_or("", |idx| lines[idx].as_str());
                                let color = match line.as_bytes().first() {
                                    Some(b'+') => gpui::rgb(0x48b879).into(),
                                    Some(b'-') => gpui::rgb(0xe26868).into(),
                                    Some(b'@') => c.description,
                                    _ => c.foreground,
                                };
                                div()
                                    .h(px(20.))
                                    .line_height(px(20.))
                                    .px(px(8.))
                                    .whitespace_nowrap()
                                    .text_color(color)
                                    .when(line.starts_with('+'), |d| d.bg(gpui::rgba(0x48b87918)))
                                    .when(line.starts_with('-'), |d| d.bg(gpui::rgba(0xe2686818)))
                                    .child(line.replace('\t', "    "))
                            };
                            if let Some(rows) = &paired {
                                let [left, right] = rows[i];
                                div()
                                    .flex()
                                    .w_full()
                                    .child(
                                        cell(left)
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .border_r_1()
                                            .border_color(c.border),
                                    )
                                    .child(cell(right).flex_1().min_w_0().overflow_hidden())
                            } else {
                                cell(Some(i))
                            }
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&s.diff_scroll)
            .size_full()
            .min_w(px(width));
            body = body.child(
                div()
                    .id(("changes-patch", s.generation))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .font_family("monospace")
                    .child(diff),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .text_color(c.foreground)
            .child(bar)
            .child(body)
            .into_any_element()
    }
}
