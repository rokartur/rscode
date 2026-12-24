use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::workbench::goto_symbol::tests::{answer, open, run};

fn range(line: usize, start: usize, end: usize) -> Value {
    json!({ "startLineNumber": line, "startColumn": start, "endLineNumber": line, "endColumn": end })
}

/// Answers the pending `$provideDocumentHighlights` calls in the order sent, one answer each.
fn answer_each(receiver: &std::sync::mpsc::Receiver<crate::host_sync::HostMessage>, answers: Vec<Value>, cx: &mut gpui::VisualTestContext) {
    let calls: Vec<_> = receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").collect();
    assert_eq!(calls.len(), answers.len());
    for (call, answer) in calls.into_iter().zip(answers) {
        let _ = call.reply.expect("a call").send(Ok(answer));
    }
    cx.run_until_parked();
}

fn highlights(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> Vec<(usize, Range<usize>)> {
    workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().highlights.clone())
}

/// wordHighlighter.ts `_run` without text focus and without a query: a cursor moved from elsewhere (the Outline, a
/// tree) highlights nothing; with the focus back the word under it is highlighted.
#[gpui::test]
fn a_cursor_moved_without_text_focus_highlights_nothing(cx: &mut TestAppContext) {
    let (workbench, cx, _, _) = open(cx, "highlights-focus", "foo\n\nfoo\n");
    run(&workbench, cx, "cursorDown");
    assert!(highlights(&workbench, cx).is_empty(), "no word on the empty line");
    workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.explorer.focus, cx));
    cx.run_until_parked();
    run(&workbench, cx, "cursorDown");
    assert!(highlights(&workbench, cx).is_empty());
    workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.editor_focus, cx));
    cx.run_until_parked();
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (2, 0..3)]);
}

/// wordHighlighter.ts `createWordHighlighterIfPossible`, end to end in the workbench: with
/// `editor.occurrencesHighlight: "off"` a cursor move highlights nothing, no provider is asked and the trigger
/// action does nothing; back at `singleFile` the word under the cursor is highlighted again.
#[gpui::test]
fn occurrences_highlight_off_highlights_nothing_in_the_workbench(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-off", "foo\nbar foo\nfoo\n");
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 4..7), (2, 0..3)]);
    // The same file in an inactive split group shows the occurrences too, and loses them with the active one.
    let beside = workbench.read_with(cx, |workbench, _| crate::host_sync::snapshot_id(workbench.editors.active().unwrap()));
    run(&workbench, cx, "workbench.action.splitEditorRight");
    let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown(cx), [3, 3], "both groups highlight the word");
    fn set(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext, value: &str) {
        let value = json!(value);
        workbench.update(cx, |workbench, cx| {
            let before = workbench.model_creation_options();
            let change = workbench.settings.lock().unwrap().update_value("editor.occurrencesHighlight", Some(&value), config::service::Target::User, None, &[]).unwrap();
            workbench.configuration_changed(&change, before, cx);
        });
    }
    set(&workbench, cx, "off");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    // The setting handler suppresses every editor at once, the inactive split among them: a host selection
    // there, before the render sweep, runs no textual scan and writes no highlights.
    let scans = crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get);
    let selection = json!([{ "selectionStartLineNumber": 2, "selectionStartColumn": 1, "positionLineNumber": 2, "positionColumn": 1 }]);
    workbench.update_in(cx, |workbench, window, cx| workbench.answer_host_request("MainThreadTextEditors", "$trySetSelections", &[json!(beside), selection], window, cx)).unwrap();
    assert_eq!(crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get), scans, "no occurrence scan on the host selection in the inactive split after turning off");
    assert_eq!(shown(cx), [0, 0], "the host selection writes no highlights while off");
    // This cursor move in the active editor, before the render sweep, runs no textual scan either.
    let scans = crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get);
    run(&workbench, cx, "cursorDown");
    assert_eq!(crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get), scans, "no occurrence scan on the cursor move after turning off");
    assert!(highlights(&workbench, cx).is_empty());
    assert_eq!(shown(cx), [0, 0], "the inactive group keeps no stale highlights");
    // Splitting while `off` scans nothing: the new editor starts suppressed until the setting is applied.
    let scans = crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get);
    run(&workbench, cx, "workbench.action.splitEditorRight");
    assert_eq!(crate::editor::OCCURRENCE_SCANS.with(std::cell::Cell::get), scans, "no occurrence scan on split while off");
    assert_eq!(shown(cx), [0, 0, 0]);
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 0, "no provider is asked");
    run(&workbench, cx, "editor.action.wordHighlight.trigger");
    assert!(highlights(&workbench, cx).is_empty());
    set(&workbench, cx, "singleFile");
    cx.run_until_parked();
    // The setting change alone queries again, before any cursor move: the textual highlights are taken while
    // the provider answer is pending, so the query itself is what separates the change from the move below.
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 1, "the setting change queries the providers before the cursor moves");
    run(&workbench, cx, "cursorTop");
    answer(&receiver, "$provideDocumentHighlights", Value::Null, cx);
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 4..7), (2, 0..3)]);
}

