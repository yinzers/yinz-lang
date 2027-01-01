---
name: "IMP-narrowing"
description: "Design decisions for what the compiler knows after a check: the flow-sensitive rules table governing when '.value' (Maybe<T>) and 'is' (union) checks prove a type across control flow."
tags:
  - "yinz-compiler"
created_at: "2026-05-18"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Proofs After a Check — Design Decisions

User spec: [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) (for `.value`), [`docs/reference/REF-unions.md`](../../reference/REF-unions.md) (for `is`)

---

## What a check proves

The compiler tracks, at compile time, what a check has proved about a binding inside a block. After it proves a fact (for example "this `Maybe<T>` has a value" or "this `Shape` is a `Circle`"), the binding has the more specific type inside that block. Code in the block reads the value with no cast and no runtime check.

---

## Flow-sensitive `.value` and `is` rules

Every form the compiler tracks:

| Form | Proof granted? | Notes |
|---|---|---|
| `if (m.exists()) { m.value }` | YES: `m` is `T` (not `Maybe<T>`) inside the body | Bread-and-butter case. |
| `if (m.exists() and other) { m.value }` | YES: `and` carries the proof into its right side and the body | |
| `if (other and m.exists()) { m.value }` | YES: order does not matter for `and` | |
| `if (m.exists() or other) { m.value }` | **NO**: `or` proves nothing about one side | See "`or` Diagnostic" below. |
| `if (a.exists() and b.exists()) { a.value; b.value }` | YES: each `Maybe` binding gets its own proof | |
| `if (not m.exists()) { return ... }` then `m.value` | YES: the body always exits, so the rest of the enclosing block knows `m` exists | After the `if` whose body always ends in a recognized exit, `m` is `T` for the rest of the enclosing block. |
| `if (m.exists()) { return ... }` then `m.value` | **NO**: the body exits when `m` exists, so the code after it may hold a `none` | |
| `if (m.exists()) { someFn() }` then `m.value` | **NO**: not a recognized exit | `someFn()` returning `Nothing` does not prove an exit. See "Recognized exit" below. |
| `if (x is Foo) { x.bar }` (x: `Foo or Bar`) | YES: `x` is `Foo` inside the body | Also an `and` of such checks. |
| `if (not (x is Foo)) { x.bar }` on a two-variant union | YES: `x` is the other variant | Built. |
| `if (not (x is Foo)) { return }` then `x.bar` (x: `Foo or Bar`) | YES: `x` is `Foo` for the rest of the enclosing block | Combines the exit rule with union checks: `facts_after_if` returns the condition's `when_false` facts. |
| `if (m.exists()) { m = newMaybe(); m.value }` | **NO**: an assignment clears the proof | Any assignment to `m` clears the fact. |
| `if (x is Foo) { x = other; x.bar }` (x: `Foo or Bar`) | **Depends on `other`**: `x` holds what the assignment stored from there on. A `Foo or Bar` value: `x` is the declared union again, so `x.bar` is a compile error. A plain `Bar` value: `x` is a `Bar` (`x.bar` compiles, `x.foo` is refused with an error that marks the assignment). After an `if`, `when` or loop in which some path assigned `x`, `x` is the declared union again, and so is a loop's top and its end | A value is not proved by the check once it is replaced. The facts live on the binding's scope entry (`ScopeEntry::held`), so the scope's branch joins carry them. A join keeps a fact only when every path reaching it still holds it, as set before the branch. A loop body that assigns `x` widens it before the loop starts, so the loop's top and the pass after the back edge agree. Codegen follows typeck's recorded answers (`TypedModule::union_flow`). The pattern `current = next` as the last use of `x` stays valid. |
| `if (m.exists()) { mutatingFn(m); m.value }` where `mutatingFn` declares `change` for that parameter | **NO**: a call that may change `m` clears the proof | Conservative: the compiler always clears it when the callee declares `change`. |
| `if (m.exists()) { readOnlyFn(m); m.value }` | YES: a read-only parameter cannot change whether `m` has a value | |
| `if (m.exists()) { () => m.value }` | **NO**: closures do not carry proofs | |
| `if (x is Foo) { ... }` where `x` is already known to be a `Foo` (declared as a non-union `Foo`, or proved by an earlier check, `is` arm or assignment) | **Built**: compiles, and the lint `prefer-no-redundant-is` (suggestion tier) says the check is always true | `check_is_expr` accepts the check when `narrow::check_is_always_true(scrutinee type, variant)`; the lint pass reads the same function over `expr_types`, so the two cannot disagree. The check compiles to `true` and the binding keeps what it already held. An `is Bar` on a non-union `Foo` is still a compile error (always false). The `is Foo =>` arm pattern on a non-union is still a compile error. |
| `m.value` with no check | **NO**: compile error | Base case. Suggests an `.exists()` check or `.or(default)`. |

