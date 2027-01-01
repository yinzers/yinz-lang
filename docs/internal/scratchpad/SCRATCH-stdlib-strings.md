---
name: "SCRATCH-stdlib-strings"
description: "Per-method documentation for the M7 string API. All methods are on the built-in string type — no import needed."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Standard Library — String Module (M7)

Per-method documentation for the M7 string API. All methods are on the built-in `String` type — no import needed.

User spec: [`docs/reference/REF-strings.md`](../../reference/REF-strings.md)

---

## Indexing and Access

### `.get(n)` / `s[n]`

```
.get(n: Int) -> String
```

Returns the code point at index `n` as a 1-character string that reads the source's bytes in place (no copy). A position the string does not hold stops the task. `O(n)` scan from start (UTF-8 storage). Bracket sugar `s[n]` desugars to `.get(n)`.

**Ownership:** reads `self` — pure read, no allocation: the result is a view of `self`. It is valid while `self` is; `.copy()` makes an owned String.

### `.byteAt(n)`

```
.byteAt(n: Int) -> Int
```

Returns the raw UTF-8 byte at byte-offset `n` as an integer (0–255). A position the string does not hold stops the task. `O(1)` direct memory access — no UTF-8 scanning.

**Ownership:** reads `self`.

### `.graphemeAt(n)`

```
.graphemeAt(n: Int) -> String
```

Returns the grapheme cluster at grapheme-index `n` as a string that reads the source's bytes in place (may be multiple code points). A position the string does not hold stops the task. Uses `unicode-segmentation` crate for cluster boundaries.

**Ownership:** reads `self` — the result is a view of `self`; `.copy()` makes an owned String.

---

## Length

### `.count()`

```
.count() -> Int
```

Number of Unicode code points. `O(n)` UTF-8 scan.

### `.byteCount()`

```
.byteCount() -> Int
```

Number of UTF-8 bytes. `O(1)` for heap strings (stored in `len` field); `O(1)` for inline strings (tag byte encodes length).

### `.graphemeCount()`

```
.graphemeCount() -> Int
```

Number of grapheme clusters. `O(n)` via `unicode-segmentation`.

---

## Search

### `.contains(substr)`

```
.contains(substr: String) -> Boolean
```

Returns `true` if `substr` appears anywhere in `self`. For patterns ≥ 16 bytes, uses SIMD-accelerated `memchr::memmem`. For patterns ≤ 15 bytes, uses scalar scan. Pure read. No allocation. `stdlib-design.md`: a plain-read name does no I/O.

**Ownership:** reads `self` and `substr`.

### `.indexOf(substr)`

```
.indexOf(substr: String) -> Maybe<Int>
```

Returns the byte-offset of the first occurrence of `substr`, or `none`. Same SIMD/scalar dispatch as `.contains`.

**Ownership:** reads `self` and `substr`.

### `.startsWith(prefix)`

```
.startsWith(prefix: String) -> Boolean
```

Returns `true` if `self` starts with `prefix`. Byte-level prefix check. `O(prefix.byteCount())`.

### `.endsWith(suffix)`

```
.endsWith(suffix: String) -> Boolean
```

Returns `true` if `self` ends with `suffix`. Byte-level suffix check.

---

## Transformation

### `.toUpperCase()`

```
.toUpperCase() -> String
```

Locale-invariant Unicode case folding (uppercase). Result `is_nfc_known = false` (case folding may produce NFD). Uses `unicase` crate tables. Allocates a new string.

### `.toLowerCase()`

```
.toLowerCase() -> String
```

Locale-invariant Unicode case folding (lowercase). Result `is_nfc_known = false`. Uses `unicase` crate tables. Allocates a new string.

### `.substring(start, end)`

```
.substring(start: Int, end: Int) -> String
```

Returns the code points `[start, end)` as a string that reads the source's bytes in place (no copy, no allocation). `start` and `end` are code-point indices. A position the string does not hold stops the task, like `.get` (no silent clamping). `.copy()` makes an owned String. Result `is_nfc_known = true` if source was NFC-known AND boundaries are code-point boundaries.

### `.trim()`

```
.trim() -> String
```

Returns the source with leading and trailing Unicode whitespace removed, as a string that reads the source's bytes in place (no copy). `.copy()` makes an owned String. Byte-level for ASCII whitespace (fast path); full Unicode for non-ASCII whitespace. Result `is_nfc_known = true` if source was NFC-known.

### `.split(separator)`

```
.split(separator: String) -> Array<String>
```

Splits `self` on every occurrence of `separator`. Returns an `Array<String>` whose pieces each read the source's bytes in place (no text is copied; only the array is allocated). `.copy()` on a piece makes an owned String. Empty separator is a compile error. Each piece: `is_nfc_known = true` if source was NFC-known.

### `.replace(old, new)`

```
.replace(old: String, new: String) -> String
```

Replaces all occurrences of `old` with `new`. Returns a new string. `is_nfc_known = true` only if source AND `new` were both NFC-known.

---

## String Iteration

### For-loop over string

```ynz
for (c in `café`) {
  // c is a 1-character string (one code point per step)
}
```

Uses the `StringCodePointIter` shape. Default = code points. Grapheme iteration (`.graphemes()`) is not designed yet.

---

## Runtime Symbols Added in M7

| Symbol | Purpose |
|---|---|
| `ynz_string_concat(a, b) -> YnzString` | Concatenation; returns a 24-byte string value |
| `ynz_string_eq(a, b) -> bool` | NFC-aware equality (replaces M1's byte-eq) |
| `ynz_string_codepoint_at(s, n) -> {tag, value}` | Code point access (UTF-8 walk) |
| `ynz_string_grapheme_at(s, n) -> YnzString` | Grapheme access (unicode-segmentation) |
| `ynz_string_contains(s, substr) -> bool` | SIMD search |
| `ynz_string_index_of(s, substr) -> {tag, value}` | SIMD search, Maybe<Int> |
| `ynz_string_to_upper(s) -> YnzString` | Case fold |
| `ynz_string_to_lower(s) -> YnzString` | Case fold |
| `ynz_string_builder_new() -> Builder` | Interpolation / multi-concat |
| `ynz_string_builder_append(b, s)` | Append to builder |
| `ynz_string_builder_finalize(b) -> YnzString` | Close builder, return string |

---

## Cross-References

- [`docs/reference/REF-strings.md`](../../reference/REF-strings.md) — user-facing surface (audience: someone who has never programmed)
- [`docs/internal/implementation/IMP-strings.md`](../implementation/IMP-strings.md) — string ownership, code-point count header, SIMD crate selection; the SSO layout and NFC table are in [`SCRATCH-future-string-ptr-len-overhaul.md`](SCRATCH-future-string-ptr-len-overhaul.md#inline-or-heap-layout-nfc-flag-locale-case-and-scalar-fallback-ci-locked-not-built)
- [`docs/internal/implementation/IMP-collections.md`](../implementation/IMP-collections.md) — bracket sugar (`s[n]` → `.get(n)`), shared indexing API design
- `crates/ynz-runtime/src/lib.rs` — implementation of runtime symbols above
