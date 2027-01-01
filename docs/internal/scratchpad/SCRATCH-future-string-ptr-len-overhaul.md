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

## Inline-or-Heap Layout, NFC Flag, Locale Case and Scalar-Fallback CI (locked, not built)

The built string design (UTF-8 always, a 16-byte header before the bytes, SIMD search) is in [`IMP-strings.md`](../implementation/IMP-strings.md). Everything in this section is a locked design with no code. None of it is compiled, tested or measured.

### Small String Optimization — 23-byte Inline Threshold

**This is not a maximum string length.** Strings can be any length up to available memory (the length field is `Int`, 64-bit). The 23-byte threshold controls only where the bytes live, transparently to user code.

| String length | Storage | Access cost |
|---|---|---|
| ≤ 23 bytes | Inline in the 24-byte string value itself (on the stack or inside a shape) | 1 cache line, no pointer chase |
| > 23 bytes | Heap-allocated; the string value holds a pointer + length | One pointer chase to the heap |

From the user's perspective, both behave identically — `.count()`, `.byteAt()`, `.contains()`, every string operation works the same way. The compiler picks the storage layout based on length; the user never has to think about it.

**Why 23 bytes**: it fits a 24-byte string value (three 8-byte words) and covers identifiers, labels, short keys and short text.

#### Auto-promotion (codegen + muted hint)

Per the auto-promotion rule:
- **Codegen**: every string literal of 23 bytes or fewer is stored inline, with no heap allocation.
- **Muted IDE hint**: when the compiler proves a string variable only ever holds 23 bytes or fewer (a `shape` field initialized only from short literals, a `const` string), the IDE shows `// fits inline — no heap`.
- **No lint suggestion**: there is no source-level rewrite to suggest, because the user wrote a string and the compiler picked the storage.

### 24-Byte String Layout

No `YnzString` type or `crates/ynz-runtime/tests/string_layout.rs` exists.

A `YnzString` is exactly 24 bytes with 8-byte alignment. The tag byte lives at offset 23 and is the inline/heap discriminator.

| Byte offset | Inline form (byte 23 bit 7 = 1) | Heap form (byte 23 bit 7 = 0) |
|---|---|---|
| 0..7 (8 bytes) | data[0..7] | `ptr: *u8` (8-byte aligned) |
| 8..15 (8 bytes) | data[8..15] | `len: i64` |
| 16..22 (7 bytes) | data[16..22] | low 7 bytes of `cap: i64` |
| 23 (1 byte) | tag byte (see below) | high byte of `cap: i64`, top bit = 0 |

**Tag byte breakdown (inline form, offset 23):**
- Bit 7 (0x80): inline-discriminator flag — always 1 for inline.
- Bit 6 (0x40): `is_nfc_known` — 1 if string is known NFC-normalized.
- Bit 5 (0x20): unused, always 0.
- Bits 4..0 (0x1F mask): inline length, range 0..23.

**Heap form flags:** stored in the top two bits of the `len` field, which lengths below 2^62 leave free. Bit 62 is `is_nfc_known`. Bit 63 is "static, not owned", so releasing a static string is a no-op. Mask both off before using `len`. This avoids a separate header byte.

**Cap budget (heap form):** cap top bit MUST be 0 to stay in 0x00..0x7F range distinguishable from inline tag (0x80..0xFF). Maximum heap capacity = 2^63-1 bytes.

**Worked examples:**
- `` `hi` ``: inline, length 2, NFC-known. Bytes 0..1 = `h`, `i`; bytes 2..22 = zero-fill; byte 23 = `0x80 | 0x40 | 0x02 = 0xC2`.
- 30-char ASCII literal: heap. Bytes 0..7 = ptr; bytes 8..15 = `len = 30 | (1 << 62)` (NFC-known); bytes 16..23 = `cap = 30`.

**Verification when built:** a layout test asserts `mem::size_of::<YnzString>() == 24` and `mem::align_of::<YnzString>() == 8`, and a bit-pattern test asserts the exact bytes of known inline and heap strings.

