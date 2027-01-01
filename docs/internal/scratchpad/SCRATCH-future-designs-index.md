---
name: "SCRATCH-future-designs-index"
description: "This directory holds design docs for decisions LOCKED but NOT YET IMPLEMENTED. The principles are decided; the implementation is not built."
tags:
  - "yinz-compiler"
created_at: "2026-05-14"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Future Designs — Index

This directory holds design docs for decisions LOCKED but NOT YET IMPLEMENTED. The principles are decided; the implementation is not built.

Each doc in this directory has a **Status header** stating one of:
- **Locked** — design fully decided, not built
- **Decision-needed-before-implementation** — design leaning toward an approach but Patrick must confirm when the work is planned

---

## Designs Locked Here

| Doc | Status | One-line description |
|-----|--------|----------------------|
| [`docs/internal/scratchpad/SCRATCH-future-panic-safety.md`](SCRATCH-future-panic-safety.md) | Locked; task isolation built, supervisors not built | Errors auto-propagate; panics auto-isolate to `background` tasks. NO try/catch ever. Drop-on-scope-exit + supervisor pattern. |
| [`docs/internal/scratchpad/SCRATCH-future-supervisor.md`](SCRATCH-future-supervisor.md) | Locked, not built | Stdlib supervisor helpers (`supervise.alwaysRestart` with `backoff:`, `maxRestarts:` and `onPanic:` named parameters). Meta-rule: any long-running stdlib loop is supervised by default. |
| [`docs/internal/scratchpad/SCRATCH-future-self-references.md`](SCRATCH-future-self-references.md) | Locked (Approach A), not built | Self-referential shapes via relative pointers (~1 cycle/access). Opt-in via `self-referential` modifier or compiler-worked-out. |
| [`docs/internal/scratchpad/SCRATCH-future-arena.md`](SCRATCH-future-arena.md) | Locked (A1/A2), not built; Option B deferred | `arena {}` scope blocks are the default; explicit `Arena()` + `.reset()` deferred. |
| [`docs/internal/scratchpad/SCRATCH-future-http-framework.md`](SCRATCH-future-http-framework.md) | Locked, not built | Supervision-by-default HTTP server. |
| [`docs/internal/scratchpad/SCRATCH-future-packages.md`](SCRATCH-future-packages.md) | Locked design | Binary package format reserves space for may-block metadata, ownership signatures, kernel flags. |
| [`docs/internal/scratchpad/SCRATCH-future-release-mode.md`](SCRATCH-future-release-mode.md) | Open ideas | What `--release` still lacks: `ynz build --clean`, cross-compile, reproducible builds. The shipped flag is in [`IMP-release-mode.md`](../implementation/IMP-release-mode.md). |
| [`docs/internal/scratchpad/SCRATCH-future-string-ptr-len-overhaul.md`](SCRATCH-future-string-ptr-len-overhaul.md) | Locked direction, implementation deferred | Migrate strings from NUL-terminated C strings to `{ptr, len}` slices. Removes the NUL-byte footgun, makes `count` O(1). Multi-day rewrite across parser/codegen/runtime/stdlib. |
| [`docs/internal/scratchpad/SCRATCH-future-doc-generator.md`](SCRATCH-future-doc-generator.md) | Parking lot — direction confirmed | `ynz doc` command: generates structured HTML/JSON/Markdown docs from `///` leading comments + type signatures derived from the program structure. No `@param` tags — types ARE the structured docs. |
| [`docs/internal/scratchpad/SCRATCH-future-macos-platform-support.md`](SCRATCH-future-macos-platform-support.md) | Deferred (infra) | macOS dropped from CI 2026-06-01 (codegen golden tests x86_64-linux-pinned; some failures may be real macOS codegen differences unverifiable from Linux). Re-add `macos-latest` once codegen is validated + per-triple goldens recorded on a Mac. |

---

## Multi-file topics

Some future topics span several files:

| Index doc | Status | What's in it |
|-----------|--------|--------------|
| [`docs/internal/scratchpad/SCRATCH-future-gui-index.md`](SCRATCH-future-gui-index.md) | Direction locked | GUI & cross-platform apps. Webview-hosted native shell (Tauri/Capacitor model): one HTML/CSS/JS frontend → native binaries for web/desktop/iOS/Android. Files: `SCRATCH-future-gui-architecture.md` (model + decision), `SCRATCH-future-gui-capabilities.md` (device APIs + permissions), `SCRATCH-future-gui-build-targets.md` (per-platform compile + WASM web target). |

---

## Parking Lot — Mentioned but Not Yet Committed

These came up in conversation but were not committed to a design. They live here so we don't forget them; they're NOT promises.

- **Formal verification for NASA-grade software** (research). Yinz's type system + ownership rules give us a head start vs. C, but formal verification is a real research project. Triggered by: an actual user request from a regulated industry, or a specific safety-critical contract.
- **Option B arenas** (explicit `Arena()` + `.reset()` with lifecycle tracking) — deferred. Triggered by: a real user workload where A1/A2 scope-blocks aren't expressive enough (per-connection arenas, pooled arenas across iterations).
- **Self-referential shapes: fix-up on move or pin-in-place instead of relative pointers** — Yinz locks Approach A (relative pointers). Triggered by: Approach A turning out to have an unforeseen problem during implementation.
- **GPU dispatch for ML/compute** — referenced in "GPU dispatch" in [`docs/internal/scratchpad/SCRATCH-open-questions.md`](SCRATCH-open-questions.md). The teaching-language angle (jr devs writing GPU code via a clean abstraction) is interesting. Triggered by: ML stdlib work begins OR specific user workload.
- **Cross-crate monomorphization caching** — perf win mentioned during the design-lockdown conversation. Triggered by: compiler performance work; benchmark the impact on real workloads first.

---

## How to use this directory

- **Adding a future design doc**: write the doc with the Status header, add it to "Designs Locked Here" above, add an entry to [`docs/README.md`](../../README.md) index.
- **Adding a parking-lot idea**: write a bullet here only. No design doc until the trigger condition fires and Patrick approves implementation.
- **Promoting parking-lot to locked**: move the entry from "Parking Lot" to "Designs Locked Here", write the design doc, update [`docs/README.md`](../../README.md).
- **Implementing a locked design**: when it ships, move its content into `docs/internal/implementation/IMP-<feature>.md` (and `docs/reference/REF-<feature>.md` for user-facing behavior), delete or trim this SCRATCH file so the IMP file is the only home, and update [`docs/README.md`](../../README.md) (see [`.claude/rules/docs-checklist.md`](../../../.claude/rules/docs-checklist.md)).

---

## Cross-references

- [`docs/README.md`](../../README.md) (the main design index that links to these)
- Every new feature states what it needs at runtime and whether it works in the no-runtime `--kernel` mode; the relevant future docs are linked from there.
