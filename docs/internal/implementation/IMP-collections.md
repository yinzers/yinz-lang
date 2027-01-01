---
name: "IMP-collections"
description: "Design rationale for Yinz's collection types (FixedArray<T> vs Array<T>, Map<K,V>), the no-method-chaining rule, collection method naming conventions, by-value inline array element storage, and the automatic per-field array layout."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Collections — Design Decisions

User spec: [`docs/reference/REF-collections.md`](../../reference/REF-collections.md)

---

## Collection Type Names

The collection types are written `Array<T>`, `FixedArray<T>`, `Map<K, V>` and `Channel<T>`. Every type name starts with a capital letter, built-ins included, so a reader tells a type from a function or variable by its first letter (Golden Rule 10). `.map(...)` and `range(a, b)` stay lowercase: they are a method and a function, not types.

`Channel<T>` also works in call position, like a shape literal: `Channel<Int>(8)` creates a channel with room for 8 values. Old lowercase spellings (`array<T>`, `fixedArray<T>`, `map<K, V>`, `channel<T>`) are a compile error with a quick-fix, with no alias (IMP-versioning). A user shape named `Array`, `FixedArray`, `Map` or `Channel` is refused as a reserved built-in type name.

---

## `FixedArray<T>` and `Array<T>`

`FixedArray<T>` = stack-allocated, size-locked at creation. `Array<T>` = heap-allocated, growable.

**Why**: Golden Rule 7 — the fast form is chosen for you. A list literal is an `Array<T>`; when the compiler proves the list is never grown it stores it as a `FixedArray<T>` (see "Auto-promotion: `Array<T>` → `FixedArray<T>`" below) and shows the user the explicit form. Writing `FixedArray<T>` yourself says the size will not change.

There is no `collection<T>` type: "collections" is an English umbrella term for `FixedArray<T>`, `Array<T>` and `Map<K,V>`, not a type.

**No spread operator**: the compiler handles optimization internally.

---

## No Method Chaining

Each operation gets its own line with a named variable.

**Why**: Golden Rule 9. Named intermediate results are documentation — the variable name says what that step produces. Every step is debuggable — you can inspect any intermediate value.

---

## Collection Method Naming

Several method names chosen for plain-English readability over functional programming convention:
- `.filter(fn)` over `.where(fn)` — more standard, clearer to non-FP developers
- `.limit(n)` over `.take(n)` — "limit to N results" reads like English; `take` is also an ownership word
- `.prepend(item)` mirrors `.append()`, non-mutating, works on both `FixedArray` and `Array`
- `.get(index)` over `items[n]` — on a list it returns the item itself and stops the task when the position holds no item; brackets are sugar for `.get()`
- `.last()` mirrors `.first()`, returns the item itself like `.first()`

Plain English names are the rule (Golden Rule 5): `.limit`, `.filter`, `.prepend` are instructions anyone can guess.

### Method surface

The lowering functions `lower_array_method`, `lower_fixed_method` and `lower_map_method` (`crates/ynz-codegen/src/emit.rs`) handle only the methods below. Every other `Array`, `FixedArray` and `Map` method the registry lists is marked `built = false` in `registry/features.toml`, and the type checker refuses a call to it with a teaching error that says what to write instead (`crates/ynz-typeck/src/unbuilt_collection_methods.rs`). The registry flag is the one source: the refusal reads it, and the parity test `crates/ynz-codegen/tests/collection_method_parity.rs` builds a probe for every method and fails when one is neither lowered nor flagged. Building a lowering means deleting `built = false`, `not_built_instead` and `not_built_example` from its entry.

| Type | Methods `ynz build` compiles |
|---|---|
| `Array<T>` | `count`, `add`, `get`, `first`, `last`, `set`, `contains`, `remove`, `copy`, `freeze` |
| `FixedArray<T>` | `count`, `get`, `first`, `last`, `set`, `copy`, `freeze` |
| `Map<K, V>` | `count`, `has`, `get`, `set`, `remove`, `keys`, `values` |

Array methods that change the array (so only `Array<T>` has them):

