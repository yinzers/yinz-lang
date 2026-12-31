---
name: "IMP-narrowing"
description: "Design decisions for Yinz's compile-time type narrowing — the flow-sensitive rules table governing when '.value' (Maybe<T>) and 'is' (union) narrowing are granted across control flow."
tags:
  - "yinz-compiler"
created_at: "2026-05-18"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Narrowing — Design Decisions

User spec: [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) (for `.value` narrowing), [`docs/reference/REF-unions.md`](../../reference/REF-unions.md) (for `is` narrowing)

---

## What narrowing is

Narrowing is compile-time tracking of which type a value has been proven to be inside a given block. After the compiler proves a fact about a binding (e.g., "this `Maybe<T>` has a value" or "this `Shape` is a `Circle`"), it widens the binding's type inside the proven block to the narrower form — allowing safe access without explicit casts or runtime checks.

M6 extends M5's narrow subset of narrowing to the full rules table below.

---

## Flow-Sensitive `.value` and `is` Narrowing Rules

Full rules table — every form the compiler tracks in M6.

| Form | Narrowing granted? | Notes |
|---|---|---|
| `if (m.exists()) { m.value }` | YES — `m` is `T` (not `Maybe<T>`) inside then-block | Bread-and-butter case. Shipped in M5. |
| `if (not m.exists()) { ... } else { m.value }` | YES — `m` is `T` inside else-block | Negative form, symmetric. Shipped in M5. |
| `if (m.exists() and other) { m.value }` | YES — `and` propagates flag; both RHS and body see `m` narrowed | Shipped in M5. |
| `if (other and m.exists()) { m.value }` | YES — order doesn't matter for AND | Shipped in M5. |
| `if (m.exists() or other) { m.value }` | **NO** — `or` does NOT propagate single-branch narrowing | See "`or` Non-Propagation Diagnostic" below. M6 adds the locked diagnostic. |
| `if (a.exists() and b.exists()) { a.value; b.value }` | YES — independent flags per binding | Each `Maybe` binding gets its own narrowing fact. |
| `if (m.exists()) { return ... } m.value` | YES — early-return narrowing (M6) | After the `if` block whose then-branch always exits via a recognized exit form, `m` is proven to be `T` for the rest of the enclosing block. |
| `if (m.exists()) { panic("...") } m.value` | **Designed, not built** — only `return` is a recognized exit today | `panic` has no registry entry and the exit check (`return_paths.rs`) counts only `return`. Designed to behave like `return`. |
| `if (m.exists()) { loop { ... } } m.value` | **Designed, not built** — only `return` is a recognized exit today | Designed: only `loop { }` with no `break` counts, because the compiler proves no exit from the body. |
| `if (m.exists()) { someFn() } m.value` | **NO** — non-recognized exit | `someFn()` returning `Nothing` does NOT prove exit. See "recognized-exit set" below. |
| `if (x is Foo) { x.bar }` (x: `Foo or Bar`) | YES — `x` is narrowed to `Foo` inside then-block | Built by the shared analysis below. Also `and` of such checks. |
| `if (not (x is Foo)) { ... } else { x.bar }` | **Not writable** — Yinz has no `else` block | `if (not (x is Foo)) { x.bar }` on a two-variant union narrows `x` to the other variant (built). The early-return form is the next row. |
| `if (not (x is Foo)) { return } x.bar` (x: `Foo or Bar`) | YES — early-return narrows `x` to `Foo` for the rest of the enclosing block (built) | Combines the exit rule (recognized-exit set) with union narrowing: `facts_after_if` returns the condition's `when_false` facts. Same analysis as the row above. |
| `if (m.exists()) { m = newMaybe(); m.value }` | **NO** — reassignment invalidates the narrowing flag | Any assignment to `m` clears the fact. |
| `if (x is Foo) { x = other; x.bar }` (x: `Foo or Bar`) | **Depends on `other`** — `x` holds what the assignment stored from there on. A `Foo or Bar` value: `x` is the declared union again, so `x.bar` is a compile error. A plain `Bar` value: `x` is a `Bar` (`x.bar` compiles, `x.foo` is refused with an error that marks the assignment). After an `if`, `match` or loop in which some path assigned `x`, `x` is the declared union again, and so is a loop's top and its end | A value is not narrowed by the check once it is replaced. The facts live on the binding's scope entry (`ScopeEntry::held`), so the scope's branch joins carry them. A join keeps a fact only when every path reaching it still holds it, as set before the branch. A loop body that assigns `x` widens it before the loop starts, so the loop's top and the pass after the back edge agree. Codegen follows typeck's recorded answers (`TypedModule::union_flow`). The pattern `current = next` as the last use of `x` stays valid. |
| `if (m.exists()) { mutatingFn(m.lend); m.value }` | **NO** — `lend` call invalidates | Passing `m` as `lend self` may invalidate the field backing the exists check. Conservative: the compiler always invalidates on `lend`. |
| `if (m.exists()) { immutableFn(m.share); m.value }` | YES — `share` does NOT invalidate | Read-only access cannot change whether `m` has a value. |
| `if (m.exists()) { () => m.value }` | **NO** — closures don't carry narrowing flags | Forward-defensive. Closures ship v0.3+; this rule is documented here to prevent drift when closures land. |
| `if (x is Foo) { ... }` where `x` is already known to be a `Foo` (declared as a non-union `Foo`, or narrowed by an earlier check, `is` arm or assignment) | **Built** — compiles, and the lint `prefer-no-redundant-is` (suggestion tier) says the check is always true | `check_is_expr` accepts the check when `narrow::check_is_always_true(scrutinee type, variant)`; the lint pass reads the same function over `expr_types`, so the two cannot disagree. The check compiles to `true` and the binding keeps what it already held. An `is Bar` on a non-union `Foo` is still a compile error (always false). The `is Foo =>` arm pattern on a non-union is still a compile error. |
| `m.value` with no surrounding proof | **NO** — compile error | Base case. Suggests `.exists()` check or `.or(default)`. |

