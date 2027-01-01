---
name: "IMP-type-conversion"
description: "Design decisions for Yinz type conversion: dot-method conversions instead of an 'as' keyword, the split between conversions that always succeed and conversions that return `Maybe`, and rejection of the ternary operator."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Type Conversion — Design Decisions

User spec: [`docs/reference/REF-type-conversion.md`](../../reference/REF-type-conversion.md)

---

## Dot Methods over `as` Keyword

All type conversions are dot methods. No `as` keyword. No angle bracket casts. Type `.to` on any value and autocomplete shows all available conversions, and `value.toNumber()` reads on its own.

**Dot-first design (Golden Rule 11)**: If something can be a dot method with autocomplete, it should be. Type conversion is exactly this case.

---

## Conversions That Always Succeed vs Conversions That Can Fail

Conversions that always succeed return the value directly. Conversions that can fail return `Maybe`.

**Always succeed**: `Int` to `Number` or `Float`, `Number` to `Float`, and `.toString()` on `Int`, `Float`, `Number` and `Boolean`. The result is always valid. `Float.toNumber()` is the one exception: a `Float` with no real value (not a number, or infinity) stops the task, like division by zero ([`IMP-numeric-types.md`](IMP-numeric-types.md)).

**Can fail**: string parsing (`` `hello`.toInt() `` has no valid result) and a `Number` or `Float` to `Int` (the value may be too big for an `Int`). These return `Maybe<Int>`, and the compiler forces the caller to handle the missing value.

**Why this split**: `Maybe` is the language's way to say "there may be no value here". Using it for conversions that can fail matches `Map.get()` and `.find()`. The compiler enforces handling at the call site rather than letting a bad parse produce a garbage value.

---

## No Ternary Operator

No `condition ? a : b`. The pre-assignment pattern covers the same use case:
```
let value = `default`
if (condition) {
  value = `other`
}
```

**Why**: Ternaries are compact but hard to read and hard to extend. Pre-assignment is two lines but self-explanatory at any experience level. Consistent with the "step-by-step over chaining" philosophy (Golden Rule 9).
