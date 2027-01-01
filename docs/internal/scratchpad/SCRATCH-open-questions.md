---
name: "SCRATCH-open-questions"
description: "Design decisions that haven't been made yet, and locked designs with no code yet. When one is resolved or built, move it to its dedicated design file and remove the entry here."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Open Questions

Design decisions that haven't been made yet. When one is resolved, move it to its dedicated design file and remove the entry here.

Resolved questions are NOT listed here — see [`docs/README.md`](../../README.md) for the index of resolved topics.

Deferred features (decided not to ship in v0.1) are documented per-version in [`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md) under the version where they're planned to land.

---

## Metaprogramming Mechanism — Commit to ONE

**Decision deferred; commitment locked**: when Yinz adds metaprogramming (compile-time code generation, derive macros, attribute macros, or any user-defined compile-time code transformation), it will ship **exactly one** mechanism. Not two systems "for different use cases." Not a v1 with a later v2 layered on top.

**Why this commitment is locked now even though the choice isn't**: Rust shipped `macro_rules!` with 1.0 (2015), then procedural macros in 1.30 (2018), and is developing a third system (declarative macros 2.0). RFC 1584 explicitly states the second system was designed because "there are several changes to the declarative macro system which are desirable but not backwards compatible" (https://rust-lang.github.io/rfcs/1584-macros.html). Result: every Rust developer must learn both systems to read existing crates; tooling (rust-analyzer, IDE expansion, debugger) had to be rewritten for each; the two systems will coexist forever. The cost compounds with every year and crate added.

The Rust lesson: a second mechanism is never additive — it splits the learning surface, the tooling, and the ecosystem.

**Trigger to decide which mechanism**: when a real Yinz use case needs metaprogramming AND cannot be handled by the compiler's built-in codegen (per [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) on serialization), pick the single mechanism. Candidate models to evaluate at decision time:
- **Compiler-driven derives only** (no user-facing macro syntax): user marks a `shape` with a derive attribute; compiler generates the implementation. Simpler, less expressive.
- **Token-level macros** (Rust proc-macro style): user-defined functions that transform AST. More expressive, more complex tooling.
- **Comptime evaluation** (Zig/D style): functions marked `comptime` execute at compile time, can generate code as values. Different mental model, potentially debugger-friendly.

When the trigger fires (a real use case needs metaprogramming), Patrick decides among these (or adds a candidate). Until then, this stays in open-questions as a locked commitment to "exactly one."

**Cross-references**: `lockin-stdlib-and-syntax.md` Finding #22 for the Rust dual-system pain.

---

## Network Module Design — `request` and `server` (HTTP, both directions)

When v0.15 (`request`, outbound) and v0.21 (`server`, inbound) come up for implementation, each needs a focused design session. General shape is locked; specifics need work.

### `request` (v0.15) — outbound, three-tier

**Tier 1 — High-level helpers:** `request.get(url)`, `request.post(url, body)`, `request.put(url, body)`, `request.delete(url)`, `request.websocket(url)`. The common-case API, dot-method-first.

**Tier 2 — Mid-level builder:** `request.build()` returns a configurable Request value; the caller mutates it step-by-step (``req.method(`PATCH`)``, `req.header(name, value)`, `req.timeout(5)`, then `req.send()`). No method chaining per Golden Rule 9.

**Tier 3 — Low-level socket access:** `net.tcp.connect(host, port)` returning a raw socket. The floor of the user-accessible network stack. Framework authors can build their own routing layer, their own protocol implementations, anything on top of this. Going lower means FFI (deferred to v2+).

**Open sub-questions for the v0.15 design session:**

- Exact dot-method names for the builder configuration (`.method(...)` vs `.setMethod(...)`?, `.header(name, value)` vs `.headers({...})` plural?)
- WebSocket lifecycle — connect, message events, close handling. Builds on FallibleIterable contract per [`docs/internal/implementation/IMP-iterables.md`](../implementation/IMP-iterables.md)?
- TLS configuration — defaults to validating certs; how to opt out for self-signed in dev?
- Streaming bodies — for large uploads/downloads, can the body be an iterable?
- Cookie handling — first-class or always manual headers?
- Proxy support — env var detection (`HTTP_PROXY`) automatic, or always explicit?

### `server` (v0.21) — inbound

Module-singleton API: `server.route(method, path, handler)`, `server.middleware(fn)`, `server.listen(port)`. Shares `Request` / `Response` types with `request`.

**Open sub-questions for the v0.21 design session:**

- Handler signature shape — single `Request` argument vs split (`req`, `params`, `body`)?
- Middleware composition — ordering rules, short-circuit / abort semantics
- Path matching — `:id` placeholders, wildcard segments, regex routes?
- Multi-server-per-process — single singleton enough, or do we need a `Server` shape you can create several of for niche cases (admin port + public port)?
- Error handler hook — how does an unhandled `errors` propagation surface as a 5xx?
- Static file serving — bundled in `server`, or separate module?

These get answered when each version is up to design. Not blockers for v0.1-v0.14.

---

## Actor Primitives (if ever added)

If Yinz adds actor primitives beyond the current `background` + supervisor model: type messages from day 1. Akka's migration from untyped to typed actors (2009→2019) required near-complete rewrites of all actor code. Retrofitting type safety onto untyped message passing is a full rewrite, not an upgrade.

---

## Specialization (if `follows` ever needs it)

Rust's specialization (RFC 1210, 2015) has been unstable for 11 years because it creates a soundness hole: interaction with lifetime dispatch allows deriving `'static` from non-`'static` references without `unsafe`. The stdlib uses a restricted internal subset (`min_specialization`) but users cannot.

Yinz's `follows` constraints are simpler — no blanket impls, no `impl<T: Bound> Contract for T` patterns in v0.1. Specialization may never be needed. If it ever is, the Rust soundness research (Ralf Jung, Aaron Turon) must be reviewed first; don't ship specialization without resolving the lifetime-dispatch interaction.

---

## Workspace / Multi-Package Projects (v0.22+)

### Proposed model (discussed 2026-05-18, ships convention locked 2026-05-20)

Root-relative imports + tree shaking make most of the TypeScript monorepo machinery unnecessary. The proposed model:

- **Single `yinz.toml` at the project root** — one place for all dependencies. Tree shaking ensures each binary only contains what its entrypoint actually uses; dep listing all services' deps together doesn't inflate any individual binary.
- **`[entries]` table for named entrypoints**:
  ```toml
  [entries]
  calculator = "ships/calculator/entrypoint.ynz"
  greeter    = "ships/greeter/entrypoint.ynz"
  gateway    = "ships/gateway/entrypoint.ynz"
  ```
- **CLI entry override**: `ynz build calculator` or `ynz build ships/calculator/entrypoint.ynz` — building one ship doesn't require a per-ship toml.
- **Shared code is just a folder**: `shared/`, `lib/`, or any name. Imported root-relatively from any ship. No barrel files, no path mapping, no package.json workspace:* dance.
- **Ship-level dep override for the rare conflict case**: when two ships genuinely need different versions of the same third-party dep, an `[entries.calculator.dependencies]` override table (or similar) resolves it without splitting into separate toml files.

### Vocabulary — "ships"

Each named entry in `[entries]` is a **ship**. The fleet metaphor matches the model: each ship is one binary that sails independently to its users, but they're all built from one project, share one yinz.toml, and share one lockfile.

The **`ships/` folder** is the canonical convention for housing each ship's entrypoint:

```
project/
  yinz.toml              # [entries] declares the fleet
  shared/                # plain folder, root-relative imports
  ships/
    calculator/entrypoint.ynz
    greeter/entrypoint.ynz
```

**The folder name is a convention, not a requirement.** `[entries]` accepts any path; `apps/`, `services/`, `bin/`, anything works. But the canonical Yinz convention — used in scaffolding (`ynz ship new <name>` when it lands), examples (`examples/stadium-fleet/`), and docs — is `ships/`.

Pittsburgh-flavored pick (Pirates), 5-letter typo-resistant, library-ship vs binary-ship distinction reads cleanly, and `ynz ship new` is good CLI ergonomics.

### Concrete example

See `examples/stadium-fleet/` for a runnable-once-v0.22-lands demo project showing a single `yinz.toml` with two binary ships, one shared folder, root-relative cross-folder imports, and the build commands the `[entries]` table enables.

Single-entry layout (the v0.1 default, ~95% case) is demonstrated by `examples/pirates-roster/` — same one-yinz.toml model but with `entry =` instead of `[entries]`, and no `ships/` folder needed. See [`examples/README.md`](../../../examples/README.md) for when to pick which.

### What v0.22 has to add to the compiler

1. `[entries]` parsing in yinz.toml (alongside / mutually exclusive with single `entry =`).
2. `ynz build <name>` arg-or-flag plumbing that resolves a name from `[entries]` to a path.
3. `ynz build` (no arg) loops through every `[entries]` member and produces each binary.
4. Default-build-target rule: if only `entry =` is set, today's behavior; if only `[entries]` is set, no-arg build builds all; if both are set, the table wins.
5. Workspace-root discovery from a subdirectory: walk up to find the `yinz.toml`, then resolve paths relative to that.

These are all incremental over today's single-entry compiler. No new IR, no new typeck pass — just driver/manifest/CLI plumbing.

### Diagnostic: pre-v0.22 builds of a multi-entry project

**Observation captured 2026-05-20 from sweeping `examples/stadium-fleet/`** (the multi-entry preview demo). When today's single-entry compiler is pointed at a directory that contains multiple `entrypoint()` functions — which is the natural shape of a multi-entry project even before `[entries]` parsing lands — it produces this diagnostic:

> Error: Project has more than one `entrypoint` function — defined in `…/ships/concessions/entrypoint.ynz` and `…/ships/scoreboard/entrypoint.ynz`.

That's *technically correct* (the single-entry rule says exactly one entry per project), but it's the wrong **teaching** message for someone who's intentionally trying out the multi-entry layout per `examples/stadium-fleet/`. They get told "you have too many entrypoints" instead of "you're using the multi-entry layout; `[entries]` table parsing arrives in v0.22."

**v0.22 fix**: when the parser sees a project with no `entry =` but with multiple files containing `entrypoint()` functions, OR when it sees a `[entries]` table at all, the diagnostic should switch from "more than one `entrypoint`" to a multi-entry-aware path:

- If `[entries]` is present in yinz.toml → parse it, build the named entries (the new behavior).
- If multiple `entrypoint` functions exist with no `[entries]` table → emit a teaching diagnostic that points the user at `examples/stadium-fleet/` and [`examples/README.md`](../../../examples/README.md) for the multi-entry layout, suggesting they add an `[entries]` table.

The current "more than one entrypoint" error message is a candidate to rewrite as a `entries-table-suggestion` lint that fires post-parse, ahead of the single-entry uniqueness check, so the user gets the welcoming "did you mean multi-entry?" message rather than the harsh "too many entrypoints" error.

### Cargo feature-unification problem

When workspace support is designed, the Cargo feature unification problem must be addressed explicitly: in Cargo, when multiple workspace members share a dependency, Cargo unifies all enabled features into one build — so a feature enabled by any member is enabled for all of them, even members that shouldn't have it. This causes unwanted build dependencies (e.g., needing cmake on machines building only a subset of the workspace) and binary size inflation.

The single-root-toml model above sidesteps this if Yinz has no feature-flag system (v0.1 does not). If feature flags are ever added, feature resolution must scope per-entrypoint, not unify across all entries. Don't default to unified without consciously choosing it.

---



---

## Formatter — Trailing Comment Alignment (v0.2-M3 directive)

**Locked directive for `ynz fmt` (v0.2-M3)**: trailing inline comments after real code are aligned within contiguous declaration blocks. Whole-line comments (single OR multi-line) are NOT aligned to the trailing-comment column — they stay at the surrounding indent level.

**Canonical example** (Patrick's `shape Symbol`):

```ynz
export shape Symbol {
    symbol: String          // aapl
    name: String            // apple
    assetClass: AssetClass  // stock
    exchange: String        // nyse

    sector: String
    industry: String

    float: Number           // 19_822_143
    marketCap: Number       // 5_712_092

    // lastSyncedAt: datetime
}
```

The four `symbol`/`name`/`assetClass`/`exchange` trailing comments align in a column. The `float`/`marketCap` pair forms a SEPARATE alignment block (blank line broke it). `// lastSyncedAt: datetime` is a whole-line comment — anchored to the field's indent column, not pushed out to align with the trailing-comment column above.

**Rules**:
1. Trailing comments (`code  // text`) within a contiguous run of declarations align to the rightmost code-end-column in the run, plus two spaces.
2. **Blank line breaks the run.** Each contiguous declaration block aligns independently.
3. **Whole-line comments** (line starts with `//`) are anchored to the surrounding indent level. They do NOT extend or join the trailing-comment alignment.
4. **Multi-line whole-line comment blocks** (consecutive `//` lines) stay at indent level — never aligned to a trailing-comment column.
5. Applies inside `shape` field declarations, `options` choices, `const` blocks of homogeneous declarations, and any other "table-like" declaration context. Does NOT apply inside function bodies (statements don't form alignment groups — each statement is its own thing).

**Why this is locked, not configurable**: per v0.2 constraint "`ynz fmt` is opinionated, zero-config" (roadmap `v0-2-dev-loop-tooling.md`). Alignment is either on always or off always. Patrick picked on (this directive).

**Why on always**: Yinz uses `shape` declarations heavily, fields are usually short, trailing comments are usually short "what this IS" hints. The columnar layout reads as a table. Diff-noise cost (re-flow on field add/remove) is the formatter's job to absorb, not the user's. Mixed-length-field edge case (one long field name pushes the column out to 60+) is an acceptable cost — the alternative (no alignment, ever) gives up the common-case readability win to avoid an uncommon edge case.

**Future config (NOT v0.2)**: if real Yinz codebases hit the mixed-length edge case often enough to justify it, a future version may add a per-file or per-block opt-out. v0.2 ships on-always with no opt-out per the no-config rule. Trigger to revisit: a documented pattern of Yinz codebases working around the alignment (e.g., reordering fields by length, splitting blocks artificially to avoid alignment cascade). Until that pattern emerges, no config.

**M3 research phase still locks**:
- Algorithm for finding the contiguous-declaration-block boundaries (probably: same indent level + same statement-kind + no blank lines between)
- Tab-vs-space padding character (probably: spaces only, per most modern formatters — but research phase confirms)
- Behavior when a comment line is longer than line-width (probably: alignment column wins; line wraps after the comment text; research phase confirms)
- Interaction with `///` doc comments — doc comments on fields are whole-line and stay at indent column per rule 3; trailing `///` is rare and probably banned at the lexer level for fields (a doc comment on a field belongs above the field, not after it)

**Cross-references**: `v0-2-dev-loop-tooling.md` v0.2-M3 milestone scope; [`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md) v0.2 entry (no-config opinionated formatter); [`docs/internal/implementation/IMP-doc-comments.md`](../implementation/IMP-doc-comments.md) (`///` syntax — doc comments are anchored, not aligned).

---

## CLI Flags Planned for Future Versions

Tracked so the help text reflects what currently ships and the design log remembers what's coming.

- `--release` — **SHIPPED**. See [`IMP-release-mode.md`](../implementation/IMP-release-mode.md).
- `--kernel` — kernel-mode build (no heap allocator, no panic-on-OOM, no threading).
  See [`docs/internal/implementation/IMP-no-runtime-mode.md`](../implementation/IMP-no-runtime-mode.md). Target version: v0.3 per [`docs/reference/REF-mvp-scope.md`](../../reference/REF-mvp-scope.md).
- `--reveal-sensitive` — **SHIPPED (2026-05-19 morning batch)**. Driver propagates `YNZ_REVEAL_SENSITIVE=1` to child process; runtime OnceLock reads it. Release builds leave it out ([`IMP-release-mode.md`](../implementation/IMP-release-mode.md)).

These flags are NOT in the v0.1 driver. Do not document them in `--help` until they ship.

---

<!-- Inline / Anonymous Shape Types: RESOLVED and shipped v0.1-polish 2026-05-19.
     Design decision: structural typing for anonymous shapes, nominal for named shapes.
     Implementation: canonical-name hoisting (no new Type variant).
     See docs/internal/implementation/IMP-inline-shape-types.md for the full design. -->

---

## Type Collection Ordering — Options/Shapes Must See Each Other (v0.2+)

`collect_shapes` and `collect_options` run as separate passes in the wrong order. `collect_shapes` runs first (in `module_signatures_query`) but needs to know about options type names to resolve field types like `timeframe: Timeframe`. `collect_options` runs later inside `check_query`.

**Current workaround** (2026-05-18): `collect_shapes` does a same-file pre-scan for `OptionsDecl` names and stores them in `ShapeTable.options_names`. Works for same-file only. Cross-file imported options types in shape fields still fail.

**Proper fix**: refactor to a single "type name collection" pre-pass that runs before any field type resolution:
1. Scan all module items (shapes, options, imports) to build a full `TypeNameRegistry`
2. Pass that registry to `collect_shapes` and `collect_options` instead of each doing their own pre-scans
3. Field type resolution then has full visibility of all type names regardless of file or declaration order

**Trigger**: a user creates a multi-file project where an imported options type is used in a shape field annotation. The workaround produces "not a known type" diagnostic for the imported options type.

**Removal**: when the proper fix ships, `ShapeTable.options_names` and its pre-scan in `collect_shapes` are deleted — they're superseded by the global type registry.

---

## Locked Designs, Not Built

Each design below is decided and has no code yet. Moving one into its IMP doc happens in the change that builds it.

### Closures (arrow functions)

Status: locked, not built. The parser has no arrow-function syntax and `REF-functions.md` does not describe one.

Arrow functions have three forms, by how much type information is written:

```
p => expr                       // simple: the compiler works the types out
p => { ... }                    // multi-line: the compiler works the types out
(p: T) -> R => { body }         // typed: explicit parameters and return type
```

- Same structure as a named function (parameters, return type, body), with `=>` where the function name would be.
- The return type is written only when the compiler cannot work it out from the body.
- Arrow functions are for callbacks passed to other functions. Standalone named functions use `function`, which keeps the two uses visually distinct.
- Typed closures let callbacks such as HTTP route handlers state their contract explicitly.

### Default argument values

Status: locked, not built. A parameter has no default in the AST (`Param` in `crates/ynz-ast/src/nodes.rs`); only hidden shape fields have one.

A default value is built fresh for each call that omits the argument: a default like `= []` makes a new empty array every time, so no two calls share one. A default that names an existing value is not copied for you: the compiler refuses and teaches `.copy()`.

```ynz
function addTo(items: Array<String>, list: Array<String> = []) -> Array<String> {
  ...
}
```

### The `Iterable<T>` contract, and iteration that can fail

Status: locked, not built. The parser rejects `follows` with a type argument (`shape X follows Iterable<T> { ... }`), the registry has no `Iterable` contract, and nothing defines `FallibleIterable<T>`, `file.lines`, `request.stream`, `.orSkipFailures()`, `.withErrors()`, `.logSkippedFailuresTo(sink)`, `LogSink`, `.graphemes()` or `.items()`. `.entries()` is registered with `built = false`. Today a `for` loop over a shape needs only a standalone `next` (`IMP-iterables.md`).

Contracts written as bare signatures, `change self` being the ownership word for a function that edits the iterator:

```ynz
shape Iterable<T> {
  next(change self) -> Maybe<T>
}

shape FallibleIterable<T> {
  next(change self) -> Maybe<T> errors
}
```

- In-memory iteration uses `Iterable<T>`. Iteration over I/O sources (files, network, paginated APIs) uses `FallibleIterable<T>`. The word "fallible" is a banned legacy word, so this contract name is pending the design that replaces `errors` (#4731).
- Two contracts, not one with an optional `errors`: a `follows` contract requires exact function signatures, and there is no way to say "returns `Maybe<T>` or `Maybe<T> errors`" without complicating every contract. A single contract that always returns `errors`, and swallowing errors as `none`, were rejected.
- Planned sources: `Array<T>.items()` and `FixedArray<T>.items()` give `Iterable<T>`, `Map<K,V>.entries()` gives `Iterable<MapEntry<K, V>>`, `file.lines(path)` gives `FallibleIterable<String>`, `request.stream(url)` gives `FallibleIterable<Response>`, and paginated API clients give `FallibleIterable<T>`.
- A `for` loop has the same syntax for both contracts. Over a `FallibleIterable<T>` the loop needs an `errors` context (or an explicit adapter) and passes each step's error up like a direct `errors` call (`IMP-errors.md`).
- Adapters to iterate a can-fail source from a function that cannot fail:
  - `.orSkipFailures()` is pure: it drops failed steps silently, with no I/O. A stdlib method with a pure-sounding name must be pure (`stdlib-design.md` Rule 1).
  - `.logSkippedFailuresTo(sink)` takes a `LogSink` value and logs each skipped failure; compose it before `.orSkipFailures()`.
  - `.withErrors()` returns `Iterable<Maybe<T> errors>`: each step is a value that can hold a failure, inspected with `.failed()`, `.message` and `.or()`.
  - `LogSink` is `shape LogSink { write(change self, message: String) -> Nothing }`; `terminal.stderr` and `terminal.stdout` follow it. File sinks and user-defined sinks come with the file and logging stdlib.
- Custom iterables pick the contract by answering one question, "can my iteration step fail?": a circular buffer follows `Iterable<T>`, an API pager follows `FallibleIterable<T>` with `next(change self: ApiPager<T>) -> Maybe<T> errors`. A `next` that hands out an item an array still holds needs a `.copy()` written by the author.
- `.graphemes()` makes string iteration step by grapheme; the default stays code points, the same as `.get(n)`.

### Exit codes: `process.exit`

Status: locked, not built. The registry has no `process` module.

`process.exit(1)` exits with an explicit code, and is callable from anywhere, not only at the end of `entrypoint()`. Normal completion exits with code 0.

```ynz
function entrypoint() -> Nothing {
  if (setupFailed) {
    process.exit(1)    // exit with failure code
  }
}
```

A stdlib function keeps the signature `function entrypoint() -> Nothing`: a returned exit code would need `-> Int`, which conflicts with `-> Nothing`.

### FFI: the `foreign` keyword

Status: locked, not built. `foreign` is a registered `[[deferred_language_feature]]` (`registry/features.toml`) and is not a reserved keyword. None of the mechanisms below exist in the compiler. Stdlib modules that need C interop call C through compiler-private mechanisms users never see.

**The keyword.** `foreign function name(...) from `library`` says where the code comes from (another language), which tells someone who has never programmed why the call needs care. Rule 5.

```ynz
foreign function sqrt(value: Float) -> Float from `libm`
foreign function sdlInit(flags: Int) -> Int from `SDL2`
foreign function curlEasyPerform(handle: Int) -> Int from `libcurl`
```

**Keep foreign calls behind safe Yinz functions.** The foreign declaration is never used directly by the rest of the codebase. A safe Yinz function with proper types, ownership words and `errors` sits in front of it.

```ynz
foreign function readFd(fd: Int, buffer: Int, size: Int) -> Int from `libc`

export function readBinaryFile(path: String) -> Array<Int> errors {
  // all the unchecked foreign calls stay in here;
  // callers see normal Yinz types and the errors system
}
```

`Array<Int>` stands in for a byte array: Yinz has no `byte` type. The foreign boundary is where safety guarantees break down. Keeping it small and contained limits the damage, and everything outside the safe function stays fully checked by the compiler.

**`wait` on every foreign call.** The compiler cannot analyze foreign code: it does not know whether a foreign function has side effects, blocks or changes shared state. Requiring `wait` keeps automatic parallelization from racing foreign calls. The developer sees `wait readFd(...)` and knows the call is sequential, and the compiler never runs a foreign call at the same time as other code on its own.

**Warning on every foreign call**: `Foreign call: compiler cannot verify memory safety. Consider calling it only through a safe Yinz function.` The compiler cannot see ownership mistakes or task-clash problems inside foreign code.

Open questions:
- C type mapping: how `void*`, `char*`, `struct*` and function pointers map to Yinz types, and whether there is a raw `pointer` type.
- Error handling: how C-style error codes (return -1 on failure) integrate with `errors`. The safe function presumably converts, but the interface needs design.
- Whether an unchecked foreign call must sit inside `verified { }`, the block that switches compiler safety off, instead of relying on a warning.

### GPU dispatch: the `gpu` call-site keyword

Status: locked direction, not built. The `gpu` keyword, every `gpu` call and every function in the examples below (`matrix.correlate`, `tensor.transform`, `shader.phong` and the rest) are illustrative: none exists.

**The problem.** GPU programming today needs separate languages (CUDA, OpenCL, GLSL, Metal), manual memory management between CPU and GPU address spaces, explicit data transfer, and painful synchronization. Mixing GPU and CPU code in one application is a multi-language, multi-toolchain job.

**The Yinz direction.** The same syntax, with the caller choosing where a call runs:

```
let prices: Array<Float> = loadMarketData()
let signals: Array<Float> = loadSignals()

// CPU operation
let average = math.average(prices.limit(100))

// GPU operation: the caller asks for it with the `gpu` prefix
let correlations = gpu matrix.correlate(prices, signals)
```

`gpu` is a call-site keyword prefix, the same idea as `wait` and `background`. The function does not know it is being called on the GPU; the caller decides. An `@gpu` annotation on the function definition was rejected for that reason. The compiler does not pick CPU or GPU for the caller.

**Copies stay visible (Rule 1).** Moving a value into GPU memory makes a copy. The compiler never makes that copy for you: a `gpu` call on a value that lives in CPU memory is refused, and the message teaches the copy to write. A value already in GPU memory is passed without a copy. When no GPU is available, the `gpu` call fails visibly; it never falls back to the CPU silently (Rule 2).

**Why Yinz can do this.** The ownership system already proves what the compiler needs: it knows each value's type and size, who owns the data (so when a transfer is safe), and the dependency graph already used for CPU auto-parallelization can schedule GPU and CPU work. The same proof that prevents data races in CPU concurrency can prevent GPU/CPU data races.

**Target use cases.**

```
function analyzeMarket(data: MarketData) -> Array<Signal> errors {
  let correlations = gpu matrix.correlate(data.prices, data.volumes)
  let features = gpu tensor.transform(correlations, data.indicators)
  let signals = features.filter(f => f.strength > threshold)
  let backtested = gpu simulate(signals, data.history)
  return backtested.filter(b => b.profitable)
}

function renderFrame(scene: Scene) -> Frame {
  let transforms = gpu matrix.multiply(scene.objects, viewMatrix)
  let lit = gpu shader.phong(transforms, scene.lights)
  let antialiased = gpu image.ssaa(lit, samples: 4)
  return antialiased
}
```

**What it needs built.** An LLVM GPU backend (NVVM for NVIDIA, ROCm for AMD); shader and compute-kernel generation from Yinz function bodies; GPU-aware dependency-graph scheduling; the `gpu` keyword in the parser and AST; type-system rules for GPU-compatible types (likely a subset of types).

Open questions: the spelling of the explicit copy into GPU memory; how a missing GPU is reported; and a keyword-name confirmation, since `gpu` is an acronym and a keyword with no plain English word needs Chief's confirmation.

### Lint configuration, strictness, custom rules and plugins

Status: locked, not built. The compiler reads no `[lint]` key from `yinz.toml`, and has no suppression comment.

`yinz.toml` would control severity per rule, turn rules off, add simple pattern rules and load plugin packages:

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

- Layered opt-out: disable one rule with `unused-imports = "disabled"`; disable all built-in rules with `enabled = false` (plugin rules still run); full replacement is `enabled = false` plus your own `[lint.plugins]`.
- Effective severity is read through one function, `effective_severity(rule)`, so the config changes that one function and nothing else.
- Strictness levels, one setting for how much the terminal shows: `level = "balanced"` (`"relaxed"` shows errors only; `"balanced"` shows all three tiers for `ynz build` and in the IDE, and `--release` leaves suggestions out of the terminal, which is what the compiler does now; `"strict"` shows all three tiers in release builds too and treats warnings as errors), plus `treat_warnings_as_errors = false`. The level setting replaces the `PRINT_SUGGESTIONS_IN_BUILD_OUTPUT` switch.
- Pattern rules (`[lint.custom-rules]`) compile at build time into `LintPass` text-matchers inserted into the same dispatch table; plugins implement `LintPass` and get the same `LintContext`, so anything a built-in rule can check, a plugin can check.
- When plugins exist, the `lint/` module splits into its own crate.