---

## Recognized-Exit Set for Early-Return Narrowing

**Built:** only `return` counts as a recognized exit for early-return narrowing (`crates/ynz-typeck/src/return_paths.rs`):

1. `return <expr>` — explicit return with a value
2. `return` — bare return (in a `Nothing`-returning function)

**Designed, not built** (they are meant to join the set; today they do not count):

3. `panic(msg)` — diverges; never returns
4. `loop { /* body with no `break` */ }` — infinite loop; never exits

**NOT in the recognized-exit set** (even if the user "knows" the function diverges):
- `someFn()` — any user function returning `Nothing`; the typeck cannot prove it diverges
- `print(...)`, logging calls, any side-effect-only call
- `if (condition) { return }` — conditional return; the condition may be false

Rationale: the compiler can only prove divergence for constructs whose semantics are statically obvious. Adding a "function marked `#[diverges]`" annotation is a possible v0.2+ extension; for v0.1, the conservative set is the safe choice.

**Diagnostic when a user expects narrowing from a non-recognized exit**:

> **WHAT**: `.value` is not safe here. The `if` block on line N exits via `someFn()`, which the compiler cannot prove always diverges.
>
> **WHAT INSTEAD**: Use a recognized exit form in the if block:
>   1. `if (not m.exists()) { return }` — bare return
>   or restructure to: `if (m.exists()) { use(m.value) }`
>
> **WHY**: Only `return` is proven to never continue past the if-block. Other calls — even ones returning `Nothing` — might return normally, leaving `m` still possibly-none in the tail.

---

## `or` Non-Propagation Diagnostic (LOCKED exact wording)

When a user writes `if (m.exists() or other) { m.value }`, the compiler rejects with:

