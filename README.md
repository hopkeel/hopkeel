# Hopline

An open-source SSH client built with Tauri 2, a Rust core crate and a React/TypeScript UI.

## Build

Prerequisites: Rust (stable, see `rust-toolchain.toml`), Node 20+, and on Linux the
WebKitGTK 4.1 development packages (`libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`,
`libayatana-appindicator3-dev`, `librsvg2-dev`).

```sh
cd ui && npm ci
npm run tauri dev      # run the app
npm run tauri build    # bundle it
cargo test --workspace
```

`ui/dist` must exist before `cargo build/test` (the Tauri build embeds it): run
`cd ui && npm ci && npm run build` first.

See `CLEAN_ROOM.md` for contribution rules. Licensed under Apache-2.0.
