---
name: "IMP-type-system"
description: "Design decisions for Yinz's type system: the single 'shape' declaration keyword, data-only single inheritance via 'extends', non-instantiable 'base' shapes, and related type-system rules."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Type System — Design Decisions

User spec: [`docs/reference/REF-types.md`](../../reference/REF-types.md), [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md), [`docs/reference/REF-unions.md`](../../reference/REF-unions.md), [`docs/reference/REF-options.md`](../../reference/REF-options.md), [`docs/reference/REF-generics.md`](../../reference/REF-generics.md)

---

## Built-in Type Names Are PascalCase

Every type starts with a capital letter, built-ins included: `Int`, `Float`, `Number`, `Boolean`, `String`, `Range`, `Maybe<T>`, `Array<T>`, `Fixed<T>`, `Map<K, V>`, `Channel<T>`, `Nothing`. `MapEntry`, `Frame`, `SourceLoc` and `Self` keep their names. Reason: capital letter = type (Golden Rule 10), so no type name needs an exception.

- **Functions, modules, methods and variables stay lowercase.** `range(a, b)` is a function that returns a `Range`; `.map(fn)` is a method.
- **Type-attached constants** are read off the type name: `Int.max`, `Number.epsilon`.
- **`Nothing` is an ordinary type name.** There is no `nothing` keyword.
- **`Boolean`, not `Bool`.** Golden Rule 5: plain words.
- **No aliases.** Old lowercase spellings in a type position (`int`, `string`, ...) are a compile error: WHAT "`int` is not a type name.", WHAT INSTEAD "Write `Int`.", WHY "Every type in Yinz starts with a capital letter, built-ins included.", plus an LSP quick-fix (see [`IMP-lsp.md`](IMP-lsp.md)). Backwards-compatibility shims are refused (see [`IMP-versioning.md`](IMP-versioning.md)).
- **Reserved names.** A user shape named like a built-in (`String`, `Map`, `Range`, ...) is a compile error: "`{Name}` is a reserved built-in type name."
- **Runtime messages** use the same names: `Int overflow in '+'`, `division by zero (Int)`, `division by zero (Number)`.

---

## One Keyword: `shape`

`shape` is the only declaration keyword. No `interface`, `struct`, `class`, `type`.

**Why**: one word covers plain data shapes, contracts (bare-signature declarations only, no bodies) and shapes that extend other shapes. The declaration keyword `type` is rejected at the lexer, and the diagnostic redirects to `shape`.

> Yinz is **NOT object-oriented** — see [`.claude/rules/non-oop.md`](../../../.claude/rules/non-oop.md). Shapes hold DATA + (optionally) CONTRACT METHOD-SIGNATURE DECLARATIONS only. Method implementations live as standalone `function` declarations at file/module level. `value.method()` is parser-level sugar for `method(value)` (UFCS — Uniform Function Call Syntax). The sections below describe the type system within this non-OOP model.

---

## Single Inheritance with `extends` (data-only)

Single inheritance only. `extends` reuses parent's DATA FIELDS — behavior comes from standalone functions, not from inherited methods (because there are no methods on shapes to inherit). No multiple inheritance.

**Why**: single inheritance has no ambiguous resolution. `extends` reuses data only; shared behavior comes from `follows`, which takes any number of contracts. Overloading by argument type is not built (see the overloading section below).

**Example** (distinct function names, since same-named functions in one file are a compile error):
```ynz
shape Entity { name: String, health: Int }
shape Warrior extends Entity { weapon: String, armor: Int }

function greet(share self: Entity) -> String {
  return `Hello, I am ${self.name}`
}

function greetWarrior(share self: Warrior) -> String {
  return `Hello, I am ${self.name} the warrior, wielding ${self.weapon}`
}

const w: Warrior = { name: `Aragorn`, health: 100, weapon: `sword`, armor: 50 }
w.greetWarrior()    // UFCS sugar for greetWarrior(w) — distinct name, not an overload
```

---

## `base` for Non-Instantiable Shapes

`base shape Entity` instead of `abstract class Entity`.

**Why**: "base shape" reads as plain English, and `abstract` is object-oriented vocabulary (Golden Rule 5).

