use super::*;
use gpui::AnimationExt;

const PIN_PREFIX: &str = "agents.rail.pin.";
const RECENT_CAP: usize = 12;
const RAIL_ROW_HEIGHT: f32 = 29.;

fn set_pinned(this: &mut AgentsWindow, id: &str, pinned: bool, cx: &mut Context<AgentsWindow>) {
    let _ = this.workbench.update(cx, |w, cx| {
        if !w.agents.sessions.iter().any(|s| s.id == id && !s.archived) {
            return;
        }
        let key = format!("{PIN_PREFIX}{id}");
        let mut storage = w.workspace_storage.lock().unwrap();
        if pinned {
            storage.set(&key, "true".into());
        } else {
            storage.delete(&key);
        }
        drop(storage);
        cx.notify();
    });
    if pinned {
        this.rail.pinned_closed = false;
    }
    cx.notify();
}

fn rail_display_order(w: &Workbench) -> Vec<String> {
    let storage = w.workspace_storage.lock().unwrap();
    let mut running = Vec::new();
    let mut pinned = Vec::new();
    let mut recent = Vec::new();
    for entry in &w.agents.sessions {
        if entry.archived {
            continue;
        }
        let pin = storage.get(&format!("{PIN_PREFIX}{}", entry.id)) == Some("true");
        let is_running = w.agents.running.get(&entry.id).and_then(|weak| weak.upgrade()).is_some();
        if is_running {
            running.push(entry.id.clone());
        } else if pin {
            pinned.push(entry.id.clone());
        } else {
            recent.push(entry.id.clone());
        }
    }
    drop(storage);
    running.into_iter().chain(pinned).chain(recent).collect()
}

fn archive_all_below(this: &mut AgentsWindow, anchor: &str, cx: &mut Context<AgentsWindow>) {
    let anchor = anchor.to_owned();
    let result = this.workbench.update(cx, |w, cx| -> Result<(), String> {
        let order = rail_display_order(w);
        let agents = &mut w.agents;
        let Some(position) = order.iter().position(|id| id == &anchor) else {
            return Ok(());
        };
        let storage = w.workspace_storage.lock().unwrap();
        let targets: Vec<String> = order
            .into_iter()
            .skip(position + 1)
            .filter(|id| {
                let pin = storage.get(&format!("{PIN_PREFIX}{id}")) == Some("true");
                let is_running = agents.running.get(id).and_then(|weak| weak.upgrade()).is_some();
                !pin && !is_running
            })
            .collect();
        drop(storage);
        let mut first_error = None;
        for id in targets {
            if let Some(root) = &agents.root {
                if let Err(error) = rscode_agent::archive::set(root, id.as_str(), true) {
                    first_error.get_or_insert(error.to_string());
                    continue;
                }
            }
            if let Some(entry) = agents.sessions.iter_mut().find(|entry| entry.id == id) {
                entry.archived = true;
            }
        }
        let active_archived = agents
            .active_id()
            .and_then(|active| agents.sessions.iter().find(|entry| entry.id == active))
            .map(|entry| entry.archived)
            .unwrap_or(false);
        if active_archived {
            agents.active = agents
                .sessions
                .iter()
                .find(|entry| !entry.archived)
                .map(|entry| entry.id.clone());
            if let Some(active) = agents.active.clone() {
                let _ = agents.ensure_body(&active);
            }
            agents.drop_idle_bodies();
        }
        cx.notify();
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    });
    this.rail.error = result.ok().and_then(Result::err);
    cx.notify();
}

pub(super) struct ContextMenu {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) archived: bool,
    pub(super) pinned: bool,
    pub(super) index: usize,
    pub(super) x: f32,
    pub(super) y: f32,
}

#[derive(Default)]
pub(super) struct State {
    workspace_closed: bool,
    pinned_closed: bool,
    recent_expanded: bool,
    archived_open: bool,
    error: Option<String>,
    pub(super) menu: Option<ContextMenu>,
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Workspace,
    Pinned,
    Archived,
}

impl Group {
    fn open(self, state: &State) -> bool {
        match self {
            Self::Workspace => !state.workspace_closed,
            Self::Pinned => !state.pinned_closed,
            Self::Archived => state.archived_open,
        }
    }