/// Turning `editor.occurrencesHighlight` off clears an inactive group showing another file too, not only the
/// active editor's model: the same-model share never reaches it. Turning it back on restores that group's
/// highlights at the setting change, before the group is activated or its cursor moves.
#[gpui::test]
fn occurrences_highlight_off_clears_an_inactive_group_showing_another_file(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-off-other-file", "foo\nbar foo\nfoo\n");
    let inactive = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().model_id);
    run(&workbench, cx, "workbench.action.splitEditorRight");
    std::fs::write(dir.join("b.txt"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.txt"), true, window, cx));
    cx.run_until_parked();
    let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert!(shown(cx).contains(&3), "the inactive group still shows the first file's occurrences: {:?}", shown(cx));
    fn set(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext, value: &str) {
        let value = json!(value);
        workbench.update(cx, |workbench, cx| {
            let before = workbench.model_creation_options();
            let change = workbench.settings.lock().unwrap().update_value("editor.occurrencesHighlight", Some(&value), config::service::Target::User, None, &[]).unwrap();
            workbench.configuration_changed(&change, before, cx);
        });
    }
    set(&workbench, cx, "off");
    run(&workbench, cx, "cursorDown");
    assert!(shown(cx).iter().all(|count| *count == 0), "no group keeps highlights while off: {:?}", shown(cx));
    set(&workbench, cx, "singleFile");
    cx.run_until_parked();
    // The inactive editor itself, not the pinned copy of its file hidden in the active group.
    let restored = workbench.read_with(cx, |workbench, _| workbench.editors.other_groups.iter().flat_map(|group| &group.editors).find(|editor| editor.model_id == inactive).map(|editor| editor.highlights.len()));
    assert_eq!(restored, Some(3), "the inactive group highlights its word again at the setting change: {:?}", shown(cx));
}

/// The share cache must not keep a recipient's own highlights: an extension moving the cursor of the same file
/// in an inactive group to another word leaves that group drawing the active editor's occurrences again.
#[gpui::test]
fn a_host_selection_in_an_inactive_group_does_not_keep_its_own_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, _) = open(cx, "highlights-host-selection", "foo\nbar foo\nfoo\n");
    let beside = workbench.read_with(cx, |workbench, _| crate::host_sync::snapshot_id(workbench.editors.active().unwrap()));
    run(&workbench, cx, "workbench.action.splitEditorRight");
    let selection = json!([{ "selectionStartLineNumber": 2, "selectionStartColumn": 1, "positionLineNumber": 2, "positionColumn": 1 }]);
    workbench.update_in(cx, |workbench, window, cx| workbench.answer_host_request("MainThreadTextEditors", "$trySetSelections", &[json!(beside), selection], window, cx)).unwrap();
    cx.run_until_parked();
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.clone()).collect::<Vec<_>>());
    assert_eq!(shown, [[(0, 0..3), (1, 4..7), (2, 0..3)], [(0, 0..3), (1, 4..7), (2, 0..3)]], "both groups draw the active editor's occurrences");
}