Under this layout the ownership rules in `IMP-strings.md` carry over unchanged. What changes is where the "static" marker lives: inline strings (23 bytes or fewer) own nothing, so releasing one is a no-op; for the heap form the marker moves from the pre-header into the value (`len` bit 63), the header word and the 8-byte allocation prefix go away, and `ynz_string_release` takes the 24-byte value.

### NFC-Known Flag by Operation

Today `ynz_string_eq` takes pointer equality, then a byte compare for two ASCII strings, then NFC-normalizes both (`lib.rs:372-390`). The table is what the `is_nfc_known` bit adds: for every string-producing operation, whether the result carries `is_nfc_known = true`:

| Operation | Result `is_nfc_known`? | Why |
|---|---|---|
| String literal (parser) | TRUE — compiler pre-normalizes at compile time | The parser runs an NFC pass |
| Backtick-interpolation result | TRUE only if every segment was NFC-known AND no segment after the first starts with a combining-class code point | One non-NFC segment poisons the result. `` `${base}${mark}` `` with `base` = `e` and `mark` = U+0301 produces NFD even if both segments are individually NFC-normal, so the result is conservatively false when a later segment's first code point has combining class > 0 |
| `.substring(start, end)` | TRUE if source was NFC-known AND boundaries are code-point boundaries | Substring of NFC is NFC |
| `.trim()` | TRUE if source was NFC-known | Trim is byte-level on whitespace; preserves NFC |
| `.split(sep)` | TRUE for each piece if source was NFC-known | Split is byte-level; preserves NFC per piece |
| `.replace(old, new)` | TRUE only if source AND `new` were both NFC-known | Inserts `new` text |
| `.toUpperCase()` / `.toLowerCase()` | FALSE | Case folding produces NFD code points in many cases (Turkish-I, Greek, etc.) |
| `.toString()` on primitives | TRUE | ASCII only |
| `.toString()` on user shape | FALSE (conservative) | User-defined formatting may produce NFD |
| `String.fromBytes(bytes)` | FALSE | Runtime byte input may not be normalized |
| Single code point from `s.get(n)` | FALSE | A single code point in isolation cannot be verified NFC without context |

**Fast path for `ynz_string_eq`:** if both strings have `is_nfc_known = true`, byte-compare directly. Slow path: normalize both via `unicode-normalization::nfc()` then byte-compare.

### Locale-Aware Case Conversion

Locale-aware conversion is a separate, explicitly named pair, `.toLowerCaseLocale(locale)` and `.toUpperCaseLocale(locale)`, so the locale dependency shows at every call site. The pair is for UI text, never for comparisons: in a Turkish locale `I` lowercases to `ı`, so a case-insensitive check such as ``inputName.toLowerCase() == `admin` `` would break for users in one locale. No such function exists. The locale-invariant `.toLowerCase()` and `.toUpperCase()` are in `IMP-strings.md`.

### SIMD Fallback CI Requirement

A second CI job, alongside the normal x86_64 job, sets `RUSTFLAGS=-C target-feature=-sse4.1,-avx2` to disable SIMD intrinsics and exercise the scalar fallback. Both jobs must pass. No workflow in the repository defines this job.

---

## Cross-references

- [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) — the user-facing string spec; SSO layout already anticipates this
- [`docs/internal/implementation/IMP-strings.md`](../implementation/IMP-strings.md) — the design rationale for UTF-8 + locale-invariant case ops; the SSO layout is in the inline-or-heap section above
- [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) (identical defaults on every platform; text is always UTF-8) — overhaul keeps UTF-8 default
- [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) (SIMD where available) — `{ptr, len}` enables SIMD-friendly bulk byte ops
- `crates/ynz-parser/src/lexer.rs` (Batch 5a.6 NUL reject) — relax this when the overhaul is built
- `crates/ynz-codegen/src/emit.rs` (codegen NUL defense-in-depth) — remove when the overhaul is built
