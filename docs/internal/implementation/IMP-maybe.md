---
name: "IMP-maybe"
description: "Design decisions for Yinz's 'Maybe<T>' built-in generic primitive — its API (.exists(), .value, .or()), its lowering table and its flow-sensitive '.value' rules."
tags:
  - "yinz-compiler"
created_at: "2026-05-17"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Maybe — Design Decisions

User spec: [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md)

---

## What `Maybe<T>` is

`Maybe<T>` is a built-in generic primitive shipped in M5 alongside the generics engine. It expresses "a value of type T that might not exist." Operations:

- `none` — the absent value (built-in keyword)
- `m.exists() -> Boolean` — method (parens — action)
- `m.value` — virtual field (no parens — access; flow-sensitive proof of `.exists()` required)
- `m.or(default: T) -> T` — method (parens — action)

See [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) for the user-facing surface.

---

## Three ideas, three words

Each idea about "no value" has exactly one word. None folds into another.

| Idea | The one word | Meaning |
|---|---|---|
| A value that might not exist | `Maybe<T>` | The type. "No value" is a normal outcome. |
| The absent value | `none` | What a `Maybe<T>` holds when nothing is there. |
| A function that gives nothing back | `Nothing` | `-> Nothing`: the function returns no value at all, so there is nothing to be `none`. |

`Nothing` is not `none`. `-> Maybe<Int>` returns a value that may be `none`; `-> Nothing` returns no value. Absence (`Maybe<T>`) and failure (`errors`) are also two ideas, so they keep two vocabularies: `.exists()`, `.value` and `.or(default)` for a `Maybe`; `.failed()`, `.message` and `.or(default)` for an `errors` result (see [`IMP-errors.md`](IMP-errors.md)).

Text a user reads (docs, diagnostics, hovers) names the type `Maybe<T>` or says "a value that might not exist". It never says "optional" or "nullable".

---

## `Maybe<T>` is a type-system primitive