    fn toggle(self, state: &mut State) {
        let flag = match self {
            Self::Workspace => &mut state.workspace_closed,
            Self::Pinned => &mut state.pinned_closed,
            Self::Archived => &mut state.archived_open,
        };
        *flag = !*flag;
    }
}

// Glass derives sidebar text and icon opacity from the editor foreground.
#[derive(Clone, Copy)]
struct RailStyle {
    colors: AgentsColors,
    icon: Rgba,
    title: Rgba,
    standalone: bool,
}

impl RailStyle {
    fn new(w: &Workbench, mut colors: AgentsColors, standalone: bool) -> Self {
        if !standalone {
            return Self {
                icon: colors.description,
                title: colors.description,
                colors,
                standalone,
            };
        }
        let fg = w
            .theme
            .color("editor.foreground")
            .unwrap_or(colors.foreground);
        let light = colors.sidebar_bg.r + colors.sidebar_bg.g + colors.sidebar_bg.b > 1.5;
        let tint = |dark_alpha: f32, light_alpha: f32| Rgba {
            a: fg.a * if light { light_alpha } else { dark_alpha },
            ..fg
        };
        colors.description = tint(0.74, 0.84);
        colors.active_selection_fg = fg;
        colors.active_selection_bg = w
            .theme
            .color("list.activeSelectionBackground")
            .unwrap_or(colors.active_selection_bg);
        Self {
            colors,
            icon: tint(0.66, 0.76),
            title: tint(0.60, 0.72),
            standalone,
        }
    }
}

fn header_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    w: &Workbench,
    style: RailStyle,
    enabled: bool,
) -> gpui::Stateful<Div> {
    let c = style.colors;
    let fg = if enabled {
        style.icon
    } else {
        Rgba {
            a: style.icon.a * 0.35,
            ..style.icon
        }
    };
    let hover_fg = if enabled { c.foreground } else { fg };
    let group = gpui::SharedString::from(format!("rail-header-button-{id}"));
    let mut icon_box = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .child(w.icon(icon, 16., 15., fg));
    if enabled {
        icon_box = icon_box.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .invisible()
                .group_hover(group.clone(), |d| d.visible())
                .child(w.icon(icon, 16., 15., hover_fg)),
        );
    }
    div()
        .id(id)
        .group(group)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .when(enabled, |d| d.cursor_pointer())
        .when(enabled, move |d| d.hover(move |d| d.bg(c.hover)))
        .child(icon_box)
}

fn heading(
    w: &Workbench,
    style: RailStyle,
    disclosure: &Disclosure<'_>,
    group: Group,
    label: String,
) -> impl IntoElement {
    let owner = disclosure.owner.clone();
    let open = group.open(disclosure.rail);
    let workspace = group == Group::Workspace;
    let hover_group = gpui::SharedString::from(format!("rail-heading-{label}"));
    let mut slot = div()
        .relative()
        .flex_none()
        .size(px(14.))
        .flex()
        .items_center()
        .justify_center();
    let chevron = w.icon(
        if open { "chevron-down" } else { "chevron-right" },
        14.,
        12.,
        style.title,
    );
    if workspace || group == Group::Archived {
        slot = slot
            .child(
                div()
                    .flex()
                    .items_center()
                    .group_hover(hover_group.clone(), |d| d.opacity(0.))
                    .child(w.icon(if workspace { "folder" } else { "archive" }, 14., 14., style.title)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(hover_group.clone(), |d| d.visible())
                    .child(chevron),
            );
    } else {
        slot = slot
            .opacity(0.)
            .group_hover(hover_group.clone(), |d| d.opacity(1.))
            .child(chevron);
    }
    div()
        .id(("rail-heading", group as usize))
        .group(hover_group)
        .flex_none()
        .role(Role::Button)
        .aria_label(format!(
            "{} {label}",
            if open { "Collapse" } else { "Expand" }
        ))
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(6.))
        .cursor_pointer()
        .text_color(style.title)
        .text_size(px(12.))
        .line_height(px(16.))
        .child(slot)
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(label),
        )
        .on_click(move |_, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                group.toggle(&mut this.rail);
                cx.notify();
            });
        })
}

