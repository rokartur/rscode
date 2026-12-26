#!/usr/bin/env bash
# The Windows bin directory is on WSL's PATH when appendWindowsPath is enabled.
set -eu
self=$(readlink -f -- "$0")
exe="$(dirname "$self")/../$(basename "$self").exe"
export ELECTRON_RUN_AS_NODE=1
if [[ -n ${WSL_DISTRO_NAME:-} ]]; then
	export WSLENV="ELECTRON_RUN_AS_NODE/w${WSLENV:+:$WSLENV}"
	if (( $# <= 1 )) && [[ -d ${1:-.} ]]; then
		# Use the Linux path, including on custom drive mounts. Encode each
		# component as UTF-8 bytes before it reaches the Windows URI parser.
		CDPATH= cd -P -- "${1:-.}"
		encode() {
			local LC_ALL=C value=$1 i char
			for (( i=0; i<${#value}; i++ )); do
				char=${value:i:1}
				case "$char" in
					[a-zA-Z0-9._~/-]) printf '%s' "$char" ;;
					*) printf '%%%02X' "'$char" ;;
				esac
			done
		}
		set -- --folder-uri "vscode-remote://wsl+$(encode "$WSL_DISTRO_NAME")$(encode "$PWD")"
	fi
fi
# cli.rs is_cli_start recognizes this suffix and starts the desktop without waiting for it to close.
exec "$exe" resources/app/out/cli.js "$@"