> **WHAT**: `.value` is not safe here. The narrowing on `m` from `m.exists()` doesn't carry into this block because `or` only narrows when BOTH operands prove the same fact.
>
> **WHAT INSTEAD**: Pick one of:
>   1. `if (m.exists()) { ... use(m.value) ... }` — narrow before the body.
>   2. `let safe = m.or(defaultValue); use(safe)` — handle the `none` case with a fallback.
>   3. If the other condition is a separate concern, split into two `if`s.
>
> **WHY**: `or` is true when EITHER operand is true. If `other` is true and `m.exists()` is false, the body still runs but `m` is `none` — accessing `m.value` would crash. The compiler enforces this even when you "know" both will be true together, because the safety check costs nothing and the bug class costs a lot.

This is the most common narrowing rule users get wrong. The diagnostic is the teaching surface for it.

---

## `and` Propagation — Both Directions

`if (cond1 and cond2) { body }`:
- Narrowings from `cond1` are visible when checking `cond2` (left-to-right short-circuit).
- Narrowings from both `cond1` and `cond2` are visible inside `body`.
- Order `(cond2 and cond1)` is symmetric — both facts still land in `body`.

`or` propagation: ONLY when both operands independently prove the SAME narrowing fact does the fact enter `body`. This is extremely rare in practice (e.g., `if (x is Foo or x is Foo)` — a tautology). In practice, `or` never propagates.

---

## Reassignment Invalidation

Any assignment `m = expr` inside a block clears all narrowing facts about `m`. The compiler treats reassignment conservatively — even if `expr` has type `Maybe<T>` that is provably non-none, the existing fact is cleared and `m` goes back to requiring a new proof.

Rationale: tracking the provenance of every assignment would require alias analysis well beyond v0.1 scope. The conservative rule is safe and catches real bugs.

---

## Nested Early-Return — Scoping Rule

Only the OUTERMOST if-block's exit contributes a narrowing fact to the enclosing block's tail:

```ynz
function example(m: Maybe<Int>) -> Int {
  if (not m.exists()) {               // outer if — recognized exit path
    if (someCondition()) { return -99 }  // inner if — does NOT add narrowing to outer tail
    return -1                      // outer if exits here
  }
  return m.value                   // safe: outer if always exits on not m.exists()
}
```

Inner if-blocks' exits do NOT propagate narrowing facts out of their containing block to the enclosing block's tail. The outer if block is what the early-return analysis walks.

---

## `is` Namespace Resolution

`is TypeName` looks up `TypeName` in the types-only namespace. A same-name binding in the values namespace does NOT shadow the type lookup:

```ynz
let Circle = 5         // binding in values namespace
if (shape) {
  is Circle => ...     // looks up Circle type — finds the Circle shape, not the binding
}
```

The binding `Circle` remains legal elsewhere in expression position; the `is` arm sees only the type.

---

## Closure Non-Propagation (Forward-Defensive)

Closures do not inherit narrowing flags from the enclosing scope. This is a conservative rule for when closures ship (v0.3+):

```ynz
if (m.exists()) {
  let f = () => m.value    // compile error even in M6: closure doesn't carry the flag
}
```

Documented here so the narrowing engine's architecture is closure-aware from M6 onward. No test fires in M6 (closures aren't runnable); the rule prevents the engine from being designed in a way that would silently allow this when closures land.

---

## IDE Muted Hints (v0.2 LSP obligation)

The narrowing analysis produces two informational annotations for the v0.2 LSP to surface:

1. Inside `if (x is Foo) { ... }`, hover on `x` shows: `narrowed to Foo (because of is-check on line N)` — INFORMATIONAL category (per [`.claude/rules/inference.md`](../../../.claude/rules/inference.md); no typeable equivalent; comment-style annotation).

2. Inside `if (m.exists()) { return ... } m.value`, hover on the post-if `m.value` shows: `narrowed via early-return on line N` — INFORMATIONAL.

