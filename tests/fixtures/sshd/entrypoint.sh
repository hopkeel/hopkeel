#!/bin/sh
# SVC selects the pinned host key; sshd refuses keys it can't chmod, so copy off the bind mount.
set -eu
install -m 600 -o root "/hostkeys/${SVC}_ed25519" /etc/ssh/host_key
# Optional second host key (direct has an ECDSA one, to test pinned-type-first negotiation).
extra=""
if [ -f "/hostkeys/${SVC}_ecdsa" ]; then
  install -m 600 -o root "/hostkeys/${SVC}_ecdsa" /etc/ssh/host_key_ecdsa
  extra="-h /etc/ssh/host_key_ecdsa"
fi
install -d -m 700 -o test -g test /home/test/.ssh
cat /keys/id_ed25519.pub /keys/id_ed25519_enc.pub > /home/test/.ssh/authorized_keys
chown test:test /home/test/.ssh/authorized_keys && chmod 600 /home/test/.ssh/authorized_keys
install -d -m 700 -o otpkey -g otpkey /home/otpkey/.ssh
install -m 600 -o otpkey -g otpkey /keys/id_ed25519.pub /home/otpkey/.ssh/authorized_keys
# `keys`: key install and rotation tests rewrite this file, so no other test signs in as it.
install -d -m 700 -o keys -g keys /home/keys/.ssh
install -m 600 -o keys -g keys /keys/id_ed25519.pub /home/keys/.ssh/authorized_keys
install -d -m 700 -o git -g git /home/git/.ssh
install -m 600 -o git -g git /keys/id_ed25519.pub /home/git/.ssh/authorized_keys
# shellcheck disable=SC2086
exec /usr/sbin/sshd.pam -D -e $extra
