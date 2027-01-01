---
name: "IMP-collections"
description: "Design rationale for Yinz's collection types (Fixed<T> vs Array<T>, Map<K,V>), the no-method-chaining rule, collection method naming conventions, by-value inline array element storage, and the auto-SoA layout transform (both v0.3-M5)."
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

The collection types are written `Array<T>`, `Fixed<T>`, `Map<K, V>` and `Channel<T>`. Every type name starts with a capital letter, built-ins included, so a reader tells a type from a function or variable by its first letter (Golden Rule 10). `.map(...)` and `range(a, b)` stay lowercase: they are a method and a function, not types.

`Channel<T>` also works in call position, like a shape literal: `Channel<Int>(8)` creates a channel with room for 8 values. Old lowercase spellings (`array<T>`, `fixed<T>`, `map<K, V>`, `channel<T>`) are a compile error with a quick-fix, with no alias (IMP-versioning). A user shape named `Array`, `Fixed`, `Map` or `Channel` is refused as a reserved built-in type name.

---

## `Fixed<T>` and `Array<T>`

`Fixed<T>` = stack-allocated, size-locked at creation. `Array<T>` = heap-allocated, growable.

**Why**: Golden Rule 7 — the fast default should be the default path. Developers who don't think about performance automatically write fast code. `Fixed<T>` requires no annotation — it's what you get when you declare a collection with known content. `Array<T>` is the explicit opt-in for when you need growth.

There is no `collection<T>` type: "collections" is an English umbrella term for `Fixed<T>`, `Array<T>` and `Map<K,V>`, not a type.

**No spread operator**: the compiler handles optimization internally.

---

## No Method Chaining

Each operation gets its own line with a named variable.

**Why**: Golden Rule 9. Named intermediate results are documentation — the variable name says what that step produces. Every step is debuggable — you can inspect any intermediate value.

**Operation fusion — designed, not built.** The design: when each intermediate result is used only by the next step, the compiler merges a run such as `filter` → `sort` → `limit` → `map` into one loop with no temporary lists, so the readable form costs nothing (Golden Rule 6). No fusion pass exists today, and the steps themselves (`filter`, `map`, `limit`, `sort`) are not lowered (see "Build status" below), so a run of steps does not compile yet.

---

## Collection Method Naming

Several method names chosen for plain-English readability over functional programming convention:
- `.filter(fn)` over `.where(fn)` — more standard, clearer to non-FP developers
- `.limit(n)` over `.take(n)` — "limit to N results" reads like English; `.take` is FP jargon
- `.prepend(item)` added — mirrors `.append()`, non-mutating, works on both `Fixed` and `Array`
- `.get(index)` over `items[n]` — on a list it returns the item itself and stops the task when the position holds no item; brackets are sugar for `.get()`
- `.last()` added — mirrors `.first()`, returns the item itself like `.first()`

Plain English names are the rule (Golden Rule 5): `.limit`, `.filter`, `.prepend` are instructions anyone can guess.

**Build status**: `map`, `filter`, `limit`, `append`, `sort`, `unique` and the other methods in the "Designed, not built" column below are designed, not built. The type checker refuses a call to one with a "not built yet" error that says what to write instead (decided: refuse at the type checker, build the lowerings as later roadmap work). Everything in this doc about those methods is a design, not shipped behavior.

### Method surface: built and designed

The lowering functions `lower_array_method`, `lower_fixed_method` and `lower_map_method` (`crates/ynz-codegen/src/emit.rs`) handle only the methods in the "Built" column. Every other `Array`, `Fixed` and `Map` method the registry lists is marked `built = false` in `registry/features.toml`, and the type checker refuses a call to it (`crates/ynz-typeck/src/unbuilt_collection_methods.rs`). The registry flag is the one source: the refusal reads it, and the parity test `crates/ynz-codegen/tests/collection_method_parity.rs` builds a probe for every method and fails when one is neither lowered nor flagged. Building a lowering means deleting `built = false`, `not_built_instead` and `not_built_example` from its entry. `SANCTIONED_GAPS` in that test is empty: a method that is neither lowered nor flagged fails it.

| Type | Built (`ynz build` compiles) | Designed, not built |
|---|---|---|
| `Array<T>` | `count`, `add`, `get`, `first`, `last`, `set`, `contains`, `remove`, `copy`, `freeze` | `removeFirst`, `removeLast`, `clear`, `sort`, `sortFast`, `sortStrict`, `filter`, `unique`, `limit`, `map`, `concat`, `append`, `prepend`, `find` (refused) |
| `Fixed<T>` | `count`, `get`, `first`, `last`, `set`, `copy`, `freeze` | `contains`, `concat`, `append`, `prepend`, `filter`, `sort`, `sortFast`, `sortStrict`, `unique`, `limit`, `find` (refused); `map` (not in the registry, so a call is an unknown method) |
| `Map<K, V>` | `count`, `has`, `get`, `set`, `remove`, `keys`, `values` (`has` is renamed `contains`, designed, not built) | `clear`, `find`, `entries` (refused); `update`, `filter`, `sort` (not in the registry, so a call is an unknown method) |

Array methods that change the array (so only `Array<T>` has them):