---

## Recognized Exit for Early-Return Proofs

Only `return` counts as a recognized exit (`crates/ynz-typeck/src/return_paths.rs`):

1. `return <expr>`: explicit return with a value
2. `return`: bare return (in a `Nothing`-returning function)

**Not** a recognized exit, even if the user "knows" the function diverges:
- `someFn()`: any user function returning `Nothing`; the type checker cannot prove it diverges
- `panic(...)`: it has no registry entry, and the exit check counts only `return`
- `loop { ... }`: the exit check counts only `return`
- `print(...)`, logging calls, any side-effect-only call
- `if (condition) { return }`: conditional return; the condition may be false

Rationale: the compiler only proves an exit for constructs whose meaning is statically obvious.

**Diagnostic when a user expects a proof from a non-recognized exit**:

> **WHAT**: `.value` is not safe here. The `if` block on line N exits via `someFn()`, which the compiler cannot prove always ends the function.
>
> **WHAT INSTEAD**: End the `if` block with `return`:
>   1. `if (not m.exists()) { return }`
>   or restructure to: `if (m.exists()) { use(m.value) }`
>
> **WHY**: Only `return` is known to never continue past the if-block. Other calls, even ones returning `Nothing`, might return normally, leaving `m` still possibly `none` in the code after the block.

---

## `or` Diagnostic (LOCKED exact wording)

When a user writes `if (m.exists() or other) { m.value }`, the compiler rejects with:

> **WHAT**: `.value` is not safe here. The check `m.exists()` does not prove `m` has a value in this block, because `or` only proves something when BOTH sides prove the same fact.
>
> **WHAT INSTEAD**: Pick one of:
>   1. `if (m.exists()) { ... use(m.value) ... }`: check before the body.
>   2. `let safe = m.or(defaultValue); use(safe)`: handle the `none` case with a fallback.
>   3. If the other condition is a separate concern, split into two `if`s.
>
> **WHY**: `or` is true when EITHER side is true. If `other` is true and `m.exists()` is false, the body still runs but `m` is `none`, and reading `m.value` would crash. The compiler enforces this even when you "know" both will be true together, because the safety check costs nothing and the bug class costs a lot.

This is the most common mistake users make with these rules, so the diagnostic is the teaching surface for it.

---

## `and` and `or` — What Each Carries

`if (cond1 and cond2) { body }`:
- Facts from `cond1` are visible when checking `cond2` (left-to-right short-circuit).
- Facts from both `cond1` and `cond2` are visible inside `body`.
- Order `(cond2 and cond1)` is symmetric: both facts still land in `body`.

`or`: a fact enters `body` only when both sides independently prove the SAME fact (for example `if (x is Foo or x is Foo)`, a tautology). In practice `or` never carries a fact.

---

## Reassignment

Any assignment `m = expr` inside a block clears all facts about `m`. The compiler treats reassignment conservatively: even if `expr` has type `Maybe<T>` that is provably non-none, the existing fact is cleared and `m` goes back to requiring a new proof.

Rationale: tracking the provenance of every assignment would need alias analysis. The conservative rule is safe and catches real bugs.

---

## Nested Early Return — Scoping Rule

Only the OUTERMOST if-block's exit contributes a fact to the enclosing block's tail:

