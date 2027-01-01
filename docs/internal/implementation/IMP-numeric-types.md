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
- Branch refinement: `if` and `while` conditions built from `<`, `<=`, `>`, `>=`, `==`, `!=`, `and` and `not` narrow the ranges inside the branch. A branch that cannot be reached is dropped from the join.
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

---

## `Int` Accumulation Loops: One Batched Overflow Check (v0.3-M9, card #4382)

Decided (Chief, 2026-12-29, option B): a pure `Int` accumulation loop over a struct-of-arrays `Array` proves before it runs that no add in it can overflow, adds without per-add checks, and tests once after the loop. If the proof fails, the original checked loop runs from the saved start state, so every panic keeps its message and source location. No check is removed: the panic rule of `Int` above is unchanged, and so is the range-proof rule of the previous section. Tested on spike #4343 (the other forms are in the commit that wrote this section): a per-add flag, or removing the checks alone, does not vectorise; the method below does.

**Why**: one `sadd.with.overflow` and branch per add keep LLVM's vectoriser out of the loop. `soa_physics_large` is `acc = acc + p.x + p.y` over 1024 elements; the batched form reaches 0.40x of main's time before #4344 and 0.69x of the time with #4344's read change (spike session 1, interleaved, load 21 to 25, ratios only).

### Which loops qualify

All of these, decided by one producer (below), never by codegen:

- A plain `for (x in array)` over a binding of type `Array<Shape>` that codegen lays out as struct-of-arrays (`LayoutKind::Soa`, `layout_decisions_query`). Other layouts decline: the spike measured the method only where each field is a contiguous run, and the batched form without vector code was slower than main (`flag_defer` 38.0 ms against 33.2 ms). An `Array<Int>` and an array of structs stay as built today until a measurement says otherwise.
- The body holds only assignments `acc = acc + t1 - t2 ...` to `Int` locals, recognised by `accumulator_spine` of `int_ranges.rs`: `acc` is the leftmost operand and appears in no term. At least one assignment.
- Every term is a leaf: an `Int` literal, a field of the loop variable whose type is `Int`, or an `Int` local that the body never assigns. A term with its own `+`, `-` or `*`, a call, an index, an `if`, a write to an element or a nested loop declines the whole loop.
- The loop is lowered by the plain `for` path. The state-machine path (a function that waits) declines.
- At least one of the loop's accumulation nodes is not in `IntRangeFacts::is_proven`. A node that #4342 proved is already a plain `add nsw` and LLVM vectorises that loop today, so nothing is batched.

### The proof

Let `N` be the iteration count (`array.count()`, read once before the loop) times the number of terms in the body, summed over all its assignments. `bits = 64 - ctlz(N)`, so `N < 2^bits`. `K = 62 - bits`. If `K < 0` the proof fails. All of this is integer arithmetic on 64-bit values; no 128-bit value is needed.

1. **Before the loop**: save every accumulator's start value `acc0` and the preemption budget; compute `bound = 1 << K`; let `largest_start` be the largest `|acc0|` (unsigned, so `Int.min` is `2^63`). When `K < 0` or `largest_start > 2^62` the proof cannot hold, and the loop goes straight to the replay below without running the batched body.
2. **In the loop**: for each term `t`, compute `shifted = t + bound` with a wrapping add, `seen = seen | shifted`, and add `t` to (or subtract it from) `acc` with a wrapping add. No `nsw` flag: the proof is only known after the loop, and a flagged add that overflowed would be poison in the vector code.
3. **After the loop**: the proof holds when `seen >> (K + 1) == 0` (unsigned shift).

Why it is sound. `shifted` is a non-negative number below `2^(K+1)` exactly when `-2^K <= t < 2^K`; any `t` outside that range, including one where `t + bound` wraps, sets a bit at `K+1` or above, because a wrapped sum has the top bit set. So every term has `|t| <= 2^K`. Every partial sum of any accumulator is `acc0` plus at most `N` terms, so its magnitude is below `2^62 + N * 2^K < 2^62 + 2^(bits+K) = 2^63`. No add, in any order, overflowed, so the wrapping result is the exact result, and every add the checked loop would have done passes its check. Subtraction uses `-t`, with the same bound.

