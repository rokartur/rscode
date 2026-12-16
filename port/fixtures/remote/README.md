# Remote-SSH fixture

An sshd container (`vsr-sshd`) for the Remote-SSH end-to-end run (design/remote-ssh-p1.md §4). User `test`, home
`/home/test/proj` holds `a.txt`, `hello.txt` and `sub/c.txt`. Debian bookworm (glibc 2.36), so the REH tarball from
`port/tools/build-reh` (glibc 2.28 floor) runs in it. Needs docker; no sudo.

    port/tools/remote-fixture up                     # build image, make key + ssh config, start; prints the config path
    ssh -F <printed config> vsr-test ls -A /home/test/proj
    port/tools/remote-fixture install-server <reh.tar.gz>   # optional: pre-install the server (see below)
    port/tools/remote-fixture exec ls -A /home/test/proj    # docker exec as `test`; use it for e2e asserts
    port/tools/remote-fixture status
    port/tools/remote-fixture down

- **No key material is committed.** `up` generates an ed25519 pair into the state dir (`$VSR_FIXTURE_DIR`, default
  `$XDG_RUNTIME_DIR/vsr-remote-fixture`, else `$TMPDIR/vsr-remote-fixture-<uid>`; mode 700, key 600) and passes only the
  public key to the container. The same dir holds `ssh_config` (Host alias `vsr-test`, HostName 127.0.0.1, the mapped
  port, `IdentityFile`, a private `known_hosts`). `down` removes the container and the state dir.
- **Loopback only.** The container's port 22 is published on `127.0.0.1:<ephemeral>`, never `0.0.0.0`.
- **Server install.** open-remote-ssh (server-setup.sh) uses `<serverDataFolderName>/bin/<commit>` as `SERVER_DIR`,
  skips the download when `bin/<server app name>` exists there and the commit in `product.json` matches, and otherwise
  downloads the tarball and extracts it with `--strip-components 1`. `install-server` does that extraction ahead of
  time, taking the commit, data folder and app name from the tarball's own `product.json`, so it only works when they
  equal what the client asks for (the app's `product.json` commit and `serverDataFolderName`). Without it, point
  `remote.SSH.serverDownloadUrlTemplate` at a URL the container can reach.
- `exec` runs as `test`; set `VSR_FIXTURE_USER=root` for root.
- `transcript-management.bin`: a recorded management connection to the real server, replayed by `cargo test -p remote
  transcript` (how it was recorded and what is masked: `transcript.md`).