/// The share cache must not keep a recipient's own highlights either: a selection in the same file's peek
/// editor computes its textual occurrences, and the next share puts the active editor's back.
#[gpui::test]
fn a_peek_selection_does_not_keep_its_own_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-peek-selection", "foo\nbar foo\nfoo\n");
    workbench.update(cx, |workbench, _| {
        let peek = &mut workbench.editors.show_in_peek_editor(crate::editor::PeekOwner::References, "file", &dir.join("a.txt"), || unreachable!("the model is open")).editor;
        peek.occurrences_highlight_off = false;
        workbench.share_highlights_with_model_editors();
        let peek = workbench.editors.peek_editor(crate::editor::PeekOwner::References).unwrap();
        assert_eq!(peek.highlights, [(0, 0..3), (1, 4..7), (2, 0..3)], "the peek editor draws the active editor's occurrences");
        let peek = &mut workbench.editors.peek_editors.iter_mut().find(|peek| peek.owner == crate::editor::PeekOwner::References).unwrap().editor;
        peek.set_selections(vec![Selection { anchor: Position::new(1, 0), head: Position::new(1, 0) }]);
        peek.refresh_highlights();
        assert_eq!(peek.highlights, [(1, 0..3)], "the peek selection computes its own textual occurrences");
        workbench.share_highlights_with_model_editors();
        let peek = workbench.editors.peek_editor(crate::editor::PeekOwner::References).unwrap();
        assert_eq!(peek.highlights, [(0, 0..3), (1, 4..7), (2, 0..3)], "the share replaces them with the active editor's occurrences again");
    });
}

/// While a provider query runs, the active editor's taken highlights are a temporary empty state: the same
/// file's enabled split keeps its own textual fallback instead of being stripped by the share, and the
/// declined answer restores both.
#[gpui::test]
fn a_pending_provider_query_does_not_strip_the_split_fallback(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-pending-split", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [0, 3], "the split keeps its fallback while the query runs: {shown:?}");
    answer(&receiver, "$provideDocumentHighlights", Value::Null, cx);
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [1, 1], "the declined answer restores the textual fallback in both: {shown:?}");
}

/// Switching the active model shares only with editors of that model: an inactive split of another file
/// keeps its own occurrences and never receives the new active file's positions.
#[gpui::test]
fn switching_the_active_model_does_not_share_into_another_file(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-switch-model", "foo\nbar foo\nfoo\n");
    let inactive = workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().model_id);
    run(&workbench, cx, "workbench.action.splitEditorRight");
    std::fs::write(dir.join("b.txt"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.txt"), true, window, cx));
    cx.run_until_parked();
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 0..3)], "the active file highlights its word");
    let kept = workbench.read_with(cx, |workbench, _| workbench.editors.other_groups.iter().flat_map(|group| &group.editors).find(|editor| editor.model_id == inactive).map(|editor| editor.highlights.clone()));
    assert_eq!(kept, Some(vec![(0, 0..3), (1, 4..7), (2, 0..3)]), "the inactive split keeps its own file's occurrences");
}

/// The recipient guard itself: a same-model recipient in an inactive group whose id the lookup resolves to
/// an editor of another file in the active group (an id outliving its model, as a peek editor's does across
/// files) reaches the share write, and the other file's editor must not receive the active positions.
#[gpui::test]
fn a_stale_recipient_id_does_not_write_into_another_file(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-stale-id", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    std::fs::write(dir.join("b.txt"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.txt"), true, window, cx));
    cx.run_until_parked();
    workbench.update(cx, |workbench, _| {
        let active = workbench.editors.active().unwrap();
        let model = active.model.clone();
        // The active group's other tab still shows the first file; its id becomes the stale one.
        let stale = workbench.editors.editors.iter().find(|editor| !std::rc::Rc::ptr_eq(&editor.model, &model)).unwrap().model_id;
        for editor in &mut workbench.editors.editors {
            if editor.model_id == stale {
                editor.highlights = vec![(2, 0..3)];
            }
        }
        // The inactive recipient shows the active model, so the share collects it, under the stale id.
        let recipient = workbench.editors.other_groups.iter_mut().flat_map(|group| &mut group.editors).next().unwrap();
        recipient.model = model;
        recipient.model_id = stale;
        recipient.highlights = vec![(1, 0..3)];
        workbench.document_highlights.shared = None;
        workbench.share_highlights_with_model_editors();
        let other = workbench.editors.editors.iter().find(|editor| editor.model_id == stale).unwrap();
        assert_eq!(other.highlights, [(2, 0..3)], "the other file's editor receives no positions through the stale id");
    });
}