fn set_archived(this: &mut AgentsWindow, id: &str, archived: bool, cx: &mut Context<AgentsWindow>) {
    let result = this.workbench.update(cx, |w, cx| -> Result<(), String> {
        let agents = &mut w.agents;
        if agents
            .running
            .get(id)
            .and_then(|weak| weak.upgrade())
            .is_some()
        {
            return Err("Wait for this turn to finish".into());
        }
        let entry = agents
            .sessions
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or("Chat no longer available")?;
        if let Some(root) = &agents.root {
            rscode_agent::archive::set(root, id, archived).map_err(|error| error.to_string())?;
        }
        entry.archived = archived;
        if archived && agents.active_id() == Some(id) {
            agents.active = agents
                .sessions
                .iter()
                .find(|entry| !entry.archived)
                .map(|entry| entry.id.clone());
            if let Some(active) = agents.active.clone() {
                let _ = agents.ensure_body(&active);
            }
            agents.drop_idle_bodies();
        }
        cx.notify();
        Ok(())
    });
    this.rail.error = result.ok().and_then(Result::err);
    cx.notify();
}

// Glass uses a 28px cell and a 1px gap. Keep the gap inside the virtual row stride.
fn cell(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    w: &Workbench,
    style: RailStyle,
) -> gpui::Stateful<Div> {
    let c = style.colors;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(RAIL_ROW_HEIGHT - 1.))
        .pl(px(5.))
        .pr(px(8.))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(16.))
        .text_color(c.description)
        .hover(move |d| d.bg(c.hover))
        .child(w.icon(icon, 14., 14., style.icon))
        .child(div().pl(px(2.)).child(label))
}

fn virtual_section(
    list_id: &'static str,
    style: RailStyle,
    select: &SelectHandler,
    owner: WeakEntity<AgentsWindow>,
    pinned: bool,
    indices: Rc<Vec<usize>>,
) -> AnyElement {
    let height = (indices.len().min(10) as f32) * RAIL_ROW_HEIGHT;
    let rows = Rc::clone(&indices);
    let select = Rc::clone(select);
    uniform_list(list_id, rows.len(), move |range, _window, cx| {
        let Some(agents) = owner.upgrade() else {
            return Vec::new();
        };
        let Some(workbench) = agents.read(cx).workbench.upgrade() else {
            return Vec::new();
        };
        let workbench = workbench.read(cx);
        range
            .filter_map(|position| {
                let index = *rows.get(position)?;
                let entry = workbench.agents.sessions.get(index)?;
                let running = workbench
                    .agents
                    .running
                    .get(&entry.id)
                    .and_then(|weak| weak.upgrade())
                    .is_some();
                Some(list_row(
                    workbench,
                    style,
                    &select,
                    owner.clone(),
                    index,
                    running,
                    pinned,
                    cx,
                ))
            })
            .collect()
    })
    .h(px(height))
    .w_full()
    .into_any_element()
}

