use super::*;
use crate::input_box::Motion;

const INDENTATION: Indentation = Indentation { tab_size: 4, indent_size: None, insert_spaces: true };

fn insert(running: Option<InputSnippet>, input: &mut InputBox, template: &str) -> Option<InputSnippet> {
    InputSnippet::insert(running, input, &crate::editor::expand_snippet(template, "", true, INDENTATION, |_| None))
}

/// Types `text` char by char, as the keyboard does.
fn type_text(mut snippet: Option<InputSnippet>, input: &mut InputBox, text: &str) -> Option<InputSnippet> {
    for char in text.chars() {
        snippet = snippet.expect("a running session").follow(input, |input| input.insert(None, &char.to_string()));
    }
    snippet
}

#[test]
fn a_repeated_placeholder_takes_the_typed_text_and_one_undo_takes_it_back() {
    let mut input = InputBox::new("see ".into());
    input.selection = (4, 4);
    let snippet = insert(None, &mut input, "${1:name} and ${1:name}, ${2:end}");
    assert_eq!((input.value.as_str(), input.selected_text().as_str()), ("see name and name, end", "name"));
    let snippet = type_text(snippet, &mut input, "ab");
    assert_eq!((input.value.as_str(), input.selection), ("see ab and ab, end", (6, 6)));
    let snippet = snippet.unwrap().follow(&mut input, |input| input.delete(Motion::Left));
    assert_eq!(input.value, "see a and a, end");
    let snippet = snippet.unwrap().step(&mut input, true, INDENTATION);
    assert_eq!(input.selected_text(), "end");
    assert!(snippet.unwrap().step(&mut input, true, INDENTATION).is_none(), "the final stop at the end ends the session");
    input.undo(false);
    assert_eq!(input.value, "see ab and ab, end");
}

#[test]
fn leaving_a_placeholder_applies_its_transform() {
    let mut input = InputBox::default();
    let snippet = insert(None, &mut input, "${1/(.*)/${1:/upcase}/}-${2:b}-$0");
    let snippet = type_text(snippet, &mut input, "fix");
    assert_eq!(input.value, "fix-b-");
    let snippet = snippet.unwrap().step(&mut input, true, INDENTATION);
    assert_eq!((input.value.as_str(), input.selected_text().as_str()), ("FIX-b-", "b"));
    let snippet = snippet.unwrap().step(&mut input, false, INDENTATION);
    assert_eq!(input.selected_text(), "FIX");
    assert!(snippet.is_some());
}

#[test]
fn undoing_the_insert_moving_out_or_a_new_value_ends_the_session() {
    let start = |input: &mut InputBox| {
        input.set_value("one ".into());
        insert(None, input, "${1:a}\n${2:b}$0").expect("a session")
    };
    let mut input = InputBox::default();
    input.insert(None, "x");
    let snippet = start(&mut input);
    assert!(snippet.follow(&mut input, |input| input.undo(false)).is_none());
    assert_eq!(input.value, "one ");
    let snippet = start(&mut input);
    assert!(snippet.follow(&mut input, |input| input.move_caret(Motion::ValueStart, false)).is_none());
    let snippet = start(&mut input);
    input.set_value("set from elsewhere".into());
    assert!(snippet.step(&mut input, true, INDENTATION).is_none());
    assert_eq!(input.value, "set from elsewhere");
}

#[test]
fn a_snippet_inside_a_placeholder_joins_the_session() {
    let mut input = InputBox::default();
    let snippet = insert(None, &mut input, "f(${1:x}) ${2:y} $0");
    let snippet = insert(snippet, &mut input, "[${1:m}, ${2:n}]");
    assert_eq!((input.value.as_str(), input.selected_text().as_str()), ("f([m, n]) y ", "m"));
    let mut snippet = snippet;
    for next in ["n", "", "y"] {
        snippet = snippet.expect("a running session").step(&mut input, true, INDENTATION);
        assert_eq!(input.selected_text(), next);
    }
}

#[test]
fn undoing_an_edit_of_a_repeated_placeholder_keeps_the_snippet_session() {
    let mut input = InputBox::default();
    let snippet = insert(None, &mut input, "${1:name} and ${1:name}, ${2:end}");
    let snippet = type_text(snippet, &mut input, "ab");
    assert_eq!(input.value, "ab and ab, end");

    let snippet = snippet.expect("a running session").follow(&mut input, |input| input.undo(false));
    assert!(snippet.is_some(), "undoing the insert on a repeated placeholder must keep the session");
    assert_eq!(input.value, "a and a, end");

    let snippet = snippet.expect("a running session").follow(&mut input, |input| input.undo(false));
    assert!(snippet.is_some(), "undoing the selection replacement on a repeated placeholder must keep the session");
    assert_eq!(input.value, "name and name, end");

    let snippet = type_text(snippet, &mut input, "xy");
    assert_eq!(input.value, "xy and xy, end");
    let snippet = snippet.expect("a running session").step(&mut input, true, INDENTATION);
    assert_eq!(input.selected_text(), "end");
    assert!(snippet.is_some());

    // Undo and redo a delete on a repeated placeholder as well.
    let mut input = InputBox::default();
    let snippet = insert(None, &mut input, "${1:name} and ${1:name}, ${2:end}");
    let snippet = type_text(snippet, &mut input, "ab");
    let snippet = snippet.expect("a running session").follow(&mut input, |input| input.delete(Motion::Left));
    assert_eq!(input.value, "a and a, end");
    let snippet = snippet.expect("a running session").follow(&mut input, |input| input.undo(false));
    assert!(snippet.is_some());
    assert_eq!(input.value, "ab and ab, end");
    let snippet = snippet.expect("a running session").follow(&mut input, |input| input.undo(true));
    assert!(snippet.is_some(), "redoing the repeated placeholder edit must keep the session");
    assert_eq!(input.value, "a and a, end");
}

