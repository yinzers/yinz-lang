---
name: "IMP-release-mode"
description: "How `ynz build --release` and `ynz run --release` work: what a release program leaves out, which flags it refuses, how the dev-only switches are compiled out of the program, and why it adds no optimization."
tags:
  - "yinz-compiler"
created_at: "2026-12-29"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Release Mode (`--release`)

User spec: [`docs/reference/REF-tooling.md`](../../reference/REF-tooling.md) ("Release builds").

---

## What `--release` is for

Production safety and binary size, not speed. A release program has the same speed as a normal one: the normal build already runs the full optimizer (`default<O2>` plus backend O2), and a stronger tier did not pay off in a measured sweep (tested: search the git history for "release opt level sweep"; the tables are on card #4362).

- **Why no `-O3`:** across the nine sweep workloads, mid-end `default<O3>` and backend Aggressive moved runtime by no more than noise, and compile time did not change.
- **Why no LTO:** the runtime archive is built with rustc's LLVM 22 and the program with LLVM 18, so their bitcode cannot be linked; fat LTO inside the runtime alone gave no runtime gain.

---

## The release flag is a compiler input

`release` is the third field of the `BuildMode` salsa input (`no_auto_parallel`, `kernel`, `release`), read through `release_mode_input` in typeck and passed to `emit_artifact`. A database that outlives one build (`ynz watch`, the editor) recompiles when it changes.

Under `release` the compiler ignores the environment variables that change what it emits: `YNZ_NO_OPTIMIZE` and `YNZ_OPT_FORCE` (the tier is always `PipelineConfig::optimized()`), `YNZ_SOA_FORCE` and `YNZ_PREEMPT_CALLSITE_CHECKS`.

---

## How the dev-only switches leave the program

The runtime is one prebuilt archive embedded in `ynz`, so a `cfg` cannot remove code from it. Instead the runtime exports a release twin for each entry point that reads a dev-only variable, and codegen declares the twin's name when `release` is set (`RuntimeDecls::declare`):

| Normal entry point | Release twin | What the twin leaves out |
|---|---|---|
| `ynz_sensitive_to_string` | `ynz_sensitive_redacted` | `YNZ_REVEAL_SENSITIVE`: always `[REDACTED]` |
| `ynz_rt_init` | `ynz_rt_init_release` | `YNZ_ALLOC_COUNTER`, `YNZ_SKIP_RECURSION_DROP`, `YNZ_WORKER_THREADS` |
| `ynz_rt_shutdown` | `ynz_rt_shutdown_release` | `YNZ_SHUTDOWN_TIMEOUT_MS`, `YNZ_ALLOC_COUNTER_OUTPUT` |
| `ynz_siphash_init` | `ynz_siphash_init_release` | the all-zero key fallback |

Each pair shares one body that takes the env-derived values as parameters. The release link passes `--gc-sections`, so the normal entry points, which nothing references, are dropped together with their variable names. A driver test checks the release binary for each name.

---

## Hardening

`ynz_siphash_init_release` draws the key with `draw_siphash_key`. When `/dev/urandom` cannot be read (or the platform has no entropy source) it prints a message and exits with `1` instead of keeping an all-zero key, which would make map hashing predictable.

---

## Flags `--release` refuses

`--reveal-sensitive`, `--emit-ir`, `--no-optimize` and `--no-auto-parallel` (`crates/ynz-driver/src/release.rs`). The driver prints one message per flag with what to do instead and why, builds nothing, and exits with `2`. `--kernel`, `--keep` and `--json` are not dev-only and combine with `--release`.

---

## Link

`--release` adds `-Wl,--gc-sections -Wl,-s` to the link. The debug sections and symbol table come from the prebuilt runtime archive, since Yinz emits no debug information of its own. Measured on one small program: 6.47 MB, 4.76 MB with `--gc-sections`, 1.78 MB stripped, 0.53 MB with both.

Whether `--gc-sections` should also be in the normal build is decided separately (it changes the normal binary).

---

## Not built

`ynz build --clean`, cross-compiling with `--release --target`, reproducible builds and the musl default are in [`SCRATCH-future-release-mode.md`](../scratchpad/SCRATCH-future-release-mode.md) and [`IMP-compiler.md`](IMP-compiler.md).
