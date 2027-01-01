---
name: "IMP-scope"
description: "Design decisions for Yinz's block-scoping rules and the ban on file-level variables and constants."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Scope — Design Decisions

User spec: [`docs/reference/REF-scope.md`](../../reference/REF-scope.md)

---

## Block Scoping Only

No variable hoisting. Variables exist only in the block where they're declared.

**Why**: Variable hoisting (`var` in JavaScript) is a reliable source of confusion — a variable can be used before its declaration and still works, just with `undefined`. Block scoping (`let`/`const` in ES6, Rust, Go, Swift, C#) matches how developers actually reason about code. See a `let`, know exactly where the variable lives. No surprises.

---

## No File-Level Variables

A file holds declarations only: functions, shapes, options, imports and exports. A `let` or `const` outside a function is a compile error ("Unexpected `const` at the top level."). To share a fixed value across a file or between files, write a function that returns it and export that.

**Why**: a variable that any function can change creates hidden dependencies between functions, makes execution order matter, and lets two tasks change it at once. A file-level `const` would be safe to read, but it needs a second form of value (a compile-time value with its own rules for which calls are allowed) next to functions, which already share fixed values with one concept and one way to do it.

**Compile cost**: none. The parser rejects the declaration. **Kernel mode**: no runtime part, so it works under `--kernel`.
