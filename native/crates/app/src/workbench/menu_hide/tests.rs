use std::path::Path;

use gpui::{TestAppContext, VisualTestContext};

use crate::contextkey::KeyContext;
use crate::host_sync::HostSync;
use crate::menus::hide_state::HIDDEN_COMMANDS_KEY;
use crate::menus::{Entry, MenuAction, MenuId, MenuItem};
use crate::workbench::Workbench;

fn workbench_in<'a>(name: &str, cx: &'a mut TestAppContext) -> (gpui::Entity<Workbench>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (sender, _receiver) = std::sync::mpsc::channel();
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None)));
    cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), settings, HostSync::new(sender), cx))
}

fn command(menu: MenuId, id: &str, title: &str, group: &str, order: f64) -> MenuItem {
    MenuItem { menu, entry: Entry::Command { id: id.into(), precondition: None, toggled: None, alt: None }, title: title.into(), group: group.into(), order, when: None }
}

fn add_scm_title_commands(workbench: &mut Workbench) {
    workbench.menus.retain(|item| item.menu != MenuId::ScmTitle);
    workbench.menus.push(command(MenuId::ScmTitle, "test.refresh", "Refresh", "navigation", 1.));
    workbench.menus.push(command(MenuId::ScmTitle, "test.commit", "Commit", "navigation", 2.));
    workbench.menus.push(command(MenuId::ScmTitle, "test.fetch", "Fetch", "1_sync", 1.));
}

fn titles(actions: &[MenuAction]) -> Vec<String> {
    actions
        .iter()
        .map(|action| match action {
            MenuAction::Command { title, enabled, checked, .. } => format!("{title}{}{}", if *checked { " [x]" } else { "" }, if *enabled { "" } else { " (disabled)" }),
            MenuAction::Submenu { title, .. } => format!("{title} >"),
            MenuAction::Separator => "-".into(),
        })
        .collect()
}

fn hide_menu(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, clicked: Option<&'static str>) -> Vec<MenuAction> {
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.show_toolbar_hide_menu(MenuId::ScmTitle, "navigation", clicked, &KeyContext::default(), Default::default(), Vec::new(), window, cx);
        workbench.context_menu.as_ref().map(|menu| menu.levels[0].actions.clone()).unwrap_or_default()
    })
}

fn shown(workbench: &Workbench) -> Vec<String> {
    workbench.shown_toolbar_items(MenuId::ScmTitle, "navigation", &KeyContext::default()).iter().map(|item| item.title.clone()).collect()
}

fn run(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, id: &str) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(id, Vec::new(), window, cx)));
}

#[gpui::test]
fn hiding_a_toolbar_command_moves_it_to_more_actions_and_reset_menu_restores_it(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench_in("menu-hide", cx);
    workbench.update(cx, |workbench, _| add_scm_title_commands(workbench));

    workbench.read_with(cx, |workbench, _| assert_eq!(shown(workbench), ["Refresh", "Commit"]));
    assert_eq!(titles(&hide_menu(&workbench, cx, Some("test.refresh"))), ["Hide 'Refresh'", "-", "Refresh [x]", "Commit [x]"]);
    run(&workbench, cx, "_hide/SCMTitle/test.refresh");

    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.profile_storage.lock().unwrap().get(HIDDEN_COMMANDS_KEY), Some(r#"{"SCMTitle":["test.refresh"]}"#));
        let more = workbench.menu_actions_outside(MenuId::ScmTitle, "navigation", &KeyContext::default());
        assert_eq!(titles(&more), ["Refresh", "-", "Fetch"]);
        assert_eq!(shown(workbench), ["Commit"], "the hidden button leaves the toolbar");
    });

    // The "..." cannot be hidden: a disabled "Hide", the toggles, and "Reset Menu" as one is hidden.
    assert_eq!(titles(&hide_menu(&workbench, cx, None)), ["Hide (disabled)", "-", "Refresh", "Commit [x]", "-", "Reset Menu"]);
    run(&workbench, cx, "_resetThisMenu/SCMTitle");
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.profile_storage.lock().unwrap().get(HIDDEN_COMMANDS_KEY), Some("{}"));
        assert_eq!(titles(&workbench.menu_actions_outside(MenuId::ScmTitle, "navigation", &KeyContext::default())), ["Fetch"]);
        assert_eq!(shown(workbench), ["Refresh", "Commit"]);
    });
}

#[gpui::test]
fn a_toggle_shows_a_command_hidden_in_vs_code_state_again(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench_in("menu-hide-toggle", cx);
    workbench.update(cx, |workbench, _| {
        add_scm_title_commands(workbench);
        workbench.profile_storage.lock().unwrap().set(HIDDEN_COMMANDS_KEY, r#"{"SCMTitle":["test.commit"]}"#.to_string());
    });
    assert_eq!(titles(&hide_menu(&workbench, cx, Some("test.refresh")))[2..4], ["Refresh [x]", "Commit"]);
    run(&workbench, cx, "_toggle/SCMTitle/test.commit");
    workbench.read_with(cx, |workbench, _| assert_eq!(workbench.profile_storage.lock().unwrap().get(HIDDEN_COMMANDS_KEY), Some("{}")));
}
