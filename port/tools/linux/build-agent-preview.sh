#!/usr/bin/env bash
# Use Noble's libm for the x86-64 preview. Newer build hosts otherwise bind
# several float functions to GLIBC_2.43 instead of the compatible old ABI.
set -euo pipefail
cd "$(dirname "$0")/../../../native"
export CARGO_TARGET_DIR=$PWD/target
tools=$CARGO_TARGET_DIR/agent-tools
mkdir -p "$tools"
export PATH="$tools:$PATH"
command -v bun >/dev/null || { printf 'Bun is required to package the preview.\n' >&2; exit 1; }
work=$(mktemp -d "$tools/noble.XXXXXXXX")
container=''
cleanup() {
  if [[ -n $container ]]; then podman rm "$container" >/dev/null; fi
  rm -rf "$work"
}
trap cleanup EXIT
container=$(podman create docker.io/library/ubuntu:24.04 true)
podman cp "$container:/usr/lib/x86_64-linux-gnu/libm.so.6" "$work/libm.so"
args=(-L "native=$work")
# The local Fedora build sandbox supplies development files outside /usr.
if [[ -d $tools/ssl3 && -d $tools/link-libs ]]; then
  export TMPDIR=$tools OPENSSL_DIR=$tools/ssl3 OPENSSL_STATIC=1
  export PKG_CONFIG_PATH="$tools/rpms/usr/lib64/pkgconfig:$tools/rpms/usr/share/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export LD_LIBRARY_PATH="$tools/link-libs:$tools/rpms/usr/lib64${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  args+=(-L "native=$tools/link-libs" -L "native=$tools/rpms/usr/lib64" -L "native=$tools/ssl3/lib" -l static=jitterentropy)
fi
export CARGO_PROFILE_DEV_DEBUG=0
cargo rustc -p app --bin rscode --message-format short "$@" -- "${args[@]}"
cd ..
bun port/tools/linux/package-agent-preview.ts
