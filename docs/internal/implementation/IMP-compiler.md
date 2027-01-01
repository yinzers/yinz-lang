---
name: "IMP-compiler"
description: "Design document for compiler and IDE language server implementation. Not user-facing."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Compiler Design — Performance, Incremental Builds, IDE

Design document for compiler and IDE language server implementation. Not user-facing.

---

## Primary Design Goal — Fast Incremental, Thorough Full Builds

**Runtime performance is never sacrificed for compile speed.** LLVM optimization, ownership analysis, generating a specialized version per type — all of this takes time and stays in the full build.

**Incremental build speed is aggressively optimized.** A developer changing one file should not wait for the whole project to recompile. The goal: sub-second recompile for single-file changes in typical projects.

---

## Compile-Speed Targets

Yinz targets two speeds:

- **Full builds** keep every optimization, including ownership analysis and per-type specialization, and may take Rust-like time: they happen once, then incremental takes over.
- **Incremental builds** recompile only what changed (see "Incremental Compilation Strategy").

---

## Build Modes

`ynz build` always runs the LLVM optimization pipeline. `ynz build --no-optimize` compiles at `-O0` for faster compiles; program behavior is identical in both modes. `ynz build --release` and `ynz run --release` build the program you give to other people: dev-only switches left out, stripped link, hardened hash seed, and the same optimizer as the normal build ([`IMP-release-mode.md`](IMP-release-mode.md)).

Three more switches change what the compiler emits: `--release`, the hidden `--no-auto-parallel` flag, which turns auto-parallelization off (`ynz build` and `ynz run`), and `ynz build --kernel`, which turns it off and rejects `wait`, `background`, `sleep` and channels (`crates/ynz-driver/src/main.rs:83-89`, `:290-293`). They are compiler inputs, not environment variables: the driver stores all three in the `BuildMode` salsa input (`crates/ynz-driver/src/main.rs:232-235`, `crates/ynz-driver/src/build.rs:156`, `:224`, `:512`, `crates/ynz-parser/src/db.rs:36-46`), and the typeck and codegen queries read it through `no_auto_parallel_input`, `kernel_mode_input` and `release_mode_input` (`crates/ynz-typeck/src/queries.rs:698-705`), so one database that outlives a build (`ynz watch`, `crates/ynz-watch/src/db.rs:64-66`) recompiles when a switch changes. `--no-optimize` is still passed to codegen as the `YNZ_NO_OPTIMIZE` environment variable (`crates/ynz-driver/src/main.rs:247-249`).

---

## Generics — One Specialized Version per Type, Deduplicated

Yinz generates a specialized version per concrete generic instantiation (each concrete type combination produces its own specialized machine code), so generic code has no runtime dispatch cost. To keep compile time from growing with the number of files that use the same instantiation, the compiler tracks generated instantiations in a **shared instantiation cache** keyed by `(type-path, concrete-type-arguments)` and deduplicates identical instantiations across the build graph.

### Why deduplication is the default

Without deduplication every file that uses `Array<String>` would compile its own copy. With it, identical instantiations from different files share LLVM IR: compiled once, linked everywhere. Specialization keeps its speed and compile time stops scaling with the number of users of a type.

### Auto-promotion (codegen-only)

Auto-promotion checklist:
- **Codegen**: shared instantiation cache active by default in all build modes. Always applies when the compiler proves two instantiations are identical-modulo-call-site (same type, same generic arguments, same `follows` constraints).
- **Muted IDE hint**: not applicable — there's no source-level "rewrite to share" form. The user wrote ordinary generic code; the compiler handled the dedup.
- **Tier 3 lint suggestion**: not applicable — same reason.

### Salsa integration

The deduplication cache is keyed by Salsa queries ([`docs/internal/implementation/IMP-compiler-language.md`](IMP-compiler-language.md)) so it persists across builds. An identical instantiation from unchanged source need not be recompiled. Combined with Yinz's incremental compilation, this means: edit one file, recompile that file's changes only, and any unchanged-but-shared generic instantiations stay cached.

### Cross-references

- [`docs/internal/implementation/IMP-compiler-language.md`](IMP-compiler-language.md) for the Salsa caching model.

---