- `remove(index)` (built): removes the element at `index` and returns it as a plain `T` (not a `Maybe<T>`); the caller owns it, the array releases nothing, and the later elements move up one place. An index outside `0..count` stops the task with the teaching failure `ynz_panic_array_remove_out_of_range` (Chief's ruling, option B), raised through the same task-isolated path as an out-of-range write and a list read (`raise_unless_array_position_exists`, file:line:col of the call).
- `removeFirst()` and `removeLast()` (designed, not built): remove and return the first or last element as a plain `T`, and stop the task on an empty array (Chief's ruling, option B, the same as `first()` and `last()`). The registry types them as returning `Nothing`; the registry entry has to change when these are built.

Designed methods that return a new collection and leave the original untouched, on both `Array<T>` and `Fixed<T>` (a `Fixed<T>` is size-locked, so only methods that build a new collection apply to it):

- `concat(other)`: the two collections joined.
- `append(item)` and `prepend(item)`: a new collection with `item` at the end or the front.
- `unique()`, `limit(n)`, `filter(fn)`, `map(fn)`, `sort(fn, order)`: as named above.

Designed map methods:

- `keys()` (built) returns an `Array<K>` and `values()` (built) returns an `Array<V>`, both in the order the entries were added. Each item is a copy of its own (a string, array, map, shape or `maybe` is deep-copied, the way `Map.copy()` copies a value), so the array shares nothing with the map and changing the map afterwards leaves the array as it was. The result is a fresh array (`builtin_method_returns_fresh`, and `temporaries::is_fresh_builtin_result` for a call whose result nothing binds): a binding owns it, an unbound result is released at statement end. Lowering: `lower_map_keys_or_values` reads each entry with `map_iter_get_into`, copies the cell with `copy_what_a_map_cell_owns` (the one cell copy `Map.copy()` also uses) and pushes it. Time O(n) plus the copies, memory O(n).
- `entries()` (designed, not built) is `Iterable<MapEntry<K, V>>`, the same signature as in `IMP-iterables.md`, not an array. An eager `Array<MapEntry>` would copy every entry up front, and a `MapEntry` must not outlive the `for` loop over its map. The type checker refuses a call with the registry's teaching error, which points to `for (entry in scores)`; building it waits for `Iterable`.
- `remove(key)` (built): deletes one key and returns its value as `Maybe<V>`; a key that is absent returns nothing and changes nothing. The caller owns the returned value, and the map releases the key it stored. The remaining entries keep their insertion order (`for` walks that order).

Removal storage (`ynz-runtime`): the key leaves the insertion-order buffer (a shift of the later keys, O(count)); its slot becomes empty when the next slot is empty and deleted otherwise. Deleted slots are counted in the map header (`deleted_slots`; map header 80 bytes, array header 32) and growth fires on live plus deleted slots at the 75% load, so insert/remove churn rebuilds the table instead of leaving it with no empty slot.

Removal from the collection a `for` loop walks is a compile error (`WalkedCollectionRemovedFromInLoop`, `Checker::check_walked_collection_not_removed_from`). The loop reads the collection's count once before its first pass (`FOR_COUNT_SLOT_PREFIX` in a suspending loop), so a removal would skip the next item and then read places past the shortened end. A map's refusal has its own text (`WalkedCollectionRemovedFromInLoopMap`): a map has no numbered places, so it speaks of the order the entries were added in. Decided: compile time, no runtime check or header counter: `git log --grep=WalkedCollectionRemovedFromInLoop`. One predicate decides (`walked_place::removal_shortens_walked_collection`: the removed place is the walked place or a prefix of it, since removing from a prefix can free the walked list). Two sources feed it:
- a `.remove` written in the body whose receiver is typed as an array or map;
- a call to a function that removes from the argument it receives, through any depth of calls, plain or generic: `walked_place::analyze_param_places` with `ParamEffect::Removes`, a fixpoint over the module's call graph like the assignment summary, stored as `FunctionSig::removed_param_places` and `GenericFnSig::removed_param_places` and exported with the signature. `Checker::callee_effects_on_parameters` looks in `sig_table.fns` and then `generic_fn_table.fns` and matches a method-form receiver against a generic first parameter with `generics::parameter_type_accepts`; `WalkedListWrittenInLoop` reads the same lookup, so a generic function that assigns the walked list is refused too.

The summary reads bodies syntactically, so `remove(items, position)` or `items.remove(position)` on a parameter place counts whatever the receiver's type; a user function named `remove` is summarised as well, and a coincidence between the two can only refuse more, never miss. Compile cost: a second fixpoint of the same shape as the assignment summary, O(rounds x functions x body size) once per module in `check_query`, plus one walk of each `for` body over an array or map. A call through a `dynamic` contract is resolved by function name like any call. A function that adds to the walked collection is not refused: the loop walks the count it started with.

Ownership: `Array.remove` joins `string_ownership::is_user_call` and `Map.remove` joins `builtin_method_returns_fresh` and `builtin_method_returns_fresh_maybe`, so a binding takes the item, an unbound result is released at statement end, and the item is released exactly once (`v03_m9_collection_remove.rs`).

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

Works on: `Array<T>`, `Fixed<T>`, `Map<K,V>`, `String` (read only — strings are immutable).

Does NOT work on: shape values. Shapes use dot access for fields, and functions are called with dot sugar — brackets at a value position on a shape value are a compile error. This forces the visual distinction between "compile-time-known field name" (dot) and "runtime value lookup" (bracket).

**Bracket sugar:**
- On a list (`Array<T>`, `Fixed<T>`) it returns the item itself, and a position the list does not hold stops the task (Chief's ruling, option B: a position past the end is a mistake, and a `Maybe` would put an `if` on every read). On a `String` it behaves the same way and returns the character itself (Chief's ruling on #4710: strings act exactly like lists, for the same reasons: what a newcomer would guess, and no envelope to build). On a `Map<K, V>` it still returns a `Maybe`, because a missing key is an ordinary answer.
- `list.get(i)` and `list[i]` are one capability: both go through `lower_list_read` in codegen, with the same check and the same failure (decided: one API per capability, brackets as sugar, as for `.set()` and `Map.get`).
- It does not conflict with type parameters: `Array<Player>` is a type (in a type annotation), `players[0]` is a value (in an expression).

Brackets work on all four collection types for read, and on Map/Array/Fixed for write. `map["key"]` is allowed.

**Map keys use brackets, never dot.** Maps have methods (`.count()`, `.get()`, `.set()`, `.keys()`, `.values()`, `.filter()`, etc.), so a key named `count` accessed by dot would collide with `.count()`. Map keys are runtime data and method names are compile-time built-ins; brackets keep them apart: `` m[`count`] `` is a key lookup, `m.count()` is a method call. Shapes use dot because the compiler checks their declared field names against the functions callable through dot sugar.

**Out-of-bounds on a list read:** `list[i]`, `.get(i)`, `.first()` and `.last()` check the position before they read. Codegen emits one unsigned compare of the position against the count (a negative position is a huge unsigned number, so one compare covers both) and a branch to a cold block that calls `ynz_panic_list_read_out_of_range(kind, index, count, file, line, col)`; `kind` says `get`, `first` or `last`, so `first()` of an empty list names `first()` and not position 0. The function shares `array_holds_text` and `task_failure::raise` with the write and remove failures, so the task-isolation rules are the same: outside a task the program flushes and aborts, inside any task, `background` included, only that task stops. A `Fixed` read with a constant position inside the list emits no check; a `for` loop reads without an index and emits no check. Cost against Rust's `v[i]` (measured on the emitted machine code, `pick(xs, i) -> xs[i]` for an `Array<Int>` and for a Rust `Vec<i64>`, both at `-O2` through `llc-18` and `rustc -O`): the same hot path in both, one load of the count, one unsigned compare, a branch to a cold block that calls the failure function, one load of the data pointer, one load of the element and the return. A `Maybe` read paid for the same compare plus an envelope (a flag and a payload stored per read). Compile cost: none beyond the existing passes, and no analysis runs only in release builds.

Auto-Promotion checklist (the compiler proves a cheaper form and uses it): a read at a constant position inside a `Fixed` emits no check; a `for` loop reads without an index and emits no check; in a counting loop (`while (position < items.count())`) LLVM drops the check at `-O2` because the loop bound proves it (pinned by `high_counting_loop_over_a_list_reads_with_no_check_once_optimized`), and `YNZ_NO_OPTIMIZE=1` keeps it. The compiler's own range analysis (`int_ranges.rs`) tracks `Int` intervals, not list counts, so it proves nothing about a read; that analysis is not built.

`--kernel`: the failure is one more call into the runtime's task-failure function, like division by zero and overflow, so it follows them when the no-runtime mode routes failures to the user's panic handler.

**Out-of-bounds on `.set()`:**

```ynz
let arr: Array<Number> = [1, 2, 3]
arr[10] = 99
// RUNTIME ERROR: array write out of range (index 10, count 3) at main.ynz:2:1
//   To add an item at the end, use .add(value). To replace an item, check the position first.
//   To grow with defaults: use .resize(newSize, defaultValue).
```

Writing past the end never grows the array (no sparse growth); out-of-bounds `.set()` is a runtime error. Codegen checks the position before every user-written `Array` write (`arr[i] = v` and `.set(i, v)`) and calls `ynz_panic_array_write_out_of_range`, which raises a task failure like the overflow and divide-by-zero panics (`crates/ynz-runtime/src/lib.rs`). `Fixed` writes (`fixed[i] = v` and `.set(i, v)`) take the same check against the compile-time length and the same failure path; a constant position inside the list gets no check. The check runs before the value is built, so a failed write leaves no half-built value to free. The runtime's own `ynz_array_set` and `ynz_array_blank_cell` still abort on a bad index; compiled code only reaches them with a position it has already checked or read from the same list.

---

## Methods Added: `.set()` on `Array<T>` and `Fixed<T>`

`.set()` exists on maps, arrays and fixed arrays, so the bracket-write sugar works the same everywhere; arrays and fixed arrays take `.set(index, value)`:

- `Array<T>.set(lend self, index: Int, value: T) -> Nothing` — replace at index. Runtime error if out of bounds.
- `Fixed<T>.set(lend self, index: Int, value: T) -> Nothing` — same. Index out of bounds is a compile error when the index is a literal AND the size is known; runtime error otherwise.

These replace existing elements only. Use `.add()` to append; `.insertAt(i, value)` (planned, may not be v0.1) to insert.

---

## Map `.update({...})`, `.filter()`, `.find()`

Three additions to the map API:
- `.update({...})` — bulk add/update from an object literal. Merges keys, adds new ones, updates existing ones.
- `.filter(fn)` — returns new map with only matching entries. Callback receives `entry` with `.key` and `.value`.
- `.find(fn)` — returns `Maybe` entry. Same callback shape.

`.update({...})` takes the same object-literal syntax used for type construction, and `.filter()` / `.find()` search a map without going through `.entries()` first.

---

## `Map<K,V>` Implementation — Swiss Tables, Four-Tier Hashing

Swiss Tables (open-addressing with SIMD metadata scan) are the implementation for `Map<K,V>`; there is no separate chaining and no linked list.

### Swiss Tables layout

- **Cache locality**: entries live in the bucket array directly, so a probe stays in one or two cache lines.
- **SIMD metadata scan**: a parallel byte array of "control bytes" (one per slot, holding empty/deleted/hash-fingerprint) is searched 16 at a time using a single SSE2/NEON instruction.
- **Memory overhead**: no per-entry linked-list infrastructure, about 16 bytes saved per entry.

### Four-tier hashing strategy

Different scenarios get different hashing. The compiler picks based on what it knows at compile time. Users don't pick — the IDE shows which tier was used as a muted hint.

| Scenario | Compiler emits | Lookup cost |
|---|---|---|
| `shape Player { name: String; health: Int }` (typed access — not a map at all) | Direct memory offset | 1 instruction |
| `Map<String, T>` literal with all-static keys: `{ "alice": 1, "bob": 2 }` | **Perfect hashing** (compile-time-generated) — zero collisions, zero probing | ~3 instructions |
| `Map<Int, T>` (any integer key type) | Identity hash or single multiplication — no hash function overhead | ~2 instructions |
| `Map<K, V>` runtime keys (general case — DEFAULT) | Swiss Tables + SipHash-2-4 (DoS-safe with random per-process key) | ~30-50 instructions |
| Trusted-keys variant (for non-adversarial workloads — surface syntax TBD at M4, candidate name `.fast`) | Swiss Tables + xxhash3 (fast non-cryptographic) | ~10-20 instructions |

### Default hash function: SipHash-2-4 (safe-by-default)

For the general case (runtime keys, no opt-in), the default is **SipHash-2-4** with a per-process random key, which is DoS-safe against attacker-controlled input. The compile-time tiers already remove the hash cost where DoS-safety does not matter (shape access, perfect hashing for static-key maps, identity hash for `Int` keys), so only `Map<String, V>` with runtime string keys pays it, and those keys usually come from external input (JSON, HTTP headers, query params, config files). Safe is the default so someone who has never programmed is protected from hash-collision attacks before learning they exist; the fast variant is the opt-in for developers who know their threat model.

### Fast opt-in: xxhash3 — for explicitly-trusted workloads

For perf-critical maps where the user can prove the keys are NOT attacker-controlled (in-memory caches, internal indexes, intermediate algorithm data structures, compiler-internal symbol tables), there's an explicit opt-in for the fast variant. Backed by xxhash3 — fast, well-distributed, not DoS-safe.

**Surface syntax is deliberately NOT locked here** — this section locks the BEHAVIOR (Swiss Tables + xxhash3) but the user-facing way to opt in is a language design decision for M4 implementation. Candidate name `.fast` (concise, describes intent), or keyword form like `trusted Map<K,V>`, or a construction flag — TBD when the broader question of variant-syntax for collections is decided. Yinz currently has no precedent for dot-on-type-name modifiers, so don't lock placeholder syntax that doesn't exist anywhere else in the language.

### IDE teaching surface

The IDE muted-hint protocol surfaces which tier each map uses, so devs SEE whether their map is the safe default or the fast opt-in — no silent perf characteristics.

When the compiler can prove the keys are NOT externally-controlled (e.g., the map is constructed and used entirely within a function whose inputs are themselves not externally-derived, OR all keys are compile-time literals → handled by perfect hashing instead), the IDE emits a Tier 3 suggestion: "this map's keys appear trusted. Consider the fast variant — saves ~3× on hash cost." The lint goes the SAFER direction by default; user opts in to fast when they're sure.

When the compiler picks perfect hashing or identity hash for a literal, the IDE shows a muted hint: `// perfect hash — zero collisions for these compile-time-known keys`.

Hashers are never user-selectable: the safe default, the fast opt-in and compiler-chosen perfect/identity hashing cover every case.

---

## `Map<K,V>` Iteration Order — Insertion Order

Iteration order is INSERTION ORDER, never random, so a test that passes locally gives the same order in CI.

**Cost**: one pointer per entry to track insertion order. Trivial overhead (~8 bytes per entry on 64-bit). Implementation: keep a parallel insertion-order index alongside the Swiss Table bucket array.

If a user genuinely doesn't care about iteration order and wants to skip the overhead, they can opt into an unordered variant (surface syntax TBD at M4 alongside the adversarial-variant syntax — same syntax-design problem). Random iteration is still NOT a default — even unordered, the iteration order is implementation-defined but deterministic per-build.

---

## `Set<T>` — Unique-Value Collection (DESIGN NOT YET BUILT)

> **Status**: not shipped. `Set<T>` is not a type the compiler accepts today, and no release is committed for it ([`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md) does not list it). The design below is the direction for a core collection **language feature**, sibling to `Map<K,V>` — not a stdlib module.
>
> **Ships as one feature, with all four surfaces together:** the `Set<T>` type, the `Array.unique()` method, the `Array<T>` → `Set<T>` auto-promotion (needs the whole-program analysis framework), and the `prefer-set-for-membership` lint with its muted hint (needs the Tier 3 linting). Landing the type alone would leave the teaching surfaces to be bolted on later. The registry entries it needs: `[[primitive_intrinsic]]` for the `Set<T>` methods and `unique`, a `[[lint_rule]]` for `prefer-set-for-membership`, and a `[[muted_hint_domain]]` for the array-to-set hint.

A `Set<T>` holds unique values of one type and answers "is value `X` present?" in O(1). It is `Map<K,V>` with keys only — same machinery, no values.

### A distinct type, not `Array` plus a rule

`Fixed`/`Array` find by **position** (`thing[5]` is O(1); "is `X` present?" is an O(n) scan). A `Set` finds by **value** ("is `X` present?" is O(1); there is no position). Its hash storage makes both uniqueness and membership O(1), where an `Array` would need an O(n) scan per insert.

### No `Fixed` set

Sets are inherently growable (hash-table backed, like `Array`/`Map`), so there is no stack-allocated size-locked set. `Set<T>` is the only form. (A compile-time-constant set of literals MAY get a perfect-hash codegen optimization — see map's four-tier hashing — but that's codegen, not a separate `Fixed`-set type.)

### Implementation — shares everything with `Map<K,V>`

A set IS a map with keys only, so it reuses map's locked decisions verbatim:
- **Swiss Tables** backing store (see `Map<K,V>` section above).
- **Four-tier hashing** (SipHash-2-4 safe default → xxhash3 trusted → perfect-hash compile-time-constant → identity for ints). Same auto-pick, same override story.
- **Insertion-order iteration** (same rationale as map — predictable, no "passes locally / fails in CI").

### Operations (ILLUSTRATIVE — proposed, exact names not settled)

- `set.has(value) -> Boolean` — O(1) membership (pure, no `errors`).
- `set.add(value)` — inserts; duplicate add is a no-op.
- `set.remove(value)` — removes if present.
- `set.size` — count (field access, no parens, per dot-postfix rule).
- Set algebra: `a.union(b)`, `a.intersection(b)`, `a.difference(b)`, `a.isSubsetOf(b)`.

### `Array.unique()` companion

The one-time "dedupe this list" case is not a set — it is the `Array` method `array.unique()`, which returns a new array with duplicates removed (insertion order preserved). **Designed but not built:** the registry lists it as `built = false`, so the type checker refuses a call to it with a "not built yet" error. Rule of thumb: `.unique()` for one-shot dedup; `Set<T>` when you keep the collection and repeatedly query membership.

### Open questions

- Set-algebra methods: return new sets vs mutate in place (lean: return new, immutable-by-default per stdlib philosophy).
- Set literal syntax — `{1, 2, 3}` collides with shape/map `{...}` literals; needs disambiguation (same family of problems as map literals).
- Whether the unordered opt-out variant (map's TBD-M4 syntax) applies to set too (it should — same overhead tradeoff).

### Auto-promotion

`Array<T>` → `Set<T>` when the array is used only for membership — see "Auto-promotion: `Array<T>` → `Set<T>`" below.

---

## `shape` Field Layout — Compiler Auto-Reorders for Optimal Packing

When the compiler emits the memory layout for a `shape` declaration, it auto-reorders fields for optimal packing (largest-alignment first, smallest last). User code is unaffected — `shape` access syntax (`player.health`) and field semantics stay identical. Only the in-memory byte layout changes.

```ynz
shape Event {
  flag: Boolean      // user wrote: 1 byte
  timestamp: Int  // user wrote: 8 bytes
  count: Boolean     // user wrote: 1 byte
}
// Compiler emits: timestamp (8) + flag (1) + count (1) + 6 bytes end-padding = 16 bytes
// (NOT what the user wrote in source order, which would have been 24 bytes with 14 bytes of padding)
```

Same shape, same semantics, ~33% less memory for this example. Multiply by N entries in an `Array<Event>` and the cache benefit compounds.

Reordering is the default (Golden Rule 7 and the auto-promotion corollary: fast by design for inexperienced developers).

**There is no keyword to pin a shape's field layout.** The layout constraint comes from the boundary, not from the shape:
1. **FFI to C** — handled by FFI bindings at the boundary. (FFI is v2+ per [`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md).)
2. **Wire protocols / file formats** — handled by compiler-generated specialized serializers per shape ([`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 6), which decide wire layout independently of internal layout.
3. **Memory-mapped hardware** — handled by `--kernel` mode infrastructure (see [`docs/internal/implementation/IMP-no-runtime-mode.md`](IMP-no-runtime-mode.md)).

**IDE teaching surface**: per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md), when the compiler reorders fields, the IDE shows a muted hint on the shape declaration:

```
shape Event {                     // muted: // reordered: timestamp, flag, count
  flag: Boolean                   //         saved 8 bytes per value
  timestamp: Int
  count: Boolean
}
```

Hover tooltip:
- **WHAT**: This `shape` is laid out as `timestamp (8) + flag (1) + count (1) + 6 bytes end-padding = 16 bytes` instead of source-order (which would be 24 bytes with 14 bytes of padding waste).
- **WHAT INSTEAD**: There's no source-level syntax to pin a different layout for pure Yinz code. If you need a specific layout for FFI (v2+), the FFI binding handles conversion at the boundary; if you need it for a wire format, the serializer codegen produces the correct wire bytes regardless of internal layout.
- **WHY**: Largest-alignment-first packing eliminates padding bytes between mismatched-alignment fields. The savings compound when the shape is stored in `Array<Shape>` collections — better cache utilization for hot field-access loops.

This pattern qualifies as auto-promotion (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)) — the codegen surface always applies; the muted hint applies because there IS a "what would my source-order layout have been" form the user could mentally reason about; no Tier 3 lint suggestion because there's no explicit-form rewrite that would help (the user's source order is already what they wrote — the compiler just rearranges internally).

---

## Sort — Compiler Auto-Picks Based on Element Type

The primary API is `.sort()`. The compiler picks stable or unstable codegen based on the element type — beginners never have to think about this.

| Element type | Compiler picks | Reasoning |
|---|---|---|
| `Array<Int>`, `Array<Float>`, `Array<Boolean>`, `Array<String>` | Unstable (fast in-place quicksort family) | Equal primitives/strings are interchangeable — there's no "original order" between two `5`s or two `"hello"`s to preserve. Pure speed and memory win. |
| `Array<Shape>` (any composite type) | Stable (TimSort or equivalent) | Equal-keyed shapes might have other fields the user wants preserved in order. Default to safe. |
| `Array<Array<T>>`, `Array<Map<K,V>>`, `Array<Entry<K,V>>` | Stable | Same — nested or composite types. |

This is the auto-promotion pattern (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)):
- **Codegen**: compiler picks per element type, always. No runtime cost to the decision.
- **Muted IDE hint**: shows what was picked, e.g., `// unstable sort (Int — equal values interchangeable)` or `// stable sort (Shape — equal keys preserve original order)`. Click does NOT have a typeable equivalent for the auto-pick itself, but the explicit override forms below ARE typeable.
- **Tier 3 lint suggestion**: not generally applicable — the auto-pick is right for ~99% of cases.

### Explicit overrides (rare, opt-in)

For the cases where the auto-pick is wrong, two explicit forms:

- **`.sortFast()`** — forces unstable regardless of element type. Use when the user knows equal items are interchangeable even though they're composite (e.g., `Array<Shape>` where the sort key is a UUID and there are no other relevant fields).
- **`.sortStrict()`** — forces stable regardless of element type. Use when the user knows they need stable behavior even on primitives (the canonical case: multi-step / radix sort, see "Gotcha" below).

Naming follows Golden Rule 5 (human-readable over jargon): `Fast` describes user intent, `Strict` describes the property. Neither uses the word "unstable" (jargon — sounds like "broken" to a non-programmer).

### Multi-step sort detection — compiler upgrades unstable to stable

The compiler also detects in-function multi-step sort patterns and upgrades the auto-pick from unstable to stable. Pattern: two-or-more `.sort()` calls on the same variable, in sequence, with no intervening modifications to the array.

```ynz
let nums: Array<Int> = [...]
nums.sort(n => n % 10)        // muted hint: // unstable sort (Int — equal values interchangeable)
nums.sort(n => n / 10)        // muted hint: // stable sort (multi-step pattern — preserving previous .sort() order)
                              // Compiler upgraded the auto-pick because nums was already sorted in this function.
```

This is single-function data-flow analysis — same machinery as `Array<T>` → `Fixed<T>` proof. Adds the smarts where they pay off and stays out of the way otherwise.

### Cross-function multi-step — explicit `.sortStrict()` needed

The compiler can't easily trace multi-step patterns across function boundaries. If you sort in one function and re-sort in another, the in-function detector won't catch it:

```ynz
function sortByLow(lend nums: Array<Int>) {
  nums.sort(n => n % 10)        // unstable — fine in isolation
}

function processData(lend nums: Array<Int>) {
  sortByLow(nums)
  nums.sort(n => n / 10)        // unstable — but caller intended this as step 2!
                                // Compiler can't know — cross-function intent isn't local
}
```

For cross-function multi-step, the user must reach for `.sortStrict()` explicitly on the second-and-later sorts. The IDE muted hint showing "unstable" is the visible warning when this matters; cross-function multi-step is rare enough that the explicit-opt-in cost is acceptable.

### Type-based auto-pick

The compiler picks stable or unstable from what the element type permits (table above): composite elements (shapes, arrays, maps) sort stably, because equal keys may differ in other fields. Primitives and strings sort unstably, because equal values are interchangeable.

### Performance characteristics

- **Stable (TimSort family) on nearly-sorted data**: O(n) — detects existing runs and merges them. 16M-element benchmark: 0.15s vs 2.21s for introsort = 14× faster.
- **Stable (TimSort family) on random data**: O(n log n) with ~20-30% overhead vs an in-place quicksort due to auxiliary memory and merge work.
- **Unstable (introsort / dual-pivot quicksort)**: O(n log n), in-place, no auxiliary allocation, fastest on random primitive data.

### Glossary — what "stable" actually means

If you're not sure: when two items compare equal, **stable** keeps their original relative order. **Unstable** makes no guarantee — equal items can end up in any order, and different runs can produce different results.

```ynz
let users = [
  { name: "Alice", age: 30 },
  { name: "Bob",   age: 25 },
  { name: "Carol", age: 30 },
]

users.sort(u => u.age)
// STABLE     (always):     [Bob, Alice, Carol]   — Alice before Carol because input order said so
// UNSTABLE   (possible):   [Bob, Alice, Carol]   — but could also be [Bob, Carol, Alice]; undefined
```

When stability matters in real code:

1. **Multi-step sorting**: sort by name first, then by age. Stable keeps people alphabetical WITHIN each age group; unstable scrambles them.
2. **UI rendering**: re-sorting a table by clicking a column header. Stable means equal-valued rows don't jump around — visually less jarring.
3. **Test reproducibility**: stable sort gives identical output every run on every machine.
4. **Audit trails**: sorting log entries by timestamp. Two events with the same timestamp must stay in the order they were logged.

When stability doesn't matter (so unstable wins on speed AND memory):
- Sorting primitives — equal numbers are interchangeable, no original order between two `5`s
- Sorting then reading only the first element (e.g., sort, then take element 0 to find the minimum)
- Any collection where equal items are truly fungible

The auto-promotion pattern (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)) applies: when the compiler can detect a sort target is a `Fixed<T>` of a primitive type AND the sorted result isn't passed to anything depending on stability, the IDE shows a Tier 3 lint suggestion `prefer-unstable-sort-for-numeric-collections` recommending `.sortUnstable()` for the perf win. No codegen auto-swap (semantics differ — different equal-keyed element ordering); user makes the call.

---

## Map Literals Pre-Size at Compile Time

When a `Map<K, V>` is constructed with a literal initializer where the entry count is known at compile time, the compiler emits codegen that pre-sizes the internal Swiss Table to fit the literal's entries with no-resize headroom. No runtime resize storm.

### Effect

Each resize copies all existing entries. Pre-sizing to the known count removes every resize, and it is pure compile-time work because the literal form has no capacity parameter to write by hand.

### Auto-promotion (codegen-only)

Per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md):
- **Codegen**: compiler counts entries in the literal initializer, allocates the Swiss Table at `ceil(N / load_factor)` buckets directly. Always applies when the count is statically knowable.
- **Muted IDE hint**: not applicable — there is no surface syntax for "pre-sized map" (no `Map<K, V>(capacity: N)` form exists in v0.1, and adding one would create a parallel API per [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 2). The user can't write the explicit form, so the muted-hint protocol doesn't fit.
- **Tier 3 lint suggestion**: `prefer-presized-map` fires when a map is constructed via `.set()` calls in a loop with a known iteration count (e.g., a literal range or array length) — suggests rebuilding as a literal initializer or noting that the loop pattern misses the pre-size optimization.

### Tradeoff

A pre-sized map for a 3-entry literal is slightly larger than the smallest possible bucket array (typically 16 buckets even for 3 entries). The "wasted" headroom is negligible for small maps and saves real resize work for medium-to-large literals.

---

## `Array<T>` Growth Factor — 1.5×

When `Array<T>` runs out of capacity, it grows by **1.5×**. Growth that is smaller (1.125× needs about 3× more reallocations, each copying every entry) wastes CPU; growth that is larger (2× makes each new block bigger than all freed blocks combined) keeps the allocator from reusing freed memory. 1.5× lets later allocations fit into space freed by earlier ones.

**`Fixed<T>` covers known-size**: if the user knows the final size, they should use `Fixed<T>` from the start (stack-allocated, size-locked, zero growth). The `Array<T>` growth factor only matters when the size is genuinely dynamic. There is no `array.withCapacity(n)` API — `Fixed<T>` IS the answer for "I know the size."

### Auto-promotion: `Array<T>` → `Fixed<T>` (codegen promotion, muted IDE hint and lint built)

The compiler promotes an `Array<T>` binding when it proves the binding is never grown and a `Fixed<T>` can take its place at every use. The built proof is the list below; the cases after it are designed, not built.

The proof (`ynz_typeck::array_promotion::promoted_array_lets`, the one producer the hint and the type checker both read) holds for a `let name: Array<T> = [a, b, c]` when:

- `T` is `Int`, `Float` or `Boolean`, and the value is a list literal with at least one item (the length is the stack block's size; an empty literal or a value built at run time keeps the heap `Array`).
- Every use of `name` in the function is one a `Fixed<T>` follows: `count`, `get`, `first`, `last`, `set`, `name[i]`, `name[i] = v`, or `for (x in name)`. Any other use keeps the heap `Array`: an argument (a `Fixed<T>` is not assignable to an `Array<T>` parameter, so promotion would break the call), a returned or stored value, a reassignment, and any call that grows the array (`.add()`, `.remove()`). A call to a function whose parameter is `lend` is one more argument, so it keeps the `Array` whether or not that function grows it.
- The function is not generic.

**Designed, not built — proof cases** (each keeps the heap `Array`; no design for them exists yet):

- Items that are `String` or a `shape`. The first build covers items that own no heap. A `Fixed` list of strings or shapes keeps one heap cell per item (see "`Fixed<T, N>` in function signatures"), so the stack form saves less, and that saving was not measured.
- Generic functions. The promotion is decided in the checker's non-generic body check; the generic body check does not apply it.
- A value whose length is known only at run time, such as `let rows: Array<Int> = makeRows()`. A stack block needs its length when the program is compiled.
- Passing a promoted array to a function or returning it. A `Fixed<T>` is not assignable to an `Array<T>` parameter or return type, so this use keeps the `Array`; making it promotable would need a design for the call boundary.

**Built — the Tier 3 lint** `prefer-fixed-when-immutable`: the third surface of the hybrid model, described under "The lint" below.

When the proof holds, THREE things happen:

1. **Codegen auto-promotion (silent perf win)**: the type checker types the binding as `Fixed<T, N>` (`Checker::promote_array_annotation`), so codegen emits the `Fixed<T>` form with no codegen-side special case — stack-allocated (`alloca [N x i64]`), no heap, no growth tracking. The user gets the perf benefit automatically without rewriting source. Cost: one AST walk per function, O(statements + expressions); no whole-program pass.

2. **Muted IDE hint (informational, always-on)**: `array_to_fixed_promotion_hints` returns, for each promoted binding, the label `// promoted to fixed — never grown` and the span of the written `Array` keyword. The editor (`replacement_marker`) draws a dotted underline on that `Array` and offers the rewrite action "Write 'Fixed' instead of 'Array'", which turns the source into `let nums: Fixed<Int> = [1, 2, 3]`; the label text is carried on the hint and is not drawn. The hover text is the `array_to_fixed_promotion` entry in `registry/features.toml`. The user sees that the compiler made a perf-positive decision, even if they don't act on it.

3. **Tier 3 lint (teaching nudge)**: `prefer-fixed-when-immutable`, a registry-path lint pass (`lint/passes/prefer_fixed_when_immutable.rs`, `[[lint_rule]]` in `registry/features.toml`). It walks each function through `FunctionDefNode::promoted_array_lets`, which calls the same `promoted_array_lets_of_function` the hint calls (the one place the generic-function exclusion lives). It cannot fire where the compiler did not promote, and no second analysis exists. It reports on the written `Array` keyword, once per promoted binding, and `ynz build` prints it as a `SUGGESTION:` line.

The three surfaces answer different questions:
- The **codegen** answers "what runs at runtime?" — invisible, auto-applied.
- The **hint** answers "what did the compiler decide?" — visible always, click to materialize.
- The **lint** answers "what should I write in source?" — actionable, recommends the rewrite so a later `.add()` becomes a compile error instead of a silent return to the heap.

One wording serves the hover and the lint. The lint's WHAT and WHY are the hover's WHAT and WHY word for word, and the WHAT INSTEAD shares its two sentences with the hover's: "Write `Fixed` instead of `Array` in the annotation" and "If you do need to add items later, keep `Array`." The lint adds the user's own rewritten annotation after the colon (`scores: Fixed<Int>`), which is the text a test applies to the source and builds. A parity test (`medium_prefer_fixed_says_the_same_words_as_the_hint_hover`) fails if the two registry entries drift.

Hover on the underlined `Array` (the registry text) and the lint's text:
- **WHAT**: The compiler stores this value as a fixed-size `Fixed<T>` instead of a growable `Array<T>`, because this function only reads it, counts it, writes its items in place or loops over it, and never grows it or hands it to anything that expects an `Array`.
- **WHAT INSTEAD** (hover): Write `Fixed` instead of `Array` in the annotation, for example `let nums: Fixed<Int> = [1, 2, 3]`, or use the "Write 'Fixed' instead of 'Array'" action on the underlined word. If you do need to add items later, keep `Array`.
- **WHAT INSTEAD** (lint): Write `Fixed` instead of `Array` in the annotation: `nums: Fixed<Int>`. If you do need to add items later, keep `Array`.
- **WHY**: A fixed-size list never has to grow, so it is cheaper to create and use than a growable `Array`, and writing `Fixed` tells readers its size will not change.

The compiler's own choices that the user cannot write out, such as auto-Arc and auto-`wait`, stay silent. Same three-surface model as `mutable-when-const-suffices` for `let → const` ([`docs/internal/implementation/IMP-linting.md`](IMP-linting.md)).

For auto-promotions where the explicit form has NO typeable syntax (e.g., auto-SoA, where there's no `soa Array<T>` keyword in v0.3), only the lint-suggestion surface applies — the muted-hint protocol requires click-to-make-explicit to produce real Yinz syntax. See ["Auto-SoA layout (v0.3-M5)"](#auto-soa-layout-v03-m5) below and [`.claude/rules/inference.md`](../../../.claude/rules/inference.md) "Two Surfaces for the Same Decision" section.

---

## Array element storage — by-value inline (v0.3-M5)

`Array<Shape>` elements are stored **by value, inline** in the array's heap buffer — variable slot
width = `sizeof(elem)`, exactly like `Array<Int>` stores i64 values inline. Shipped in v0.3-M5;
shape elements are not stored as pointers.

### Ownership

The array OWNS its element bytes: the heap buffer survives a `wait`, so the shapes do too, whether their field values are literals or computed at runtime (see [`IMP-concurrency.md`](IMP-concurrency.md) for the `ArrayShapeRuntimeFieldWithWait` guard that this representation lifted).

### One allocation per buffer (D2)

The whole array is a single contiguous allocation of `cap × elem_size` bytes. The SoA layout
variant (next section) is the SAME single allocation, segmented per field, with segment offsets
computed at compile time from `cap ×` per-field sizes — a layout variant of one representation,
never a second substrate (the twin-substrate drift class is eliminated by construction).

Elements are never separate heap cells or LLVM module globals.

### Element-blind drop, parity-gated (D6)

`ynz_array_drop` is element-blind: it frees the buffer and does not walk elements. It stays that way until the ownership model's drop story guarantees freeing of heap-owned fields. The alloc=free parity check (`YNZ_ALLOC_COUNTER_OUTPUT`) gates this.

### `contains` on `Array<Shape>` = field-wise value equality (D12)

By-value storage has no pointer identity, so `contains` compares by value:
`roster.contains(pirate)` reads as content membership (GR4) and matches every primitive cell's
behavior. Implemented as per-field GEP compares (`shape_value_eq`,
`crates/ynz-codegen/src/emit.rs`), never as pointer identity or a whole-element memcmp.

**String fields compare by content** (`shape_value_eq`; `Array<String>.contains` does the same):
copy-on-store gives a stored string no stable identity, so an identity compare of a stored copy
with the text it was copied from is always false (`IMP-strings.md` "String Ownership and
Release"). This follows D12's value-semantics direction. **Nested shape and collection fields
still compare by identity**; deep value equality for those is a future extension.

### Field-assign = copy-on-persist snapshot semantics (D13)

Storing a shape (or `Maybe`) value into ANY persist surface — a shape field, a map value, an array
element, a `background` spawn descriptor — **snapshots the value's bytes at the assignment**
(counted heap cell / runtime memcpy). The pre-M5 pointer representation ALIASED: a later mutation
of the source stayed visible through the stored reference. By-value storage has no stable pointer
to alias, so the snapshot is forced — and it is consistent with D12's value-semantics direction
(shapes are data, not identities).

**Teaching note (the most surprising divergence for readers who know TypeScript or JavaScript):** TypeScript/JS
developers expect aliasing here — in TS, objects are references, so push-then-mutate changes what
the array sees. In Yinz a store hands the source over (`IMP-ownership.md`, "Stores are sinks";
`git log --grep="hands it over"`), so the source name cannot be read or mutated after the store.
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

### FFI suppression check — documented vacuous check (D7)

The "no FFI export" admission criterion is **vacuously true today** — FFI is v2+. The check stays
a named line in the admission criteria. Same posture as the serialization note below.

### Benchmark force-mode is harness-only (D8)

`YNZ_SOA_FORCE` is an internal, test-only env var, `soa_force_env` (`crates/ynz-typeck/src/queries.rs:715-721`), read once at `crates/ynz-typeck/src/queries.rs:843`, used
by the calibration harness for A/B layout forcing. It is **never user-facing syntax** — the locked
design has no source-level opt-in/opt-out for layout in v0.3.

### Serialization forward-compatibility (E10)

Layout metadata is exposed as a real, tested struct — `LayoutDecision`
(`crates/ynz-typeck/src/soa.rs`), consumed by the Tier 3 lint hover, so it exists as exercised
code, not prose. v0.8's compile-time serializer codegen (per
[`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 6) reconstructs
unified values from either layout by reading it: per-field segment offsets are computable from
`cap ×` field sizes. **No roundtrip test exists until v0.8** — it is vacuous until a serializer
exists.

---

## Auto-SoA layout (v0.3-M5)

When admission criteria hold, the compiler stores a qualifying `Array<Shape>` in Struct-of-Arrays
(SoA) layout — per-field segments instead of whole-element slots — inside the SAME single
allocation as the by-value representation above (D2). Zero syntax change; byte-identical program
output in both scheduling modes. Shipped in v0.3-M5, riding the by-value substrate.
*(Terminology: "Struct-of-Arrays"/"SoA" is the engineering term of art and is fine
in this internal doc; ALL user-facing text says "stored as separate per-field arrays" — see D9
below.)*

### Admission criteria (D3, D4, D5)

An array is SoA-admitted only when ALL hold; any failure declines safely to the AoS baseline:

1. **Compile-time-provable length > `SOA_SIZE_THRESHOLD` (64) and NO growth ops** (`.add()`/push
   anywhere on the binding declines) — D3. Growth under segmented layout forces a per-segment
   re-layout on every realloc: real cost, zero proven demand. The provable-length rule keeps the
   "length > threshold at the analysis-time proof point" criterion honest instead of guessing
   runtime sizes. Runtime-length and grown-array admission are not built (runtime-length would
   need PGO or adaptive layout).
2. **Escape-decline** — an array passed as an argument, returned, stored into another value, or
   crossing a module boundary is DECLINED (the analysis cannot see all accesses; a
   partial-visibility layout decision is the silent-wrong class) — D4. The shape-level `lend self`
   method filter is retained as defense-in-depth on top; it becomes load-bearing when
   cross-function propagation lands. Cross-function propagation is not built:
   interprocedural field-access summaries are their own analysis.
3. **≤ 2 fields in the UNION of fields accessed across ALL loops over the array** in the owning
   function; ≥ 3 declines — D5. There is no per-loop scoring: one array has one layout.
4. **No FFI export** — vacuously true today (D7, previous section).

### Element reads: the loop's own bound replaces the capacity check

Because an admitted array never grows, its header length always equals its capacity (D3). An element
read outside a loop (`pts[i]`) compares the index against the capacity and stops the task with the list
read failure when it is out of range. The element read of a `for (x in array)` loop, plain or suspending, skips that compare: the
loop already bounds its index by the header length, so the compare could never fail. Every other
gather, the scatter and `.copy()` keep their checks. (`soa_gather_loop_element_into` against
`soa_gather_into`, `crates/ynz-codegen/src/emit.rs`; locked by
`crates/ynz-driver/tests/v0_3_p4344_soa_loop_guard.rs`; measured on card #4344: `soa_physics_large`
about 1.9x faster.)

### One layout authority — padding wins (E3, D11)

Both layout transforms (M4 false-sharing padding and SoA) are resolved by ONE authoritative
source — the layout-decisions query producing `LayoutDecisions`
(`crates/ynz-typeck/src/soa.rs`) — consumed by every codegen path, never re-derived (per
[`.claude/rules/authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md);
the twin-derivation class shipped silent miscompiles four milestones running). When a shape is
simultaneously cross-thread-padded AND an SoA candidate, the authority resolves to
**padding-only** (D11): correctness under false sharing outranks cache-locality perf, and a
cross-thread array is outside SoA's provable-single-thread model anyway (D4 would independently
decline it). A byte-layout-asserting both-candidate fixture locks the precedence.

### Kernel mode: SoA is disabled under `--kernel` (D1)

Mirrors M4 padding's gate idiom (one predicate, same dual-mode testing story). Kernel mode has
zero real programs today; divergent kernel×layout states would multiply the fixture matrix for no
user.

### Teaching surface — Tier 3 lint only, no muted hint (D9)

Auto-SoA is the canonical "no typeable explicit form" auto-promotion
([`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)): **Tier 3 lint
YES, muted hint NO** — there is no `soa Array<T>` syntax for click-to-make-explicit to produce.
The lint rule is `array-using-soa-layout` (`registry/features.toml`), firing on the array
declaration. The *identifier* is a registry-internal convention (the "soa" acronym is
fine there); ALL user-facing hover text is jargon-free — "stored as separate per-field arrays",
never "struct"/"Struct-of-Arrays" — and is mechanically gated by
`no_banned_jargon_in_lint_rule_templates` in `crates/ynz-diagnostics/tests/jargon_audit.rs`, which
audits every `[[lint_rule]]` entry's template text. The hover's WHY cites both honest measurements
below, never a generic claim. The DAP debugger unified-view over SoA storage is deferred
(`[[deferred_tooling_feature]] dap-soa-unified-view` — zero DWARF substrate exists).

### Performance (E14)

`ynz build` runs an LLVM `default<O2>` pass pipeline by default (since v0.3-M7); `--no-optimize` / `YNZ_NO_OPTIMIZE` opt out. The correctness claim is unconditional: byte-identical dual-mode output at every measured point, on the one elem_size-aware representation.

The performance claim holds under `-O2`: SoA wins about 3.3x at N=4096 with 2 of 8 fields hot, near the 4x theoretical bandwidth edge. Without the optimizer pipeline the win is not detectable. Raw data: [`soa-threshold-raw-2026-07-04.md`](../../../crates/ynz-driver/benches/soa-threshold-raw-2026-07-04.md).

`SOA_SIZE_THRESHOLD = 64` is a conservative default, not a crossover-calibrated constant. Re-deriving it from `-O2` crossover data is open work.

Open perf and safety work on SoA:

- **Selective hot-field gather**: current codegen gathers ALL declared fields per element access, ignoring the analysis's already-computed hot-field set. A selective gather is a direct perf fix independent of the optimizer; it needs every full-element consumer re-audited.
- **Stale-runtime-archive ABI check**: the driver embeds `target/{profile}/libynz_runtime.a` with no ABI/version check, so a stale archive silently miscompiles by resolving old-signature symbols by name. Versioned symbols would fix it.

---

## Auto-promotion: `Array<T>` → `Set<T>` (membership-only usage; DESIGN NOT YET BUILT — needs `Set<T>`)

When the compiler proves an `Array<T>` is used ONLY for membership — `.contains()` / `.add()` / `.size`, with NO indexing and NO removal by position, NO reliance on element order, and NO reliance on duplicate storage — the array is doing a set's job at an array's O(n²) cost. Promoting it to `Set<T>` storage takes membership + uniqueness from O(n²) → O(n). Real perf win.

Surfaces (same hybrid model as `Array → Fixed`, with one key difference):
- **Codegen auto-promotion**: when the proof holds, emit `Set<T>` storage. Because the proof needs whole-program escape/usage analysis, it's gated to `--release` (like auto-SoA), not every dev build.
- **Tier 3 lint suggestion (primary surface)**: `prefer-set-for-membership` — recommends declaring `Set<T>` explicitly. This is the *main* surface here, because the real fix is "you reached for the wrong type."
- **Muted IDE hint**: `Set<T>` IS typeable, so the protocol applies — click-to-make-explicit rewrites the declaration to `Set<T>`.

**The proof is stricter than `Array → Fixed`**: a `Set` drops indexing, positional order and duplicate storage, so the compiler must prove none of those three is observed before it swaps. When it can't prove it, the lint still fires (teaching) but the codegen swap does not (safety).

### `Fixed<T>` is not blanket-promoted to `Set<T>`

The membership-only usage analysis also applies to `Fixed`, but the compiler does not promote `Fixed → Set` by default: `Fixed` is small, stack-allocated and cache-hot, and for the small N it is built for, a linear scan over a contiguous stack buffer beats a heap-allocated hash lookup. Auto-promotion only happens when the stricter form is unambiguously better, and this one depends on size.

What the compiler does instead for a membership-checked `Fixed`:
- **Compile-time-constant contents** (`Fixed<Int> = [1, 5, 10, 42]` used for `.contains()`) → a **perfect-hash or branchless comparison / jump table**, computed at compile time, **zero heap** — strictly better than a runtime `set`. (Ties into the perfect-hash tier of map's four-tier hashing.)
- **Genuinely large `Fixed` + heavy membership** → a `set` *could* win, but that's a size-threshold heuristic, not a clean promotion; flagged as a possible `--release` analysis, not a default.

So: `Array → Set` is a real promotion (arrays are heap and variable-size already, so set storage is a lateral-or-better move); `Fixed → Set` is declined in favor of zero-alloc membership strategies for small or constant fixeds.

---

## Auto-promotion: `Map<K, V>` → `shape` (static keys; card #4447)

**Decision**: a `Map<String, V>` built from a literal and used only through its literal keys is stored as one slot per key in a fixed block, and each read is a constant offset. This is the case the four-tier table above sends to perfect hashing ("`Map<String, T>` literal with all-static keys"): when every read names its key in the source, the perfect-hash index is itself a compile-time constant, so the slot needs no hashing at all. Perfect hashing stays designed for the case where a static-key map is read with a key held in a variable. Doc says A (perfect hash, ~3 instructions); this does B (a constant offset, no hash) for literal-key reads only, because the key's slot is known when the program is compiled.

**Which code qualifies** (`promoted_static_key_maps_of_function` in `ynz-typeck/src/static_key_map.rs`; codegen, the hint and the lint all read it; names resolve through scopes, so a shadowing `let` or a loop variable of the same name neither disqualifies nor hides the outer map):

- `let name: Map<String, V> = { `a`: x, `b`: y }`: a `let` (not `const`) whose literal has at least one entry, every key a distinct plain backtick string that is a legal shape field name (starts lowercase, letters and digits only, not a keyword, not a collection method name such as `count` or `get`), and `V` one of `Int`, `Float` or `Boolean` (a value that owns no heap; strings and shapes later, as for `Array` → `Fixed`). A non-generic function.
- Reads only as `name[`key`].or(lit)` or `name.get(`key`).or(lit)`, where `key` is a key of the literal and `lit` is a literal of the value type. A shape field is a plain value, so the rewrite is `name.key`: the fallback goes too, and a fallback that could do something (a call) is not allowed.
- Writes only as the statement `name[`key`] = v` or `name.set(`key`, v)`, where `key` is a key of the literal. The rewrite is `name.key = v`.
- Every other use keeps the `Map`: a key in a variable, a key the literal lacks (a read gives `none`, a write grows the map), `has`, `count`, `for`, `keys`, `values`, passing, returning or reassigning the map, a read or write inside a `background` or `wait` expression. A function the compiler turns into a state machine (it suspends) is skipped as well.

The restriction is the design: a shape rewrite must exist for every use the compiler accepts, so that the lint's text and the editor's action can be applied to any promoted map and still build. A use no shape can express (`has`, `count`, a key in a variable) is a use the promotion declines, which costs nothing, because the `Map` is correct and the lint stays silent. Designed before building (Stage 1) with `has` and `count` as constants; narrowed when the rewrite was designed, because a shape has no `has` or `count`, so a promotion that accepted them would have no text to suggest, which Auto-Promotion bans.

**What codegen emits instead** (`emit/static_key_map.rs`, in functions that are not state machines): at the `let`, each entry value is lowered in literal order and stored in its own entry-block slot (`Int`, `Float` or `Boolean`); no `ynz_map_new`, no `ynz_map_set_str` and no key string is built. A read `name[`a`].or(lit)` is a load of the slot; a write is a store. `Cg::plain_release_of`, the one place that decides which release-plan entries a scope exit releases, declines the promoted name, so no `ynz_map_release` is emitted. The program prints and fails exactly as before, because the promoted map is never iterated (a `Map` iterates in insertion order) and every read of a held key returned the stored value.

**Teaching surface** (Auto-Promotion checklist):
- A stricter or faster form the compiler can prove fits: yes.
- Surfaces: codegen promotion, muted Replacement hint `map_to_shape_promotion` on the `Map` keyword of the annotation, and the Tier 3 lint `prefer-shape-when-static-keys`. A shape is typeable, so the hint applies (Auto-Promotion: the typeable criterion is the same for `Array` → `Fixed` and `let` → `const`). The lint and the hint read `promoted_static_key_maps_of_function`, so they cannot fire where the compiler did not promote, and both skip the functions the compiler turns into state machines.
- One list of edits (`static_key_map_rewrite.rs`): the `shape` declaration above the function and above its `///` doc comment, the annotation, each key of the literal, every read and write. The lint's WHAT INSTEAD is written from it with the user's own names (the shape is the binding's name in PascalCase, with a number added when the file already uses that word), and the LSP code action *Write a shape instead of a Map* applies it as one `WorkspaceEdit` (`PromotionHint.rewrite_edits`). A test applies the edits to the source and builds it.
- WHY: a shape field sits at a fixed place in memory, so reading it is one step, while a map looks the key up each time; your keys never change, so the shape gives the same answers faster. The lint's WHAT and WHY are the hover's, word for word (a test compares them).
- The teaching error when the proof fails: none. The `Map` is correct and keeps its lookup; the lint stays silent.
- Overrides: force the shape on a map the proof rejects: omitted, a map used with a variable key cannot be a shape, and writing a `shape` is how the user opts for it. Force the `Map` on a promoted one: omitted, writing a `shape` is how the user opts for the same speed explicitly, and no observable difference exists.

**Compile-time cost**: one walk over each function body, O(statements + expressions), no query and no whole-program work.

**Measured against main** (release build, interleaved, card #4447): 100 million iterations of reads and writes through a literal-key `Map` took a median of 7.10 s on main (7 runs) and 0.222 s promoted, about 32 times faster. The same loop written by hand as a `shape` took 0.353 s on main (5 runs, interleaved with the promoted map at 0.370 s), so the promoted map runs as fast as the shape the lint suggests. The machine was under load, so the spread of single runs on main was wide (5.85 s to 10.13 s); the ratio is the claim, not the seconds.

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

## `Fixed<T, N>` in function signatures (v0.3-M9 C1h)

State in force; the history is in the commits (`git log --grep="Fixed<T, N>"`).

- **Cost rule (Golden Rule 6).** A length is a compile-time constant, never a runtime field and never a pointer-and-length pair: `Fixed<T, N>` costs what Rust's `[T; N]` costs. Measured on the emitted machine code (`build(a, b, c, d) -> Fixed<Int, 4>` and `third(xs) -> Int`): the same instructions as the Rust program (`mov` + four stores + `ret`; one `mov` + `ret`), no allocation. A `Fixed<Shape>` list still keeps one heap cell per item (the existing item representation, unchanged by this work), which Rust's inline `[S; N]` does not.
- **Type.** `Type::BuiltinFixed.size` is a `FixedLength`: `Known(n)`, `Unknown` (the result of `filter`/`unique`/`limit`/`freeze`, `append`/`prepend`/`concat`), or `OfParam` (the length of an unsized `Fixed<T>` parameter: the body is checked once with the placeholder).
- **One reader of a written `Fixed<…>`**: `crates/ynz-typeck/src/fixed_length.rs` (`read_fixed_arguments`). The checker's side (diagnostics, call binding, return-length work) is `check/fixed_lengths.rs`. A length may be written only as the whole type of a parameter, a return value or a shape field (inline shapes included, `check_shape_field_type`); elsewhere, and on any other generic, it is refused (`FixedLengthNotAllowedHere`). A field written without a length is refused (`FixedFieldLengthMissing`).
- **Return by value.** A `Fixed` of known length comes back as `[N x i64]` (plain functions: `abi_return_type`; suspending functions: the cells ride the frame's `Return` region, copied out by the wrapper or the calling state machine). A function whose return type writes no length gets the length every `return` gives, worked out by re-running the body check until no function's length changes (`check`); disagreeing or unknown lengths are refused (`FixedReturnLengthsDiffer`, `FixedReturnLengthUnknown`).
- **`Fixed<T, N> errors` return by value.** The result is the two-field value `{ i64 err, [N x i64] }` (`[N x i128]` for a decimal128 item), the same `EcSlot` dispatch every `errors` return uses (`Cg::callee_ec_slot`, `Cg::current_ec_slot`, `ec_slot_result_to_standard`, `ec_slot_region_to_standard`), so a sync, an imported and a suspending callee give the caller the same shape. A suspending callee writes the cells into its frame's `Return` region and the return slot carries the region's address; the caller copies the cells out before the frame dies. A task's handle cell is read through `fixed_list_result`, which peels the `errors` to the `Fixed` it carries; `handle_fixed_release_fn` frees the items of a received or dropped result from that peeled type, and drops the error object of a failed completion instead of reading its error word as a cell. A length written on the whole `errors` return (`-> Fixed<Int, 3> errors`) is accepted (`ErrorCapable` arm of `check.rs`, pinned by `fixed_length_signatures.rs`).
- **Per-length versions.** An unsized `Fixed<T>` parameter makes the function compile once per length its callers pass (symbol `name<3>`). `fixed_length::close_instances` is the ONLY place the set of versions is worked out (`TypedModule::fixed_instances`); codegen declares, lowers and calls exactly those versions and works out no length itself (`Cg::fixed_version_symbol`, `Cg::resolve_fixed_length`). A function that suspends or may be promoted to a task host is compiled once (`why_built_once`, the one predicate), so it has no versions. An unsized `Fixed<T>` parameter on it is refused (`FixedLengthMissingInTaskFunction`) only when its body asks for the length (`fixed_length_use::LengthUses::needs_length`: any use but handing the list to a callee that does not need it, or owning it with heap items to release); a function that only receives the list works, because a spawn's copy is sized and released from the argument's type at the call site (`release_glue_free_kind`).
- **Exports** must write the length of every `Fixed` they take or return (`FixedLengthMissingInExport`): an importer sees only the signature. For an `errors` return the length is written on the whole return type (`-> Fixed<Int, 3> errors`).
- **Shape fields.** A `Fixed<T, N>` field is stored by value: an `[N x i64]` member (`[N x i128]` for a decimal128 item) of the shape's struct (`shape_types.rs`), so the length is in the type and nothing is stored beside the cells. Reading the field yields the address of its first cell; a store copies the cells and a `Fixed<String>`/`Fixed<Shape>` field gets an item of its own per cell unless the source is moved; the shape's release walks the cells in place; every deep copy (`deepen_shape_fields`) copies each cell's item. A `let` of a field read is judged like an array or shape read (`non_owned_reads`): a view when nothing writes it, else a copy in an entry-block slot.
- **Background tasks.** A plain `Fixed<T, N>` result rides the moved cell a union result rides (`HANDLE_RET_KIND_UNION`, `handle_cell_bytes`): `receive()` copies the cells and their items into a block of the receiving frame; an unreceived result releases its items and the cell.
- **Not built / parked.** `filter`, `unique`, `limit`, `append`, `prepend` and `concat` build lists of runtime length; the type checker refuses them (not built), so no built program has an `Unknown`-length list except through a function whose own length cannot be worked out (`FixedReturnLengthUnknown`).
