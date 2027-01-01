---
name: "IMP-strings"
description: "Locks Yinz's internal string encoding (UTF-8 always) and SIMD implementation strategy, plus UTF-8 defaults for file I/O, underlying the user-facing indexing API in docs/reference/REF-strings.md."
tags:
  - "yinz-compiler"
created_at: "2026-05-15"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Strings — Internal Encoding and Implementation

User spec: [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) (indexing API, methods).

This file locks the internal encoding and the SIMD strategy for the built-in `String` type, and records how string memory is owned and released. The user-facing API (`.byteAt()`, `.get()` by code point, `.graphemeAt()`, `.count()`/`.byteCount()`/`.graphemeCount()`) is in [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) "String Methods" and [`docs/reference/REF-strings.md`](../../reference/REF-strings.md).

**Built today**: UTF-8 storage, the code-point count in the string header, SIMD validation and search, locale-invariant case operations, NFC-aware equality, and the ownership and release rules under "String Ownership and Release". **Designed, not built**: the 24-byte inline-or-heap `YnzString` layout (with the 23-byte inline threshold and `is_nfc_known` bit), the NFC-known propagation table, and `.toLowerCaseLocale(locale)` / `.toUpperCaseLocale(locale)`.

---

## Internal Encoding: UTF-8, Always

**Decision**: Yinz strings are UTF-8 internally, with no alternate encoding, no platform-default fallback and no UTF-16 mode.

**Why**: ASCII text takes 1 byte per character, and the encoding never needs a hidden second representation behind a runtime branch.

**Cost**: code-point indexing (`s.get(n)`) is O(n) because it scans from the start. `.byteAt(n)` is O(1) for protocol parsing, `.graphemeAt(n)` is O(n) for human-character access, and linear iteration (`for c in s`) is O(n) total.

---

## File I/O Encoding Default: UTF-8

When the standard library reads a text file (`file.read(path)` once the `file` module ships), the default encoding is UTF-8 unconditionally, never the locale or OS code page. A non-UTF-8 encoding is an explicit parameter: `file.read(path, encoding: .latin1)`.

**Why**: an OS-dependent default makes code that works on one platform fail silently on another when it meets non-ASCII data.

---

## SIMD-Accelerated UTF-8 Validation and Traversal

Built-in string operations that touch every byte (validation, decoding, search) use SIMD intrinsics where the target architecture supports them, via the crates in "SIMD Crate Selection". When the target has no suitable intrinsics, the compiler emits the scalar implementation with the same correctness.

---

## String Search

`ynz_string_contains` and `ynz_string_index_of` use `memchr::memmem::find` for every pattern length (`crates/ynz-runtime/src/lib.rs:2565-2589`). The performance target is `string.contains` at 1+ GB/s on patterns of 16 bytes or more. The algorithm is an implementation detail.

---

## Small String Optimization — 23-byte Inline Threshold (designed, not built)

**This is not a maximum string length.** Strings can be any length up to available memory (the length field is `Int`, 64-bit). The 23-byte threshold controls only where the bytes live, transparently to user code.

| String length | Storage | Access cost |
|---|---|---|
| ≤ 23 bytes | Inline in the 24-byte string value itself (stack or struct) | 1 cache line, no pointer chase |
| > 23 bytes | Heap-allocated; the string value holds a pointer + length | One pointer chase to the heap |

From the user's perspective, both behave identically — `.count()`, `.byteAt()`, `.contains()`, every string operation works the same way. The compiler picks the storage layout based on length; the user never has to think about it.

**The threshold is fixed, not implementation-defined.**

**Why 23 bytes**: it fits a 24-byte string struct (two registers) and covers identifiers, labels, short keys and short text. A fixed threshold keeps the string ABI stable; changing it later is an ABI break.

### Auto-promotion (codegen + muted hint)

Per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md):
- **Codegen**: every string literal of 23 bytes or fewer is stored inline, with no heap allocation.
- **Muted IDE hint**: when the compiler proves a string variable only ever holds 23 bytes or fewer (a `shape` field initialized only from short literals, a `const` string), the IDE shows `// fits inline — no heap`.
- **No lint suggestion**: there is no source-level rewrite to suggest, because the user wrote a string and the compiler picked the storage.

---

## Locale-Invariant Case Operations Default