fn list_row(
    w: &Workbench,
    style: RailStyle,
    select: &SelectHandler,
    owner: WeakEntity<AgentsWindow>,
    index: usize,
    running: bool,
    pinned: bool,
    cx: &gpui::App,
) -> AnyElement {
    let c = style.colors;
    let entry = &w.agents.sessions[index];
    let id = entry.id.clone();
    let archived = entry.archived;
    let selected = w.agents.active_id() == Some(id.as_str());
    let title = entry.listing_title();
    let menu_title = entry.title.clone();
    let fg = if selected {
        c.active_selection_fg
    } else {
        c.description
    };
    let stride = div().h(px(RAIL_ROW_HEIGHT)).w_full();
    let group = gpui::SharedString::from(format!("rail-row-{index}"));
    let click = Rc::clone(select);
    let right_owner = owner.clone();
    let right_id = entry.id.clone();
    let mut item = div()
        .id(("rail-chat", index))
        .group(group.clone())
        .role(Role::ListItem)
        .aria_label(title.clone())
        .aria_selected(selected)
        .relative()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(RAIL_ROW_HEIGHT - 1.))
        .pl(px(5.))
        .pr(px(8.))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(16.))
        .text_color(fg)
        .when(selected, |d| d.bg(c.active_selection_bg))
        .when(!selected, |d| {
            d.hover(move |d| {
                d.bg(c.hover)
                    .text_color(if style.standalone { fg } else { c.foreground })
            })
        })
        .on_click(move |_, window, cx| click(&id, window, cx))
        .on_mouse_down(gpui::MouseButton::Right, move |event, _window, cx| {
            cx.stop_propagation();
            let id = right_id.clone();
            let title = menu_title.clone();
            let _ = right_owner.update(cx, |this, cx| {
                this.rail.menu = Some(ContextMenu {
                    id,
                    title,
                    archived,
                    pinned,
                    index,
                    x: f32::from(event.position.x),
                    y: f32::from(event.position.y),
                });
                cx.notify();
            });
        });
    let session_id = entry.id.clone();
    let (needs_approval, has_error) = owner
        .upgrade()
        .map(|entity| {
            let view = entity.read(cx);
            (
                view.jobs
                    .get(&session_id)
                    .is_some_and(|job| job.approval.is_some()),
                view.errors.contains_key(&session_id),
            )
        })
        .unwrap_or((false, false));
    if needs_approval {
        item = item.child(
            div()
                .flex_none()
                .size(px(8.))
                .rounded(px(4.))
                .bg(w.color("statusBarItem.warningBackground")),
        );
    } else if has_error {
        item = item.child(
            div()
                .flex_none()
                .size(px(8.))
                .rounded(px(4.))
                .bg(w.color("errorForeground")),
        );
    } else if running {
        let pulse = div()
            .size(px(7.))
            .rounded(px(4.))
            .bg(if selected { fg } else { c.primary_bg })
            .with_animation(
                ("rail-pulse", index),
                gpui::Animation::new(std::time::Duration::from_millis(1200)).repeat(),
                |dot, phase| dot.opacity(rscode_agent::pulse::alpha((phase * 1200.) as u64)),
            );
        item = item.child(
            div()
                .flex_none()
                .size(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .child(pulse),
        );
    } else {
        item = item.child(w.icon(
            if entry.archived { "archive" } else { "comment" },
            14.,
            14.,
            if style.standalone { style.icon } else { fg },
        ));
    }
    item = item.child(
        div()
            .flex_1()
            .min_w_0()
            .pl(px(2.))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(title),
    );
    let buttons = [
        (!archived).then_some(if pinned {
            ("rail-pin", "Unpin", "pinned")
        } else {
            ("rail-pin", "Pin", "pin")
        }),
        (!running).then_some(if archived {
            ("rail-restore", "Restore", "discard")
        } else {
            ("rail-archive", "Archive", "archive")
        }),
    ];
    // Hover changes paint, not layout. Give the trailing controls their full
    // size up front and cover the title underneath with the painted row color.
    let row_bg = c.sidebar_bg.blend(if selected {
        c.active_selection_bg
    } else {
        c.hover
    });
    let mut actions = div()
        .absolute()
        .right(px(6.))
        .top(px(5.))
        .h(px(18.))
        .pl(px(6.))
        .flex()
        .items_center()
        .gap(px(2.))
        .bg(row_bg)
        .invisible()
        .group_hover(group, |d| d.visible());
    for (key, label, icon) in buttons.into_iter().flatten() {
        let owner = owner.clone();
        let id = entry.id.clone();
        actions = actions.child(
            div()
                .id((key, index))
                .role(Role::Button)
                .aria_label(label)
                .cursor_pointer()
                .rounded(px(4.))
                .hover(move |d| d.bg(Rgba { a: 0.13, ..fg }))
                .flex_none()
                .child(w.icon(icon, 18., 12., fg))
                .on_click(move |_, _window, cx| {
                    cx.stop_propagation();
                    let _ = owner.update(cx, |this, cx| {
                        if key == "rail-pin" {
                            set_pinned(this, &id, !pinned, cx);
                        } else {
                            set_archived(this, &id, !archived, cx);
                        }
                    });
                }),
        );
    }
    stride.child(item.child(actions)).into_any_element()
}

fn menu_row(
    label: &'static str,
    icon: &'static str,
    w: Option<&Workbench>,
    c: AgentsColors,
    owner: WeakEntity<AgentsWindow>,
    action: impl Fn(&mut AgentsWindow, &mut gpui::Window, &mut Context<AgentsWindow>) + 'static,
) -> gpui::Stateful<Div> {
    let mut row = div()
        .id(gpui::SharedString::from(format!("rail-menu-{label}")))
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(4.))
        .text_size(px(13.))
        .text_color(c.foreground)
        .hover(move |d| d.bg(c.hover));
    if let Some(w) = w {
        row = row.child(w.icon(icon, 16., 16., c.description));
    }
    row.child(label).on_click(move |_, window, cx| {
        cx.stop_propagation();
        let _ = owner.update(cx, |this, cx| {
            action(this, window, cx);
            this.rail.menu = None;
            cx.notify();
        });
    })
}

