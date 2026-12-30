---
name: "IMP-numeric-types"
description: "Design rationale for Yinz's three numeric types (Number, Float, Int), why decimal number is the default, and how they are implemented without external arithmetic crates."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Numeric Types — Design Decisions

User spec: [`docs/reference/REF-numeric-types.md`](../../reference/REF-numeric-types.md)

---

## Three Types: `Number`, `Float`, `Int`

Three distinct numeric types:
- `Number` — decimal arithmetic (base-10). Exact. `0.1 + 0.2 = 0.3`. Default for all math.
- `Float` — binary floating point. Fast, may have tiny rounding. Opt-in for graphics, physics, ML.
- `Int` — whole numbers only. For counts, indices, anything with no decimal.

**Why `Number` as the default**: Eliminates the single most common JavaScript gotcha — floating point imprecision in financial and general math. `0.1 + 0.2 = 0.30000000000000004` is a JavaScript meme for a reason. The safe, correct path is the default path (Golden Rule 7).

**Why `Float` is explicit opt-in**: Performance-sensitive code (graphics, physics, ML) needs binary floats. These developers know they need `Float` and why. Someone who has never programmed does not know the difference and defaults to `Number`, which is correct for 95% of use cases.

**Why `Int`**: Whole-number operations (array indices, loop counters, counts) are faster with integer arithmetic than decimal. The IDE suggests `Int` when it sees `Number` used for clearly whole-number values.

**IDE teaching**: Warns when `Float` is used for financial-looking values (likely a mistake). Suggests `Int` when `Number` is used for obviously whole-number math (performance improvement).

---

## Implementation: Handwritten, Not Crates

All three numeric types are **handwritten** in the compiler — no external crates for arithmetic. Reasoning:

- Yinz's flagship promise is "exact decimal math by default," so the arithmetic that keeps it is code the project owns and audits, not an unaudited third-party crate.
- Handwriting doesn't mean inventing math. We implement to the **IEEE 754-2008 decimal128** standard (for `Number`) and **IEEE 754 binary64** standard (for `Float`). The math is specified by international standards — our job is the implementation, not the algorithm.
- The arithmetic lives in our source tree, fully readable and auditable.

**Validation strategy:**
- **IEEE 754-2008 conformance test vectors** — the standard ships a published test suite of millions of `(input, op, expected)` triples. Pass the suite, we are correct by definition.
- **Differential testing** — in CI, generate 10k random `(a, b, op)` tuples and assert that our implementation produces bit-identical results to a reference (Python `decimal` module for `Number`, Rust `f64` for `Float`).
- **Property tests** — commutativity, associativity (where applicable), distributivity, round-trip identity.

If we ever consider switching to a crate, the test suite IS the contract — drop in any implementation, run the tests, see if it passes.

---

## `Number<N>` — Parameterized Precision

`Number` defaults to 34 significant decimal digits (= `Number<34>` = IEEE 754 decimal128). For higher-precision work (physics, scientific computing, number theory), users opt in to wider precision per-variable:

```ynz
let price: Number = 19.99                    // 34 digits (default, fastest)
let position: Number<70> = 0.000000001       // 70 digits
let chaotic: Number<200> = startingCondition // 200 digits
```

**Maximum precision: 4096 digits.** Higher values are a compile error:

```
let huge: Number<5000> = 0.001
// COMPILE ERROR: Number<N> precision is capped at 4096 in v0.1.
//                See docs/reference/REF-mvp-scope.md#v2--deferred-features for the
//                arbitrary-precision deferral.
```

**Why 4096:**
- Covers gravitational wave numerics (~200 digits), QCD calculations (~50 digits), and far exceeds any realistic physics workload.
- Memory per value bounded at ~1.7 KB — predictable, fits in `Fixed<T>` without surprise.
- Multiplication cost bounded — at N=4096 with Karatsuba, still microseconds. No surprise milliseconds-per-op.
- Yinz's character is "predictable performance" — unbounded precision means unbounded per-op cost. Cap exists to preserve that character.

**Implementation:**
- N ≤ 34: backing storage is `u128` coefficient. Hardware-fast path.
- N > 34: backing storage is a fixed-size array of `u128` chunks. Bignum integer math on the coefficient. Slower per-op but bounded.
- All semantics identical (IEEE 754 decimal arithmetic), only the digit cap changes.