`.toLowerCase()` and `.toUpperCase()` are locale-invariant Unicode case conversion (`ynz_string_to_lower`/`ynz_string_to_upper` apply the standard Unicode mappings, `lib.rs:2624-2650`). The standard library has no "use the system locale" default for case operations, which extends [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 3 (no silent platform-dependent defaults).

Locale-aware conversion is a separate, explicitly named pair, `.toLowerCaseLocale(locale)` and `.toUpperCaseLocale(locale)` (not built), so the locale dependency shows at every call site.

**Why**: in a Turkish locale `I` lowercases to `ı` and `i` uppercases to `İ`, so a case-insensitive security or routing check such as ``inputName.toLowerCase() == `admin` `` breaks silently for users in one locale. The locale-aware pair is for UI text, never for comparisons.

---

## 24-Byte String Layout (designed, not built)

**Locked.** Any change is an ABI break: a semver major bump and a recompile of all dependent binaries. No `YnzString` type or `crates/ynz-runtime/tests/string_layout.rs` exists yet.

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
- Bits 5..0 (0x1F mask): inline length, range 0..23.

**Heap form `is_nfc_known`:** stored in bit 1 of the `len` field. Lengths < 2^62 leave the top 2 bits free. Bit 0 reserved for future use. This avoids a separate header byte and keeps len arithmetic clean (mask before use).

**Cap budget (heap form):** cap top bit MUST be 0 to stay in 0x00..0x7F range distinguishable from inline tag (0x80..0xFF). Maximum heap capacity = 2^63-1 bytes ≈ 9.2 exabytes. Acceptable.

**Worked examples:**
- `` `hi` ``: inline, length 2, NFC-known. Bytes 0..1 = `h`, `i`; bytes 2..22 = zero-fill; byte 23 = `0x80 | 0x40 | 0x02 = 0xC2`.
- 30-char ASCII literal: heap. Bytes 0..7 = ptr; bytes 8..15 = `len = 30 | (1 << 1) = 32` (NFC-known); bytes 16..23 = `cap = 30`.

**Verification when built:** a layout test asserts `mem::size_of::<YnzString>() == 24` and `mem::align_of::<YnzString>() == 8`, and a bit-pattern test asserts the exact bytes of known inline and heap strings.

---

## String Ownership and Release

Current layout (the 24-byte layout above is not built): a `String` value is one `ptr` to NUL-terminated UTF-8 bytes. A 16-byte header sits in front of the first byte: a capacity word, then the code-point count (see "Code-Point Count in the String Header"; `STRING_HEADER_BYTES = 16`, `STATIC_STRING_HEADER = 0`, `crates/ynz-abi/src/lib.rs:209-222`). The capacity word says who owns the bytes:

| Capacity word | Bytes are | Source |
|---|---|---|
| `STATIC_STRING_HEADER` (0) | static, never freed (a static string is the only kind never freed; every heap string is released by its owner) | literals, `true`/`false`, options display names, the `none`/placeholder debug text, error-message literals, `[REDACTED]` |
| any other value | heap, owned; the value is the byte capacity (length + NUL, never 0) | every string the runtime allocates: Interpolation, string methods, `Int`/`Float`/`Number` `.toString()`, bignum results |

Rules:

- Every string source that can reach Yinz code carries the header: codegen emits static strings as `{ i64 0, i64 count, [N x i8] }` (`build_static_string` in `crates/ynz-codegen/src/emit.rs`), and `heap_string_buffer` (`crates/ynz-runtime/src/lib.rs`, the one string allocator, counted by `YNZ_ALLOC_COUNTER`) writes the capacity and the count. Compiler-internal C strings (panic text, file names, debug-print fragments) are not `String` values and have no header. Every header producer takes its offsets from `ynz_abi`: codegen's `build_static_string`, the runtime's `heap_string_buffer` (heap), `StaticString` (a Rust `static`), and `leaked_static_string` (static bytes built at run time: the task-failure message `interned_static_string` hands to `ynz_error_new`, and the runtime tests' string helper). A new producer goes through one of these, never a hand-laid header.
- `ynz_string_release(ptr)` (`crates/ynz-runtime/src/lib.rs`) is the one release entry point: null and static bytes are no-ops; heap bytes are freed and counted. It accepts any string, so a caller never needs to know where one came from. Codegen calls it from the one release helper (`Cg::release_fn`, `emit.rs:29334-29345`; the string arm of `release_step`, `emit.rs:28990-29053`) at every scope exit that releases a string (`IMP-ownership.md` "The one release helper").
- A heap string has exactly one owner when it is released. A store guarantees that with the rule in "Storing a string" below.
- A conversion result is never shared: two `.toString()` results alive together are two strings.
- `print(n)` and `${n}` of an `Int`, `Float` or `Number` build no string: the text is read once and dropped, so codegen calls a runtime entry that formats and writes (`ynz_{int,float,decimal}_print`) or appends to the string builder (`ynz_{int,float,decimal}_append`; `crates/ynz-runtime/src/lib.rs:288-360`), with nothing to release. `Int` formats into a stack buffer owned by that call (never shared across calls or threads); `Float` prints from one and appends by formatting straight into the builder; `Number` keeps the one `String` the numerics crate returns (the only allocation left). Only `.toString()` returns an owned heap string. Test: `v03_m9_string_ownership` counts heap strings for each case.
- Cost: 16 header bytes per string, two 8-byte stores per allocation, one load and compare per release, no atomics.

### Storing a string

One rule, applied at every place that keeps a string: **a store takes a string by move when typeck's record says nothing else can reach it, and otherwise by an owned copy.** The record is `TypedModule::string_moves` (`StringMoves`, `crates/ynz-typeck/src/string_ownership.rs:46-52`, filled by the one liveness walk `record_moves_and_reads`, `:96-118`); codegen reads it and decides nothing itself. The copy is `OwnedCopy::StringClone` (`owned_copy_plan`, `crates/ynz-typeck/src/owned_copy.rs:147-332`; the runtime entry `ynz_string_clone`, `crates/ynz-runtime/src/lib.rs:751`, a fresh counted heap string with the same bytes and count), made through the one `emit_owned_copy` seam (`crates/ynz-codegen/src/emit.rs:28103-28387`). Codegen reaches that seam through one function, `own_string_for_store` (`emit.rs:22446-22464`: a string remembered as movable is taken as it is, any other is copied); there is no second copy routine. A string missing from the record is copied, so a gap in the record costs an allocation, never a double free.

The stores that take the rule: a `let`/`const` binding and an assignment, a shape field, an array literal element, `add` and index assignment, a `fixed` element, a map key (stored by raw pointer) and a map value, a channel `send`, a `background` argument, a value entering a union slot (`let`, field, argument, `.or()` fallback), a `return`, and the payload of a `Maybe<String>` that is bound, stored or returned.

| An expression is | When | Store |
|---|---|---|
| Fresh | an interpolation with a `${}` part; `toUpperCase`, `toLowerCase`, `trim`, `substring`, `replace`, `get`, `graphemeAt` and `s[n]` (each builds a new one-character string); `Int`, `Float` and `Number` `.toString()`; `.copy()`; a call to a Yinz function | move |
| The last use of its binding | a `let`/`const` string read once, with no mention of the binding on any path after it | move |
| Borrowed | a literal or pure-text backtick string, `boolean.toString()` (static bytes); an element, field, map value or parameter read; an `.or()` result; a loop cell; a read of a binding that is used again | owned copy |

A function returns an owned string, so a caller binds a call result by move; inside the callee a returned local at its last use moves and anything else is copied at the `return`. A `share`, `lend` or bare string parameter is never movable: the caller owns it. A `give` string parameter is the exception: the call hands the string over (the checker refuses any later read of the caller's binding), so the callee owns and releases it and the caller's release plan omits that binding as moved (`Omitted(Moved)`, or `ReleaseIfLive` when only some paths gave it). Exactly one side releases. Only a string that founds its own class follows the give; a string joined to a shape's class (a `let` of a field read) owns a copy the give does not take, so its own scope releases it. See `IMP-ownership.md`, "Strings".

Containers copy their strings with themselves, all the way down. `.copy()` and a `background` copy of a shape (every heap field: `String`, nested shape, `Array`, `Map`, `Maybe`, envelope union, `fixed` cells), a `Map<String, V>` or `Map<K, string>` (keys and values), an `Array<String>`, a `Fixed<String>`, an `Array<Shape>` whose shape has `String` fields, and a `Maybe<String>` or `Maybe<Shape>` payload each give the copy strings of its own. The emitters are `deepen_shape_fields` (`emit.rs:5924-6002`), `emit_array_elem_deep_copy` (`emit.rs:28739-28852`), `emit_map_values_deep_copy` (`emit.rs:28555-28727`) and `emit_fixed_item_cells_copy` (`emit.rs:28451-28547`). An auto-Arc spawn group's block holds one such copy of the shape's strings for all its tasks, and the last `ynz_arc_free` releases it (`emit.rs:24601-24628`; `IMP-ownership.md` "What the block owns"). Equality follows: String fields (`shape_value_eq`, `emit.rs:7791-8108`, the string arm at `:8037-8048`) and `Array<String>.contains` (`lower_array_method`, `emit.rs:33875-34099`, the string arm at `:34025`) compare by content, since a stored copy has no pointer identity with its source.

### The scope-exit release pass

The pass exists. Typeck decides, once, which binding releases what on which exit edge (`ReleasePlan`, `crates/ynz-typeck/src/release_plan.rs:1229-1240`); codegen emits that list at each scope exit through `emit_release_edge` (`emit.rs:30830-30836`) and `emit_release_edge_with` (`emit.rs:30841-30871`) and derives no ownership fact of its own. Pin: `v03_m9_release_safety`.

- A string is never statically moved. `string_moves` says a read of a `let` binding may be taken by a store. The plan lists each such last-use read as a `MoveSite` with `MoveCause::LastUse` (`release_plan.rs:200-209`, `:1475-1491`, `:193-195`), and the binding's fate is `ReleaseIfLive`, else `Release`.
- Codegen decides at the store. `remember_movable_string` (`emit.rs:22392-22427`) remembers a movable string; the store seam (`own_string_for_store`) takes it and nulls the binding's slot, so the scope-exit release skips it. A copy leaves the binding owning its string, and the release frees it.
- A binding read at its last use by something that is not a store (a `print`, a call argument that is only read) still owns its string and is released.
- Every stored string is released by its owner once: the binding, field, element, map cell, envelope or channel slot that holds it.

Cost: a store clones only a borrowed string (a literal, a field or parameter read, an `.or()` result) and a `Maybe<String>` or `Maybe<Shape>` payload that is bound or stored; every other store moves.

Test: `v03_m9_c3b_string_store` counts heap strings for each store kind and runs each under AddressSanitizer at both optimization levels.

Under the 24-byte layout above, the rules carry over unchanged. What changes is where the "static" marker lives: inline strings (23 bytes or fewer) own nothing, so releasing one is a no-op; for the heap form the marker moves from the pre-header into the value (`len` bit 0, which this layout reserves, is the proposed "static, not owned" bit), the header word and the 8-byte allocation prefix go away, and `ynz_string_release` takes the 24-byte value.

---

## Code-Point Count in the String Header

**Decision**: every `String` carries its code-point count in a second header word, written once when the string is created. `.count()` reads that word and runs no code. Card #4211.

**Why**: `ynz_string_count` validated and walked the whole string on every call, 9.8 ns per call on a 5-byte string, about 70-78% of `typed_members`' gap to Rust and about 31% of `string_cycle`'s (spike #4206). A read of a word an owner wrote once is a load LLVM can hoist out of a loop; a call into the runtime is not.

### Layout

`STRING_HEADER_BYTES` is 16. The header sits in front of the first byte:

| Offset from the first byte | Word | Holds |
|---|---|---|
| -16 | capacity | `STATIC_STRING_HEADER` (0) for static bytes, else the byte capacity (length + NUL, never 0) |
| -8 | code-point count | the number of Unicode code points before the NUL, as an `i64` |

Both offsets are `ynz-abi` constants (`STRING_CAPACITY_BACK_OFFSET`, `STRING_COUNT_BACK_OFFSET`) that the runtime and codegen both read. The runtime's `StaticString` and codegen's static global are tied to them by compile-time asserts, so the two sides cannot disagree on the layout. A heap string's bytes are 16-aligned after a 16-aligned `malloc`; a static string global is 16-aligned.

### Who writes the count

| Producer | Count |
|---|---|
| Static string (codegen, `build_static_string`) | counted at compile time and emitted in the global: `{ i64 0, i64 count, [N x i8] }` |
| Runtime static (`StaticString::new`, a `const fn`) | counted at compile time |
| `heap_string_buffer(size, code_point_count)`, the one heap allocator | the caller passes the count, so no caller can forget it |
| `ynz_string_concat` | the sum of the two operands' counts: O(1) |
| `ynz_string_clone` | copied from the source |
| `ynz_string_codepoint_at` | 1 |
| `Int` `.toString()` | the digit count: ASCII, no scan |
| string builder (`${}`, debug text), finalized | the builder sums as it appends: `ynz_string_builder_append_string` adds a Yinz string's header count, `ynz_int_append`/`ynz_float_append`/`ynz_decimal_append` add their ASCII length, and `ynz_string_builder_append_text` (a compiler fragment with no header) scans. Interpolation literals and debug fragments are static strings, so they take the header path |
| every other producer (from-static, `heap_string_from_bytes`, so toUpperCase, trim, substring, replace, split, grapheme_at) | one scan of the bytes: count the bytes that are not UTF-8 continuation bytes, which the compiler vectorizes |

The count is final when the string exists. No runtime string entry edits a string in place (each returns a new string or a non-string value), so nothing updates it, with one exception: `ynz_string_append` (see "Strings Grown in Place by a Loop"), which adds the new text's count to the count word it keeps.

### Why written at creation, not cached on first read

A lazy cache would write into the string from `.count()`. That contradicts the `noalias readonly` attribute codegen already puts on a string parameter (`emit.rs:1803-1884`), and a write into a static string's read-only global would fault. Writing once at creation keeps the string immutable after it is built, so the attribute stays true and LLVM can hoist the load.

### What `.count()` compiles to

Codegen emits a load of the count word, `load i64, ptr (first byte - 8)`, in place of the call (`load_string_count` in `crates/ynz-codegen/src/emit.rs`, used by the `.count()` arm and the `for (c in s)` count). `ynz_string_count` stays an exported runtime function that reads the same word. `ynz_string_byte_count` is unchanged.

### Contract

- Every `String` that reaches Yinz code is valid UTF-8 (the compiler's source read rejects invalid UTF-8, and every runtime producer builds from a Rust `&str`, a `char` or ASCII digits; no entry turns outside bytes into a `String`), so the count equals the old `chars().count()`. The old `unwrap_or("")` branch (count 0 for invalid bytes) was unreachable and is gone; card #4211 lists every producer.
- The runtime functions that take a string (`ynz_string_count`, `ynz_string_concat`, `ynz_string_clone`) read its header, so they take only strings with one, as `ynz_string_release` already does. Runtime tests build their inputs with `StaticString` or `leaked_static_string`, never a bare C string.

### Cost

- One more `u64` per string: 8 bytes in the binary per static string, 8 per heap allocation, one more 8-byte store per allocation.
- One scan of the bytes at creation for the producers in the table that scan; none for concat, clone, `codepoint_at` and `Int` `.toString()`.
- `.count()` becomes one load, 0 instructions in a loop when LLVM hoists it.

### Proof

Tests: `crates/ynz-driver/tests/v03_m9_string_count_header.rs` (every kind of string at `-O0` and `-O2`, ASan and leak clean, alloc/free counts balanced; the loop's `.count()` is a load, not a call), and the runtime unit table `string_count_case!` in `crates/ynz-runtime/src/lib.rs` (every producer writes its code-point count).

---

## Strings Grown in Place by a Loop (card #4447)

**Decision**: a `let` string that a loop grows with `` name = `${name}...` `` is grown in place: the compiler adds the new text to the end of the string it already owns, doubling the capacity when it is full, instead of building a new string each pass. Yinz has no `+` for strings (`REF-strings.md`) and no builder type, so this assignment is the only way to grow a string, and it copies every earlier byte each pass: n passes copy O(n²) bytes.

**Which code qualifies** (`promoted_string_appends`, one AST walk per function in `ynz-typeck`, beside `array_promotion.rs`; the checker, codegen and the lint all read it):

- A `let name = ...` of type `String` in a non-generic function that never suspends (a function with `wait`, or one that can suspend, keeps the copy: the length word below would have to cross the pause).
- Every later write to `name` is `` name = `${name}...` ``, whose first non-empty part is exactly `${name}` and whose other parts do not mention `name`, and at least one such write is inside a `for` or `while` body. Any other write (`name = other`, a reset, a write from a nested function) keeps the copy, because the length word would go stale.
- Reads of `name` anywhere else are allowed: `print`, interpolation, `share` and `lend` arguments, `.count()`. A copy of it is an owned clone, as for every string store, so nothing else holds the buffer.
- A `for` over `name` that writes `name` is already an error (`WalkedListWrittenInLoop`), so no walk holds the buffer.

**What codegen emits instead**: the promoted binding gets a hidden `i64` beside its slot holding the byte length. The `let` sets it (the literal's length, or one `strlen`). Each append evaluates the other parts into a small piece string as today, then calls `ynz_string_append(string, byte_length, piece) -> string`, stores the returned pointer in the slot and the new length in the hidden word, and releases the piece. The runtime writes the piece after the existing bytes and the NUL, adds the piece's code-point count to the count word, and returns the same pointer when the capacity word allows it. Otherwise it allocates `max(needed, 2 * capacity)` bytes through `heap_string_buffer`, copies, releases the old string (a static string's release is a no-op) and returns the new pointer. Total copying is O(n), amortized. A promoted string keeps up to 2x spare capacity until its owner releases it; a store of it makes an owned clone of exact size.

**Header contract**: "No runtime string entry edits a string in place" (Code-Point Count above) gains one exception, `ynz_string_append`. It is sound because a heap string has exactly one owner (String Ownership and Release), the owner is the binding that appends, and the checks above rule out any other holder. A parameter, a field and an element are never promoted.

**Teaching surface** (Auto-Promotion checklist):
- A stricter or faster form the compiler can prove fits: yes, the in-place append.
- Surfaces: codegen promotion and the Tier 3 lint `string-appended-in-place`. No IDE hint: the language has no builder, so there is no typeable explicit form. Same shape as `int-loop-checks-batched`.
- The lint reads `promoted_string_appends`, so it fires only where the compiler promoted. One per promoted binding, on the first append in a loop. WHAT: the string is grown in place. WHAT INSTEAD: nothing is needed; to keep this speed, write every change to the string as `` name = `${name}...` `` with `${name}` first, and do not give it any other value. WHY: building a new string each pass copies everything written so far, and growing the one you have copies each piece once.
- The teaching error when the proof fails: none. The program is correct and keeps the copy; the lint stays silent.
- Overrides: force the append on a string the proof rejects: omitted, the compiler cannot manufacture the single owner or the length word. Force the copy on a promoted string: omitted, no observable difference.
- `--kernel`: the runtime entry allocates through `heap_string_buffer`, so it is the same dependency every string already has.

**Compile-time cost**: one walk over each function body, O(statements + expressions), no query and no whole-program work.

**Measured against main** (release build, interleaved, median of 5, card #4447): a loop appending a 4-byte piece 100000 times took 12.19 s on main and 0.006 s promoted, and 2000 appends took 0.005 s on main and 0.004 s promoted, which is within the noise of the machine, so the small case does not regress.

**Tests the build carries**: a loop that grows a string runs in linear time (the string allocation byte counter `YNZ_STRING_ALLOC_BYTES` grows with n, not with n squared) and prints what the unpromoted build prints; a write that is not an append keeps the copy; the lint fires on exactly the promoted bindings; the string releases once at both optimization levels under AddressSanitizer.

---

## NFC-Known Propagation Table (designed, not built)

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

---

## SIMD Crate Selection

All four crates are pinned with `=` in `crates/ynz-runtime/Cargo.toml:18-21`:

- **`simdutf8 = "=0.1.4"`**: UTF-8 validation with runtime CPU feature detection and a scalar fallback (used in `lib.rs:2471`).
- **`memchr = "=2.7.4"`**: SIMD `memmem` search for `.contains` and `.indexOf`.
- **`unicode-normalization = "=0.1.24"`**: NFC normalization in the `ynz_string_eq` slow path. It provides NFC/NFD only, not case conversion.
- **`unicase = "=2.7.0"`**: declared for locale-invariant case folding. `ynz_string_to_upper`/`ynz_string_to_lower` currently use the standard `char::to_uppercase`/`to_lowercase` mappings.

---

## SIMD Fallback CI Requirement

A second CI job, alongside the normal x86_64 job, sets `RUSTFLAGS=-C target-feature=-sse4.1,-avx2` to disable SIMD intrinsics and exercise the scalar fallback. Both jobs must pass. No workflow in the repository defines this job yet.

---

## What This Doc Does NOT Cover

- **The user-facing API** (`.split()`, `.toUpperCase()` and the rest): [`docs/reference/REF-strings.md`](../../reference/REF-strings.md).
- **Indexing semantics** (code point, byte, grapheme): [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) "String Methods".
- **Internationalization library** (NFC/NFD/NFKC/NFKD, locale-aware sort): not designed.

---

## Cross-References

- [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) "String Methods" section (user-facing API)
- [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) (user spec for string operations)
- [`docs/reference/REF-golden-rules.md`](../../reference/REF-golden-rules.md) Rule 8 (compiler does the hard work — SIMD selection)
- [`docs/reference/REF-golden-rules.md`](../../reference/REF-golden-rules.md) Rule 7 (efficiency first — UTF-8 is the efficient default for ASCII)
