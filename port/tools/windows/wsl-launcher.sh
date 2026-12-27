#!/usr/bin/env bash
# The Windows bin directory is on WSL's PATH when appendWindowsPath is enabled.
set -eu
self=$(readlink -f -- "$0")
exe="$(dirname "$self")/../$(basename "$self").exe"
export ELECTRON_RUN_AS_NODE=1
if [[ -n ${WSL_DISTRO_NAME:-} ]]; then
	export WSLENV="ELECTRON_RUN_AS_NODE/w${WSLENV:+:$WSLENV}"
	# Match argv.rs for folder-opening options. Leave other commands, explicit
	# authorities and ambiguous/multiple operands to the Windows CLI unchanged.
	if (( $# == 0 )); then set -- .; fi
	args=("$@")
	folder=-1
	for (( i=0; i<${#args[@]}; i++ )); do
		case "${args[i]}" in
			--new-window|--reuse-window|--wait|--verbose|--disable-extensions|--profile-temp|-n|-r|-w) ;;
			--profile|--locale|--user-data-dir|--extensions-dir|--disable-extension|--log)
				i=$((i+1))
				if (( i >= ${#args[@]} )); then folder=-1; break; fi ;;
			--)
				# A generated --folder-uri has to precede the end of options.
				if (( folder < 0 && i+2 == ${#args[@]} )); then
					args=("${args[@]:0:i}" "${args[i+1]}" --)
					folder=$i
				else
					folder=-1
				fi
				break ;;
			--remote=*|--folder-uri=*|--file-uri=*) folder=-1; break ;;
			--*=*) ;;
			-*) folder=-1; break ;;
			*)
				if (( folder >= 0 )); then folder=-1; break; fi
				folder=$i ;;
		esac
	done
	if (( folder >= 0 )) && [[ -d ${args[folder]} ]]; then
		# Use the Linux path, including on custom drive mounts. Encode each
		# component as UTF-8 bytes before it reaches the Windows URI parser.
		CDPATH= cd -P -- "${args[folder]}"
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
		uri="vscode-remote://wsl+$(encode "$WSL_DISTRO_NAME")$(encode "$PWD")"
		set -- "${args[@]:0:folder}" --folder-uri "$uri" "${args[@]:folder+1}"
	fi
fi
# cli.rs is_cli_start recognizes this suffix and starts the desktop without waiting for it to close.
exec "$exe" resources/app/out/cli.js "$@"