/// Switching to a model no provider serves while a query is pending abandons that query: the inactive
/// split, which kept the previous cursor's published marks while the query ran, takes its own textual
/// occurrences again instead of keeping those marks for good.
#[gpui::test]
fn abandoning_a_pending_query_reconciles_the_inactive_split(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, dir) = open(cx, "highlights-abandon", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("plaintext")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    // Outside the published ranges: a move inside them would reuse the completed ranges and ask nothing.
    run(&workbench, cx, "cursorEnd");
    let pending: Vec<_> = receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").collect();
    assert_eq!(pending.len(), 1, "the move outside the ranges starts a new provider query");
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [0, 2], "the split keeps the published marks while the query runs: {shown:?}");
    std::fs::write(dir.join("b.md"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.md"), true, window, cx));
    cx.run_until_parked();
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 0..3)], "the new file highlights its word");
    let split = workbench.read_with(cx, |workbench, _| workbench.editors.other_groups.iter().flat_map(|group| &group.editors).next().map(|editor| editor.highlights.clone()));
    assert_eq!(split, Some(vec![(0, 0..3), (1, 4..7), (2, 0..3)]), "the split highlights its own word again, not the abandoned query's marks");
}

/// Switching from a pending query to a file whose language block turns `editor.occurrencesHighlight`
/// `off` abandons that query too: the inactive split of the first file, still enabled, takes its own
/// textual occurrences again instead of keeping the published marks, and the `off` file shows nothing.
#[gpui::test]
fn switching_to_an_off_file_reconciles_the_abandoned_split(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, dir) = open(cx, "highlights-abandon-off", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, cx| {
        workbench.language_features.register(REGISTER, vec![json!(9), json!("plaintext")]);
        let value = json!("off");
        let before = workbench.model_creation_options();
        let change = workbench.settings.lock().unwrap().update_value("editor.occurrencesHighlight", Some(&value), config::service::Target::User, None, &["markdown".to_string()]).unwrap();
        workbench.configuration_changed(&change, before, cx);
    });
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    run(&workbench, cx, "cursorEnd");
    let pending: Vec<_> = receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").collect();
    assert_eq!(pending.len(), 1, "the move outside the ranges starts a new provider query");
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [0, 2], "the split keeps the published marks while the query runs: {shown:?}");
    std::fs::write(dir.join("b.md"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.md"), true, window, cx));
    cx.run_until_parked();
    assert!(highlights(&workbench, cx).is_empty(), "the off file highlights nothing");
    let split = workbench.read_with(cx, |workbench, _| workbench.editors.other_groups.iter().flat_map(|group| &group.editors).next().map(|editor| editor.highlights.clone()));
    assert_eq!(split, Some(vec![(0, 0..3), (1, 4..7), (2, 0..3)]), "the split highlights its own word again, not the abandoned query's marks");
    drop(pending);
}

/// wordHighlighter.ts `onDidBlurEditorWidget` retires the query with the display: a provider reply that
/// arrives after the blur does not publish into the inactive same-model split, and the focus returning
/// highlights the word again.
#[gpui::test]
fn a_reply_after_the_blur_does_not_publish_into_the_split(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-blur-reply", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown(cx), [0, 3], "the split keeps its fallback while the query runs: {:?}", shown(cx));
    workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.explorer.focus, cx));
    cx.run_until_parked();
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    assert_eq!(shown(cx), [0, 0], "the blur clears both groups and the delayed reply publishes nothing: {:?}", shown(cx));
    workbench.update_in(cx, |workbench, window, cx| window.focus(&workbench.editor_focus, cx));
    cx.run_until_parked();
    // The returning focus starts a fresh provider query at the unchanged cursor on the second line's `bar`;
    // declining it restores that word's one textual occurrence in both groups.
    answer_each(&receiver, vec![Value::Null], cx);
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.clone()).collect::<Vec<_>>());
    assert_eq!(shown, [[(1, 0..3)], [(1, 0..3)]], "the focus returning highlights the word in both groups");
}