```ynz
function example(m: Maybe<Int>) -> Int {
  if (not m.exists()) {               // outer if: recognized exit path
    if (someCondition()) { return -99 }  // inner if: does NOT add a fact to the outer tail
    return -1                      // outer if exits here
  }
  return m.value                   // safe: outer if always exits on not m.exists()
}
```

Inner if-blocks' exits do NOT carry facts out of their containing block to the enclosing block's tail. The outer if block is what the early-return analysis walks.

---

## `is` Looks Up Types Only

`is TypeName` looks up `TypeName` among the types. Types are PascalCase and bindings are lowercase, so a binding never has the same name as a type:

```ynz
let circle = 5
when (shape) {
  is Circle => ...     // Circle is the shape; the binding `circle` is a different name
}
```

---

## Closures Carry No Proofs

A closure does not inherit facts from the enclosing scope:

```ynz
if (m.exists()) {
  let f = () => m.value    // compile error: the closure does not carry the proof
}
```

---

## Errors-Capable Values

`errors`-capable values use the same `NarrowingTable` machinery as `Maybe<T>`: a fact per binding.

| Form | Proof granted? | Notes |
|---|---|---|
| `if (e.failed()) { e.message }` | YES: inside the body, `e` is in the "failed" state; `.message` / `.suggestions` / `.trace` / `.source` are accessible | Bread-and-butter case. |
| `if (e.failed()) { return ... } use(e)` | YES: after the if, `e` has its success type | Same early-return machinery as `Maybe<T>`. |
| `let result = e; result.failed()` | YES for `result` (not `e`) | Assignment to a new binding re-tracks. |
| `use(e)` without a prior `.failed()` check (inside an `errors` function) | AUTO-PROPAGATION: the compiler emits an early return at this point; `e` has its success type after | The "eager feel" of the hybrid model. |
| `use(e)` without a prior `.failed()` check (outside an `errors` function) | COMPILE ERROR: must handle | Forces `.or()`, a `.failed()` check, or an `errors` caller. |
| `e.message` without a `.failed()` check in scope | COMPILE ERROR: `.message` requires the "failed" proof | Access to `.message` / `.suggestions` / `.trace` / `.source` is gated. |
| `if (e.failed() and other) { e.message }` | YES: `and` carries the fact | Same as the `Maybe<T>` `and` rule. |
| `if (e.failed() or other) { e.message }` | **NO** | Same as the `Maybe<T>` `or` rule, with the same diagnostic wording adapted for `errors`. |
| `e = newOutcome; use(e)` | AUTO-PROPAGATION tracks the new value | Reassignment resets the fact for `e`. |
| `if (e.failed()) { mutatingFn(e); e.message }` where `mutatingFn` declares `change` | **NO**: the call clears the fact | Same rule as `Maybe<T>`. |
| `if (e.failed()) { readOnlyFn(e); e.message }` | YES: a read-only parameter does not clear the fact | Same rule as `Maybe<T>`. |

The `NarrowingTable` stores a fact per binding: for `Maybe<T>` the fact is "exists"; for `errors`-capable values it is "not failed (success) / failed / unknown (before a check)". The early-return algorithm is identical, and only the fact type changes.

---

## Shared Flow Analysis — "What Is Known After This Condition" (union facts)