These hints are not emitted in M6 (LSP is v0.2 work). M6 only builds the typeck infrastructure; v0.2 surfaces it. This document records the v0.2 obligation so it isn't forgotten.

---

## M7 — Errors-Capable Narrowing Rules

M7 extends the narrowing table with `errors`-capable values (parallel to `Maybe<T>`). These use the same `NarrowingTable` infrastructure as M6 — a new "errors-capable" fact per binding.

| Form | Narrowing granted? | Notes |
|---|---|---|
| `if (e.failed()) { e.message }` | YES — inside then-block, `e` is narrowed to "failed" state; `.message` / `.suggestions` / `.trace` / `.source` accessible | Bread-and-butter case. |
| `if (not e.failed()) { ... } else { e.message }` | YES — `e` is narrowed to "failed" state in else-block | Negative form. |
| `if (e.failed()) { return ... } use(e)` | YES — early-return narrowing: after the if, `e` is narrowed to its success type | Same early-return machinery as `Maybe<T>`. |
| `if (e.failed()) { panic(...) } use(e)` | **Designed, not built** — only `return` is a recognized exit today | Parallel to `Maybe<T>` rule; see the recognized-exit set above. |
| `let result = e; result.failed()` | YES for `result` (not `e`) — the narrowing tracks the binding | Assignment to a new binding re-tracks. |
| `use(e)` without prior `.failed()` check (inside `errors` fn) | AUTO-PROPAGATION — compiler emits early return at this point; `e` is narrowed to success type after | The "eager feel" of the hybrid model. |
| `use(e)` without prior `.failed()` check (outside `errors` fn) | COMPILE ERROR — must handle | Forces `.or()`, `.failed()` check, or caller `errors`. |
| `if (e.failed()) { ... }` AFTER `use(e)` | **Designed, not built** — designed as a COMPILE ERROR, "check-after-use"; no diagnostic is emitted today | `e` was already narrowed to success type at `use(e)`; `.failed()` no longer applies. The checker records the propagated binding (`errors_consumed` in `check.rs`) but never reads it to report. |
| `e.message` without `.failed()` check in scope | COMPILE ERROR — `.message` requires "failed" narrowing proof | Access to `.message`/`.suggestions`/`.trace`/`.source` gated by narrowing. |
| `if (e.failed() and other) { e.message }` | YES — `and` propagates; inside body both facts hold | Same as `Maybe<T>` `and` rule. |
| `if (e.failed() or other) { e.message }` | **NO** — `or` does NOT propagate single-branch narrowing | Same as `Maybe<T>` `or` rule. Same diagnostic wording adapted for `errors`. |
| `e = newResult; use(e)` | AUTO-PROPAGATION tracks the new binding | Reassignment resets the narrowing fact for `e`. |
| `if (e.failed()) { mutatingFn(e.lend); e.message }` | **NO** — `lend` call invalidates the fact | Same rule as `Maybe<T>`. |
| `if (e.failed()) { readFn(e.share); e.message }` | YES — `share` does NOT invalidate | Same rule as `Maybe<T>`. |
| `for x in fallibleIter` (inside `errors` fn; `FallibleIterable` is designed, not built) | AUTO-PROPAGATION per step — each step's failure auto-propagates to caller | `FallibleIterable` for-loop is syntactic sugar over `errors`-capable `next()` calls. |
| `for x in fallibleIter` (outside `errors` fn without adapter) | COMPILE ERROR — fallible for-loop in non-errors context | Must use `.orSkipFailures()` / `.withErrors()` adapter OR mark caller `errors`. |

**Parallel to `Maybe<T>`:** the errors-capable narrowing is the same machinery, second flavor. The `NarrowingTable` stores a fact-per-binding; for `Maybe<T>` the fact is "exists"; for `errors`-capable the fact is "not-failed (success) / failed / unknown (pre-check)". The early-return narrowing algorithm is identical — only the fact type changes.

