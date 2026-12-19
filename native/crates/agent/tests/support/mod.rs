use std::{env, fs, process::Command, thread};

/// Exercise the real per-run loaders without running personal hooks or changing
/// other test threads' environment. Each child runs just its named fixture.
pub fn isolated() -> bool {
    const CHILD: &str = "RSCODE_AGENT_FIXTURE";
    let current = thread::current();
    let name = current.name().expect("named integration test");
    if env::var(CHILD).as_deref() == Ok(name) {
        return true;
    }
    let home = env::temp_dir().join(format!("rscode-home-{}-{name}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--include-ignored"])
        .env(CHILD, name)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .output();
    fs::remove_dir_all(home).unwrap();
    let result = result.unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    false
}