`base` shapes cannot be instantiated via shape value literal — attempting `let e: Entity = { ... }` on a `base shape Entity` is a compile error. They exist purely to be extended.

---

## `follows` for Contracts

`follows` instead of `implements`. Optional in structurally-typed code but recommended for catching contract mismatches at definition time.

**Why**: "Player follows Damageable" reads as a sentence (Golden Rule 5). Structural typing means `follows` is not required for compatibility; writing it reports a missing function at the shape declaration instead of at the first call site.

**Contract verification**: when a shape declares `follows Foo`, the compiler verifies that standalone functions exist whose signatures match each of Foo's bare-signature method declarations. No method implementations live inside the contract OR the implementing shape — both sides declare signatures; standalone functions provide the behavior.

**Multiple allowed**: `shape Warrior extends Entity follows Damageable, Attackable` — single `extends`, any number of `follows`.

---

## No `override` Keyword; Function Overloading by Argument Type Is Not Built

There is no `override` keyword: methods don't live inside shapes ([`.claude/rules/non-oop.md`](../../../.claude/rules/non-oop.md)), so there is nothing to override.

**Function overloading by argument type** (several standalone functions with the same name and different first-parameter types) is not built. The typeck collision check (`crates/ynz-typeck/src/signatures.rs`) keys the signature table by function name alone and rejects a second same-named function in the same file, whatever its parameter types:

```ynz
shape Entity { name: String }
shape Warrior extends Entity { weapon: String }

function attack(share self: Entity) -> String { return `${self.name} attacks!` }
function attack(share self: Warrior) -> String { return `${self.name} swings ${self.weapon}!` }
// COMPILE ERROR: A function named `attack` is already defined in this file.
```

`extends` gives a child shape its parent's fields only, so call sites get no polymorphic dispatch over a shared function name. Polymorphism comes from **generics** (a specialized version per concrete type) and **`dynamic Contract`** (runtime dispatch, see [Dynamic dispatch](#dynamic-dispatch--when-and-how)). Overload-by-argument-type is the `function-overload-by-argument-type` `[[deferred_language_feature]]` entry in [`registry/features.toml`](../../../registry/features.toml). Until it ships, give such functions distinct names (`attackEntity`, `attackWarrior`) or use generics.

---

## Structural Typing

If a value's fields match the expected shape, the value is valid with no explicit constructor. `return { quotient: a / b, remainder: a % b }` works when the return type is `DivResult`.

**Why**: Golden Rule 12 (familiar syntax) and less ceremony at every construction site.

---

## Static Dispatch Default for `follows` Constraints

When a function is generic over a `follows` constraint and the concrete type at the call site is known, the compiler generates a specialized version per concrete type and inlines the called functions (no call overhead, no runtime lookup). This is static dispatch: the decision is made at compile time. Dynamic dispatch (runtime lookup, no inlining) is the explicit opt-in for when the concrete type is unknown until runtime.

Locked: static dispatch is the default; dynamic dispatch requires explicit syntax. User-facing surfaces and docs say "specialized version per type", never the compiler-literature term for it (Golden Rule 5).

### Concrete example

```ynz
// Define a contract — bare-signature declarations only (no `function` keyword, no body)
shape Comparable {
  compare(share self, share other: Self) -> Int
}

// Two shapes that follow the contract — data fields only
shape Player follows Comparable {
  name: String
  health: Int
}

shape Item follows Comparable {
  name: String
  weight: Int
}

// Standalone functions provide the implementations.
// Compiler verifies these match Comparable's signature when checking `follows`.
// Today a file holds one function per name and a contract must be declared in the file of every shape that follows it, so `Item` cannot also follow `Comparable` here: this example shows the intended shape of the feature, not a program that builds.
function compare(share self: Player, share other: Player) -> Int {
  return self.health - other.health
}

// A generic function — works on anything that follows Comparable
function findMax<T follows Comparable>(share items: Array<T>) -> Maybe<T> {
  // ... walk the array, keep the largest per compare()
}

// CASE A — concrete type known → static dispatch (auto-picked)
let players: Array<Player> = [...]
let best = findMax(players)
// The compiler generates a specialized findMax for Player; compare() is inlined.

// CASE B — mixed shapes → dynamic dispatch (opt-in via `dynamic`)
shape Drawable {
  draw(share self) -> Nothing
}
let widgets: Array<dynamic Drawable> = [button, slider]
// No specialized version exists: the array holds different shapes, so each
// draw() is a runtime lookup plus an indirect call.

// CASE C — mixed shapes behind `Comparable` → refused
let mixedThings: Array<dynamic Comparable> = [player1, item1]
// COMPILE ERROR: `compare` takes `other: Self`, and with `dynamic` the other value could be a
// different shape. Write `findMax<T follows Comparable>` and keep each array to one shape.
```

