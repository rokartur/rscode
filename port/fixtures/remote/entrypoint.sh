#!/bin/sh
# Installs the public key from $VSR_AUTHORIZED_KEY for user `test`, then runs sshd in the foreground.
set -eu
[ -n "${VSR_AUTHORIZED_KEY:-}" ] || { echo "VSR_AUTHORIZED_KEY is empty" >&2; exit 2; }
printf '%s\n' "$VSR_AUTHORIZED_KEY" > /home/test/.ssh/authorized_keys
chown test:test /home/test/.ssh/authorized_keys
chmod 600 /home/test/.ssh/authorized_keys
exec /usr/sbin/sshd -D -e
