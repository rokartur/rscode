# Run by wsl.exe --exec /bin/sh -c. Arguments are data, never shell source.
set -eu
umask 077
user_path=$PATH
export PATH=/usr/local/bin:/usr/bin:/bin
action=$1
build=$2
root=$HOME/.rscode-server
dir=$root/bin/$build

case "$action" in
	probe)
		uname -m
		if [ -f "$dir/product.json" ]; then cat "$dir/product.json"; fi
		;;
	install)
		# The client checks the SHA-256 before sending the archive over stdin.
		mkdir -p "$root/bin"
		stage=$(mktemp -d "$root/bin/.install.XXXXXXXX")
		trap 'rm -rf -- "$stage"' EXIT
		tar -xzf - --strip-components=1 --no-same-owner -C "$stage"
		test -x "$stage/bin/rscode-server"
		test -x "$stage/node"
		test -f "$stage/out/server-main.js"
		printf '%s\n' "${stage##*/}"
		cat "$stage/product.json"
		trap - EXIT
		;;
	publish|discard)
		stage=$root/bin/$3
		trap 'rm -rf -- "$stage"' EXIT
		if [ "$action" = discard ]; then exit 0; fi
		# A second window may have finished installing the same build first.
		mv -T "$stage" "$dir" 2>/dev/null || test -x "$dir/bin/rscode-server"
		cat "$dir/product.json"
		;;
	start)
		# The token never appears in command arguments. The pipe also tracks the
		# client lifetime, including a Windows extension host crash.
		secret=$(mktemp "$root/.token.XXXXXXXX")
		trap 'rm -f -- "$secret"' EXIT
		IFS= read -r token
		printf %s "$token" >"$secret"
		# Start the same entry point as code-server-linux.sh directly so the
		# tracked pid is Node, not a launcher shell that can orphan the server.
		PATH="$user_path" "$dir/node" "$dir/out/server-main.js" --start-server --host=127.0.0.1 --port=0 \
			--connection-token-file="$secret" --server-data-dir="$root" \
			--disable-telemetry --disable-experiments --accept-server-license-terms \
			--enable-remote-auto-shutdown </dev/null &
		server=$!
		trap 'kill "$server" 2>/dev/null || true; exit' HUP INT TERM
		# A reader in the background needs stdin explicitly preserved by sh.
		exec 3<&0
		(while IFS= read -r _ <&3; do :; done; kill "$server" 2>/dev/null || true) &
		watcher=$!
		status=0
		wait "$server" || status=$?
		kill "$watcher" 2>/dev/null || true
		exit "$status"
		;;
	*) exit 2 ;;
esac
