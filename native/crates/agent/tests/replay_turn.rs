mod support;

use rscode_agent::{
    provider::Provider,
    runner::{Run, Update},
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const CALL: &str = "call_read_1";
const BODY: &str = "sample file body";

static NEXT: AtomicUsize = AtomicUsize::new(0);

#[test]
fn replay_turn_read_file() {
    if !support::isolated() {
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "rscode_agent_replay_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("sample.txt"), BODY).unwrap();
    let workspace = root.clone();
    let run = Run::start_with_transport(
        Provider::new("https://replay.invalid", "fixture").unwrap(),
        vec![json!({"role":"user", "content":"Please read sample.txt"})],
        None,
        Some(workspace),
        None,
        None,
        Default::default(),
        vec![],
        None,
        |_, messages, tools, _, _, emit| match messages {
            [user]
                if user["role"] == "user"
                    && tools.iter().any(|t| t["function"]["name"] == "read_file") =>
            {
                Ok(json!({"role":"assistant", "tool_calls":[{
                    "id":CALL, "type":"function", "function":{
                        "name":"read_file", "arguments":r#"{"path":"sample.txt"}"#
                    }
                }]}))
            }
            [_, assistant, tool]
                if assistant["tool_calls"][0]["id"] == CALL
                    && tool["role"] == "tool"
                    && tool["tool_call_id"] == CALL =>
            {
                let result: Value =
                    serde_json::from_str(tool["content"].as_str().unwrap_or_default())
                        .map_err(|e| e.to_string())?;
                if result["content"] != BODY {
                    return Err("unexpected file body".into());
                }
                emit("Read it.");
                Ok(json!({"role":"assistant", "content":"Read it."}))
            }
            _ => Err("unexpected replay request".into()),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut approved = false;
    let mut text = String::new();
    let rows = loop {
        assert!(Instant::now() < deadline, "replay timed out");
        match run.poll() {
            Some(Update::Approval(name, args)) => {
                assert!(!approved);
                assert_eq!(name, "read_file");
                assert_eq!(args, json!({"path":"sample.txt"}));
                approved = true;
                run.approve(true);
            }
            Some(Update::Text(piece)) => text.push_str(&piece),
            Some(Update::Finished(result)) => break result.unwrap(),
            Some(other) => panic!("unexpected update: {other:?}"),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    };
    assert!(approved);
    assert_eq!(text, "Read it.");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["tool_calls"][0]["id"], CALL);
    assert_eq!(rows[1]["tool_call_id"], CALL);
    assert_eq!(rows[2], json!({"role":"assistant", "content":text}));
    let _ = std::fs::remove_dir_all(&root);
}
