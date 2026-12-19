#!/usr/bin/env bash
# Pass a clean Podman image with desktop libraries, Xvfb and software Vulkan, then deb or rpm.
set -euo pipefail
cd "$(dirname "$0")/../../../native/target"
case $2 in deb|rpm) ;; *) exit 2;; esac
podman run --rm --network=none --security-opt label=disable -v "$PWD/RustCoderAgent-preview-linux-x64.$2:/tmp/preview.$2:ro" "$1" bash -ec '
if test -f /tmp/preview.deb; then dpkg -i /tmp/preview.deb; else rpm -i --nosignature /tmp/preview.rpm; fi
rustcoderagent --version
test -x /opt/rustcoderagent/bun
test -f /opt/rustcoderagent/resources/app/product.json
test -f /usr/share/applications/rustcoderagent.desktop
export DISPLAY=:33 XDG_RUNTIME_DIR=/tmp/runtime-test
mkdir -m700 "$XDG_RUNTIME_DIR"
Xvfb :33 -screen 0 1240x900x24 -nolisten tcp &
for i in {1..100}; do test -S /tmp/.X11-unix/X33 && break; sleep .05; done
status=0
test -f /opt/rustcoderagent/resources/app/extensions/git/node_modules/which/package.json
bus=()
if command -v dbus-run-session; then bus=(dbus-run-session --); fi
set -o pipefail
timeout 10 "${bus[@]}" rustcoderagent --user-data-dir=/tmp/test-profile 2>&1 | tee /tmp/launch.log || status=$?
test "$status" = 124
grep -q "handshake done" /tmp/launch.log
if grep -Eq "GLIBC.*not found|undefined symbol|error while loading shared libraries|ERR_DLOPEN_FAILED" /tmp/launch.log; then exit 1; fi
if test -f /tmp/preview.deb; then dpkg -r rustcoderagent; else rpm -e rustcoderagent; fi
test ! -e /opt/rustcoderagent/rustcoderagent && test ! -L /usr/bin/rustcoderagent
'
