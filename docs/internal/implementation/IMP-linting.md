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
- Zero configuration to get high-quality feedback — a v0.4+ Yinz project gets pedagogical suggestions out of the box.
- Suggestions can use the full compiler IR (type info, ownership analysis, control flow) for accuracy that external tools can't match.
- Built-in rules and custom plugin rules share the same single-pass walker — no performance penalty for adding rules.

**Customization:** The `[lint]` config in `yinz.toml` controls severity, disables specific rules, and loads plugin packages. See below for the full config shape.

**Layered opt-out:**
- Disable a specific built-in rule: `[lint.rules] unused-imports = "disabled"`
- Disable all built-in rules: `[lint] enabled = false` — plugin rules still run if installed
- Full replacement: `[lint] enabled = false` + your own `[lint.plugins]` — you own the rule set entirely

---

## Three-Tier Linting

Compiler catches problems at three levels: **errors** (won't compile), **warnings** (compiles, flag the problem), **suggestions** (informational; `ynz build` prints the lint-rule ones as `SUGGESTION:` lines, the rest show in the IDE).

A rule's tier is its `severity` in its `[[lint_rule]]` entry: `"error"`, `"warning"` or `"suggestion"`. Only the five Tier 1 rules may be `"error"`. Severity is read through one function, `effective_severity(rule)`, which today returns the registry value; the v1.x config overrides below change that one function and nothing else.

**Configurable severity per rule** in `yinz.toml` (v1.x, not built in v0.4):

```toml
[lint]
enabled = true                  # set to false to disable all built-in rules

[lint.rules]
max-function-length = { severity = "warning", max-lines = 75 }
prefer-shape-when-static-keys = { severity = "suggestion" }
unused-imports = { severity = "error" }     # promote to blocking (or "disabled" to turn off)

[lint.custom-rules.no-print-in-prod]        # simple pattern rules — no crate required
pattern = "print("
scope = "src/prod/**"
message = "Use log.info() instead in production code"
severity = "error"

[lint.plugins]                              # full AST-level plugin packages
no-internal-imports = { package = "ynz-lint-boundaries", version = "1.0" }
```

**Strictness levels (designed, not built).** One setting picks how much the terminal shows:

```toml
[lint]
level = "balanced"               # "relaxed", "balanced", "strict"
treat_warnings_as_errors = false
```

- **relaxed**: errors only. For exploratory code and early prototypes.
- **balanced**: all three tiers in the terminal for `ynz build`, and in the IDE; `--release` leaves suggestions out of the terminal. The default, and what v0.4 does.
- **strict**: all three tiers in the terminal, release builds included, warnings treated as errors. For CI and mature codebases.

**Status:** v0.4 reads no `[lint]` key from `yinz.toml`, and has no suppression comment; `[lint]`, the levels, custom rules, plugins and suppression all ship in v1.x (`REF-mvp-scope.md` v0.4 section). Thresholds a rule needs (`max-function-length`'s 50 lines, `long-parameter-list`'s 5) are constants in the rule's own code until then. The rules that ship are the `[[lint_rule]]` entries in `registry/features.toml`.

**Philosophy**: Catch real bugs and enforce code quality. Don't police style preferences. Every rule prevents an actual problem or teaches a pattern. The developer should feel helped, not harassed.

**Suggestions print in the terminal by default**: Golden Rule 3 says the teaching format holds "on every surface", and `REF-mvp-scope.md` (v0.4 Linting tier) says the compiler emits suggestions "during normal `ynz build`". A suggestion is how the compiler teaches the form it already emitted, so a build that hid it would hide the lesson. The one switch is `PRINT_SUGGESTIONS_IN_BUILD_OUTPUT` in `crates/ynz-driver/src/build.rs`, and `--release` drops suggestions from the printed output (the editor and `--json` still carry them); the v1.x level setting replaces the switch.

---

## Single-Walker Architecture — Performance Guarantee

All lint rules — built-in and plugin — share one AST walk. The walker never traverses the tree more than once per lint pass, regardless of how many rules are registered.

### How it works

Each rule declares upfront which node kinds it cares about. At lint startup, the compiler builds a dispatch table once:

```rust
// built at startup, not per-file
let mut dispatch: HashMap<NodeKind, Vec<usize>> = HashMap::new();
for (index, pass) in all_passes.iter().enumerate() {   // built-ins + pattern rules + plugins — same list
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

50 rules registered = same number of AST traversals as 1 rule. This is the oxlint approach and the primary reason it's 50–100× faster than ESLint at scale.

### Built-in rules have no special privileges

Built-in rules are `LintPass` implementors in the same dispatch table as plugin rules. They register via `interested_in()`, get called via `visit()`, and emit diagnostics via the same `LintContext`. There is no separate fast path or internal traversal for built-ins. This has two consequences:

1. The plugin API is automatically feature-complete — anything a built-in rule can check, a plugin can check.
2. Built-in rules can be tested the same way as plugin rules.

### Pattern-based custom rules

`[lint.custom-rules]` entries (simple text patterns in `yinz.toml`) are compiled at build time into `LintPass` text-matchers and inserted into the same dispatch table. They go through the same walker as everything else — no second traversal mechanism.

---

## Plugin API — LintPass

The public API for lint plugins. Versioned separately from compiler internals.

### The LintPass trait

```rust
pub trait LintPass: Send + Sync {
    fn rule(&self) -> &'static str;
    fn interested_in(&self) -> &'static [NodeKind];
    fn visit(&self, ctx: &LintContext, node: &LintNode);
}
```

Plugins implement `LintPass`, register interest upfront, and get called for matching nodes. The `LintContext` exposes type info, ownership info, and the diagnostic emitter. The `LintNode` types are concept-named public API — not internal compiler struct names.

### LintNode — public API vs internal AST

The compiler's internal AST can change freely. `LintNode` is the stable public representation, translated from internal nodes at call time. This decouples plugin authors from compiler internals.

```rust
// plugin author sees this — stable, concept-named, one variant per AST kind (38)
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

Internal struct renamed → update the translation. Plugin author's code: unaffected.

### Diagnostic format — plugins must follow it too

Plugin diagnostics go through the same `LintContext::report()` and must follow the WHAT / WHAT-INSTEAD / WHY three-part format. A rule's three templates live in its `[[lint_rule]]` entry; `report()` takes the rule name and the per-site placeholder values and renders them, so a rule cannot report text that is not in the registry. The `Diagnostic` constructor asserts each part is non-empty, and a registry test fails a rule whose template is empty, uses a banned-jargon word, or uses a placeholder the firing site does not supply.

### Versioning

**Pre-v1.0**: `LintNode` API has no stability guarantee. Plugin authors pin to a specific Yinz version. Breaking changes are documented in the changelog.

**Post-v1.0**: `LintNode` API is stable. Internal AST changes must preserve the translation layer. A change that breaks the translation is a semver-major bump.

---

## v0.4 System — Where Rules Plug In

Plugin loading, custom rules and config are v1.x. v0.4 ships the in-compiler half of the API so the rule set and the later plugin API share one seam.

**One query, one stream.** `lint_query(db, source)` in `ynz-typeck` returns every suggestion, warning and error a lint rule produced for a file, and includes the `array-using-soa-layout` lint. It runs after `check_query` and `layout_decisions_query` (a lint that reads layout cannot run inside `check_query`: salsa cycle) and returns nothing when the file has errors. `codegen_query` (so `ynz build`, `ynz run` and watch), `ynz build --json` and the LSP each read `lint_query` and merge nothing else. A lint error stops the build like any other error.

**Display switch.** `ynz build` prints warnings and suggestions through one filter, `PRINT_SUGGESTIONS_IN_BUILD_OUTPUT` in `crates/ynz-driver/src/build.rs`. Under `--release` the filter drops every suggestion from the printed output (the v0.4 checklist in `REF-mvp-scope.md` says `--release` "must suppress or adjust hint output"; a release build is the last step, so it prints only what needs fixing). The editor and `ynz build --json` still carry every suggestion.

**Compile-time cost.** The lint pass is one walk of the file's tree, O(N) in the node count, plus the work of each pass on the nodes it asked for; adding a rule adds no walk. It reads the memoized `check_query` and `layout_decisions_query` results and recomputes only when the file or those results change, so an unchanged file costs a cache lookup. The six `unused-*` rules, `shadowed-variables` and `constant-condition` share one `ReferenceIndex` (`lint/references.rs`), built once per file in a single O(N) walk with a scope stack, so they add that one walk and no more; the index is rebuilt only when `lint_query` reruns. None of the shipped rules needs whole-program work, so nothing is deferred to release builds. A rule that needs more than one walk's worth of work must say so in its registry entry's design doc.

**Placement.** `LintNode`, `LintPass`, `LintContext`, the walker and the dispatch table live in a `lint/` module of `ynz-typeck`, one file per concern. `LintContext` reads typeck-internal analyses (effective ownership, suspends set, layout decisions, `Int` range facts), and a separate crate would force those public and add dependency edges to every consumer. Split into a crate when the plugin API ships.

**One entry plus one check.** A rule is a `[[lint_rule]]` entry in `registry/features.toml` plus one `LintPass` implementation in `lint/passes/`, listed once in `builtin_passes()`; the sample rule `long-parameter-list` is the worked example. A test fails if a registry rule has neither a pass nor a legacy firing site (`soa.rs`, `false_sharing.rs` and the `prefer-yielding-sleep` site in `check.rs` keep calling `lint_diagnostic`; moving them onto passes is separate work), or if a pass names a rule the registry lacks. The Tier 1 rules `duplicate-import-name`, `out-of-bounds-literal` and `out-of-precision-literal` are also firing sites, not passes, because they need cross-file resolution, the receiver's type, or the parser; `lint_diagnostic` lives in `ynz-diagnostics` so the parser can call it.

**LintNode.** A concept-named enum covering every AST item (6), statement (10) and expression (22) kind, translated from `ynz-ast` in one file, so a rule never matches `ynz_ast` variants itself. `LintPass::interested_in()` returns kinds, the walker builds the dispatch table once and walks each file once.

**LintContext.** Holds the file's `CheckOutput`, the layout decisions, per-file state for a rule that must compare nodes across the file (`with_file_state`, one value per type, used by `duplicate-code`), and a `LintAnalyses` struct of derived facts (ownership, suspension, and later the shared flow analysis). A rule reads a fact through `ctx.analyses()`; adding a fact adds a field to `LintAnalyses` and changes no `LintPass`. `LintAnalyses` also carries the file's `ReferenceIndex` (names used as values or in type positions, `dynamic` contracts, names in exported signatures, never-read `let` bindings and parameters), `CheckOutput::referenced_names` (the check pass's own record of which names an import is used for, the only source `unused-imports` reads) and `CheckOutput::contract_methods` (every contract's method names, imported contracts included). A rule never re-derives a fact an existing pass computes (Authoritative Derivation): `prefer-fixed-when-immutable` and `mutable-when-const-suffices` read the analysis the IDE hint already uses.

**Tier 1 and the registry.** The registry accepts `severity = "error"` for a `[[lint_rule]]` entry only for the five Tier 1 rules (`TIER_1_ERROR_RULES` in `crates/ynz-registry/build.rs`); `lint_diagnostic` maps it to `Severity::Error` through `effective_severity`. `type-naming` and `variable-naming` are passes, so like every pass they report only after the file's other errors are fixed; the other three stop the build at their own firing site.

**Scope.** `lint_query` is per file. A rule that needs facts from other files (`unused-exports`) is a project-level query: `project_lint_query(db, project)` in `lint/project.rs`, its own salsa query beside `lint_query`, over the singleton input `ProjectFiles` (the files of the project). `ynz build <project>`, `ynz build --json <project>` and the LSP set `ProjectFiles` and merge its diagnostics into the same stream; a single-file build leaves it empty, so it reports nothing. Design in the `unused-exports` row of the audit below.

## v0.4 Rule Audit

Each of the 34 rules checked against the auto-promotion rule (a lint suggestion needs a codegen promotion wherever one is possible; the lint alone is banned) and the teaching-surfaces rule (WHAT, a copyable WHAT INSTEAD, a contextual WHY, no jargon). State is on `main`.

| Rule | On main today | Verdict |
|------|---------------|---------|
| `type-naming` | shipped (v0.4, `lint/passes/type_naming.rs`): a `LintPass` on shape and options names. The `type` keyword refusal (`lexer.rs`) and the missing-name parse error (`parser.rs`) are separate errors and stay | shipped; the example is `shape player`, not `type player` |
| `variable-naming` | shipped (v0.4, `lint/passes/variable_naming.rs`): a `LintPass` on function, parameter, `let`/`const`, `for` and namespace-import names; top-level `const` names are included, so `MAX_ORDERS` is an error | shipped; the fix is the renamed identifier |
| `duplicate-import-name` | shipped (v0.4): the two firing sites in `resolve_import.rs` render the registry entry through `lint_diagnostic` (`duplicate_import_name.rs`); it needs the importing file's other files, so it is not a `LintPass` | shipped |
| `out-of-bounds-literal` | shipped (v0.4): `check.rs` reports a literal index at or past the known length of a `Fixed` list, for reads and for index assignment, and at or past the length of a string literal or a local `const` string, for bracket reads (`out_of_bounds_literal.rs`); it needs the receiver's type, which a `LintPass` does not have. A parameter written `Fixed<T>` with no length is not checked, because its length differs per caller. A `let` the user wrote as `Array<T>` is checked like a `Fixed` list when the compiler stores it as one (`array_promotion`), because a read and a write past the end of an `Array` both stop the task. `Array` lengths are not known at compile time otherwise, so `ynz_array_set`'s runtime comment holds only for `Fixed` | shipped |
| `out-of-precision-literal` | shipped (v0.4): the parser reports a `Number<N>` literal outside 1 to 4096 through `lint_diagnostic` (`out_of_precision_literal.rs`); a non-literal `N` keeps the older parse error | shipped |
| `unused-imports` | registry pass `unused_imports.rs`; reads `CheckOutput::referenced_names`; keeps the `UnusedImport` kind (its `kind_name` is the rule name, so the LSP code is `unused-imports`) for the quick fix that removes the import line | ships |
| `unused-variables`, `unused-private-functions`, `unused-private-types` | registry passes. `unused-variables` reports a `let` or `const` that no read reaches (an assignment is not a read; loop variables are not reported); `unused-private-functions` skips exported functions, `entrypoint` and functions a contract names; `unused-private-types` reports shapes and options never named anywhere in the file | ship; Yinz has no `_` convention, so the fix is "remove it", keeping a call that has side effects |
| `unused-exports` | built on card #4763 as the project-level query `project_lint_query`, a Tier 2 warning reported on the `export` word of an exported function, shape, options or constant. It runs only when some file of the project declares `function entrypoint`, because a library's exports are its public interface, and it stays silent while any file has an error, because an unresolved import would make an export look unused. An export counts as used when another file imports it by name (also under an alias), imports its module as a namespace, or re-exports it; when an export that is used names it in its signature (a shape in a parameter, return type or field, a contract it follows, a shape it extends); and a function that follows a contract or is `entrypoint` is never reported. An import in the same file never counts. The advice is picked from the item's use in its own file (the same `ReferenceIndex` the `unused-private-*` rules read), so that following it builds and leaves no new warning: a function, shape or options the file uses gets "remove `export`, or import it where it is needed"; one the file never uses gets "delete it, or import it", because a private one would trigger `unused-private-functions` or `unused-private-types`; a constant gets "delete it" only, because a top-level `const` builds only with `export` and another file cannot import a constant yet (module constants are not type-checked, only walked for references). A constant that its own file reads (today only from another constant's initializer) is never reported; its signature names count as used. When the item is the file's only export and the file has no imports, the advice adds that the file then builds only with its own `entrypoint`. No promotion applies: nothing faster exists for an export nobody imports, the same as the six `unused-*` rules. Compile cost: `project_facts_query` runs once per file, memoized, and reads the file's items (export names, signature names, import list; O(items)); `project_lint_query` then joins the facts, O(files + imports + exports), and one `canonicalize` per import to resolve the module path (the type checker's own `resolve_module_path`). It never runs inside the per-file `lint_query`, and it runs in every project build, `--json` build and LSP run, because nothing here is slow enough to wait for `--release`. Measured (release build, in-process, after every file was checked and linted): the `pirates-roster` example, 6 files, 0.17 ms cold beside 47 ms of per-file check and lint (0.4 %), 20 µs after an edit to one file; a synthetic project of 201 files with one import each, 3.8 ms cold beside 19 ms (about 20 %, on files of three lines), 2.2 ms after an edit to one file; asking again with nothing changed is a cache read, about 0.1 µs |
| `unused-function-parameters` | registry pass; skips exported functions, functions a contract names, and `self` | ships for private functions that follow no contract; an exported or contract-bound parameter is part of an interface and is not flagged |
| `dead-code` / `unreachable-after-return` | passes `dead_code.rs`, `unreachable_after_return.rs` (shared helper `dead_statements.rs`); the `check.rs` emitter is removed | ship as two Tier 2 warnings that read one producer, `return_paths::analyze_return_paths`, whose `dead_code` now lists one run per block (first dead statement to last) with its cause. `unreachable-after-return`: the run follows a `return`. `dead-code`: the run follows a `when` that returns in every case and covers every value (`UnionFlow::covering_matches`, the analysis typeck and codegen already read), or a `while (true)` loop (Yinz has no `break`, so only a `return` leaves it; a loop on a named `const` is not reported). The old emitter warned only in functions that return a value and once per dead statement; the passes run for every function, once per run. An endless loop does not make the function count as returning (unchanged) |
| `shadowed-variables` | shipped (v0.4, `lint/passes/shadowed_variables.rs`): redeclaring a name is allowed (codegen relies on it) | ships as a Tier 2 warning on a `let`, `const` or `for` variable whose name a parameter, an earlier variable or a loop variable of an enclosing block already has; the same name twice in one block, and two loops in a row that reuse a loop variable, are not reported. It reads the `ReferenceIndex` scope stack (the one walk the `unused-*` rules share), so it adds no walk. WHAT INSTEAD renames the inner name (`total2`), and adds "drop `let`" for a `let` |
| `mutable-when-const-suffices` | muted Replacement hint `let_to_const_promotion` | shipped as Tier 3 (`lint/passes/mutable_when_const_suffices.rs`): the Auto-Promotion rule names the lint of a promotion "Tier 3 lint suggestion"; promotion and hint exist, and the lint reads the hint's analysis through `LintAnalyses::let_to_const_hints` (`let_to_const_promotion_hints`, one salsa-cached query the editor hint also reads), reporting on the `let` keyword the hint marks, so it never fires where the compiler does not treat the binding as `const` |
| `unused-follows` | registry pass; a shape's `follows X` counts as used when a `dynamic X` or a `<T follows X>` appears in the file, or one of `X`'s methods is called; skips exported shapes and shapes named in an exported signature | ships; says "shape", not "type" |
| `assignment-in-condition` | `Assign` is a statement, so `if (x = 5)` already stops the parser at "Expected `)`" | not a lint: a parse error with the three Teaching Surfaces slots (WHAT: `=` assigns here, WHAT INSTEAD: `==` to compare, WHY). Today `if (x = 5)` prints three unrelated errors (`Expected )`, `Expected {`, `` `=` cannot appear here``), which fails Teaching Surfaces; the better message is built on card #4357: `Parser::parse_condition` reads the condition of an `if` or `while`, and a `=` after it reports the registry template `AssignmentInCondition` once, at the `=`, skips the assigned value and returns `Expr::Error` for the whole `target = value` as the condition, so type checking reports nothing after it (`v04_assignment_in_condition.rs` asserts a build prints exactly one error). The written target (`p.score`, `scores[0]`) comes from the tokens before the `=` |
| `empty-error-handling` | shipped (v0.4, `lint/passes/empty_error_handling.rs`) | ships as a Tier 2 warning on an `if` whose condition is `value.failed()` and whose block holds no statement. A block with a statement, even only `return`, counts as reacting |
| `identical-branches` | shipped (v0.4, `lint/passes/identical_branches.rs`) | ships as a Tier 2 warning in two forms, since Yinz has no `else` block: a `when` with an `else =>` arm whose every body has one fingerprint (the `duplicate-code` fingerprint of the body with its local names renamed, so `let a = 1` and `let b = 1` match), and an `if` whose block is one `return` followed at once by an equal `return`. When the condition or scrutinee contains a call, WHAT INSTEAD keeps the call as a statement of its own, so the advised fix never drops a side effect. A multi-case `if` with no `else =>` is not reported, because a value no case names runs nothing, which is a different branch |
| `constant-condition` | shipped (v0.4, `lint/passes/constant_condition.rs`) | ships as a Tier 2 warning on an `if` or `while` whose condition is `true`, `false`, `not` of one, or a name that resolves to a `const` set to a boolean literal (the innermost local declaration, else a top-level `const` of the file). It skips `while (true)` and any `while` whose condition is always true, because an endless loop is written that way on purpose. It reads `ReferenceIndex::constant_condition`, filled in the same walk. A condition the compiler could fold (`1 == 1`) or a `const` from another file is not reported |
| `unnecessary-wait` | pass `unnecessary_wait.rs`; the `check.rs` emitters are removed | ships; moved out of `check.rs` so it runs through `lint_query` like every other rule (it now reports only once the file has no errors). Ships with the meaning the code has: a `wait` on a call that cannot suspend is *redundant*, because the call has finished before the next line runs, and the `wait` is fine to keep for clarity (`REF-concurrency.md` says both: "redundant" for a data-dependent call, "makes that intent clear" for a loop). The call cannot suspend when it is `print`, `range`, `sleepBlocking` or `sensitive`, or a function of the file or an import that is not in the effective suspend set (`build_effective_suspend_set`, the set codegen and the wait-point hint read), exposed as `LintAnalyses::non_suspending_functions`. The old `WaitOnNonMayBlockWarning` template and its two `check.rs` emitters are removed; the wording is the `unnecessary-wait` registry entry |
| `string-concat-in-loop` | missing; the registry text and the Tier 2 list name `result = result + chunk`, which does not compile (Yinz has no `+` for strings, `REF-strings.md`), and a `strings.builder`, which does not exist | renamed `string-appended-in-place`, Tier 3 (a performance suggestion; Tier 2 is for what "indicates bugs"), built on card #4447 with its promotion: a `let` string whose every later write is `` name = `${name}...` `` and sits in a loop is grown in place instead of rebuilt each pass. Codegen promotion plus lint, no IDE hint (no typeable form: the language has no builder). Design and measurement in [`IMP-strings.md`](IMP-strings.md) "Strings Grown in Place by a Loop" |
| `use-int-for-whole-numbers` | missing | renamed `prefer-int-when-whole-number`; deferred, not built on card #4447. The promotion pays where it applies (a `Number` counter measured about 24 times slower than an `Int` one), but the proof that keeps it behavior-identical does not exist: the range analysis tracks `Int` only, and its loop bounds do not cover a loop over a list, so almost no real loop would qualify. Trigger and design in [`IMP-numeric-types.md`](IMP-numeric-types.md) "`Number` Counters Held as `Int` (deferred)" |
| `avoid-float-for-finance` | pass `avoid_float_for_finance.rs` | ships: fires on a `let` or `const` annotated `Float` whose name holds a word from `MONEY_WORDS` (split at capital letters and `_`, so `unitTax` fires and `syntax` does not) and whose value is a decimal literal (any other initializer is a `Float` expression, and a one-line `Number` declaration of it would not build); no promotion is possible because the values differ, and the user wrote `Float` explicitly |
| `use-shape-for-static-keys` | missing | renamed `prefer-shape-when-static-keys`, built on card #4447 with its promotion: a never-grown `Map` literal read and written only by literal keys is stored as one fixed slot per key, so each read is a constant offset. Codegen promotion, muted Replacement hint and Tier 3 lint (a shape is typeable). Design and measurement in [`IMP-collections.md`](IMP-collections.md) "Auto-promotion: `Map<K, V>` → `shape` (static keys)" |
| `prefer-fixed-when-immutable` | muted Replacement hint plus codegen promotion (both built) | ships, built: the lint reads the hint's analysis, `promoted_array_lets`, through one function (`promoted_array_lets_of_function`), so it never fires where the compiler does not promote |
| `prefer-no-redundant-is` | pass `prefer_no_redundant_is.rs` | ships; no promotion applies (removing the check gives the same program). Fires on `x is V` when `narrow::check_is_always_true` holds for the type typeck recorded for `x` (`LintAnalyses::expr_types`): `x` is not a union and is a `V`, which covers a declared non-union, a binding an earlier `is` check, `is` arm or assignment already showed to hold `V`. O(1) per `is` node |
| `max-function-length`, `max-nesting-depth` | passes `max_function_length.rs`, `max_nesting_depth.rs` | ship; no promotion applies (the compiler cannot pick a better split). The fix names the specific block to extract, never just "split": for length, the biggest `if`/`while`/`for`/`match` block of the function (at least 5 lines), else the step in the middle; for depth, the block that opens level 5 (fires once, on the block with 4 blocks around it). The limits, 50 lines and 4 levels, sit well below the parser's hard nesting error (256) |
| `long-parameter-list` | missing | ships; the fix is a `shape` holding the parameters (not an "options object") |
| `single-letter-variables` | pass `single_letter_variables.rs` | ships; no promotion applies. Fires on a one-letter `let` or `const` only when a name can be taken from the initializer: a field read, a call or a method call (a leading `get`, `fetch`, `load`, `read`, `find`, `compute`, `calculate`, `make`, `create` or `build` is dropped; a method on a plain variable is named `variableMethod`). `let i = 0` stays quiet |
| `magic-numbers` | pass `magic_numbers.rs` | ships; no promotion applies (a named `const` and a bare number compile to the same program). Fires on a number other than 0, 1 and -1 that is an operand of a binary operation (a calculation or a comparison). Exempt, because something already names the number: a `let`/`const` initializer, an `export const` (Yinz has no top-level `const` without `export`, so the fix is a local `const` on the line above), array, map and shape literal data, a call argument (the parameter it fills names it) and a `return` value (the function names it). Call arguments are exempt because `describe(`Ana`, 1, 2, 3, 4)` is ordinary code and would otherwise print three suggestions |
| `duplicate-code` | passes `duplicate_code.rs`, `function_fingerprint.rs` | ships per file: functions with equal signatures (parameter types, ownership, return text) and equal bodies after renaming parameters and locals, at least 5 statements (nested ones count). Literals, operators, called names and field names must match. Runs incrementally: inside the per-file cached `lint_query`, so an unchanged file costs a cache lookup, and nothing waits for a release build. Cost: one extra walk over each function body to build its fingerprint, plus one hash-table lookup per function, O(N) in the file's statements. The first function with a fingerprint is kept, each later one fires. No promotion applies |
| `int-loop-checks-batched` | One per loop that codegen checks for overflow once after the loop (a pure `Int` accumulation `for` loop over a struct-of-arrays list, found by `int_loop_batching.rs`). Codegen promotion plus lint, no IDE hint (no typeable form). A `LintPass` in `lint/passes/` reading the loop facts through `LintAnalyses.int_ranges`. See [`IMP-numeric-types.md`](IMP-numeric-types.md) "`Int` Accumulation Loops: One Batched Overflow Check" |
| `loop-unrolled-by-two` | One per loop that codegen asks LLVM to run two turns per pass (a plain, innermost, call-free loop that reads a list item and has no known trip count of 32 or less, decided by `loop_unroll.rs`). Codegen promotion plus lint, no IDE hint (no typeable form). A `FunctionLintPass` in `lint/passes/` reading the loop list through `LintAnalyses.int_ranges`. See [`IMP-control-flow.md`](IMP-control-flow.md) "Loops Unrolled by 2, Only Where It Pays" |
| `debug-prints-in-production` | missing | deferred. Its WHAT INSTEAD names `log.info()`, which does not exist until the `log` module ships in v0.11 (`REF-mvp-scope.md`), so no copyable fix exists today (Teaching Surfaces). Trigger: `log` ships (v0.11), as `prefer-log-over-print` |
| `large-background-copy` | registered; both `check.rs` sites report it through `large_background_copy.rs` | ships as a Tier 3 suggestion: this section's tier text ("Tier 2 indicates bugs", Tier 3 "performance") and Auto-Promotion's "Tier 3 lint suggestion" put it there; the promotion exists: a value not read after the `background` call is handed to the task without a copy. The registry severity, the code, `REF-linting.md` and the tests say suggestion |

Lint rule IDs are fixed once a rule ships. No rule above has shipped, so the changes in this table are free now.

## Initial Rule Set (v0.4 launch)

The full curated initial set, organized by tier. The audit above says which rules ship in v0.4.

### Tier 1 — Errors (block compile)

These enforce Yinz language fundamentals. Violating them creates ambiguity that the language can't handle.

| Rule | Catches |
|------|---------|
| `type-naming` | Types must start with capital letter (Golden Rule 10). `shape player` is an error. |
| `variable-naming` | Variables/functions/modules must start with lowercase. `function FetchUser` is an error. |
| `duplicate-import-name` | Same name imported twice without alias. Forces explicit disambiguation. |
| `out-of-bounds-literal` | `Fixed<T>` of size N (or an `Array<T>` the compiler stores as one), or a `String` whose length the compiler knows (a string literal, or a local `const` bound to one), accessed with literal index ≥ N. |
| `out-of-precision-literal` | `Number<N>` with N > 4096 (the cap from [`docs/internal/implementation/IMP-numeric-types.md`](IMP-numeric-types.md)). |

### Tier 2 — Warnings (compile succeeds, message visible)

Real problems that don't break immediately but indicate bugs.

| Rule | Catches |
|------|---------|
| `unused-imports` | `import { foo } from `...`` where `foo` isn't used |
| `unused-variables` | `let x = ...` where `x` is never read |
| `unused-private-functions` | Functions defined but never called within the file |
| `unused-private-types` | Shapes, options and contracts defined but never referenced |
| `unused-exports` | Exported but never imported anywhere in the project (only in a project that has an `entrypoint`) |
| `unused-function-parameters` | Parameter declared but never used in function body |
| `dead-code` | Compiler-provable unreachable paths |
| `unreachable-after-return` | Code after a definite `return` |
| `shadowed-variables` | Re-declaring a name in nested scope |
| `unused-follows` | Shape declares `follows X` but uses no contract methods |
| `assignment-in-condition` | Not a lint — `if (x = 5)` is a parse error, because assignment is a statement. The parser error says `=` assigns and `==` compares |
| `empty-error-handling` | Catching `.failed()` and doing nothing — silent failure |
| `identical-branches` | Both `if` arms return the same value — condition has no effect |
| `constant-condition` | `if (debug)` where `debug` is a known-`false` const — code never runs |
| `unnecessary-wait` | `wait` on a call that cannot suspend — the `wait` is redundant |

### Tier 3 — Suggestions (lowest urgency)

The "compiler-as-teacher" tier. About code quality, performance, and pedagogy, not strict correctness.

| Rule | Suggests |
|------|----------|
| `prefer-int-when-whole-number` | Deferred, see the audit: a `Number` counter written `0.0` and only ever stepped by whole numbers — suggest `Int` (faster) |
| `string-appended-in-place` | One per `let` string that a loop grows with `` name = `${name}...` `` and the compiler grows in place. Codegen promotion plus lint, no IDE hint (no typeable form). See [`IMP-strings.md`](IMP-strings.md) "Strings Grown in Place by a Loop" |
| `large-background-copy` | `background fn(largeData)` where the data is reused after — the compiler already hands over a value that is not read again; restructure so it is not read after the call |
| `avoid-float-for-finance` | `let price: Float = 19.99` — suggest `Number` (exact decimal) |
| `prefer-shape-when-static-keys` | A `Map<String, V>` literal whose keys are all literals and that is only read and written by literal keys — the compiler already stores it as one slot per key; the lint suggests the `shape` that says so. See [`IMP-collections.md`](IMP-collections.md) "Auto-promotion: `Map<K, V>` → `shape` (static keys)" |
| `prefer-fixed-when-immutable` | `Array<T>` that `promoted_array_lets` proves never grown — the compiler already promotes it to `Fixed<T>` codegen; the lint suggests writing `Fixed<T>` explicitly for source clarity. Hybrid model — see [`docs/internal/implementation/IMP-collections.md`](IMP-collections.md) "Auto-promotion" section |
| `mutable-when-const-suffices` | `let x = ...` where `x` is never reassigned, mutated or lent — the compiler already treats the binding as read-only; the lint suggests writing `const` for source clarity. Same hybrid model as `prefer-fixed-when-immutable` |
| `max-function-length` | Functions over 50 lines (default, configurable) — suggest splitting |
| `max-nesting-depth` | More than 4 levels of nesting (configurable) — suggest restructuring |
| `long-parameter-list` | 5+ params (configurable) — suggest grouping them into a `shape` |
| `single-letter-variables` | `let x = ...` outside `for (i in ...)` — suggest descriptive name |
| `magic-numbers` | Numeric literals other than 0, 1, -1 — suggest named constant |
| `duplicate-code` | Two functions/blocks with identical logic — suggest extraction |
| `int-overflow-checks-removed` | One per function where a loop with an exactly known limit let `int_range_query` prove an accumulator's `Int` `+`, `-` or `*` cannot overflow, and codegen left out its check. Codegen promotion plus lint, no IDE hint (no typeable form). A `LintPass` in `lint/passes/` reading the range facts through `LintAnalyses`. See [`IMP-numeric-types.md`](IMP-numeric-types.md) "`Int` Overflow-Check Removal by Range Proofs" |
| `debug-prints-in-production` | Deferred until `log` ships (v0.11), as `prefer-log-over-print` |

**Module-specific rules ship with each module's version** (v0.5 file system rules, v0.6 math rules, etc.). They're not in the v0.4 launch set; they expand the suggestion tier as the stdlib grows.

---

## Three-Part Diagnostic Format — Required

Every lint diagnostic — errors, warnings, suggestions — follows the WHAT / WHAT-INSTEAD / WHY format defined in [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md):

```
[severity tier]: [WHAT — concise statement of the issue]

  [WHAT TO DO INSTEAD — corrected code, ready to copy]

  [WHY — performance, correctness, idiomatic Yinz, or convention]
```

**Example (suggestion tier):**

```
SUGGESTION: This map's keys are all compile-time string literals.

  Consider a shape instead:
    shape Scores {
      alice: Int
      bob: Int
      charlie: Int
    }
    let scores: Scores = { alice: 90, bob: 85, charlie: 78 }

  Why: A shape field sits at a fixed place in memory, so reading it is one
       step. A map looks the key up each time. Your keys never change, so a
       shape gives the same answers faster, and you write scores.alice.
```

A diagnostic missing any of the three parts is not Yinz-compliant. This is enforced through code review when new rules are added.

---

## Compile Speed — Design Principle

Runtime performance is never sacrificed for compile speed. But compile speed is aggressively optimized through incremental compilation, caching, and smart dependency tracking.

**Not a golden rule**: The 13 golden rules describe the language from the user's perspective. Compile speed is a compiler implementation goal. Full design: [`docs/internal/implementation/IMP-compiler.md`](IMP-compiler.md).

**Debug vs release builds**: `ynz build` = the full optimizer with debug information and every dev-only switch. `ynz build --release` = the same optimizer, stripped, with the dev-only switches left out ([`IMP-release-mode.md`](IMP-release-mode.md)). Development uses the normal build. Production uses release. These are different binaries — never deploy a normal build.

---

## Rule ID Stability

Every rule has a stable, addressable ID (`type-naming`, `prefer-shape-when-static-keys`, etc.) so v1.x config files can reference them. Rule IDs never change once shipped — renaming a rule means shipping the new ID AND keeping the old as a deprecated alias.

Rule IDs are also how custom-rules.md cross-references work and how the IDE shows users which rule produced a diagnostic.