**Status: the `if` body form, proofs after an early return, and the right operand of `and` and `or` are built (`crates/ynz-typeck/src/narrow.rs`).** One pure analysis in `crates/ynz-typeck/src/narrow.rs` answers what a condition proves, and what an `if` proves for the code after it. Union proofs consume it; the flow lint rules (dead code, code after `return`, always-false condition, ignored `.failed()`) read the same answers. `.exists()` and `.failed()` keep their own paths today and are not moved onto it. It replaces nothing built: the `is Foo =>` arm, the `if` forms and an assignment all set the same per-binding fact (`Held`).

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
- **Conditions.** `x is V`: true gives `OneOf({V})`, false gives `NoneOf({V})`. `x is A or B` ([`IMP-unions.md`](IMP-unions.md) "`or` in a type position"): true gives `OneOf({A, B})`, false gives `NoneOf({A, B})`, the same facts `(x is A) or (x is B)` already gives, so the set algebra below is unchanged. `not c` swaps the two sides. `a and b`: true is both sides' facts combined; false keeps only what both sides' false facts agree on. `a or b`: the mirror image. Any other condition proves nothing.
- **After an `if`.** `facts_after_if` returns `when_false` when the body always exits (the recognized-exit set, `return_paths.rs`), and nothing otherwise, because a body that can fall through leaves the condition undecided.
- **For the lint rules.** `remaining` resolves a fact against the union's variants: a condition whose `remaining` set is empty or one variant is decided (always false, always true), which is the always-false-condition rule. The dead-code and code-after-`return` rules read `facts_after_if` plus the exit check; none of them needs more than the table above.
- **Reassignment and a new binding with the same name.** A fact is the binding's `held` field (`narrow::Held`: `Declared`, or `Variant { name, since }`), stored on its `ScopeEntry`, so a `let` that reuses the name is another entry and never inherits it. `check_assign` sets `held` from the stored value's type (`Held::after_assignment`): a plain value of one of the union's shape variants gives `Variant`, anything else (a union value, a value of no variant of this union) gives `Declared`. Storing a plain variant into a union binding is allowed for that reason (`let` already allows it). `since` is the assignment, which the field-read error marks (`report_field_of_assigned_variant`). Branch joins reuse `Scope::begin_branches`/`end_arm`/`end_branches`: every arm starts from the state before the branch, and the join keeps a fact only when every path reaching it holds exactly what held before the branch (`Held::joined`); otherwise the binding is `Declared`. A join never invents a variant. A loop's head is decided before its condition: every name the body assigns (`narrow::assigned_names`, a syntactic scan of the body) that holds a variant is set to `Declared` first (`Scope::widen_held_for_loop`), which is the merge of its state on entry and on every back edge, kept sound by assuming a back edge may carry any value. A body that stores the same variant it entered with therefore loses it too. That is a precision loss only, and it needs no second pass over the body.

### Consumers