**"Check-after-use" diagnostic (designed wording; not emitted today):**

> **WHAT**: `.failed()` cannot be called here. The binding `raw` was first used as a plain value on line N (in `parseConfig(raw)`). After that first use, the compiler treated `raw` as its success type.
>
> **WHAT INSTEAD**: Move the `.failed()` check above the first use:
> ```ynz
> let raw = readFile(`config.txt`)
> if (raw.failed()) { return Config.default() }
> let parsed = parseConfig(raw)
> ```
>
> **WHY**: When you passed `raw` to `parseConfig()` without checking first, the compiler inserted auto-propagation at that point. Auto-propagation means: "if it failed, return the error to my caller." After that happens, `raw` is treated as a plain string — there's nothing left to check.

---

## Shared Flow Analysis — "What Is Known After This Condition" (union facts)

**Status: the `if` body form, narrowing after an early return, and the right operand of `and` and `or` are built (`crates/ynz-typeck/src/narrow.rs`).** One pure analysis in `crates/ynz-typeck/src/narrow.rs` answers what a condition proves, and what an `if` proves for the code after it. Union narrowing consumes it; the flow lint rules (dead code, code after `return`, always-false condition, ignored `.failed()`) read the same answers. `.exists()` and `.failed()` keep their own paths today and are not moved onto it. It replaces nothing built: the `is Foo =>` arm, the `if` forms and an assignment all set the same per-binding fact (`Held`).

### Interface

```rust
pub enum VariantFact { OneOf(BTreeSet<String>), NoneOf(BTreeSet<String>) }   // what is known about one binding
pub struct Known { /* binding name -> VariantFact, at most one entry per binding */ }
pub struct ConditionFacts { pub when_true: Known, pub when_false: Known }

pub fn facts_of_condition(cond: &Expr) -> ConditionFacts;
pub fn facts_after_if(cond: &Expr, body: &Block) -> Known;          // facts for the code after the `if`
pub enum Held { Declared, Variant { name: String, since: Option<SourceSpan> } }   // what a binding holds right now
impl Held { pub fn after_check(v: &str) -> Held; pub fn after_assignment(declared: &Type, assigned: &Type, at: &SourceSpan) -> Held; pub fn joined<'a>(before: &Held, paths: impl IntoIterator<Item = &'a Held>) -> Held; }
pub fn assigned_names(body: &Block) -> BTreeSet<String>;           // names a loop body can change
pub struct UnionFlow { assigned_variant, widened_before, widened_after }   // typeck's answers codegen follows
impl Known {
    pub fn remaining(&self, name: &str, variants: &[String]) -> Remaining;      // Empty | One(v) | Many(vs)
    pub fn narrowed_variants(&self, union_of: impl FnMut(&str) -> Option<UnionView>) -> Vec<(String, String)>;
}
```

