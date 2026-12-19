//! Local discovery only. Nothing in this panel runs a command or submits a turn.
use super::*;
use std::{collections::BTreeSet, fs, io::Read, path::Path};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Skills,
    Plugins,
    Npm,
    Mcp,
}

pub(super) struct State {
    tab: Tab,
    root: Option<PathBuf>,
    skills: Vec<Skill>,
    scripts: Vec<String>,
    packages: Vec<String>,
    servers: BTreeSet<String>,
    local: Vec<String>,
    error: Option<&'static str>,
}

struct Skill {
    skill_md: PathBuf,
    name: String,
    source: String,
}

fn trusted_root(w: &Workbench) -> Option<PathBuf> {
    if !w.workspace_trust.is_trusted() {
        return None;
    }
    w.workspace()?
        .folders
        .first()?
        .local_path()
        .map(|p| p.to_owned())
}

// Reject symlinks at every level below the chosen root, including the file itself.
fn local_file(base: &Path, relative: &Path) -> Option<PathBuf> {
    let mut path = base.to_owned();
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return None;
        };
        path.push(name);
        if fs::symlink_metadata(&path).ok()?.is_symlink() {
            return None;
        }
    }
    path.is_file().then_some(path)
}

fn read_text(base: &Path, relative: &Path, limit: u64) -> Option<String> {
    read_file_limit(local_file(base, relative)?.as_path(), limit)
}

fn read_file_limit(path: &Path, limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

fn json(base: &Path, relative: &str) -> Option<Value> {
    serde_json::from_str(&read_text(base, Path::new(relative), 1024 * 1024)?).ok()
}

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 160
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@/._:+-".contains(&b))
}

fn names(data: &Value, key: &str) -> BTreeSet<String> {
    data.get(key)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|map| map.keys())
        .filter(|key| identifier(key))
        .take(512)
        .cloned()
        .collect()
}

fn discover_mcp(state: &mut State, base: &Path) {
    for path in [
        ".cursor/mcp.json",
        ".grok/mcp.json",
        ".vscode/mcp.json",
        ".mcp.json",
    ] {
        if let Some(config) = json(base, path) {
            for key in ["mcpServers", "servers"] {
                state.servers.extend(names(&config, key));
            }
        }
    }
}

pub(super) fn open(w: &Workbench) -> State {
    let root = trusted_root(w);
    let mut state = State {
        tab: Tab::Skills,
        root: root.clone(),
        skills: vec![],
        scripts: vec![],
        packages: vec![],
        servers: BTreeSet::new(),
        local: rscode_agent::mcp::servers_for(root.as_deref()),
        error: None,
    };
    let home = std::env::home_dir();
    state.skills = rscode_agent::skills::discover(home.as_deref(), state.root.as_deref())
        .into_iter()
        .map(|skill| Skill {
            skill_md: skill.skill_md,
            name: skill.name,
            source: skill.source,
        })
        .collect();
    if let Some(root) = state.root.clone() {
        discover_mcp(&mut state, &root);
        if let Some(manifest) = json(&root, "package.json") {
            state.scripts = names(&manifest, "scripts").into_iter().collect();
            state.packages = [
                "dependencies",
                "devDependencies",
                "optionalDependencies",
                "peerDependencies",
            ]
            .into_iter()
            .flat_map(|key| names(&manifest, key))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        }
    }
    state
}

#[derive(Clone, Copy)]
enum Action {
    Skill,
    Script,
    Package,
}

impl Action {
    fn prompt(self, state: &State, index: usize) -> Option<String> {
        match self {
            Self::Skill => {
                let skill = state.skills.get(index)?;
                let text = read_file_limit(&skill.skill_md, 32 * 1024)?;
                if text.trim().is_empty() || text.contains('\0') {
                    return None;
                }
                Some(format!(
                    "Skill reference ({}):\n{}\nEnd of skill reference.\n",
                    skill.name,
                    text.trim()
                ))
            }
            Self::Script => Some(format!(
                "Review the npm script '{}' in package.json and explain what it runs. Ask before executing it.",
                state.scripts.get(index)?
            )),
            Self::Package => Some(format!(
                "Review how this project uses the npm package '{}' and suggest improvements. Ask before changing dependencies.",
                state.packages.get(index)?
            )),
        }
    }
}

fn close(this: &mut AgentsWindow, window: &mut Window, cx: &mut Context<AgentsWindow>) {
    this.customize = None;
    window.focus(&this.focus, cx);
    cx.stop_propagation();
    cx.notify();
}

