#!/usr/bin/env bash
# Provisions the running Gitea fixture: users priya and marco (marco a collaborator), one empty
# repo priya/vault, and an access token per user in ./state/<user>.token (gitignored).
# `setup.sh ca` instead (re)generates the checked-in fixture CA and server certificate.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [ "${1:-}" = ca ]; then
  cd "$here/ca"
  # Test-only PKI, valid 100 years; the CA key is not kept, nothing else is ever signed with it.
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 36500 \
    -subj "/CN=Hopkeel IT fixture CA" -keyout ca.key -out ca.pem \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign"
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=localhost" \
    -keyout server.key -out server.csr
  openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 36500 -out server.pem \
    -extfile <(printf "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
  rm -f ca.key ca.srl server.csr
  chmod 644 server.key
  exit 0
fi

dc=(docker compose -f "$here/compose.yml")
gitea() { "${dc[@]}" exec -T -u git gitea gitea "$@"; }
# Already provisioned (it-up.sh run twice without it-down.sh): nothing to do.
if gitea admin user list | grep -qw priya && [ -s "$here/state/priya.token" ]; then
  exit 0
fi
mkdir -p "$here/state"
for u in priya marco; do
  gitea admin user create --username "$u" --password "$u-it-password" --email "$u@example.invalid" \
    --must-change-password=false >/dev/null
  gitea admin user generate-access-token --username "$u" --token-name it \
    --scopes write:repository,write:user --raw >"$here/state/$u.token"
done
api() {
  curl -fsS --cacert "$here/ca/ca.pem" -H "Authorization: token $(cat "$here/state/priya.token")" \
    -H 'Content-Type: application/json' "$@" >/dev/null
}
api -X POST https://localhost:3443/api/v1/user/repos -d '{"name":"vault","private":true}'
api -X PUT https://localhost:3443/api/v1/repos/priya/vault/collaborators/marco -d '{"permission":"write"}'
# priya/guarded: main is protected with pushing off, so a push gets the server's refusal and its reason.
api -X POST https://localhost:3443/api/v1/user/repos -d '{"name":"guarded","private":true}'
api -X POST https://localhost:3443/api/v1/repos/priya/guarded/branch_protections \
  -d '{"rule_name":"main","enable_push":false}'
# priya/ro: marco may read but not write, so his push is refused for want of write access.
api -X POST https://localhost:3443/api/v1/user/repos -d '{"name":"ro","private":true}'
api -X PUT https://localhost:3443/api/v1/repos/priya/ro/collaborators/marco -d '{"permission":"read"}'
# priya/noforce: pushing main is allowed but replacing its history is not.
api -X POST https://localhost:3443/api/v1/user/repos -d '{"name":"noforce","private":true}'
api -X POST https://localhost:3443/api/v1/repos/priya/noforce/branch_protections \
  -d '{"rule_name":"main","enable_push":true,"enable_force_push":false}'