pub(super) fn context_menu(
    disclosure: &Disclosure<'_>,
    c: AgentsColors,
    workbench: &Workbench,
) -> Option<AnyElement> {
    let menu = disclosure.rail.menu.as_ref()?;
    let id = menu.id.clone();
    let title = menu.title.clone();
    let archived = menu.archived;
    let pinned = menu.pinned;
    let x = menu.x;
    let y = menu.y;
    let owner = disclosure.owner.clone();
    let w = Some(workbench);

    let mut groups: Vec<Vec<AnyElement>> = Vec::new();

    let mut pin_group = Vec::new();
    if !archived {
        let owner = owner.clone();
        let id = id.clone();
        pin_group.push(
            menu_row(
                if pinned { "Unpin" } else { "Pin" },
                if pinned { "pinned" } else { "pin" },
                w,
                c,
                owner,
                move |this, _window, cx| {
                    set_pinned(this, &id, !pinned, cx);
                },
            )
            .into_any_element(),
        );
    }
    groups.push(pin_group);

    let mut edit_group = Vec::new();
    let rename_owner = owner.clone();
    let rename_id = id.clone();
    let rename_title = title.clone();
    edit_group.push(
        menu_row(
            "Rename",
            "edit",
            w,
            c,
            rename_owner,
            move |this, window, cx| {
                this.model_picker = None;
                this.history = Some(history::History::rename(
                    rename_id.clone(),
                    rename_title.clone(),
                ));
                window.focus(&this.focus, cx);
                cx.notify();
            },
        )
        .into_any_element(),
    );
    let copy_owner = owner.clone();
    let copy_id = id.clone();
    let copy_title = title.clone();
    edit_group.push(
        menu_row("Copy", "copy", w, c, copy_owner, move |this, _window, cx| {
            let text = this.workbench.update(cx, |w, _| {
                if !w.agents.ensure_body(&copy_id) {
                    return String::new();
                }
                let Some(session) = w
                    .agents
                    .sessions
                    .iter()
                    .find(|entry| entry.id == copy_id)
                    .and_then(|entry| entry.body.as_ref())
                else {
                    return String::new();
                };
                rscode_agent::session_actions::markdown(copy_title.as_str(), &session.messages)
            });
            if let Ok(text) = text
                && !text.is_empty()
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        })
        .into_any_element(),
    );
    groups.push(edit_group);

    let mut archive_group = Vec::new();
    let archive_owner = owner.clone();
    let archive_id = id.clone();
    archive_group.push(
        menu_row(
            if archived { "Restore" } else { "Archive" },
            if archived { "discard" } else { "archive" },
            w,
            c,
            archive_owner,
            move |this, _window, cx| {
                set_archived(this, &archive_id, !archived, cx);
            },
        )
        .into_any_element(),
    );
    let below_owner = owner.clone();
    let below_anchor = id.clone();
    archive_group.push(
        menu_row(
            "Archive All Below",
            "archive",
            w,
            c,
            below_owner,
            move |this, _window, cx| {
                archive_all_below(this, &below_anchor, cx);
            },
        )
        .into_any_element(),
    );
    groups.push(archive_group);

    let mut panel = div()
        .id("rail-context-menu")
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(220.))
        .rounded(px(8.))
        .bg(c.window_bg)
        .border_1()
        .border_color(c.stroke())
        .p(px(4.))
        .flex()
        .flex_col()
        .gap(px(1.))
        .text_size(px(13.))
        .text_color(c.foreground)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation());
    let mut any_group = false;
    for group in groups {
        if group.is_empty() {
            continue;
        }
        if any_group {
            panel = panel.child(div().h(px(1.)).w_full().my(px(4.)).bg(c.stroke()));
        }
        any_group = true;
        for row in group {
            panel = panel.child(row);
        }
    }

    let close_owner = disclosure.owner.clone();
    let close_right_owner = disclosure.owner.clone();
    Some(
        div()
            .id("rail-context-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                let _ = close_owner.update(cx, |this, cx| {
                    this.rail.menu = None;
                    cx.notify();
                });
            })
            .on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                cx.stop_propagation();
                let _ = close_right_owner.update(cx, |this, cx| {
                    this.rail.menu = None;
                    cx.notify();
                });
            })
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element(),
    )
}

