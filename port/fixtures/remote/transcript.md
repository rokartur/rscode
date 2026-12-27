# transcript-management.bin

This masked fixture from PR #277 contains a management connection to a Linux remote extension host server. Run `port/tools/checks/cargo-test -p remote replays_recorded_pr277_server_transcript` at the repository root to replay it offline.

Each unit starts with its side (`C` for client or `S` for server) and a big-endian 32-bit byte length. The payload is the complete HTTP upgrade request or response through `\r\n\r\n`, then one complete `PersistentProtocol` frame per unit including the 13-byte frame header.

In `native/crates/remote/src/management.rs`, `replays_recorded_pr277_server_transcript` sends the recorded server units over loopback. It discards the recorded client units and checks the live client's frame types and order, ignoring acknowledgements and keepalives. It also checks that the environment response reports Linux, a positive process ID and a nonempty home path. A change to client payload bytes alone can pass this test.

## Record a new transcript

Use a disposable Linux environment with the prerequisites for `port/tools/build/build-reh`. Run this Bash block from the repository root. It builds a stable server for the current architecture and runs its Node entry point on loopback with an isolated home. The existing fixture stays in place.

```bash
(
  set -euo pipefail
  umask 077
  work=$(mktemp -d /tmp/rscode-record.XXXXXXXX)
  trap 'if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi; rm -rf -- "$work"' EXIT
  export REMOTE_RECORD_COMMIT=$(git rev-parse HEAD)
  export REMOTE_RECORD_TOKEN_FILE="$work/token"
  export REMOTE_RECORD="$PWD/transcript-management.new"
  BUILD_COMMIT="$REMOTE_RECORD_COMMIT" QUALITY=stable PRERELEASE=0 OUT="$work" bun port/tools/build/build-reh
  mkdir "$work/server" "$work/home"
  tar -xzf "$work"/rscode-reh-linux-*.tar.gz --strip-components=1 -C "$work/server"
  cat /proc/sys/kernel/random/uuid > "$REMOTE_RECORD_TOKEN_FILE"
  HOME="$work/home" "$work/server/node" "$work/server/out/server-main.js" \
    --start-server --host=127.0.0.1 --port=0 --connection-token-file="$REMOTE_RECORD_TOKEN_FILE" \
    --server-data-dir="$work/data" --disable-telemetry --accept-server-license-terms > "$work/log" 2>&1 &
  pid=$!
  for attempt in {1..60}; do
    port=$(sed -n 's/.*Extension host agent listening on \([0-9]*\).*/\1/p' "$work/log")
    if [[ -n "$port" ]]; then break; fi
    kill -0 "$pid"
    sleep 1
  done
  REMOTE_RECORD_PORT="${port:?server failed to start}" port/tools/checks/cargo-test -p remote record_management --ignored
)
```

In `native/crates/remote/tests/record_management.rs`, `record_management` relays the port's management handshake, IPC initialization, `getEnvironmentData` and disconnect. It replaces each connection token, commit, reconnection token, upgrade nonce and acceptance value, and both sides' signing data with a label padded to the original byte length. It refuses to write the recording if it contains the recorder's home path or the output file already exists.

Review `strings transcript-management.new` for sensitive data before replacing the fixture. Paths from the disposable server, process IDs, timestamps and performance marks remain visible. After inspection, run `mv transcript-management.new port/fixtures/remote/transcript-management.bin` and rerun the offline test above.
