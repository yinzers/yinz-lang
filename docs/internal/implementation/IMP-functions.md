---
name: "IMP-functions"
description: "Design decisions for Yinz function syntax: the 'function' keyword over 'fn', explicit '-> Nothing' return type, and rejecting tuples in favor of named return types."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Functions — Design Decisions

User spec: [`docs/reference/REF-functions.md`](../../reference/REF-functions.md)

---

## `function` Keyword over `fn`

`function` spells it out. `fn` saves two characters.

**Why**: Golden Rule 13 (fast to type without sacrificing readability) and Golden Rule 4 (self-documenting). `fn` requires knowing the abbreviation. `function` is immediately readable by anyone who has seen JavaScript. The extra characters are worth it.

---

## `-> Nothing` over `void`

Functions that don't return a value declare `-> Nothing`. Always required — no omitting the return type.

**Why**: `void` is CS jargon that means nothing to a non-programmer. `Nothing` reads like English — "this function returns nothing." Requiring it explicitly eliminates ambiguity in team codebases about whether a missing return type means void or was forgotten.

---

## No Tuples — Define a Shape Instead

No tuple type. Returning multiple values requires declaring a named `shape`.

**Why**: Positional slots are anonymous — `result.0` and `result.1` tell you nothing. Named fields are self-documenting: `result.quotient` and `result.remainder` need no documentation.

---

## Kernel Mode and Compile Cost

Function declarations need no runtime, so they build under `ynz build --kernel` (`IMP-no-runtime-mode.md`). The `function` keyword and the `-> Nothing` return type add no compiler analysis: the parser reads them in one pass and nothing waits for a release build.
