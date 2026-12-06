# Hopkeel engineering standards

This document is binding for every code change in this repository: features, fixes, refactors and
reviews. Each rule has an ID, a one-line **why**, and how it is enforced. When a rule and the code
disagree, either fix the code or list the conflict under [Known gaps](#known-gaps). Never quietly
pick one.

**How each rule is enforced**

| Tag | Meaning |
|---|---|
| `gate: check` | Type check: `bun run check` (`bun check`, with the options in `ui/tsconfig.json`) |
| `gate: test` | `bun run test` (Vitest), and `cargo test --workspace` |
| `gate: lint` | `cd ui && bun run lint`: Oxlint with `ui/.oxlintrc.json`, run with `--deny-warnings` |
| `gate: fmt` | `cargo fmt --check` and `bun run fmt:check` |
| `gate: clippy` | `cargo clippy --all-targets -- -D warnings` |
| `gate: bindings` | `cargo test -p hopkeel export_bindings && git diff --exit-code ui/src/bindings.ts` |
| `gate: deny` | `cargo deny check` and `cargo audit`, the CI `supply-chain` job |
| `review` | No tool catches this. The reviewer checks it on every change. |

---

## Done means the gates pass

A change is not done until every gate below passes on it. Paste the output tails into the task report.

```sh
# Rust: always
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo test -p hopkeel export_bindings && git diff --exit-code ui/src/bindings.ts

# UI: always (run in ui/)
bun install --frozen-lockfile
bun run fmt:check
bun run lint               # Oxlint
bun run check              # type check via `bun check`
bun run test               # Vitest
bun run build

# SSH integration: when touching crates/hopkeel-core/src/ssh/**, src-tauri/src/commands/session.rs
# or src-tauri/src/commands/prompt.rs
scripts/it-up.sh && HOPKEEL_IT=1 cargo test -p hopkeel-core --test it_ssh; scripts/it-down.sh

# Sync integration: when touching crates/hopkeel-core/src/sync/** or crates/hopkeel-git-transport
scripts/it-up.sh && HOPKEEL_IT=1 cargo test -p hopkeel-core --test it_sync; scripts/it-down.sh

# Dependencies changed: also
cargo deny check && cargo audit
bun audit                  # in ui/
```

Bun is the package manager (`ui/bun.lock`). Node still runs Vite, Vitest and the Tauri CLI.

**Lint warnings fail the gate.** `--deny-warnings` turns every `warn` into a failure, including
`no-non-null-assertion`.

### Compiler and lint settings

- **`ui/tsconfig.json`** keeps `strict: true` and adds `noUnusedLocals`, `noUnusedParameters`,
  `noFallthroughCasesInSwitch`, `noImplicitOverride`, `noUncheckedIndexedAccess`,
  `noImplicitReturns` and `useUnknownInCatchVariables`. The last one is already implied by
  `strict`; it is listed so the intent is explicit.
- **Root `Cargo.toml`** has workspace lints, and each crate sets `lints.workspace = true`:
  ```toml
  [workspace.lints.rust]
  unsafe_code = "forbid"
  unused_must_use = "deny"
  [workspace.lints.clippy]
  unwrap_used = "deny"
  expect_used = "warn"
  dbg_macro = "deny"
  todo = "deny"
  print_stdout = "warn"
  print_stderr = "warn"
  ```
- **`clippy.toml`** sets `allow-unwrap-in-tests = true` and `allow-expect-in-tests = true`.
  Because the gate passes `-D warnings`, every `warn` above fails the gate. Integration test files
  (`tests/*.rs`) start with `#![cfg(test)]`, so clippy treats their helper functions as test code
  too. Prints in tests (a skip notice) still need `#[expect(clippy::print_stderr, reason = "…")]`.

### Linter configuration: `ui/.oxlintrc.json`

The linter is [Oxlint](https://oxc.rs/docs/guide/usage/linter.html), pinned to an exact version
in `ui/package.json` and run by `bun run lint`. Do **not** set up ESLint. The configuration lives
in `ui/.oxlintrc.json`; read it there rather than copying it here. In short:

- Plugins `react`, `typescript`, `jsx-a11y` and `import`. Categories `correctness` = error,
  `suspicious` = warn. The explicit `plugins` list replaces Oxlint's defaults, so `unicorn` and
  `oxc` are **not** enabled. Trying them gave 13 findings (mostly `no-array-sort` and
  `no-array-reverse`, whose `toSorted`/`toReversed` fixes need an ES2023 `lib`, plus
  `consistent-function-scoping` and `prefer-add-event-listener`), so they stay off for now.
- Hooks `rules-of-hooks` and `exhaustive-deps`, `jsx-key`, `no-explicit-any` and `ban-ts-comment`
  are errors; `no-non-null-assertion` and `consistent-type-imports` warn (and so fail the gate).
- The jsx-a11y recommended set is listed rule by rule as errors.
- `src/bindings.ts` and `dist/` are ignored.

JSON has no comments, so the reasons for the settings that are off or relaxed are recorded here:

- `jsx-a11y/no-autofocus` is **off**: dialogs deliberately focus their first field.
- `jsx-a11y/prefer-tag-over-role` is **off**: it is outside the recommended set and is only on
  through the `correctness` category. Following it means swapping ARIA roles (`dialog`, `status`,
  `option`, `group`) for native elements, a behaviour change that needs its own task.
- `react/react-in-jsx-scope` is **off**: the app uses the automatic JSX runtime (`jsx: react-jsx`).
- `import/no-unassigned-import` allows `**/*.css` and `@testing-library/jest-dom/vitest`: those are
  side-effect imports by design.
- `typescript/no-non-null-assertion` is **off in `*.test.ts(x)`**: a test that dereferences a
  missing value fails, which is the point.

A suppression uses the directive syntax and always carries a reason after `--`:
`// oxlint-disable-next-line <rule> -- <reason>` (in JSX, `{/* oxlint-disable-next-line … */}`).

---

## React (React 18.3)

- **R-01** Call hooks only at the top level of a component or a custom hook.
  **Why:** React matches hook state to hooks by call order. `gate: lint`
- **R-02** Every effect, memo and callback lists every reactive value it reads. Fix the code; never
  suppress the rule. Use a ref for a latest-value read, a stable callback, or a `key` reset.
  **Why:** stale closures are silent bugs. `gate: lint` (`exhaustive-deps`). A suppression comment
  hides the bug from the linter as well, so this check must find nothing:
  `git grep -nE "(eslint|oxlint)-disable.*(rules-of-hooks|exhaustive-deps)" -- ui/src`
  The one accepted hooks-related suppression is a different rule, which that grep does not match:
  the `railOpen` refit effect in `ui/src/features/terminal/TerminalView.tsx` disables `react/exhaustive-effect-dependencies`
  because `railOpen` is a trigger dependency, so the terminal refits after the new layout commits.
  ❌ `}, [hostId]); // eslint-disable-line react-hooks/exhaustive-deps`
  ✅ `<HostEditor key={hostId} …/>`, or list the dependency.
- **R-03** Don't compute state in an effect. Derive it during render, and reset per-entity state
  with `key`.
  **Why:** an extra render, with one frame of wrong UI.
  `gate: lint` (`react/set-state-in-effect`)
  ❌ `useEffect(() => setSel(prune(sel, hosts)), [hosts])` ✅ `const shown = prune(sel, hosts)`
- **R-04** Logic caused by a user event runs in the event handler, not in an effect that watches
  the resulting state.
  **Why:** effects run on every cause, not only the event you meant. `review`
  ❌ `useEffect(() => onSelectionChange(sel), [sel])` ✅ call `onSelectionChange` where `sel` is
  set.
- **R-05** Every effect that subscribes, listens, observes, times or allocates returns a cleanup
  that undoes it. This covers DOM listeners, `ResizeObserver`, timers, xterm disposables, the
  unlisten for Tauri `listen`, and backend sessions. `useSession.ts` is the model.
  **Why:** leaks and ghost handlers survive the mount. `review`
- **R-06** Effects must be idempotent under StrictMode, which runs setup, then cleanup, then setup
  again. Guard async completions with a `cancelled`/`disposed` flag, as `TerminalView`'s font
  effect does.
  **Why:** double setup otherwise opens two sessions or two terminals. `review`
- **R-07** Drop async results that arrive after a newer request or a reset. Use a generation
  counter (`hosts.ts` `refresh`) or an attempt number (`sessions.ts` `attempt`).
  **Why:** an older response must not overwrite a newer one. `review`
- **R-08** Keys come from domain ids: `h.id`, `prompt_id`, `hop_index`. An index key is allowed
  only for a static list from one response that is never reordered, filtered or edited.
  **Why:** index keys move state onto the wrong row. `gate: lint` (`jsx-key`) + `review`
- **R-09** An input is controlled (`value` + `onChange`) when its value is validated, submitted or
  reset. It is uncontrolled only for fire-and-forget fields such as the terminal search box. An
  input never switches between the two.
  **Why:** React warns about mixed modes, and the value drifts from state. `review`
- **R-10** Memoise (`useMemo`, `useCallback`, `memo`) only after measuring a cost, or to keep a
  reference stable when it is passed to a memoised child, an effect dependency or a store
  selector.
  **Why:** memoisation costs memory and is easy to get wrong. `review`
- **R-11** Subscribe to zustand with the narrowest selector: one selector per value. Never call
  `useStore()` without a selector. A selector that builds an array or object needs `useShallow`
  from `zustand/shallow`.
  **Why:** without a selector, the component re-renders on every store change, and zustand v5
  loops on a new reference.
  ❌ `const { hosts, refresh } = useHosts()` ✅ `const hosts = useHosts((s) => s.hosts)`
  `review`
- **R-12** A store transition with more than one caller, or with persistence or side effects, is
  a named function beside the store (`toggleRail`, `mutate`, `bulk`, `setCollapsed`). Updates are
  immutable (spread or `filter`), as in `sessions.ts` `patch`.
  **Why:** one place to read and test every transition. `review`
- **R-13** A component has one responsibility. Keep it to about 150 lines, and split it when it
  owns two lifecycles, for example xterm plus a dialog.
  **Why:** each piece can be reviewed and tested on its own. `review`
- **R-14** Reusable stateful logic goes in a `useX` hook inside the feature folder, as
  `features/terminal/useSession.ts` does. The hook owns its own cleanup.
  **Why:** the lifecycle is written once and tested once. `review`
- **R-15** Use context only for stable, subtree-scoped values that are injected rather than
  updated. Shared mutable state goes in zustand, and a fast-changing value never goes in context.
  **Why:** a context update re-renders every consumer. `review`
- **R-16** Wrap each panel in an error boundary that renders a recoverable fallback. That means
  each `tabpanel`, the rail and the prompt host. In React 18 a boundary is a small class
  component; don't add a dependency for it.
  **Why:** one render crash must not blank every open session. `review`
- **R-17** Load a heavy optional view with `React.lazy` plus `<Suspense>`. A heavy view is one off
  the startup and connect path, measured to cost real bundle size.
  **Why:** a faster first paint, and no work for views that are never opened. `review`
- **R-18** Do imperative xterm and DOM work through refs. Create the object once per mount in an
  effect and dispose it in the cleanup. Never read or write `ref.current` during render.
  **Why:** render must stay pure, and xterm owns its own DOM. `review`
- **R-19** Tabs stay mounted and are hidden with the `hidden` attribute, never conditionally
  rendered.
  **Why:** unmounting a `TerminalView` closes its SSH session and loses scrollback. `review`
- **R-20** Extension points are module-level `Map` registries with `registerX` and `listX`
  (`registerCommand`, `registerRailCard`). Ids are namespaced (`core.host`), and registering an
  id again replaces the entry.
  **Why:** one predictable shape for contributions, now and later for extensions. `review`
- **R-21** Never define a component inside another component.
  **Why:** a new component type on every render remounts it and drops its state. `review`

## TypeScript (TS 5.6)

- **TS-01** Use `strict` plus the stricter options in `ui/tsconfig.json`. Fix each error by
  narrowing or restructuring, never by silencing it.
  **Why:** this catches unchecked indexing, fallthrough and dead code. `gate: check`
- **TS-02** No `any`. Use `unknown` and narrow it.
  **Why:** `any` switches checking off for everything it touches. `gate: lint`
- **TS-03** No `as` assertion without a one-line `// why:` comment. Prefer a type guard,
  `instanceof` or `satisfies`. `as const` is always fine.
  **Why:** an assertion is an unchecked claim. `review`
  ❌ `const a = x as Partial<AppError>` ✅ `if (isAppError(x)) …`
- **TS-04** No `!` non-null assertion without a one-line reason. Null-check refs and lookups
  instead.
  **Why:** `!` turns a type error into a runtime crash. `gate: lint` (warn, which fails the gate)
- **TS-05** No `@ts-ignore` or `@ts-nocheck`. `@ts-expect-error` is allowed only with a reason.
  **Why:** a suppression outlives the bug it hid. `gate: lint` (`ban-ts-comment`)
- **TS-06** Model variants as discriminated unions on `type` or `kind`, the way the bindings do
  (`SessionEvent`, `PromptKind`). Make every switch exhaustive, either through a return type that
  forces it (as `applyEvent` does) or with a `never` default.
  **Why:** a new variant becomes a compile error, not a silent no-op.
  `gate: check` (`noImplicitReturns`) + `review`
  ✅ `default: { const _exhaustive: never = ev; return _exhaustive; }`
- **TS-07** `ui/src/bindings.ts` is the only source of IPC types and command calls. Never
  hand-write a type that mirrors a Rust DTO, and never edit the generated file.
  **Why:** the bindings gate keeps Rust and TypeScript in step. `gate: bindings`
- **TS-08** Mark props and parameters `readonly` (`readonly T[]`, `Readonly<…>`) when you do not
  mutate them.
  **Why:** it documents intent and blocks accidental mutation of store data. `review`
- **TS-09** Import types with `import type`, or with the inline `type` modifier.
  **Why:** it erases cleanly under `isolatedModules` and shows what is runtime.
  `gate: lint` (`consistent-type-imports`)
- **TS-10** Validate external data where it enters. That covers `localStorage` (read inside
  `try`/`catch`, parse to `unknown`, then guard, as `rail/prefs.ts` does), Tauri event payloads,
  and IPC rejections (`unknown`, then an `isAppError` guard).
  **Why:** storage can be stale or corrupt, and errors arrive untyped. `review`
- **TS-11** No `enum` and no `namespace`. Use string-literal unions and `as const` objects
  (`STATE`, `TOOLS`), which match the bindings.
  **Why:** they cost no runtime code and use the same shape as the generated types. `review`
- **TS-12** Naming:
  - components and types are `PascalCase`;
  - functions, variables and `useX` hooks are `camelCase`;
  - module constants are `SCREAMING_SNAKE`;
  - files are `Component.tsx` or `camelCase.ts`, with tests beside them as `*.test.ts(x)`;
  - generated binding fields keep their `snake_case` (`hop_index`); don't remap them.

  **Why:** you can tell what a name is at a glance, and the bindings stay greppable. `review`
- **TS-13** Await, return or explicitly `void` every promise. A fire-and-forget IPC call is
  `void commands.x().catch(() => {})` with a comment when the error is deliberately ignored.
  **Why:** otherwise rejections vanish or surface as unhandled. `review`
- **TS-14** Catch variables are `unknown`. Turn them into display text with `errText(e)`.
  **Why:** anything can be thrown. `gate: check`

## Rust (edition 2021)

- **RS-01** Core functions return `hopkeel_core::Result<T>` with the `thiserror` `CoreError`. Add
  a variant when a caller needs to branch, rather than matching on a string.
  **Why:** a typed error maps 1:1 to an `AppError.kind`. `review`
- **RS-02** Propagate errors with `?`, and add context by mapping into a variant that says what
  failed. Core does not use `anyhow`.
  **Why:** the user sees *which* file or hop failed.
  ✅ `format!("cannot read {p}: {e}")`, as in `known_hosts.rs`. `review`
- **RS-03** No `unwrap`, `expect` or `panic!` outside tests. Where an invariant truly holds, put
  `#[expect(clippy::unwrap_used, reason = "…")]` on the narrowest item.
  **Why:** a panic in a command kills the call, and on the main thread it kills the app.
  `gate: clippy` (`unwrap_used`, `expect_used`)
- **RS-04** `unsafe` is forbidden.
  **Why:** nothing here needs it, and memory safety is the point of the core. `gate: clippy` (`unsafe_code = "forbid"`)
  The single sanctioned exception is `crates/hopkeel-git-transport`: one `#[expect(unsafe_code)]` around
  `git2::transport::register` (git2 has no safe way to install the M3-R1 transports), behind a safe
  `register_once`. That crate sets `unsafe_code = "deny"`; every other crate keeps `forbid`.
- **RS-05** Suppress a lint only with `#[expect(lint, reason = "…")]`, never a bare `#[allow]`.
  **Why:** an `expect` fails once the suppression stops being needed. `review`
- **RS-06** Put `#[must_use]` on pure functions and builders whose result is the point, and on
  guard types. Discard a `Result` with `let _ =` only for best-effort work: cleanup such as
  removing a temp file, a send to a receiver that may be gone, or a non-critical write. Add a
  comment where that is not obvious, as `record_recent` has.
  **Why:** a dropped error is a lost failure. `gate: clippy` (`unused_must_use`) + `review`
- **RS-07** Every `pub` item in `hopkeel-core` has a `///` doc saying what it does, what it returns
  and which errors or invariants matter. Modules have `//!`.
  **Why:** the core is the API that the app and future front ends build on. `review`
- **RS-08** Plaintext secrets exist only inside `hopkeel-core`, in `secrecy` types (`SecretString`,
  `SecretSlice<u8>`). Call `expose_secret()` at the last moment, in the narrowest scope.
  **Why:** a secret should have one place to live and few places to leak. `review`
- **RS-09** Zeroize every scratch buffer that held plaintext, and copy out at the exact size, as
  `crypto::secrets::open` does.
  **Why:** a reallocation leaves copies behind in freed memory. `review`
- **RS-10** A type that holds a secret has no derived `Debug`. Write a redacting impl (as
  `KeyStore` and `RecoveryKey` do) or none at all (as `PromptResponse` does).
  **Why:** `{:?}` in a log line or a panic message must never print a secret. `review`
- **RS-11** Vault, git, age, scrypt and key decryption are synchronous. The app runs them through
  `state::blocking()`, which uses `spawn_blocking`. Async code never calls blocking file, git or
  crypto work inline; inside core, wrap it in `tokio::task::spawn_blocking`.
  **Why:** a KDF on a runtime worker stalls every session's I/O. `review`
- **RS-12** Never hold a `std::sync::MutexGuard` across `.await`. Lock through `state::guard()` in
  a block that ends before any await. Use `tokio::sync::Mutex` only when a lock must span an
  await by design, like the pool slot in `chain.rs`.
  **Why:** holding the guard across an await can deadlock the runtime.
  `gate: clippy` (`await_holding_lock`)
- **RS-13** Inside `tokio::select!`, use only cancel-safe futures (`mpsc::Receiver::recv`,
  `closed()`). State that must not be lost lives outside the select, like the `queue` in
  `shell.rs`. Every spawned task has an owner that aborts or awaits it.
  **Why:** a cancelled branch drops whatever it held, and an orphaned task leaks. `review`
- **RS-14** No `println!`, `eprintln!` or `dbg!` outside tests; a test's skip notice is allowed.
  There is no logging crate yet. If one is added, log ids and kinds, never values.
  **Why:** stdout is not a log, and values can be secrets.
  `gate: clippy` (`print_*`, `dbg_macro`)
- **RS-15** An error's `Display` text never contains secret material. Name the hop, file or
  method, never the key, password or passphrase.
  **Why:** it becomes `AppError.message` and is shown in the UI. `review`
- **RS-16** Code is `rustfmt`-clean and clippy-clean with `-D warnings`.
  **Why:** a diff should show only meaning. `gate: fmt`, `gate: clippy`
- **RS-17** Unit tests go in `#[cfg(test)] mod tests` at the bottom of the file. Integration tests
  go under `crates/*/tests/`. A test that needs the SSH fixture returns early with a skip notice
  unless `HOPKEEL_IT=1`.
  **Why:** `cargo test` stays hermetic, and CI runs the networked tests on purpose. `gate: test`
- **RS-18** Where defaults pull in a heavy or unwanted backend (crypto, TLS, git, native build
  tooling), set `default-features = false` and list the features you need. Today that means
  `russh` with `ring`, `ssh-key`, and `git2` with `vendored-libgit2`. Any non-obvious choice gets a
  `Cargo.toml` comment.
  **Why:** less code, a smaller attack surface, and reproducible builds. `review`
- **RS-19** Every dependency passes `cargo deny check` and `cargo audit`. An ignored advisory goes
  only in `deny.toml`, with a `reason`.
  **Why:** supply-chain risk gets a recorded decision. `gate: deny`
- **RS-20** A pinned pre-release (`=2.0.0-rc.x`) carries a comment explaining why, and pins that
  must agree move together.
  **Why:** these pins break one another silently. `review`
- **RS-21** Never commit `todo!` or `unimplemented!`.
  **Why:** they are runtime panics. `gate: clippy` (`todo`; `unimplemented!` is `review`)

## Tauri boundary (commands, capabilities, CSP, IPC)

- **TB-01** Every command returns `Result<T, AppError>`.
  - `AppError` has the fields `{ kind, message, details }`.
  - `kind` is a stable PascalCase string, mapped in `From<CoreError>`.
  - `details` is set only for errors the UI renders specially, such as `HostKeyMismatch`.

  **Why:** the UI branches on `kind`, never by parsing `message`. `gate: bindings` + `review`
- **TB-02** Adding a command touches four places:
  1. `collect_commands!` in `main.rs`;
  2. `COMMANDS` in `build.rs`;
  3. `allow-<name>` in `capabilities/default.json`;
  4. the regenerated `bindings.ts`.

  **Why:** the ACL rejects any command that is not declared and allowed.
  `gate: bindings` + `review`
- **TB-03** Capabilities are minimal. Today they are the app's own `allow-*` permissions plus
  `core:event:default`, `dialog:allow-open`, `dialog:allow-save` (the ssh_config export's save dialog; the path is validated in Rust) and the custom window frame's `core:window:*` set
  (minimize, toggle-maximize, internal-toggle-maximize for the drag region's double-click, close,
  start-dragging, is-maximized), plus `set-fullscreen` for a remote desktop tab's Full screen action (M3b G7). Edge resizing is native (tauri-runtime-wry), so
  `start-resize-dragging` is not granted. `src-tauri/tauri.macos.conf.json` replaces the whole
  `app.windows` array (JSON Merge Patch), so it repeats title, width, height, minWidth and
  `dragDropEnabled`: keep it in sync with `tauri.conf.json`. `src-tauri/tauri.windows.conf.json` does the same on
  Windows. `dragDropEnabled` is on only on Linux (ruling P22, OS file drop on the Files view); macOS and Windows keep it
  off because their native handler swallows HTML5 drags (host drag-to-move). A new plugin permission needs a stated reason in
  the change.
  **Why:** the webview is the attack surface. `review`
- **TB-04** The CSP stays strict: no remote origins, no `unsafe-eval`, no new relaxations. The one
  relaxation, `style-src 'unsafe-inline'`, is required by xterm.js alone: it creates `<style>`
  elements at runtime and takes no nonce we can supply. Task 22 measured it by serving the visual
  harness with `style-src 'self'`: the browser blocked xterm's scrollable element style (one per
  terminal) and its DOM renderer's row and theme styles (the WebGL fallback, P-06). Task 24 replaced
  Radix with Base UI and re-measured with the palette and a card menu open: every non-Vite violation
  came from xterm, none from Base UI, whose scroll lock writes through the CSSOM. (Base UI's `Select`
  and `ScrollArea` do render `<style>`; using them would need its `CSPProvider` nonce.)
  `tauri.conf.json` cannot hold a comment, so the README's security note carries the same reason.
  Remove the relaxation if xterm gains nonce support. React's `style` prop is not affected:
  it writes through the CSSOM, which CSP does not govern.
  **Why:** the CSP is the second wall if the webview is compromised. `review`
- **TB-05** Commands are thin. They parse and validate arguments (`parse_id`), then call an
  `AppState` method or core, and blocking work goes through `blocking()`.
  **Why:** the logic stays testable without a Tauri runtime. `review`
- **TB-06** Validate every argument in Rust: ids, paths, sizes and enum strings.
  **Why:** the webview is untrusted input. `review`
- **TB-07** Streams use `Channel`, and terminal bytes go raw as `Channel<ArrayBuffer>` with credit
  flow control (`session_ack`, a 16 MiB unacked cap). `emit` events are only for rare app-wide
  notices (`PROMPT_EVENT`) and for `TUNNEL_EVENT` (ruling P56): a tunnel auto-started when its host
  connects has no caller holding a `Channel`, so its status reaches the UI only as an event.
  Traffic ticks stay at most one per second per tunnel; the duplicate `Channel` send of the same
  status is kept only for `start_tunnel` callers.
  **Why:** events serialise to JSON and have no backpressure. `review`
- **TB-08** A type the UI needs that is not in a command signature is registered with `.typ::<T>()`
  or `.constant()`. It is never re-declared in TypeScript.
  **Why:** there is one source of truth. `gate: bindings`
- **TB-09** Secrets never cross to the webview unasked. There are two deliberate exceptions:
  - the recovery key, returned once by `setup` and held only in component state, never a store;
  - answers and passphrases the user types, which go *to* the backend and are wrapped in
    `SecretString` immediately (`prompt.rs`).

  Sealed env values are copied by the backend (`copy_env_value` writes from Rust and never returns
  the value); Hopkeel never sends them to the webview (ruling P100: no Reveal; a sealed row stays
  masked and changes by typing a new value). The webview reads the clipboard only through the
  browser's own API, during a user gesture; Hopkeel has no command that returns clipboard contents
  (ruling P123). Pasting clipboard text into a terminal is user input, whichever way it is pasted.

  **Why:** webview memory is not a place for secrets. `review`

## Testing

- **T-01** Every behaviour change ships with a test that fails without it, and every bug fix adds a
  regression test.
  **Why:** otherwise it regresses silently. `review`
- **T-02** UI tests use Vitest, Testing Library and jsdom, in `X.test.tsx` beside the file. Query
  by role or label and drive the UI with `userEvent`, not by class names.
  **Why:** tests that use accessible queries also check accessibility. `gate: test`
- **T-03** Mock IPC at the `bindings` module (`vi.mock("../bindings", …)`), and stub heavy children
  such as `TerminalView` and the xterm addons at their module boundary.
  **Why:** one seam, so the tests survive refactors. `review`
- **T-04** Reset every zustand store a test touches (`useX.setState(...)` in `beforeEach`).
  **Why:** module stores leak state between tests. `review`
- **T-05** Rust tests use `tempfile` directories. The cheap-scrypt `test-kdf` feature is enabled
  only from dev-dependencies, never by a dependent.
  **Why:** tests stay fast, and a weak KDF can never ship. `review`
- **T-06** Run the SSH integration gate when touching `ssh/`, `session.rs` or `prompt.rs`.
  **Why:** mocks don't speak SSH. `gate: test` (`HOPKEEL_IT=1`)
- **T-07** No sleeping to wait for timing. Use `vi.useFakeTimers()` in the UI, and in Rust a polling
  helper with a timeout (`until(...)`).
  **Why:** sleeps are slow and flaky. `review`

## Accessibility

- **A-01** Use native interactive elements (`button`, `input`, `select`). Don't put a click
  handler on a `div` or `span`.
  **Why:** native elements get focus and keyboard behaviour for free. `gate: lint` (jsx-a11y)
- **A-02** Every control has an accessible name. Icon-only buttons get an `aria-label`, such as
  `` `Close ${title}` ``.
  **Why:** screen readers announce the name. `gate: lint` + `review`
- **A-03** Composite widgets follow the WAI-ARIA patterns, with a roving `tabIndex` and the arrow,
  Home and End keys. `Tabs` (tablist) and `FolderTree` (tree) are the models.
  **Why:** users expect the platform's keyboard model. `review`
- **A-04** Dialogs and menus use the Base UI primitives (`@base-ui/react`, pinned exactly): `Dialog`
  and `Menu`, which handle the focus trap, Escape, arrow keys, typeahead and returning focus. Hopkeel
  uses Base UI primitives with its own components and CSS, not a component kit: no styled library
  and no Tailwind. A dialog passes `modal={DIALOG_MODAL}` (`"trap-focus"`, `features/prompts/dialog.ts`)
  and renders a `.dlg-overlay` backdrop; `modal={true}` would put Base UI's own full-window backdrop
  over the title bar. `app.css` keys on `OPEN_DIALOG` (`[role="dialog"][data-open]`) to make the
  page under a dialog inert. Prompts that must not close on an outside press set
  `disablePointerDismissal`. Never hand-roll a modal.
  **Why:** focus handling is easy to get subtly wrong. `review`
- **A-05** Errors use `role="alert"`, and transient notices and status changes use
  `role="status"`.
  **Why:** they are announced without moving focus. `review`
- **A-06** Everything is reachable by keyboard. App shortcuts never steal keys the shell needs:
  plain Ctrl+F, Ctrl+K and Ctrl+W inside the terminal reach the shell. A new shortcut is shown through the
  palette's `shortcut` field.
  **Why:** the terminal is the primary input surface. `review`
- **A-07** Colour is never the only signal; the tab state dots differ by shape and carry a state label. Motion
  respects `prefers-reduced-motion`, as in `theme/motion.css`. The dot shapes (`.dot` / `.node` in `app/app.css`):

  | State | Shape | Label |
  |---|---|---|
  | up | filled accent circle | Connected |
  | connecting | hollow accent circle | Connecting |
  | idle (restored, not connected) | dashed grey ring | Not connected (restored) |
  | failed | filled red diamond | Failed |
  | closed | hollow grey square | Closed |

  The left tab bar's full rows (owner R1, board OwnerTabs) carry a mark **only when a session needs a look**, and
  connected carries none; its collapsed icons show the badge above, or the row's mark in its place. The marks
  (`.lb-mark` in `app/tabbar.css`), each with its label as the accessible name and in the row's name:

  | Mark | Shape | Label |
  |---|---|---|
  | needs you (a transfer waits on an answer) | filled amber diamond ◆ | Needs you |
  | dropped or failed | hollow red ring ○ | Dropped |
  | finished while out of sight, not opened since | check ✓ | Finished, not seen |

  A vault's colour (session OS icons, vault dots, group headings) never stands alone either: the vault's name is in
  the row's second line, the vault tab and the heading.

  **Why:** colour-blind users and users sensitive to motion. `review`

- **A-08** Buttons: text, icon, or icon + text (owner rule, 2026-11-19). Decide by walking this
  list top to bottom; **the first match wins**. Never decide per screen; if an action is missing
  from the table below, add a row here in the same change.

  1. **Inside a dialog, a confirm prompt or a form footer** → **text**. Choices must read
     unambiguously (Replace / Keep both / Skip, Cancel / Sign in).
  2. **Destructive or irreversible** (delete, discard, remove, disconnect, stop several
     tasks at once such as Cancel all…) → **text**, in the danger style when
     it commits. Stopping one running task on its own row is not this rule: it is the table's
     Stop / cancel icon.
  3. **The one primary action of a surface** (a tab, a panel header, a run, an editor) → **icon +
     text**. At most one per surface; everything else in that bar follows rules 4–6.
  4. **No icon in the table below** → **text**. Never invent a glyph for a verb people would
     have to guess (Re-run failed, Install on hosts…, Rotate…).
  5. **Repeated on every row of a list or table** → **icon only**, but a row in a failed or
     attention state shows its recovery action (Retry, Answer) permanently, not on hover.
  6. **Toolbar or header action whose icon is in the table** → **icon only**.

  **Every icon-only button** has an `aria-label` that is the verb (A-02): on a toolbar or header
  the bare verb (`Pause all transfers`, `Refresh`); repeated per row, the verb plus the row's object
  (`Pause app.js`, `Retry app.js`), so names stay unique in a list (ruling P64). A text button
  whose visible word is a bare verb on a row (`Stop`, `Restart`) gets the same object in its
  `aria-label`. Every icon-only button has a tooltip with the same words plus its shortcut, and a 28 × 28 px hit
  target (30 in the title bar). **Icons:** inline
  stroke SVG, `currentColor`, 14 px in buttons (16 in the title bar), stroke 1.3–1.5,
  `aria-hidden="true"` (the button carries the name). On one surface, a glyph means one verb; a second verb that would
  share it is text. **Labels:** sentence case, a verb first, an
  ellipsis when the action opens a dialog (`Run again…`), never wrapped (`white-space: nowrap`).
  **Status is not a button:** a status cell shows an icon *plus* its text (check + `Exit 0`, cross +
  the error, spinner + `Running…`); colour is never the only signal (A-07). Counts and summaries
  stay text.

  | Action | Icon (shape) | Default form |
  |---|---|---|
  | Close / dismiss | × | icon |
  | New / add | + | icon (icon + text if primary: `+ New host`) |
  | New folder | folder with + | icon; never the bare +, which beside a New… menu would read as that menu |
  | Refresh / reload | circular arrow | icon |
  | Run / run again / connect | play triangle or circular arrow | icon + text when primary |
  | Stop / cancel a running task | filled square | icon for one task on its row; text when it stops many at once or is destructive (rule 2), and inside dialogs |
  | Pause / resume | two bars / play triangle | icon |
  | Retry | circular arrow | icon; stays visible on a failed row |
  | Copy / copy all | two overlapping squares | icon |
  | Edit | pencil | icon |
  | Reveal / open in folder | folder with arrow | icon |
  | Upload / download | arrow up / down into a tray | icon (icon + text if primary) |
  | Search | magnifier | icon (title-bar search is the pill) |
  | Filter | funnel | icon |
  | More actions | ⋯ | icon, opens a menu (menu items are text, each led by an icon, below) |
  | Tabs that do not fit (title bar) | — | text `+N` (rule 4), `aria-label` "N more tabs", opens a menu of those tabs |
  | Maximize / restore a region | ⤢ / ⤡ | icon |
  | View toggle (list / grid) | rows / grid | icon, `aria-pressed` |
  | Show / hide hidden items | eye / eye with slash | icon, aria-pressed |
  | Show / hide a panel (Views, Rail) | panel-split glyph | icon, aria-pressed (30 px in the title bar) |
  | Collapse / expand the left tab bar | panel with its left column and an arrow | icon, `aria-label` "Collapse tabs" / "Expand tabs", Ctrl+Shift+B |
  | Switch vault (the vault tab or row) | — | the vault's colour dot + name + chevron; `aria-label` "Vault: <name>, switch vault", opens the vault menu |
  | Snooze an action item (notification panel) | clock | icon, `aria-label` "Snooze <title> for 1 hour" |
  | Settings | gear | icon |
  | Notifications (title bar) | bell, with the count of action items | icon, `aria-haspopup="dialog"`, 30 px |
  | Sync center (title bar) | two chasing arrows, with the count of changes that need you | icon, `aria-label` "Sync center, N changes need you", 30 px |
  | Rename in place | pencil + dashed underline on the name | the name itself is the control |
  | Delete / remove / discard | — | text (rule 2) |
  | Remove row in a form (env variable, route hop; nothing is lost until Save, P89) | circle-minus | icon, `aria-label` "Remove <name>" |
  | Reorder handle | grip (six dots) | icon, `aria-label` "Reorder <name>"; drag, or Alt+↑ / Alt+↓ |
  | More info | i in a circle | icon + tooltip (Base UI Tooltip, opens on hover and focus) |
  | Seal / unseal a value (P94) | padlock: open, filled when sealed | icon, `aria-pressed`, `aria-label` "Seal <name>" / "Unseal <name>" |
  | Move a floating toolbar (remote desktop session) | grip (six dots) | icon, `aria-label` "Move toolbar"; drag, or ← / → |
  | Send Ctrl+Alt+Del (remote desktop session) | the keys' glyphs ⌃⌥⌦ | icon, `aria-label` "Send Ctrl+Alt+Del" |
  | Send keys (remote desktop session) | keyboard + chevron | icon, opens a menu of key combinations (menu items are text) |
  | Clipboard panel (remote desktop session) | clipboard | icon, `aria-pressed` while its panel is open |
  | Full screen / exit full screen | four corners pointing out / in | icon, tooltip with F11 |
  | Anything not listed | — | text (rule 4) |

  The circular arrow serves Refresh, Retry and Run again: on one surface pick **one** of those
  verbs for it, and any other verb there is text (ruling P67; e.g. Docker's Restart is text beside
  its Logs Refresh).

  Window caption buttons (minimize / maximize / close) are OS chrome and exempt from A-08.

  **Menu items** (owner, 2026-12-05) are text led by a 14 px icon in a slot every item keeps, so labels line up when
  an item has none. Every item names its icon by what it does, from `MENU_ICON` (`ui/src/app/menuIcons.ts`), or
  `null`; never from its words, so rewording a label never changes its icon. `MENU_ICON` uses this table's glyphs
  (Show in Hosts and Browse files take Reveal's; View the eye, Hide the eye with a slash; Cancel a transfer Stop's)
  plus some that lead menu items only and never stand alone on a button: trash (Delete / remove / discard / revoke /
  prune), pin (Pin / unpin tab), a panel split across (Split down), rows (Connection log), the grid (Pick for split
  view), scissors (Cut), a clipboard (Paste), a chain link (Copy link), a box with an arrow out (Copy to… another
  vault), an arrow to a bar (Move to…) and a turning-back arrow (Reopen closed tab). An action with no fitting glyph
  gets `null` and an empty slot, never a guessed one (rule 4). Destructive items keep the danger tone, icon included.

  **Why:** one rule set for every screen; dense lists stay scannable while decisions and
  destructive actions stay unambiguous. Owner, 2026-11-19. `review`

- **A-09** Context menus (owner rule, 2026-11-19). Anything a person would naturally right-click
  gets a context menu: list and table rows (hosts, folders, keys, identities, known hosts, snippets,
  tunnels, transfers, containers, files), tabs, panes, the folder tree including its blank area,
  and a terminal's text. A context menu is a **shortcut, never the only way**: every item in it is
  also reachable from a visible button, the row's ⋯ menu, a keyboard shortcut or the command
  palette.

  - **Opening.** Right-click, the `ContextMenu` key, and Shift+F10 all open it, at the pointer for a
    right-click and at the focused item for the keys. Right-clicking an unselected row selects it
    first; right-clicking inside a multi-selection acts on the whole selection and says so
    (`Delete 3 hosts…`). Render it through `ItemMenu` (Base UI `Menu`, A-04); never the browser's
    native menu, which stays suppressed except in text inputs.
  - **Contents.** Same items, same order and same labels as the row's ⋯ menu where one exists, so
    one list of actions serves both. Order: open/primary action first, then edit actions
    (Rename, Duplicate), then clipboard (Cut, Copy, Paste), then the rest, then a separator and
    destructive items last. Labels follow A-08's text rules (sentence case, verb first, "…" when
    a dialog follows) and show their shortcut on the right.
  - **Only what works here.** An item that cannot work for this target is left out, not greyed out
    (e.g. Paste appears only where a paste is valid). Grey out only an item whose absence would
    confuse, and say why: as visible text under the item inside the menu, tied to it with
    `aria-describedby` (ruling P88; WebKit shows no tooltip on a disabled item), or as a tooltip
    where the item stays hoverable.
  - **Clipboard.** Where items can be moved or duplicated (hosts, folders, snippets, files), Cut,
    Copy and Paste work file-explorer style, with Cmd/Ctrl+X/C/V. A cut item looks dimmed until it is
    pasted or Esc cancels. A pasted copy gets new ids and its own re-sealed secrets, but its jump
    hosts, identity and snippets still point at the originals (shared references, not copies).
    **Between vaults** (owner R3, board OwnerCopyMove), hosts and folders also have Copy to… and
    Move to… after the clipboard items, which open a destination picker and then a confirm; a Paste
    in another vault opens that same confirm pre-filled (Cut = Move, Copy = Copy), never a silent
    paste. Inside a team vault there is no Paste of its own items (no moves there); drags never
    cross vaults.
  - **One list.** A surface's ⋯ menu and its context menu render from one item list
    (`ui/src/app/ItemMenu.tsx`: `useItemMenu` + `ItemMenu`, through the one-menu registry); never a
    second array of the same items.
  - **Terminal.** Copy, Paste, Paste selection (only with a selection), Select all, Clear, Find…, then the tab's
    Split right / Split down / Broadcast… and the pane's Move items (P97). With Settings › Terminal › "Right-click
    pastes" on, right-click pastes and Shift+right-click opens the menu. While the program in the terminal reports
    the mouse, a plain right-click is the program's (no menu, no paste) and right-click with xterm's force-selection
    modifier (Shift; Option on macOS) opens the menu, so the program's pointer wins as its keys do. The shell's own keys still win (A-06): only
    Shift+F10 and the Menu key open it from the keyboard, and a hint shows only a key that works there (⌘C / ⌘V on
    macOS, the find key). Copy, Paste, Select all and Clear are also palette commands.

  **Why:** owner asked for right-click everywhere it is intuitive; one item list per surface keeps
  the ⋯ menu, context menu and palette in step. Owner, 2026-11-19. `review`

## Security and secrets

- **SEC-01** Plaintext secrets never appear in zustand stores, `localStorage`, logs, error
  messages, git history or test snapshots.
  **Why:** each of those places persists or travels. `review`
- **SEC-02** Device private keys never enter any git repository. Vault secrets are only
  `secrets/<id>.age`.
  **Why:** the vault syncs, and the device key must not. `review`
- **SEC-03** Host keys are checked strictly. A changed key is a hard block, with no override in
  the UI.
  **Why:** a changed host key is what a machine-in-the-middle attack looks like. `review`
- **SEC-04** No `dangerouslySetInnerHTML`, `eval`, `new Function` or remote scripts and content.
  **Why:** the webview holds a live SSH session. `review`, with the CSP as backstop
- **SEC-05** Fields for secrets use `type="password"` and a fitting `autoComplete`, and are
  cleared from component state after submit (as in `UnlockScreen`).
  **Why:** this shortens the secret's lifetime in JS memory. `review`
- **SEC-06** Links in terminal output are not opened until there is an opener capability and a
  confirm step.
  **Why:** terminal text is attacker-controlled. `review`
- **SEC-07** Every new dependency is justified in the change, and the audits pass: `cargo deny`,
  `cargo audit`, and `bun audit` after Task 20.
  **Why:** supply chain. `gate: deny` + `review`
- **SEC-08** Clean room: name no other SSH or terminal product, and copy no code, strings, assets
  or design from one (`CLEAN_ROOM.md`).
  **Why:** licensing and independence. `review`
- **SEC-09** A verifier change that newly accepts something bumps the vault format's major version
  (`FORMAT_VERSION` in `vault/store.rs`). That covers a new top-level folder, a new key type, a new
  manifest format and any relaxation of the write rule (`policy::may_write`). Older builds then open
  the vault read-only instead of judging the new changes refused. The bump lands in its own
  admin-signed change, before the first change that relies on the new rule: an older build that met
  the new change first would refuse it and never reach the bump on that line. `SUPPORTED_MAJOR` is
  what this build reads; a vault is bumped only when it starts relying on the new rule. New vaults
  keep `FORMAT_VERSION` (1.0) so older builds still write them; making a folder-access vault
  standard (`Vault::make_standard`) is the only change that writes 2.0 (`STANDARD_FORMAT`).
  **Why:** a team vault takes changes no member signed off the remote (review C1, 2026-12-05); an
  older build that refuses what a newer one accepts must never be in a position to judge them.
  `review`

## Performance (terminal-specific)

- **P-01** Terminal output takes one path: `Channel` bytes, then `frameBatcher` (at most 1 MiB per
  frame, one write in flight), then `term.write`, then `session_ack`. Output never goes into React
  state or a store.
  **Why:** a burst like `cat` of a large file must not re-render React or grow without bound.
  `review`
- **P-02** A session's frequent events (`Progress`, `Warning`) update only that session's slice.
  Each view selects its own session by id, and parents select only the list of ids, through
  `useShallow`.
  **Why:** one chatty session must not re-render every tab. `review`
- **P-03** Fit and resize only a visible terminal (`fitIfVisible`), and debounce the backend
  resize (50 ms).
  **Why:** a hidden tab measures 0×0, which would shrink the remote PTY. `review`
- **P-04** Register a global listener (keydown capture, pointerdown, `matchMedia`) once per owner,
  in an effect with a cleanup, never per row or per card.
  **Why:** listener counts would otherwise grow with the list. `review`
- **P-05** Build lookups once (`Set` or `Map`) instead of calling `find` or `includes` inside a
  loop, and filter large host lists in a `useMemo` keyed on its real inputs.
  **Why:** host lists grow, and O(n²) shows up in the UI. `review`
- **P-06** Use the WebGL renderer with a fallback: dispose it on context loss and continue on the
  DOM renderer.
  **Why:** a GPU reset must not kill the session. `review`

---

## Known gaps

These are places where the code violated a rule when this document was written. They are listed,
not fixed; each needs its own task. Row numbers are kept so references stay valid. Task 20 closed
rows 9, 11, 12, 13, 17, 18 and 25. Task 22 closed rows 1 to 8, 10, 14 to 16, 19 and 21 to 24 (row 20
had already been closed by Task 21: middle-click is on the tab `button`). Of those, row 19 keeps its
two `as` casts in `state/hosts.ts` `refresh`, each with a `// why:`, and row 21 keeps
`'unsafe-inline'` with its reason now in TB-04. Rows 26 to 28 apply as files are touched: Task 22
added `readonly` and `///` docs in the files it changed; the core files it touched (`ssh/auth.rs`,
`ssh/connection.rs`) have no pure public function for `#[must_use]`.

| # | Where | Rule | Suggested fix |
|---|---|---|---|
| 26 | `ui/src/**` (`readonly` is rare) | TS-08 | Apply it to new code. Add `readonly` to props and store arrays as files are touched. |
| 27 | `crates/hopkeel-core/src/lib.rs:1` (no `//!`), `error.rs:4` (`CoreError` undocumented); about 100 `pub` items without `///` (rough grep) | RS-07 | Add docs as files are touched. Consider `#![warn(missing_docs)]` on core once the count is low. |
| 28 | `crates/hopkeel-core/src/**` (no `#[must_use]` anywhere) | RS-06 | Add it to pure constructors and query functions as they are touched. Clippy's `must_use_candidate` (pedantic) can list them. |

Index keys on static lists from one response (`ImportDialog.tsx`, `AuthPromptDialog.tsx`, the
breadcrumb in `HostsTab.tsx`) comply with R-08.
