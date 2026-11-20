#!/bin/sh
set -eu
install -m 600 -o root /hostkeys/direct_ed25519 /etc/ssh/host_key
install -d -m 700 -o test -g test /home/test/.ssh
install -m 600 -o test -g test /keys/id_ed25519.pub /home/test/.ssh/authorized_keys
# 2241: stock config; 2242: the same with `Subsystem sftp /nonexistent/sftp-server`.
/usr/sbin/sshd -h /etc/ssh/host_key -p 2241 -E /var/log/stock.log
/usr/sbin/sshd -f /etc/ssh/missing.conf -h /etc/ssh/host_key -p 2242 -E /var/log/missing.log
exec tail -F /var/log/stock.log /var/log/missing.log
