#!/usr/bin/env bash
# Verifies an RSCode REH .tar.gz tarball inside a target Linux environment (Ubuntu 22.04 / 24.04, amd64 / arm64).
# Checks:
#   1. Optional .sha256 verification
#   2. Single top-level directory containing bin/rscode-server (executable) and product.json
#   3. product.json commit, quality, release, serverApplicationName, serverDataFolderName
#   4. ldd check on bundled node binary and native .node modules (no "not found")
#   5. bin/rscode-server --version and --help execute cleanly
set -euo pipefail

ARCHIVE="${1:-}"
EXPECTED_COMMIT="${2:-}"
EXPECTED_APP_NAME="${3:-rscode-server}"
EXPECTED_DATA_DIR="${4:-.rscode-server}"

if [[ -z "$ARCHIVE" || ! -f "$ARCHIVE" ]]; then
  echo "Usage: $0 <archive.tar.gz> [expected-commit] [serverApplicationName] [serverDataFolderName]" >&2
  exit 2
fi

if [[ -f "${ARCHIVE}.sha256" ]]; then
  (cd "$(dirname "$ARCHIVE")" && sha256sum -c "$(basename "$ARCHIVE").sha256")
  echo "[ok] sha256 verified"
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "[info] OS: $(grep -E '^PRETTY_NAME=' /etc/os-release | cut -d= -f2- | tr -d '"') | arch: $(uname -m) | glibc: $(ldd --version 2>&1 | head -n1)"

TOP_DIRS="$(tar -tzf "$ARCHIVE" | sed 's|^\./||' | cut -d/ -f1 | sort -u)"
TOP_COUNT="$(printf '%s\n' "$TOP_DIRS" | sed '/^$/d' | wc -l)"
if [[ "$TOP_COUNT" -ne 1 ]]; then
  echo "[fail] Expected 1 top-level dir, got $TOP_COUNT: $TOP_DIRS" >&2
  exit 1
fi
TOP_DIR="$(printf '%s\n' "$TOP_DIRS" | head -n1)"
echo "[ok] single top-level directory: $TOP_DIR"

tar -xzf "$ARCHIVE" -C "$WORK"
SERVER_DIR="$WORK/$TOP_DIR"
SERVER_BIN="$SERVER_DIR/bin/$EXPECTED_APP_NAME"
PRODUCT_JSON="$SERVER_DIR/product.json"

if [[ ! -x "$SERVER_BIN" ]]; then
  echo "[fail] missing or non-executable launcher: $SERVER_BIN" >&2
  exit 1
fi
if [[ ! -f "$PRODUCT_JSON" ]]; then
  echo "[fail] missing product.json: $PRODUCT_JSON" >&2
  exit 1
fi
echo "[ok] launcher executable and product.json present"

for removed in copilot github-authentication microsoft-authentication prompt-basics tunnel-forwarding; do
  if [[ -d "$SERVER_DIR/extensions/$removed" ]]; then
    echo "[fail] removed built-in extension shipped: $removed" >&2
    exit 1
  fi
done
if [[ ! -d "$SERVER_DIR/extensions/git" ]]; then
  echo "[fail] required built-in extension missing: git" >&2
  exit 1
fi
echo "[ok] built-in extension filtering verified"

"$SERVER_DIR/node" -e '
const fs = require("fs");
const [productPath, expCommit, expApp, expData] = process.argv.slice(1);
const p = JSON.parse(fs.readFileSync(productPath, "utf8"));
if (!/^[0-9a-f]{7,40}$/i.test(p.commit || "")) throw new Error("invalid commit: " + p.commit);
if (expCommit && p.commit !== expCommit) throw new Error(`commit mismatch: ${p.commit} != ${expCommit}`);
if (p.serverApplicationName !== expApp) throw new Error(`serverApplicationName mismatch: ${p.serverApplicationName} != ${expApp}`);
if (p.serverDataFolderName !== expData) throw new Error(`serverDataFolderName mismatch: ${p.serverDataFolderName} != ${expData}`);
if (p.quality !== "stable" && p.quality !== "insider") throw new Error(`invalid quality: ${p.quality}`);
if (!Number.isInteger(p.release)) throw new Error(`invalid release: ${p.release}`);
console.log(`[ok] product.json: version=${p.version} release=${p.release} quality=${p.quality} commit=${p.commit} app=${p.serverApplicationName} data=${p.serverDataFolderName}`);
' "$PRODUCT_JSON" "$EXPECTED_COMMIT" "$EXPECTED_APP_NAME" "$EXPECTED_DATA_DIR"

echo "[info] ldd check on node and native ELF .node modules..."
LDD_FAIL=0
check_ldd() {
  local target="$1"
  local out
  if ! out="$(LC_ALL=C ldd "$target" 2>&1)" || [[ "$out" == *"not found"* || "$out" == *"not a dynamic executable"* ]]; then
    echo "[fail] ldd could not verify $target:" >&2
    printf '%s\n' "$out" >&2
    LDD_FAIL=1
  fi
}

check_ldd "$SERVER_DIR/node"
NODE_COUNT=0
while IFS= read -r -d '' f; do
  if head -c 4 "$f" | od -An -tx1 | grep -q '7f 45 4c 46'; then
    check_ldd "$f"
    NODE_COUNT=$((NODE_COUNT + 1))
  fi
done < <(find "$SERVER_DIR" -name '*.node' -not -path '*prebuilds*' -not -path '*extensions/node_modules/@parcel/watcher*' -print0)

if [[ "$LDD_FAIL" -ne 0 ]]; then
  exit 1
fi
echo "[ok] ldd passed for node + $NODE_COUNT ELF .node module(s)"

echo "[info] running $EXPECTED_APP_NAME --version"
"$SERVER_BIN" --version

echo "[info] running $EXPECTED_APP_NAME --help (first 15 lines)"
HELP_OUT="$("$SERVER_BIN" --help)"
printf '%s\n' "$HELP_OUT" | head -n 15
if ! printf '%s\n' "$HELP_OUT" | grep -q -- '--start-server'; then
  echo "[fail] --help output missing --start-server flag" >&2
  exit 1
fi
echo "[ok] --version and --help succeeded"