### Fallback replay

- When the proof fails, codegen restores each accumulator and the preemption budget from the saved values and runs the original, checked loop body (the same lowering that runs today, with its own spans) from the start. The first overflow panics with the message and source offset main gives; a loop whose terms cancel, or whose proof failed only because a term was large, finishes with the exact checked result.
- The replay is safe because a qualifying body writes only the accumulators it saved: no call, no element write, no output, no allocation.
- Restoring the budget keeps the replayed loop's preemption ticks equal to a single run.
- The cost of a failed proof is one extra pass over the loop, and a loop over 65 or more elements (the SoA threshold) spends the proof's few instructions once per run of the loop, not once per element.

### Where it lives

- **One producer, `crates/ynz-typeck/src/int_loop_batching.rs`, a new file**: one concern, recognising qualifying loops. It calls `accumulator_spine` and the typed expression types that `int_ranges.rs` already uses (`accumulator_spine` is public), takes the proven-node set of `int_ranges.rs` for the proven-node test, `LayoutDecisions` for the SoA test and the pausing set (`cpu_promotion_query`'s `pausing`, the set codegen routes to the state-machine path) for the wait test, and returns the batchable loops keyed by the loop statement's full span, each with its array name, accumulator names, term count and loop header span. It builds no interval of its own: the proof is the runtime test above, and the only static fact it reads is "this node is proven".
- **Same switch and same lifetime as #4342**: the result sits in `IntRangeFacts` (one more field, built by the same `int_range_query`), so `--keep-all-overflow-checks` and a module with type errors both give an empty set with no new flag, and the differential tests compare the batched and the plain build with the switch that exists. `int_range_query` then reads `layout_decisions_query` and `cpu_promotion_query`, so a layout or promotion change re-runs it.
- **One consumer**: `lower_stmt_for` in `crates/ynz-codegen/src/emit.rs` asks `IntRangeFacts` whether the loop is batchable, and lowers it through a new module `crates/ynz-codegen/src/int_loop_batching.rs`, not inside `emit.rs`. It re-checks only that its binding has an SoA decision and returns an error naming the loop when the producer and the layout disagree. It never decides whether a loop qualifies; it calls the same `accumulator_spine` only to read the terms in order, and returns an error when that disagrees with the producer.

### How it fits #4344 (SoA loop element read)

#4344 (PR #217) makes the element read of every `for (x in array)` over an SoA array skip the capacity compare, because the loop already bounds its index by the header length and an admitted array's length equals its capacity (`IMP-collections.md`, "Element reads: the loop's own bound replaces the capacity check"). The spike had to add its own `count <= capacity` test with a fallback loop to get the same read; with #4344 in, this design adds no capacity test and needs no second copy of the loop for it. With the capacity compare in place the loop does not vectorise even with unchecked adds (spike: no `vector.body`), so Stage 2 starts from main after #217 lands. The spike measured the two changes together as 0.40x of the pre-#4344 time; #4344 alone is 0.60x, so this change is the rest, 0.69x of the time with #4344.

### Not handled

Terms with `+`, `-` or `*` inside them, multiplication (it needs the overflow intrinsic and does not vectorise), calls, `if`, element writes, nested loops, `while` and `for (i in range(...))` loops (the last two are #4342's, where a known trip count removes the checks outright), arrays of structs and `Array<Int>`, and loops in a function that waits.

### Teaching surface

Per the auto-promotion design checklist:

- A stricter or faster form the compiler can prove fits: yes, the batched check.
- Codegen promotion: yes. IDE muted hint: no, because no source form says "check once after the loop". Tier 3 lint: yes, because the loop's shape decides whether the user gets the speed, and the user can keep it.
- Lint rule `int-loop-checks-batched` (`registry/features.toml`), one per loop, anchored on the loop header (`for (x in list`). WHAT: the compiler checks the loop over the list once after the loop, not on every addition. WHAT INSTEAD: nothing is needed; to keep it, keep the loop to additions and subtractions of the element's fields and of values the loop does not change. WHY: a check on every addition stops the processor from adding several elements at once, and the single check after the loop gives the same panic. It is an `IntLoopChecksBatched` pass beside `IntOverflowChecksRemoved`, fed by the producer's result through `LintAnalyses`. Plain words only (jargon audit). The name follows `int-overflow-checks-removed`, not the `prefer-X-when-Y` pattern, because the user is told what happened and not what to write.
- The teaching error when the proof fails: there is none. A failed proof is a runtime event that falls back to the checked loop, and the program is correct either way.
- Overrides: force the batched form on a loop that declines: omitted, the loop would not be correct or would not vectorise. Force the plain checked form: omitted, no observable difference except speed; `--keep-all-overflow-checks` does it for the differential tests only.

### Tests the build carries

- `crates/ynz-driver/tests/int_loop_batching.rs`: positive and negative overflow, terms that cancel (with and without an overflow before they cancel), overflow at an intermediate step with a final sum that fits, and large and `Int.min` start values. Each compares the batched build with the `--keep-all-overflow-checks` build on stdout, stderr (message and source place) and exit code, at both optimisation levels, and asserts the batched build holds the `batch_fast` block; each fails with the producer's set emptied. The optimised IR of `soa_physics_large` holds a `vector.body` and the checked build holds none.
- `crates/ynz-typeck/tests/int_loop_batching_qualify.rs`: each decline in "Which loops qualify" and "Not handled".
- `crates/ynz-typeck/tests/int_loop_batching_lints.rs` and `crates/ynz-codegen/tests/int_lint_consumer_seam.rs`: the lint text, one lint per loop, and delivery through `codegen_query`.
- `crates/ynz-driver/benches/sweep/sweep.sh`, interleaved in one session, reports ratios against main: `soa_physics_large` faster, nothing else slower beyond noise, outputs identical.

---

## `Number` Counters Held as `Int` (deferred; card #4447)

Deferred: no codegen promotion and no lint `prefer-int-when-whole-number` (the old `use-int-for-whole-numbers`) ship in v0.4. Trigger: the range analysis (`int_ranges.rs`) tracks a `Number` binding and gives a loop over a list a trip bound. Tested on card #4447: a `Number` counter costs about 24 times an `Int` counter on the same loop, so the form is worth having once it can be proven.

**What would qualify**: a `let name: Number = 0.0` (an `Int` literal is not accepted by a `Number`, so a whole `Number` is written with `.0`) whose every write is a whole-number literal or `name = name + 1.0` / `name - 1.0`, and whose range the analysis proves inside `Int`. `Number` does not overflow below 10^34 and `Int` stops the task past 9.2 x 10^18, so only a proof of range keeps the program's behavior.

**Why it is not built**:
- The proof does not exist. `int_range_query` tracks `Int` only ("Not tracked: ... `Number`"), and it proves a counter only under a loop whose limit is a number or a never-changed `let`; a loop over a list or a `.count()` is the full `Int` range. A `Number` counter in a loop over a list, the common shape, would never qualify.
- A proof that needs the typed module cannot feed the checker's promotion hook, which runs before typing (`promoted_array_lets` is a plain walk for that reason). The promotion would need a second pass over the module for the functions that have a candidate.
- The explicit `Int` form prints differently: `print` of a `Number` writes `150000000.0`, of an `Int` `150000000`. A promoted binding would have to convert at every print and call, and the lint's rewrite would change the program's output, so the lint would not teach the form the compiler emitted.

**When built**, the surfaces are codegen promotion, a muted Replacement hint on the `Number` keyword (an `Int` annotation is typeable) and the Tier 3 lint, all reading one plan function.