- **The facts, per binding.** `OneOf(set)` means the binding holds one of `set`; `NoneOf(set)` means it holds none of `set`. `x is V` gives `OneOf({V})`, so a contradiction is `OneOf({})`. Only a plain identifier scrutinee gets a fact, the same limit `is` arms have (`simple_ident_name`).
- **Conditions.** `x is V`: true gives `OneOf({V})`, false gives `NoneOf({V})`. `x is A or B` (designed, [`IMP-unions.md`](IMP-unions.md) "`or` in a type position"): true gives `OneOf({A, B})`, false gives `NoneOf({A, B})`, the same facts `(x is A) or (x is B)` already gives, so the set algebra below is unchanged. `not c` swaps the two sides. `a and b`: true is both sides' facts combined; false keeps only what both sides' false facts agree on. `a or b`: the mirror image. Any other condition proves nothing.
- **After an `if`.** `facts_after_if` returns `when_false` when the body always exits (the recognized-exit set, `return_paths.rs`), and nothing otherwise, because a body that can fall through leaves the condition undecided.
- **For the lint rules.** `remaining` resolves a fact against the union's variants: a condition whose `remaining` set is empty or one variant is decided (always false, always true), which is the always-false-condition rule. The dead-code and code-after-`return` rules read `facts_after_if` plus the exit check; none of them needs more than the table above.
- **Reassignment and shadowing.** A fact is the binding's `held` field (`narrow::Held`: `Declared`, or `Variant { name, since }`), stored on its `ScopeEntry`, so a `let` that reuses the name is another entry and never inherits it. `check_assign` sets `held` from the stored value's type (`Held::after_assignment`): a plain value of one of the union's shape variants gives `Variant`, anything else (a union value, a value of no variant of this union) gives `Declared`. Storing a plain variant into a union binding is allowed for that reason (`let` already allows it). `since` is the assignment, which the field-read error marks (`report_field_of_assigned_variant`). Branch joins reuse `Scope::begin_branches`/`end_arm`/`end_branches`: every arm starts from the state before the branch, and the join keeps a fact only when every path reaching it holds exactly what held before the branch (`Held::joined`); otherwise the binding is `Declared`. A join never invents a variant. A loop's head is decided before its condition: every name the body assigns (`narrow::assigned_names`, a syntactic scan of the body) that holds a variant is set to `Declared` first (`Scope::widen_held_for_loop`), which is the merge of its state on entry and on every back edge, kept sound by assuming a back edge may carry any value. A body that stores the same variant it entered with therefore loses it too. That is a precision loss only, and it needs no second pass over the body.

### Consumers