## Incremental Compilation Strategy

### What gets cached between builds:
- **Type signatures** (Pass 1 output) — cached per file. Only invalidated when exports change.
- **Ownership proofs** — cached per function. Only reruns when function body changes.
- **Compiled output** — cached per file. Only reruns when source changes.
- **Import graph** — tracks which files depend on which. Determines what to invalidate on change.

### What triggers recompilation:
- Changed file → recompile that file
- Changed file's exports changed → recompile all importers (transitively)
- Changed file's exports unchanged (internal refactor) → only recompile that file

The multi-pass type system supports this: Pass 1 (type signatures) is almost always cached. Only Pass 3 (function body compilation) reruns for changed files.

### Parallelism:
- Independent files compile in parallel across CPU cores.
- The import graph determines which files are independent.
- Files with no shared dependencies compile simultaneously.

---

## Watch Mode Implementation

`ynz watch` is a long-running daemon holding one `CompilerDb`. File saves mutate `SourceFile.text` salsa inputs; salsa invalidates and recomputes only the changed query results. Target: sub-second warm rebuild for single-file edits.

Quick-start: `ynz watch foo.ynz` — builds + re-runs on every save. `--check` skips the run step. `--json` emits a structured NDJSON event stream on stdout.

See [`docs/internal/implementation/IMP-watch.md`](IMP-watch.md) for full architecture: daemon model, file-watcher integration, child process lifecycle, `--json` schema, memory-defense layers (LRU caps + periodic DB rebuild + RSS polling), debounce strategy, and cross-platform notes.

---

## IDE Language Server — Incremental Analysis

The language server (LSP implementation) does incremental analysis, not full-project reanalysis on every keystroke.

### Rust-analyzer approach (what to emulate):
- Demand-driven analysis — only analyze what the IDE needs right now
- Salsa-style incremental computation — cache everything, invalidate only what changed
- File-level granularity — change one file, re-analyze that file and its immediate dependents

### What the IDE computes incrementally:
- **Type errors** — per function, re-runs when function body changes
- **Ownership violations** — per function, re-runs when function body or its callees change
- **Unused imports** — per file, lightweight
- **Unused exports** — project-wide, one query that joins each file's memoized export and import lists; an edit re-reads only the edited file's lists
- **Missing return paths** — per function
- **Autocomplete** — served from the export index (always cached, updated on save)

### What's NOT incremental (runs on save, not on keystroke):
- Duplicate code detection — requires cross-file analysis, heavier
- Execution plan visualization — requires full dependency graph for the function

### Performance targets:
- Autocomplete response: < 50ms
- Error highlighting after keystroke: < 100ms
- Full file re-analysis on save: < 500ms
- Project-wide analysis (duplicate detection, unused exports): < 2s for typical projects

These are targets, not guarantees. The architecture should be designed to hit them in typical project sizes (< 100k lines of Yinz code).

---

## IDE Export Index

The export index is the data structure that powers autocomplete and auto-import. Built at project load time, updated incrementally on file save.

Contents:
- Every exported symbol (functions, types, options) across all project files
- Every standard library symbol (always present — stdlib is built into the compiler)
- Every symbol from installed packages

The index maps: symbol name → file path → type signature.

IDE uses this for:
- Autocomplete: type a name, index returns all matching exports and their types
- Auto-import: type an unknown name, index finds which file to import from
- Hover documentation: index returns the type signature and any doc comments

---

## Bounds-Checked Indexing — Safety Rationale

`items[5]` reads through `.get(5)` and returns the item itself; a read or a write of a position the list does not hold stops the task with a teaching error (see [`IMP-collections.md`](IMP-collections.md), "Bracket Sugar"). There is no read that runs past the end and returns garbage.

**Why**: out-of-bounds access is a common cause of crashes and buffer overflows, so the compiler checks every list position before it reads or writes it (Golden Rule 2).

**Performance**: `.get(index)` on a list compiles to a bounds check and a branch to a failure call. A `FixedArray<T>` read with a constant position inside the list gets no check. A `Map` read keeps the `Maybe` form: `.get(key)` returns `Maybe<V>`; a `String` read is checked like a list read (`IMP-collections.md`).