- **Typeck (`check_stmt_if`, `check_stmt_match`, `check_stmts`).** `narrowed_variants` over `when_true` gives the `(binding, variant)` pairs; `check_branch_body_narrowed` sets each as `held` inside the arm, so the arm's end and the join (see above) undo it. `check_stmts` sets `facts_after_if` right after an `if` statement for the rest of the block, and the enclosing branch's join undoes it. The right operand of `and` and `or` swaps `held` for the operand only (`Scope::swap_held_for_expression`). A variant name that is not in the union is rejected by `check_is_expr` before any fact applies.
- **Codegen.** `x is V` lowers to the tag compare the arms use (`union_tag_is_variant`, shared with both arm lowerings). `lower_stmt_if` and the state-machine `Stmt::If` call `narrow_union_local_to_variant` for each pair on entry to the body and `restore_narrowed_local` after it. Typeck and codegen call the same `narrowed_variants` over the same condition, so they cannot disagree. A suspending function re-derives the payload after a `wait` through `renarrow_union_locals`, which already walks every active narrowing. After the `if` statement, both `if` handlers call `narrow_after_if` with `facts_after_if`. That narrowing has no close site of its own: the enclosing statement's locals restore puts the binding back on its envelope slot, and `live_narrowings` skips an entry whose binding no longer points at its narrowed slot (every reader of `narrowed_unions` goes through it; `restore_narrowed_local` removes by slot identity). A plain `when` arm and `else` take a locals snapshot, so a proof made in one arm never reaches the next. **Flow records.** Typeck records three things in `TypedModule::union_flow` and codegen applies them without recomputing: the assignments after which the binding holds a known variant (`assigned_variant`, keyed by the statement), the bindings a loop widens before its head (`widened_before`), and the bindings an `if`, `match` or loop join widens (`widened_after`). Codegen restores its locals at the end of every compound statement; `union_flow_widen_after` then puts the binding back on its envelope slot where typeck says it is the declared union again. After an assignment, `union_flow_after_assignment` re-derives the payload pointer into the binding's narrowed slot (or makes one) when a variant is recorded, and the binding is on its envelope slot otherwise. A crossing local is flushed from its envelope slot (`reload_slot`), never from the payload slot.
- **Condition forms that prove a fact.** `x is V`, `not (x is V)`, and any `and` of them (the body sees every fact). `not (x is V)` proves the one variant left when the union has two shape variants and no other kind of variant; `or` proves a variant only when both sides prove the same variant. The right operand of `a and b` is checked with `a`'s `when_true` facts and the right operand of `a or b` with `a`'s `when_false` facts, in typeck (`infer_expr`, `BinOp`) and in codegen (`lower_short_circuit`, around the right operand's block only), so `x is V and x.field > 0` reads `V`'s field.
- **Parser.** `is` is a binary operator at equality precedence (`IS_CHECK_BP`, shared with the formatter), so `not (x is V)` and `a and x is V` parse.

### Cost

- **Compile time:** O(size of the condition) per `if`, run inside the existing per-module typeck pass: no new pass, nothing runs for a function whose `if` conditions hold no `is`, and an unchanged module is not re-checked (the typeck query is already incremental). `facts_of_condition` allocates at most one small entry per binding named in the condition. The right-operand proof runs it on the left operand of every `and` and `or`, so a chain of n operands costs O(n²) node visits in the worst case (the left operand of the outermost `and` holds the other n-1); a realistic condition has a handful of operands. The loop pre-scan is O(size of the loop body) per loop and, at a nested loop, repeats once per enclosing loop (O(d * body) for depth d). Each assignment and each join costs O(names changed), so the whole flow stays inside the one typeck pass.
- **Run time:** a tag load and compare (the same two instructions an `is` arm emits) plus, inside the proved region, the payload-pointer load an arm emits. The generated code for `if (x is V) { body }` equals the arm form `when (x) { is V => { body } else => {} }`.
- **`--kernel`:** needs no runtime; the tag compare and the payload load are plain loads, as for the arm.
- **Registry:** no new keyword (`is` exists), no feature-registry entry.

### Auto-promotion checklist

- **Stricter or faster form the compiler can prove fits:** no. The condition form is another way to write the proof the arm form already expresses; both produce the same code.
- **Surfaces:** none. There is no promotion, so no IDE hint or Tier 3 lint applies.
- **Teaching error when the proof fails:** the existing "`Circle or Square` values do not have fields" error, and the `is` errors `check_is_expr` already gives (a name that is not a variant, `is` of a different type on a non-union). An `is` the value already satisfies is accepted and linted (`prefer-no-redundant-is`).
- **Overrides:** force the proof off: not offered, because reading the whole union is the code without the proof. Force it on where the compiler declines (an `or` that proves nothing, a non-identifier scrutinee): not possible, since the compiler cannot manufacture the proof; the user writes an `is` arm or re-checks.

### Not covered

- `NoneOf` proofs in a union of three or more shape variants, and in a union that holds a variant that is not a shape.

---

## Cross-References

- [`docs/reference/REF-maybe.md`](../../reference/REF-maybe.md) — user-facing `.value` surface
- [`docs/reference/REF-unions.md`](../../reference/REF-unions.md) — user-facing `is` surface
- [`docs/internal/implementation/IMP-maybe.md`](IMP-maybe.md) — the `Maybe<T>` rows of the rules table
- [`docs/internal/implementation/IMP-unions.md`](IMP-unions.md) — union type layout and exact-type-match rule
- [`docs/internal/implementation/IMP-options.md`](IMP-options.md) — options `when` (exhaustiveness, not flow proofs)
- [`docs/internal/implementation/IMP-control-flow.md`](IMP-control-flow.md) — early-return path analysis
- `crates/ynz-typeck/src/narrow.rs` — the shared flow analysis (`.exists()` and `.failed()` proofs live in `check.rs`)
- `crates/ynz-typeck/src/return_paths.rs` — return-path analysis
