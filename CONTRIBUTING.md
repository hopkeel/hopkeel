# Contributing to Hopkeel

Thanks for helping. This page covers setup, what "done" means, the clean-room rule and how
releases are made.

## Setup

You need Rust (stable; `rust-toolchain.toml` pins the channel), Bun 1.4.4 (the package manager),
Node 20 or later (Vite, Vitest and the Tauri CLI run on it), `jq` for the release scripts, and
Docker for the integration tests. On Linux, also install the WebKitGTK 4.1 development packages:
`libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`, `libayatana-appindicator3-dev` and `librsvg2-dev`.

```sh
cd ui && bun install --frozen-lockfile
bun run build          # ui/dist must exist before any cargo build or test
bun run tauri dev      # run the app
cargo test --workspace # from the repo root
```

## Gates

[`docs/engineering/standards.md`](docs/engineering/standards.md) is the engineering standard. It
holds the numbered rules and the gate commands. A change is done only when every gate passes:
formatting, Oxlint, the type check, Vitest, the UI build, clippy, the Rust tests, the generated
bindings check, and, when you touch SSH or sync code, the Docker integration tests. Paste the
gate output tails into your pull request.

CI runs the same gates on Linux for every pull request. The full Linux, macOS and Windows matrix
runs only when started by hand (Actions › ci › Run workflow); the maintainer runs it before tagging
a release.

## Clean room

Read [`CLEAN_ROOM.md`](CLEAN_ROOM.md) before you contribute. Hopkeel is developed independently:
do not decompile, unpack or copy code, assets, strings or designs from any other product. Describe
features from public behaviour only, and do not name other products in code, comments, issues,
pull requests or commits.

## Developer Certificate of Origin

Every commit in a pull request must be signed off: add `-s` when you commit
(`git commit -s`), which appends a line like this one:

```
Signed-off-by: Your Name <you@example.com>
```

By signing off you certify the [Developer Certificate of Origin 1.1](https://developercertificate.org/):
that you wrote the change, or otherwise have the right to submit it under this project's licence
(Apache-2.0). Use your real name and an email you can be reached at. A check on each pull request
rejects commits without a sign-off; to add one to commits you already made, run
`git rebase --signoff main` and force-push your branch.

## Pull requests

- Keep each pull request to one change, and say what changes for someone using Hopkeel.
- Add a line under Unreleased in [`CHANGELOG.md`](CHANGELOG.md) for anything a user would notice,
  under Added, Changed, Fixed or Security, in plain words for someone using Hopkeel. The release
  page and the app's update notes are taken from it.
- Report security problems privately, as described in [`SECURITY.md`](SECURITY.md).

## Releases

Releases are made by the maintainer.

1. Set the version everywhere it lives with `scripts/bump-version X.Y.Z` (or `X.Y.Z-beta.N`). It
   updates `src-tauri/Cargo.toml`, the `crates/*/Cargo.toml` manifests,
   `src-tauri/tauri.conf.json`, `ui/package.json` and `Cargo.lock`, moves the Unreleased notes
   in `CHANGELOG.md` under the new version, then runs `scripts/check-version`. Merge both to
   `main`.
2. Tag a commit on `main` with `vX.Y.Z-beta.N` for a beta or `vX.Y.Z` for a stable release, and
   push the tag. A tag on a commit that is not in `main` fails the release workflow.
3. The `release` workflow fails unless the tag matches every app version and `CHANGELOG.md` has
   notes for it (`scripts/release-notes`). The release page shows those notes. It then builds Linux
   (AppImage, deb, rpm), macOS (universal dmg) and Windows (msi, nsis) bundles and attaches
   `SHA256SUMS`. When the updater key pair is configured (the `TAURI_SIGNING_PRIVATE_KEY` secret
   and the `TAURI_UPDATER_PUBKEY` variable), it also builds the app with that public key and its
   feed (the `TAURI_UPDATER_ENDPOINT` variable, else this repository's latest `latest.json`), signs
   the updater bundles and writes the updater manifest. The builds never see the signing key: a
   separate `sign` job, in the `release` environment, signs the finished bundles. The repository's
   `tauri.conf.json` holds only a placeholder key, so any other build says it can't install updates.
   - A beta tag publishes a pre-release with `beta.json`.
   - A stable tag creates a draft release with `latest.json`. The maintainer publishes it after
     the desktop checklist, and `latest.json` goes live then.

`scripts/test-release-scripts` checks the version, notes and manifest scripts; CI runs it.

macOS and Windows builds are not code-signed yet, and the release page says so.
