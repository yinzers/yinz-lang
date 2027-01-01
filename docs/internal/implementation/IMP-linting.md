---
name: "IMP-linting"
description: "Design decisions for Yinz linting and build tooling — why the compiler itself is the linter (no separate lint tool), the three-tier diagnostic model, and yinz.toml lint configuration."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Linting & Build — Design Decisions

User spec: [`docs/reference/REF-linting.md`](../../reference/REF-linting.md), [`docs/reference/REF-tooling.md`](../../reference/REF-tooling.md). Full compiler design: [`docs/internal/implementation/IMP-compiler.md`](IMP-compiler.md). Teaching mission alignment: [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md).

---

## The Compiler IS the Linter

Yinz does NOT ship a separate linter tool. The compiler's third diagnostic tier (suggestions) IS the linter. There is no separate `ynz lint` command — `ynz build` and the LSP both emit suggestion-tier diagnostics during normal operation.

**Why this is the right design for Yinz:**
- One source of truth for code quality. No "lint passes on my machine, fails in CI" because the lint IS the compile.
- Zero configuration to get high-quality feedback — a Yinz project gets pedagogical suggestions out of the box.
- Suggestions can use the full compiler IR (type info, ownership analysis, control flow) for accuracy that external tools can't match.
- Every rule shares the same single-pass walker — no performance penalty for adding rules.

**Customization**: the compiler reads no `[lint]` key from `yinz.toml` and has no suppression comment. Thresholds a rule needs (`max-function-length`'s 50 lines, `long-parameter-list`'s 5) are constants in the rule's own code. The designs for configuration, strictness levels, custom pattern rules, plugins and suppression are in `SCRATCH-open-questions.md`.

---

## Three-Tier Linting

