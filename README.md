# Hopkeel

[![ci](https://github.com/hopkeel/hopkeel/actions/workflows/ci.yml/badge.svg)](https://github.com/hopkeel/hopkeel/actions/workflows/ci.yml)

An open-source desktop SSH client that keeps your hosts and keys in plain git repositories.

Hopkeel stores hosts, identities, keys and settings as small text files in a git repository, and
every change is its own commit. Passwords and private keys are encrypted before they are written.
There is no Hopkeel account and no vendor cloud: you sync through any git server you choose, or
not at all. A team vault is a shared git repository where every change is signed, so a change from
outside the team is refused. Hopkeel is built with Tauri 2, a Rust core and a React UI, and is
licensed under Apache-2.0.

![The Hosts tab](docs/images/hosts.png)

| | |
|---|---|
| ![A terminal session with the side rail](docs/images/terminal.png) | ![Files over SFTP with transfers](docs/images/files.png) |
| ![A team vault's activity, each change verified](docs/images/team-vault.png) | ![A Guacamole server's connections](docs/images/remote-desktop.png) |

The screenshots are rendered from the app's test data.

## Status

Hopkeel is early software (0.1). Linux is the platform it is developed and tested on, and CI runs
every check on Linux for each change. The release workflow also builds for macOS and Windows, but
the checks run there only when started by hand before a release, and the app has had little or no
hands-on use on those systems. Expect rough edges on macOS and Windows, and please report them.

## Features

### Personal vault and secrets

- Hosts, identities, SSH keys, folders and saved views are plain TOML files in a git repository,
  one file per item, one commit per change.
- Passwords and private keys are sealed with age to this device's key and to a printable recovery
  key. The device key is protected by your master passphrase and never enters a repository. A
  forgotten passphrase can be reset with the recovery key.
- Folders pass identity, jump route, environment and terminal settings down to their hosts. A host
  can override any value, and the editor shows where each value comes from.
- Keychain: generate, import, rename and re-protect SSH keys, install a public key on hosts, and
  rotate a key across the hosts that use it.
- Import from `~/.ssh/config`, and export hosts to an `ssh_config` file.

### Connections

- Jump chains through any number of bastions. Each hop is verified before the next is contacted.
- Strict host keys: an unknown key is shown with its fingerprint before you trust it, and a changed
  key blocks the connection. `~/.ssh/known_hosts` is honoured, hashed entries included.
- Sign in with a password, an SSH key (OpenSSH, PEM or PKCS#8), the SSH agent, keyboard-interactive
  (with one-time codes filled from the vault), or username only.
- Local, remote and dynamic (SOCKS) tunnels, saved per host, with live status.
- HTTP CONNECT and SOCKS5 proxies for the first hop of a route.
- Automatic reconnect with a visible countdown. Agent forwarding is off unless you turn it on.

### Terminal

- GPU-rendered terminal tabs with search, themes and a command palette (Ctrl+K).
- Split a tab into panes, and broadcast typing to several panes at once.
- Snippets with fill-in fields, and running one command on several hosts after a confirm.
- Run commands on connect, save session output, highlight keywords, and get a notice when a long
  command finishes.
- A side rail of cards for the session: host, login, route, tunnels and extension cards.

### Files over SFTP

- Browse the session's host beside the terminal. Uploads and downloads resume, and a name clash
  asks before anything is overwritten.
- Open a remote text file in your own editor; saving it syncs it back, and Hopkeel asks if the
  server's copy changed meanwhile.
- Drop files from your file manager to upload them (Linux only for now).

### Docker and Host Stats extensions

- Docker: containers, images, logs, inspect with values masked, and scoped clean-up.
- Host Stats: disk, memory, load and top processes.
- Both work on remote hosts and on this computer (Host Stats locally on Linux only). They run fixed
  programs, never a shell and never sudo, and you choose them per host in Settings.

### Team vaults

- Give a vault a sync address (any git server over SSH or HTTPS) and changes are sent and fetched
  in the background.
- Invite members. Admins add and remove people; every member can see and change everything in the
  vault. Pair and revoke devices.
- Every change is signed by the device that made it. A change from outside the team is refused and
  you are told why.
- Settle a conflict field by field, review incoming changes in a personal vault before you accept
  them, and recover access with your recovery key.
- Copy or move hosts between vaults, and show several vaults side by side.

### Remote desktop through Apache Guacamole (Beta)

Hopkeel can connect to an [Apache Guacamole](https://guacamole.apache.org/) server you already run
and open its connections in tabs. Connections, credentials and permissions stay on that server.

- RDP, VNC and SSH connections, in folders that mirror the server's connection groups.
- Sign in with a username and password, with a one-time code if the server asks for one, or with
  single sign-on (OpenID or SAML) such as Microsoft Entra ID.
- Clipboard sharing as the server allows it: both ways, one way, or off.
- Keyboard capture: Hopkeel's own shortcuts step aside and keys go to the remote desktop (press Esc
  twice to release it). On Linux, Hopkeel also asks the system for keys like the Windows key and
  Alt+Tab, but some desktops, GNOME among them, may still keep them.
- Full screen.
- Not yet supported: connection pools (balancing groups) and shared views.

## Install

Download the latest build from
[GitHub Releases](https://github.com/hopkeel/hopkeel/releases). Each release has:

| Platform | File | How to run |
|---|---|---|
| Linux | `.AppImage` | `chmod +x Hopkeel_*.AppImage`, then run it. |
| Linux (Debian, Ubuntu) | `.deb` | `sudo apt install ./Hopkeel_*.deb` |
| Linux (Fedora) | `.rpm` | `sudo dnf install ./Hopkeel-*.rpm` |
| macOS (Apple silicon and Intel) | `.dmg` (universal) | Open it and drag Hopkeel to Applications. |
| Windows | `-setup.exe` or `.msi` | Run the installer. |

The Linux builds need WebKitGTK 4.1 installed.

No build is code-signed yet, so macOS Gatekeeper and Windows SmartScreen will warn on first
launch. Check each download against the release's `SHA256SUMS`:

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

## Build from source

You need:

- Rust stable (`rust-toolchain.toml` pins the channel)
- Bun 1.4.4 (the package manager)
- Node 20 or later (Vite, Vitest and the Tauri CLI run on it)
- On Linux, the WebKitGTK 4.1 development packages: `libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`,
  `libayatana-appindicator3-dev` and `librsvg2-dev`

```sh
cd ui
bun install --frozen-lockfile
bun run build          # ui/dist must exist before any cargo build or test
bun run tauri dev      # run the app
bun run tauri build    # make the installers
cd .. && cargo test --workspace
```

## Security

Report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).

The webview's content security policy (`src-tauri/tauri.conf.json`) allows only the app's own
scripts, styles and images, and IPC. It allows no inline scripts. Its one relaxation is
`style-src 'unsafe-inline'`, because the terminal library creates `<style>` elements at runtime.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for setup, the checks a change must pass, and the
clean-room rule in [`CLEAN_ROOM.md`](CLEAN_ROOM.md).

Hopkeel is licensed under the [Apache License 2.0](LICENSE).
