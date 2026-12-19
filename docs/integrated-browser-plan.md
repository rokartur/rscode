# Integrated agent browser — engineering plan

**Status:** draft (lead + Astra intent; CLI blocked on npm/registry shell)  
**Repo:** RustCoderAgent (GPUI native agent + RSCode port)  
**Goal:** Grok-like *integrated* browser automation: fast, token-efficient, visible in the IDE where possible.

## Recommendation (decisive)

**Do not re-port Electron `browserView` first.** Ship **Phase 0–1** using **[fast-playwright-mcp](https://github.com/tontoko/fast-playwright-mcp)** as the automation engine, plus **Simple Browser** for human-visible URL mirroring and **native transcript tool cards**. Revisit embedded CDP only if Phase 1 UX is still insufficient after 4–6 weeks.

**Why fast-playwright-mcp over `@playwright/mcp`:** same Playwright AX snapshots, plus adaptive 7-tool startup catalog (lower fixed MCP context), `expectation` / `browser_batch_execute` / diff snapshots (70–80% token reduction claims), host allowlisting and redaction — aligned with “fastest + optimized.” **Risk:** smaller fork; pin version and run upstream-compat matrix from their docs.

---

## Architecture options

| Option | What | Effort | Parity vs Grok | Fit RustCoderAgent |
|--------|------|--------|----------------|---------------------|
| **A** MCP only (headless Chromium via Playwright) | stdio MCP child; no editor tab | ~1 week | ~55% (tools yes, tab UX no) | **Today** (`runner.rs` + `mcp.rs`) |
| **B** A + Simple Browser mirror | On `browser_navigate` / first snapshot URL → `simpleBrowser.api.open` beside editor | +1–2 weeks | ~70% | Extension host already has Simple Browser |
| **C** Sidecar Chromium + CDP bridge | Dedicated browser process; optional sync URL to webview | +4–8 weeks | ~85% | New native/main-process work |
| **D** Full `browserView` re-port | Electron WebContentsView stack from RSCode uplift | +3–6 months | ~95% | **Poor fit** (GPUI, no shared process / playwright worker removed M17) |

**Target:** **B** as the integrated experience; **A** is the engine underneath.

---

## Phase roadmap

### P0 — Engine + config (3–5 days, DeepSeek)

1. **Default MCP template** for browser (user + workspace):
   ```json
   "fast-playwright": {
     "command": "npx",
     "args": [
       "-y", "@tontoko/fast-playwright-mcp@<pinned>",
       "--headless",
       "--tool-profile=adaptive"
     ]
   }
   ```
   - Add pinned version after local benchmark vs `@playwright/mcp`.
   - Document `PLAYWRIGHT_BROWSERS_PATH` / one-time `npx playwright install chromium`.
2. **MCP config paths** — `mcp.rs` today only loads `~/.cursor/mcp.json`; extend to `~/.grok/mcp.json`, workspace `.rscode/mcp.json` / `.vscode/mcp.json` (match `config::service` precedence).
3. **Connect UX** — optional **default browser MCP** in Agents settings (auto-select `fast-playwright` when present); honor **Bypass** for connect + tool calls (parity gap).
4. **Smoke test** — headless agent turn: navigate localhost fixture, snapshot, click (extend `native/crates/agent/tests/mcp_*` or port fixture).

**Files:** `native/crates/agent/src/mcp.rs`, `runner.rs`, `policy.rs`; `customize.rs`; ship example in `port/fixtures/mcp/fast-playwright.json`.

### P1 — Integrated UX (2–3 weeks, DeepSeek + Astra)

1. **URL mirror (Simple Browser)**  
   - When agent invokes `browser_navigate` / `browser_execute` with URL arg, exthost command opens Simple Browser in **Beside** column (reuse `simpleBrowser.api.open` pattern from `port/fixtures/extensions/simple-browser-pair`).
   - Track “agent browser URL” per session in `AgentsWindow` job state; don’t require CDP link — *visual* integration first.
2. **Transcript tool cards** (Grok-like)  
   - New `tool_cards.rs`: Read / Shell / **Browser** variants; browser rows show URL, snapshot excerpt, screenshot thumbnail optional.
   - Wire `last_tool` + MCP alias names (`mcp_0_browser_navigate`) in `activity.rs` → “Browsing …”.
3. **Customize → MCP tab**  
   - One-click “Enable browser automation” writes template to `~/.grok/mcp.json`.
   - Fix copy: MCP calls respect approval policy, not “always require approval.”

**Files:** `agents_window.rs` (`render_transcript`), `interaction.rs`, `activity.rs`, new `browser_mirror.rs`, exthost command bridge.

### P2 — Optimization (1–2 weeks, Astra policy + DeepSeek)

1. **Tool response shaping** — runner or MCP wrapper injects default `expectation` / `diffOptions` for repeat snapshot loops (fast-playwright-specific).
2. **`browser_batch_execute`** — document in system prompt slice for Agent mode only.
3. **Screenshot policy** — JPEG quality 60, maxWidth; only on user ask or explicit tool.
4. **Security** — host allowlist env in MCP args; AutoEdits: allow read-only `browser_query`; Ask/Bypass for `browser_execute` / `browser_run_code_unsafe`.

### P3 — Optional embedded CDP (only if needed)

- Spike: Playwright `launch` with `--remote-debugging-port` + webview showing same URL (view-only) OR evaluate `electron-browser-surface`-style sidecar **outside** GPUI.
- Not on critical path for “fastest.”

---

## fast-playwright-mcp — when / how

| Use | Config |
|-----|--------|
| Default agent browsing | `adaptive` profile + `includeSnapshot: true` on navigate/query only |
| Tight loops (click/type chains) | `browser_batch_execute` + `includeSnapshot: false` on intermediate steps |
| Long sessions | `diffOptions.enabled: true`, `format: minimal` |
| Vision/debug | `browser_screenshot` + `imageOptions: { format: jpeg, quality: 60, maxWidth: 1280 }` |
| Full tool surface | `--tool-profile=full` (debug only; higher context cost) |

**Benchmark gate (before pin):** token bytes per typical 5-step flow vs `@playwright/mcp`; cold start; CI `bun run benchmark:tools -- --check` from their repo.

---

## Security / approvals

- **Connect MCP:** respect `Approval::Bypass` (fix known gap).
- **Navigate:** allowlist http(s); block `file://` unless workspace-local fixture.
- **Destructive / RCE:** `browser_run_code_unsafe`, downloads, file upload → Ask unless Bypass + Agent mode.
- **Secrets:** rely on fast-playwright redaction; never paste credentials into navigate args in prompts.

---

## Test plan

1. Unit: MCP definitions merge (user + workspace paths).
2. Integration: stdio MCP mock or loopback HTML + one navigate/snapshot/click.
3. UI: ui-pair or headless screenshot — browser card + Simple Browser tab visible after navigate.
4. Policy: Bypass skips connect + navigate; Plan mode denies browser_execute.

---

## Parallel CLI ownership

| Track | Owner | Deliverable |
|-------|--------|-------------|
| MCP paths + Bypass | DeepSeek untrusted | PR 1 |
| fast-playwright template + pin | DeepSeek | PR 1 |
| Simple Browser mirror | DeepSeek | PR 2 |
| Tool cards + activity labels | Astra spec, DeepSeek impl | PR 2 |
| Security/approval matrix | Astra untrusted | review doc |

---

## Out of scope (for now)

- Re-port `workbench/contrib/browserView` / shared-process Playwright.
- `cursor-browser-bridge` (requires Cursor proprietary APIs).
- Bundling Node inside AppImage (use system `npx` + document Node 20+ dep).