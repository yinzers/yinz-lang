---
name: "SCRATCH-future-string-layout"
description: "Locked-but-unbuilt string designs: the 24-byte inline-or-heap string value with a 23-byte inline threshold, the NFC-known flag and its propagation table, locale-aware case functions, and the scalar-fallback CI job."
tags:
  - "yinz-compiler"
created_at: "2027-01-01"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# String Layout, NFC Flag and Locale Case — Not Built

The built string design (UTF-8 always, a 16-byte header before the bytes, SIMD search) is in [`IMP-strings.md`](../implementation/IMP-strings.md). Everything below is a locked design with no code. None of it is compiled, tested or measured.

---

## Small String Optimization — 23-byte Inline Threshold

**This is not a maximum string length.** Strings can be any length up to available memory (the length field is `Int`, 64-bit). The 23-byte threshold controls only where the bytes live, transparently to user code.

| String length | Storage | Access cost |
|---|---|---|
| ≤ 23 bytes | Inline in the 24-byte string value itself (on the stack or inside a shape) | 1 cache line, no pointer chase |
| > 23 bytes | Heap-allocated; the string value holds a pointer + length | One pointer chase to the heap |

From the user's perspective, both behave identically — `.count()`, `.byteAt()`, `.contains()`, every string operation works the same way. The compiler picks the storage layout based on length; the user never has to think about it.

**Why 23 bytes**: it fits a 24-byte string value (three 8-byte words) and covers identifiers, labels, short keys and short text.

### Auto-promotion (codegen + muted hint)

Per the auto-promotion rule:
- **Codegen**: every string literal of 23 bytes or fewer is stored inline, with no heap allocation.
- **Muted IDE hint**: when the compiler proves a string variable only ever holds 23 bytes or fewer (a `shape` field initialized only from short literals, a `const` string), the IDE shows `// fits inline — no heap`.
- **No lint suggestion**: there is no source-level rewrite to suggest, because the user wrote a string and the compiler picked the storage.

---

## 24-Byte String Layout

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

---

## NFC-Known Flag by Operation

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

## Locale-Aware Case Conversion

Locale-aware conversion is a separate, explicitly named pair, `.toLowerCaseLocale(locale)` and `.toUpperCaseLocale(locale)`, so the locale dependency shows at every call site. The pair is for UI text, never for comparisons: in a Turkish locale `I` lowercases to `ı`, so a case-insensitive check such as ``inputName.toLowerCase() == `admin` `` would break for users in one locale. No such function exists. The locale-invariant `.toLowerCase()` and `.toUpperCase()` are in `IMP-strings.md`.

---

## SIMD Fallback CI Requirement

A second CI job, alongside the normal x86_64 job, sets `RUSTFLAGS=-C target-feature=-sse4.1,-avx2` to disable SIMD intrinsics and exercise the scalar fallback. Both jobs must pass. No workflow in the repository defines this job.
