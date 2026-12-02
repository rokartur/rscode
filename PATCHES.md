# Patches to upstream files

Every edit to an upstream-owned file is listed here. Keep each patch tiny, behind feature `harness`.
Review this list on every upstream sync.

| File | Lines | Purpose | Feature flag | Added |
|------|-------|---------|--------------|-------|
| `Cargo.toml` (workspace) | members list | register harness crates | none | YYYY-MM-DD |
| `crates/<app>/src/main.rs` | init call | call `harness_ui::init` | harness | YYYY-MM-DD |
| `assets/keymaps/default.json` | few entries | harness keybindings | none | YYYY-MM-DD |
| `assets/settings/default.json` | `harness` block | harness settings | none | YYYY-MM-DD |

## Rules

- No row, no upstream edit.
- Prefer hook or trait added once, then implemented in our crates.
- Remove row when patch is dropped.
