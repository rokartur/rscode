# Documents

[ARCHITECTURE.md](../ARCHITECTURE.md) is the map of the whole project. Read it first. Each file here goes one level deeper into one area, in the same style: what is where, why, the invariants, and what not to do. A file cites code as a path plus a symbol. If a cited path or symbol is gone, `bun port/tools/docs-check.ts` fails.

The state of the work, per upstream folder, is not here. It is in `port/ledger.md` and `port/ledger/`, with the decisions and measurements in `port/notes.md`.

## What exists

| File | Area |
|---|---|
| [workbench.md](workbench.md) | The `Workbench` entity, the grid of parts, part views, the path of a key and of a command, context keys. |
| [editor.md](editor.md) | The text model, cursors and edits, tokenization, how the editor view draws, what runs per frame. |
| [extension-host.md](extension-host.md) | The Node process, the protocol, the main-thread side in `exthost`, how state reaches the workbench. |
| [testing.md](testing.md) | Where tests live, the GPUI harness, upstream's tests, the comparison tools against the reference app, CI. |
| [memory-safety.md](memory-safety.md) | Where `unsafe` code is allowed, the inventory of every file that has it, how to add a block, and the checks that fail. |
| [performance.md](performance.md) | The budgets, the rules for hot paths, how to measure, and the gates that fail on a regression. |

## What is missing

These areas have only their section in ARCHITECTURE.md and the `//!` headers of their modules.

| Area | Start reading at | Note |
|---|---|---|
| Terminal | `app/src/terminal.rs` | The backend moves to libghostty-vt on another branch. Write this file after that lands. |
| Webviews | `app/src/webview.rs` | |
| Files, search and watchers | `files/src/lib.rs`, `search/src/text_search.rs` | |
| Settings, storage, profiles, keybinding tables | `config/src/service.rs`, `storage/src/lib.rs` | |
| Platform glue per OS | `app/src/power.rs` as a small example | Windows (M24) and Linux (M23) are in progress. |
| Extensions: scan, install, gallery, signatures | `exthost/src/extension_management.rs`, `exthost/src/gallery.rs` | |
| Debug, testing, SCM, notebooks | `app/src/debug.rs`, `app/src/testing.rs`, `app/src/scm.rs`, `app/src/notebook.rs` | |
| Packaging, signing, the update feed | `port/tools/package-app`, `app/src/update.rs` | `port/notes.md` has the feed format. |
| Accessibility | `app/src/workbench/accessibility.rs` | |