/// Turning `editor.occurrencesHighlight` `off` while a provider query runs suppresses its late reply on
/// both answer paths: neither the provider's marks nor the textual fallback are written before the next
/// render, and the query is retired so turning it back on asks again.
#[gpui::test]
fn a_reply_after_turning_off_writes_no_marks(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-off-reply", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 1, "the move starts a provider query");
    workbench.update(cx, |workbench, cx| {
        let value = json!("off");
        let before = workbench.model_creation_options();
        let change = workbench.settings.lock().unwrap().update_value("editor.occurrencesHighlight", Some(&value), config::service::Target::User, None, &[]).unwrap();
        workbench.configuration_changed(&change, before, cx);
        // The reply the pending query was waiting for, delivered before any render clears it.
        let key = workbench.document_highlights.key;
        assert!(key.is_some(), "the query is still pending");
        let model = workbench.document_highlights.model.clone().expect("the query recorded its model");
        workbench.document_highlights_answered(key, model.clone(), Some(vec![json!({ "range": range(1, 1, 4), "kind": 2 }), json!({ "range": range(3, 1, 4), "kind": 1 })]), vec![(1, 0..3)], cx);
        assert!(workbench.editors.active().unwrap().highlights.is_empty(), "the provider's marks are not written while off");
        assert!(workbench.document_highlights.ranges.is_empty(), "no ranges are stored for the share while off");
        assert!(workbench.document_highlights.key.is_none(), "the query is retired");
        // A declined answer writes no textual fallback either.
        workbench.document_highlights_answered(key, model, None, vec![(1, 0..3)], cx);
        assert!(workbench.editors.active().unwrap().highlights.is_empty(), "the textual fallback is not written while off");
    });
    cx.run_until_parked();
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [0, 0], "no group shows marks while off: {shown:?}");
}

/// Closing a quick input reports the focus return twice: the focus listener starts the provider query
/// and the delayed callback must not drop its key and ask the providers again for the same cursor.
#[gpui::test]
fn a_second_focus_return_keeps_the_pending_query(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-focus-return", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    let pending: Vec<_> = receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").collect();
    assert_eq!(pending.len(), 1, "the move starts a provider query");
    // The delayed focus-return callback, while that query is still pending.
    workbench.update(cx, |workbench, cx| {
        if workbench.occurrences_highlight_focus_returned()
            && let Some(editor) = workbench.editors.active_mut()
        {
            editor.refresh_highlights();
        }
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 0, "the same pending query is not asked again");
    for call in pending {
        let _ = call.reply.expect("a call").send(Ok(Value::Null));
    }
    cx.run_until_parked();
    let shown = workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown, [1, 1], "the pending answer still restores the textual fallback in both: {shown:?}");
}

/// Closing a quick input reports the focus return twice, and the first query can settle before the
/// delayed callback: a null answer within the delay restores the textual highlights, and the delayed
/// report must not drop the key and ask again, taking them away. After a blur the next focus return is
/// genuine and queries again.
#[gpui::test]
fn a_second_focus_return_after_a_null_answer_asks_nothing(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-focus-settled", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", Value::Null, cx);
    let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.len()).collect::<Vec<_>>());
    assert_eq!(shown(cx), [1, 1], "the null answer restores the textual fallback in both: {:?}", shown(cx));
    // The blur a quick input opening causes, then its close: the delayed callback is scheduled first
    // and captures the generation, the focus listener reports the return at once.
    workbench.update(cx, |workbench, _| {
        workbench.occurrences_highlight_blurred();
        workbench.editors.active_mut().unwrap().clear_highlights();
    });
    let generation = workbench.read_with(cx, |workbench, _| workbench.occurrences_highlight_return_generation());
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.occurrences_highlight_focus_returned(), "the focus return after a blur runs the query again");
        workbench.editors.active_mut().unwrap().refresh_highlights();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 1, "the focus return asks the providers");
    // The null answer settles before the delayed callback, restoring the textual highlights.
    workbench.update(cx, |workbench, cx| {
        let key = workbench.document_highlights.key;
        let model = workbench.document_highlights.model.clone().expect("the query recorded its model");
        workbench.document_highlights_answered(key, model, None, vec![(1, 0..3)], cx);
    });
    cx.run_until_parked();
    assert_eq!(shown(cx), [1, 1], "the settled null answer restores the textual fallback: {:?}", shown(cx));
    // The delayed callback, and a repeated report of the same return, repeat nothing.
    workbench.update(cx, |workbench, cx| {
        assert!(!workbench.occurrences_highlight_delayed_focus_returned(generation), "the delayed callback repeats no settled query");
        assert!(!workbench.occurrences_highlight_focus_returned(), "the same return is not handled twice");
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 0, "the settled query is not asked again");
    assert_eq!(shown(cx), [1, 1], "the textual highlights stay: {:?}", shown(cx));
    // A later genuine focus return, after another blur, queries again.
    workbench.update(cx, |workbench, _| {
        workbench.occurrences_highlight_blurred();
        workbench.editors.active_mut().unwrap().clear_highlights();
    });
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.occurrences_highlight_focus_returned(), "a genuine focus return after a blur is not deduplicated");
        workbench.editors.active_mut().unwrap().refresh_highlights();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(receiver.try_iter().filter(|message| message.method == "$provideDocumentHighlights").count(), 1, "the genuine return asks the providers again");
}

