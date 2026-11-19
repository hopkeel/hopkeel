#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
chmod 600 "$root"/tests/fixtures/sshd/keys/id_ed25519 "$root"/tests/fixtures/sshd/keys/id_ed25519_enc "$root"/tests/fixtures/sshd/hostkeys/*_ed25519 "$root"/tests/fixtures/sshd/hostkeys/*_ecdsa
# --wait blocks on the healthchecks of all five services and fails if any is unhealthy
docker compose -f "$root/tests/fixtures/sshd/compose.yml" up -d --build --wait --wait-timeout 60
