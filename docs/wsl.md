# Open a WSL folder in RSCode

Use a Windows build of this branch with an installed WSL distribution and a matching Linux server. The Windows desktop handles the UI. The Linux server handles files, terminals and workspace extensions. No SSH daemon is required.

1. Check that `wsl.exe --list --quiet` lists your distribution. The initial target is Ubuntu 22.04 or 24.04 with standard WSL localhost forwarding.
2. Press **Ctrl+Shift+P**, run **WSL: Open Folder in WSL...** and select the distribution.
3. Browse from the Linux home directory and choose **Open This Folder**, or choose **Enter Linux Path...** and enter a path such as `~/projects/app`.
4. Allow the server to start in a distribution you trust. Check the remote indicator for its name.

**WSL: Connect to WSL** opens an empty remote window. **WSL: Reopen Folder in WSL** converts the current Windows folder using the distribution’s own drive mounts. It also recognizes `\\wsl.localhost\Ubuntu\home\user\project` and `\\wsl$\Ubuntu\home\user\project`. **WSL: Reopen Folder in Windows** returns a single folder to local mode.

Remote extensions use a separate in-memory secret store. The desktop file broker restricts remote requests to that server and its virtual file providers. Configure proxy credentials in Linux because the desktop does not supply them to the remote host. You may need to sign in again after a restart. Restarting the extension hosts replaces the WSL server and interrupts terminals running on it. Save your work first.

Turning off `remote.autoForwardPorts` stops automatic forwarding of detected ports. Extensions can still explicitly request a loopback forward. They can close only their own host’s forwards. Use the Ports view to manage manually forwarded ports.

From a WSL Bash terminal, run `rscode .`, `rscode --new-window .`, `rscode --wait .` or `rscode ~/projects/app`. This requires Windows interoperability and the Windows package’s `bin` directory on your WSL PATH. If another installation already supplies `rscode`, use the full path to this launcher.

From PowerShell, replace the distribution and path in this example with your own.

```powershell
rscode --folder-uri 'vscode-remote://wsl+Ubuntu/home/user/project'
```

## Get a matching test build

In the Windows GitHub Actions workflow, manually select the branch, leave signing off and enable **Bundle the Linux x64 WSL server in an unsigned test build**. The build checks the Linux server and packages it with the Windows desktop. Download the `win32-x64` artifact once the run succeeds. This option targets x64 WSL and is off by default.

For a local build, use the same Git commit for both halves. Rebuild the Linux server to include support for terminals that request a strict environment. From a Windows checkout with Docker running Linux containers, build the archive before running the normal Windows packaging step. The command below assumes the Windows release binary and extension host have already been built as in the Windows workflow.

```powershell
pwsh port/tools/build/build-reh-docker.ps1 -Arch x64 -Verify
$env:RSCODE_WSL_BUNDLE_DIR = (Resolve-Path dist-release).Path
bun port/tools/windows/package-windows
```

For an Insiders desktop, use `pwsh port/tools/build/build-reh-docker.ps1 -Arch x64 -Quality insider -Verify` in the first step and set `$env:PRERELEASE = "1"` before packaging the desktop. Stable and Insiders archives share the same filename, so keep their output directories separate.

For an existing package from the same commit, set `RSCODE_WSL_SERVER_DIR` to the absolute Windows directory containing the trusted archive and its `.sha256` sidecar before launching RSCode. Quit all RSCode windows first. This override takes priority over the bundled archive. Without either, the client looks for the archive on the matching official GitHub release. An ordinary desktop archive alone cannot supply a missing server. The official 1.151.0.6 release has no server archive.

The resolver selects x64 or ARM64 from Linux `uname -m` and installs into `~/.rscode-server/bin/<commit>-<quality>-<release>` so stable and Insiders builds can coexist in the same distribution. Select the matching architecture when building locally. Use only trusted builds. The checksum and metadata checks do not authenticate the publisher.

## Verify on Windows

With Bun installed, run the following from the repository root. Adjust the app directory and distribution name as needed. This starts a real server, verifies its commit, checks that an unauthenticated file read is rejected, and reads `/etc/os-release` with the connection token.

```powershell
bun extensions/builtin/wsl/tests/windows-smoke.js native/target/RSCode-win32-x64/resources/app Ubuntu
```

Then open a Linux folder in the UI, save an edit, search for the edit, and check `pwd` and `uname -s` in a new integrated terminal. Confirm the saved text from a separate WSL shell. Reopen the folder, switch back to Windows and verify that a local terminal uses the Windows environment. These UI checks are separate from the automated bootstrap test.
