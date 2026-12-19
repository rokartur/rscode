//! Per-session mode and approval; mirrored to workspace storage for every Agents view.
use super::*;
use rscode_agent::policy::{Approval, Mode, Policy};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Menu { Mode, Approval, Confirm }

#[derive(Default)]
pub(super) struct State {
    choices: HashMap<String, (Option<PathBuf>, Policy)>,
    open: Option<(String, Option<PathBuf>, Menu)>,
}

impl State {
    pub(super) fn dismiss(&mut self) -> bool { self.open.take().is_some() }

    pub(super) fn bind(&mut self, id: &str, root: Option<PathBuf>, policy: Policy) {
        self.choices.remove("");
        self.choices.insert(id.to_owned(), (root, policy));
    }

    pub(super) fn policy(&self, id: &str, root: &Option<PathBuf>) -> Policy {
        self.choices.get(id).filter(|(saved, _)| saved == root)
            .map(|(_, policy)| *policy).unwrap_or_default()
    }
}

impl AgentsWindow {
    pub(super) fn session_policy(&mut self, w: &Workbench, id: &str, root: &Option<PathBuf>) -> Policy {
        if let Some(p) = self.modes.choices.get(id).filter(|(saved, _)| saved == root) {
            return p.1;
        }
        if !id.is_empty() && let Some(p) = policy_store::load(w, id, root) {
            self.modes.choices.insert(id.to_owned(), (root.clone(), p));
            return p;
        }
        Policy::default()
    }

    pub(super) fn persist_policy(&mut self, w: &Workbench, id: &str, root: &Option<PathBuf>, policy: Policy) {
        self.modes.choices.insert(id.to_owned(), (root.clone(), policy));
        if !id.is_empty() { policy_store::save(w, id, root, policy); }
    }
}

#[derive(Clone, Copy)]
enum Action { Toggle(Menu), Select(Mode), Attach, Set(Approval), Cancel }

const MODES: [(Mode, &str); 3] = [(Mode::Agent, "Agent"), (Mode::Edit, "Edit"), (Mode::Plan, "Plan")];
const APPROVALS: [(Approval, &str); 4] = [
    (Approval::Ask, "Ask first"),
    (Approval::AutoEdits, "Auto accept edits"),
    (Approval::Bypass, "Bypass approvals"),
    (Approval::Auto, "Auto"),
];

