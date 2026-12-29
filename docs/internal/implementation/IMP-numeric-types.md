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

**Why `Float` is explicit opt-in**: Performance-sensitive code (graphics, physics, ML) needs binary floats. These developers know they need `Float` and why. Junior developers who don't know the difference default to `Number`, which is correct for 95% of use cases.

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

## `Int` Overflow-Check Removal by Range Proofs (designed, not built)

Decided (Chief, 2026-12-29): an `Int` `+`, `-` or `*` loses its overflow check only where the compiler proves it cannot fire. Every unproven check stays. There is no unchecked mode and no wrapping mode: the panic rule above is unchanged, and `.wrappingAdd()` and its siblings stay the only explicit wrap. A program's output and its panics are the same with or without the proof.

**Why**: `cpu_loop` does two checked adds in `acc + (i % 7) + 1` where careful Rust does one, and checks block LLVM's vectoriser (measured on card #4307).

### Where it lives

One producer, `int_range_query(db, source)` in `ynz-typeck`, a salsa query over `check_query`'s typed module. It returns the set of `Int` `+`, `-`, `*` nodes proven not to overflow, keyed by the node's full span (`start`, `end`). The lhs start alone is not a key: `(a + b) + c` and `a + b` share it. Codegen reads that set in `int_arith_overflow` and never derives a range itself. A node in the set lowers to a plain `add nsw` / `sub nsw` / `mul nsw`; the `nsw` flag is sound because the node is proven, and it lets LLVM's own loop analysis use the fact. A node not in the set lowers exactly as today. The pass sees only expressions whose static type is `Int`; a generic body is not tracked, so its checks stay.

### What is tracked

- A closed interval `[lo, hi]` of `Int` per `Int` local binding at each program point, computed in 128-bit integers so the analysis itself cannot overflow.
- Only a binding that is never lent, captured by a `background` task or otherwise shared, as answered by `effective_ownership.rs`. Anything else is the full `Int` range.
- Expression ranges: literals; `let` bindings never reassigned; `+`, `-`, `*` by interval arithmetic; `x % k` for a constant `k` (the magnitude is below `|k|`, the sign follows `x`); `.count()` of an array, string or `Fixed<T>` (`[0, Int.max]`, exact for a `Fixed` of known length); `Int.min` and `Int.max`. After a check that stays, the result is intersected with the `Int` range, because only the non-panicking path continues.
- Branch refinement: `if` and `while` conditions built from `<`, `<=`, `>`, `>=`, `==`, `!=`, `&&` and `!` narrow the ranges inside the branch.
- Loops: widening to the `Int` bound, then narrowing by the loop condition. This alone proves a counter such as `i` in `while (i < reps) { ... i = i + 1 }`, where `reps` is a never-reassigned `let` (`i` is `[0, reps - 1]` in the body).
- Counted-loop accumulator bound, which interval widening cannot give. A loop has a trip bound `T` when it is `for (x in range(a, b))`, or `while (v < E)` / `while (v <= E)` where `v` has exactly one write in the body (`v = v + k`, constant `k > 0`) and `E` is not written in the loop. Yinz has no `break`, `continue` or compound assignment, so a loop exits only by its condition or `return`, and the bound holds. A binding `acc` whose only writes in the loop are `acc = acc + t1 + t2 ...` (or `-`), where no term reads `acc` and every term has a range already known, stays within `[entry.lo + T * w * min(0, sum.lo), entry.hi + T * w * max(0, sum.hi)]`, where `sum` is the range of the terms added per write and `w` the number of such writes in the body. A write inside a nested counted loop multiplies the nested bounds. In `cpu_loop`: `T = 16777216`, `sum = [0, 6] + [1, 1]`, so `acc` is within `[0, 117440512]` and both adds of `acc + (i % 7) + 1` are proven.
- Not tracked in the first build: parameters, return values, fields, map reads and function calls are the full `Int` range; there is no cross-function analysis. `Number`, `Float` and Decimal are untouched. Division and remainder checks are not changed.