fn row(
    action: Action,
    index: usize,
    name: &str,
    detail: &str,
    c: AgentsColors,
    cx: &Context<AgentsWindow>,
) -> AnyElement {
    let (id, label) = match action {
        Action::Skill => ("customize-skill", "Insert skill"),
        Action::Script => ("customize-script", "Insert task"),
        Action::Package => ("customize-package", "Insert task"),
    };
    div()
        .id((id, index))
        .role(Role::Button)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(6.))
        .px(px(10.))
        .py(px(8.))
        .hover(move |s| s.bg(c.hover))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(name.to_owned()),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .text_color(c.description)
                        .child(detail.to_owned()),
                ),
        )
        .child(div().text_color(c.new_session_fg).child(label))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            let Some(state) = this.customize.as_mut() else {
                return;
            };
            let Some(owner) = this.workbench.upgrade() else {
                return;
            };
            if state.root != trusted_root(owner.read(cx)) {
                close(this, window, cx);
                return;
            }
            let Some(mut prompt) = action.prompt(state, index) else {
                state.error =
                    Some("Cannot insert skill. Choose a readable UTF-8 SKILL.md up to 32 KiB.");
                cx.notify();
                return;
            };
            let end = this.draft.len();
            if end > 0 {
                prompt.insert_str(0, "\n\n");
            }
            this.draft.insert(Some(end..end), &prompt);
            close(this, window, cx);
        }))
        .into_any_element()
}

