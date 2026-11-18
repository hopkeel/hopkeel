# Hopline engineering standards

This document is binding for every code change in this repository: features, fixes, refactors and
reviews. Each rule has an ID, a one-line **why**, and how it is enforced. When a rule and the code
disagree, either fix the code or list the conflict under [Known gaps](#known-gaps). Never quietly
pick one.

**How each rule is enforced**

| Tag | Meaning |
|---|---|
| `gate: check` | Type check: `bun run check` (today `npm run typecheck`) |
| `gate: test` | `bun run test` (today `npm test`), and `cargo test --workspace` |
| `gate: lint*` | `bun lint --no-script --max-warnings 0`. **Pending:** it is enabled once the toolchain's Bun has `bun lint`. Until then, a reviewer checks the rule. |
| `gate: fmt` | `cargo fmt --check` and `bun run fmt:check` |
| `gate: clippy` | `cargo clippy --all-targets -- -D warnings` |
| `gate: bindings` | `cargo test -p hopline export_bindings && git diff --exit-code ui/src/bindings.ts` |
| `gate: deny` | `cargo deny check` and `cargo audit`, the CI `supply-chain` job |
| `(T20)` | The tool setting that catches this is **planned in Task 20** and is not active yet. A reviewer checks the rule until then. |
| `review` | No tool catches this. The reviewer checks it on every change. |

---

## Done means the gates pass

A change is not done until every gate below passes on it. Paste the output tails into the task report.

```sh
# Rust: always
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo test -p hopline export_bindings && git diff --exit-code ui/src/bindings.ts

# UI: always (run in ui/)
bun run fmt:check
bun run check              # type check via `bun check`
bun run test               # Vitest
bun run build
bun lint --no-script --max-warnings 0   # enabled once the toolchain's Bun has `bun lint`; until then
                                        # the hooks and a11y rules are enforced in review

# SSH integration: when touching crates/hopline-core/src/ssh/**, src-tauri/src/commands/session.rs
# or src-tauri/src/commands/prompt.rs
scripts/it-up.sh && HOPLINE_IT=1 cargo test -p hopline-core --test it_ssh; scripts/it-down.sh

# Dependencies changed: also
cargo deny check && cargo audit
bun audit                  # in ui/
```

**Until Task 20 lands.** The package manager is still npm, and `ui/package.json` does not yet have
the `check` or `fmt:check` scripts. Run `npm run typecheck`, `npm test` and `npm run build` in
`ui/`, and skip `fmt:check`. Task 20 switches to Bun. Bun is decided.

**Lint warnings fail the gate.** `--max-warnings 0` turns every `warn` into a failure, including
`no-non-null-assertion`.

### Planned (Task 20), not current

- **`ui/tsconfig.json`** keeps `strict: true` and adds `noUnusedLocals`, `noUnusedParameters`,
  `noFallthroughCasesInSwitch`, `noImplicitOverride`, `noUncheckedIndexedAccess`,
  `noImplicitReturns` and `useUnknownInCatchVariables`. The last one is already implied by
  `strict`; it is listed so the intent is explicit.
- **Root `Cargo.toml`** gets workspace lints, and each crate sets `lints.workspace = true`:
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
  Because the gate passes `-D warnings`, every `warn` above fails the gate.

### Linter configuration: `ui/bunfig.toml`

The linter is `bun lint`. Do **not** set up ESLint, and do not create `bunfig.toml` yet; it is
added once the toolchain's Bun has `bun lint`. Below is the configuration to paste then. It goes
in `ui/` because ignore patterns are relative to `bunfig.toml`.

Bun turns on these rules by default: ESLint recommended, typescript-eslint recommended, and, with
`react` in `package.json`, `react-hooks/rules-of-hooks`, `react-hooks/exhaustive-deps` and
`react/jsx-key`. The docs list no "recommended" preset key for jsx-a11y, so the snippet lists
those rules one by one.

```toml
[lint]
ignorePatterns = ["src/bindings.ts", "dist/"]

[lint.rules]
# React hooks (requested)
"react-hooks/rules-of-hooks" = "error"
"react-hooks/exhaustive-deps" = "error"
# TypeScript (requested)
"@typescript-eslint/no-explicit-any" = "error"
"@typescript-eslint/no-non-null-assertion" = "warn"   # fails under --max-warnings 0
# Additions beyond the request (R-03, R-08, TS-05, TS-09); drop any the owner does not want.
# (react-hooks/rule-suppression is left out: Bun docs say it reports nothing from bunfig.toml.)
"react-hooks/no-deriving-state-in-effects" = "error"
"react/jsx-key" = "error"
"@typescript-eslint/ban-ts-comment" = "error"
"@typescript-eslint/consistent-type-imports" = "error"
# jsx-a11y (recommended set, listed rule by rule)
"jsx-a11y/alt-text" = "error"
"jsx-a11y/anchor-has-content" = "error"
"jsx-a11y/anchor-is-valid" = "error"
"jsx-a11y/aria-activedescendant-has-tabindex" = "error"
"jsx-a11y/aria-props" = "error"
"jsx-a11y/aria-proptypes" = "error"
"jsx-a11y/aria-role" = "error"
"jsx-a11y/aria-unsupported-elements" = "error"
"jsx-a11y/autocomplete-valid" = "error"
"jsx-a11y/click-events-have-key-events" = "error"
"jsx-a11y/heading-has-content" = "error"
"jsx-a11y/html-has-lang" = "error"
"jsx-a11y/iframe-has-title" = "error"
"jsx-a11y/img-redundant-alt" = "error"
"jsx-a11y/interactive-supports-focus" = "error"
"jsx-a11y/label-has-associated-control" = "error"
"jsx-a11y/media-has-caption" = "error"
"jsx-a11y/mouse-events-have-key-events" = "error"
"jsx-a11y/no-access-key" = "error"
"jsx-a11y/no-distracting-elements" = "error"
"jsx-a11y/no-interactive-element-to-noninteractive-role" = "error"
"jsx-a11y/no-noninteractive-element-interactions" = "error"
"jsx-a11y/no-noninteractive-element-to-interactive-role" = "error"
"jsx-a11y/no-noninteractive-tabindex" = "error"
"jsx-a11y/no-redundant-roles" = "error"
"jsx-a11y/no-static-element-interactions" = "error"
"jsx-a11y/role-has-required-aria-props" = "error"
"jsx-a11y/role-supports-aria-props" = "error"
"jsx-a11y/scope" = "error"
"jsx-a11y/tabindex-no-positive" = "error"
# "jsx-a11y/no-autofocus" is part of the upstream recommended set. It is left off because dialogs
# deliberately autofocus their first field; the owner decides whether to turn it on.
```

---

## React (React 18.3)

- **R-01** Call hooks only at the top level of a component or a custom hook.
  **Why:** React matches hook state to hooks by call order. `gate: lint*`
- **R-02** Every effect, memo and callback lists every reactive value it reads. Fix the code; never
  suppress the rule. Use a ref for a latest-value read, a stable callback, or a `key` reset.
  **Why:** stale closures are silent bugs. `gate: lint*` (`exhaustive-deps`). A suppression comment
  hides the bug from the linter as well, so this check must find nothing:
  `git grep -n "eslint-disable" -- ui/src`
  ❌ `}, [hostId]); // eslint-disable-line react-hooks/exhaustive-deps`
  ✅ `<HostEditor key={hostId} …/>`, or list the dependency.
- **R-03** Don't compute state in an effect. Derive it during render, and reset per-entity state
  with `key`.
  **Why:** an extra render, with one frame of wrong UI.
  `gate: lint*` (`no-deriving-state-in-effects`)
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
  **Why:** index keys move state onto the wrong row. `gate: lint*` (`jsx-key`) + `review`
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

- **TS-01** Use `strict` plus the stricter options planned in Task 20. Fix each error by narrowing
  or restructuring, never by silencing it.
  **Why:** this catches unchecked indexing, fallthrough and dead code.
  `gate: check` (`strict` today; the rest T20)
- **TS-02** No `any`. Use `unknown` and narrow it.
  **Why:** `any` switches checking off for everything it touches. `gate: lint*`
- **TS-03** No `as` assertion without a one-line `// why:` comment. Prefer a type guard,
  `instanceof` or `satisfies`. `as const` is always fine.
  **Why:** an assertion is an unchecked claim. `review`
  ❌ `const a = x as Partial<AppError>` ✅ `if (isAppError(x)) …`
- **TS-04** No `!` non-null assertion without a one-line reason. Null-check refs and lookups
  instead.
  **Why:** `!` turns a type error into a runtime crash. `gate: lint*` (warn, which fails the gate)
- **TS-05** No `@ts-ignore` or `@ts-nocheck`. `@ts-expect-error` is allowed only with a reason.
  **Why:** a suppression outlives the bug it hid. `gate: lint*` (`ban-ts-comment`)
- **TS-06** Model variants as discriminated unions on `type` or `kind`, the way the bindings do
  (`SessionEvent`, `PromptKind`). Make every switch exhaustive, either through a return type that
  forces it (as `applyEvent` does) or with a `never` default.
  **Why:** a new variant becomes a compile error, not a silent no-op.
  `gate: check` (`noImplicitReturns` T20) + `review`
  ✅ `default: { const _exhaustive: never = ev; return _exhaustive; }`
- **TS-07** `ui/src/bindings.ts` is the only source of IPC types and command calls. Never
  hand-write a type that mirrors a Rust DTO, and never edit the generated file.
  **Why:** the bindings gate keeps Rust and TypeScript in step. `gate: bindings`
- **TS-08** Mark props and parameters `readonly` (`readonly T[]`, `Readonly<…>`) when you do not
  mutate them.
  **Why:** it documents intent and blocks accidental mutation of store data. `review`
- **TS-09** Import types with `import type`, or with the inline `type` modifier.
  **Why:** it erases cleanly under `isolatedModules` and shows what is runtime.
  `gate: lint*` (`consistent-type-imports`)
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

- **RS-01** Core functions return `hopline_core::Result<T>` with the `thiserror` `CoreError`. Add
  a variant when a caller needs to branch, rather than matching on a string.
  **Why:** a typed error maps 1:1 to an `AppError.kind`. `review`
- **RS-02** Propagate errors with `?`, and add context by mapping into a variant that says what
  failed. Core does not use `anyhow`.
  **Why:** the user sees *which* file or hop failed.
  ✅ `format!("cannot read {p}: {e}")`, as in `known_hosts.rs`. `review`
- **RS-03** No `unwrap`, `expect` or `panic!` outside tests. Where an invariant truly holds, put
  `#[expect(clippy::unwrap_used, reason = "…")]` on the narrowest item.
  **Why:** a panic in a command kills the call, and on the main thread it kills the app.
  `gate: clippy (T20)`
- **RS-04** `unsafe` is forbidden.
  **Why:** nothing here needs it, and memory safety is the point of the core. `gate: clippy (T20)`
- **RS-05** Suppress a lint only with `#[expect(lint, reason = "…")]`, never a bare `#[allow]`.
  **Why:** an `expect` fails once the suppression stops being needed. `review`
- **RS-06** Put `#[must_use]` on pure functions and builders whose result is the point, and on
  guard types. Discard a `Result` with `let _ =` only for best-effort work: cleanup such as
  removing a temp file, a send to a receiver that may be gone, or a non-critical write. Add a
  comment where that is not obvious, as `record_recent` has.
  **Why:** a dropped error is a lost failure. `gate: clippy (T20 unused_must_use)` + `review`
- **RS-07** Every `pub` item in `hopline-core` has a `///` doc saying what it does, what it returns
  and which errors or invariants matter. Modules have `//!`.
  **Why:** the core is the API that the app and future front ends build on. `review`
- **RS-08** Plaintext secrets exist only inside `hopline-core`, in `secrecy` types (`SecretString`,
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
  `gate: clippy (T20 print_*, dbg_macro)`
- **RS-15** An error's `Display` text never contains secret material. Name the hop, file or
  method, never the key, password or passphrase.
  **Why:** it becomes `AppError.message` and is shown in the UI. `review`
- **RS-16** Code is `rustfmt`-clean and clippy-clean with `-D warnings`.
  **Why:** a diff should show only meaning. `gate: fmt`, `gate: clippy`
- **RS-17** Unit tests go in `#[cfg(test)] mod tests` at the bottom of the file. Integration tests
  go under `crates/*/tests/`. A test that needs the SSH fixture returns early with a skip notice
  unless `HOPLINE_IT=1`.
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
  **Why:** they are runtime panics. `gate: clippy (T20)`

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
  `core:event:default` and `dialog:allow-open`. A new plugin permission needs a stated reason in
  the change.
  **Why:** the webview is the attack surface. `review`
- **TB-04** The CSP stays strict: no remote origins, no `unsafe-eval`, no new relaxations. The
  existing `style-src 'unsafe-inline'` is recorded as a gap until its reason is written down.
  **Why:** the CSP is the second wall if the webview is compromised. `review`
- **TB-05** Commands are thin. They parse and validate arguments (`parse_id`), then call an
  `AppState` method or core, and blocking work goes through `blocking()`.
  **Why:** the logic stays testable without a Tauri runtime. `review`
- **TB-06** Validate every argument in Rust: ids, paths, sizes and enum strings.
  **Why:** the webview is untrusted input. `review`
- **TB-07** Streams use `Channel`, and terminal bytes go raw as `Channel<ArrayBuffer>` with credit
  flow control (`session_ack`, a 16 MiB unacked cap). `emit` events are only for rare app-wide
  notices (`PROMPT_EVENT`).
  **Why:** events serialise to JSON and have no backpressure. `review`
- **TB-08** A type the UI needs that is not in a command signature is registered with `.typ::<T>()`
  or `.constant()`. It is never re-declared in TypeScript.
  **Why:** there is one source of truth. `gate: bindings`
- **TB-09** Secrets never cross to the webview. There are two deliberate exceptions:
  - the recovery key, returned once by `setup` and held only in component state, never a store;
  - answers and passphrases the user types, which go *to* the backend and are wrapped in
    `SecretString` immediately (`prompt.rs`).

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
  **Why:** mocks don't speak SSH. `gate: test` (`HOPLINE_IT=1`)
- **T-07** No sleeping to wait for timing. Use `vi.useFakeTimers()` in the UI, and in Rust a polling
  helper with a timeout (`until(...)`).
  **Why:** sleeps are slow and flaky. `review`

## Accessibility

- **A-01** Use native interactive elements (`button`, `input`, `select`). Don't put a click
  handler on a `div` or `span`.
  **Why:** native elements get focus and keyboard behaviour for free. `gate: lint*` (jsx-a11y)
- **A-02** Every control has an accessible name. Icon-only buttons get an `aria-label`, such as
  `` `Close ${title}` ``.
  **Why:** screen readers announce the name. `gate: lint*` + `review`
- **A-03** Composite widgets follow the WAI-ARIA patterns, with a roving `tabIndex` and the arrow,
  Home and End keys. `Tabs` (tablist) and `FolderTree` (tree) are the models.
  **Why:** users expect the platform's keyboard model. `review`
- **A-04** Dialogs use Radix `Dialog`, which handles the focus trap, Escape and returning focus.
  Never hand-roll a modal.
  **Why:** focus handling is easy to get subtly wrong. `review`
- **A-05** Errors use `role="alert"`, and transient notices and status changes use
  `role="status"`.
  **Why:** they are announced without moving focus. `review`
- **A-06** Everything is reachable by keyboard. App shortcuts never steal keys the shell needs:
  plain Ctrl+F and Ctrl+K inside the terminal reach the shell. A new shortcut is shown through the
  palette's `shortcut` field.
  **Why:** the terminal is the primary input surface. `review`
- **A-07** Colour is never the only signal; the tab state dot comes with sr-only text. Motion
  respects `prefers-reduced-motion`, as in `theme/motion.css`.
  **Why:** colour-blind users and users sensitive to motion. `review`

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
not fixed. Task 20 covers the lint and strictness items (marked *T20*); the rest need their own
task. The rows are ordered by risk.

| # | Where | Rule | Suggested fix |
|---|---|---|---|
| 1 | `crates/hopline-core/src/ssh/auth.rs:185`, `:197` | RS-11 | Decrypting an encrypted private key runs the key's KDF on a runtime worker inside `load_key`. Run `decode` in `tokio::task::spawn_blocking`, moving a cloned `SecretString` into the closure. |
| 2 | `src-tauri/src/commands/session.rs:293`, `:304` | RS-11 | `build_hops` (age decrypt and a file read of `secrets/*.age`) and `known_hosts()` (reads `~/.ssh/known_hosts`) run inline in `async fn connect`. Wrap both in `state::blocking()`. |
| 3 | `ui/src/app/App.tsx:63-73` | R-16 | There is no error boundary, so one panel's render error blanks the whole app. Add a small class `PanelBoundary` around each `tabpanel`, the rail and `PromptHost`. |
| 4 | `ui/src/features/terminal/useSession.ts:55` | TS-10, TS-03 | The rejection is annotated `(e: AppError)` without checking it. Take `unknown` and narrow with a shared `isAppError` guard. |
| 5 | `ui/src/features/unlock/UnlockScreen.tsx:23`, `RecoverScreen.tsx:32`, `SetupScreen.tsx:34` | TS-03, TS-10 | `x as Partial<AppError>` and `x as { message?: string }`. Use the same `isAppError` guard. |
| 6 | `ui/src/features/prompts/PromptHost.tsx:12` | TS-10 | The `listen<PromptRequest>` payload is used without validation. Check `prompt_id` and `kind.type` before queueing it. |
| 7 | `ui/src/app/App.tsx:21`, `ui/src/app/Tabs.tsx:25`, `ui/src/features/hosts/HostsTab.tsx:43` | R-11, P-02 | These subscribe to the whole `sessions` map, so every `Progress` or `Warning` event re-renders the shell and every `TerminalView`. Select `useShallow((s) => Object.keys(s.sessions))`, and select per-tab data in each child. |
| 8 | `ui/src/features/hosts/HostsTab.tsx:42`, `ui/src/features/hosts/Keychain.tsx:15` | R-11 | `useHosts()` without a selector subscribes to the whole store. Use one selector per field. |
| 9 | `ui/src/features/hosts/HostTable.tsx:44-47` | R-03 | Selection pruning is state derived in an effect. Derive the pruned set during render, or reset it with `key`. |
| 10 | `ui/src/features/hosts/HostTable.tsx:49` | R-04 | The parent is notified through an effect that watches `sel`. Call `onSelectionChange` from the handlers that change the selection. |
| 11 | `ui/src/app/App.tsx:38`, `HostEditor.tsx:26`, `:28`, `FolderSettingsEditor.tsx:30`, `HostsTab.tsx:76`, `HostTable.tsx:47`, `:49` | R-02 *T20* | Seven `eslint-disable-line react-hooks/exhaustive-deps` comments. Fix the dependencies with a `key` reset, a stable callback or a ref, then delete the comment. |
| 12 | `crates/hopline-core/src/vault/store.rs:107`, `108`, `189`, `409`, `424`, `566`, `732`; `vault/resolve.rs:32`, `72`; `crypto/keystore.rs:137`; `import/ssh_config.rs:527`; `ssh/shell.rs:170`, `178`, `185`; `src-tauri/src/commands/hosts.rs:440`, `444`; `src-tauri/src/main.rs:62`, `74` | RS-03 *T20* | 18 non-test `unwrap`/`expect` calls. Return a `CoreError`, restructure so the invariant is in the types, or add `#[expect(..., reason)]`. |
| 13 | `ui/src/features/terminal/TerminalView.tsx:54`, `:72` (`host.current!`), `:121` (`s.error!`); `ui/src/app/Tabs.tsx:37`, `:44`; `ui/src/features/hosts/HostsTab.tsx:63`, `:70`; `FolderTree.tsx:64`, `:78`; `ViewEditor.tsx:41`; `ui/src/main.tsx:20` | TS-04 | Non-null assertions without a reason. Add guards; the `HostsTab.tsx:70` `find(...)!` followed by `filter(Boolean)` should use a type-guard filter. |
| 14 | `src-tauri/src/commands/session.rs:274`, `:395`; `crates/hopline-core/src/ssh/connection.rs:275` | RS-05 | `#[allow(clippy::too_many_arguments)]` without a reason. Use `#[expect(clippy::too_many_arguments, reason = "...")]` or pass a parameter struct. |
| 15 | `crates/hopline-core/src/ssh/auth.rs:15` (`Hop`), `:27` (`ResolvedAuth`) | RS-10 | Derived `Debug` on types that hold `SecretString`. `secrecy` redacts today, but one plain `String` field added later would leak. Write a redacting impl. |
| 16 | `ui/src/features/terminal/TerminalView.tsx:53` | R-05 | The toast `setTimeout` is never cleared, so it can `setToast` after unmount. Keep the timer and clear it in `init`'s cleanup. |
| 17 | `ui/src/features/prompts/PromptHost.tsx:18` | R-03 | `useEffect(() => setQueue([]), [locks])` resets state in an effect. Remount with `key={locks}` from the parent, or keep the queue in a store that `lock` clears. |
| 18 | `ui/src/features/terminal/useSession.ts:13` | TS-01 *T20* | `sessions[tabId]` is destructured without a guard, which fails under `noUncheckedIndexedAccess`. Return early when it is missing. |
| 19 | `ui/src/state/hosts.ts:32`, `:38` | TS-03 | `Object.keys(...) as …` and `patch as Partial<Store>`. Build a typed patch per key, or add a `// why:`. |
| 20 | `ui/src/app/Tabs.tsx:54`, `:60` | A-01 | `onAuxClick` (middle-click to close) sits on a `span`. Move it onto the tab `button`; the × button is already the keyboard path. |
| 21 | `src-tauri/tauri.conf.json` (`csp`) | TB-04 | `style-src 'unsafe-inline'` has no recorded reason. Document why it is needed, or remove it. |
| 22 | `ui/src/app/App.tsx:44-47`, `HostsTab.tsx:54-58`, `Keychain.tsx:21-25` | R-04 | The palette asks to open an editor through `useUi.editor`, and each view reacts in an effect and clears the field. Use a registry or a callback the view registers, and call it from the command. |
| 23 | `ui/src/app/App.tsx:33-38`, `:41`, `:90` | R-03, R-04 | Effects set state from state: they focus a new session, mirror `active` into `useUi`, and close the palette when `status` changes. Focus the new tab where the session is opened, derive `current` in one place, and close the palette in the handler that changes `status`. |
| 24 | `ui/src/features/terminal/TerminalView.tsx:101`, `HostTable.tsx:93`, `KeysPanel.tsx:169`, `IdentityEditor.tsx:97`, `CommandPalette.tsx:56`, `FolderTree.tsx:65`, `Tabs.tsx:33`, `:38`, `App.tsx:25`, `:28`, `common.tsx:49` | TS-03 | `as` without a reason. Narrow with `instanceof` for DOM targets, a guard for `ToolId` (`id in TOOLS`) and for `KeyType`, or add a `// why:`. |
| 25 | `ui/src/features/hosts/FolderTree.tsx:120` (`v.id!`) | TS-04 | Same as row 13. |
| 26 | `ui/src/**` (no `readonly` anywhere) | TS-08 | Apply it to new code. Add `readonly` to props and store arrays as files are touched. |
| 27 | `crates/hopline-core/src/lib.rs:1` (no `//!`), `error.rs:4` (`CoreError` undocumented); about 100 `pub` items without `///` (rough grep) | RS-07 | Add docs as files are touched. Consider `#![warn(missing_docs)]` on core once the count is low. |
| 28 | `crates/hopline-core/src/**` (no `#[must_use]` anywhere) | RS-06 | Add it to pure constructors and query functions as they are touched. Clippy's `must_use_candidate` (pedantic) can list them. |

Index keys on static lists from one response (`ImportDialog.tsx:11-12`, `AuthPromptDialog.tsx:22`,
`TerminalView.tsx:88`, the breadcrumb at `HostsTab.tsx:99`) comply with R-08. The Radix
`import * as X` lines are namespace imports, not assertions.