#[test]
fn choice_placeholder_shows_options_navigates_and_accepts() {
    let mut input = InputBox::default();
    let mut snippet = insert(None, &mut input, "${1|fix,feat,docs|}: ${2:summary}$0").expect("a session");
    assert_eq!(input.value, "fix: summary");
    assert_eq!(snippet.active_choice().map(|choice| (choice.options.as_slice(), choice.selected)), Some((&["fix".to_owned(), "feat".to_owned(), "docs".to_owned()][..], 0)));

    snippet.select_choice(1, true);
    assert_eq!(snippet.active_choice().unwrap().selected, 1);
    snippet.select_choice(-2, true);
    assert_eq!(snippet.active_choice().unwrap().selected, 2);
    snippet.select_choice(2, true);
    assert_eq!(snippet.active_choice().unwrap().selected, 1);

    snippet.hide_choice();
    assert!(snippet.active_choice().is_none());
    snippet.show_choice(&input.value);
    assert_eq!(snippet.active_choice().unwrap().selected, 0);

    let (range, option) = snippet.choice_replacement(&input, Some(1)).expect("a choice replacement");
    assert_eq!((range.clone(), option.as_str()), (0..3, "feat"));
    let snippet = snippet.follow(&mut input, |input| input.insert(Some(range), &option)).expect("still active");
    let snippet = snippet.step(&mut input, true, INDENTATION).expect("moved to summary");
    assert_eq!(input.value, "feat: summary");
    assert_eq!(input.selected_text(), "summary");
    assert!(snippet.active_choice().is_none());
}

#[test]
fn triggered_choice_matches_current_placeholder_text() {
    let mut input = InputBox::default();
    let snippet = insert(None, &mut input, "${1|fix,feat,docs|}$0").expect("a session");
    let mut snippet = snippet.follow(&mut input, |input| input.insert(Some(0..3), "do")).expect("still active");
    snippet.hide_choice();
    snippet.show_choice(&input.value);

    let choice = snippet.active_choice().expect("choice reopened");
    assert_eq!(choice.options, ["fix", "feat", "docs"]);
    assert_eq!(choice.selected, 2);

    let (range, option) = snippet.choice_replacement(&input, None).expect("matched replacement");
    assert_eq!((range.clone(), option.as_str()), (0..2, "docs"));
    let _ = snippet.follow(&mut input, |input| input.insert(Some(range), &option));
    assert_eq!(input.value, "docs");
}

#[gpui::test]
fn typing_in_debug_console_choice_suppresses_repl_suggest(cx: &mut gpui::TestAppContext) {
    let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(sender), cx));
    workbench.update_in(cx, |workbench, window, cx| {
        let mut session = crate::debug::session::Session::new("a".into(), 7, json!({ "type": "node", "name": "A", "request": "launch" }), json!({}), None, json!({}));
        session.capabilities = json!({ "supportsCompletionsRequest": true });
        session.initialized = true;
        workbench.debug.sessions = vec![session];
        workbench.debug.focus.session = Some("a".into());
        workbench.open_debug_console(true, window, cx);
        window.focus(&workbench.debug_console.input_focus, cx);
        let snippet = crate::editor::expand_snippet("${1|fix,feat,docs|}$0", "", true, INDENTATION, |_| None);
        workbench.insert_expanded_snippet(InputId::DebugConsole, &snippet, window, cx);
        _ = workbench.edit_input_box(InputId::DebugConsole, window, cx, |input| input.insert(None, "d"));
        _ = workbench.edit_input_box(InputId::DebugConsole, window, cx, |input| input.insert(None, "o"));
    });
    cx.run_until_parked();
    let completion_requests = receiver.try_iter().filter(|message| message.method == "$sendDAMessage" && message.args[1]["command"] == "completions").count();
    assert_eq!(completion_requests, 0, "active snippet choice must suppress REPL completion requests");
    workbench.read_with(cx, |workbench, _| {
        assert!(workbench.input_snippet(InputId::DebugConsole).and_then(InputSnippet::active_choice).is_some());
        assert!(workbench.debug_console.suggest.is_none());
        assert!(workbench.debug_console.suggest_request.is_none());
    });
}
