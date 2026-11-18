# Hopline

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
two dependencies create `<style>` elements at runtime and offer no nonce we can use: xterm.js (its
scrollbar styles, and the DOM renderer that takes over when WebGL is unavailable or lost) and the
scroll lock under Radix dialogs (`react-remove-scroll-bar`). Without it the terminal and every
dialog mis-render. It does not allow inline scripts. See TB-04 in `docs/engineering/standards.md`.

See `CLEAN_ROOM.md` for contribution rules. Licensed under Apache-2.0.
