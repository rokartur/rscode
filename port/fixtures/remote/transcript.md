# transcript-management.bin

One management connection of the port's client (`remote::connection`) to the real server, recorded on 2026-12-09:
the raw upgrade, the handshake, the ipc ctx and `Initialize` both ways, one `remoteextensionsenvironment`
`getEnvironmentData` call and its answer, and the client's Disconnect. `cargo test -p remote transcript` replays it
(native/crates/remote/src/connection/tests/transcript.rs).

## Format

Units in the order they were complete on the wire. Each unit is its side (`C` client, `S` server), its length (u32
big endian), then its bytes: first the upgrade request or response up to and including `\r\n\r\n`, then whole
`PersistentProtocol` frames, 13-byte header included (`testing::transcript::Transcript`).

## Masked values

Every value that changes per connection or per build is replaced, everywhere it occurs, by a placeholder of the same
length (a name padded with `_`), so frame lengths and JSON stay the server's bytes:

| placeholder | value |
|---|---|
| `CONNECTION_TOKEN` | the server's connection token (a uuid; in `auth` and in the DTO's `connectionToken`) |
| `COMMIT` | the product commit (upgrade path, `connectionType`, the DTO's `appRoot` and `execPath`) |
| `RECONNECTION_TOKEN` | the client's reconnection token (upgrade query) |
| `NONCE` | `Sec-WebSocket-Key` |
| `ACCEPT` | `Sec-WebSocket-Accept` (the recording checks it is base64(sha1(key + GUID)) first, as the fake server computes it) |
| `CLIENT_SIGN_DATA` | the `data` of the client's `auth` |
| `SERVER_SIGN_DATA`, `SERVER_SIGNED_DATA` | the sign request's `data` (the client echoes it as `signedData`) and `signedData` |

Not masked, and not secret: the container's paths (`/home/test`, the server's data folder), the server's pid, the log
folder's timestamp and the performance marks. The recording fails if the token, the commit or the recording host's
`$HOME` is left in it. No key material: the fixture's key stays in the state dir `remote-fixture up` made.

## How it was recorded

    port/tools/build-reh                                  # this tree's server; commit = HEAD
    VSR_FIXTURE_DIR=<dir> port/tools/remote-fixture up    # prints <dir>/ssh_config
    port/tools/remote-fixture install-server <tarball>
    # Start it as open-remote-ssh 0.6.2's server-setup.sh does (default settings: no socket path, serverValidation
    # strict, no custom install path); the token is a fresh uuid in the token file:
    ssh -F <dir>/ssh_config vsr-test '~/.vsrustium-server/bin/<commit>/bin/vsrustium-server --start-server
        --host=127.0.0.1 --port=0 --connection-token-file ~/.vsrustium-server/.<commit>.token --telemetry-level off
        --enable-remote-auto-shutdown --accept-server-license-terms &> ~/.vsrustium-server/.<commit>.log &'
    # "Extension host agent listening on <port>" in the log; forward it:
    ssh -F <dir>/ssh_config -L 127.0.0.1:<p>:127.0.0.1:<port> vsr-test -N &
    REMOTE_RECORD=port/fixtures/remote/transcript-management.bin REMOTE_RECORD_PORT=<p> \
      REMOTE_RECORD_TOKEN=<token file's content> REMOTE_RECORD_COMMIT=<commit> \
      cargo test -p remote record_a_management_connection -- --ignored
    # then: kill the forward, remote-fixture down

The recording test (`record_a_management_connection_to_a_real_server`) wraps the TCP socket factory in
`testing::transcript::RecordingSocketFactory`, connects as `ssh-remote+vsr-test` with quality `stable`, masks and
writes the file. Without `REMOTE_RECORD` it does nothing. Record again when the server's protocol changes (a new
upstream tag); the replay test fails when the client's bytes no longer match the recording.
