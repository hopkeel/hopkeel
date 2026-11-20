# Built-in extensions

Extensions are TypeScript modules compiled into Hopkeel (M2 ruling 4: no install from file, no
update checks, no outside publishers). Each one calls `defineExtension(manifest)` from
`ui/src/extensions/registry.ts`.

## Manifest (`ui/src/extensions/types.ts`)

- `id`: `[a-z][a-z0-9-]{1,31}`. `name`, `version`, `publisher: "Hopkeel"`, `blurb` (one line).
- `permissions`: plain sentences saying what it runs on the host and what it reads.
- `options`: `select`, `boolean` or `percent` specs. Hopkeel draws them in Settings › Extensions;
  an extension draws no settings UI. Read values with `useExtensionPrefs(id).options`. A stored
  value that no longer fits its spec falls back to the default.
- `railCards`, `sideViews`: registered as `<id>.<local id>` with `provider` = `name`.

## Runtime rules

- Prefs (on/off, where it runs, options, view visibility, "ask" answers) are device-local in
  `localStorage` (`hopkeel.extensions`, ruling 5).
- Off unregisters every card and view at once and aborts `extensionSignal(id)`. That signal is
  the only stop: Hopkeel cannot halt extension code, so every timer, poll and request must honour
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
- The command runs on its own exec channel with stdin closed, a 4 MiB output cap and its row's
  time limit (ruling P54): 20 s for read-only rows, 10 minutes for compose, container-action and
  prune rows. It returns `{ stdout, exit, truncated, warning }`, and a non-zero exit is a result,
  not an error.
- `stdout` holds stderr too. A row whose output gets parsed should end in `2>/dev/null`.
- `stdout` is untrusted remote text. The UI shows it only through `remoteText()`
  (`ui/src/app/remoteText.ts`): terminal escape sequences are dropped, then `visible()` shows any
  control, bidi or invisible character as an escape. Raw values stay for commands.
- Argument masking (rulings P50, P51) is one rule, in Rust as `mask_args` (`ext.rs`) and in the UI
  as `maskArgs`, with shared cases in `ui/src/extensions/mask-cases.json`: every `=`-assignment
  value (`--password=••••••••`, `password=••••••••`) and the word after a flag whose name contains
  pass, secret, token or key (`--api-key ••••••••`) is masked.

## Docker (`ui/src/extensions/docker/`)

- Rows `docker.*` in `ext.rs`; the first argument is always the Docker command option (`docker`,
  `sudo -n docker`, `podman`). `ps` keeps stderr (its parser skips non-JSON lines): exit 127, or
  "command not found" (sudo exits 1), shows "Docker isn't installed"; "permission denied" (the daemon
  socket refused this user) shows "Can't reach Docker: permission denied — add your user to the docker
  group"; any other failure shows its cause.
- Compose project actions run `compose -p <project> -f <file>` and only when the project has exactly
  one compose file that passes the AbsPath rule (several files would drop the override). The project
  name is passed as a `ContainerId` argument: compose project names follow the same rule
  (`^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`, quoted); a label that fails it disables the actions.
- Each prune removes what the `df_verbose` preview lists: images with no container, stopped
  containers, unused volumes, unused build cache. There is no `system prune` row (ruling P40):
  System clean up runs the container, image and builder prunes in that order, and its preview is
  their union, counting an image whose containers are all stopped (the first step removes them).
- `inspect` is projected in Rust before it leaves the backend (ruling P55): only the P41
  allow-list (id, name, created, image, restart count, state without health-check output, image,
  working dir, command, env, labels, restart policy, mounts, ports, network addresses). The command
  (`Cmd`, `Entrypoint`) is masked with `mask_args`; env and labels keep their names, with every
  value masked (ruling P50). `Args`, `CreateCommand`, env values, label values and `Health.Log`
  never reach the webview, so the Environment tab lists names only: read a value with
  `docker inspect` in a terminal. Output that is not an inspect result (cut off, an error) is
  dropped, never passed through.
- Logs live only in component state and are shown through `remoteText()`.
- Compose up, Down and every clean up ask before running.

### Images (P104, P117)

- `images` lists `image ls --digests` (one row per tag, plus digest rows). `image_rm` removes one
  row: a tagged row by its `repository:tag`, which only untags while the image has other tags; an
  untagged row by its id. There is no `-f`, so the daemon still refuses the last tag of an image a
  container uses.
- The backend runs `image_rm` only for an id or `repository:tag` that a fresh `images` read on the
  same route lists now (`image_listed`, TB-05), never for a name the page made up.
- Remove… is greyed, with the reason as visible text (P88), only on the last tag of an image a
  container (running or stopped) uses. Copy ID copies the short id.
