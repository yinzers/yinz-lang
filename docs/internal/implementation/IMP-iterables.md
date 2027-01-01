---
name: "IMP-iterables"
description: "Design decisions for Yinz iterables — custom iteration via a standalone 'next' function, its ownership and Maybe<T> return, and what a for loop gives per pass."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Iterables — Design Decisions

User spec: [`docs/reference/REF-iterables.md`](../../reference/REF-iterables.md)

Built: `for` over `Array<T>`, `FixedArray<T>`, `Map<K, V>`, `String`, `range(...)` and a user shape with a standalone `next` (`crates/ynz-typeck/src/check.rs`, the for-loop arm). Not built, and designed in `SCRATCH-open-questions.md`: the `Iterable<T>` contract and `follows Iterable<T>` declarations (the parser rejects `follows` with a type argument), iteration that can fail (`FallibleIterable<T>` and its adapters), `.items()`, `.entries()` and `.graphemes()`.

---

## Custom iteration is a standalone `next`

A shape is iterable when the file has a standalone function `next` whose first parameter is that shape. No special iterator syntax and no magic functions: the loop finds the function by its name and first parameter, the way `follows` finds a contract's functions (`.claude/rules/non-oop.md`).

**Why**: one mechanism, plain functions, handles every case where you want to customize a language behavior for a type. A developer who can write a function can make a type iterable.

---

## `next(change self) -> Maybe<T>` — Ownership and Maybe

The `next` function takes `change self` (it modifies the iterator's internal state — current position, buffer, etc.) and returns `Maybe<T>` (`none` signals end-of-sequence).

**Why `Maybe<T>` over a separate sentinel**: `Maybe<T>` is the language's universal way to express "this might not exist." Using it for end-of-sequence is consistent. `none` = no more items = natural English.

**Why `change self`**: Iterators are stateful by nature — they track a current position. `change` is the ownership word for a function that edits the value it is given.

Per the non-OOP model ([`.claude/rules/non-oop.md`](../../../.claude/rules/non-oop.md)), `next` is a STANDALONE FUNCTION — not a function inside the iterator shape. Each iterator's `next` is a standalone `function next(change self: MyIterator) -> Maybe<T> { ... }`.

**What the for loop checks**: a `for` over a shape looks up the file's standalone function named `next` whose first parameter is that shape and reads `T` from its `Maybe<T>` return type. Because two same-named functions in one file are a compile error, one file holds one iterable shape.

---

## What a `for` loop gives per pass

| Iterating over | Each pass gives | Note |
|---|---|---|
| `Array<T>` | `T` | |
| `FixedArray<T>` | `T` | |
| `Map<K, V>` | `MapEntry<K, V>` | see the two forms below |
| `String` | `String` holding one code point | steps by code point, not grapheme: `café` gives four passes |
| `range(start, end)` | `Int` | `Range` is a built-in type, not a shape |
| a shape with `next` | the `T` in `next`'s `Maybe<T>` | return `some(value)` for a value and `none` at the end |

The type checker maps each built-in type to its element type directly (`Type::Range`, `Type::BuiltinArray`, `Type::BuiltinFixed`, `Type::BuiltinMap`, `Type::String`).

**Kernel mode and compile cost**: `range` and `FixedArray` loops need no runtime and build under `ynz build --kernel`; `Array`, `Map` and `String` loops need the runtime, like the types themselves (`IMP-no-runtime-mode.md`). The loop check is one match on the iterator's type, plus one lookup of `next` for a user shape, inside the cached per-file check.

---

## Hidden Fields for Iterator State

Iterator state (current position, buffers, page numbers) is tracked with `hidden` fields with defaults. This is what `hidden` was designed for — details that the caller shouldn't see or set.

```ynz
shape Countdown {
  start: Int
  hidden position: Int = 0    // iterator state — caller never sets this
}

function next(change self: Countdown) -> Maybe<Int> {
  if (self.position >= self.start) {
    return none
  }
  let value = self.start - self.position
  self.position = self.position + 1
  return some(value)
}
```

---

## `MapEntry` Destructuring Forms

Two legal forms for map iteration:

**Single-binding form:**
```ynz
for (entry in scores) {
  let k = entry.key
  let v = entry.value
}
```

**Pair form (desugars at parser level):**
```ynz
for ((k, v) in scores) {
  // desugars to: for (entry in scores) { let k = entry.key; let v = entry.value; ... }
}
```

Both forms give the same result. The pair form is parser sugar that binds the entry's two named fields; it does not create a tuple value (Yinz has no tuples, `IMP-functions.md`).

---

## Cross-References

- [`docs/internal/implementation/IMP-errors.md`](IMP-errors.md) — `errors` keyword semantics
- [`.claude/rules/non-oop.md`](../../../.claude/rules/non-oop.md) — standalone-function contract verification
- [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) — `MapEntry<K, V>` shape definition
- [`docs/reference/REF-iterables.md`](../../reference/REF-iterables.md) — user-facing surface for all the above