/// A peek editor keeps its id across files: a provider reply for the first file, arriving after the
/// peek switched to another file with the same version and cursor and before the next render, writes
/// neither its ranges nor its textual fallback into the new file. The pending state stays for the
/// render to reconcile the abandoned model's editors with.
#[gpui::test]
fn a_reply_for_the_previous_peek_file_writes_nothing_into_the_new_one(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-peek-switch", "foo\nbar foo\nfoo\n");
    std::fs::write(dir.join("b.txt"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.txt"), true, window, cx));
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| {
        // The query was asked for a.txt; the peek now shows b.txt under the same editor id, at the same
        // cursor, and b.txt highlights its own word.
        let previous = std::rc::Rc::downgrade(&workbench.editors.model("file", &dir.join("a.txt")).expect("a.txt is open").model);
        let peek = &mut workbench.editors.show_in_peek_editor(crate::editor::PeekOwner::References, "file", &dir.join("b.txt"), || unreachable!("the model is open")).editor;
        peek.occurrences_highlight_off = false;
        peek.set_selections(vec![Selection::caret(Position::new(1, 0))]);
        peek.refresh_highlights();
        assert_eq!(peek.highlights, [(0, 0..3), (1, 0..3)], "the peek highlights the new file's word");
        let key = Some((peek.model_id, peek.text_model().version_id, peek.selection().head));
        workbench.editors.drawn = Some(peek.model_id);
        workbench.document_highlights.key = key;
        workbench.document_highlights._request = Some(cx.spawn(async move |_, _| {}));
        workbench.document_highlights_answered(key, previous.clone(), Some(vec![json!({ "range": range(1, 1, 4), "kind": 2 }), json!({ "range": range(3, 1, 4), "kind": 1 })]), vec![(1, 4..7)], cx);
        let peek = workbench.editors.peek_editor(crate::editor::PeekOwner::References).unwrap();
        assert_eq!(peek.highlights, [(0, 0..3), (1, 0..3)], "the previous file's ranges are not written into the new file");
        assert!(workbench.document_highlights.ranges.is_empty(), "no ranges of the previous file are stored");
        assert!(workbench.document_highlights._request.is_some(), "the pending state stays for the render to reconcile");
        // A declined answer writes no textual fallback of the previous file either.
        workbench.document_highlights_answered(key, previous, None, vec![(1, 4..7)], cx);
        let peek = workbench.editors.peek_editor(crate::editor::PeekOwner::References).unwrap();
        assert_eq!(peek.highlights, [(0, 0..3), (1, 0..3)], "the previous file's textual fallback is not written either");
        workbench.document_highlights._request = None;
        workbench.editors.drawn = None;
    });
}

/// The stored provider ranges belong to the model they were answered for: switching to another file
/// whose cursor lies inside those coordinates does not write them into the new file.
#[gpui::test]
fn switching_the_model_does_not_write_the_old_ranges_into_the_new_file(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, dir) = open(cx, "highlights-switch-ranges", "foo\nbar foo\nfoo\n");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("plaintext")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (2, 0..3)]);
    std::fs::write(dir.join("b.md"), "baz\nbaz\n").unwrap();
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.md"), true, window, cx));
    cx.run_until_parked();
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 0..3)], "the new file shows its own occurrences, not the old file's ranges");
}

/// A language change retires a completed result of the old language: both languages keep highlighting
/// enabled and the editor, version and cursor are unchanged, so the provider is asked again and its new
/// answer replaces the old ranges in the active editor and the same-model split alike.
#[gpui::test]
fn a_language_change_retires_the_completed_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-language", "foo\nbar foo\nfoo\n");
    run(&workbench, cx, "workbench.action.splitEditorRight");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.all_tabs().map(|editor| editor.highlights.clone()).collect::<Vec<_>>());
    assert_eq!(shown(cx), [[(0, 0..3), (2, 0..3)], [(0, 0..3), (2, 0..3)]], "the old language's answer is shown in both groups");
    workbench.update(cx, |workbench, cx| {
        let (scheme, path) = {
            let document = workbench.editors.active().unwrap().document();
            (document.scheme.clone(), document.path.clone())
        };
        workbench.set_model_language(&scheme, &path, "markdown", cx);
    });
    cx.run_until_parked();
    // Exactly one new query: the language change asks the providers again at the unchanged cursor.
    answer_each(&receiver, vec![json!([{ "range": range(2, 5, 8), "kind": 1 }])], cx);
    assert_eq!(shown(cx), [[(1, 4..7)], [(1, 4..7)]], "the new language's answer replaces the old ranges in both groups");
}

