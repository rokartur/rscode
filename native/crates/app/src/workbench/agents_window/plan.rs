//! Plan mode: open the session plan file and promote to Agent implementation.
use super::*;
use rscode_agent::policy::Mode;
use serde_json::json;
use std::fs;
use std::io::Write;

const PLAN_TEMPLATE: &str =
    "# Plan\n\nDescribe goals, constraints, and steps. The agent may edit only this file in Plan mode.\n";

pub(super) fn composer_actions(
    agents: &mut AgentsWindow,
    w: &Workbench,
    c: AgentsColors,
    running: bool,
    cx: &Context<AgentsWindow>,
) -> Option<Div> {
    let id = w.agents.active_id().unwrap_or_default();
    if id.is_empty() || running {
        return None;
    }
    let root = interaction::trusted_root(w)?;
    let policy = agents.session_policy(w, id, &Some(root.clone()));
    if policy.mode != Mode::Plan {
        return None;
    }
    let plan = policy_store::plan_path(w, id, &root);
    let non_empty = fs::read_to_string(&plan)
        .map(|s| !s.trim().is_empty() && s.trim() != PLAN_TEMPLATE.trim())
        .unwrap_or(false);
    let open_plan = plan.clone();
    let implement_id = id.to_owned();
    let root_capture = root.clone();
    Some(
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .id("open-plan")
                    .role(Role::Button)
                    .cursor_pointer()
                    .rounded(px(4.))
                    .px(px(9.))
                    .py(px(4.))
                    .bg(c.new_session_bg)
                    .text_color(c.new_session_fg)
                    .child("Open Plan")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        open_plan_file(this, &open_plan, window, cx);
                    })),
            )
            .child(
                div()
                    .id("implement-plan")
                    .role(Role::Button)
                    .cursor_pointer()
                    .rounded(px(4.))
                    .px(px(9.))
                    .py(px(4.))
                    .when(non_empty, |d| d.bg(c.primary_bg).text_color(c.primary_fg))
                    .when(!non_empty, |d| {
                        d.text_color(c.description).cursor_default()
                    })
                    .child("Implement Plan → Agent")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !non_empty {
                            return;
                        }
                        let Some(owner) = this.workbench.upgrade() else {
                            return;
                        };
                        let root_opt = Some(root_capture.clone());
                        let plan_path = {
                            let w = owner.read(cx);
                            if w.agents.active_id().unwrap_or_default() != implement_id {
                                return;
                            }
                            policy_store::plan_path(w, &implement_id, &root_capture)
                        };
                        let body = fs::read_to_string(&plan_path).unwrap_or_default();
                        let mut policy = {
                            let w = owner.read(cx);
                            this.session_policy(w, &implement_id, &root_opt)
                        };
                        policy.mode = Mode::Agent;
                        {
                            let w = owner.read(cx);
                            this.persist_policy(w, &implement_id, &root_opt, policy);
                        }
                        this.draft.value = format!(
                            "Implement the following plan:\n\n{body}\n\nProceed step by step and run verification when appropriate."
                        );
                        this.draft.selection = (0, this.draft.value.len());
                        cx.notify();
                        this.submit(window, cx);
                    })),
            ),
    )
}

fn open_plan_file(
    agents: &mut AgentsWindow,
    plan: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<AgentsWindow>,
) {
    if let Some(parent) = plan.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if !plan.is_file() {
        if let Ok(mut file) = fs::File::create(plan) {
            let _ = file.write_all(PLAN_TEMPLATE.as_bytes());
        }
    }
    let Some(owner) = agents.workbench.upgrade() else {
        return;
    };
    let uri = format!("file://{}", plan.display());
    let _ = owner.update(cx, |w, cx| {
        w.agents.editor_open = true;
        let _ = w.execute_command(
            "vscode.open",
            vec![
                json!(uri),
                json!({ "viewColumn": 2, "preserveFocus": false }),
            ],
            window,
            cx,
        );
        cx.notify();
    });
}