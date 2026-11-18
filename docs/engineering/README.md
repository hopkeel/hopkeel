# Engineering

[`standards.md`](standards.md) is Hopline's authoritative engineering standard. It holds the
numbered React, TypeScript, Rust, Tauri boundary, testing, accessibility, security and
performance rules. It also lists the gate commands that define "done" (Oxlint via
`cd ui && bun run lint`, `bun check`, `bun fmt`, Vitest, clippy and the Rust tests), the linter
and compiler settings, and a Known gaps table of current violations. The project skill
[`.claude/skills/hopline-standards`](../../.claude/skills/hopline-standards/SKILL.md) is a compact
checklist of the highest-value rules; it loads automatically whenever code is written or
reviewed. When the two disagree, `standards.md` wins.
