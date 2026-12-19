#!/usr/bin/env bash
# Compile only the staged native extension-host modules, never the user's tree.
set -euo pipefail
root=$(realpath "$1")
image=localhost/rca-addons24
if ! podman image exists "$image"; then
  printf '%s\n' 'FROM docker.io/library/ubuntu:24.04' \
    'RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install --no-install-recommends -yqq node-gyp libnode-dev libkrb5-dev g++ make' |
    podman build -q -t "$image" -f -
fi
podman run --network=none --rm -v "$root:/stage:Z" "$image" bash -ec '
  cd /stage/resources/app/node_modules/.pnpm
  for dir in @vscode+spdlog@*/node_modules/@vscode/spdlog kerberos@*/node_modules/kerberos; do
    (
      cd "$dir"
      name=${dir##*/}
      # Debian node-gyp adds -lnode. Resolve N-API from the running Bun
      # process instead of loading a second JS runtime and incompatible libuv.
      node-gyp configure --nodedir=/usr
      python3 -c "import pathlib; [p.write_text(p.read_text().replace(\"-lnode\", \"\")) for p in pathlib.Path(\"build\").glob(\"*.target.mk\")]"
      make -C build -j4 BUILDTYPE=Release
      cp "build/Release/$name.node" /tmp/
      node-gyp clean
      mkdir -p build/Release
      mv "/tmp/$name.node" build/Release/
      /stage/bun -e "require(\"./build/Release/$name.node\")"
    )
  done
'
