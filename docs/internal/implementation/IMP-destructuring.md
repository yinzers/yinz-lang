---
name: "IMP-destructuring"
description: "Design rationale for Yinz's destructuring support: why shape destructuring is allowed but array destructuring is not, plus the 'as' renaming syntax and destructuring in function parameters."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Destructuring — Design Decisions

User spec: [`docs/reference/REF-destructuring.md`](../../reference/REF-destructuring.md)

---

## Shape Destructuring Only — No Array Destructuring

Destructuring a shape value is supported. Array destructuring is not.

**Why shape destructuring is safe**: The compiler knows every field of a shape at compile time. `let { name, health } = player` is guaranteed to succeed — `name` and `health` are proven to exist by the type system. No runtime risk.

**Array destructuring is not allowed**: array indices are not known at compile time, and `let [first, second] = items` would skip the check that each position exists, which `.get(index)` makes at run time.

**The pattern is consistent**: Shapes = compile-time guaranteed fields = safe to destructure. Arrays = runtime-determined indices = use `.get()`, which checks the position and stops the task when it holds no item.

---

## `as` for Renaming

`let { health as hp } = player` uses the same `as` keyword as renaming an import (`import { X as Y } from `module``). One keyword for renaming in all contexts.

---

## Destructuring in Function Parameters

`function greet({ name, health }: Player) -> String` puts the type annotation after the destructured pattern, the same place a single parameter puts it (`name: Type`).
