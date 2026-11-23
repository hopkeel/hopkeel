# Security policy

Hopkeel holds SSH keys, passwords and live sessions, so we take reports seriously.

## Reporting a vulnerability

Report vulnerabilities privately through GitHub Security Advisories: open the repository's
**Security** tab and choose **Report a vulnerability**
(<https://github.com/hopkeel/hopkeel/security/advisories/new>). Do not open a public issue, pull
request or discussion.

Include the Hopkeel version, your OS, the steps to reproduce, and what an attacker gains. Never
send real passwords, private keys, recovery keys or vault contents; use throwaway ones.

We will acknowledge the report, keep you updated while we work on a fix, and credit you in the
advisory unless you would rather not be named.

## Supported versions

Fixes go into the latest stable release and the latest beta. Older versions get no fixes:
update to receive them.

| Version | Supported |
|---|---|
| Latest stable (`vX.Y.Z`) | Yes |
| Latest beta (`vX.Y.Z-beta.N`) | Yes |
| Anything older | No |

## In scope

- The Hopkeel desktop app: the Rust core (`crates/`), the Tauri shell (`src-tauri/`) and the UI
  (`ui/`), including its IPC commands, capabilities and content security policy.
- Handling of secrets: sealing with the device and recovery keys, the master passphrase, the
  clipboard, logs and error messages.
- SSH behaviour: host key checking, authentication, jump chains, agent forwarding, tunnels and
  proxies, SFTP and editing remote files.
- Vaults and sync: signed changes, members and access, device pairing and revoking, invites,
  `hopkeel://` links, recovery, and what is sent to or got from a sync address.
- The release pipeline: build workflows, release assets, `SHA256SUMS` and updater manifests.

## Out of scope

- Vulnerabilities in the SSH servers, git hosts or proxies you connect to.
- Attacks that need an already compromised device or OS account.
- Warnings about unsigned macOS and Windows builds: code signing is not set up yet.
- Missing hardening without a demonstrated impact, and automated scanner output without a proof
  of concept.
