use std::path::Path;
use std::sync::{Arc, Mutex};

use config::registry::Registry;
use config::service::Settings;
use exthost::session::ForwardedRequest;
use gpui::{EntityInputHandler, TestAppContext};
use serde_json::json;

use crate::commands::Outcome;
use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;
use crate::workbench::goto_symbol::tests::open;

// textMateTokenizationFeature.contribution.ts `_workbench.colorizeTextMateTokens`, as vscode-colorize-perf-tests calls it.
#[gpui::test]
fn colorize_text_mate_tokens_times_a_file_and_fails_without_a_tokenizer(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let extensions = exthost::scan::scan_builtin_extensions(&app_root.join("extensions")).unwrap();
    let theme = load_theme(&extensions, "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-colorize-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.ts"), "let a = 1;\nfunction f() {}\n").unwrap();
    std::fs::write(dir.join("a.txt"), "text").unwrap();
    let settings = Arc::new(Mutex::new(Settings::load(Registry::with_extensions(&[]), dir.join("User"), None)));
    let (sender, _messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&extensions), settings, HostSync::new(sender), cx));
    let mut colorize = |file: &str| {
        let uri = json!({ "scheme": "file", "path": dir.join(file) });
        match workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("_workbench.colorizeTextMateTokens", vec![uri], window, cx)) {
            Outcome::Ready(result) => result,
            Outcome::Pending(_) => panic!("answers at once"),
        }
    };
    assert!(colorize("a.ts").unwrap()["tokenizeTime"].as_f64().unwrap() >= 0.);
    assert_eq!(colorize("a.txt").unwrap_err()["message"], "Cannot resolve tokenizer for language plaintext");
    let missing = colorize("missing.ts").unwrap_err();
    assert!(missing["message"].as_str().unwrap().starts_with("Cannot resolve text model for resource file:///"), "{missing}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// rscode#370, coreCommands.ts `registerOverwritableCommand`: with an extension's `type` on top, as VSCodeVim's, typed
/// text goes to the extension alone, and its `default:type` runs the editor's own typing, not the extension's again.
#[gpui::test]
fn an_extension_that_overrides_type_types_through_default_type(cx: &mut TestAppContext) {
    let (workbench, cx, host, _) = open(cx, "default-type", "");
    let request = |method: &str, args: serde_json::Value, cx: &mut gpui::VisualTestContext| {
        let request = ForwardedRequest { req: 1, proxy: "MainThreadCommands", method: method.into(), args: args.as_array().unwrap().clone() };
        let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.handle_host_request(request, window, cx));
        cx.run_until_parked();
        outcome
    };
    let lines = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().lines.clone());
    let forwarded = || host.try_iter().filter(|message| message.method == "$executeContributedCommand").map(|message| message.args).collect::<Vec<_>>();

    drop(request("$registerCommand", json!(["type"]), cx));
    workbench.update_in(cx, |workbench, window, cx| workbench.replace_text_in_range(None, "h", window, cx));
    cx.run_until_parked();
    assert_eq!(forwarded(), [vec![json!("type"), json!({ "text": "h" })]]);
    assert_eq!(lines(cx), [""], "the extension decides what the key does");

    drop(request("$executeCommand", json!(["default:type", [{ "text": "h" }], false]), cx));
    assert_eq!(lines(cx), ["h"]);
    assert!(forwarded().is_empty(), "the extension's `type` does not run again");
}

/// sidebarActions.ts `FocusSideBarAction` (ctrl+0): a hidden primary side bar is shown, preserving the active Search view.
#[gpui::test]
fn focus_side_bar_shows_the_hidden_side_bar(cx: &mut TestAppContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let extensions = exthost::scan::scan_builtin_extensions(&app_root.join("extensions")).unwrap();
    let theme = load_theme(&extensions, "Dark Modern").unwrap();
    let (sender, _messages) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&extensions), crate::default_settings(), HostSync::new(sender), cx));
    workbench.update_in(cx, |workbench, window, cx| {
        drop(workbench.execute_command("workbench.view.search", Vec::new(), window, cx));
        window.focus(&workbench.editor_focus, cx);
    });
    workbench.update(cx, |workbench, cx| workbench.set_part_hidden(crate::workbench::layout::Part::SideBar, true, cx));
    assert!(!workbench.read_with(cx, |workbench, _| workbench.is_part_visible(crate::workbench::layout::Part::SideBar)));
    drop(workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("workbench.action.focusSideBar", Vec::new(), window, cx)));
    cx.run_until_parked();
    assert!(workbench.read_with(cx, |workbench, _| workbench.is_part_visible(crate::workbench::layout::Part::SideBar)));
    assert!(workbench.update_in(cx, |workbench, window, _| workbench.search.input(crate::workbench::search_view::SearchField::Query).focus.is_focused(window)));
}

/// coreCommands.ts `RevealLine` (rscode#1227): LaTeX Workshop's reverse SyncTeX and outline call
/// `revealLine({ lineNumber, at: 'center' })`. The line is 0-based, a number or a string, and the arguments are checked.
#[gpui::test]
fn reveal_line_scrolls_the_line_to_the_top_center_or_bottom(cx: &mut TestAppContext) {
    let text: String = (0..300).map(|line| format!("line {line}\n")).collect();
    let (workbench, cx, _, dir) = open(cx, "reveal-line", &text);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let reveal = |args: Vec<serde_json::Value>, cx: &mut gpui::VisualTestContext| {
        let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("revealLine", args, window, cx));
        let Outcome::Ready(result) = outcome else { panic!("answers at once") };
        workbench.read_with(cx, |workbench, _| {
            let lines = workbench.editors.active().unwrap().visible_lines(workbench.editors.viewport);
            result.map(|_| (lines.start, lines.end))
        })
    };
    // `_computeScrollTopToRevealRange` keeps the sticky scroll's lines (5) as context above and, less one, below.
    let (start, _) = reveal(vec![json!({ "lineNumber": 150, "at": "top" })], cx).unwrap();
    assert_eq!(start, 145, "at top, five lines of context above the line");
    let (start, end) = reveal(vec![json!({ "lineNumber": "200", "at": "center" })], cx).unwrap();
    assert!((start + end).abs_diff(2 * 200) <= 2, "at center: {start}..{end}");
    // At bottom: four lines of context and one more for the horizontal scrollbar under the line.
    let (_, end) = reveal(vec![json!({ "lineNumber": 100, "at": "bottom" })], cx).unwrap();
    assert!((100 + 5..=100 + 7).contains(&end), "at bottom: ..{end}");
    // The minimal scroll: a line already shown leaves the view where it is.
    assert_eq!(reveal(vec![json!({ "lineNumber": 99 })], cx).unwrap().1, end);
    // Past the end, the last line.
    assert_eq!(reveal(vec![json!({ "lineNumber": 10_000, "at": "top" })], cx).unwrap().1, 301);
    for args in [vec![], vec![json!({ "at": "top" })], vec![json!({ "lineNumber": 1, "at": 2 })], vec![json!(5)]] {
        assert!(reveal(args.clone(), cx).is_err(), "{args:?} fails the constraint");
    }
    let _ = std::fs::remove_dir_all(dir);
}
