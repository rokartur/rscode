use super::*;
impl Workbench {
    pub(super) fn register_agents_sidebar(&mut self) {
        self.agents.workspace_mode = self.workspace_storage.lock().unwrap().get("rustcoder.agentWorkspace") == Some("true");
        self.commands.register("rustcoder.toggleAgentWorkspace", |w,_,window,cx| {
            w.set_agent_workspace(!w.agents.workspace_mode,window,cx);
            Outcome::done()
        });
        self.register_panel_view(super::super::panel::PanelView {
            id: "rustcoder.agents",
            view_id: "rustcoder.sessions",
            title: "Agents",
            open: Self::open_agents_sidebar,
            render: Self::render_agents_sidebar,
            actions: |_, _, _| div().into_any_element(),
            visible: |_| true,
            badge: |_| None,
        });

        self.commands.register(
            "workbench.action.chat.open",
            |w, _, window, cx| {
                if w.agents.workspace_mode { w.set_agent_workspace(true,window,cx); return Outcome::done(); }
                w.ensure_agents_loaded();
                w.open_panel_view("rustcoder.agents", cx);
                Outcome::done()
            },
        );
    }

    fn open_agents_sidebar(
        w: &mut Workbench,
        _window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        w.ensure_agents_loaded();
        w.open_panel_view("rustcoder.agents", cx);
    }

    fn render_agents_sidebar(
        w: &mut Workbench,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        w.ensure_agents_loaded();
        let weak = cx.weak_entity();
        w.agents.embedded.get_or_insert_with(|| cx.new(|cx| AgentsWindow::create(weak, window, cx, true))).clone().into_any_element()
    }
}
