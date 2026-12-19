#!/usr/bin/env bash
# Run after package-agent-preview.ts. Requires nfpm, mksquashfs and the Type 2 runtime.
set -euo pipefail
cd "$(dirname "$0")/../../../native/target"
export PATH="$PWD/agent-tools:$PATH"
runtime=${APPIMAGE_RUNTIME:-$PWD/agent-tools/runtime-x86_64}
work=$(mktemp -d "$PWD/installers.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
app=$work/AppDir
mkdir -p "$app/opt"
tar xzf RustCoderAgent-preview-linux-x64.tar.gz -C "$app/opt"
mv "$app/opt/RustCoderAgent-linux-x64" "$app/opt/rustcoderagent"
ln -s opt/rustcoderagent/rustcoderagent "$app/AppRun"
cp "$app/opt/rustcoderagent/rustcoderagent.png" "$app/rustcoderagent.png"
ln -s rustcoderagent.png "$app/.DirIcon"
printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=RustCoderAgent Preview' 'Exec=rustcoderagent %F' 'Icon=rustcoderagent' 'Terminal=false' 'Categories=Development;IDE;' 'StartupWMClass=rustcoderagent' > "$app/rustcoderagent.desktop"
# Fail closed if a host update introduces a symbol newer than our declared ABI.
for binary in "$app/opt/rustcoderagent/"{rustcoderagent,bun}; do
  versions=$(LC_ALL=C readelf --version-info "$binary")
  newest=$(printf '%s\n' "$versions" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
  if [[ -z $newest || $(printf '%s\n' GLIBC_2.39 "$newest" | sort -V | tail -1) != GLIBC_2.39 ]]; then
    printf 'Unexpected ABI for %s: %s; rebuild using build-agent-preview.sh\n' "$binary" "$newest" >&2
    exit 1
  fi
done
config=$PWD/../../port/tools/linux/agent-nfpm.yaml
# nFPM tree otherwise turns pnpm directory links into empty directories.
python3 - "$app" "$config" "$work/package.yaml" <<'PY'
import json, os, pathlib, sys
root, config, output = map(pathlib.Path, sys.argv[1:])
with output.open('w') as out:
    out.write(config.read_text())
    for p in sorted((root/'opt').rglob('*')):
        if p.is_symlink():
            target = os.readlink(p)
            if os.path.isabs(target) or not p.resolve().is_relative_to(root):
                raise ValueError(p)
            out.write('  - type: symlink\n    src: '+json.dumps(target)+'\n    dst: '+json.dumps('/'+str(p.relative_to(root)))+'\n')
            p.unlink()
PY
for format in rpm; do
  (cd "$work" && nfpm package -f package.yaml -p "$format" -t "$work/RustCoderAgent-preview-linux-x64.$format")
done
# Restore original links for the AppImage payload.
tar xzf RustCoderAgent-preview-linux-x64.tar.gz -C "$app/opt"
mv "$app/opt/rustcoderagent" "$work/no-links"
mv "$app/opt/RustCoderAgent-linux-x64" "$app/opt/rustcoderagent"
# Debian's tree packager normalizes directory symlinks; use native dpkg-deb.
debroot=$work/debian
mkdir -p "$debroot"/{DEBIAN,usr/bin,usr/share/applications,usr/share/pixmaps}
cp -a "$app/opt" "$debroot/"
ln -s /opt/rustcoderagent/rustcoderagent "$debroot/usr/bin/rustcoderagent"
cp "$app/rustcoderagent.desktop" "$debroot/usr/share/applications/"
cp "$app/rustcoderagent.png" "$debroot/usr/share/pixmaps/"
printf '%s\n' 'Package: rustcoderagent' 'Version: 1.151.0.3-2.preview' 'Architecture: amd64' 'Maintainer: RustCoderAgent contributors <noreply@github.com>' 'Depends: libc6 (>= 2.39), libwebkit2gtk-4.1-0, libxkbcommon-x11-0, libsqlite3-0, libvulkan1' 'Description: Native GPUI editor with OpenAI-compatible coding agents' > "$debroot/DEBIAN/control"
if command -v dpkg-deb >/dev/null; then
  dpkg-deb -Zgzip -z3 --root-owner-group -b "$debroot" "$work/RustCoderAgent-preview-linux-x64.deb"
else
  podman run --rm --network=none -v "$work:/build:Z" docker.io/library/ubuntu:26.04 dpkg-deb -Zgzip -z3 --root-owner-group -b /build/debian /build/RustCoderAgent-preview-linux-x64.deb
fi
image=$work/RustCoderAgent-preview-linux-x64.AppImage
mksquashfs "$app" "$work/payload.squashfs" -comp gzip -processors 6 -noappend -no-progress -all-root -no-xattrs
python3 - "$runtime" "$work/payload.squashfs" "$image" <<'PY'
import shutil, sys
with open(sys.argv[3], 'xb') as image:
    for part in sys.argv[1:3]:
        with open(part, 'rb') as source:
            shutil.copyfileobj(source, image)
PY
chmod +x "$image"
"$image" --appimage-extract-and-run --version
for ext in deb rpm AppImage; do mv "$work/RustCoderAgent-preview-linux-x64.$ext" .; done
sha256sum RustCoderAgent-preview-linux-x64.{deb,rpm,AppImage,tar.gz} > RustCoderAgent-preview-linux-x64.sha256