- **Typeck (`check_stmt_if`, `check_stmt_match`, `check_stmts`).** `narrowed_variants` over `when_true` gives the `(binding, variant)` pairs; `check_branch_body_narrowed` sets each as `held` inside the arm, so the arm's end and the join (see above) undo it. `check_stmts` sets `facts_after_if` right after an `if` statement for the rest of the block, and the enclosing branch's join undoes it. The right operand of `and` and `or` swaps `held` for the operand only (`Scope::swap_held_for_expression`). A variant name that is not in the union is rejected by `check_is_expr` before any fact applies.
- **Codegen.** `x is V` lowers to the tag compare the arms use (`union_tag_is_variant`, shared with both arm lowerings). `lower_stmt_if` and the state-machine `Stmt::If` call `narrow_union_local_to_variant` for each pair on entry to the body and `restore_narrowed_local` after it. Typeck and codegen call the same `narrowed_variants` over the same condition, so they cannot disagree. A suspending function re-derives the payload after a `wait` through `renarrow_union_locals`, which already walks every active narrowing. After the `if` statement, both `if` handlers call `narrow_after_if` with `facts_after_if`. That narrowing has no close site of its own: the enclosing statement's locals restore puts the binding back on its envelope slot, and `live_narrowings` skips an entry whose binding no longer points at its narrowed slot (every reader of `narrowed_unions` goes through it; `restore_narrowed_local` removes by slot identity). A plain `match` arm and `else` take a locals snapshot, so a narrowing made in one arm never reaches the next. **Flow records.** Typeck records three things in `TypedModule::union_flow` and codegen applies them without recomputing: the assignments after which the binding holds a known variant (`assigned_variant`, keyed by the statement), the bindings a loop widens before its head (`widened_before`), and the bindings an `if`, `match` or loop join widens (`widened_after`). Codegen restores its locals at the end of every compound statement; `union_flow_widen_after` then puts the binding back on its envelope slot where typeck says it is the declared union again. After an assignment, `union_flow_after_assignment` re-derives the payload pointer into the binding's narrowed slot (or makes one) when a variant is recorded, and the binding is on its envelope slot otherwise. A crossing local is flushed from its envelope slot (`reload_slot`), never from the payload slot.
- **Condition forms narrowed.** `x is V`, `not (x is V)`, and any `and` of them (the body sees every fact). `not (x is V)` narrows to the one variant left when the union has two shape variants and no other kind of variant; `or` narrows only when both sides prove the same variant. The right operand of `a and b` is checked with `a`'s `when_true` facts and the right operand of `a or b` with `a`'s `when_false` facts, in typeck (`infer_expr`, `BinOp`) and in codegen (`lower_short_circuit`, around the right operand's block only), so `x is V and x.field > 0` reads `V`'s field.
- **Parser.** `is` is a binary operator at equality precedence (`IS_CHECK_BP`, shared with the formatter), so `not (x is V)` and `a and x is V` parse.

### Cost

- **Compile time:** O(size of the condition) per `if`, run inside the existing per-module typeck pass: no new pass, nothing runs for a function whose `if` conditions hold no `is`, and an unchanged module is not re-checked (the typeck query is already incremental). `facts_of_condition` allocates at most one small entry per binding named in the condition. The right-operand narrowing runs it on the left operand of every `and` and `or`, so a chain of n operands costs O(n²) node visits in the worst case (the left operand of the outermost `and` holds the other n-1); a realistic condition has a handful of operands. The loop pre-scan is O(size of the loop body) per loop and, at a nested loop, repeats once per enclosing loop (O(d * body) for depth d). Each assignment and each join costs O(names changed), so the whole flow stays inside the one typeck pass.
- **Run time:** a tag load and compare (the same two instructions an `is` arm emits) plus, inside the narrowed region, the payload-pointer load an arm emits. The generated code for `if (x is V) { body }` equals the arm form `if (x) { is V => { body } else => {} }`.
- **`--kernel`:** needs no runtime; the tag compare and the payload load are plain loads, as for the arm.
- **Registry:** no new keyword (`is` exists), no feature-registry entry.

### Auto-promotion checklist

- **Stricter or faster form the compiler can prove fits:** no. The condition form is another way to write the proof the arm form already expresses; both produce the same code.
- **Surfaces:** none. There is no promotion, so no IDE hint or Tier 3 lint applies.
- **Teaching error when the proof fails:** the existing "`Circle or Square` values do not have fields" error, and the `is` errors `check_is_expr` already gives (a name that is not a variant, `is` of a different type on a non-union). An `is` the value already satisfies is accepted and linted (`prefer-no-redundant-is`).
- **Overrides:** force the narrowing off: not offered, because reading the whole union is the un-narrowed code. Force it on where the compiler declines (an `or` that proves nothing, a non-identifier scrutinee): not possible, since the compiler cannot manufacture the proof; the user writes an `is` arm or re-checks.

### Not covered

- `NoneOf` narrowing in a union of three or more shape variants, and in a union that holds a variant that is not a shape.

---

## Cross-References

- [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) — user-facing `.value` narrowing surface
- [`docs/reference/REF-unions.md`](../../reference/REF-unions.md) — user-facing `is` narrowing surface
- [`docs/internal/implementation/IMP-maybe.md`](IMP-maybe.md) — M5's narrow-subset rules table (M6 extends it)
- [`docs/internal/implementation/IMP-unions.md`](IMP-unions.md) — union type layout and exact-type-match rule
- [`docs/internal/implementation/IMP-options.md`](IMP-options.md) — options type multi-case (exhaustiveness, not narrowing)
- [`docs/internal/implementation/IMP-control-flow.md`](IMP-control-flow.md) — early-return path analysis (M3's `return_paths.rs` is the substrate M6 extends)
- [`.claude/rules/inference.md`](../../../.claude/rules/inference.md) — muted-hint protocol for the v0.2 LSP surfaces
- `crates/ynz-typeck/src/narrow.rs` — the shared flow analysis (built; `.exists()`/`.failed()` narrowing lives in `check.rs` today)
- `crates/ynz-typeck/src/return_paths.rs` — return-path analysis (M3 substrate, extended in M6)
