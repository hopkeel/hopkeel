#!/bin/sh
# SVC selects the pinned host key; sshd refuses keys it can't chmod, so copy off the bind mount.
set -eu
install -m 600 -o root "/hostkeys/${SVC}_ed25519" /etc/ssh/host_key
install -d -m 700 -o test -g test /home/test/.ssh
cat /keys/id_ed25519.pub /keys/id_ed25519_enc.pub > /home/test/.ssh/authorized_keys
chown test:test /home/test/.ssh/authorized_keys && chmod 600 /home/test/.ssh/authorized_keys
exec /usr/sbin/sshd.pam -D -e