pub(super) fn render(
    state: &State,
    w: &Workbench,
    c: AgentsColors,
    untrusted: bool,
    cx: &Context<AgentsWindow>,
) -> AnyElement {
    let mut tabs = div()
        .flex()
        .gap(px(4.))
        .p(px(4.))
        .bg(c.sidebar_bg)
        .rounded(px(8.));
    for (tab, label) in [
        (Tab::Skills, "Skills"),
        (Tab::Plugins, "Plugins"),
        (Tab::Npm, "npm"),
        (Tab::Mcp, "MCP"),
    ] {
        tabs = tabs.child(
            div()
                .id(("customize-tab", tab as usize))
                .role(Role::Button)
                .cursor_pointer()
                .flex_1()
                .flex()
                .justify_center()
                .py(px(5.))
                .rounded(px(6.))
                .child(label)
                .when(state.tab == tab, |b| {
                    b.bg(c.active_selection_bg)
                        .text_color(c.active_selection_fg)
                })
                .when(state.tab != tab, |b| b.hover(move |s| s.bg(c.hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(state) = &mut this.customize {
                        state.tab = tab;
                        state.error = None;
                        cx.notify();
                    }
                })),
        );
    }
    let note = |text: &'static str| {
        div()
            .px(px(10.))
            .py(px(8.))
            .text_color(c.description)
            .child(text)
    };
    let mut list = div()
        .id(("customize-list", state.tab as usize))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();
    if state.root != trusted_root(w) {
        list = list.child(note(
            "Workspace or trust changed. Reopen Customize to refresh.",
        ));
    } else {
        if state.root.is_none() {
            list = list.child(note("Open a trusted local folder to see project items."));
        }
        let plugin_skill = |skill: &Skill| skill.source.starts_with("Plugins");
        match state.tab {
            Tab::Skills => {
                list = list.child(note(
                    "Insert SKILL.md into your draft. Review its contents before sending.",
                ));
                let skills: Vec<_> = state
                    .skills
                    .iter()
                    .enumerate()
                    .filter(|(_, skill)| !plugin_skill(skill))
                    .collect();
                if skills.is_empty() {
                    list = list.child(note("No skills found."));
                }
                for (i, skill) in skills {
                    list = list.child(row(Action::Skill, i, &skill.name, &skill.source, c, cx));
                }
            }
            Tab::Plugins => {
                list = list.child(note(
                    "Managed plugin skills from Grok (~/.grok/managed-skills) and Cursor plugin cache. File-based only — no marketplace install from RSCode.",
                ));
                let plugins: Vec<_> = state
                    .skills
                    .iter()
                    .enumerate()
                    .filter(|(_, skill)| plugin_skill(skill))
                    .collect();
                if plugins.is_empty() {
                    list = list.child(note("No plugin skills found on disk."));
                }
                for (i, skill) in plugins {
                    list = list.child(row(Action::Skill, i, &skill.name, &skill.source, c, cx));
                }
            }
            Tab::Npm => {
                if state.root.is_some() && state.scripts.is_empty() && state.packages.is_empty() {
                    list = list.child(note(
                        "No scripts or packages found in the workspace package.json.",
                    ));
                }
                for (action, title, items) in [
                    (Action::Script, "Scripts", &state.scripts),
                    (Action::Package, "Packages", &state.packages),
                ] {
                    if items.is_empty() {
                        continue;
                    }
                    list = list.child(note(title));
                    for (i, name) in items.iter().enumerate() {
                        list = list.child(row(action, i, name, "package.json", c, cx));
                    }
                }
            }
            Tab::Mcp => {
                list = list.child(note(
                    "Browser automation uses fast-playwright MCP. Pick a default server for trusted Agent turns; navigations mirror to Simple Browser after successful calls. Approvals bypass connects and calls automatically.",
                ));
                let id = w.agents.active_id().unwrap_or_default();
                if !untrusted {
                    list = list.child(
                        div()
                            .id("mcp-enable-browser")
                            .role(Role::Button)
                            .cursor_pointer()
                            .p(px(10.))
                            .rounded(px(6.))
                            .hover(|d| d.bg(c.hover))
                            .child("Enable browser automation (write ~/.grok/mcp.json)")
                            .on_click(cx.listener({
                                let session_id = id.to_owned();
                                move |this, _, window, cx| {
                                match browser_prefs::enable_browser_automation() {
                                    Ok(path) => {
                                        let session = this
                                            .workbench
                                            .upgrade()
                                            .and_then(|owner| {
                                                owner.read(cx).agents.active_id().map(str::to_owned)
                                            })
                                            .unwrap_or_else(|| session_id.clone());
                                        let root = this
                                            .workbench
                                            .upgrade()
                                            .and_then(|owner| trusted_root(owner.read(cx)));
                                        if let (Some(root), Some(server)) = (
                                            root.clone(),
                                            root.as_deref().and_then(|r| {
                                                browser_prefs::pick_browser_server(
                                                    &rscode_agent::mcp::servers_for(Some(r)),
                                                )
                                            }),
                                        ) {
                                            this.next_mcp =
                                                Some((session.clone(), root, server.clone()));
                                            if let Some(owner) = this.workbench.upgrade() {
                                                owner.update(cx, |w, _| {
                                                    browser_prefs::set_default(w, Some(&server));
                                                });
                                            }
                                        }
                                        this.errors.insert(
                                            session,
                                            format!(
                                                "Wrote {}. Re-open Customize to refresh the server list.",
                                                path.display()
                                            ),
                                        );
                                    }
                                    Err(error) => {
                                        this.errors.insert(session_id.clone(), error);
                                    }
                                }
                                this.customize = None;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }
                            })),
                    );
                }
                if let Some(root) = &state.root
                    && !untrusted
                {
                    let default_name =
                        browser_prefs::read_default(w).unwrap_or_default();
                    let extras = browser_prefs::read_extra(w);
                    list = list.child(note(
                        "Default server connects first. Toggle additional servers for the same turn (up to four total).",
                    ));
                    for (index, server) in state.local.iter().enumerate() {
                        let selection = (id.to_owned(), root.clone(), server.clone());
                        let label = if default_name == *server {
                            format!("Default · {server}")
                        } else {
                            format!("Set default · {server}")
                        };
                        list = list.child(
                            div()
                                .id(("mcp-select", index))
                                .role(Role::Button)
                                .cursor_pointer()
                                .p(px(10.))
                                .rounded(px(6.))
                                .hover(move |d| d.bg(c.hover))
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.next_mcp = Some(selection.clone());
                                    if let Some(owner) = this.workbench.upgrade() {
                                        owner.update(cx, |w, _| {
                                            browser_prefs::set_default(w, Some(&selection.2));
                                        });
                                    }
                                    this.customize = None;
                                    window.focus(&this.focus, cx);
                                    cx.notify();
                                })),
                        );
                        if default_name != *server {
                            let enabled = extras.iter().any(|e| e == server);
                            let mark = if enabled { "☑" } else { "☐" };
                            let server_name = server.clone();
                            list = list.child(
                                div()
                                    .id(("mcp-extra", index))
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .p(px(10.))
                                    .pl(px(20.))
                                    .rounded(px(6.))
                                    .hover(move |d| d.bg(c.hover))
                                    .child(format!("{mark} Also connect · {server_name}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(owner) = this.workbench.upgrade() {
                                            owner.update(cx, |w, _| {
                                                let on = !browser_prefs::read_extra(w)
                                                    .iter()
                                                    .any(|e| e == &server_name);
                                                browser_prefs::toggle_extra(w, &server_name, on);
                                            });
                                        }
                                        this.customize = None;
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }
                if state.servers.is_empty() && state.local.is_empty() {
                    list = list.child(note("No configured MCP servers found."));
                }
                for name in state.servers.iter().filter(|name| {
                    !state.local.contains(name)
                        || state.root.is_none()
                        || untrusted
                }) {
                    list = list.child(
                        div()
                            .p(px(10.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name.clone()),
                    );
                }
            }
        }
    }
    let panel = div()
        .id("customize-panel")
        .w_full()
        .max_w(px(580.))
        .h(px(490.))
        .max_h(gpui::relative(0.9))
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(18.))
        .rounded(px(SURFACE_RADIUS))
        .bg(c.window_bg)
        .border_1()
        .border_color(c.border)
        .text_color(c.foreground)
        .text_size(px(13.))
        .line_height(px(20.))
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Customize"),
                )
                .child(
                    div()
                        .id("customize-close")
                        .role(Role::Button)
                        .cursor_pointer()
                        .rounded(px(5.))
                        .px(px(8.))
                        .py(px(4.))
                        .hover(move |b| b.bg(c.hover))
                        .child("Close · Esc")
                        .on_click(cx.listener(|this, _, window, cx| close(this, window, cx))),
                ),
        )
        .child(tabs)
        .child(list)
        .when_some(state.error, |panel, error| panel.child(note(error)));
    div()
        .id("customize-overlay")
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(12.))
        .bg(gpui::rgba(0x00000066))
        .on_click(cx.listener(|this, _, window, cx| close(this, window, cx)))
        .child(panel)
        .into_any_element()
}
