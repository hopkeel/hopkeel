#!/bin/bash
# $1 picks the target: rdp (xrdp on 3389), vnc (TigerVNC display :1 on 5901) or ssh (sshd on 22).
set -euo pipefail
case "${1:-}" in
  rdp)
    rm -f /var/run/xrdp/*.pid
    /usr/sbin/xrdp-sesman
    exec /usr/sbin/xrdp --nodaemon
    ;;
  vnc)
    exec su desk -c 'exec vncserver :1 -fg -localhost no -SecurityTypes VncAuth -geometry 1280x800 -depth 24'
    ;;
  ssh)
    exec /usr/sbin/sshd -D -e
    ;;
  *)
    echo "usage: entrypoint.sh rdp|vnc|ssh" >&2
    exit 2
    ;;
esac
