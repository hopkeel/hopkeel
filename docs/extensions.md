# Built-in extensions

Extensions are TypeScript modules compiled into Hopline (M2 ruling 4: no install from file, no
update checks, no outside publishers). Each one calls `defineExtension(manifest)` from
`ui/src/extensions/registry.ts`.

## Manifest (`ui/src/extensions/types.ts`)

- `id`: `[a-z][a-z0-9-]{1,31}`. `name`, `version`, `publisher: "Hopline"`, `blurb` (one line).
- `permissions`: plain sentences saying what it runs on the host and what it reads.
- `options`: `select`, `boolean` or `percent` specs. Hopline draws them in Settings › Extensions;
  an extension draws no settings UI. Read values with `useExtensionPrefs(id).options`. A stored
  value that no longer fits its spec falls back to the default.
- `railCards`, `sideViews`: registered as `<id>.<local id>` with `provider` = `name`.

## Runtime rules

- Prefs (on/off, where it runs, options, view visibility, "ask" answers) are device-local in
  `localStorage` (`hopline.extensions`, ruling 5).
- Off unregisters every card and view at once and aborts `extensionSignal(id)`. That signal is
  the only stop: Hopline cannot halt extension code, so every timer, poll and request must honour
  it. Turning the extension on again hands out a fresh one.
- Manifest defaults: `defaultOn` (true), `defaultWhere` (all hosts) and `defaultHidden` on a rail
  card or side view (false). Only what the user changes is stored, and stored prefs win.
- "Where it runs" is enforced by the registry, not by the extension. A card or view is hidden
  where the extension may not run, and it shows a one-line Allow · Not here prompt while the
  answer for that host is "ask" (in a collapsed card, beside its title). "Forget N host answers"
  under Ask clears them.
- "Report a problem…" copies a plain-text report (extension, versions, OS) to the clipboard. There
  is no network and no opener until the project's repository is published.

## Remote commands: `ext_exec` only

An extension runs nothing on a host except through
`commands.extExec(route, ext, command, args)` (`src-tauri/src/commands/ext.rs`):

- `(ext, command)` must be a row of the static `ALLOWED` table, or the call is `InvalidInput`.
  There are no free-form commands.
- Every argument is typed:
  - `ContainerId`: `^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`, quoted.
  - `AbsPath`: absolute, at most 4096 bytes, no control characters, quoted.
  - `Choice(&[..])`: an exact match, inserted verbatim (the value comes from the table, so it may
    be several words). Table values must be plain words (`^[A-Za-z0-9 _./=-]+$`, single spaces,
    no leading `-`); a test and a debug assertion enforce it.
- The template's `{0}`, `{1}` … placeholders are filled in one pass. An argument that contains
  `{1}` is copied as is, never expanded.
- The command runs on its own exec channel with stdin closed, a 4 MiB output cap and a 20 s
  timeout. It returns `{ stdout, exit, truncated, warning }`, and a non-zero exit is a result,
  not an error.
- `stdout` holds stderr too. A row whose output gets parsed should end in `2>/dev/null`.

## Docker (`ui/src/extensions/docker/`)

- Rows `docker.*` in `ext.rs`; the first argument is always the Docker command option (`docker`,
  `sudo -n docker`, `podman`). `ps` keeps stderr (its parser skips non-JSON lines): exit 127, or
  "command not found" (sudo exits 1), shows "No Docker on this host"; any other failure shows its cause.
- Compose project actions run `compose -p <project> -f <file>` and only when the project has exactly
  one compose file that passes the AbsPath rule (several files would drop the override). The project
  name is passed as a `ContainerId` argument: compose project names follow the same rule
  (`^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`, quoted); a label that fails it disables the actions.
- Each prune removes what the `df_verbose` preview lists: images with no container, stopped
  containers, unused volumes, unused build cache. There is no `system prune` row (ruling P40):
  System clean up runs the container, image and builder prunes in that order, and its preview is
  their union, counting an image whose containers are all stopped (the first step removes them).
- Environment values and logs live only in component state. Inspect shows an allow-list of fields
  (ruling P41) with env names only; `Args`, `CreateCommand` and env values never reach the page.