`Maybe<T>` is the return type of `.get()` on a `Map<K, V>`, so it belongs to the generics engine and not to the narrowing features (unions, `options`, `is Type`). `Map<String, Int>.get(key)` returns `Maybe<Int>`, and a missing key gives `none`, not a runtime panic. A list read (`Array<T>`, `Fixed<T>`) and a string read (`.get()`, `[n]`, `.graphemeAt()`, `.byteAt()`) do not give a `Maybe`: they give the item itself and stop the task on a position that holds no item (Chief's ruling, option B, extended to strings on #4710).

`Maybe<T>` and `T or Nothing` are designed to be one type (the union form rewritten to `Maybe<T>` at type resolution, so there is one encoding). **Built today:** `T or Nothing` stays a plain union (`ast_type_to_type` in `crates/ynz-typeck/src/check.rs` does not rewrite it), so only write `Maybe<T>` where the lowering table below must apply.

---

## LLVM Lowering Decision Table

The lowering is chosen per concrete T at monomorphization time. The decision is mechanical from T's storage class; no heuristics, no per-binding override.

| Concrete T | Encoding | LLVM type | Why |
|---|---|---|---|
| `Int`, `Float`, `Number`, `Boolean` (primitives) | Tagged union | `struct { i1 has_value, T value }` | Fits in 2 words; tag is cheaper than reserving a sentinel value of T |
| Heap-allocated shape pointer (`ynz_alloc`-backed shape) | Null-pointer | `T*` (null = none) | One word; no tag byte; matches Rust's `Option<Box<T>>` optimization |
| `Fixed<U, N>` (stack-allocated array) | Tagged union | `struct { i1 has_value, [N x U] value }` | The whole array is inline; null-pointer encoding doesn't apply |
| `Array<U>` (heap array header) | Null-pointer | `*Array<U>` (null = none) | Pointer = discriminator |
| `Map<K, V>` (heap map header) | Null-pointer | `*Map<K, V>` | Same as `Array<U>` |
| `Pair<A, B>` and other generic shapes with no pointer field | Tagged union | `struct { i1 has_value, Pair<A, B> value }` | No pointer to repurpose; explicit tag required |
| `dynamic Foo` (pointer to a `{ data, table }` pair; not built, see [`IMP-type-system.md`](IMP-type-system.md)) | Null-pointer | `*Pair` (null = none) | A `dynamic` value is one pointer to its pair, so null is the sentinel; `Maybe<dynamic Foo>` is refused until built |
| `String` (heap-allocated UTF-8 bytes) | Null-pointer | `*String` (null = none) | Same as heap shape pointer |
| `Maybe<Maybe<T>>` (nested) | **REJECTED at typeck** — compile error | — | Nested maybe forces a 2-bit tag; almost always a code smell. Compile error suggests flattening. |
| All other generic-shape instantiations | Tagged union | `struct { i1 has_value, ShapeT value }` | Default — safe but slightly more memory than null-pointer when applicable |

**No per-binding override**: the encoding is an implementation detail; users see only `Maybe<T>` and `none`, and the compiler picks the encoding from the table.

**`Maybe<Maybe<T>>` is a compile error**: it would need a 2-bit tag (some-some / some-none / none), a distinction a program almost never means.

IR-snapshot tests in `crates/ynz-codegen/tests/snapshots.rs` assert each row of the table produces the expected LLVM type.

---

## `none` type inference rules

The `none` literal produces a type `Maybe<T>` for some unknown T. T is resolved from context:

| Context | T resolution |
|---|---|
| `let x: Maybe<U> = none` | T = U (from binding annotation) |
| `function foo() -> Maybe<U> { return none }` | T = U (from return type) |
| `arr.add(none)` where `arr: Array<Maybe<U>>` | T = U (from parameter type) |
| `if (cond) { some_value } else { none }` | T = U from sibling branch type |
| `let m: Map<String, Maybe<U>> = { "a": some(5), "b": none }` | T = U (from map value-type annotation) |
| `let x = none` (no annotation, no enclosing call/return) | **Compile error** — "Cannot work out which type `none` should be here. Annotate the binding." |
| `identity(none)` (single-arg generic call, no other parameters constrain T) | **Compile error** — "Cannot work out the type parameter T from a `none` argument alone." |
| `pair(none, 5)` (multi-arg generic call, one arg constrains T) | T = Int for first param if the parameter declares `Maybe<A>`; otherwise compile error per slot |
| `foo(none)` where `foo(give x: Maybe<U>) -> ...` (non-generic) | T = U |

**General rule**: `none` resolves T by walking up the AST one node at a time, looking for a context that types it as `Maybe<U>` for a concrete U. The walk terminates at: (a) immediate type annotation, (b) enclosing call's parameter type, (c) enclosing return type, (d) sibling branch with `Maybe<U>` type. If the walk exhausts these without finding a U, compile error with a suggested-annotation diagnostic.

---

## Flow-sensitive `.value` enforcement rules

`.value` on a `Maybe<T>` binding requires compile-time proof that the value is not none. M5 ships a NARROW subset of flow narrowing (full narrowing including negation/short-circuit/early-return is M6's `if (x is Type)` work).

| Form | `.value` permitted? | Notes |
|---|---|---|
| `if (m.exists()) { m.value }` | YES — flag set on `m` inside then-block | The bread-and-butter case. |
| `if (not m.exists()) { ... } else { m.value }` | YES — flag set on `m` inside else-block | Symmetric to positive form. |
| `if (m.exists() and other) { m.value }` | YES — short-circuit AND propagates the flag | Both RHS and body see `m` narrowed. |
| `if (other and m.exists()) { m.value }` | YES — same | Order doesn't matter for AND. |
| `if (m.exists() or other) { m.value }` | NO — OR doesn't guarantee `m` narrows | Compile error suggests `.or(default)`. |
| `if (a.exists() and b.exists()) { b.value }` | YES — independent flags per binding | Independent maybes each get their own flag. |
| `if (m.exists()) { return ... } m.value` | NO — early-return narrowing is M6 | Teaching error points to M6. Workaround: `if (m.exists()) { use(m.value) } else { return ... }`. |
| `for (i in range(3)) { if (m.exists()) { m.value } }` | YES — flag scoped to if-block | Loop doesn't change `m`. |
| `if (m.exists()) { m = newMaybe(); m.value }` | NO — reassignment invalidates flag | Compile error citing the offending reassign site. |
| `if (m.exists()) { closureCapture(() => m.value) }` | NO — closures don't carry the flag | Forward-defensive; closures are v0.3+ anyway. |
| `m.value` with no surrounding `.exists()` check | NO — compile error | Base case. Suggests both `.exists()` check and `.or(default)`. |

**Scope of the subset**: positive, negative and AND forms are narrowed. Early-return narrowing needs negation-narrowing infrastructure that the `if (x is Type)` work (M6) owns. Reassignment invalidation is mechanical. Closures do not carry the flag.

---

## Documented v0.1 limitation: cycle leak through `Maybe<Self>` mutation

`shape Node<T> { value: T, next: Maybe<Node<T>> }` permits cycle creation through field mutation:

```ynz
let n1: Node<Int> = { value: 1, next: none }
let n2: Node<Int> = { value: 2, next: none }
n1.next = some(n2)   // (annotation-driven literal; some() is the constructor for Maybe<T>)
n2.next = some(n1)   // CYCLE — both nodes leak on scope exit
```

The v0.1 borrow checker does NOT detect reference cycles. The user gets a memory leak (`ynz_free` never reaches the cycled nodes). This is **intentional v0.1 behavior**, not a bug:

- **What**: cycles through `Maybe<Self>` field mutation leak both endpoints
- **Why**: cycle-detection requires global reference-graph analysis, which is borrow-checker work scoped for v0.2+ when the LSP enables interactive cycle visualization
- **Cost to fix later**: 1-2 sessions of borrow-checker work + IDE wiring — not blocking for v0.1's "compiler works end-to-end" goal
- **Trigger to revisit**: when v0.2 LSP work begins, OR when a real workload trips a production leak

Documented in fixture `crates/ynz-driver/tests/fixtures/m5_cycle_leak.ynz` with a comment citing this section.

---

## `Maybe<T>` is built into the compiler

`Maybe<T>` is the return type of `.get()` on `Map<K, V>`, and of `.find()`, `.indexOf()` and similar searches. `.get()`, `.first()` and `.last()` on `Array<T>` and `Fixed<T>`, and `.get()`, `.graphemeAt()` and `.byteAt()` on `String`, give the item itself instead. It is defined inside the compiler and needs no import, like `Array<T>`, `Fixed<T>` and `Map<K, V>`.

`some(value)` constructor: `some(value)` is sugar for "wrap this value as a `Maybe<T>`." Treated like a built-in function but resolved at typeck (no actual runtime call — codegen lowers `some(x)` to the tagged-union construction or pointer-wrap directly).

- **Why it exists**: a list read gives `T`, so a custom iterable over a list needs `some(self.items[self.position])` to return `Maybe<T>`.
- **Ownership**: the value is handed to the maybe the way `list.add(value)` hands it to a list (`store_value`). A shape, list or map that is a piece of another owner needs `.copy()`; a string is copied by the store seam. The result is `Fresh`, with the payload in the form a returned maybe has (an owned string, list or map; a counted heap cell for a shape or an inline `number`), so a binding, a `return` and a store take it as they take a Yinz function's result (`string_ownership::is_user_call` names `some`).
- **Payloads**: `Int`, `Float`, `Boolean`, options, `String`, `Number`, shapes, `Array`, `Map`. A `Maybe` is refused with a teaching error (a maybe of a maybe is not a type); ranges, `Fixed`, unions, channels, dynamic contracts and handles are refused by name.
- **Typing**: an expected `Maybe<T>` (annotation, field) types a literal argument, so `{ word: some({ text: `inner` }) }` works.
- **Name**: a function the program defines as `some` is the one called; the built-in applies only when none exists.
- **Registry**: a generic `free_fn` entry (`param_types = ["T"]`, `param_ownership = ["give"]`); the scalar free-fn table skips entries naming `T`, and `check_some_call` is the one dispatch.
- **Kernel mode and cost**: needs no runtime beyond what a shape or string payload already uses (an `Int` payload needs none); `ynz build --kernel` accepts it. Lowering is one envelope store, O(1) per call, with no new analysis.

---

## Cross-References

- [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) — user-facing surface
- [`docs/internal/implementation/IMP-generics.md`](IMP-generics.md) — generics engine that `Maybe<T>` is built on top of
- [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) — collections: `Map` reads return `Maybe<T>`, list and string reads return the item itself
- [`docs/reference/REF-golden-rules.md`](../../reference/REF-golden-rules.md) — Rule 2 (compile-time safety) governs the flow-sensitive `.value` check
- [`.claude/rules/dot-postfix.md`](../../../.claude/rules/dot-postfix.md) — `.value` is access (no parens), `.exists()` and `.or()` are actions (parens)
- [`.claude/rules/vocabulary.md`](../../../.claude/rules/vocabulary.md) — `maybe T` (user) and `Maybe<T>` (since M5 syntax-lock) terminology
