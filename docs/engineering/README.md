# Engineering

[`standards.md`](standards.md) is Hopkeel's authoritative engineering standard. It holds the
numbered React, TypeScript, Rust, Tauri boundary, testing, accessibility, security and
performance rules. It also lists the gate commands that define "done" (Oxlint via
`cd ui && bun run lint`, `bun check`, `bun fmt`, Vitest, clippy and the Rust tests), the linter
and compiler settings, and a Known gaps table of current violations. Every change and every
review follows it.
