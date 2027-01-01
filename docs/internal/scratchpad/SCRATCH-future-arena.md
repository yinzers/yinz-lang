---
name: "SCRATCH-future-arena"
description: "Design notes for Yinz arena allocators (scope-bounded memory pools): locked scope-block patterns plus a deferred explicit Arena API."
tags:
  - "yinz-compiler"
created_at: "2026-05-14"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Arena Allocators — Scoped Memory Pools

**Status**:
- **Locked, not built**: A1 (named scope) + A2 (anonymous scope) — the default arena patterns
- **Deferred**: Option B (explicit `Arena()` + `.reset()`) — power-user pattern, requires lifecycle tracking. Trigger: a real workload that A1/A2 cannot serve (for example a per-connection arena in a web framework).

User spec target: `docs/reference/REF-memory.md` (new file when implemented).

The code blocks below are sketches of unbuilt syntax. They do not build today, so none is tagged `ynz`.

---

## The Decision

Yinz supports arena allocators as scope-bounded memory pools. Allocations inside the scope use the arena (one-add-instruction allocation, zero-cost per-object cleanup); the entire arena is wiped in a single CPU instruction at scope exit. **10-100x faster than malloc/free for scope-bounded workloads.**

Default pattern: scope blocks (A1/A2). Power-user pattern: explicit Arena values (B, deferred).

---

## The Concept (for the engineering audience)

Default per-object allocation:
- Create a Player: allocator finds free memory, marks chunk as used (~20-100ns per allocation, plus bookkeeping memory)
- Delete the Player: allocator marks chunk as free (~20-100ns per deallocation)
- For millions of small allocations, bookkeeping dominates

