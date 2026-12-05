#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
docker compose -f "$root/tests/fixtures/sshd/compose.yml" down -v
docker compose -f "$root/tests/fixtures/gitea/compose.yml" down -v
rm -rf "$root/tests/fixtures/gitea/state"
# Always: a no-op when the Guacamole stack was never started, and no leftovers when it was.
docker compose -f "$root/tests/fixtures/guacamole/compose.yml" down -v
