---
name: "SCRATCH-future-string-ptr-len-overhaul"
description: "Deferred design notes on migrating Yinz strings from NUL-terminated C strings to {ptr, len} slices, covering rationale, migration scope, and the triggers that start it."
tags:
  - "yinz-compiler"
created_at: "2026-05-19"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# String Representation Overhaul — `{ptr, len}` Slices

**Status**: Locked direction, full implementation deferred. Triggers are listed below.

User spec target: [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) (already partially describes the SSO layout that anticipates this overhaul).

---

## The decision

Yinz strings will eventually be represented as `{ptr, len}` slices instead of NUL-terminated C strings. The migration affects the lexer, parser, typeck, codegen, runtime, and every string function.

Today, strings are C strings (NUL-terminated). The lexer rejects `\0` in string literals (Batch 5a.6) so NUL bytes never enter from source. The codegen-side defense-in-depth emits an ICE-style abort if a NUL ever sneaks in at codegen time — should be unreachable but loud-fails on regression.

---

## Why this overhaul exists

C strings have three problems Yinz will eventually need to solve:

1. **No embedded NUL bytes**. Today this is a footgun — `` `hello\0world` `` would silently truncate at runtime if the lexer didn't reject `\0` up-front. Real use cases that need embedded NULs:
   - **File I/O reading binary as a string-ish container** (file stdlib). Binary data has NULs everywhere.
   - **FFI with C libraries that use length-prefixed buffers.**
   - **Network protocols** (HTTP/2, gRPC, etc.) where some headers contain NULs.

2. **`count` is O(n) not O(1)**. With C strings, `.count()` requires `strlen` — walks the entire string until it hits a NUL. With `{ptr, len}`, `.count()` is a single load. Perf matters for any workload doing many length-related operations (parsing, validation, formatting).

3. **`strlen` in hot paths**. SIMD-accelerated `strlen` is fast but still wastes work compared to "length is in the value already." Pattern matching, substring extraction, and string concat all benefit from O(1) length access.

The flip side: C strings are simpler to interoperate with (the C ABI, FFI calls into libc, etc. all assume NUL termination). The overhaul needs a clean answer for FFI compat, given under "FFI" below.

---

## Migration scope

This is a multi-day rewrite. Layers affected:

**Parser**: relax the `\0` reject in `lex_backtick_content` (it was added in Batch 5a.6 as a defense). Once `{ptr, len}` is in place, embedded NULs are fine.

**Program structure**: string literals carry their byte content + length, same as today. No change.

**Typeck**: the `Type::String` representation doesn't change at the typeck layer — it's just a primitive. No typeck change beyond removing the post-overhaul-stale NUL-reject diagnostic.

**Codegen**: the big change. Currently strings are emitted as `*const i8` pointers to NUL-terminated byte arrays. New representation: a two-field LLVM value `{ ptr: *const u8, len: u64 }` (or a fat pointer). LLVM IR for every string operation (literal emit, `len`, `eq`, `concat`, etc.) needs updating.

**Runtime**: every C-ABI function in `crates/ynz-runtime/src/lib.rs` that takes or returns a string. Some examples that need new signatures:
- `ynz_print(s: *const i8)` → `ynz_print(ptr: *const u8, len: u64)` OR `ynz_print(s: YnzStr)` where `YnzStr` is the two-field slice value.
- All the `ynz_string_*` functions (`startsWith`, `endsWith`, `contains`, etc.).
- Map keys when keyed by string.

**Stdlib (when it lands)**: file I/O, regex, JSON parsing — every byte-touching API.

**SSO (small-string optimization)**: [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) already describes a 23-byte inline SSO layout. That layout's design anticipates `{ptr, len}` — the inline form stores bytes-and-length-and-cap inline; the heap form points-to-ptr + length-and-cap. So SSO is already designed for this overhaul.

**FFI**: the boundary never converts a string behind the user's back, because Golden Rule 1 says the compiler never makes a copy the user did not write. Passing a string to C code that needs NUL termination takes an explicit conversion the user writes (its name is not decided). The conversion returns a NUL-terminated copy that the user owns; the copy is freed when its owner goes out of scope, like any owned value. Reading a C string back is likewise an explicit conversion the user writes: it measures the C string with `strlen` and copies the bytes into a new `String` that the user owns. A `{ptr, len}` string that already has a NUL at `ptr + len` could be passed without a copy; whether the compiler may prove that and skip the conversion is open.

---

## Triggers to implement

Any one of these flips the calculus from "lexer-side reject is fine" to "we need the overhaul":

1. **A real use case needs embedded NULs in source-level strings.** The most likely is file I/O reading binary data into a string-typed buffer.

2. **A hot path's `strlen` shows up in profiles.** Once Yinz has real workloads being profiled, `strlen` in a tight loop is the kind of perf bug that justifies the multi-day rewrite.

3. **FFI design starts.** The C-ABI conversion will already be load-bearing; doing the overhaul at the same time consolidates the design pressure.

4. **A regression hits the codegen-side NUL-byte check.** If `crates/ynz-codegen/src/emit.rs`'s "embedded NUL at codegen time" ICE ever fires in real builds, it's a sign some upstream phase started producing NULs. The clean fix is the overhaul, not a per-phase audit.

---

## Current state (the defense-in-depth)

- Lexer rejects `\0` escape in string literals (Batch 5a.6). Source-level NULs can't enter strings.
- Codegen verifies no embedded NULs at emit time. Should be unreachable per the lexer reject; loud-fails as ICE if it fires (compiler bug indicator).
- Runtime's C-string handling stays as-is. `print`, `toString`, etc. assume NUL termination because that's what the codegen emits.

This state is correct and safe for today's workloads. The overhaul lands when one of the triggers above fires.

---

## Open sub-questions for the implementation

- **Representation**: thin pointer + separate length, OR fat pointer (a two-field `{ptr, len}` value)? Rust uses fat pointers for `&str`; Swift uses a more elaborate tagged representation. Probably fat pointer for Yinz simplicity.
- **Ownership**: Yinz has one `String` type, always owned. Keep it that way unless a real need for a separate read-only view type surfaces.
- **Encoding**: stay UTF-8-only (per [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) and the stdlib-design.md rule that text is always UTF-8). No change.
- **Concatenation semantics**: `a + b` allocates a new string today; preserve that. Document the perf cost.
- **C-ABI shim**: where does the shim live — in `ynz-runtime` (where the C calls happen) or a separate `ynz-ffi` crate?

---

## Cross-references

- [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) — the user-facing string spec; SSO layout already anticipates this
- [`docs/internal/implementation/IMP-strings.md`](../implementation/IMP-strings.md) — the design rationale for UTF-8 + SSO + locale-invariant case ops
- [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) (identical defaults on every platform; text is always UTF-8) — overhaul keeps UTF-8 default
- [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) (SIMD where available) — `{ptr, len}` enables SIMD-friendly bulk byte ops
- `crates/ynz-parser/src/lexer.rs` (Batch 5a.6 NUL reject) — relax this when the overhaul is built
- `crates/ynz-codegen/src/emit.rs` (codegen NUL defense-in-depth) — remove when the overhaul is built
