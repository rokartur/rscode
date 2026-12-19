use std::{env, fs, process::Command};

use serde_json::json;

#[test]
#[ignore = "contacts the public Microsoft Learn MCP server"]
fn microsoft_learn() -> Result<(), String> {
    const CHILD: &str = "RSCODE_MCP_PUBLIC_CHILD";
    if env::var_os(CHILD).is_some() {
        let home = env::current_dir().unwrap();
        assert_eq!(env::var_os("HOME").as_deref(), Some(home.as_os_str()));
        fs::create_dir(home.join(".cursor")).unwrap();
        fs::write(
            home.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"learn":{"url":"https://learn.microsoft.com/api/mcp"}}}"#,
        )
        .unwrap();

        let mut client = rscode_agent::mcp::connect("learn", &home)?;
        let search = "microsoft_docs_search";
        assert!(client.tools().iter().any(|tool| tool["name"] == search));
        let docs = client.call(search, &json!({"query": "What is Azure Blob Storage?"}))?;
        assert!(docs.contains("learn.microsoft.com/"));
        return Ok(());
    }

    // Re-run only this test without inheriting user credentials or workspace state.
    let home = env::temp_dir().join(format!("mcp-public-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let status = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "microsoft_learn"])
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", &home)
        .current_dir(&home)
        .status();
    fs::remove_dir_all(home).unwrap();
    assert!(status.unwrap().success());
    Ok(())
}