Compiler catches problems at three levels: **errors** (won't compile), **warnings** (compiles, flag the problem), **suggestions** (informational; `ynz build` prints the lint-rule ones as `SUGGESTION:` lines, the rest show in the IDE).

A rule's tier is its `severity` in its `[[lint_rule]]` entry: `"error"`, `"warning"` or `"suggestion"`. Only the five Tier 1 rules may be `"error"`. Severity is read through one function, `effective_severity(rule)`, which returns the registry value.

**Philosophy**: Catch real bugs and enforce code quality. Don't police style preferences. Every rule prevents an actual problem or teaches a pattern. The developer should feel helped, not harassed.

**Suggestions print in the terminal by default**: Rule 3 says the teaching format holds "on every surface", and a suggestion is how the compiler teaches the form it already emitted, so a build that hid it would hide the lesson. The one switch is `PRINT_SUGGESTIONS_IN_BUILD_OUTPUT` in `crates/ynz-driver/src/build.rs`, and `--release` drops suggestions from the printed output (the editor and `--json` still carry them).

---

## Single-Walker Architecture — Performance Guarantee

All lint rules share one AST walk. The walker never traverses the tree more than once per lint pass, regardless of how many rules are registered.

### How it works

Each rule declares upfront which node kinds it cares about. At lint startup, the compiler builds a dispatch table once:

```rust
// built at startup, not per-file
let mut dispatch: HashMap<NodeKind, Vec<usize>> = HashMap::new();
for (index, pass) in all_passes.iter().enumerate() {
    for kind in pass.interested_in() {
        dispatch[kind].push(index);
    }
}
```

The walk is then O(1) per node regardless of rule count:

```rust
for node in ast.walk() {
    if let Some(passes) = dispatch.get(&node.kind()) {
        for pass in passes {
            pass.visit(&ctx, &node);
        }
    }
}
```

50 rules registered = same number of AST traversals as 1 rule.

### Built-in rules have no special privileges

Built-in rules are `LintPass` implementors in the same dispatch table. They register via `interested_in()`, get called via `visit()`, and emit diagnostics via the same `LintContext`. There is no separate fast path or internal traversal for built-ins, so built-in rules are tested the same way as any other pass.

---

## The LintPass API

```rust
pub trait LintPass: Send + Sync {
    fn rule(&self) -> &'static str;
    fn interested_in(&self) -> &'static [NodeKind];
    fn visit(&self, ctx: &LintContext, node: &LintNode);
}
```

A pass registers interest upfront and is called for matching nodes. The `LintContext` exposes type info, ownership info, and the diagnostic emitter. The `LintNode` types are concept-named — not internal compiler struct names.

### LintNode — concept names vs internal AST

The compiler's internal AST can change freely. `LintNode` is the concept-named representation, translated from internal nodes at call time, so a rule never matches `ynz_ast` variants itself.

```rust
// one variant per AST kind (38)
pub enum LintNode<'a> {
    Call(CallNode<'a>),
    LetBinding(LetBindingNode<'a>),
    FunctionDef(FunctionDefNode<'a>),
    // ...
}

pub struct CallNode<'a> {
    pub callee: ExprRef<'a>,
    pub callee_name: Option<&'a str>,
    pub arguments: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}
// a child is an `ExprRef` / `BlockRef` handle: `.node()` / `.statements()` translate it on demand,
// so translating a node costs its own fields, never its subtree
```

Internal struct renamed → update the translation; a pass is unaffected. The `LintNode` API carries no compatibility promise.

### Diagnostic format

A pass reports through `LintContext::report()` and the WHAT / WHAT-INSTEAD / WHY three-part format. A rule's three templates live in its `[[lint_rule]]` entry; `report()` takes the rule name and the per-site placeholder values and renders them, so a rule cannot report text that is not in the registry. The `Diagnostic` constructor asserts each part is non-empty, and a registry test fails a rule whose template is empty, uses a banned-jargon word, or uses a placeholder the firing site does not supply.

---

## The Lint System — Where Rules Plug In

**One query, one stream.** `lint_query(db, source)` in `ynz-typeck` returns every suggestion, warning and error a lint rule produced for a file, and includes the `array-using-soa-layout` lint. It runs after `check_query` and `layout_decisions_query` (a lint that reads layout cannot run inside `check_query`: salsa cycle) and returns nothing when the file has errors. `codegen_query` (so `ynz build`, `ynz run` and watch), `ynz build --json` and the LSP each read `lint_query` and merge nothing else. A lint error stops the build like any other error.

**Display switch.** `ynz build` prints warnings and suggestions through one filter, `PRINT_SUGGESTIONS_IN_BUILD_OUTPUT` in `crates/ynz-driver/src/build.rs`. Under `--release` the filter drops every suggestion from the printed output; a release build is the last step, so it prints only what needs fixing. The editor and `ynz build --json` still carry every suggestion.

**Kernel mode and compile cost.** The lint pass emits no code and needs no runtime, so it is the same under `--kernel`. It is one walk of the file's tree, O(N) in the node count, plus the work of each pass on the nodes it asked for; adding a rule adds no walk. It reads the memoized `check_query` and `layout_decisions_query` results and recomputes only when the file or those results change, so an unchanged file costs a cache lookup. The six `unused-*` rules, `shadowed-variables` and `constant-condition` share one `ReferenceIndex` (`lint/references.rs`), built once per file in a single O(N) walk with a scope stack. None of the rules needs whole-program work, so nothing waits for release builds. A rule that needs more than one walk's worth of work says so in its registry entry's design doc.

**Placement.** `LintNode`, `LintPass`, `LintContext`, the walker and the dispatch table live in a `lint/` module of `ynz-typeck`, one file per concern. `LintContext` reads typeck-internal analyses (effective ownership, suspends set, layout decisions, `Int` range facts), and a separate crate would force those public and add dependency edges to every consumer.

**One entry plus one check.** A rule is a `[[lint_rule]]` entry in `registry/features.toml` plus one `LintPass` implementation in `lint/passes/`, listed once in `builtin_passes()`; the sample rule `long-parameter-list` is the worked example. A test fails if a registry rule has neither a pass nor a firing site (`soa.rs`, `false_sharing.rs` and the `prefer-yielding-sleep` site in `check.rs` call `lint_diagnostic` directly), or if a pass names a rule the registry lacks. The Tier 1 rules `duplicate-import-name`, `out-of-bounds-literal` and `out-of-precision-literal` are firing sites, not passes, because they need cross-file resolution, the receiver's type, or the parser; `lint_diagnostic` lives in `ynz-diagnostics` so the parser can call it.

**LintNode.** A concept-named enum covering every AST item (6), statement (10) and expression (22) kind, translated from `ynz-ast` in one file. `LintPass::interested_in()` returns kinds, the walker builds the dispatch table once and walks each file once.

**LintContext.** Holds the file's `CheckOutput`, the layout decisions, per-file state for a rule that must compare nodes across the file (`with_file_state`, one value per type, used by `duplicate-code`), and a `LintAnalyses` struct of derived facts (ownership, suspension, and the shared flow analysis). A rule reads a fact through `ctx.analyses()`; adding a fact adds a field to `LintAnalyses` and changes no `LintPass`. `LintAnalyses` also carries the file's `ReferenceIndex` (names used as values or in type positions, `dynamic` contracts, names in exported signatures, never-read `let` bindings and parameters), `CheckOutput::referenced_names` (the check pass's own record of which names an import is used for, the only source `unused-imports` reads) and `CheckOutput::contract_methods` (every contract's function names, imported contracts included). A rule never re-derives a fact an existing pass computes (Authoritative Derivation): `prefer-fixed-when-immutable` and `mutable-when-const-suffices` read the analysis the IDE hint already uses.

**Tier 1 and the registry.** The registry accepts `severity = "error"` for a `[[lint_rule]]` entry only for the five Tier 1 rules (`TIER_1_ERROR_RULES` in `crates/ynz-registry/build.rs`); `lint_diagnostic` maps it to `Severity::Error` through `effective_severity`. `type-naming` and `variable-naming` are passes, so like every pass they report only after the file's other errors are fixed; the other three stop the build at their own firing site.

**Scope.** `lint_query` is per file. A rule that needs facts from other files (`unused-exports`) is a project-level query: `project_lint_query(db, project)` in `lint/project.rs`, its own salsa query beside `lint_query`, over the singleton input `ProjectFiles` (the files of the project). `ynz build <project>`, `ynz build --json <project>` and the LSP set `ProjectFiles` and merge its diagnostics into the same stream; a single-file build leaves it empty, so it reports nothing.

---

## Rule Decisions

Each rule meets the auto-promotion rule (a lint suggestion needs a codegen promotion wherever one is possible; the lint alone is banned) and the teaching-surfaces rule (WHAT, a copyable WHAT INSTEAD, a contextual WHY, no jargon). Rule IDs are the registry names.

### Tier 1 — Errors (block compile)

These enforce Yinz language fundamentals. Violating them creates ambiguity that the language can't handle.

| Rule | Decision in force |
|------|-------------------|
| `type-naming` | A `LintPass` on shape and options names: they start with a capital letter (Rule 10). `shape player` is an error. The `type` keyword refusal (`lexer.rs`) and the missing-name parse error (`parser.rs`) are separate errors. |
| `variable-naming` | A `LintPass` on function, parameter, `let`/`const`, `for` and namespace-import names: they start with a lowercase letter. Top-level `const` names are included, so `MAX_ORDERS` is an error. The fix is the renamed identifier. |
| `duplicate-import-name` | The same name imported twice without an alias. The two firing sites in `resolve_import.rs` render the registry entry through `lint_diagnostic`; it needs the importing file's other files, so it is not a `LintPass`. |
| `out-of-bounds-literal` | A literal index at or past the known length of a `FixedArray` (reads and index assignment), or of a string literal or a local `const` string (bracket reads). `check.rs` reports it because it needs the receiver's type. A parameter written `FixedArray<T>` with no length is not checked, because its length differs per caller. An `Array<T>` `let` is checked like a `FixedArray` when the compiler stores it as one (`array_promotion`); other `Array` lengths are not known at compile time. |
| `out-of-precision-literal` | A `Number<N>` literal with N outside 1 to 4096 (the cap in [`IMP-numeric-types.md`](IMP-numeric-types.md)). The parser reports it; a non-literal `N` keeps the older parse error. |

### Tier 2 — Warnings (compile succeeds, message visible)

Real problems that don't break immediately but indicate bugs.

| Rule | Decision in force |
|------|-------------------|
| `unused-imports` | `import { foo } from `...`` where `foo` isn't used. Reads `CheckOutput::referenced_names`; its `UnusedImport` kind name is the rule name, so the LSP code is `unused-imports`, and the quick fix removes the import line. |
| `unused-variables` | A `let` or `const` that no read reaches (an assignment is not a read; loop variables are not reported). Yinz has no `_` convention, so the fix is "remove it", keeping a call that has side effects. |
| `unused-private-functions` | A function defined but never called in its file. Skips exported functions, `entrypoint` and functions a contract names. |
| `unused-private-types` | Shapes and options that are not exported and never named anywhere in the file. |
| `unused-exports` | A project-level query (`project_lint_query`), reported on the `export` word of an exported function, shape, options or constant. It runs only when some file of the project declares `function entrypoint`, because a library's exports are its public interface, and stays silent while any file has an error, because an unresolved import would make an export look unused. An export counts as used when another file imports it by name (also under an alias), imports its module as a namespace, or re-exports it; when a used export names it in its signature (a shape in a parameter, return type or field, a contract it follows, a shape it extends); and a function that follows a contract or is `entrypoint` is never reported. An import in the same file never counts. The advice is picked from the item's use in its own file (the same `ReferenceIndex`), so that following it builds and leaves no new warning: a function, shape or options the file uses gets "remove `export`, or import it where it is needed"; one the file never uses gets "delete it, or import it"; a constant gets "delete it" only, because a top-level `const` builds only with `export` and another file cannot import a constant. A constant that its own file reads is never reported. When the item is the file's only export and the file has no imports, the advice adds that the file then builds only with its own `entrypoint`. No promotion applies. Compile cost: `project_facts_query` runs once per file, memoized (O(items)); `project_lint_query` joins the facts, O(files + imports + exports), plus one `canonicalize` per import. It never runs inside the per-file `lint_query`, and runs in every project build, `--json` build and LSP run. |
| `unused-function-parameters` | A parameter never used in the body. Skips exported functions, functions a contract names, and `self`: those parameters are part of an interface. |
| `unused-follows` | A shape's `follows X` counts as used when a `dynamic X` or a `<T follows X>` appears in the file, or one of `X`'s functions is called; skips exported shapes and shapes named in an exported signature. Says "shape", not "type". |
| `dead-code` | The run of statements after a `when` that returns in every case and covers every value (`UnionFlow::covering_matches`), or after a `while (true)` loop (Yinz has no `break`, so only a `return` leaves it; a loop on a named `const` is not reported). One warning per run, for every function. |
| `unreachable-after-return` | The run of statements after a `return`. Both dead-code rules read one producer, `return_paths::analyze_return_paths`. An endless loop does not make the function count as returning. |
| `shadowed-variables` | A `let`, `const` or `for` variable whose name a parameter, an earlier variable or a loop variable of an enclosing block already has; redeclaring a name is allowed (codegen relies on it). The same name twice in one block, and two loops in a row that reuse a loop variable, are not reported. Reads the `ReferenceIndex` scope stack, so it adds no walk. WHAT INSTEAD renames the inner name (`total2`), and adds "drop `let`" for a `let`. |
| `empty-error-handling` | An `if` whose condition is `value.failed()` and whose block holds no statement. A block with a statement, even only `return`, counts as reacting. |
| `identical-branches` | Two forms, since Yinz has no `else` block: a `when` with an `else =>` arm whose every body has one fingerprint (the `duplicate-code` fingerprint of the body with its local names renamed), and an `if` whose block is one `return` followed at once by an equal `return`. When the condition or scrutinee contains a call, WHAT INSTEAD keeps the call as a statement of its own, so the advised fix never drops a side effect. A multi-case `if` with no `else =>` is not reported. |
| `constant-condition` | An `if` or `while` whose condition is `true`, `false`, `not` of one, or a name that resolves to a `const` set to a boolean literal (the innermost local declaration, else a top-level `const` of the file). It skips `while (true)` and any `while` whose condition is always true, because an endless loop is written that way on purpose. A condition the compiler could fold (`1 == 1`) or a `const` from another file is not reported. |
| `unnecessary-wait` | A `wait` on a call that cannot suspend is *redundant*: the call has finished before the next line runs, and the `wait` is fine to keep for clarity. The call cannot suspend when it is `print`, `range`, `sleepBlocking` or `sensitive`, or a function of the file or an import that is not in the effective suspend set (`build_effective_suspend_set`, the set codegen and the wait-point hint read), exposed as `LintAnalyses::non_suspending_functions`. Reports only once the file has no errors. |

`assignment-in-condition` is not a lint: assignment is a statement, so `if (x = 5)` is a parse error. `Parser::parse_condition` reads the condition of an `if` or `while`, and a `=` after it reports the registry template `AssignmentInCondition` once, at the `=`: WHAT says `=` assigns here, WHAT INSTEAD says `==` compares, WHY follows. It skips the assigned value and returns `Expr::Error` for the whole `target = value` as the condition, so type checking reports nothing after it. The written target (`p.score`, `scores[0]`) comes from the tokens before the `=`.

### Tier 3 — Suggestions (lowest urgency)

The "compiler-as-teacher" tier. About code quality, performance, and pedagogy, not strict correctness.

| Rule | Decision in force |
|------|-------------------|
| `string-appended-in-place` | A `let` string whose every later write is `` name = `${name}...` `` and sits in a loop is grown in place instead of rebuilt each pass. Codegen promotion plus lint, no IDE hint (no typeable form: the language has no builder). Design in [`IMP-strings.md`](IMP-strings.md) "Strings Grown in Place by a Loop". |
| `large-background-copy` | A `background` call that copies a value larger than 64 bytes into the task because the value is read again after the call. The lint suggests restructuring so the value is not read after the call: the compiler then hands it to the task without a copy. Under Rule 1 the copy is never silent: a value read after the call is refused until the author writes `.copy()`. |
| `avoid-float-for-finance` | A `let` or `const` annotated `Float` whose name holds a word from `MONEY_WORDS` (split at capital letters and `_`, so `unitTax` fires and `syntax` does not) and whose value is a decimal literal; suggests `Number` (exact decimal). No promotion is possible because the values differ, and the user wrote `Float` explicitly. |
| `prefer-shape-when-static-keys` | A never-grown `Map<String, V>` literal read and written only by literal keys is stored as one fixed slot per key, so each read is a constant offset. Codegen promotion, muted Replacement hint and lint (a shape is typeable). Design in [`IMP-collections.md`](IMP-collections.md) "Auto-promotion: `Map<K, V>` → `shape` (static keys)". |
| `prefer-fixed-when-immutable` | An `Array<T>` that `promoted_array_lets` proves never grown: the compiler already promotes it to `FixedArray<T>` codegen, and the lint suggests writing `FixedArray<T>` for source clarity. Reads the hint's analysis through `promoted_array_lets_of_function`, so it never fires where the compiler does not promote. Design in [`IMP-collections.md`](IMP-collections.md) "Auto-promotion". |
| `mutable-when-const-suffices` | A `let x = ...` that is never reassigned, changed or passed to a `change` parameter: the compiler already treats the binding as read-only, and the lint suggests writing `const`. Reads the analysis through `LintAnalyses::let_to_const_hints` (`let_to_const_promotion_hints`, one cached query the editor hint also reads) and reports on the `let` keyword the hint marks. |
| `prefer-no-redundant-is` | `x is V` when `narrow::check_is_always_true` holds for the type typeck recorded for `x` (`LintAnalyses::expr_types`): `x` is not a union and is a `V`, which covers a declared non-union, or a binding an earlier `is` check, `is` arm or assignment already showed to hold `V`. No promotion applies (removing the check gives the same program). O(1) per `is` node. |
| `max-function-length`, `max-nesting-depth` | No promotion applies (the compiler cannot pick a better split). The fix names the specific block to extract, never just "split": for length (over 50 lines), the biggest `if`/`while`/`for`/`when` block of the function (at least 5 lines), else the step in the middle; for depth (more than 4 levels), the block that opens level 5 (fires once, on the block with 4 blocks around it). The limits sit well below the parser's hard nesting error (256). |
| `long-parameter-list` | 5 or more parameters; the fix is a `shape` holding the parameters. |
| `single-letter-variables` | A one-letter `let` or `const` only when a name can be taken from the initializer: a field read or a call (a leading `get`, `fetch`, `load`, `read`, `find`, `compute`, `calculate`, `make`, `create` or `build` is dropped; a function on a plain variable is named `variableMethod`). `let i = 0` stays quiet. |
| `magic-numbers` | A number other than 0, 1 and -1 that is an operand of a binary operation (a calculation or a comparison). Exempt, because something already names the number: a `let`/`const` initializer, an `export const` (so the fix is a local `const` on the line above), array, `Map` and shape literal data, a call argument (the parameter it fills names it) and a `return` value (the function names it). |
| `duplicate-code` | Functions with equal signatures (parameter types, ownership, return text) and equal bodies after renaming parameters and locals, at least 5 statements (nested ones count). Literals, operators, called names and field names must match. The first function with a fingerprint is kept, each later one fires. Runs inside the per-file cached `lint_query`; cost is one extra walk over each function body to build its fingerprint plus one hash-table lookup per function, O(N) in the file's statements. No promotion applies. |
| `int-overflow-checks-removed` | One per function where a loop with an exactly known limit let `int_range_query` prove an accumulator's `Int` `+`, `-` or `*` cannot overflow, and codegen left out its check. Codegen promotion plus lint, no IDE hint. A `LintPass` reading the range facts through `LintAnalyses`. See [`IMP-numeric-types.md`](IMP-numeric-types.md) "`Int` Overflow-Check Removal by Range Proofs". |
| `int-loop-checks-batched` | One per loop that codegen checks for overflow once after the loop (a pure `Int` accumulation `for` loop over a struct-of-arrays list, found by `int_loop_batching.rs`). Codegen promotion plus lint, no IDE hint. A `LintPass` reading the loop facts through `LintAnalyses.int_ranges`. See [`IMP-numeric-types.md`](IMP-numeric-types.md) "`Int` Accumulation Loops: One Batched Overflow Check". |
| `loop-unrolled-by-two` | One per loop that codegen asks LLVM to run two turns per pass (a plain, innermost, call-free loop that reads a list item and has no known trip count of 32 or less, decided by `loop_unroll.rs`). Codegen promotion plus lint, no IDE hint. A `FunctionLintPass` reading the loop list through `LintAnalyses.int_ranges`. See [`IMP-control-flow.md`](IMP-control-flow.md) "Loops Unrolled by 2, Only Where It Pays". |

`array-using-soa-layout` is designed in [`IMP-collections.md`](IMP-collections.md); `cross-thread-fields-not-padded` and `prefer-yielding-sleep` in [`IMP-no-function-coloring.md`](IMP-no-function-coloring.md).

---

## Three-Part Diagnostic Format — Required

Every lint diagnostic — errors, warnings, suggestions — follows the WHAT / WHAT-INSTEAD / WHY format defined in [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md):

```
[severity tier]: [WHAT — concise statement of the issue]

  [WHAT TO DO INSTEAD — corrected code, ready to copy]

  [WHY — performance, correctness, or convention]
```

**Example (suggestion tier):**

```
SUGGESTION: This `Map`'s keys are all compile-time string literals.

  Consider a shape instead:
    shape Scores {
      alice: Int
      bob: Int
      charlie: Int
    }
    let scores: Scores = { alice: 90, bob: 85, charlie: 78 }

  Why: A shape field sits at a fixed place in memory, so reading it is one
       step. A `Map` looks the key up each time. Your keys never change, so a
       shape gives the same answers faster, and you write scores.alice.
```

A diagnostic missing any of the three parts is not Yinz-compliant. The registry test and the `Diagnostic` constructor enforce it.

---

## Compile Speed — Design Principle

Rule 8 makes compile speed a goal: runtime performance is never sacrificed for compile speed, and compile speed is aggressively optimized through incremental compilation, caching, and smart dependency tracking. Full design: [`docs/internal/implementation/IMP-compiler.md`](IMP-compiler.md).

**Debug vs release builds**: `ynz build` = the full optimizer with debug information and every dev-only switch. `ynz build --release` = the same optimizer, stripped, with the dev-only switches left out ([`IMP-release-mode.md`](IMP-release-mode.md)). Development uses the normal build. Production uses release. These are different binaries — never deploy a normal build.

---

## Rule IDs

Every rule has an addressable ID (`type-naming`, `prefer-shape-when-static-keys`, etc.), which is how the IDE shows users which rule produced a diagnostic.
