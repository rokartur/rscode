set -eu
export PATH=/usr/local/bin:/usr/bin:/bin
case "$1" in
	windows) exec wslpath -w "$2" ;;
	drive) path=$(wslpath -u "$2") ;;
	linux)
		case "$2" in
			'~') path=$HOME ;;
			'~/'*) path=$HOME/${2#\~/} ;;
			/*) path=$2 ;;
			*) echo 'Enter an absolute Linux path or a path starting with ~/' >&2; exit 1 ;;
		esac ;;
	*) exit 2 ;;
esac
CDPATH='' cd -P "$path"
printf '%s\0' "$PWD"
if [ "$3" = list ]; then
	for name in ./*/ ./.[!.]*/ ./..?*/; do
		[ -d "$name" ] || continue
		name=${name#./}
		printf '%s\0' "${name%/}"
	done
fi
