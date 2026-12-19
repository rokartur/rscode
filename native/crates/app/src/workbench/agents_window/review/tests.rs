use super::*;

#[test]
fn keep_then_reject_respects_external_edits() {
    let root = std::env::temp_dir().join(format!("rsca-hunk-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("note.txt");
    let before = "one\r\nsame\r\nthree";
    let after = "ONE\r\nsame\r\nTHREE";
    let mut batch = Batch {
        id: "a".into(),
        root: root.clone(),
        turn: Instant::now(),
        index: 0,
        truncated: false,
        edits: vec![Checkpoint::new("note.txt".into(), Some(before.into()), after.into()).unwrap()],
    };
    let first = Preview::new(&batch, 0);
    assert_eq!(first.count(), 2);
    first.decide(&mut batch, 0, true, MAX_BYTES).unwrap();
    assert!(!first.matches_batch(&batch));
    let second = Preview::new(&batch, 0);
    std::fs::write(&path, "external").unwrap();
    assert!(second.decide(&mut batch, 0, false, MAX_BYTES).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
    std::fs::write(&path, after).unwrap();
    second.decide(&mut batch, 0, false, MAX_BYTES).unwrap();
    assert!(batch.edits.is_empty());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "ONE\r\nsame\r\nthree"
    );
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}
