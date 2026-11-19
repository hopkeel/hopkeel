#!/bin/sh
# SOCKS5 on 1080 (no auth) and an HTTP CONNECT proxy on 8888 that tunnels to port 22 only.
set -eu
microsocks -i 0.0.0.0 -p 1080 &
exec tinyproxy -d -c /etc/tinyproxy.conf
