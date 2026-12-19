# Agent harness performance

The native Agents window is an opt-in proposal. Build it from `native/` with `cargo gc build --locked -p app --features agents` and run `target/debug/rscode --agents <folder>`. A normal editor launch uses the standard window restoration settings.

A turn can include several model requests. The harness sends the result of each tool call back to the model and finishes when the assistant returns a message without tool calls. Measure that work separately from the [editor performance gates](performance.md#the-gates) for startup, rendering and memory.

## Read a trace

Set `RSCODE_AGENT_TRACE=1` before starting the agent. `native/crates/agent/src/harness/telemetry.rs::RunLog` writes to stderr only. The prefix gives elapsed milliseconds since `run_start`. Leave the variable unset for benchmarks so printing does not affect the samples.

- `server` and `mcp_connect_ms` measure each connection attempt after approval. A cache hit can defer this cost until the first call to that server.
- `model_round` counts requests from one in each loop. Its `duration_ms` includes streaming the response. A delegated loop starts its own count.
- `tool_name` and `duration_ms` measure dispatch. A delegated tool includes the worker's rounds, and a lazy MCP call includes its connection. Parallel reads overlap. Adding those durations would count some time twice.

Traces include server and tool names. Check those names before sharing a trace. Prompts, arguments, credentials and file contents stay out of the timing fields.

## Priorities

| Priority | Work | How to check it |
| --- | --- | --- |
| P0 | Lazy MCP connections | Compare a cold run with a warm run in the same workspace. A warm run that uses no external tools should make zero connections. |
| P0 | Offline replay tests | Replay one `read_file` turn. Check the approval, matching call ID, file body in the follow-up request and final assistant text. |
| P1 | Workspace search with `rg` | Compare ripgrep and the directory walk on the same tree. Check exclusions, match limits and cancellation before comparing elapsed time. |
| P1 | Parallel reads | Compare a batch of independent reads with serial execution. Bound concurrency, authorize before dispatch and preserve result order. |
| P1 | Subagent queue | Cap active workers. Measure queue wait separately from execution and check cancellation of queued work. |
| P2 | Benchmarks | Use fixed inputs and a release build. Report median and p95 time to first model request and full turn, with cold and warm runs separated. |
| P2 | Symbol search | `search_workspace` with `mode: "symbol"`: ctags JSON when installed, else rg definition patterns. Editor `#` symbols still use LSP via exthost; zoekt is not wired in the agent crate. |

## Comparing runs

The MCP schema cache lasts five minutes per server configuration and workspace in one process. For a cold sample, restart the process. For a warm sample, repeat the request immediately. After approval, `native/crates/agent/src/harness/loop.rs::ensure_mcp_client` connects a cached server on first use and refreshes its schemas.

For search, run the same query with and without `rg` on `PATH`. `native/crates/agent/src/workspace_search.rs::search` falls back to the directory walk if ripgrep is unavailable or fails. Record which path ran and keep the workspace revision fixed.

## Check a change

Run `port/tools/checks/cargo-test -p rscode-agent replay_turn_read_file` for the in-memory transport fixture and `port/tools/checks/cargo-test -p rscode-agent` for the full crate, including the loopback HTTP flows. The replay exercises the real approval and file-read paths without a network connection.
