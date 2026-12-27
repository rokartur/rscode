<#
.SYNOPSIS
  Builds Linux x64 and/or ARM64 RSCode REH server tarballs using Docker on Windows.
.DESCRIPTION
  Uses a persistent Docker volume (rscode-reh-build-cache) containing a clean Linux clone of
  microsoft/vscode tag 1.151.0 (no slow Windows drvfs mounts, no Windows node_modules conflicts),
  runs port/tools/build/build-reh inside a linux/amd64 builder container using VS Code's official
  glibc-2.28 / gcc-8.5.0 sysroots (so one tarball runs on Ubuntu 22.04 and Ubuntu 24.04),
  and writes rscode-reh-linux-<arch>-<version>.tar.gz + .sha256 to OutDir.
.EXAMPLE
  pwsh port/tools/build/build-reh-docker.ps1 -Arch both -OutDir dist-release
#>
[CmdletBinding()]
param(
    [ValidateSet('x64', 'arm64', 'both')]
    [string]$Arch = 'both',

    [string]$Commit = '',

    [ValidateSet('stable', 'insider')]
    [string]$Quality = 'stable',

    [string]$VsCodeTag = '1.151.0',

    [string]$OutDir = '',

    [string]$VolumeName = 'rscode-reh-build-cache',

    [switch]$Verify
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
if (-not $OutDir) {
    $OutDir = Join-Path $RepoRoot 'dist-release'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

if (-not $Commit) {
    $Commit = (git -C $RepoRoot rev-parse HEAD).Trim()
}
if ($Commit -notmatch '^[0-9a-fA-F]{7,40}$') {
    throw "Invalid commit SHA: $Commit"
}

$ImageTag = 'rscode-reh-builder:node24-bun'
$Dockerfile = @"
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git patch xz-utils tar gzip rsync python3 make g++ gcc \
    pkg-config libx11-dev libxkbfile-dev libsecret-1-dev libkrb5-dev \
    file unzip procps bzip2 \
    && rm -rf /var/lib/apt/lists/*
# Node 24 LTS (matches VS Code 1.151.0 remote/package.json nativeBuild.target 24.22.3)
# SHA-256 from https://nodejs.org/dist/v24.18.0/SHASUMS256.txt
RUN curl -fsSL https://nodejs.org/dist/v24.18.0/node-v24.18.0-linux-x64.tar.xz -o /tmp/node.tar.xz \
    && echo '55aa7153f9d88f28d765fcdad5ae6945b5c0f98a36881703817e4c450fa76742  /tmp/node.tar.xz' | sha256sum -c - \
    && tar -xJf /tmp/node.tar.xz -C /usr/local --strip-components=1 \
    && rm /tmp/node.tar.xz
# Bun 1.4.2, SHA-256 from the bun-linux-x64.zip GitHub release asset digest.
RUN curl -fsSL https://github.com/oven-sh/bun/releases/download/bun-v1.4.2/bun-linux-x64.zip -o /tmp/bun.zip \
    && echo '36368faef7527875d5ffa52e53cd48021741f2a83eb6208a8dd64068d422a913  /tmp/bun.zip' | sha256sum -c - \
    && unzip -p /tmp/bun.zip bun-linux-x64/bun > /usr/local/bin/bun \
    && chmod 755 /usr/local/bin/bun \
    && rm /tmp/bun.zip
WORKDIR /work
"@

$DockerfilePath = Join-Path $env:TEMP 'rscode-reh-builder.Dockerfile'
[System.IO.File]::WriteAllText($DockerfilePath, ($Dockerfile -replace "`r`n", "`n"), [System.Text.UTF8Encoding]::new($false))

Write-Host "[build-reh-docker] Building image $ImageTag..."
docker build --platform linux/amd64 -t $ImageTag -f $DockerfilePath $env:TEMP
if ($LASTEXITCODE -ne 0) { throw "docker build failed with exit code $LASTEXITCODE" }

$Arches = if ($Arch -eq 'both') { @('x64', 'arm64') } else { @($Arch) }
$ArchList = $Arches -join ' '

$InnerScript = @'
set -euo pipefail
git config --global --add safe.directory /repo
mkdir -p /cache/upstream /cache/target /out
if [ ! -f /cache/upstream/package.json ] || ! git -C /cache/upstream tag --points-at HEAD | grep -Fx -- "$VSCODE_TAG" >/dev/null; then
  echo "[container] Cloning microsoft/vscode tag $VSCODE_TAG into Docker volume..."
  rm -rf /cache/upstream
  git clone --branch "$VSCODE_TAG" --depth 1 https://github.com/microsoft/vscode.git /cache/upstream
fi
if [ ! -d /cache/upstream/node_modules ] || [ ! -f /cache/upstream/.git/dependencies-installed ]; then
  echo "[container] Installing root dependencies in /cache/upstream..."
  cd /cache/upstream
  VSCODE_SKIP_NODE_VERSION_CHECK=1 npx -y pnpm@12.26.0 install --frozen-lockfile
  touch /cache/upstream/.git/dependencies-installed
fi
export VERSION="$VSCODE_TAG"
export VSCODE_SRC=/cache/upstream
export CARGO_TARGET_DIR=/cache/target
export OUT=/out
export BUILD_COMMIT="$COMMIT"
export QUALITY="$QUALITY"
export VSCODE_SKIP_NODE_VERSION_CHECK=1
if [ "$QUALITY" = "insider" ]; then
  export PRERELEASE=1
fi
cd /repo
for arch in $ARCH_LIST; do
  echo "[container] === Building REH linux-$arch (commit=$COMMIT, quality=$QUALITY) ==="
  TARGET_ARCH="$arch" bun port/tools/build/build-reh
done
ls -lh /out/
'@

$InnerScriptPath = Join-Path $env:TEMP 'rscode-reh-inner.sh'
[System.IO.File]::WriteAllText($InnerScriptPath, ($InnerScript -replace "`r`n", "`n"), [System.Text.UTF8Encoding]::new($false))

Write-Host "[build-reh-docker] Running build for arch(es): $ArchList (commit=$Commit, quality=$Quality, out=$OutDir)"
docker run --rm --platform linux/amd64 `
    -v "${VolumeName}:/cache" `
    -v "${RepoRoot}:/repo:ro" `
    -v "${OutDir}:/out" `
    -v "${InnerScriptPath}:/inner.sh:ro" `
    -e "VSCODE_TAG=$VsCodeTag" `
    -e "COMMIT=$Commit" `
    -e "QUALITY=$Quality" `
    -e "ARCH_LIST=$ArchList" `
    $ImageTag bash /inner.sh
if ($LASTEXITCODE -ne 0) { throw "REH build container failed with exit code $LASTEXITCODE" }

if ($Verify) {
    $Release = (Get-Content (Join-Path $RepoRoot 'port\product.json') -Raw | ConvertFrom-Json).release
    foreach ($a in $Arches) {
        $TarName = "rscode-reh-linux-$a-$VsCodeTag.$Release.tar.gz"
        $Platform = if ($a -eq 'arm64') { 'linux/arm64' } else { 'linux/amd64' }
        foreach ($Img in @('ubuntu:22.04', 'ubuntu:24.04')) {
            Write-Host "[build-reh-docker] Verifying $TarName on $Img ($Platform)..."
            docker run --rm --platform $Platform `
                -v "${OutDir}:/out:ro" `
                -v "${RepoRoot}/port/tools/build/build-reh-verify.sh:/verify.sh:ro" `
                $Img bash /verify.sh "/out/$TarName" "$Commit"
            if ($LASTEXITCODE -ne 0) { throw "Verification failed for $TarName on $Img" }
        }
    }
}
Write-Host "[build-reh-docker] Done! Artifacts in $OutDir"