**Mixed-precision arithmetic:** binary operators promote to the higher precision. Assignment to a narrower precision rounds half-even with a compiler warning:

```ynz
let a: Number<34> = 1.0
let b: Number<100> = 2.0
let c = a + b           // c is Number<100> — promoted
let d: Number<34> = c   // COMPILER WARNING: assigning Number<100> to Number<34>
                        //   will round to 34 digits.
```

---

## `Float` — IEEE 754 Binary64 (f64)

Standard double precision. Same as JS `Number`, Rust `f64`, C `double`. Hardware-native on every modern CPU. Handwritten implementation validated against `f64` test vectors and differential tests against Rust's `f64`.

**Why binary float still has rounding errors** (and why we keep them): `Float` is the IEEE 754 binary representation by design. The errors are a property of the format, not bugs. Users opt in to `Float` precisely when they want hardware-speed and accept the rounding (graphics, physics, ML). The errors must reproduce IEEE behavior exactly — if Rust's `f64` says `0.1 + 0.2 = 0.30000000000000004`, ours must say the same.

**Converting to `Number`:** `Float.toNumber()` writes the shortest decimal text that reads back as the same f64 (Rust's `{x:e}`, so `0.1` gives `0.1` and `0.1 + 0.2` gives `0.30000000000000004`) and parses it as decimal128. A f64 has at most 17 significant digits in that form, so it always fits the 34 digits of a `Number`, and the exponent range of decimal128 covers every finite f64. Negative zero becomes `0`. NaN and infinity have no decimal128 value the user can use, so the conversion raises a task-isolated runtime error with the call site's file:line:column instead of returning a quiet NaN. The result stays a plain `Number` (no `Maybe`), the same loud stop as division by zero. The conversion allocates nothing.

**Sized variants (`f32`):** Deferred to v2+ — see `docs/reference/REF-mvp-scope.md#v2--deferred-features`.

---

## `Int` — Signed 64-bit (i64)

Range: ±9.2 × 10^18. Covers any count a human writes by hand. Signed because unsigned types are footguns (`Array.count() - 1` on empty arrays — classic underflow bug).

**Overflow behavior: panic by default, in both debug and release.**

```ynz
let count: Int = Int.max
count = count + 1
// RUNTIME ERROR: Integer overflow at line 3.
//   count was at max value and would have wrapped.
//   Use .wrappingAdd() for explicit wrap-around, .saturatingAdd() to cap.
```

**Explicit escape valves as dot methods** when wrap or saturate is the intended behavior:
- `.wrappingAdd(n)` — wraps to min/max on overflow
- `.wrappingMul(n)` — same
- `.saturatingAdd(n)` — caps at Int.max / Int.min
- `.saturatingMul(n)` — same
- (Same suffix pattern for any operation that can overflow.)

**Why panic over wrap:** Wrapping is almost always a bug, not a feature. Making the bug loud at the call site is better than silent corruption downstream. Users who genuinely want wrap (rare — usually cryptography, hashing) get to ask for it explicitly with `.wrappingAdd()`. That visibility is good — code review can spot it.

**Sized integers:** not shipped. `Int` (64-bit signed) is the only integer type that ships. Sized integers are deferred to v2+ — see `docs/reference/REF-mvp-scope.md#v2--deferred-features`.

---

## `Int` Overflow-Check Removal by Range Proofs (v0.3-M9, card #4342)

Decided (Chief, 2026-12-29): an `Int` `+`, `-` or `*` loses its overflow check only where the compiler proves it cannot fire. Every unproven check stays. There is no unchecked mode and no wrapping mode: the panic rule above is unchanged, and `.wrappingAdd()` and its siblings stay the only explicit wrap. A program's output and its panics are the same with or without the proof.

**Why**: `cpu_loop` does two checked adds in `acc + (i % 7) + 1` where careful Rust does one, and checks block LLVM's vectoriser (measured on card #4307).

### Where it lives

One producer, `int_range_query(db, source)` in `ynz-typeck` (`int_ranges.rs`), a salsa query over `check_query`'s typed module. It returns the set of `Int` `+`, `-`, `*` nodes proven not to overflow, keyed by the node's full span (`start`, `end`), plus one record per function that has a removed check. The lhs start alone is not a key: `(a + b) + c` and `a + b` share it. Codegen threads the result beside the layout decisions and reads it in `int_arith_overflow`, and never derives a range itself. A node in the set lowers to a plain `add nsw` / `sub nsw` / `mul nsw`; the `nsw` flag is sound because the node is proven, and it lets LLVM's own loop analysis use the fact. A node not in the set lowers exactly as today.

The pass sees only expressions whose static type is `Int`, in non-generic functions; a generic body is skipped, so its checks stay. Names are scoped through `TypedModule::binding_names`, so two bindings with one name in different scopes never share a range.

### What is tracked

- A closed interval `[lo, hi]` of `Int` per `Int` local binding at each program point, computed in 128-bit integers so the analysis itself cannot overflow. An `Int` is passed by value, so a callee never changes a caller's local: only an assignment in the function itself changes a binding. No ownership analysis is consulted.
- Expression ranges: literals; bindings; `+`, `-`, `*`, unary minus by interval arithmetic; `x / k` and `x % k` for a constant `k` (the magnitude of a remainder is below `|k|`, the sign follows `x`); `Int.min` and `Int.max`. After a check that stays, the result is intersected with the `Int` range, because only the non-panicking path continues.
- Branch refinement: `if` and `while` conditions built from `<`, `<=`, `>`, `>=`, `==`, `!=`, `&&` and `!` narrow the ranges inside the branch. A branch that cannot be reached is dropped from the join.
- Loops: widening to the `Int` bound (at most 4 passes, and a state that has not settled by then loses the written names), then one narrowing pass by the loop condition. This alone proves a counter such as `i` in `while (i < reps) { ... i = i + 1 }` when `reps` has a known range.
- Counted-loop accumulator bound, which interval widening cannot give. A loop has a trip bound `T` when it is `for (x in range(a, b))`, or `while (v < E)` / `while (v <= E)` where `v` has exactly one write in the body, at the top level of the body (`v = v + k`, constant `k > 0`), and `E` is not written in the loop. Yinz has no `break`, `continue` or compound assignment, so a loop exits only by its condition or `return`, and the bound holds. A binding `acc` whose only writes in the loop are `acc = acc + t1 + t2 ...` (or `-`), where no term reads `acc` and every term has a range already known, stays within `[entry.lo + n * min(0, sum.lo), entry.hi + n * max(0, sum.hi)]`, where `sum` is the range of the terms added per write, summed over the writes in the body, and `n` is the number of completed turns. A proof for a node inside the body uses `T - 1` completed turns, because the body of the last turn starts after `T - 1` of them; the state after the loop uses `T`. A `while` condition also runs once after the last turn, so it is evaluated with the `T`-turn state too, and a node counts as proven only if every recorded evaluation of it fits. In `cpu_loop`: `T = 16777216`, `sum = [0, 6] + [1, 1]`, so `acc` is within `[0, 117440512]` and both adds of `acc + (i % 7) + 1` are proven.
- A write to `acc` inside a nested loop disqualifies that accumulator: the nested trip counts are not multiplied. The nested accumulator keeps the widened range, so its checks stay.
- Not tracked: parameters, return values, fields, map reads, function calls and `.count()` are the full `Int` range; there is no cross-function analysis. `Number`, `Float` and Decimal are untouched. Division and remainder checks are not changed.

### Which checks can go

Exactly the `Int` `+`, `-`, `*` nodes whose operand intervals make the exact result fit in `[Int.min, Int.max]`. A bound that cannot be proven (a runtime `reps`, a loop written with a counter the compiler cannot see, a nest deeper than the cap below) leaves the checks in place. The analysis gives up in the safe direction: any construct it does not model, or a state that does not settle, means the full `Int` range and the check stays. A proof is recorded only in the final recording pass, never in the passes that search for a settled state.

The `cpu_loop` source has no `(i % 7) + 1` node: it parses as `(acc + (i % 7)) + 1`, and the second add can fire in general (`acc + (i % 7)` can equal `Int.max`). It goes only because of the accumulator bound above. Rust's one check comes from writing the addition in another order, which this design does not do: no reassociation.

### How it runs incrementally

`int_range_query` takes `check_query`'s output and nothing else, so salsa re-runs it only for a module whose typed output changed, the same grain as `layout_decisions_query` and `cpu_promotion_query`. The analysis never reads another function, so a per-function cache is possible later without a redesign. It runs in every build mode, `--no-optimize` included: a removed check speeds the unoptimised build too. The `--kernel` build uses it unchanged; it needs no runtime. On a program with type errors the query returns no proofs.

### Compile-time cost

Each loop level runs the body at most 7 times: up to 4 widening passes, 1 narrowing pass, 1 pass that collects accumulator increments and 1 recording pass. A function with a proof is analysed 2 more times, with loop bounds off and with known limits only, to find what the lint covers. Loops nested deeper than 3 are not searched for a settled state (the written names get the full `Int` range, checks stay). So a function with `n` typed nodes costs at most `7^3 · n = 343 · n` node visits, and `7 · n` for a function with one loop level. Space: O(n) ranges per function, dropped when the function ends; the query's result is the proven-node set and the per-function records.

Budget: at most 1% of a module's compile time. Measured on card #4342, release build, `int_range_query` timed on its own after `check_query`, median of 15 runs, including the extra lint analyses: 2.8 ms on `soa_physics_large` (85 KB, the largest benchmark module) against 2.55 s for `check_query` and 12.5 s for a full `ynz build` (0.02%); 50 µs on `cpu_loop` against a 350 ms `ynz build` (0.014%). Interleaved `ynz build` runs of this branch and a release build of main were within noise of each other (`soa_physics_large` 11.8 to 13.5 s both). The pass stays in every build mode; if a module ever goes over the budget, the pass moves to release builds only.

### Teaching surface

Per the auto-promotion design checklist:

- A stricter or faster form the compiler can prove fits: yes, a plain add where the check cannot fire.
- Codegen promotion: yes. IDE muted hint: no, because there is no typeable explicit form (an unchecked add is not in the language, by decision above). Tier 3 lint: yes, as for the auto-SoA layout, which has the same shape (`array-using-soa-layout`).
- Lint rule `int-overflow-checks-removed` (`registry/features.toml`), one per function, anchored on the first calculation it covers. It fires only for checks that went because of the accumulator bound with a loop limit the compiler knows exactly (a number, or a `let` never reassigned): those are the speed wins a user keeps or loses by how the limit is written, which is what the rule's WHAT INSTEAD tells them. The covered set is the proofs found with every loop bound on a known-limit loop, minus the proofs found with loop bounds off (`BoundMode` in `int_ranges.rs`). A plain counter (`i = i + 1` under `i < 10`), a limit that is only known at run time, and a limit such as `names.count()` fire nothing, because the user can learn nothing from them: `examples/pirates-roster` programs stay free of diagnostics (`integration_sweep`). It is the `IntOverflowChecksRemoved` pass in `crates/ynz-typeck/src/lint/passes/int_overflow_checks_removed.rs`, registered in `builtin_passes()` and fed by `LintAnalyses.int_ranges`; the editor, `ynz build`, `ynz run` and `--json` all get it through `lint_query`. Plain words only, no "interval" or "range analysis" (jargon audit).
- The teaching error when the proof fails: there is none, because the check stays and the program is correct. A failed proof is silent, not an error.
- Overrides: force the check off: omitted, no unchecked mode by decision. Force the check on a proven add: omitted, no observable difference. The one switch is the hidden compiler input `--keep-all-overflow-checks` (`BuildMode.keep_all_overflow_checks`), reached the way `--no-auto-parallel` is. It keeps every check and removes none, and it exists so differential tests can compare both builds; it is not a user feature and is not an environment variable.

### Tests the build carries

- `crates/ynz-driver/tests/int_range_proofs.rs`: a counted loop loses both adds and prints what the checked build prints; a runtime trip count keeps its accumulator checks; an add on a call result that can reach `Int.max` still panics with the same message; proof boundaries at `Int.max` hold exactly where the sum fits; an add in a `while` condition that overflows on the final check still fails loudly.
- `crates/ynz-typeck/tests/int_range_soundness.rs`: a property test over generated straight-line and counted-loop programs against an independent interpreter, checking that every proven node never overflows.
- `crates/ynz-typeck/tests/int_overflow_lints.rs` and `crates/ynz-codegen/tests/int_lint_consumer_seam.rs`: the lint text, one lint per function, and delivery through `codegen_query`.