/// wordHighlighter.ts with a provider: its occurrences replace the textual ones, Write drawn strong.
#[gpui::test]
fn a_document_highlight_provider_replaces_the_textual_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights", "foo\nbar foo\nfoo\n");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(3, 1, 4), "kind": 1 }]), cx);
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (2, 0..3)]);
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(workbench.word_highlight_colors(0, &(0..3)).0, workbench.theme.color("editor.wordHighlightStrongBackground"));
        assert_eq!(workbench.word_highlight_colors(2, &(0..3)).0, workbench.theme.color("editor.wordHighlightBackground"));
        let ruler_lines = |workbench: &Workbench| workbench.word_highlight_ruler_lines(workbench.editors.active().unwrap()).map(|(lines, _)| lines);
        assert_eq!(ruler_lines(workbench), [vec![], vec![(2, 2)], vec![(0, 0)]]);
    });
    // An editor whose highlights left the provider's list (one dropped) finds each kind by its range.
    workbench.update(cx, |workbench, _| {
        workbench.editors.active_mut().unwrap().highlights.remove(0);
        assert_eq!(workbench.word_highlight_ruler_lines(workbench.editors.active().unwrap()).map(|(lines, _)| lines), [vec![], vec![(2, 2)], vec![]]);
    });
}

/// wordHighlighter.test.ts "keeps the first answer when merging is disabled" and "an empty answer still stops the
/// default provider search": the first array in score order wins, even empty.
#[gpui::test]
fn the_first_answer_wins_and_an_empty_one_stops_the_textual_fallback(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-first", "foo\nbar foo\nfoo\n");
    workbench.update(cx, |workbench, _| {
        workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]);
        workbench.language_features.register(REGISTER, vec![json!(10), json!("plaintext")]);
    });
    run(&workbench, cx, "cursorDown");
    answer_each(&receiver, vec![json!([{ "range": range(3, 1, 4) }]), json!([{ "range": range(1, 1, 4) }])], cx);
    assert_eq!(highlights(&workbench, cx), [(2, 0..3)]);
    run(&workbench, cx, "cursorTop");
    answer_each(&receiver, vec![json!([]), json!([{ "range": range(1, 1, 4) }])], cx);
    assert!(highlights(&workbench, cx).is_empty());
}

/// "preserves textual fallback after a declined answer when merging is disabled": every provider answers null, so
/// the textual occurrences stay.
#[gpui::test]
fn declined_answers_keep_the_textual_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-declined", "foo\nbar foo\nfoo\n");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "cursorDown");
    answer(&receiver, "$provideDocumentHighlights", Value::Null, cx);
    assert_eq!(highlights(&workbench, cx), [(1, 0..3)]);
}

/// "queries different priorities concurrently and deduplicates ranges in provider order" and "does not use textual
/// fallback when a matching provider returns null": with `editor.occurrencesHighlightFromAllProviders` the answers
/// merge, and no answer leaves no highlights.
#[gpui::test]
fn merging_asks_every_provider_and_drops_duplicate_ranges(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-merge", "foo\nbar foo\nfoo\nbaz");
    workbench.update(cx, |workbench, _| {
        let value = json!(true);
        workbench.settings.lock().unwrap().update_value("editor.occurrencesHighlightFromAllProviders", Some(&value), config::service::Target::User, None, &[]).unwrap();
        workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]);
        workbench.language_features.register(REGISTER, vec![json!(10), json!("plaintext")]);
    });
    run(&workbench, cx, "cursorDown");
    answer_each(&receiver, vec![json!([{ "range": range(1, 1, 4) }, { "range": range(2, 5, 8) }]), json!([{ "range": range(2, 5, 8) }, { "range": range(3, 1, 4) }])], cx);
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 4..7), (2, 0..3)]);
    run(&workbench, cx, "cursorBottom");
    answer_each(&receiver, vec![Value::Null, Value::Null], cx);
    assert!(highlights(&workbench, cx).is_empty());
}

