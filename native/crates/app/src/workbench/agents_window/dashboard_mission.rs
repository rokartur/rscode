//! Team mission and goal checklist strip on the multi-session dashboard.

use super::*;
use rscode_agent::{goal, team};
use std::path::Path;

#[derive(Default)]
pub(super) struct Cache {
    root: std::cell::RefCell<Option<PathBuf>>,
    strip: std::cell::RefCell<Option<Strip>>,
}

struct Strip {
    title: String,
    details: Vec<String>,
}

fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut line = chars
        .by_ref()
        .take(120)
        .collect::<String>()
        .replace(['\n', '\r'], " ");
    if chars.next().is_some() {
        line.push('…');
    }
    line
}

// Same mission metadata and board as `rscode_agent::cli team status`, and the
// mission's goal.json and evidence rules used by `goal status --mission`.
fn load(workspace: &Path) -> Option<Strip> {
    let (_, dir, meta) = std::fs::read_dir(team::teams_root(workspace))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let dir = entry.path();
            let modified = dir.join("meta.json").metadata().ok()?.modified().ok()?;
            let meta = team::load_meta(&dir).ok()?;
            Some((modified, dir, meta))
        })
        .max_by_key(|(modified, _, _)| *modified)?;
    let title = format!("Board Rev {} · {}", meta.generation, preview(&meta.title));
    let mut details: Vec<_> = team::recent_events(&dir, 3)
        .unwrap_or_default()
        .iter()
        .map(|event| preview(event))
        .collect();
    if let Ok(state) = goal::goal_load(&dir) {
        let remaining = goal::remaining_criteria(&state).len();
        details.push(format!(
            "Goal · {remaining} Remaining · {}",
            preview(&state.objective)
        ));
        details.extend(
            state
                .criteria
                .iter()
                .take(2)
                .map(|label| format!("• {}", preview(label))),
        );
    }
    Some(Strip { title, details })
}

impl Cache {
    pub(super) fn render(
        &self,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<AgentsWindow>,
    ) -> Option<AnyElement> {
        let workspace = interaction::trusted_root(w);
        if *self.root.borrow() != workspace {
            self.root.replace(workspace.clone());
            self.strip.take();
            let root = workspace?;
            let load = cx.background_executor().spawn(async move {
                let strip = load(&root);
                (root, strip)
            });
            cx.spawn(async move |weak, cx| {
                let (root, strip) = load.await;
                let _ = weak.update(cx, |this, cx| {
                    let cache = &this.dashboard.mission;
                    if cache.root.borrow().as_ref() == Some(&root) {
                        cache.strip.replace(strip);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let cached = self.strip.borrow();
        let strip = cached.as_ref()?;
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(c.stroke())
                .bg(c.sidebar_bg)
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(12.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(strip.title.clone()),
                )
                .children(strip.details.iter().map(|line| {
                    div()
                        .truncate()
                        .text_color(c.description)
                        .child(line.clone())
                }))
                .into_any_element(),
        )
    }
}
