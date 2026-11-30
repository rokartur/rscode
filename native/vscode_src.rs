// The VS Code tree the port reads (milestone 22): $VSCODE_SRC (relative to the repo root), else upstream/.
// Included by the build scripts of app, diff, exthost and files, which export it as env!("VSCODE_SRC");
// port/tools/vscode-src.sh and port/tools/vscode-src.ts resolve it the same way.
fn emit_vscode_src() -> std::path::PathBuf {
    println!("cargo::rerun-if-env-changed=VSCODE_SRC");
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let src = repo.join(std::env::var_os("VSCODE_SRC").unwrap_or_else(|| "upstream".into()));
    let src = src.canonicalize().unwrap_or_else(|error| panic!("VSCODE_SRC {}: {error} (README.md: clone VS Code into upstream/)", src.display()));
    println!("cargo::rustc-env=VSCODE_SRC={}", src.display());
    src
}
