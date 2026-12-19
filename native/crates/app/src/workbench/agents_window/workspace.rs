//! Agent-first workbench. Keep the normal grid intact so switching back restores its sashes,
//! editor groups, explorer and terminal without recreating the running chat entity.
use super::*;
use crate::workbench::{layout::Part, part_view::CachedPart};
use rscode_agent::agent_layout::panes;

impl Workbench {
    pub(in crate::workbench) fn set_agent_workspace(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.agents.workspace_mode = enabled;
        self.workspace_storage.lock().unwrap().set("rustcoder.agentWorkspace",enabled.to_string());
        if enabled {
            self.ensure_agents_loaded();
            let weak=cx.weak_entity();
            let view=self.agents.embedded.get_or_insert_with(||cx.new(|cx|AgentsWindow::create(weak,window,cx,true)));
            let focus=view.read(cx).focus.clone();
            window.focus(&focus,cx);
        } else {
            self.focus_editor_in_its_window(window,cx);
        }
        cx.notify();
    }

    pub(in crate::workbench) fn agent_workspace(&mut self,width:f32,height:f32,window:&mut Window,cx:&mut Context<Self>)->Div {
        self.ensure_agents_loaded();
        let weak=cx.weak_entity();
        let chat=self.agents.embedded.get_or_insert_with(||cx.new(|cx|AgentsWindow::create(weak,window,cx,true))).clone();
        let (_,editor)=panes(width,!self.agents.rail_hidden,self.agents.editor_open);
        let mut shell=div().flex().w_full().h(px(height.max(0.))).flex_none().overflow_hidden()
            .child(div().flex_1().min_w_0().h_full().child(chat));
        if editor>0. {
            let content=self.part_view(CachedPart::Grid(Part::Editor),cx);
            shell=shell.child(div().flex().flex_none().w(px(editor)).h_full().border_l_1().border_color(self.color("panel.border")).child(content));
        }
        shell
    }
}

pub(super) fn toolbar(w:&Workbench,c:AgentsColors,width:f32,owner:WeakEntity<AgentsWindow>,new_chat:&NewChatHandler)->Div {
    let (rail,editor)=panes(width,!w.agents.rail_hidden,w.agents.editor_open);
    let mut row=div().flex().flex_none().items_center().gap(px(6.)).h(px(35.)).px(px(8.)).text_size(px(12.)).text_color(c.description);
    for (action,icon,label) in [(0,"layout-sidebar-left","Sessions"),(1,"layout-sidebar-right",if editor>0.{"Hide editor"}else{"Editor"}),(2,"files","Workbench")] {
        let owner=owner.clone();
        if action==1 {row=row.child(div().flex_1());}
        let active=action==0 && rail>0. || action==1 && editor>0.;
        row=row.child(div().id(("agent-layout",action as usize)).role(Role::Button).aria_label(label).cursor_pointer().flex().items_center().gap(px(5.)).h(px(25.)).px(px(6.)).rounded(px(6.))
            .when(active,|d|d.bg(c.hover).text_color(c.foreground)).hover(move|d|d.bg(c.hover).text_color(c.foreground))
            .child(w.icon(icon,16.,14.,c.description)).when(width>=840. || action==2,|d|d.child(label))
            .on_click(move|_,window,cx|{
                let _=owner.update(cx,|this,cx|{
                    if action==0 && width<568. {
                        this.history=Some(Default::default());window.focus(&this.focus,cx);cx.notify();return;
                    }
                    let wb=this.workbench.clone();
                    let _=wb.update(cx,|w,cx|{
                        match action {
                            0=>{w.agents.rail_hidden=rail>0.;if rail==0. && panes(width,true,w.agents.editor_open).0==0. {w.agents.editor_open=false;}},
                            1 if width>=700.=>w.agents.editor_open=editor==0.,
                            _=>w.set_agent_workspace(false,window,cx),
                        }
                        cx.notify();
                    });
                });
            }));
        if action==0 && rail==0. {
            let create=new_chat.clone();
            row=row.child(div().id("agent-new-compact").cursor_pointer().child("+ New").on_click(move|_,window,cx|create(window,cx)));
        }
    }
    row
}
