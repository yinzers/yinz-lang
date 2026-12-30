---
name: "SCRATCH-future-release-mode"
description: "Open ideas for `--release` that are not built: `ynz build --clean`, cross-compiling with `--release`, and reproducible builds. The shipped flag is in IMP-release-mode."
tags:
  - "yinz-compiler"
created_at: "2026-05-19"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# `--release`: what is still open

The shipped flag is described in [`IMP-release-mode.md`](../implementation/IMP-release-mode.md), and its user spec is in [`REF-tooling.md`](../../reference/REF-tooling.md).

The first version of this note said `--release` would add LLVM `-O3` for a 2-5x speed-up on numeric work, "stronger LLVM passes" and LTO. That does not hold: the normal build has run the full optimizer since M7, and measured stronger tiers and LTO gave no repeatable gain (tables on card #4362).

---

## Open questions

- Cross-compile: does `--release --target <triple>` work, or does it wait until cross-compilation lands separately?
- Reproducible builds: should release mode pin the LLVM version and pass order so two builds of the same source give byte-identical output?
- Crash reporting: a release program is stripped, so a crash shows no function names. Decide whether a separate symbol file is worth keeping.

---

## `ynz build --clean` (designed, not built)

| Command | Behavior |
|---|---|
| `ynz build --clean` | Clears the incremental caches, then does a full rebuild. |
| `ynz build --clean --release` | Clears the caches, then does a full release rebuild. |

What `--clean` clears:

- Type analysis results
- Ownership proofs
- Compiled output for unchanged files

`ynz watch` already rebuilds and restarts the program on every save, so it needs no `--run` flag. Behavior is in [`IMP-watch.md`](../implementation/IMP-watch.md).

---

## Cross-references

- [`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md)
- [`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md): `--kernel` flag (can combine with `--release`)
