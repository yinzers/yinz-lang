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

`else { }` is not valid syntax. The only `else` in the language is `else =>` as a catch-all inside a multi-case `if` block.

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
  value = "other"
}
```

**Why**: Forces flat code. Every `else` block adds a level of nesting. Early returns keep the happy path at the left margin with edge cases handled first. Pre-assignment is two lines and universally readable. The language philosophy is step-by-step, flat code — eliminating `else` enforces it at the syntax level.

**No `else if` chains either**: Use multi-case `if` instead. Chained `else if` is what multi-case was designed to replace.

---

## Multi-Case `if`

Multi-case matching uses the existing `if` keyword with `=>` arrows inside the block. The compiler distinguishes simple `if` from multi-case `if` by the presence of `=>` inside the block. There is no `switch` or `match` keyword: multi-case `if` has no fall-through and no `break`, and it reads like English with a keyword developers already know.

**Zero new keywords added**: The compiler distinguishes the two forms based on `=>` inside the block. One keyword, two forms, no ambiguity.

---

## `else =>` as Catch-All Inside Multi-Case

The `else =>` inside a multi-case block is the catch-all case. It reads like English ("else, do this"). `else` only exists in this context — never standalone.

Decided: `default =>` and `_ =>` rejected.

---

## Exhaustiveness Enforcement

For `options` types and union types (`type Shape = Circle | Square`), the compiler verifies all cases are handled. Missing a variant is a compile error.

For value matching (numbers, strings), exhaustiveness is not enforced — the set of possible values is infinite. `else =>` serves as the required catch-all when used.

**Why enforce for options/unions but not values**: The compiler knows every variant of an `options` type or union at compile time. It can verify completeness. For arbitrary integers or strings, it cannot. The distinction is based on what the compiler can actually prove.

---

## Flow-Sensitive Narrowing in `if` Conditions

When the condition of an `if` block proves something about a binding's type (e.g., `x is Circle`, or `m.exists()`), the compiler narrows the binding's type inside the then-block. This is flow-sensitive analysis — the narrowed type is only valid in the scope where the proof holds.

The full narrowing rules table (all forms, including early-return narrowing, `and`/`or` propagation, reassignment invalidation, and closure non-propagation) lives in [`docs/internal/implementation/IMP-narrowing.md`](IMP-narrowing.md).

---

## Compiler Optimization

Multi-case `if` blocks compile to jump tables internally — same performance as a traditional switch/match statement. No runtime cost for the readable syntax.

---

## Loops Unrolled by 2, Only Where It Pays (v0.3-M9, card #4345)

Decided (Chief, 2026-12-29, option B on card #4345): the compiler asks LLVM to unroll a loop by 2 per loop, never for every loop. The ask is `llvm.loop.unroll.count = 2` on the loop's back edge. It is not a global option, because an explicit count also stops LLVM from completely unrolling a loop with a small known trip count (measured: an 8-turn loop went from a straight line of 8 checked adds to a kept loop of 2).

**Why**: the loop that walks an array of structs with two checked adds per turn (`soa_physics`) is one unrolled turn slower than careful Rust, and LLVM does not unroll it by itself.

### Which loops get the hint

The typeck producer decides all six conditions, once. A loop gets the hint when every one holds:

1. Plain loop: a `while`, or a `for` over a growable `Array<Int | Float | Bool | Shape>` named by a variable or over `range(a, b)`, in a function that does not wait. Loops over a `Fixed`, a `Map`, a `String`, an `Array<String>` and the other iterators have their own lowering and decline.
2. Innermost: its body holds no loop.
3. Call-free: the body holds only `let`, assignment and `if` statements, whose expressions are literals, variables, operators, a field path (`p.x.y`), an item read from a list variable (`values[i]`) and `.count()` of a list or text variable, all of type `Int`, `Float` or `Bool`. Anything else declines. Why a list of what is allowed and not a scan of the emitted code: the lint must read the same decision as codegen, and codegen reads it from the producer, so one decision has one source. `crates/ynz-driver/tests/loop_unroll_hint.rs` checks the list against the emitted IR: no call stays in the body of a marked loop except an LLVM intrinsic and a panic call.
4. Not batched: the loop is not one that `IntRangeFacts::batched_loop` returns (the `Int` accumulation loops in `IMP-numeric-types.md`). Its vector loop is left alone and its replay loop is cold.
5. No small trip count: `int_ranges.rs` reports no trip bound of 32 or less for the loop (`for (i in range(a, b))` and `while (v < E)` with a known limit). A loop with no known bound gets the hint. Why 32: LLVM completely unrolls a loop of up to 20 turns of the smallest body, and the hint would turn that into a kept loop.
6. It reads a list item: the loop walks a list (`for (p in players)`), or its body or condition reads an item (`values[i]`). Why: a loop that only calculates (`cpu_loop`) is already vectorised by LLVM and the explicit count made it 2.5% slower (interleaved, four cores, min of 101 runs: 17.70 ms against 18.15 ms). A loop that reads list items has loads to overlap, which is where the two-turn pass gains (`soa_physics`, `typed_members`).

The count is 2 and nothing else. A loop that declines is lowered exactly as before. `--keep-all-overflow-checks` gives the producer no facts, so that build carries no hint at all.

### Where it lives

- **Producer**: `crates/ynz-typeck/src/loop_unroll.rs` takes the expression types, the functions that wait, the batched loops and the trip bounds, and returns the loops to hint. `int_ranges.rs` records the trip bound of each loop it already proves and runs no new analysis. `IntRangeFacts::unrolled_loop(span)` and `unrolled_loops_in_source_order()` expose the result.
- **Consumers**, both reading that one result: codegen (`crates/ynz-codegen/src/loop_unroll_hint.rs`, beside `loop_peeling.rs`) builds the loop ID (a node whose first operand is itself, holding `llvm.loop.unroll.count` 2) and attaches it through `LoopOptions` and `branch_back_to_loop_header` in `emit.rs`; the lint reads the same list. A loop the producer approves that codegen cannot mark is a compile error, so the lint cannot claim a hint that did not happen.
- **Beside #4292**: loop peeling stays off (`-unroll-peel-max-count=0`). The hint does not use peeling.

### Teaching surface

The answers to the auto-promotion design checklist:

- **A stricter or faster form the compiler can prove fits**: yes, the loop run two turns per pass.
- **Surfaces**: codegen promotion plus Tier 3 lint, no IDE hint. No typeable form exists for a loop schedule, the same as the automatic struct-of-arrays layout, so the rule gives codegen plus lint. The lint is required by the auto-promotion rule; `int-loop-checks-batched` (#4382) ships one.
- **Lint rule name**: `loop-unrolled-by-two`, registered in `registry/features.toml` as a Tier 3 suggestion and built as the pass `loop_unrolled_by_two.rs`. The name follows `int-loop-checks-batched`, not `prefer-X-when-Y`, because the user is told what happened and not what to write. One diagnostic per hinted loop, anchored on the loop header.
- **IDE hint**: none, because no source text can be rewritten into the form.
- **WHAT / WHAT INSTEAD / WHY**: WHAT: the loop does two turns of its work each time round. WHAT INSTEAD: nothing is needed, the program answers the same and a failing turn stops with the same error on the same line; to keep the speed, keep the body to calculations, comparisons, `let`, `if`, field reads, list item reads and `.count()`. WHY, specific to the loop: the body makes no calls, it reads items of a list and the loop does not run a small fixed number of times, so doing two turns for each count and check halves that cost.
- **Teaching error when the proof fails**: none. A loop that declines is correct and as fast as before; a lint on every loop that declines would be noise.
- **Overrides**, each omission with its reason:
  - Force the hint on a declined loop: omitted. Each decline is a measured loss or a missing gain (calls gain nothing, small known trip counts are better completely unrolled, calculation-only loops got slower), and a loop the user wants unrolled further has no use case.
  - Force no hint on an accepted loop: omitted. No real use case, and no observable difference except speed; `--keep-all-overflow-checks` already builds without it.
  - A count other than 2: omitted. No measurement shows a different count winning, and it would be a second knob for the same capability.

### Measured

Interleaved in one session, one pinned core, release build of main `860b77e` against this branch. Only ratios count on this loaded machine.

| Workload | Marked loops | This branch ÷ main (min of 61-101 runs) |
|---|---|---|
| `soa_physics` | 1 | 0.90 / 0.90 on two cores |
| `typed_members` | 1 | 0.90 / 0.88 on two cores |
| the other seven | 0 | emitted IR identical to main apart from the source path |

All nine outputs are identical to main's. Stage 1's blanket-flag numbers (`soa_physics` 0.87, `typed_members` 0.88 to 0.94) are the upper bound the per-loop rule keeps. The loss #4214 saw on `typed_members` no longer reproduces.

### Compile-time cost

- Typeck: one set insert per loop with a bound, and one walk of each loop body, on top of the `int_range_query` budget. No new pass.
- Codegen: one lookup per loop, one node per marked loop.
- LLVM: the unroller copies each marked loop body once and adds a remainder.
- Budget: at most 3% of a module's `ynz build` time. Measured interleaved against main on all nine workloads (min and median over 9 runs, 25 for the three most affected): every workload is within 1% on the median. `soa_physics` 206 ms against 207 ms and `typed_members` 189 ms against 190 ms (min of 25), about 0.5%.
- It runs in every build mode. Under `--no-optimize` LLVM runs no loop pass, so the node is ignored.

### Tests the build carries

- `crates/ynz-typeck/tests/loop_unroll_qualify.rs`: one test per pick and per skip condition (waiting function, batched loop, trip bound of 32 or less, call, text copy, list or field write, early return, nested loop, `Fixed`, `String` and `Array<String>` iteration, loop that reads no list item). Removing a condition from the producer fails its test.
- `crates/ynz-typeck/tests/loop_unroll_lints.rs`: the lint fires once per hinted loop, never on a declined one, and its count equals the number of loops codegen is told to mark.
- `crates/ynz-codegen/tests/int_lint_consumer_seam.rs`: the lint reaches `codegen_query`'s diagnostic list.
- `crates/ynz-driver/tests/loop_unroll_hint.rs`: the mark sits on the loops the producer approved and no call stays in a marked loop; the optimizer runs a marked loop two turns per pass; output, overflow message and place match a `--keep-all-overflow-checks` build for empty, one, three and odd/even-turn overflow lists.