/// `_executeDocumentHighlights` without providers answers the textual occurrences, kind Text.
#[gpui::test]
fn execute_document_highlights_falls_back_to_the_textual_provider(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver, dir) = open(cx, "highlights-execute", "foo\nbar foo\n");
    let uri = json!({ "scheme": "file", "path": dir.join("a.txt").to_string_lossy() });
    let outcome = workbench.update_in(cx, |workbench, window, cx| workbench.execute_command("_executeDocumentHighlights", vec![uri, json!({ "lineNumber": 2, "column": 6 })], window, cx));
    cx.run_until_parked();
    let Outcome::Pending(mut result) = outcome else { panic!("the answer comes later") };
    let answer = result.try_recv().unwrap().unwrap().unwrap();
    assert_eq!(answer, json!([{ "range": range(1, 1, 4), "kind": 0 }, { "range": range(2, 5, 8), "kind": 0 }]));
}

fn cursor(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> (usize, usize) {
    workbench.read_with(cx, |workbench, _| {
        let head = workbench.editors.active().unwrap().selection().head;
        (head.line, head.column)
    })
}

/// wordHighlighter.ts `ctxHasWordHighlights` and `WordHighlightNavigationAction`: with the word under the cursor
/// highlighted, F7 moves to the start of the next highlight and Shift+F7 to the previous one, both wrapping; the screen
/// reader hears the line and the count. Without highlights the key is false and F7 does nothing.
#[gpui::test]
fn f7_and_shift_f7_go_through_the_word_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, _, dir) = open(cx, "highlights-navigation", "foo bar foo\n\nfoo\n");
    workbench.update_in(cx, |workbench, _, _| workbench.load_keybindings(crate::keybindings::default_keybindings(&[]), dir.join("keybindings.json")));
    cx.run_until_parked();
    let has_highlights = |cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, _| workbench.key_context(window)["hasWordHighlights"].clone());
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (0, 8..11), (2, 0..3)]);
    assert_eq!(has_highlights(cx), true);
    cx.simulate_keystrokes("f7");
    cx.run_until_parked();
    assert_eq!(cursor(&workbench, cx), (0, 8));
    let alert = workbench.read_with(cx, |workbench, _| workbench.accessibility.alert.clone().map(|(message, _)| message));
    assert_eq!(alert.as_deref(), Some("foo bar foo, 2 of 3 for 'foo'"));
    cx.simulate_keystrokes("f7");
    cx.run_until_parked();
    assert_eq!(cursor(&workbench, cx), (2, 0));
    cx.simulate_keystrokes("f7");
    cx.run_until_parked();
    assert_eq!(cursor(&workbench, cx), (0, 0), "wraps to the first");
    cx.simulate_keystrokes("shift-f7");
    cx.run_until_parked();
    assert_eq!(cursor(&workbench, cx), (2, 0), "wraps to the last");
    run(&workbench, cx, "editor.action.wordHighlight.prev");
    assert_eq!(cursor(&workbench, cx), (0, 8));
    run(&workbench, cx, "cursorTop");
    run(&workbench, cx, "cursorDown");
    assert!(highlights(&workbench, cx).is_empty(), "no word on the empty line");
    assert_eq!(has_highlights(cx), false);
    run(&workbench, cx, "editor.action.wordHighlight.next");
    assert_eq!(cursor(&workbench, cx), (1, 0));
}

/// `editor.action.wordHighlight.trigger` forces a fresh word highlight query at the active cursor.
#[gpui::test]
fn word_highlight_trigger_command_refreshes_highlights(cx: &mut TestAppContext) {
    let (workbench, cx, receiver, _) = open(cx, "highlights-trigger", "foo\nbar foo\n");
    workbench.update(cx, |workbench, _| workbench.language_features.register(REGISTER, vec![json!(9), json!("*")]));
    run(&workbench, cx, "editor.action.wordHighlight.trigger");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(1, 1, 4), "kind": 2 }, { "range": range(2, 5, 8), "kind": 1 }]), cx);
    assert_eq!(highlights(&workbench, cx), [(0, 0..3), (1, 4..7)]);

    // Trigger again inside an existing highlight. The provider's new answer must replace the old ranges.
    run(&workbench, cx, "editor.action.wordHighlight.trigger");
    answer(&receiver, "$provideDocumentHighlights", json!([{ "range": range(2, 5, 8), "kind": 1 }]), cx);
    assert_eq!(highlights(&workbench, cx), [(1, 4..7)]);
}
