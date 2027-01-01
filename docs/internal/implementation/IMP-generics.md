---
name: "IMP-generics"
description: "Design decisions for Yinz's generics system, covering both type generics (shape<T>) and function generics using the same bracket-after-name syntax."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Generics — Design Decisions

User spec: [`docs/reference/REF-generics.md`](../../reference/REF-generics.md) (type generics and function generics).

---

## Two kinds of generics

Yinz has both **type generics** and **function generics**, both using the same bracket-after-name syntax.

**Type generics**:
```ynz
shape Pair<A, B> {
  first: A
  second: B
}

shape Box<T> {
  value: T
}
```

**Function generics**:
```ynz
function identity<T>(take value: T) -> T {
  return value
}

function pair<A, B>(take first: A, take second: B) -> Pair<A, B> {
  return { first, second }
}
```

**Why both**: type generics are unusable without function generics. Collections (`Array<T>`, `Map<K,V>`) need generic functions (`.filter`, `.map`, `.sort`) that work on any T.

---

## Syntax: brackets after the name

Same bracket convention used everywhere else parameterized types appear:

| Use | Syntax |
|-----|--------|
| Generic type | `shape Pair<A, B> { ... }` |
| Generic function | `function pair<A, B>(...) -> Pair<A, B>` |
| Parameterized type instance | `Array<Player>`, `Map<String, Int>`, `Number<70>` |
| Type parameter constraint | `function sort<T follows Comparable>(...)` |

One syntax. Angle brackets everywhere for type parameters.

`<>` always means type parameter and `[]` always means index (`arr[0]`), so a call like `identity<Int>(5)` is never read as indexing. Rule 12 (most intuitive syntax) also favours `<>`.

---

## Constraints: `follows` inline

Constraints use `follows` (the same keyword as type contracts) and are written **inline** with the type parameter:

```ynz
function sort<T follows Comparable>(take items: Array<T>) -> Array<T> { ... }

function describe<T follows Comparable, U>(item: T, label: U) -> String { ... }   // only T is constrained; U is a second type parameter
```

There is no separate `where` clause: the constraint sits next to the type parameter it limits, so the reader finds it without looking elsewhere (Rules 4 and 13).

---

## Type arguments worked out at call sites

The compiler works out type parameters from argument types at the call site. Users almost never write the type parameter explicitly:

```ynz
let x = identity(5)                    // T is Int
let p = pair(`alice`, 42)              // A is String, B is Int
let sorted = sort(players)             // T is Player

// Explicit only when no argument carries T (createList is a function you define):
let empty = createList<Player>()       // no args, T must be specified
```

This matches Rule 8 (compiler does the hard work): beginners do not write `<T>` for normal calls. The angle-bracket type-param syntax exists primarily for the *function signature*, not the call site.

---

## Compile errors

A constraint is checked at each call, in `crates/ynz-typeck/src/check.rs` (the `follows` constraint loop, near "Verify follows constraints"). Each error has a WHAT, a WHAT INSTEAD and a WHY:

```ynz
function sort<T follows Comparable>(take items: Array<T>) -> Array<T> { ... }

shape Player { name: String, health: Number }

let players: Array<Player> = [...]
let sorted = sort(players)
// COMPILE ERROR: Type `Player` does not follow contract `Comparable`.
//   WHAT INSTEAD: To use `Player` here, add `follows Comparable` to its declaration and write the functions the contract lists.
//   WHY: `sort<T follows Comparable>` requires the concrete type to satisfy the `Comparable` contract.
```

A type argument that is not a shape (for example `Array<Int>` where `T follows Comparable`) fails with ``Type `Int` does not follow contract `Comparable` — only shapes can follow contracts.``

A type parameter no argument can bind is an error too:

```ynz
function identity<T>(take value: T) -> T { return value }

let x = identity()
// COMPILE ERROR: Cannot work out the type parameter `T` for function `identity` — pass a value or annotate explicitly.
//   WHAT INSTEAD: Examples: `identity(5)` (T is Int) or `identity<Int>()`
//   WHY: Yinz works out type parameters from the argument types. If there are no arguments, specify the type explicitly.
```

The elided `{ ... }` bodies are not compilable as written.

---

## Built-in generic: `Maybe<T>`

See [`docs/internal/implementation/IMP-maybe.md`](IMP-maybe.md) for `Maybe<T>`, the first built-in generic primitive. It's the return type of `.get()` on `Map<K, V>` (a list read or a string read gives the item itself), and it uses the same engine as user-defined generics.

---

## Kernel Mode and Compile Cost

- **Kernel mode**: generics need no runtime. A generic function or shape builds under `ynz build --kernel` as long as the types it is used with do (`IMP-no-runtime-mode.md`).
- **Compile cost**: the type checker matches each argument against its parameter once per call (`unify_param` in `crates/ynz-typeck/src/generics.rs`) and checks each `follows` constraint once per call. Code generation compiles one copy of a generic function for each distinct set of type arguments, so the binary grows with the number of distinct uses and a call costs no more at run time than a call to a hand-written copy. Type checking is cached per file by the compiler's incremental queries, and nothing waits for a release build.

---

## Not in the language

**Higher-kinded types** (generic over generics, e.g. `Functor[F[_]]`): Yinz has none and is not a Haskell-flavored language.

**Rust-style `'a` markers**: not exposed. The compiler works ownership out itself; users write `change` and `take` on parameters, never on type parameters.

**Const generics with arbitrary values:** Yinz has no general-purpose const generics. Use `FixedArray<T>` where a size is part of the type.

**A contract that names another type**: Yinz has none; use explicit type parameters.