impl AgentsWindow {
    pub(super) fn mode_controls(&mut self, w: &Workbench, c: AgentsColors, running: bool, cx: &Context<Self>) -> (Option<Div>, Div) {
        let id = w.agents.active_id().unwrap_or_default();
        let root = interaction::trusted_root(w);
        let policy = self.session_policy(w, id, &root);
        let menu = self.modes.open.as_ref().filter(|(key, path, _)| !running && key == id && path == &root).map(|(_, _, menu)| *menu);
        let button = |key: &'static str, text: String, action: Action, selected: bool| {
            let id = id.to_owned();
            let root = root.clone();
            div().id(key).role(Role::Button).rounded(px(5.)).px(px(5.)).py(px(3.)).text_size(px(12.))
                .text_color(if selected { c.primary_fg } else { c.foreground })
                .when(selected, |d| d.bg(c.primary_bg))
                .when(!running, |d| d.cursor_pointer().hover(move |d| d.bg(c.hover)))
                .child(text).on_click(cx.listener(move |this, _, window, cx| {
                    let Some(owner) = this.workbench.upgrade() else { return };
                    let w = owner.read(cx);
                    if running || this.jobs.contains_key(&id) || w.agents.active_id().unwrap_or_default() != id || interaction::trusted_root(w) != root { return; }
                    let current = this.modes.open.take().filter(|(k, r, _)| k == &id && r == &root).map(|(_, _, m)| m);
                    this.model_picker = None;
                    let mut next = this.session_policy(w, &id, &root);
                    match action {
                        Action::Toggle(m) if current != Some(m) => this.modes.open = Some((id.clone(), root.clone(), m)),
                        Action::Select(mode) if current == Some(Menu::Mode) => next.mode = mode,
                        Action::Attach if current == Some(Menu::Mode) => {
                            this.pick_attachments(window, cx);
                            cx.notify();
                            return;
                        }
                        Action::Set(Approval::Bypass) if root.is_some() && current == Some(Menu::Confirm) => next.approval = Approval::Bypass,
                        Action::Set(a) if root.is_some() && current == Some(Menu::Approval) && a != Approval::Bypass => next.approval = a,
                        _ => {}
                    }
                    this.persist_policy(w, &id, &root, next);
                    cx.notify();
                }))
        };
        let tip = format!("Choose mode or attach files (current mode: {:?})", policy.mode);
        let plus = button("agent-mode", "+".into(), Action::Toggle(Menu::Mode), menu == Some(Menu::Mode))
            .aria_label(tip.clone())
            .tooltip(w.title_tooltip(tip))
            .flex().items_center().justify_center().size(px(24.)).text_size(px(18.));
        let mut controls = div().flex().flex_none().items_center().gap(px(2.)).child(plus);
        if root.is_none() {
            controls = controls.child(div().text_size(px(12.)).text_color(c.description).child("No tools"));
        } else {
            for (approval, label) in APPROVALS {
                if approval == policy.approval {
                    controls = controls.child(button("agent-approval", format!("{label} ▾"), Action::Toggle(Menu::Approval), menu == Some(Menu::Approval)));
                }
            }
        }
        let panel = menu.map(|menu| {
            let mut panel = div().flex().flex_col().p(px(4.)).rounded(px(6.)).bg(c.input).border_1().border_color(c.border).text_size(px(12.));
            match menu {
                Menu::Mode => {
                    for (mode, label) in MODES {
                        let hint = match mode { Mode::Agent => "All available tools", Mode::Edit => "Local edits, no commands", Mode::Plan => "Read-only investigation" };
                        panel = panel.child(button(label, format!("{label} · {hint}"), Action::Select(mode), policy.mode == mode));
                    }
                    panel = panel.child(button("agent-attach-files", "Attach files...".into(), Action::Attach, false));
                }
                Menu::Approval => {
                    for (approval, label) in APPROVALS {
                        let action = if approval == Approval::Bypass { Action::Toggle(Menu::Confirm) } else { Action::Set(approval) };
                        panel = panel.child(button(label, label.to_owned(), action, policy.approval == approval));
                    }
                }
                Menu::Confirm => {
                    panel = panel.child("Bypass approvals for this session? Within the selected mode, tools can read and edit files, run terminal commands, stage changes, search online, call enabled MCP tools and send data to delegated models without asking.")
                        .child(div().flex().gap(px(6.)).child(button("cancel-bypass", "Cancel".into(), Action::Cancel, false))
                            .child(button("confirm-bypass", "Confirm bypass".into(), Action::Set(Approval::Bypass), true)));
                }
            }
            panel
        });
        (panel, controls)
    }
}

#[cfg(test)]
mod tests {
    use super::{Approval, Mode, PathBuf, Policy, State};

    #[test]
    fn auto_is_available_in_each_mode_for_the_bound_workspace() {
        assert!(super::APPROVALS.contains(&(Approval::Auto, "Auto")));
        let root = Some(PathBuf::from("workspace"));
        let mut state = State::default();
        for (mode, _) in super::MODES {
            let policy = Policy { mode, approval: Approval::Auto };
            state.bind("", root.clone(), policy);
            state.bind("chat", root.clone(), state.policy("", &root));
            assert_eq!(state.policy("chat", &root), policy);
            assert_eq!(state.policy("", &root), Policy::default());
            assert_eq!(state.policy("chat", &None), Policy::default());
        }
    }

    #[test]
    fn bypass_follows_the_first_turn_only_into_its_trusted_session() {
        let mut state = State::default();
        let root = Some(PathBuf::from("workspace"));
        let policy = Policy { mode: Mode::Edit, approval: Approval::Bypass };
        state.bind("", root.clone(), policy);
        let first_turn = state.policy("", &root);
        state.bind("chat", root.clone(), first_turn);

        assert_eq!(state.policy("chat", &root), policy);
        assert_eq!(state.policy("chat", &None), Policy::default());
        assert_eq!(state.policy("chat", &Some(PathBuf::from("other"))), Policy::default());
        assert_eq!(state.policy("another-chat", &root), Policy::default());
        assert_eq!(state.policy("", &root), Policy::default());
    }
}
