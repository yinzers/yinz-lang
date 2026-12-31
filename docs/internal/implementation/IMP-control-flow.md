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

The full narrowing rules table (all forms, including early-return narrowing, `&&`/`||` propagation, reassignment invalidation, and closure non-propagation) lives in [`docs/internal/implementation/IMP-narrowing.md`](IMP-narrowing.md).

---

## Compiler Optimization

Multi-case `if` blocks compile to jump tables internally — same performance as a traditional switch/match statement. No runtime cost for the readable syntax.

---

## Loops Unrolled by 2, Only Where It Pays (v0.3-M9, card #4345)

Decided (Chief, 2026-12-29, option B on card #4345): codegen asks LLVM to unroll a loop by 2 per loop, never for every loop. The ask is `llvm.loop.unroll.count = 2` on the loop's back edge. It is not a global option, because an explicit count also stops LLVM from completely unrolling a loop with a small known trip count (measured: an 8-turn loop went from a straight line of 8 checked adds to a kept loop of 2).

**Why**: the loop that walks an array of structs with two checked adds per turn (`soa_physics`) is one unrolled turn slower than careful Rust, and LLVM does not unroll it by itself.

### Which loops get the hint

All of these, and the first four are decided by codegen from the loop it has just emitted, the fifth by the typeck producer:

1. The loop is lowered by the plain `while` path or the plain `for` path (`lower_stmt_while`, `lower_stmt_for`). A loop of a function that waits (the state-machine path) declines.
2. Innermost: no loop is lowered inside its body.
3. Call-free: no instruction in the loop's blocks is a call, except an LLVM intrinsic or a call to a function marked `noreturn` (the overflow, bounds and divide panics). Codegen is the authority on what it lowered to a call, so no second list of "calls" exists in typeck.
4. Not batched: the loop is not one that `IntRangeFacts::batched_loop` returns (the `Int` accumulation loops of the section above). Its vector loop is left alone, and its replay loop is cold.
5. No small trip count: `IntRangeFacts` does not report a trip bound of 32 or less for the loop. The bound is the one `int_ranges.rs` already finds for `for (i in range(a, b))` and `while (v < E)`; a `for` over a `Fixed<T, N>` has the bound `N`. A loop with no known bound gets the hint. Why 32: LLVM completely unrolls a loop of up to 20 turns of the smallest body, and the hint would turn that into a kept loop.

The count is 2 and nothing else. A loop that declines is lowered exactly as before.

### Where it lives

- **Producer**: `int_range_query` (`ynz-typeck`, `int_ranges.rs`) adds one field to `IntRangeFacts`, the set of loop statements, keyed by full span, whose trip bound is 32 or less. It reuses the trip bound already computed for the accumulator proof and runs no new analysis. The set is built in every case, `--keep-all-overflow-checks` included, because it is not an overflow proof: an empty set would hint loops that LLVM completely unrolls.
- **Consumer**: a new module `crates/ynz-codegen/src/loop_unroll_hint.rs`, beside `loop_peeling.rs`: it applies rules 1 to 4 to the loop just emitted and builds and attaches the loop ID (a node whose first operand is itself, holding `llvm.loop.unroll.count` 2). `lower_stmt_while` and `lower_stmt_for` in `emit.rs` each make one call into it. Codegen never decides rule 5; it reads the set.
- **Beside #4292**: loop peeling stays off (`-unroll-peel-max-count=0`). The hint does not use peeling, and `soa_physics` timed the same with and without the peel option.

### Compile-time cost

- Typeck: one set insert per loop with a bound, on top of the `int_range_query` budget above. No new pass.
- Codegen: rules 1 to 3 scan the instructions of each innermost loop once, and only an innermost loop is scanned, so the scans together are linear in the module's loop instructions. Attaching the node is constant per hinted loop.
- LLVM: the unroller copies each hinted loop body once and adds a remainder. On `soa_physics` (one hinted loop) the mid-end `opt-18 default<O2>` took 9 to 18 ms more per run, on a `ynz build` of 440 to 550 ms (2 to 3%), measured on a loaded machine.
- Budget: at most 3% of a module's `ynz build` time, interleaved against a build of main. Stage 2 measures it for the nine sweep workloads and states the numbers here. Over budget, the rule gets narrower; the cost is not accepted.
- It runs in every build mode. Under `--no-optimize` LLVM runs no loop pass, so the node is ignored.

### Teaching surface

Per the auto-promotion design checklist:

- A stricter or faster form the compiler can prove fits: yes, the loop unrolled by 2.
- Codegen promotion: yes. IDE muted hint: no, there is no source form for a loop schedule. Tier 3 lint: no. This is a machine-level schedule, not a form of the user's source, as with LLVM's own inlining and vectorising. A lint would fire on every loop that holds a call and tell the user nothing they can act on.
- The teaching error when the proof fails: none. A loop that declines is correct and as fast as before.
- Overrides: force the hint on a declined loop: omitted, each decline is a measured loss or a missing gain (rules 3 to 5), and a loop with a call or a small known trip count gets nothing from it. Force no hint on an accepted loop: omitted, no observable difference except speed.

### Tests the build carries

- `crates/ynz-codegen/tests/loop_unroll_hint.rs`: one table-driven test over loop shapes, each built from Yinz source and checked in the emitted IR before the pipeline runs. Gets the hint: a `for (p in players)` over an `Array` of shapes with an `Int` accumulation, and a `while` counter loop with an index read. Declines: a `for (i in range(0, 8))` loop, a `for` over a `Fixed<Int, 4>`, a loop whose body calls a function, an outer loop around an inner loop, a loop `IntRangeFacts` batches, and a loop in a function that waits. Each decline fails with the rule's check removed.
- `crates/ynz-driver/tests/loop_unroll_output.rs`: the same program text at the default and `YNZ_NO_OPTIMIZE` levels prints the same output for trip counts 0, 1, 2 and 3, and an overflow on an even and an odd turn panics with the same message and source place at both levels.
- `crates/ynz-driver/benches/sweep/sweep.sh`, interleaved in one session against a release build of main: `soa_physics` faster, every other workload no slower beyond noise, outputs identical.