pub(super) fn render(
    w: &Workbench,
    c: AgentsColors,
    select: &SelectHandler,
    new_chat: &NewChatHandler,
    disclosure: &Disclosure<'_>,
    cx: &gpui::App,
) -> AnyElement {
    let style = RailStyle::new(w, c, disclosure.standalone);
    let c = style.colors;
    let workspace = w
        .workspace()
        .and_then(|ws| {
            ws.file
                .as_deref()
                .and_then(|path| path.file_stem())
                .map(|name| name.to_string_lossy().into_owned())
                .or_else(|| {
                    Some(rscode_agent::rail_names::workspace_label(
                        &ws.folders
                            .iter()
                            .map(|folder| folder.name.as_str())
                            .collect::<Vec<_>>(),
                    ))
                })
        })
        .unwrap_or_else(|| "Workspace".into());
    let new_chat = Rc::clone(new_chat);
    let owner = disclosure.owner.clone();
    let standalone = disclosure.standalone;

    let toggle_owner = owner.clone();
    let toggle = header_button(
        "rail-toggle",
        "Toggle sessions",
        "layout-sidebar-left",
        w,
        style,
        true,
    )
    .on_click(move |_, _, cx| {
        let _ = toggle_owner.update(cx, |this, cx| {
            this.toggle_rail(standalone, cx);
            cx.notify();
        });
    });

    let search_owner = owner.clone();
    let search = header_button("rail-search", "Search chats", "search", w, style, true)
        .on_click(move |_, window, cx| {
            let _ = search_owner.update(cx, |this, cx| {
                this.model_picker = None;
                this.history = Some(history::History::default());
                window.focus(&this.focus, cx);
                cx.notify();
            });
        });

    let back_owner = owner.clone();
    let can_back = disclosure.can_back;
    let back = header_button("rail-back", "Back", "arrow-left", w, style, can_back).when(
        can_back,
        move |d| {
            d.on_click(move |_, _, cx| {
                let _ = back_owner.update(cx, |this, cx| this.go_back(cx));
            })
        },
    );

    let forward_owner = owner.clone();
    let can_forward = disclosure.can_forward;
    let forward =
        header_button("rail-forward", "Forward", "arrow-right", w, style, can_forward).when(
            can_forward,
            move |d| {
                d.on_click(move |_, _, cx| {
                    let _ = forward_owner.update(cx, |this, cx| this.go_forward(cx));
                })
            },
        );

    let top_row = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .h(px(35.))
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(1.))
                .pt(px(4.))
                .child(toggle)
                .child(search),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(1.))
                .pt(px(4.))
                .child(back)
                .child(forward),
        );

    let mut header = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(8.))
        .pb(px(12.))
        .child(top_row);
    if standalone {
        let schedules = owner.clone();
        let customize = owner.clone();
        let new_chat_click = Rc::clone(&new_chat);
        header = header.child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(1.))
                .child(
                    cell("rail-new", "New Agent", "edit", w, style)
                        .on_click(move |_, window, cx| new_chat_click(window, cx)),
                )
                .child(
                    cell("rail-automations", "Automations", "watch", w, style).on_click(
                        move |_, _, cx| {
                            let _ = schedules.update(cx, |this, cx| this.open_automations(cx));
                        },
                    ),
                )
                .child(
                    cell("rail-customize", "Customize", "extensions", w, style).on_click(
                        move |_, _, cx| {
                            let _ = customize.update(cx, |this, cx| this.open_customize(cx));
                        },
                    ),
                )
                .when(!w.agents.workspace_mode, |header| {
                    let owner = disclosure.owner.clone();
                    header.child(cell("rail-dashboard", "Dashboard", "dashboard", w, style)
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| this.toggle_dashboard(window, cx));
                        }))
                }),
        );
    } else {
        header = header.child(
            div()
                .id("rail-new")
                .role(Role::Button)
                .aria_label(new_chat_label())
                .cursor_pointer()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(31.))
                .px(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(c.new_session_border)
                .bg(c.new_session_bg)
                .text_color(c.new_session_fg)
                .hover(move |d| d.bg(c.new_session_hover))
                .child(w.icon("add", 16., 15., c.new_session_fg))
                .child(new_chat_label())
                .on_click(move |_, window, cx| new_chat(window, cx)),
        );
    }

    let rail = div()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .p(px(0.))
        .bg(c.sidebar_bg)
        .text_color(c.foreground)
        .text_size(px(13.))
        .line_height(px(16.))
        .child(header);

    let mut repo = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(px(8.))
        .pb(px(16.))
        .child(heading(
            w,
            style,
            disclosure,
            Group::Workspace,
            workspace,
        ));
    if let Some(error) = &disclosure.rail.error {
        repo = repo.child(
            div()
                .px(px(6.))
                .text_color(c.description)
                .child(error.clone()),
        );
    }

    let (mut running, mut recent, mut archived) = (Vec::new(), Vec::new(), Vec::new());
    let mut pinned = Vec::new();
    let storage = w.workspace_storage.lock().unwrap();
    for (index, entry) in w.agents.sessions.iter().enumerate() {
        let pin = storage.get(&format!("{PIN_PREFIX}{}", entry.id)) == Some("true");
        if entry.archived {
            archived.push(index);
        } else if w.agents.running.get(&entry.id).and_then(|weak| weak.upgrade()).is_some() {
            running.push((index, pin));
        } else if pin {
            pinned.push(index);
        } else {
            recent.push(index);
        }
    }

    drop(storage);

    if Group::Workspace.open(disclosure.rail) {
        let recent_total = recent.len();
        let recent_capped = !disclosure.rail.recent_expanded && recent_total > RECENT_CAP;
        if recent_capped {
            recent.truncate(RECENT_CAP);
        }

        let mut list = div()
            .id("rail-sessions")
            .flex()
            .flex_col()
            .gap(px(1.))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(11.));

        if !running.is_empty() {
            let mut rows = div().flex().flex_col().gap(px(1.)).flex_none().w_full();
            for (index, pin) in running {
                rows = rows.child(list_row(
                    w,
                    style,
                    select,
                    disclosure.owner.clone(),
                    index,
                    true,
                    pin,
                    cx,
                ));
            }
            list = list.child(rows);
        }

        if !pinned.is_empty() {
            list = list.child(heading(
                w,
                style,
                disclosure,
                Group::Pinned,
                "Pinned".into(),
            ));
            if Group::Pinned.open(disclosure.rail) {
                list = list.child(virtual_section(
                    "rail-pinned",
                    style,
                    select,
                    disclosure.owner.clone(),
                    true,
                    Rc::new(pinned),
                ));
            }
        }

        if !recent.is_empty() {
            list = list.child(virtual_section(
                "rail-recent",
                style,
                select,
                disclosure.owner.clone(),
                false,
                Rc::new(recent),
            ));
            if recent_capped {
                let owner = disclosure.owner.clone();
                list = list.child(
                    div()
                        .id("rail-more")
                        .role(Role::Button)
                        .aria_label("More chats")
                        .cursor_pointer()
                        .flex_none()
                        .h(px(26.))
                        .px(px(25.))
                        .rounded(px(5.))
                        .text_color(c.description)
                        .hover(move |d| d.bg(c.hover).text_color(c.foreground))
                        .child("More")
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.rail.recent_expanded = true;
                                cx.notify();
                            });
                        }),
                );
            }
        }

        repo = repo.child(list);
    }

    let rail = rail.child(repo);

    let rail = if archived.is_empty() {
        rail
    } else {
        let mut archive = div()
            .flex()
            .flex_col()
            .flex_none()
            .px(px(8.))
            .pb(px(16.))
            .child(heading(
                w,
                style,
                disclosure,
                Group::Archived,
                "Archived".into(),
            ));
        if Group::Archived.open(disclosure.rail) {
            archive = archive.child(virtual_section(
                "rail-archived",
                style,
                select,
                disclosure.owner.clone(),
                false,
                Rc::new(archived),
            ));
        }
        rail.child(archive)
    };

    rail.into_any_element()
}
