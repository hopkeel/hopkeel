#!/bin/sh
# Ports and what each does to SFTP; the ITs in crates/hopline-core/tests/it_ssh.rs name them.
set -eu
install -m 600 -o root /hostkeys/direct_ed25519 /etc/ssh/host_key
mk() {
  port=$1; shift
  f=/etc/ssh/p$port.conf
  { echo "Port $port"; cat /etc/ssh/base.conf; for l in "$@"; do echo "$l"; done; } > "$f"
  /usr/sbin/sshd.pam -f "$f" -E "/var/log/p$port.log"
}
mk 2231                                                  # no Subsystem line
mk 2232 "Subsystem sftp /nonexistent/sftp-server"
mk 2233 "Subsystem sftp /usr/lib/ssh/sftp-server"        # external server: quiet `test`, chatty `chatty`
mk 2234 "Subsystem sftp /usr/lib/ssh/sftp-server" "ForceCommand /bin/echo forced-command-output"
mk 2235 "Subsystem sftp internal-sftp" "MaxSessions 1"
mk 2236 "Subsystem sftp /bin/false"                      # accepted, exit status 1, no data, close
exec tail -F /var/log/p2231.log /var/log/p2232.log /var/log/p2233.log /var/log/p2234.log /var/log/p2235.log /var/log/p2236.log
