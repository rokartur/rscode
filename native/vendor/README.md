# Vendored crates

`gpui-fast/` holds GPUI crates from https://github.com/longbridge/gpui-fast at f0a91cf952678e4d205da1ec189b6d134e975bcd (base zed a36d4850f3c087bfef8a3552e2e15d72d97efdf4), the commit `native/Cargo.toml` depends on. `[patch."https://github.com/longbridge/gpui-fast"]` points every use of them, the port's and the other gpui-fast crates', at these copies (port/notes.md "GPUI on gpui-fast").

- `gpui-fast/crates/gpui`, `gpui_apple`, `gpui_linux`, `gpui_windows`: Apache-2.0 (`gpui-fast/LICENSE`, `gpui-fast/LICENSE-APACHE`, linked from each crate).
- `gpui-fast/assets/fonts`: the fonts the crates embed with `include_bytes!` (OFL, each folder's license file).
- `gpui-fast/Cargo.toml`: the workspace part of gpui-fast's root manifest, with its path dependencies turned into git dependencies at the same commit, except the vendored crates.

The first commit that added them is the unchanged copy, so `git log -p native/vendor/gpui-fast` shows only the port's changes. To sync, follow gpui-fast's `UPSTREAM` and `docs/upstream-sync.md`: copy the crates at the new commit, then reapply those changes.

The port's GPUI before milestone 26 was Wu (https://github.com/dstrml/wu at a3ced28), vendored in `wu/` until the move; its port commits are listed in port/notes.md "GPUI on gpui-fast".