- Remove unused images… (the Images tab) and Clean up › Remove unused images… both preview
  `image prune -a -f`: each unused image once, counted by id (the Images tab names it by one tag,
  Clean up joins its tags), and the Images tab gives the space it frees from `system df`'s
  reclaimable figure, else "up to" the sizes summed.
- podman: the image list's field names (`Id`, `Containers`) are unverified against a real podman.
  An image the parser cannot read is never listed, so its removal is refused (fails closed).

## Host Stats (`ui/src/extensions/hoststats/`)

- One row, `hoststats.probe`, read-only: `/proc/meminfo`, `df -kP`, `/proc/loadavg`, then `top`
  in batch mode, between `@@mem`, `@@df`, `@@load` and `@@ps` marker lines, in one `sh -c` (so a
  fish or csh login shell runs it too). stderr is dropped. procps gets full command lines
  (`-c -w 512`); busybox falls back to plain `top`.
- `top` takes two samples one second apart (ruling P39); the parser reads the second block, the
  CPU use over that second. Fewer than two blocks (cut off), or all-zero CPU, gives no process list.
  The probe's own `sh -c` and `top` lines are filtered out; a user's own `sh`, `top` or `vim` stay.
- Pseudo filesystems (`/proc`, `/sys`, `/dev`, `/run`) and snap package images (`/snap`,
  `/var/lib/snapd/snap`), empty ones and, inside a container, the host disk's bind mounts are left
  out of the disk card.
- The disk card (P105, P118) draws one ring for the mounts it shows (up to five): the total use in
  the middle, "U GB of T GB used" beside it, and a segment per mount sized by that mount's used
  space over the total. Below, a bar per mount labelled "U / T GB". A mount keeps one colour on its
  segment and its bar, given by mount name so it stays put when fullness reorders the list. The
  "Warn at disk use" option (default 80 %) puts an amber arc outside a mount's segment, an amber
  outline on its bar, and turns its "U / T GB" amber; 95 % or more makes them red. The fullest
  mount past the level also gets a "<mount> above N%" line, and the card's header summary takes
  its tone.
- Process command lines are masked with `maskArgs` (ruling P51) after the probe filter, and every
  command line and mount path is shown through `remoteText()`.
- It runs on an SSH session that is up, or on the This device tab (see below). It polls only while
  a card is showing and its tab is active, every 15 s or 1 min (option).

## On the local tab (Task L)

On the "This device" tab, `ext_exec` gets the local tab's own session id and the backend runs the
row's local form (`LOCAL` in `ext.rs`) on this computer instead of over SSH: the same allow-list as
argv steps, with no shell. A `Choice` splits on its spaces; a `ContainerId` or `AbsPath` stays one
word, checked by its kind and never quoted (nothing parses it).

- Programs: exactly `LOCAL_PROGRAMS` = `cat`, `df`, `top`, `docker`, `podman` (test
  `local_runner_programs`). Hopkeel never runs sudo on this computer (P103): the `sudo -n docker`
  option is refused by the backend, and the UI runs plain `docker` on the local tab, so a socket
  that refuses the user shows "Can't reach Docker: permission denied — add your user to the docker
  group". Open shell types `docker exec`, never sudo.
- `hopkeel-core::local_exec` looks a bare name up in `/usr/bin`, `/bin`, `/usr/sbin`, `/sbin`,
  `/usr/local/bin`, `/opt/homebrew/bin`, `/snap/bin`, and only then in `PATH`. It runs with stdin
  closed, `LC_ALL=C`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, `DYLD_INSERT_LIBRARIES` and `DYLD_LIBRARY_PATH` removed, in its own process group (killed
  when the run ends or its future is dropped), with the 4 MiB cap and the row's time limit. A
  missing program is exit 127; one that cannot be run (EACCES) is exit 126, "permission denied".
  `DOCKER_*` variables are inherited on purpose, so the cards see what the user's own `docker` sees.
- The Host Stats probe reads `/proc`, so on macOS and Windows the local tab shows no Host Stats
  card and nothing polls (P122); Linux runs it. Docker on a Windows local tab says "Not available on
  this computer yet" (no local runner there).
- "Where it runs" scopes saved hosts: on the local tab `all` and `match` run, and `ask` asks once ("Run
  Docker on this computer?", answer key `this-device`).

## Compose file check (local and remote)

Before `compose_action`, the backend runs the `compose_files` row (`<docker> ps -a --filter
label=com.docker.compose.project=<p> --format '{{.Label "com.docker.compose.project.config_files"}}'`)
on the same route, splits its lines on commas, and refuses the action (`InvalidInput`) unless the
`-f` path is exactly one of those files. A read that fails (sudo wants a password, the daemon
refuses) is refused too, saying the project's compose files could not be read. Compose never reads
a file the project does not name.
