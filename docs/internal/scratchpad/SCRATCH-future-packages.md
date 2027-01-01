---
name: "SCRATCH-future-packages"
description: "Design notes on the compiled Yinz package binary format, specifying the per-export metadata (may-block flag, ownership signature, kernel-mode compatibility) it carries."
tags:
  - "yinz-compiler"
created_at: "2026-05-14"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Compiled Package Binary Format — Metadata

**Status**: Locked design, not built. No compatibility promise: the format may change between versions (see [`docs/internal/implementation/IMP-versioning.md`](../implementation/IMP-versioning.md)).

User spec target: [`docs/internal/implementation/IMP-packages.md`](../implementation/IMP-packages.md) (the source-level package model; this adds the BINARY format spec).

---

## The Decision

Yinz compiled packages (the binary artifact a Yinz library ships, equivalent to Rust's `.rlib` or Go's compiled archives) MUST embed enough metadata for downstream consumers to do all the compile-time analyses Yinz relies on **without re-parsing source**.

---

## What metadata the binary format must include

Per exported function/type/value:

| Metadata field | Purpose | Used by |
|----------------|---------|---------|
| **May-block flag** | Does this function (or anything it transitively calls) suspend on I/O or call a may-block FFI? | Concurrency analysis ([`docs/internal/implementation/IMP-no-function-coloring.md`](../implementation/IMP-no-function-coloring.md)) — consumers do whole-program wait-insertion across package boundaries |
| **Ownership signature** | Param-by-param: does it only read (a bare parameter), `change`, or `take`? Return value ownership. | Ownership analysis at call sites in consumer code. IDE muted-hint generation. |
| **Kernel-mode compatibility flags** | Does this require heap? Scheduler? Default panic handler? OS file I/O? | `--kernel` mode ([`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md)) — consumers in kernel mode must reject uses of incompatible package items at compile time |
| **Allocator requirements** | Does this use the default allocator implicitly, or accept one via `.in(...)`? | Allocator-aware code generation. Arena-allocator integration. |
| **LLVM attribute hints** | Does this function only read a parameter (gets the `readonly` LLVM attribute)? Const-binding contexts? | LLVM codegen in consumer — preserve aliasing optimizations across package boundaries |
| **Self-referential markers** | Which shapes have self-references? Which fields are internal references? | Self-references analysis ([`docs/internal/scratchpad/SCRATCH-future-self-references.md`](SCRATCH-future-self-references.md)) — consumer code can safely move/copy these shapes |
| **Diagnostic provenance** | Source-position info for error messages that point into a precompiled package | Compiler-error rendering — even when the source isn't available, errors still cite the original location |
| **Doc comments** | The `///` doc comments on exported items | IDE hover, doc-gen |

The on-disk field names must use neutral terminology (e.g., `mayBlock`, NOT `inferredMayBlock` — the banned-jargon list prohibits `infer*` in user-facing tooling output, and binary metadata field names can leak into debug output).

---

## Format design constraints

- **Versioned**: every binary package has a format-version field at a known offset. A consumer refuses a package whose format version it does not know.
- **Tagged sections**: metadata is stored in named sections (similar to LLVM bitcode or ELF sections), not at fixed offsets.
- **Self-describing**: metadata sections reference each other by ID, not by file offset. Reordering sections doesn't break references.
- **Size-prefixed**: every section has a size header so tools can list sections without parsing them.

The exact byte layout is not decided — this doc establishes the requirements, not the file format spec. Options to evaluate: an LLVM bitcode wrapper or a custom format; see what `cargo` does for `.rlib` and learn from it without copying.

---

## What this is NOT

- **Not the source-level package model** — that's in [`docs/internal/implementation/IMP-packages.md`](../implementation/IMP-packages.md). That document is about `ynz add`, `ynz_modules`, `yinz.toml`, etc.
- **Not the package registry** — registry hosting/auth/publishing is a separate design (no doc yet; will be in `docs/internal/implementation/IMP-registry.md` when it's time).
- **Not an ABI specification** — Yinz packages are compiled per-target-triple. ABI stability across versions isn't promised (per [`docs/internal/implementation/IMP-versioning.md`](../implementation/IMP-versioning.md)'s pre-release delete policy). This is the BINARY metadata format, not a stable wire protocol.

---

## Implementation notes

When compiled-package emission is built:

- Populate every field with real data from the compiler's analysis
- Carry the may-block, ownership and kernel-compat data from each package into the consumer's compiler analysis
- Test cross-package consumption end-to-end

---

## Cross-references

- [`docs/internal/implementation/IMP-packages.md`](../implementation/IMP-packages.md) (source-level package model — `ynz add`, `ynz_modules`, etc.)
- [`docs/internal/implementation/IMP-no-function-coloring.md`](../implementation/IMP-no-function-coloring.md) (consumer of may-block metadata for cross-package analysis)
- [`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md) (consumer of kernel-mode compatibility flags)
- [`docs/internal/scratchpad/SCRATCH-future-self-references.md`](SCRATCH-future-self-references.md) (consumer of self-referential markers)
- [`docs/internal/implementation/IMP-ownership.md`](../implementation/IMP-ownership.md) (consumer of ownership signatures for cross-package call-site analysis)