- `remove(index)` (built): removes the element at `index` and returns it as a plain `T` (not a `Maybe<T>`); the caller owns it, the array releases nothing, and the later elements move up one place. An index outside `0..count` stops the task with the teaching failure `ynz_panic_array_remove_out_of_range` (Chief's ruling, option B), raised through the same task-isolated path as an out-of-range write and a list read (`raise_unless_array_position_exists`, file:line:col of the call).

Map methods:

- `keys()` (built) returns an `Array<K>` and `values()` (built) returns an `Array<V>`, both in the order the entries were added. The result is a fresh array (`builtin_method_returns_fresh`, and `temporaries::is_fresh_builtin_result` for a call whose result nothing binds): a binding owns it, an unbound result is released at statement end. The compiler never copies an item for you (Golden Rule 1): the array shares nothing with the map only if the user wrote `.copy()`, so where an item owns memory (a string, array, map, shape or `Maybe` of one) the call is refused with a teaching error that says to write `.copy()`. Items that own nothing (`Int`, `Float`, `Boolean`) are copied bits.
- `remove(key)` (built): deletes one key and returns its value as `Maybe<V>`; a key that is absent returns nothing and changes nothing. The caller owns the returned value, and the map releases the key it stored. The remaining entries keep their insertion order (`for` walks that order).

Removal storage (`ynz-runtime`): the key leaves the insertion-order buffer (a shift of the later keys, O(count)); its slot becomes empty when the next slot is empty and deleted otherwise. Deleted slots are counted in the map header (`deleted_slots`; map header 80 bytes, array header 32) and growth fires on live plus deleted slots at the 75% load, so insert/remove churn rebuilds the table instead of leaving it with no empty slot.

Removal from the collection a `for` loop walks is a compile error (`WalkedCollectionRemovedFromInLoop`, `Checker::check_walked_collection_not_removed_from`). The loop reads the collection's count once before its first pass (`FOR_COUNT_SLOT_PREFIX` in a suspending loop), so a removal would skip the next item and then read places past the shortened end. A map's refusal has its own text (`WalkedCollectionRemovedFromInLoopMap`): a map has no numbered places, so it speaks of the order the entries were added in. Decided: compile time, no runtime check or header counter (search the history for `WalkedCollectionRemovedFromInLoop`). One predicate decides (`walked_place::removal_shortens_walked_collection`: the removed place is the walked place or a prefix of it, since removing from a prefix can free the walked list). Two sources feed it:
- a `.remove` written in the body whose receiver is typed as an array or map;
- a call to a function that removes from the argument it receives, through any depth of calls, plain or generic: `walked_place::analyze_param_places` with `ParamEffect::Removes`, a fixpoint over the module's call graph like the assignment summary, stored as `FunctionSig::removed_param_places` and `GenericFnSig::removed_param_places` and exported with the signature. `Checker::callee_effects_on_parameters` looks in `sig_table.fns` and then `generic_fn_table.fns` and matches a method-form receiver against a generic first parameter with `generics::parameter_type_accepts`; `WalkedListWrittenInLoop` reads the same lookup, so a generic function that assigns the walked list is refused too.

The summary reads bodies syntactically, so `remove(items, position)` or `items.remove(position)` on a parameter place counts whatever the receiver's type; a user function named `remove` is summarised as well, and a coincidence between the two can only refuse more, never miss. Compile cost: a second fixpoint of the same shape as the assignment summary, O(rounds x functions x body size) once per module in `check_query`, plus one walk of each `for` body over an array or map. A call through a `dynamic` contract is resolved by function name like any call. A function that adds to the walked collection is not refused: the loop walks the count it started with.

Ownership: `Array.remove` joins `string_ownership::is_user_call` and `Map.remove` joins `builtin_method_returns_fresh` and `builtin_method_returns_fresh_maybe`, so a binding takes the item, an unbound result is released at statement end, and the item is released exactly once.

Auto-promotion checklist (Yinz Auto-Promotion Protocol): no stricter or faster form of `remove` applies. The one a compiler could prove is a swap-with-last removal on an array whose order is never read, which changes observable order and needs an order-reliance analysis that does not exist; `removeLast` already is the cheap form for the caller who knows they want the end. So there is no lint rule, IDE hint or override for `remove`, and the omission is deliberate.

---

## Bracket Sugar for `.get()` and `.set()`

Brackets at a value position desugar to `.get()` (read) or `.set()` (write):

```ynz
let p = players[3]              // sugar for players.get(3)         → Player (stops the task if there is no item 3)
let s = scores[`alice`]         // sugar for scores.get(`alice`)    → Maybe<Number>
let c = name[0]                 // sugar for name.get(0)            → String (stops the task if there is no character 0)

players[2] = newPlayer          // sugar for players.set(2, newPlayer)
scores[`bob`] = 75              // sugar for scores.set(`bob`, 75)
```

Works on: `Array<T>`, `FixedArray<T>`, `Map<K,V>`, `String` (read only: a string cannot be written through brackets).

Does NOT work on: shape values. Shapes use dot access for fields, and functions are called with dot sugar — brackets at a value position on a shape value are a compile error. This forces the visual distinction between "compile-time-known field name" (dot) and "runtime value lookup" (bracket).

**Bracket sugar:**
- On a list (`Array<T>`, `FixedArray<T>`) it returns the item itself, and a position the list does not hold stops the task (Chief's ruling, option B: a position past the end is a mistake, and a `Maybe` would put an `if` on every read). On a `String` it behaves the same way and returns the character itself (Chief's ruling: strings act exactly like lists, for the same reasons: what a newcomer would guess, and no envelope to build). On a `Map<K, V>` it still returns a `Maybe`, because a missing key is an ordinary answer.
- `list.get(i)` and `list[i]` are one capability: both go through `lower_list_read` in codegen, with the same check and the same failure (decided: one API per capability, brackets as sugar, as for `.set()` and `Map.get`).
- It does not conflict with type parameters: `Array<Player>` is a type (in a type annotation), `players[0]` is a value (in an expression).

Brackets work on `Array`, `FixedArray`, `Map` and `String` for read, and on `Map`, `Array` and `FixedArray` for write. `map["key"]` is allowed.

**Map keys use brackets, never dot.** Maps have methods (`.count()`, `.get()`, `.set()`, `.keys()`, `.values()`, `.filter()`, etc.), so a key named `count` accessed by dot would collide with `.count()`. Map keys are runtime data and method names are compile-time built-ins; brackets keep them apart: `` m[`count`] `` is a key lookup, `m.count()` is a method call. Shapes use dot because the compiler checks their declared field names against the functions callable through dot sugar.

**Out-of-bounds on a list read:** `list[i]`, `.get(i)`, `.first()` and `.last()` check the position before they read. Codegen emits one unsigned compare of the position against the count (a negative position is a huge unsigned number, so one compare covers both) and a branch to a cold block that calls `ynz_panic_list_read_out_of_range(kind, index, count, file, line, col)`; `kind` says `get`, `first` or `last`, so `first()` of an empty list names `first()` and not position 0. The function shares `array_holds_text` and `task_failure::raise` with the write and remove failures, so the task-isolation rules are the same: outside a task the program flushes and aborts, inside any task, `background` included, only that task stops. A `FixedArray` read with a constant position inside the list emits no check; a `for` loop reads without an index and emits no check. Cost against Rust's `v[i]`: the emitted machine code has the same hot path as Rust's `Vec<i64>` read, one load of the count, one unsigned compare, a branch to a cold block that calls the failure function, one load of the data pointer, one load of the element and the return. Compile cost: none beyond the existing passes, and no analysis runs only in release builds.

Auto-Promotion checklist (the compiler proves a cheaper form and uses it): a read at a constant position inside a `FixedArray` emits no check; a `for` loop reads without an index and emits no check; in a counting loop (`while (position < items.count())`) LLVM drops the check at `-O2` because the loop bound proves it (pinned by `high_counting_loop_over_a_list_reads_with_no_check_once_optimized`), and `YNZ_NO_OPTIMIZE=1` keeps it. The compiler's own range analysis (`int_ranges.rs`) tracks `Int` intervals, not list counts, so it proves nothing about a read; that analysis is not built.

`--kernel`: the failure is one more call into the runtime's task-failure function, like division by zero and overflow, so it follows them when the no-runtime mode routes failures to the user's panic handler.

**Out-of-bounds on `.set()`:**

```ynz
let arr: Array<Number> = [1, 2, 3]
arr[10] = 99
// RUNTIME ERROR: array write out of range (index 10, count 3) at main.ynz:2:1
//   To add an item at the end, use .add(value). To replace an item, check the position first.
```

Writing past the end never grows the array (no sparse growth); out-of-bounds `.set()` is a runtime error. Codegen checks the position before every user-written `Array` write (`arr[i] = v` and `.set(i, v)`) and calls `ynz_panic_array_write_out_of_range`, which raises a task failure like the overflow and divide-by-zero panics (`crates/ynz-runtime/src/lib.rs`). `FixedArray` writes (`fixed[i] = v` and `.set(i, v)`) take the same check against the compile-time length and the same failure path; a constant position inside the list gets no check. The check runs before the value is built, so a failed write leaves no half-built value to free. The runtime's own `ynz_array_set` and `ynz_array_blank_cell` still abort on a bad index; compiled code only reaches them with a position it has already checked or read from the same list.

---

## `.set()` on `Array<T>` and `FixedArray<T>`

`.set()` exists on maps, arrays and fixed arrays, so the bracket-write sugar works the same everywhere; arrays and fixed arrays take `.set(index, value)`:

- `Array<T>.set(change self, index: Int, value: T) -> Nothing`: replaces the item at `index`. An index outside the array stops the task.
- `FixedArray<T>.set(change self, index: Int, value: T) -> Nothing`: the same. An index outside the list stops the task.

These replace existing items only. Use `.add()` to append.

---


## `Map<K,V>` Implementation

`Map<K,V>` is an open-addressing hash table with linear probing and one control byte per slot (empty, deleted or a 7-bit fingerprint of the key's hash). There is no separate chaining and no linked list. The runtime keeps the header, control bytes, keys, values and insertion-order index as five separate allocations, all through `ynz_alloc` and `ynz_free`, so the allocation counter sees every one (`YNZ_ALLOC_COUNTER_OUTPUT`). Growth allocates the new buffers, copies the entries and frees the old ones; it never calls `realloc`.

### Hashing

Every key is hashed with SipHash-2-4 under a random per-process key (`ynz_siphash_init` draws it from the operating system at program start), so a program that hashes attacker-controlled keys is safe from hash-collision attacks. Safe is the default so someone who has never programmed is protected before learning such attacks exist. The compiler picks no other hash, and users cannot pick one: no surface syntax for a faster hash for trusted keys exists. Lookup cost against Rust's `HashMap` (which also defaults to SipHash-1-3 with a random key) has no Rust baseline benchmark yet.

### Iteration order: insertion order

Iteration order is insertion order, never random, so a test that passes locally gives the same order in CI. The cost is the parallel insertion-order buffer, one 8-byte index per entry on a 64-bit target.

### `--kernel`

`Map` allocates from the heap and draws its hash key from the operating system, so it needs the standard runtime. Under `--kernel` today it builds and runs against that runtime (see [`IMP-no-runtime-mode.md`](IMP-no-runtime-mode.md)); a no-runtime `Map` is not built.

---


---

## `Array<T>` Growth Factor — 2×

When `Array<T>` runs out of capacity, its capacity doubles (`ynz_array_add` in `crates/ynz-runtime/src/lib.rs`). Doubling keeps the number of reallocations logarithmic in the final size.

**`FixedArray<T>` covers known-size**: if the user knows the final size, they should use `FixedArray<T>` from the start (stack-allocated, size-locked, zero growth). The `Array<T>` growth factor only matters when the size is genuinely dynamic. There is no `array.withCapacity(n)` API — `FixedArray<T>` IS the answer for "I know the size."

### Auto-promotion: `Array<T>` → `FixedArray<T>`

The compiler promotes an `Array<T>` binding when it proves the binding is never grown and a `FixedArray<T>` can take its place at every use. The proof is the list below.

The proof (`ynz_typeck::array_promotion::promoted_array_lets`, the one producer the hint and the type checker both read) holds for a `let name: Array<T> = [a, b, c]` when:

- `T` is `Int`, `Float` or `Boolean`, and the value is a list literal with at least one item (the length is the stack block's size; an empty literal or a value built at run time keeps the heap `Array`).
- Every use of `name` in the function is one a `FixedArray<T>` follows: `count`, `get`, `first`, `last`, `set`, `name[i]`, `name[i] = v`, or `for (x in name)`. Any other use keeps the heap `Array`: an argument (a `FixedArray<T>` is not assignable to an `Array<T>` parameter, so promotion would break the call), a returned or stored value, a reassignment, and any call that grows the array (`.add()`, `.remove()`). A call to a function that takes the array as a parameter is one more argument, so it keeps the `Array` whether or not that function grows it.
- The function is not generic.

**Not covered by the proof** (each keeps the heap `Array`):

- Items that are `String` or a `shape`. The first build covers items that own no heap. A `FixedArray` list of strings or shapes keeps one heap cell per item (see "`FixedArray<T, N>` in function signatures"), so the stack form saves less.
- Generic functions. The promotion is decided in the checker's non-generic body check; the generic body check does not apply it.
- A value whose length is known only at run time, such as `let rows: Array<Int> = makeRows()`. A stack block needs its length when the program is compiled.
- Passing a promoted array to a function or returning it. A `FixedArray<T>` is not assignable to an `Array<T>` parameter or return type, so this use keeps the `Array`; making it promotable would need a design for the call boundary.

**The Tier 3 lint** `prefer-fixed-when-immutable` is the third surface of the hybrid model, described under "The lint" below.

When the proof holds, THREE things happen:

1. **Codegen auto-promotion (silent perf win)**: the type checker types the binding as `FixedArray<T, N>` (`Checker::promote_array_annotation`), so codegen emits the `FixedArray<T>` form with no codegen-side special case — stack-allocated (`alloca [N x i64]`), no heap, no growth tracking. The user gets the perf benefit automatically without rewriting source. Cost: one AST walk per function, O(statements + expressions); no whole-program pass.

2. **Muted IDE hint (informational, always-on)**: `array_to_fixed_promotion_hints` returns, for each promoted binding, the label `// promoted to fixed — never grown` and the span of the written `Array` keyword. The editor (`replacement_marker`) draws a dotted underline on that `Array` and offers the rewrite action "Write 'FixedArray' instead of 'Array'", which turns the source into `let nums: FixedArray<Int> = [1, 2, 3]`; the label text is carried on the hint and is not drawn. The hover text is the `array_to_fixed_promotion` entry in `registry/features.toml`. The user sees that the compiler made a perf-positive decision, even if they don't act on it.

3. **Tier 3 lint (teaching nudge)**: `prefer-fixed-when-immutable`, a registry-path lint pass (`lint/passes/prefer_fixed_when_immutable.rs`, `[[lint_rule]]` in `registry/features.toml`). It walks each function through `FunctionDefNode::promoted_array_lets`, which calls the same `promoted_array_lets_of_function` the hint calls (the one place the generic-function exclusion lives). It cannot fire where the compiler did not promote, and no second analysis exists. It reports on the written `Array` keyword, once per promoted binding, and `ynz build` prints it as a `SUGGESTION:` line.

The three surfaces answer different questions:
- The **codegen** answers "what runs at runtime?" — invisible, auto-applied.
- The **hint** answers "what did the compiler decide?" — visible always, click to materialize.
- The **lint** answers "what should I write in source?" — actionable, recommends the rewrite so a later `.add()` becomes a compile error instead of a silent return to the heap.

One wording serves the hover and the lint. The lint's WHAT and WHY are the hover's WHAT and WHY word for word, and the WHAT INSTEAD shares its two sentences with the hover's: "Write `FixedArray` instead of `Array` in the annotation" and "If you do need to add items later, keep `Array`." The lint adds the user's own rewritten annotation after the colon (`scores: FixedArray<Int>`), which is the text a test applies to the source and builds. A parity test (`medium_prefer_fixed_says_the_same_words_as_the_hint_hover`) fails if the two registry entries drift.

Hover on the underlined `Array` (the registry text) and the lint's text:
- **WHAT**: The compiler stores this value as a fixed-size `FixedArray<T>` instead of a growable `Array<T>`, because this function only reads it, counts it, writes its items in place or loops over it, and never grows it or hands it to anything that expects an `Array`.
- **WHAT INSTEAD** (hover): Write `FixedArray` instead of `Array` in the annotation, for example `let nums: FixedArray<Int> = [1, 2, 3]`, or use the "Write 'FixedArray' instead of 'Array'" action on the underlined word. If you do need to add items later, keep `Array`.
- **WHAT INSTEAD** (lint): Write `FixedArray` instead of `Array` in the annotation: `nums: FixedArray<Int>`. If you do need to add items later, keep `Array`.
- **WHY**: A fixed-size list never has to grow, so it is cheaper to create and use than a growable `Array`, and writing `FixedArray` tells readers its size will not change.

The compiler's own choices that the user cannot write out, such as auto-Arc and auto-`wait`, stay silent. Same three-surface model as `mutable-when-const-suffices` for `let → const` ([`docs/internal/implementation/IMP-linting.md`](IMP-linting.md)).

For auto-promotions where the explicit form has NO typeable syntax (e.g., auto-SoA, where there's no `soa Array<T>` keyword), only the lint-suggestion surface applies — the muted-hint protocol requires click-to-make-explicit to produce real Yinz syntax. See ["Auto-SoA layout"](#auto-soa-layout) below and [`.claude/rules/inference.md`](../../../.claude/rules/inference.md) "Two Surfaces for the Same Decision" section.
## Array element storage — by-value inline

`Array<Shape>` elements are stored **by value, inline** in the array's heap buffer — variable slot
width = `sizeof(elem)`, exactly like `Array<Int>` stores i64 values inline. Shape elements are not stored as pointers.

### Ownership

The array OWNS its element bytes: the heap buffer survives a `wait`, so the shapes do too, whether their field values are literals or computed at runtime (see [`IMP-concurrency.md`](IMP-concurrency.md) for the `ArrayShapeRuntimeFieldWithWait` guard that this representation lifted).

### One allocation per buffer

The whole array is a single contiguous allocation of `cap × elem_size` bytes. The SoA layout
variant (next section) is the SAME single allocation, segmented per field, with segment offsets
computed at compile time from `cap ×` per-field sizes — a layout variant of one representation,
never a second substrate.

Elements are never separate heap cells or LLVM module globals.

### Releasing an array

`ynz_array_drop` frees the header and the buffer and does not look at the items. `ynz_array_release` is the call that frees an array together with what its items own: it calls the release glue for the element type (`ynz_release_<type>`) on each item, then drops the header and buffer, and codegen passes the glue for every array whose items own memory. The alloc=free parity check (`YNZ_ALLOC_COUNTER_OUTPUT`) gates both.

### `contains` on `Array<Shape>` = field-wise value equality

By-value storage has no pointer identity, so `contains` compares by value:
`roster.contains(pirate)` reads as content membership (GR4) and matches every primitive cell's
behavior. Implemented as per-field GEP compares (`shape_value_eq`,
`crates/ynz-codegen/src/emit.rs`), never as pointer identity or a whole-element memcmp.

**String fields compare by content** (`shape_value_eq`; `Array<String>.contains` does the same),
because shapes are data, not identities. **Nested shape and collection fields still compare by
identity.**

### Stores hand the value over

Storing a shape (or `Maybe`) value into a shape field, a map value, an array element or a
`background` spawn hands the source over (`IMP-ownership.md`, "Stores are sinks"): the
collection holds the bytes the source held, and the source name cannot be read or changed after
the store. By-value storage has no stable pointer to alias, and shapes are data, not identities.

**Teaching note (the most surprising divergence for readers who know another language with references):** Such
developers expect aliasing here: a stored value is a reference, so push-then-change changes what
the array sees. In Yinz a store hands the source over, so the source name cannot be read or changed after the store.
To keep working with the source, store a copy; the collection holds a snapshot taken at the store:

```ynz
shape Position {
  x: Number
  y: Number
}

let path: Array<Position> = []
let p: Position = { x: 1.0, y: 2.0 }
path.add(p.copy())
p.x = 99.0
// The stored element still has x == 1.0 — the copy was taken at the call.
// Without `.copy()`, the read of `p` on the next line is refused.
// To change the stored element, write through the collection: path[0] = { x: 99.0, y: 2.0 }
```

The user spec ([`REF-collections.md`](../../reference/REF-collections.md)) must keep carrying this
in plain words for someone who has never programmed — it is a spec callout, never a silent divergence.

### Layout forcing is harness-only

`YNZ_SOA_FORCE` is an internal, test-only env var, `soa_force_env` (`crates/ynz-typeck/src/queries.rs`), used
by the calibration harness for A/B layout forcing. It is **never user-facing syntax**: no source-level opt-in or opt-out for layout exists.

### Layout metadata

Layout metadata is exposed as a tested shape, `LayoutDecision`
(`crates/ynz-typeck/src/soa.rs`), consumed by the Tier 3 lint hover. Per-field segment offsets are computable from
`cap ×` field sizes, so a compile-time serializer (see
[`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 6) can reconstruct
unified values from either layout by reading it.
## Auto-SoA layout

When admission criteria hold, the compiler stores a qualifying `Array<Shape>` in a per-field layout
("SoA" in code identifiers): per-field segments instead of whole-element slots, inside the same single
allocation as the by-value representation above. Zero syntax change; byte-identical program
output in both scheduling modes. User-facing text says "stored as separate per-field arrays".

### Admission criteria

An array is SoA-admitted only when ALL hold; any failure keeps the whole-element layout:

1. **Compile-time-provable length > `SOA_SIZE_THRESHOLD` (64) and NO growth ops** (`.add()`/push
   anywhere on the binding declines). Growth under segmented layout forces a per-segment
   re-layout on every realloc. The provable-length rule keeps the
   "length > threshold at the analysis-time proof point" criterion honest instead of guessing
   runtime sizes. A runtime-length or grown array keeps the whole-element layout.
2. **Escape-decline** — an array passed as an argument, returned, stored into another value, or
   crossing a module boundary is DECLINED (the analysis cannot see all accesses, and a
   partial-visibility layout decision would be silently wrong). The shape-level filter on
   functions that take the element shape as `self` (`LendSelfMethod`) is retained as defense-in-depth on top.
   Cross-function propagation is not built: it would need interprocedural field-access summaries.
3. **≤ 2 fields in the UNION of fields accessed across ALL loops over the array** in the owning
   function; ≥ 3 declines. There is no per-loop scoring: one array has one layout.


### Element reads: the loop's own bound replaces the capacity check

Because an admitted array never grows, its header length always equals its capacity. An element
read outside a loop (`pts[i]`) compares the index against the capacity and stops the task with the list
read failure when it is out of range. The element read of a `for (x in array)` loop, plain or suspending, skips that compare: the
loop already bounds its index by the header length, so the compare could never fail. Every other
gather, the scatter and `.copy()` keep their checks. (`soa_gather_loop_element_into` against
`soa_gather_into`, `crates/ynz-codegen/src/emit.rs`; locked by
`crates/ynz-driver/tests/v0_3_p4344_soa_loop_guard.rs`.)

### One layout authority — padding wins

Both layout transforms (false-sharing padding and the per-field layout) are resolved by ONE authoritative
source — the layout-decisions query producing `LayoutDecisions`
(`crates/ynz-typeck/src/soa.rs`) — consumed by every codegen path, never re-derived (per
[`.claude/rules/authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md)). When a shape is
simultaneously cross-thread-padded AND an SoA candidate, the authority resolves to
**padding-only**: correctness under false sharing outranks cache-locality perf, and a
cross-thread array is outside SoA's provable-single-thread model anyway (the escape criterion would independently
decline it). A byte-layout-asserting both-candidate fixture locks the precedence.

### Kernel mode: the per-field layout is disabled under `--kernel`

Padding uses the same gate (one predicate, same dual-mode testing story). Kernel mode has
no real programs today, so divergent kernel and layout states would multiply the fixtures for no
user.

### Teaching surface — Tier 3 lint only, no muted hint

Auto-SoA is the canonical "no typeable explicit form" auto-promotion
([`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)): **Tier 3 lint
YES, muted hint NO** — there is no `soa Array<T>` syntax for click-to-make-explicit to produce.
The lint rule is `array-using-soa-layout` (`registry/features.toml`), firing on the array
declaration. The *identifier* is a registry-internal convention (the "soa" acronym is
fine there); ALL user-facing hover text is jargon-free — "stored as separate per-field arrays",
never "struct" or the layout's engineering name — and is mechanically gated by
`no_banned_jargon_in_lint_rule_templates` in `crates/ynz-diagnostics/tests/jargon_audit.rs`, which
audits every `[[lint_rule]]` entry's template text. The debugger's unified view over this storage is a deferred tooling feature in the registry (`dap-soa-unified-view`).

### Build settings and threshold

`ynz build` runs an LLVM `default<O2>` pass pipeline by default; `--no-optimize` / `YNZ_NO_OPTIMIZE` opt out. The correctness claim is unconditional: byte-identical dual-mode output on the one elem_size-aware representation. The per-field layout pays off only under the optimizer pipeline.

`SOA_SIZE_THRESHOLD = 64` is the length an array must provably exceed for admission.

---

## Auto-promotion: `Map<K, V>` → `shape` (static keys)

**Decision**: a `Map<String, V>` built from a literal and used only through its literal keys is stored as one slot per key in a fixed block, and each read is a constant offset. When every read names its key in the source, the slot is known when the program is compiled, so it needs no hashing at all. A map read with a key held in a variable keeps the `Map`. The slot is a constant offset with no hash, because the key's slot is known when the program is compiled.

**Which code qualifies** (`promoted_static_key_maps_of_function` in `ynz-typeck/src/static_key_map.rs`; codegen, the hint and the lint all read it; names resolve through scopes, so a `let` or a loop variable of the same name neither disqualifies nor hides the outer map):

- `let name: Map<String, V> = { `a`: x, `b`: y }`: a `let` (not `const`) whose literal has at least one entry, every key a distinct plain backtick string that is a legal shape field name (starts lowercase, letters and digits only, not a keyword, not a collection method name such as `count` or `get`), and `V` one of `Int`, `Float` or `Boolean` (a value that owns no heap; strings and shapes later, as for `Array` → `FixedArray`). A non-generic function.
- Reads only as `name[`key`].or(lit)` or `name.get(`key`).or(lit)`, where `key` is a key of the literal and `lit` is a literal of the value type. A shape field is a plain value, so the rewrite is `name.key`: the fallback goes too, and a fallback that could do something (a call) is not allowed.
- Writes only as the statement `name[`key`] = v` or `name.set(`key`, v)`, where `key` is a key of the literal. The rewrite is `name.key = v`.
- Every other use keeps the `Map`: a key in a variable, a key the literal lacks (a read gives `none`, a write grows the map), `has`, `count`, `for`, `keys`, `values`, passing, returning or reassigning the map, a read or write inside a `background` or `wait` expression. A function the compiler turns into a state machine (it suspends) is skipped as well.

The restriction is the design: a shape rewrite must exist for every use the compiler accepts, so that the lint's text and the editor's action can be applied to any promoted map and still build. A use no shape can express (`has`, `count`, a key in a variable) is a use the promotion declines, which costs nothing, because the `Map` is correct and the lint stays silent. A shape has no `has` or `count`, so a promotion that accepted them would have no text to suggest, which Auto-Promotion bans.

**What codegen emits instead** (`emit/static_key_map.rs`, in functions that are not state machines): at the `let`, each entry value is lowered in literal order and stored in its own entry-block slot (`Int`, `Float` or `Boolean`); no `ynz_map_new`, no `ynz_map_set_str` and no key string is built. A read `name[`a`].or(lit)` is a load of the slot; a write is a store. `Cg::plain_release_of`, the one place that decides which release-plan entries a scope exit releases, declines the promoted name, so no `ynz_map_release` is emitted. The program prints and fails exactly as before, because the promoted map is never iterated (a `Map` iterates in insertion order) and every read of a held key returned the stored value.

**Teaching surface** (Auto-Promotion checklist):
- A stricter or faster form the compiler can prove fits: yes.
- Surfaces: codegen promotion, muted Replacement hint `map_to_shape_promotion` on the `Map` keyword of the annotation, and the Tier 3 lint `prefer-shape-when-static-keys`. A shape is typeable, so the hint applies (Auto-Promotion: the typeable criterion is the same for `Array` → `FixedArray` and `let` → `const`). The lint and the hint read `promoted_static_key_maps_of_function`, so they cannot fire where the compiler did not promote, and both skip the functions the compiler turns into state machines.
- One list of edits (`static_key_map_rewrite.rs`): the `shape` declaration above the function and above its `///` doc comment, the annotation, each key of the literal, every read and write. The lint's WHAT INSTEAD is written from it with the user's own names (the shape is the binding's name in PascalCase, with a number added when the file already uses that word), and the LSP code action *Write a shape instead of a Map* applies it as one `WorkspaceEdit` (`PromotionHint.rewrite_edits`). A test applies the edits to the source and builds it.
- WHY: a shape field sits at a fixed place in memory, so reading it is one step, while a map looks the key up each time; your keys never change, so the shape gives the same answers faster. The lint's WHAT and WHY are the hover's, word for word (a test compares them).
- The teaching error when the proof fails: none. The `Map` is correct and keeps its lookup; the lint stays silent.
- Overrides: force the shape on a map the proof rejects: omitted, a map used with a variable key cannot be a shape, and writing a `shape` is how the user opts for it. Force the `Map` on a promoted one: omitted, writing a `shape` is how the user opts for the same speed explicitly, and no observable difference exists.

**Compile-time cost**: one walk over each function body, O(statements + expressions), no query and no whole-program work.

**Tests the build carries**: typeck (`prefer_shape_when_static_keys.rs`): the lint and the hint fire on exactly the same lets, each disqualifying use keeps the `Map` and fires nothing, the edits applied to the source build and leave the lint silent; driver (`v04_prefer_shape_when_static_keys.rs`): a promoted map emits no `ynz_map_new`, prints the hand-computed values at both optimization levels, frees every allocation and is clean under AddressSanitizer, and the shape the lint suggests prints the same values; LSP (`map_to_shape_rewrite.rs`): the action applies every edit and a map with a variable key gets none.

---

## String Methods: `.byteAt()`, `.graphemeAt()`

Default indexing on strings (`.get(n)` / `s[n]`) is by **Unicode code point**. Two escape valves exist for explicit access modes:

- `.byteAt(n)` — `Int` — n-th UTF-8 byte. For parsers and protocol handling.
- `.graphemeAt(n)` — `String` — n-th grapheme cluster (what a human sees as "one character"). For text rendering and cursor positioning.

All three position reads (`.get(n)`, `.byteAt(n)`, `.graphemeAt(n)`) give the value itself and stop the task when the string has no such position, with `string read out of range (index, length)`; the length counts in the unit of the read (code points, bytes, graphemes). Only the search `.indexOf()` and the parses (`.toInt()`, `.toFloat()`, `.toNumber()`) keep a `Maybe`, because finding nothing is an ordinary answer. `.or()`, `.exists()` and `.value` on a position read are refused with a teaching error, as on a list read.

**Out-of-bounds on a string read:** codegen calls `ynz_string_read_character`, `ynz_string_read_grapheme` or `ynz_string_read_byte` with the string, the position, the receiver's name when it is a plain variable (never the text, which may be `sensitive`) and the source position. Each runs the same scan the old `Maybe` read ran; only on a miss does it count the string and call `task_failure::raise`, so the in-range path pays no compare in generated code and no envelope. A `get` or `graphemeAt` result is a fresh one-character string (typeck's `FRESH_STRING_METHODS`), so a binding takes it and a statement that binds nothing releases it. `s[n]` lowers through the same function as `.get(n)`. The `out-of-bounds-literal` lint covers a string whose length the compiler knows: a string literal, or a local `const` bound to one, read with a literal index.

Companion length methods:
- `.count()` — code point count
- `.byteCount()` — UTF-8 byte count
- `.graphemeCount()` — grapheme cluster count

**Default is code points**: they match the "characters" of typical text, bytes give a partial code unit on multi-byte UTF-8 (`"café".get(3)`), and graphemes are correct but too expensive to be the default.

**There is no `char` type**: a one-character `String` covers every use, and a `char` would force a choice (code point, grapheme or byte) that is wrong for some use case.

## `FixedArray<T, N>` in function signatures

- **Cost rule (Golden Rule 6).** A length is a compile-time constant, never a runtime field and never a pointer-and-length pair: `FixedArray<T, N>` costs what Rust's `[T; N]` costs. The emitted machine code for a function returning or reading a `FixedArray<Int, 4>` is the same instructions as the Rust program, with no allocation. A `FixedArray<Shape>` list still keeps one heap cell per item (the existing item representation, unchanged by this work), which Rust's inline `[S; N]` does not.
- **Type.** `Type::BuiltinFixed.size` is a `FixedLength`: `Known(n)`, `Unknown` (the result of `filter`/`unique`/`limit`/`freeze`, `append`/`prepend`/`concat`), or `OfParam` (the length of an unsized `FixedArray<T>` parameter: the body is checked once with the placeholder).
- **One reader of a written `FixedArray<…>`**: `crates/ynz-typeck/src/fixed_length.rs` (`read_fixed_arguments`). The checker's side (diagnostics, call binding, return-length work) is `check/fixed_lengths.rs`. A length may be written only as the whole type of a parameter, a return value or a shape field (inline shapes included, `check_shape_field_type`); elsewhere, and on any other generic, it is refused (`FixedLengthNotAllowedHere`). A field written without a length is refused (`FixedFieldLengthMissing`).
- **Return by value.** A `FixedArray` of known length comes back as `[N x i64]` (plain functions: `abi_return_type`; suspending functions: the cells ride the frame's `Return` region, copied out by the wrapper or the calling state machine). A function whose return type writes no length gets the length every `return` gives, worked out by re-running the body check until no function's length changes (`check`); disagreeing or unknown lengths are refused (`FixedReturnLengthsDiffer`, `FixedReturnLengthUnknown`).
- **`FixedArray<T, N> errors` return by value.** The result is the two-field value `{ i64 err, [N x i64] }` (`[N x i128]` for a decimal128 item), the same `EcSlot` dispatch every `errors` return uses (`Cg::callee_ec_slot`, `Cg::current_ec_slot`, `ec_slot_result_to_standard`, `ec_slot_region_to_standard`), so a sync, an imported and a suspending callee give the caller the same shape. A suspending callee writes the cells into its frame's `Return` region and the return slot carries the region's address; the caller copies the cells out before the frame dies. A task's handle cell is read through `fixed_list_result`, which peels the `errors` to the `FixedArray` it carries; `handle_fixed_release_fn` frees the items of a received or dropped result from that peeled type, and drops the error object of a failed completion instead of reading its error word as a cell. A length written on the whole `errors` return (`-> FixedArray<Int, 3> errors`) is accepted (`ErrorCapable` arm of `check.rs`, pinned by `fixed_length_signatures.rs`).
- **Per-length versions.** An unsized `FixedArray<T>` parameter makes the function compile once per length its callers pass (symbol `name<3>`). `fixed_length::close_instances` is the ONLY place the set of versions is worked out (`TypedModule::fixed_instances`); codegen declares, lowers and calls exactly those versions and works out no length itself (`Cg::fixed_version_symbol`, `Cg::resolve_fixed_length`). A function that suspends or may be promoted to a task host is compiled once (`why_built_once`, the one predicate), so it has no versions. An unsized `FixedArray<T>` parameter on it is refused (`FixedLengthMissingInTaskFunction`) only when its body asks for the length (`fixed_length_use::LengthUses::needs_length`: any use but handing the list to a callee that does not need it, or owning it with heap items to release); a function that only receives the list works, because a spawn's copy is sized and released from the argument's type at the call site (`release_glue_free_kind`).
- **Exports** must write the length of every `FixedArray` they take or return (`FixedLengthMissingInExport`): an importer sees only the signature. For an `errors` return the length is written on the whole return type (`-> FixedArray<Int, 3> errors`).
- **Shape fields.** A `FixedArray<T, N>` field is stored by value: an `[N x i64]` member (`[N x i128]` for a decimal128 item) of the shape's struct (`shape_types.rs`), so the length is in the type and nothing is stored beside the cells. Reading the field yields the address of its first cell; a store copies the cells and a `FixedArray<String>`/`FixedArray<Shape>` field gets an item of its own per cell unless the source is moved; the shape's release walks the cells in place; every deep copy (`deepen_shape_fields`) copies each cell's item. A `let` of a field read is judged like an array or shape read (`non_owned_reads`): a view when nothing writes it, else a copy in an entry-block slot.
- **Background tasks.** A plain `FixedArray<T, N>` result rides the moved cell a union result rides (`HANDLE_RET_KIND_UNION`, `handle_cell_bytes`): `receive()` moves the cells, and the items they point at, into a block of the receiving frame and frees the result cell; an unreceived result releases its items and the cell.
- **Refused.** `filter`, `unique`, `limit`, `append`, `prepend` and `concat` build lists of runtime length; the type checker refuses them (not built), so no built program has an `Unknown`-length list except through a function whose own length cannot be worked out (`FixedReturnLengthUnknown`).