**Built today**: the specialized-version codegen for generics, and a call through a `dynamic Contract` value for a contract that one shape follows (see "Dynamic dispatch — when and how"). Case B builds once two shapes can follow one contract, which today's language cannot express (see that section's prerequisite). Case C is the decided behavior (see "Contracts that cannot be called dynamically" below): a contract with `Self` after the first parameter, such as `Comparable`, is never `dynamic`; the generic function is how to work over such a contract.

### When you need `dynamic`

Only when heterogeneity is the feature:
- **Heterogeneous collections**: a UI tree whose leaves are all `Drawable` but are buttons, sliders and text boxes, stored in `Array<dynamic Drawable>`.
- **Plugin architectures**: types loaded from packages at runtime.
- **Stored callback collections**: arrays of different function-shaped values.

### Teaching surfaces

The hints and the lint below are designed, not built. The compile errors under "Compile errors" are built, word for word (`crates/ynz-typeck/src/dynamic_use.rs`). Per Golden Rule 3 and [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md), both dispatch cases show what was chosen at the call site, plus a lint when `dynamic` was unnecessary. None of these hints or the lint exist in the compiler yet. Each text below is the same on every surface that shows it (compiler error, IDE hover, lint), and uses plain words ("a version of the function for each shape", "lookup").

#### Static dispatch: neutral muted hint

```ynz
let best = findMax(players)        // muted: // static dispatch (T = Player)
```

Hover tooltip:
- **WHAT**: Yinz made a version of `findMax` just for `Player`, and `compare()` is called directly inside it.
- **WHAT INSTEAD**: to keep different shapes in one array, give them a contract with no `Self` after the first parameter (for example `draw(share self)`) and declare `Array<dynamic ThatContract>`.
- **WHY**: Yinz knew which shape this call gets, so there is no lookup at run time.

#### Dynamic dispatch: cautionary muted hint (red-tinted per [`.claude/rules/inference.md`](../../../.claude/rules/inference.md))

```ynz
widget.draw()   // muted (red-tinted): // dynamic dispatch — looks up draw each call
```

Hover tooltip:
- **WHAT**: this call looks up `draw` while the program runs, because `widget` is a `dynamic Drawable` and the shape behind it can be different each time.
- **WHAT INSTEAD**: if every value is a `Button`, declare `Array<Button>` and `draw` is called directly.
- **WHY**: you wrote `dynamic Drawable` so one array can hold buttons and sliders, and that costs one extra lookup for every call to `draw`.

#### Lint when `dynamic` could have been static

```ynz
let things: Array<dynamic Drawable> = []   // yellow squiggle from `prefer-static-dispatch-when-monotype`
things.add(button1)
things.add(button2)
// Every item is a Button. The dynamic form is not needed.
```

The lint fires when the compiler proves the `dynamic` collection only ever holds one shape. Suggested fix: change to `Array<Button>`.

#### Compile errors

Mixing shapes in an array of one shape:

```
COMPILE ERROR: `slider` is a Slider, but `Array<Button>` only holds Buttons.
  To keep Buttons and Sliders in one array, declare it with the contract both follow:
    let widgets: Array<dynamic Drawable> = []
  Each call to `draw` then looks up which shape it has, which costs a little more than a direct call.
```

A shape that does not follow the contract:

```
COMPILE ERROR: Foo does not follow Comparable.
  findMax requires elements to follow the Comparable contract.

  To make Foo work with findMax:

    1. Declare Foo follows Comparable:
       shape Foo follows Comparable {
         name: String
       }

    2. Provide a standalone compare function matching Comparable's signature:
       function compare(share self: Foo, share other: Foo) -> Int {
         // ... return negative, zero, or positive
       }

  A shape in Yinz holds data only; its functions are written separately.
```

A contract with `Self` after the first parameter, written as `dynamic` (decided, permanent: no run-time check exists for it):

```
COMPILE ERROR: `dynamic Comparable` can't be used, because `compare` takes `other: Self`, and `Self` means "the very same kind of value as the first one".
  Write a function that works on one kind of value at a time, and keep one kind in each list: `function findMax<T follows Comparable>(share items: Array<T>) -> Maybe<T>`. To keep different kinds in one list, use a contract that never writes `Self` after the first parameter.
  Values behind `dynamic Comparable` can be different kinds, such as `Item` and `Player`, and `compare` has no way to match a value of one kind with a value of the other. A function written like `findMax` is made again for each kind, so both values are always the same kind.
```

Refusals that ship in a later version (a scope cut of the first build, not a permanent rule). Each says so in its WHAT INSTEAD:

```
COMPILE ERROR: A `dynamic Drawable` can't be handed back from a function yet.
  Hand back the kind itself (for example `-> Button`), or keep the `dynamic Drawable` as something the function receives, a local value, or an item in an `Array`. Handing one back ships in a later version.
  A `dynamic` value only lives inside the function that created it, so there would be nothing left to hand back once that function ends.
```

```
COMPILE ERROR: A `dynamic Drawable` can't be {stored in a field of a shape | stored inside a `Maybe` | used as a `Map` key or value | used as one choice of a union (`A | B`) | sent through a channel | kept in a `Fixed` list} yet.
  Keep it as something a function receives, a local value, or an item in an `Array`, or store the kind itself (for example `Button`). Using it here ships in a later version.
  Yinz can only look after a `dynamic` value in those three places so far, so it stops you here instead of risking a crash.
```

```
COMPILE ERROR: `dynamic Shutdown` can't be used yet, because `close` is written with `give self`.
  Change `close` to `share self` or `lend self`, or call `close` on the kind itself. Using `give self` through `dynamic` ships in a later version.
  `give self` uses the value up, and Yinz can't yet keep track of a `dynamic` value that has been used up, so it stops you here instead of risking a crash.
```

```
COMPILE ERROR: A `dynamic Drawable` value can't be stored under another name or in a list yet.
  Use `shown` where it already is: call a function of `Drawable` on it, or pass it to a function that takes `dynamic Drawable`. To keep it somewhere else, store the kind itself and make the `dynamic Drawable` from it where you need it. Storing one `dynamic` value from another ships in a later version.
  Storing it again needs a second copy, and a copy can only be made when the kind of value inside is known. A `dynamic` value hides the kind, so Yinz stops here instead of guessing.
```

```
COMPILE ERROR: `item` can't be written as `give item: dynamic Drawable` yet.
  Remove `give` and write `item: dynamic Drawable`, so the caller keeps its value. Giving a `dynamic Drawable` away ships in a later version.
  Giving a value away means the function frees it, and freeing a value needs its kind, which a `dynamic` value hides when it is handed over like this. Yinz stops here instead of risking a crash.
```

```
COMPILE ERROR: {Reading an item by its position | `first`} on an `Array<dynamic Drawable>` isn't available yet.
  Use `add` to put an item in, `count` to count the items, and a `for` loop to go through them: `for (item in widgets) { ... }`. The other list functions on an `Array<dynamic Drawable>` ship in a later version.
  These functions would have to copy, move or compare items whose kind is hidden, and Yinz can't do that safely yet, so it stops here instead of risking a crash.
```

```
COMPILE ERROR: `draw` is called through a `dynamic Drawable` inside a function that can pause, and Yinz can't yet tell whether that call pauses.
  Do this work in a function that never pauses (it has no `wait` and no `sleep`), or use the kind itself instead of `dynamic Drawable` here. Using a `dynamic Drawable` in a function that can pause ships in a later version.
  Which function runs is only known while the program runs, and Yinz has to know before then whether a call can pause. So it stops here instead of risking a crash.
```

