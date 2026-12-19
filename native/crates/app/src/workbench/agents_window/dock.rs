//! Standalone workspace switcher and native tools split. Each project keeps its own owner.
use super::*;
use crate::{file_dialog, recently_opened};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Files,
    Changes,
    Terminal,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) active: Option<Pane>,
    pub(super) projects: Option<Vec<PathBuf>>,
    error: Option<String>,
    expanded: bool,
    pub(super) confirm_close: bool,
}

impl State {
    pub(super) fn chat_width(&self, width: f32) -> f32 {
        if self.active.is_none() {
            width
        } else if self.expanded || width < 740. {
            0.
        } else {
            (width * 0.5).min(700.)
        }
    }
}

impl AgentsWindow {
    pub(super) fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.files.dirty() {
            return true;
        }
        self.dock.confirm_close = true;
        window.focus(&self.focus, cx);
        cx.notify();
        false
    }

    pub(super) fn close_dialog(&self, c: AgentsColors, cx: &Context<Self>) -> AnyElement {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000066))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .rounded(px(10.))
                    .p(px(18.))
                    .border_1()
                    .border_color(c.stroke())
                    .bg(c.window_bg)
                    .child("Discard unsaved editor changes?")
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .child(
                                div()
                                    .id("cancel-close")
                                    .cursor_pointer()
                                    .child("Return to editor")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dock.confirm_close = false;
                                        this.dock.active = Some(Pane::Files);
                                        this.open_files(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("discard-close")
                                    .cursor_pointer()
                                    .child("Discard and close")
                                    .on_click(|_, window, _| window.remove_window()),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn toggle_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.dock.projects.take().is_none() {
            let Some(owner) = self.workbench.upgrade() else {
                return;
            };
            let w = owner.read(cx);
            let mut paths = Vec::new();
            if let Some(ws) = w.workspace() {
                paths.extend(
                    ws.folders
                        .iter()
                        .filter_map(|folder| folder.local_path().map(PathBuf::from)),
                );
            }
            let recent = recently_opened::load(&mut w.shared_storage.lock().unwrap());
            for path in recent
                .workspaces
                .iter()
                .filter_map(recently_opened::path)
                .take(20)
            {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
            self.dock.projects = Some(paths);
            self.dock.error = None;
        }
        cx.notify();
    }

    fn open_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.is_dir()
            && !(path.is_file() && path.extension().is_some_and(|ext| ext == "code-workspace"))
        {
            self.dock.error = Some(format!("Project unavailable: {}", path.display()));
            cx.notify();
            return;
        }
        self.dock.projects = None;
        cx.notify();
        let agent = cx.weak_entity();
        cx.defer(move |cx| {
            // GPUI cannot re-enter the current window from a click listener.
            for handle in cx
                .windows()
                .into_iter()
                .filter_map(|h| h.downcast::<AgentsWindow>())
            {
                let matches = handle
                    .read(cx)
                    .ok()
                    .and_then(|a| a.workspace_owner.as_ref())
                    .and_then(|w| w.read(cx).workspace())
                    .is_some_and(|ws| {
                        if let Some(file) = &ws.file {
                            file == &path
                        } else {
                            ws.folders.first().and_then(|f| f.local_path()) == Some(path.as_path())
                        }
                    });
                if matches {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    return;
                }
            }
            let workspace = if path.is_dir() {
                config::workspace::Workspace::folder(path)
            } else {
                config::workspace::Workspace::from_file(path)
            };
            let request = crate::WindowRequest {
                workspace: Some(workspace),
                ..Default::default()
            };
            if let Err(err) = crate::open_startup_window(request, true, cx) {
                let _ = agent.update(cx, |this, cx| {
                    this.dock.projects = Some(Vec::new());
                    this.dock.error = Some(format!("Could not open project: {err}"));
                    cx.notify();
                });
            }
        });
    }

    pub(super) fn project_menu(&self, c: AgentsColors, cx: &Context<Self>) -> AnyElement {
        let row = || {
            div()
                .flex()
                .items_center()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(5.))
                .cursor_pointer()
                .overflow_hidden()
                .whitespace_nowrap()
        };
        let mut list = div()
            .id("project-paths")
            .flex()
            .flex_col()
            .max_h(px(196.))
            .overflow_y_scroll();
        for (i, path) in self.dock.projects.iter().flatten().enumerate() {
            let path = path.clone();
            list = list.child(
                row()
                    .id(("project", i))
                    .flex_none()
                    .hover(move |d| d.bg(c.hover))
                    .child(path.display().to_string())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_project(path.clone(), cx)),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("dismiss-projects")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dock.projects = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(34.))
                    .left(px(8.))
                    .right(px(8.))
                    .max_w(px(440.))
                    .p(px(6.))
                    .rounded(px(10.))
                    .shadow_lg()
                    .border_1()
                    .border_color(c.stroke())
                    .bg(c.window_bg)
                    .occlude()
                    .child(
                        row()
                            .id("browse-project")
                            .hover(move |d| d.bg(c.hover))
                            .child("Open folder in Agents…")
                            .on_click(cx.listener(|_, _, _, cx| {
                                let picked = file_dialog::show_open_dialog(
                                    file_dialog::FileDialog {
                                        folders: true,
                                        title: Some("Open folder in Agents".into()),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                                cx.spawn(async move |this, cx| {
                                    if let Ok(paths) = picked.await
                                        && let Some(path) = paths.into_iter().next()
                                    {
                                        let _ =
                                            this.update(cx, |this, cx| this.open_project(path, cx));
                                    }
                                })
                                .detach();
                            })),
                    )
                    .when_some(self.dock.error.clone(), |d, error| d.child(error))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(4.))
                            .text_size(px(11.))
                            .text_color(c.description)
                            .child("Workspace folders & recent projects"),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    pub(super) fn toggle_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.dock.active == Some(pane) {
            self.dock.active = None;
            self.dock.expanded = false;
        } else {
            self.dock.active = Some(pane);
            match pane {
                Pane::Files => self.open_files(window, cx),
                Pane::Terminal => self.open_shell(window, cx),
                Pane::Changes => self.refresh_changes(cx),
            }
        }
        cx.notify();
    }

    pub(super) fn workspace_split(
        &self,
        chat: AnyElement,
        width: f32,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(active) = self.dock.active else {
            return chat;
        };
        let chat_width = self.dock.chat_width(width);
        let body = match active {
            Pane::Files => self.render_files(w, c, cx),
            Pane::Changes => self.render_changes(width - chat_width, w, c, cx),
            Pane::Terminal => self.render_shell(w, c, cx),
        };
        let mut tabs = div()
            .flex()
            .items_center()
            .flex_none()
            .h(px(33.))
            .px(px(6.))
            .gap(px(4.))
            .border_b_1()
            .border_color(c.stroke());
        for (pane, name) in [
            (Pane::Files, "Editor"),
            (Pane::Changes, "Changes"),
            (Pane::Terminal, "Terminal"),
        ] {
            tabs = tabs.child(
                div()
                    .id(name)
                    .role(Role::Button)
                    .aria_label(name)
                    .cursor_pointer()
                    .rounded(px(5.))
                    .px(px(7.))
                    .py(px(3.))
                    .text_size(px(12.))
                    .text_color(c.description)
                    .when(pane == active, |d| d.bg(c.hover).text_color(c.foreground))
                    .hover(move |d| d.bg(c.hover))
                    .child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if pane != active {
                            this.toggle_pane(pane, window, cx);
                        }
                    })),
            );
        }
        tabs =
            tabs.child(div().flex_1())
                .when(width >= 740., |d| {
                    d.child(
                        div()
                            .id("expand-pane")
                            .cursor_pointer()
                            .child(w.icon(
                                if self.dock.expanded {
                                    "screen-normal"
                                } else {
                                    "screen-full"
                                },
                                16.,
                                16.,
                                c.description,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dock.expanded = !this.dock.expanded;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    div()
                        .id("close-pane")
                        .cursor_pointer()
                        .p(px(4.))
                        .child(w.icon("close", 16., 16., c.foreground))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_pane(active, window, cx)
                        })),
                );
        div()
            .size_full()
            .flex()
            .when(chat_width > 0., |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(chat_width))
                        .h_full()
                        .overflow_hidden()
                        .child(chat),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pb(px(6.))
                    .pr(px(6.))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .rounded(px(SURFACE_RADIUS))
                            .border_1()
                            .border_color(c.stroke())
                            .bg(c.window_bg)
                            .overflow_hidden()
                            .child(tabs)
                            .child(div().flex_1().min_h_0().overflow_hidden().child(body)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_never_squeezes_the_composer() {
        let mut state = State::default();
        assert_eq!(state.chat_width(600.), 600.);
        state.active = Some(Pane::Files);
        assert_eq!(state.chat_width(739.), 0.);
        assert_eq!(state.chat_width(740.), 370.);
        assert_eq!(state.chat_width(1920.), 700.);
        state.expanded = true;
        assert_eq!(state.chat_width(1920.), 0.);
    }
}
