# Hopkeel

An open-source SSH client built with Tauri 2, a Rust core crate and a React/TypeScript UI.

## What works (M1)

> Status: M1 is complete and tested headless on Linux (unit, Docker SSH integration, UI tests).
> It has not yet been run in a desktop window or built on Windows/macOS, so there are no
> screenshots yet.

- **Personal vault in git.** Hosts, identities, SSH keys, folder settings and saved views are
  plain TOML files, one per entity, and every change is its own git commit.
- **Encrypted secrets.** Passwords and private keys are sealed with age to this device's key and
  a printable recovery key. The device key is encrypted with your master passphrase and never
  enters a repository. A forgotten passphrase can be reset with the recovery key.
- **Folder inheritance.** Identity, jump route, environment and terminal settings inherit from
  parent folders; any host can override a value, and the editor shows where each one comes from.
- **Strict host keys.** Unknown keys are shown with fingerprint and randomart before you trust
  them; a changed key is a hard block. `~/.ssh/known_hosts` is honoured, hashed entries included.
- **Jump chains.** Connect through any number of bastions; each hop is verified before the next is
  contacted, shared hops are pooled, and a dropped bastion is reported by name.
- **Sign-in.** Password, SSH key (OpenSSH, PEM and PKCS#8, encrypted or not), SSH agent,
  keyboard-interactive, or username only (no authentication), trying none → agent →
  keyboard-interactive → password like OpenSSH does.
- **Terminal.** GPU-rendered terminal tabs with search, resize and flow control for large output.
  Font, size and theme come from the host or its nearest folder, taken when a session opens.
- **Hosts tab.** Folder tree, saved views (`#tag folder:prod is:connected`), recent and connected
  hosts, multi-select actions, and `~/.ssh/config` import.
- **Keychain.** Generate, import, rename and re-protect SSH keys; manage identities and saved host
  keys.
- **Command palette.** ⌘K (Ctrl+K, or Ctrl+Shift+K from a terminal) for hosts, actions and quick
  connect to `user@host:port`.

## What works (M2)

> Status: M2 code is complete and tested headless on Linux. The items in
> `docs/programmes/hopkeel/m2-closeout.md` still need a person at a desktop.

- **Files.** A Files view in the side pane browses the session's host over SFTP. Uploads and
  downloads run in a transfer strip, land atomically through a part file, and resume. A name
  clash asks you before anything is overwritten. Drop files from the OS file manager on Linux.
- **Edit in your editor.** Open a remote text file in your local editor and save to sync it back.
  If the server's copy changed meanwhile, Hopkeel asks instead of overwriting it. Only plain-text
  types open this way; anything else is downloaded.
- **Tunnels.** Local, remote and dynamic (SOCKS) forwards, saved per host and started from the
  host editor or the Tunnels tab, with live status and uptime.
- **Proxies.** The first connection of a route (the host, or its first jump) can go through an
  HTTP CONNECT or SOCKS5 proxy, with credentials sealed in the vault.
- **Reconnect and agent forwarding.** A dropped session retries with a visible countdown.
  Agent forwarding is off unless a host or folder turns it on.
- **Snippets and multi-host run.** Saved commands with fill-in fields; run one command on several
  hosts at once after a confirm that shows the command and every host.
- **Split panes and broadcast.** Split a tab into panes and type into several at once; broadcast
  sends what you type and paste to every selected pane, with a warning that this includes
  passwords. Snippets run in the focused pane only.
- **Extensions.** Built-in Docker (containers, images, logs, inspect with values masked, scoped
  clean-up) and Host Stats (disk, memory and load, top processes by CPU) as rail cards and side-pane views, chosen per
  host in Settings › Extensions. Both also work on the This device tab (Host Stats on Linux only),
  run on this computer as fixed programs with no shell and never sudo. The disk card leaves out snap package images
  (`/snap`, always 100% full).
- **Keys and folders.** Install a public key on hosts, rotate a key across the hosts that use it,
  move folders, and export hosts to an `ssh_config` file.

## Build

Prerequisites: Rust (stable, see `rust-toolchain.toml`), Bun 1.4.4 (the package manager), Node 20+
(Vite and Vitest run on it), and on Linux the
WebKitGTK 4.1 development packages (`libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`,
`libayatana-appindicator3-dev`, `librsvg2-dev`).

```sh
cd ui && bun install --frozen-lockfile
bun run tauri dev      # run the app
bun run tauri build    # bundle it
cargo test --workspace
```

`ui/dist` must exist before `cargo build/test` (the Tauri build embeds it): run
`cd ui && bun install --frozen-lockfile && bun run build` first.

## Security note: the content security policy

The webview's CSP (`app.security.csp` in `src-tauri/tauri.conf.json`) allows only the app's own
scripts, styles and images, and IPC. It keeps one relaxation, `style-src 'unsafe-inline'`, because
xterm.js creates `<style>` elements at runtime and offers no nonce we can use (its scrollbar styles,
and the DOM renderer that takes over when WebGL is unavailable or lost). Without it the terminal
mis-renders. The Base UI dialogs and menus need no relaxation. It does not allow inline scripts. See TB-04 in `docs/engineering/standards.md`.

See `CLEAN_ROOM.md` for contribution rules. Licensed under Apache-2.0.