### Which checks can go

Exactly the `Int` `+`, `-`, `*` nodes whose operand intervals make the exact result fit in `[Int.min, Int.max]`. A bound that cannot be proven (a runtime `reps`, a loop written with a counter the compiler cannot see, a nest deeper than the cap below) leaves the checks in place. The analysis gives up in the safe direction: out of budget, or any construct it does not model, means the full `Int` range and the check stays.

The `cpu_loop` source has no `(i % 7) + 1` node: it parses as `(acc + (i % 7)) + 1`, and the second add can fire in general (`acc + (i % 7)` can equal `Int.max`). It goes only because of the accumulator bound above. Rust's one check comes from writing the addition in another order, which this design does not do: no reassociation.

### How it runs incrementally

`int_range_query` takes `check_query`'s output and nothing else, so salsa re-runs it only for a module whose typed output changed, the same grain as `layout_decisions_query` and `cpu_promotion_query`. The analysis never reads another function, so a per-function cache is possible later without a redesign. It runs in every build mode, `--no-optimize` included: it is linear in the function, not whole-program, and a removed check speeds the unoptimised build too. The `--kernel` build uses it unchanged; it needs no runtime.

### Compile-time cost

Time: O(3^d · n) per function, `n` the typed nodes and `d` the loop nesting depth, because each loop body is analysed at most three times (first pass, widening, narrowing). Loops nested deeper than 3, and any function whose visits pass 64 per node, give up (full `Int` range, checks stay), so the worst case is bounded at 27 · n visits. Space: O(n) ranges per function, dropped when the function ends; the query's result is the proven-node set only. Budget, measured in the build card (interleaved `ynz build` runs of this branch against a release build of main, same session): at most 1% of a module's compile time on the benchmark sweep programs and on the largest test module. If it is over, the pass moves to release builds only.

### Teaching surface

Per the auto-promotion design checklist:

- A stricter or faster form the compiler can prove fits: yes, a plain add where the check cannot fire.
- Codegen promotion: yes. IDE muted hint: no, because there is no typeable explicit form (an unchecked add is not in the language, by decision above). Tier 3 lint: yes, as for the auto-SoA layout, which has the same shape (`array-using-soa-layout`).
- Lint rule `int-overflow-checks-removed`, one per function that has at least one removed check, in `registry/features.toml`. A per-add lint would fire on every `i + 1`. Hover: WHAT "`acc + (i % 7)` and 2 other additions in `entrypoint` have no overflow check: the compiler proved they cannot overflow."; WHAT INSTEAD "Nothing to change. The program behaves the same, and an addition that can overflow still stops with an error."; WHY "`acc` stays between 0 and 117440512, because the loop runs at most 16777216 times and adds at most 7 each time." Plain words only, no "interval" or "range analysis" (jargon audit).
- The teaching error when the proof fails: there is none, because the check stays and the program is correct. A failed proof is silent, not an error.
- Overrides: force the check off: omitted, no unchecked mode by decision. Force the check on a proven add: omitted, no observable difference. The one switch is a test-only kill switch, `YNZ_NO_RANGE_PROOFS`, which keeps every check and exists so differential tests can compare both builds; it follows `YNZ_NO_OPTIMIZE`'s precedent and is not a user feature.

### Proof obligations (tests the build must carry)

- An add whose operands can reach `Int.max` still panics with the same message and position.
- A proven add gives the same output as the same program under `YNZ_NO_RANGE_PROOFS`.
- A loop whose bound is a runtime value keeps its checks (compare the IR).
- An accumulator bound is not applied when `acc` is lent or captured, when a term reads `acc`, or when the loop bound `E` is written in the loop.
- A property test over generated straight-line and counted-loop programs: the pruned and the fully checked build agree on output and on panic.