Arena allocation:
- Ask for one big buffer upfront (say 10MB)
- Each allocation just bumps a pointer forward (~1ns)
- Per-object deletions are no-ops (don't track)
- Wipe the entire arena at scope end in one CPU instruction (memset or just reset the bump pointer)

**When this wins**: workloads with scope-bounded allocation lifetimes. Per-request data in web servers. Per-file parse trees in compilers. Per-frame state in games. Per-batch data in batch processors. **The Yinz compiler itself should use arenas internally** for parse/typeck/codegen — see "Yinz compiler should eat its own dogfood" below.

**When this doesn't fit**: long-lived objects (global config, database connection, cached lookup tables). These need traditional heap allocation that survives across many scopes.

---

## A1 — Named scope (the most common pattern)

Sketch (does not build today):

```text
arena scratch {
  let users: Array<User> = []              // allocated in 'scratch'
  let nameMap: Map<String, User> = {}      // allocated in 'scratch'
  let buffer: String = ``                  // allocated in 'scratch'

  process(users)
}  // scratch (and everything in it) freed in one operation
```

Inside an `arena <name> { ... }` block, the default allocator IS the arena. Every allocation within the block (such as creating an `Array` or `Map`) uses the arena unless explicitly overridden. The arena lives for the scope; everything in it dies when the scope exits.

The IDE shows muted `.in(scratch)` after each allocation — per the [compiler-fills-it-in rule](../../../.claude/rules/inference.md), the allocator choice is worked out from context and rendered as a muted hint.

---

## A2 — Anonymous scope (when you don't need to reference the arena)

Sketch (does not build today):

```text
arena {
  let temp: Array<Int> = []
  let bigBuffer: String = ``
  computeStuff(temp, bigBuffer)
}  // arena wiped here
```

Identical to A1 except no name. Use when no code inside the scope needs to reference the arena explicitly (passing it to other functions, etc.). Cleaner syntax for the simple case.

---

## Option B (deferred) — Explicit Arena values

Sketch (does not build today):

```text
let scratch: Arena = Arena()                    // manually create an arena
let users: Array<User> = Array<User>.in(scratch)      // explicit per-allocation
let names: Map<String, User> = Map<String, User>.in(scratch)
process(users)
scratch.reset()                          // manually wipe
```

This is the power-user pattern. Use cases A1/A2 don't cover:

- **Cross-function arenas**: a per-connection arena passed to many handlers. The arena outlives any one function's scope.
- **Pooled arenas**: reuse the same arena across iterations to avoid the allocator overhead of `Arena()` itself. (Per-iteration: `scratch.reset()` instead of dropping and recreating.)
- **Multi-arena patterns**: several arenas in flight, allocate to specific ones based on how long each allocation must live.

### What Option B needs

The compiler safety story for Option B requires **lifecycle tracking comparable to the compiler's ownership checking**:

- An `Arena()` value can be passed to other functions. The compiler must track ownership and ensure the arena is wiped exactly once: by `.reset()` at the end of its use, or by being dropped (dropping also wipes).
- Allocations inside the arena hold references to it (otherwise the arena could be dropped while values are still live). The compiler must enforce that the arena lives at least as long as every allocation in it.
- On every code path through the function (every branch, every early return, every panic), the analysis must verify that the arena is wiped and that no allocation outlives it.

A1/A2 sidestep the analysis entirely because the scope itself sets how long everything lives — no tracking needed. The compiler just checks "scope started" → "scope ended" → wipe.

---

## Performance characteristics

A1/A2 allocation:
- Bump-pointer allocation: ~1ns (one ADD)
- Per-object delete: 0ns (no-op)
- Scope-exit wipe: 1 instruction (reset the bump pointer)
- Memory overhead: arena buffer pre-allocated; unused tail is wasted memory
- Cache: contiguous allocations get cache-friendly layout

Compared to malloc/free:
- Malloc per object: ~20-100ns (allocator searches for free space)
- Free per object: ~20-100ns
- For 1000 small objects: malloc/free ≈ 20-200μs total; arena ≈ 1-2μs total. **10-100x speedup.**

The win is largest for many-small-allocations workloads. For a few large allocations, malloc isn't much worse.

---

## Yinz compiler should eat its own dogfood

The Yinz compiler is a textbook arena workload:

- **Parse phase**: syntax-tree nodes for one file live until the next file's parse. → one arena per file, wipe at end.
- **Type check phase**: the compiler's working state for one function lives until the next function. → one arena per function.
- **Codegen phase**: LLVM IR builders for one module live until next module. → one arena per module.

Rust's compiler uses arenas heavily internally. Salsa (our incremental framework) plays well with arena patterns.

This is internal compiler work; it has nothing to do with the user-facing arena syntax above.

---

## Kernel-mode compatibility

In `--kernel` mode (see [`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md)), the default allocator doesn't exist. `arena {}` blocks still WORK — they need a base allocator to get their buffer from, which the user injects via `runtime.setAllocator(myKernelAllocator)`. Once that's set, `arena {}` blocks function normally.

This is one of the kernel-mode wins: the bump-pointer allocator pattern is perfect for kernels (deterministic, fast, no fragmentation). Arenas work AS WELL in kernel mode as in regular mode — no kernel-specific limitations.

---

## Implementation notes (A1/A2)

- Arena life: scoped to the block. Compiler generates "create arena" at block entry and "wipe arena" at block exit (including all panic-unwind paths).
- The arena's underlying buffer is itself heap-allocated via the default allocator (or user-provided in kernel mode). The arena trades a single big allocation for many small ones.
- Buffer sizing: starts at some default (e.g., 4KB). On overflow, allocates an additional chunk via the default allocator. Multiple chunks all wipe together at scope end.
- Escape checking: values allocated in the arena cannot escape the arena's scope. Compile error if you try to return one or store it somewhere outliving the arena.
- Compiler should be able to do escape analysis to PROVE values don't escape, allowing the user to forget about it most of the time.

Still to settle: thread safety (arenas are typically single-threaded for performance; what's the cross-thread story?), error messages for escape violations, and the IDE hint protocol for muted `.in(arena)` annotations.

---

## Implementation notes (Option B)

If/when Option B is implemented:

- Add an `Arena()` function in stdlib that returns an arena
- Add a `.reset()` function
- Implement the lifecycle analysis
- Compile error if allocations are still live when the arena is wiped or dropped
- IDE hints for arena ownership patterns

---

## Cross-references

- [`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md) (arenas work in kernel mode if user provides base allocator)
- [`docs/reference/REF-ide-hints.md`](../../reference/REF-ide-hints.md) (muted `.in(arena)` rendering protocol)
- [`docs/internal/implementation/IMP-ownership.md`](../implementation/IMP-ownership.md) (escape-analysis rules apply to arena-allocated values)
