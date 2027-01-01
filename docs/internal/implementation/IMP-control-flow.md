---
name: "IMP-control-flow"
description: "Design rationale for Yinz's control-flow constructs, including why standalone else blocks are disallowed and the early-return/pre-assignment replacement patterns."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-31"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Control Flow — Design Decisions

User spec: [`docs/reference/REF-control-flow.md`](../../reference/REF-control-flow.md)

---

## No Standalone `else` Block

`else { }` is not valid syntax. The only `else` in the language is `else =>` as a catch-all inside a `when` block.

**Two replacement patterns:**

Early return (inside functions):
```
if (condition) {
  doThing()
  return
}
doOtherThing()
```

Pre-assignment (when you can't return):
```
let value = `default`
if (condition) {
  value = `other`
}
```

**Why**: Forces flat code. Every `else` block adds a level of nesting. Early returns keep the happy path at the left margin with edge cases handled first. Pre-assignment is two lines and universally readable. The language philosophy is step-by-step, flat code — eliminating `else` enforces it at the syntax level.

**No `else if` chains either**: Use `when` instead. Chained `else if` is what `when` replaces.

---

## `when`

The pick-one block is `when (value) { … }`, with `=>` arms. `if` stays a yes/no question, and an `if` block that holds `=>` arms is a compile error that points to `when`. There is no `switch` or `match` keyword: it has no fall-through and no `break`. The decision and its reasons are in [`IMP-unions.md`](IMP-unions.md) "Pick-One: `when`".

---

## `else =>` as Catch-All Inside `when`

The `else =>` inside a `when` block is the catch-all case. It reads like English ("else, do this"). `else` only exists in this context — never standalone.

Decided: `default =>` and `_ =>` rejected.

---

## Exhaustiveness Enforcement

For `options` types and union types (`shape Shape = Circle or Square`), the compiler verifies all cases are handled. Missing a case is a compile error.

For value matching (numbers, strings), exhaustiveness is not enforced — the set of possible values is infinite. `else =>` serves as the required catch-all when used.

**Why enforce for options/unions but not values**: The compiler knows every case of an `options` type or union at compile time. It can verify completeness. For arbitrary integers or strings, it cannot. The distinction is based on what the compiler can actually prove.

---

## Type Checks in `if` Conditions

When the condition of an `if` block proves something about a binding's type (e.g., `x is Circle`, or `m.exists()`), the compiler treats the binding as that specific type inside the then-block. The specific type holds only in the scope where the check holds.

The full rules table (all forms, including early return, `and`/`or`, reassignment and closures) lives in [`docs/internal/implementation/IMP-narrowing.md`](IMP-narrowing.md).

---

## Compiler Optimization

`when` blocks compile to jump tables internally — same performance as a traditional switch/match statement. No runtime cost for the readable syntax.

---

## Loops Unrolled by 2, Only Where It Pays

Decided (Chief): the compiler asks LLVM to unroll a loop by 2 per loop, never for every loop. The ask is `llvm.loop.unroll.count = 2` on the loop's back edge. It is not a global option, because an explicit count also stops LLVM from completely unrolling a loop with a small known trip count.

**Why**: the loop that walks an array of shapes with two checked adds per turn is one unrolled turn slower than careful Rust, and LLVM does not unroll it by itself.

### Which loops get the hint

The type checker's producer decides all six conditions, once. A loop gets the hint when every one holds:

1. Plain loop: a `while`, or a `for` over a growable `Array<T>` whose `T` is `Int`, `Float`, `Boolean` or a shape named by a variable or over `range(a, b)`, in a function that does not wait. Loops over a `FixedArray`, a `Map`, a `String`, an `Array<String>` and the other iterators have their own lowering and decline.
2. Innermost: its body holds no loop.
3. Call-free: the body holds only `let`, assignment and `if` statements, whose expressions are literals, variables, operators, a field path (`p.x.y`), an item read from a list variable (`values[i]`) and `.count()` of a list or text variable, all of type `Int`, `Float` or `Boolean`. Anything else declines. The lint must read the same decision as codegen, and codegen reads it from the producer, so one decision has one source.
4. Not batched: the loop is not one that `IntRangeFacts::batched_loop` returns (the `Int` accumulation loops in `IMP-numeric-types.md`).
5. No small trip count: `int_ranges.rs` reports no trip bound of 32 or less for the loop (`for (i in range(a, b))` and `while (v < E)` with a known limit). A loop with no known bound gets the hint. LLVM completely unrolls a loop of up to 20 turns of the smallest body, and the hint would turn that into a kept loop.
6. It reads a list item: the loop walks a list (`for (p in players)`), or its body or condition reads an item (`values[i]`). A loop that only calculates is already vectorised by LLVM and an explicit count makes it slower; a loop that reads list items has loads to overlap, which is where the two-turn pass gains.

The count is 2 and nothing else. A loop that declines is lowered exactly as before. `--keep-all-overflow-checks` gives the producer no facts, so that build carries no hint at all.

### Where it lives

- **Producer**: `crates/ynz-typeck/src/loop_unroll.rs` takes the expression types, the functions that wait, the batched loops and the trip bounds, and returns the loops to hint. `int_ranges.rs` records the trip bound of each loop it already proves and runs no new analysis. `IntRangeFacts::unrolled_loop(span)` and `unrolled_loops_in_source_order()` expose the result.
- **Consumers**, both reading that one result: codegen (`crates/ynz-codegen/src/loop_unroll_hint.rs`, beside `loop_peeling.rs`) builds the loop ID (a node whose first operand is itself, holding `llvm.loop.unroll.count` 2) and attaches it through `LoopOptions` and `branch_back_to_loop_header` in `emit.rs`; the lint reads the same list. A loop the producer approves that codegen cannot mark is a compile error, so the lint cannot claim a hint that did not happen.
- Loop peeling stays off (`-unroll-peel-max-count=0`). The hint does not use peeling.

### Teaching surface

- **A stricter or faster form the compiler can prove fits**: yes, the loop run two turns per pass.
- **Surfaces**: codegen promotion plus Tier 3 lint, no IDE hint. No typeable form exists for a loop schedule, the same as the automatic per-field array layout, so the rule gives codegen plus lint.
- **Lint rule name**: `loop-unrolled-by-two`, registered in `registry/features.toml` as a Tier 3 suggestion and built as the pass `loop_unrolled_by_two.rs`. The name follows `int-loop-checks-batched`, not `prefer-X-when-Y`, because the user is told what happened and not what to write. One diagnostic per hinted loop, anchored on the loop header.
- **WHAT / WHAT INSTEAD / WHY**: WHAT: the loop does two turns of its work each time round. WHAT INSTEAD: nothing is needed, the program answers the same and a failing turn stops with the same error on the same line; to keep the speed, keep the body to calculations, comparisons, `let`, `if`, field reads, list item reads and `.count()`. WHY, specific to the loop: the body makes no calls, it reads items of a list and the loop does not run a small fixed number of times, so doing two turns for each count and check halves that cost.
- **Teaching error when the proof fails**: none. A loop that declines is correct and as fast as before; a lint on every loop that declines would be noise.
- **Overrides**, each omission with its reason:
  - Force the hint on a declined loop: omitted. Calls gain nothing, small known trip counts are better completely unrolled, and calculation-only loops get slower.
  - Force no hint on an accepted loop: omitted. No observable difference except speed; `--keep-all-overflow-checks` already builds without it.
  - A count other than 2: omitted. It would be a second knob for the same capability.

### Kernel and compile cost

- **`--kernel`**: unaffected. The hint is loop metadata the optimizer reads, with no runtime part.
- **Compile cost**: typeck adds one set insert per loop with a bound and one walk of each loop body, on top of the `int_range_query`. Codegen does one lookup per loop and adds one node per marked loop; LLVM copies each marked loop body once and adds a remainder. Incremental: the producer runs inside the existing per-module query. The hint runs in every build mode; under `--no-optimize` LLVM runs no loop pass, so the node is ignored.

### Tests

- `crates/ynz-typeck/tests/loop_unroll_qualify.rs`: one test per pick and per skip condition.
- `crates/ynz-typeck/tests/loop_unroll_lints.rs`: the lint fires once per hinted loop, never on a declined one, and its count equals the number of loops codegen is told to mark.
- `crates/ynz-codegen/tests/int_lint_consumer_seam.rs`: the lint reaches `codegen_query`'s diagnostic list.
- `crates/ynz-driver/tests/loop_unroll_hint.rs`: the mark sits on the loops the producer approved and no call stays in a marked loop; output, overflow message and place match a `--keep-all-overflow-checks` build.