All diagnostics follow what / what-instead / why and use plain words ("a version of the function for each shape", "lookup").

### Auto-promotion (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md))

Codegen only: when the compiler proves the concrete type at a call site, it emits the static-dispatch version. The muted hint above is the optional confirmation; there is no lint, because the user wrote idiomatic generic code.

### Dynamic dispatch — when and how

**Status: built for one shape per contract** (card #4341). A call through a `dynamic Contract` value at a parameter, a local and an `Array` element builds and runs. Two shapes behind one contract are not yet expressible in the language (see the prerequisite below), so the first program that calls two different shapes through one `dynamic` value waits on that language change. The opt-in is `dynamic Contract` (for example `dynamic Drawable`). It is written `dynamic`, never `dyn` (Golden Rule 5). Static dispatch stays the default and is unchanged.

**The value.** A `dynamic Contract` value is a pointer to a 16-byte pair `{ data, table }` (`ShapeLlvmTypes::fat_ptr`). `data` is the concrete shape's cell, exactly the pointer a shape value already is. `table` is the constant table of that shape for that contract. In every function signature the value is one `ptr`, like a shape, so `llvm_type_for_ctx` and the imported-function declarations do not change. In an `Array<dynamic C>` the pair is stored inline: a 16-byte element slot, the same by-value rule as `Array<Shape>`.

**The table.** One per (shape, contract) pair that the shape's `follows` names and that passes the contract rules below: a constant `{ release_fields, shape_size, [N x ptr] methods }`. `release_fields` is the shape's field release glue (`void(ptr cell)`: release the fields, not the cell). `shape_size` is the cell's size in bytes, so an owner of the cell can free it. `methods[i]` is the function that implements the contract's i-th signature, in declaration order. The table is a constant external global, defined in the module that DECLARES the shape (where the shape's functions live) and declared by every module that builds a pair. Its symbol is `ynz_dynamic_table<shape:S,dyn:C>@file`, so two modules' same-named shapes stay apart. A missing function is a compile error at `follows` (already checked), and a table entry that finds no function is an internal error, never a null slot. A program with a `follows` pair and no `dynamic` still gets the table constant; no call uses it, and no call through it is generated.

**Prerequisite for heterogeneous dispatch.** A function's linker symbol must be unique per file (own card #4353): without it two files that each define `speak` fail to link ("The linker failed."). That is necessary for two shapes behind one contract, but not sufficient: today a contract can only be followed from the file that declares it (`shapes.rs`: "`C` is not defined — cannot follow it"), and a file holds one function per name (overloading by argument type is not built, see above), so no program can yet have two shapes follow one contract. Heterogeneous dispatch waits on one of those two language changes; the single-shape case (one shape per contract) is what builds today. The qualified symbol is a function's name plus its declaring file, set at one place, so the by-name lookups inside a module do not change; the table entries are those qualified symbols.

**Making a pair (the widening).** A concrete shape is accepted where `dynamic C` is expected when its declaration says `follows C`: at a call argument, at a `let` with a declared `dynamic C` type, and as an `Array<dynamic C>` item (`add`). Typeck records each widening, and codegen builds the pair from the record (`emit/dynamic_dispatch.rs`).
- A position that only reads (`share`, `lend`, bare): the caller builds the pair in its own frame around the shape's existing pointer. No allocation, no copy, no transfer; the source stays usable.
- A position that owns (`let`, an array element): the source is handed over, like storing a shape in any container (`IMP-ownership.md`, "Stores are sinks"). A `let` makes an owned copy of the shape in the function's frame; an array item gets its own heap cell. The source name cannot be read afterwards. To keep the source, write `source.copy()`. Whether a use hands over is read from typeck's existing transfer analysis, never re-derived in codegen.
- A `dynamic` value reaching a store or an array without a widening (`let again = item`) is refused by typeck. Codegen treats it as an internal error.

**Release.** An owning pair releases through its own table: `release_fields(data)`, then, when the pair owns its cell, `ynz_free(data, shape_size)`. A local pair is released at scope end by the same release ladder as any local (`ReleaseStep::Dynamic`); an array item is released by the element glue the array already takes (`stored_release`, inline). A borrowed pair releases nothing. `.copy()` on a `dynamic` value stays refused (`owned_copy.rs`): the concrete type is unknown, and a copy would need a table slot.

**The call.** `d.method(args)`: load `data` and `table`, load `methods[slot]`, call it with `data` as the receiver and the other arguments lowered by the same path as a direct call, with ownership taken from the CONTRACT signature. The callee's LLVM type comes from the contract signature, which the `follows` parity check holds equal to the implementer's (exact types and ownership words). The result goes through the same by-value reception (`wrap_abi_call_result`) as a direct call. Cost: one load of the table pointer, one load of the slot and one indirect call. That is what a careful Rust programmer writes for `&dyn Trait`, so Rule 6 holds; nothing is stored per value except the pair. The plain form `method(d, args)` does not accept a `dynamic` value: the function it names takes the concrete shape, so typeck reports a type mismatch there.

**Where `dynamic` may appear (first build).** A function parameter, a local binding and the element of an `Array`. Every other place is a compile error with WHAT, WHAT INSTEAD and WHY (Rule 2, texts under "Compile errors" above): a return type (the pair would sit in the callee's frame), a shape field, a `Maybe`, a map value, a union variant, a channel item, a `Fixed` list. A `give` parameter of a `dynamic` type, a second name for a `dynamic` value (`let again = item`), reading an array item by position and every `Array<dynamic C>` function other than `add`, `count` and a `for` loop are refused the same way. This is a scope cut of the first build, not a language rule: each error says it ships in a later version. A `background` spawn and a pause (`wait`) with a `dynamic` live stay refused as today (`IMP-concurrency.md`; the fr23 guard in `prepare_bg_arg_for_ctx`), and a call through a `dynamic` value inside a function that can pause is refused.

**Contracts that cannot be called dynamically** (compile error where `dynamic C` is written, WHAT, WHAT INSTEAD, WHY):
- **`Self` in any parameter after the first, or in the return type** (`compare(share self, share other: Self)`). Decided: refused for good, with no run-time same-type check. With a mix of shapes behind `dynamic`, `other` could be a different shape, and a check would cost every call. The WHAT INSTEAD is the generic form (`function findMax<T follows Comparable>(share items: Array<T>) -> Maybe<T>`), which gets a version per shape, so both sides are the same shape. `Comparable` can never be `dynamic`.
- A `give self` receiver. Scope cut of the first build; the error says it ships in a later version.
- A contract method with an `errors` result cannot be written today (the parser refuses `errors` inside a contract), so no refusal exists for it. If contracts gain it, the dispatch call must hand the failure back first.

**Auto-promotion checklist (per `.claude/rules/auto-promotion.md`).**
- **Stricter or faster form the compiler can prove fits:** a direct call with no table lookup, when one shape alone can reach a call site. It is provable for a local binding or an `Array` that only ever receives one shape within one function, and for a parameter only by whole-program analysis, which runs in release builds only (compile speed).
- **Codegen promotion: considered omission.** The user wrote `dynamic`, and the rule for explicit syntax says an explicit form that pins the slower choice is respected, not rewritten. Overriding it would also make the compiled call differ from the written type.
- **Surfaces that apply:** the IDE hint (cautionary muted hint above) and the Tier 3 lint. There is no codegen surface, for the reason above, so the lint is the one place the difference shows. The explicit form is typeable (`Array<Button>`), so the hint offers it.
- **Lint rule:** `prefer-static-dispatch-when-monotype`; hint and hover texts under "Teaching surfaces" above.
- **Teaching errors when the proof or the contract fails:** the compile errors above.
- **Overrides.** Force the static pick: write the concrete shape (`Array<Button>`); existing syntax, nothing added. Force the dynamic pick: `dynamic Contract` already is that. Forcing a static call on a value whose shape is unknown is impossible, and forcing dynamic on a `Self` contract is refused (no run-time check). Both are discoverable through the hint's WHAT INSTEAD. Kernel mode: the pair and table are constants and the release is the shape's own, so `dynamic` adds no runtime dependency. The ABI is not locked before v1.0.

**Not built in the first build:** the hints and lint above; two shapes behind one contract (language prerequisite above); the plain call form on a `dynamic` value; `Maybe<dynamic C>` and the other positions listed above; the scope-cut refusals lifted later.

### Tradeoff

A specialized version per concrete type grows binary size with the number of concrete types behind one contract. Identical instantiations are deduplicated (generics section of [`docs/internal/implementation/IMP-compiler.md`](IMP-compiler.md)), and `dynamic` recovers code size when that matters.

---

## Generics — `name<T>` Syntax

`shape Box<T> { value: T }` — angle bracket generics, same pattern as built-in collections.

**Why**: one `name<type>` pattern covers built-in (`Array<Player>`, `Map<String, Number>`) and user-defined generic types.

---

## Union Types with `|`

`shape DrawableShape = Circle | Square | Triangle` with `is` for type checking and narrowing.

**Why `|` over `or`**: the Golden Rule 5 exception: `or` is a prose word, while `|` is unambiguous. `is` reads as plain English ("if shape is Circle").

**`is` in a union is an exact-type test**: `Admin` does not match `is User` in a union even if `Admin extends User`. Outside unions, normal subtype rules apply. Each variant stays distinct.

---

## No Null — `Maybe` Types

No `null`. No `undefined`. Absence is expressed as `none` and tracked by the type system with `Maybe<T>`.

**Why**: explicit absence moves null errors to compile time (Golden Rule 2).

**`Maybe<T>` and `T | none`** are designed as one type. Built today, `T | none` stays a plain union and is not rewritten to `Maybe<T>`; write `Maybe<T>` where `Maybe` lowering must apply (see [`IMP-maybe.md`](IMP-maybe.md)).

---

## Hidden Fields — `hidden` Keyword

`hidden` fields are invisible to code OUTSIDE THE SAME FILE as the shape declaration. They require a default value:

```ynz
shape Player {
  name: String
  hidden damageMultiplier: Number = 1.0
  hidden hitCount: Int = 0
}
```

**Why `hidden` exists**: per-field visibility within an exported shape. Exporting a shape exposes all its fields, so without `hidden` external code could write `player.damageMultiplier = 10` and bypass the invariants `takeDamage` maintains.

**Why `hidden` over `private`**: Golden Rule 5; `hidden damageMultiplier` is understood without OOP vocabulary.

**Why defaults are required**: a caller constructing the shape provides only the visible fields, so the initial state of a hidden field must be explicit in the type definition (Golden Rule 4).

**Visibility scope**: a `hidden` field is read and written only by standalone functions declared in the same file as the shape, and is invisible to imports and to functions in other files.

**Hidden vs ownership modifiers** are separate: `share`/`lend`/`give` declare ownership in signatures; `hidden` is field-level visibility. They don't interact.

---

## `options` Keyword

`options Status { active, inactive, banned }` instead of `enum`.

**Why**: "options" is a plain word; `enum` is jargon (Golden Rule 5).

**Built-in options**: `SortOrder { asc, desc }`, `Comparison { equal, greater, less }` (registered in `crates/ynz-typeck/src/options_table.rs`).

**Shorthand**: allowed when the expected type is known at the call site.

---

## Anonymous Inline Shape Types

A shape field can be typed with an inline anonymous shape definition instead of requiring a separate named shape:

```ynz
shape Bar {
    symbol: String
    spread: {
        bid: Number
        ask: Number
    }
}
```

**No keyword**: `{` in type position is unambiguous, so the compiler reads it as an anonymous shape type.

**How it works**: the compiler registers the anonymous shape as a synthetic named shape with a content-based name, so every later pass sees an ordinary named shape. Naming and equivalence rules are in [`IMP-inline-shape-types.md`](IMP-inline-shape-types.md).

**Print output**: the synthesized name is omitted (`emit.rs:27088`), so `print(b)` shows `Bar { symbol: AAPL, spread: { bid: 182.40, ask: 182.50 } }`.

**Anonymous vs named**: use an anonymous shape for a one-off field referenced nowhere else; use a named shape (`shape Spread { ... }`) when it is reused or passed independently.
