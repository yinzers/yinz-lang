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

## Compiler Builds — Designed, Not Built

- **Static musl release binaries.** `ynz build --release` would link statically against `musl libc` by default, so the binary runs on any Linux kernel from 3.2 with no glibc version dependency. `ynz build --dynamic-glibc` is the escape hatch for programs that need glibc-specific behavior (locale support beyond musl, NSS plugins). musl's slower allocator is covered by a per-request arena allocator (`SCRATCH-future-arena.md`); its DNS limits by the network stdlib using its own resolver.
- **libc-free `--kernel` output.** The flag and its compile-time rejections exist; a binary that uses no libc does not (`IMP-no-runtime-mode.md`).
- **Per-call-site specialization.** A release-performance flag (name not final) would turn off instantiation deduplication and generate a fresh specialized version per call site: slower compile, potentially faster runtime for hot generic code. Shared instantiations cannot be optimized differently per call site (no per-caller inline decisions, no per-caller constant propagation across the generic boundary).
- **Index-range proof pass.** A pass over the Yinz IR before LLVM sees it would remove list-position checks it proves safe in more patterns than LLVM's own analysis.
- **Optional `cranelift` backend** for fast debug builds.

## Runtime Configuration: `.env` and `set` Functions (locked design, not built)

Two configuration layers beyond `yinz.toml`. The registry has no `env` module and no `setShutdownTimeout`, `setShutdownHandler`, `setErrorHandler`, `setThreadPoolSize` or `setLogLevel` entry, so a program using them does not build.

**Layer 2, `.env`**: secrets, connection strings and machine-specific values, read at runtime and never compiled in. The program loads a `.env` file from the project root when it starts, with no setup or import. `.env` is git-ignored; a committed `.env.example` lists the variable names teammates need. Secrets and connection strings differ on every machine, so they never belong in code or the compiled binary; the same binary reads different `.env` values at runtime.

```
# .env
DATABASE_URL=postgres://localhost/mydb
PORT=3000
```

Values are read with `env.get(name)`, which returns `Maybe<String>`. A missing `.env` file is not an error: `env.get` returns `none` for every key and the program decides what to do.

```ynz
let foundPort = env.get(`PORT`)          // a Maybe<String>: the text, or none
let port = foundPort.or(`3000`)          // a plain String, `3000` if PORT is not set
```

**No environment-specific `.env` files.** One `.env` per machine: no `.env.production`, `.env.staging`, `.env.local`. Environment-specific logic belongs in code, not in file naming conventions. Code branches on ``env.get(`ENV`)`` when behavior needs to differ.

**Layer 3, `set` functions**: runtime behavior (shutdown, threads, logging, error handling) is configured by calls at the top of `entrypoint()`, not by a config file, because runtime settings often depend on other values (environment variables, command-line arguments, conditions) that a static file cannot branch on.

| Function | What it sets |
|---|---|
| `setShutdownTimeout(duration)` | how long the program may take to finish up after it is asked to stop |
| `setShutdownHandler(handler)` | code that runs when the program is asked to stop, such as saving data |
| `setErrorHandler(handler)` | code that runs when an error reaches the top and nothing else handled it (see `IMP-errors.md`) |
| `setThreadPoolSize(count)` | how many threads the program may use at the same time |
| `setLogLevel(level)` | how much the program logs |

```
let foundEnvironment = env.get(`ENV`)
let environment = foundEnvironment.or(`dev`)
if (environment == `production`) {
  setThreadPoolSize(32)
} else {
  setThreadPoolSize(4)
}
```

Open: `setErrorHandler` receives errors that reached the top, which sits close to a program-wide catch. The Yinz Language Design Protocol allows no try/catch/recover in any form and isolates unknown panics per task under a supervisor; whether a top-level handler is allowed needs a decision. The kernel (`--kernel`) story, compile cost and Rust baseline are not yet stated for either layer.

## Custom Error Handler — `setErrorHandler` (locked design, not built)

`setErrorHandler(handler)` replaces the default top-level behavior (print the trace, exit 1) with a function the program supplies. The handler receives the error value (fields: `.message`, `.suggestions`, `.trace`, `.source`); it is already a failed error, so reading `.message` needs no `.failed()` check first. It typically logs `.message` and `.trace` and reports to monitoring:

```ynz
setErrorHandler(error => {
  log.error(error.message)
  log.error(error.trace)
})
```

`setErrorHandler` has no registry entry, typeck rule or runtime support, so a program that calls it does not build. It is called at the top of `entrypoint()` before any error can occur, and sits with the other runtime-behavior setters in the runtime-configuration section above. Open: whether a program-wide handler is allowed at all, given the no try/catch/recover rule.

## Feature Registry: Self-Hosting Migration Plan (design, not built)

The compiler would be written in Yinz. The registry's implementation is split to survive that transition. The source of truth, `registry/features.toml`, is pure TOML and stays unchanged. The code generator, `crates/ynz-registry/build.rs`, is Rust today and would become `build.ynz` with the same semantics, using the TOML parser the package manager uses for `yinz.toml`; its generated output would become generated Yinz. The consumers (for example `crates/ynz-diagnostics/src/banned_jargon.rs`) are Rust adapters that would become Yinz modules. The transition is incremental: TOML stays, the build script is rewritten once, consumer adapters are rewritten per crate, with no big-bang migration. Trigger: the Yinz compiler is being rewritten in Yinz.

## Collections: Designs Not Built (moved from IMP-collections)

Every design below is unbuilt: `Map` today hashes every key with SipHash-2-4, `Array` has no `sort`, `unique`, `update`, `filter` or `find` lowering, shapes keep source field order, and there is no `Set<T>`. The built behaviour is in `docs/internal/implementation/IMP-collections.md`.

### Map `.update({...})`, `.filter()`, `.find()` (design, not built)

The registry marks these map methods `built = false`, so the type checker refuses a call to them. Three additions to the map API:
- `.update({...})` — bulk add/update from a shape literal. Merges keys, adds new ones, updates existing ones.
- `.filter(fn)` — returns new map with only matching entries. Callback receives `entry` with `.key` and `.value`.
- `.find(fn)` — returns `Maybe` entry. Same callback shape.

`.update({...})` takes the same shape-literal syntax used for type construction, and `.filter()` / `.find()` search a map without going through `.entries()` first.

### Map: four-tier hashing strategy (design, not built: the runtime hashes every key with SipHash-2-4)

Different scenarios get different hashing. The compiler picks based on what it knows at compile time. Users don't pick — the IDE shows which tier was used as a muted hint.

| Scenario | Compiler emits | Lookup cost |
|---|---|---|
| `shape Player { name: String; health: Int }` (typed access — not a map at all) | Direct memory offset | 1 instruction |
| `Map<String, T>` literal with all-static keys: `{ "alice": 1, "bob": 2 }` | **Perfect hashing** (compile-time-generated) — zero collisions, zero probing | ~3 instructions |
| `Map<Int, T>` (any integer key type) | Identity hash or single multiplication — no hash function overhead | ~2 instructions |
| `Map<K, V>` runtime keys (general case — DEFAULT) | control-byte table + SipHash-2-4 (DoS-safe with random per-process key) | ~30-50 instructions |
| Trusted-keys variant (for non-adversarial workloads: surface syntax not decided, candidate name `.fast`) | control-byte table + xxhash3 (fast non-cryptographic) | ~10-20 instructions |

#### Default hash function: SipHash-2-4 (safe-by-default)

For the general case (runtime keys, no opt-in), the default is **SipHash-2-4** with a per-process random key, which is DoS-safe against attacker-controlled input. The compile-time tiers already remove the hash cost where DoS-safety does not matter (shape access, perfect hashing for static-key maps, identity hash for `Int` keys), so only `Map<String, V>` with runtime string keys pays it, and those keys usually come from external input (JSON, HTTP headers, query params, config files). Safe is the default so someone who has never programmed is protected from hash-collision attacks before learning they exist; the fast variant is the opt-in for developers who know their threat model.

#### Fast opt-in: xxhash3 — for explicitly-trusted workloads

For perf-critical maps where the user can prove the keys are NOT attacker-controlled (in-memory caches, internal indexes, intermediate algorithm data structures, compiler-internal symbol tables), there's an explicit opt-in for the fast variant. Backed by xxhash3 — fast, well-distributed, not DoS-safe.

**Surface syntax is deliberately NOT locked here** — this section locks the BEHAVIOR (control-byte table + xxhash3) but the user-facing way to opt in is an open language design decision. Candidate name `.fast` (concise, describes intent), or keyword form like `trusted Map<K,V>`, or a construction flag — open until the broader question of variant-syntax for collections is decided. Yinz currently has no precedent for dot-on-type-name modifiers, so don't lock placeholder syntax that doesn't exist anywhere else in the language.

#### IDE teaching surface

The IDE muted-hint protocol surfaces which tier each map uses, so devs SEE whether their map is the safe default or the fast opt-in — no silent perf characteristics.

When the compiler can prove the keys are NOT externally-controlled (e.g., the map is constructed and used entirely within a function whose inputs are themselves not externally-derived, OR all keys are compile-time literals → handled by perfect hashing instead), the IDE emits a Tier 3 suggestion: "this map's keys appear trusted. Consider the fast variant — saves hash cost." The lint goes the SAFER direction by default; user opts in to fast when they're sure.

When the compiler picks perfect hashing or identity hash for a literal, the IDE shows a muted hint: `// perfect hash — zero collisions for these compile-time-known keys`.

Hashers are never user-selectable: the safe default, the fast opt-in and compiler-chosen perfect/identity hashing cover every case.

#### Unordered map variant (design, not built)

If a user genuinely does not care about iteration order and wants to skip the insertion-order overhead, an unordered variant would let them opt out (surface syntax open, decided with the trusted-keys variant: same syntax-design problem). Random iteration is still NOT a default: even unordered, the order is implementation-defined but deterministic per build.

### `Set<T>` — Unique-Value Collection (design, not built)

> **Status**: not shipped. `Set<T>` is not a type the compiler accepts today,. The design below is the direction for a core collection **language feature**, sibling to `Map<K,V>` — not a stdlib module.
>
> **Lands as one feature, with all four surfaces together:** the `Set<T>` type, the `Array.unique()` method, the `Array<T>` → `Set<T>` auto-promotion (needs the whole-program analysis framework), and the `prefer-set-for-membership` lint with its muted hint (needs the Tier 3 linting). Landing the type alone would leave the teaching surfaces to be bolted on later. The registry entries it needs: `[[primitive_intrinsic]]` for the `Set<T>` methods and `unique`, a `[[lint_rule]]` for `prefer-set-for-membership`, and a `[[muted_hint_domain]]` for the array-to-set hint.

A `Set<T>` holds unique values of one type and answers "is value `X` present?" in O(1). It is `Map<K,V>` with keys only — same machinery, no values.

#### A distinct type, not `Array` plus a rule

`FixedArray`/`Array` find by **position** (`thing[5]` is O(1); "is `X` present?" is an O(n) scan). A `Set` finds by **value** ("is `X` present?" is O(1); there is no position). Its hash storage makes both uniqueness and membership O(1), where an `Array` would need an O(n) scan per insert.

#### No `FixedArray` set

Sets are inherently growable (hash-table backed, like `Array`/`Map`), so there is no stack-allocated size-locked set. `Set<T>` is the only form. (A compile-time-constant set of literals MAY get a perfect-hash codegen optimization — see map's four-tier hashing — but that's codegen, not a separate `FixedArray`-set type.)

#### Implementation — shares everything with `Map<K,V>`

A set IS a map with keys only, so it reuses map's locked decisions verbatim:
- **the control-byte table** backing store (see `Map<K,V>` section above).
- **Four-tier hashing** (SipHash-2-4 safe default → xxhash3 trusted → perfect-hash compile-time-constant → identity for ints (the hashing tiers above)). Same auto-pick, same override story.
- **Insertion-order iteration** (same rationale as map — predictable, no "passes locally / fails in CI").

#### Operations (ILLUSTRATIVE — proposed, exact names not settled)

- `set.has(value) -> Boolean` — O(1) membership (pure, no `errors`).
- `set.add(value)` — inserts; duplicate add is a no-op.
- `set.remove(value)` — removes if present.
- `set.count()` — count, like every other collection.
- Set algebra: `a.union(b)`, `a.intersection(b)`, `a.difference(b)`, `a.isSubsetOf(b)`.

#### `Array.unique()` companion

The one-time "dedupe this list" case is not a set — it is the `Array` method `array.unique()`, which returns a new array with duplicates removed (insertion order preserved). **Designed but not built:** the registry lists it as `built = false`, so the type checker refuses a call to it with a "not built yet" error. Rule of thumb: `.unique()` for one-shot dedup; `Set<T>` when you keep the collection and repeatedly query membership.

#### Open questions

- Set-algebra methods: return new sets vs mutate in place (lean: return new, a new value, unchanged source, per the stdlib design).
- Set literal syntax — `{1, 2, 3}` collides with shape/map `{...}` literals; needs disambiguation (same family of problems as map literals).
- Whether the unordered opt-out variant (the map's open syntax) applies to set too (it should — same overhead tradeoff).

#### Auto-promotion

`Array<T>` → `Set<T>` when the array is used only for membership — see "Auto-promotion: `Array<T>` → `Set<T>`" below.

### `shape` Field Layout — Compiler Auto-Reorders for Optimal Packing (design, not built)

When the compiler emits the memory layout for a `shape` declaration, it auto-reorders fields for optimal packing (largest-alignment first, smallest last). User code is unaffected — `shape` access syntax (`player.health`) and field semantics stay identical. Only the in-memory byte layout changes.

```ynz
shape Event {
  flag: Boolean      // user wrote: 1 byte
  timestamp: Int  // user wrote: 8 bytes
  count: Boolean     // user wrote: 1 byte
}
// Compiler emits: timestamp (8) + flag (1) + count (1) + 6 bytes end-padding = 16 bytes
// (NOT what the user wrote in source order, which would have been 24 bytes with 14 bytes of padding)
```

Same shape, same semantics, ~33% less memory for this example. Multiply by N entries in an `Array<Event>` and the cache benefit compounds.

Reordering is the default (Golden Rule 7 and the auto-promotion corollary: fast by design for inexperienced developers).

**There is no keyword to pin a shape's field layout.** The layout constraint comes from the boundary, not from the shape:
1. **FFI to C** — handled by FFI bindings at the boundary.
2. **Wire protocols / file formats** — handled by compiler-generated specialized serializers per shape ([`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 6), which decide wire layout independently of internal layout.
3. **Memory-mapped hardware** — handled by `--kernel` mode infrastructure (see [`docs/internal/implementation/IMP-no-runtime-mode.md`](IMP-no-runtime-mode.md)).

**IDE teaching surface**: per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md), when the compiler reorders fields, the IDE shows a muted hint on the shape declaration:

```
shape Event {                     // muted: // reordered: timestamp, flag, count
  flag: Boolean                   //         saved 8 bytes per value
  timestamp: Int
  count: Boolean
}
```

Hover tooltip:
- **WHAT**: This `shape` is laid out as `timestamp (8) + flag (1) + count (1) + 6 bytes end-padding = 16 bytes` instead of source-order (which would be 24 bytes with 14 bytes of padding waste).
- **WHAT INSTEAD**: There's no source-level syntax to pin a different layout for pure Yinz code. If you need a specific layout for FFI, the FFI binding handles conversion at the boundary; if you need it for a wire format, the serializer codegen produces the correct wire bytes regardless of internal layout.
- **WHY**: Largest-alignment-first packing eliminates padding bytes between mismatched-alignment fields. The savings compound when the shape is stored in `Array<Shape>` collections — better cache utilization for hot field-access loops.

This pattern qualifies as auto-promotion (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)) — the codegen surface always applies; the muted hint applies because there IS a "what would my source-order layout have been" form the user could mentally reason about; no Tier 3 lint suggestion because there's no explicit-form rewrite that would help (the user's source order is already what they wrote — the compiler just rearranges internally).

### Sort — Compiler Auto-Picks Based on Element Type (design, not built)

The registry marks `sort`, `sortFast` and `sortStrict` `built = false`. The primary API is `.sort()`. The compiler picks stable or unstable codegen based on the element type — beginners never have to think about this.

| Element type | Compiler picks | Reasoning |
|---|---|---|
| `Array<Int>`, `Array<Float>`, `Array<Boolean>`, `Array<String>` | Unstable (fast in-place quicksort family) | Equal primitives/strings are interchangeable — there's no "original order" between two `5`s or two `"hello"`s to preserve. Pure speed and memory win. |
| `Array<Shape>` (any composite type) | Stable (TimSort or equivalent) | Equal-keyed shapes might have other fields the user wants preserved in order. Default to safe. |
| `Array<Array<T>>`, `Array<Map<K,V>>`, `Array<Entry<K,V>>` | Stable | Same — nested or composite types. |

This is the auto-promotion pattern (per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md)):
- **Codegen**: compiler picks per element type, always. No runtime cost to the decision.
- **Muted IDE hint**: shows what was picked, e.g., `// unstable sort (Int — equal values interchangeable)` or `// stable sort (Shape — equal keys preserve original order)`. Click does NOT have a typeable equivalent for the auto-pick itself, but the explicit override forms below ARE typeable.
- **Tier 3 lint suggestion**: not generally applicable — the auto-pick is right for ~99% of cases.

#### Explicit overrides (rare, opt-in)

For the cases where the auto-pick is wrong, two explicit forms:

- **`.sortFast()`** — forces unstable regardless of element type. Use when the user knows equal items are interchangeable even though they're composite (e.g., `Array<Shape>` where the sort key is a UUID and there are no other relevant fields).
- **`.sortStrict()`** — forces stable regardless of element type. Use when the user knows they need stable behavior even on primitives (the canonical case: multi-step / radix sort, see "Gotcha" below).

Naming follows Golden Rule 5 (human-readable over jargon): `Fast` describes user intent, `Strict` describes the property. Neither uses the word "unstable" (jargon: sounds like "broken" to a non-programmer).

#### Multi-step sort detection — compiler upgrades unstable to stable

The compiler also detects in-function multi-step sort patterns and upgrades the auto-pick from unstable to stable. Pattern: two-or-more `.sort()` calls on the same variable, in sequence, with no intervening modifications to the array.

```ynz
let nums: Array<Int> = [...]
nums.sort(n => n % 10)        // muted hint: // unstable sort (Int — equal values interchangeable)
nums.sort(n => n / 10)        // muted hint: // stable sort (multi-step pattern — preserving previous .sort() order)
                              // Compiler upgraded the auto-pick because nums was already sorted in this function.
```

This is single-function data-flow analysis — same machinery as `Array<T>` → `FixedArray<T>` proof. Adds the smarts where they pay off and stays out of the way otherwise.

#### Cross-function multi-step — explicit `.sortStrict()` needed

The compiler can't easily trace multi-step patterns across function boundaries. If you sort in one function and re-sort in another, the in-function detector won't catch it:

```ynz
function sortByLow(change nums: Array<Int>) {
  nums.sort(n => n % 10)        // unstable — fine in isolation
}

function processData(change nums: Array<Int>) {
  sortByLow(nums)
  nums.sort(n => n / 10)        // unstable — but caller intended this as step 2!
                                // Compiler can't know — cross-function intent isn't local
}
```

For cross-function multi-step, the user must reach for `.sortStrict()` explicitly on the second-and-later sorts. The IDE muted hint showing "unstable" is the visible warning when this matters; cross-function multi-step is rare enough that the explicit-opt-in cost is acceptable.

#### Type-based auto-pick

The compiler picks stable or unstable from what the element type permits (table above): composite elements (shapes, arrays, maps) sort stably, because equal keys may differ in other fields. Primitives and strings sort unstably, because equal values are interchangeable.

#### Performance characteristics

- **Stable (TimSort family) on nearly-sorted data**: O(n) — detects existing runs and merges them.
- **Stable (TimSort family) on random data**: O(n log n) with ~20-30% overhead vs an in-place quicksort due to auxiliary memory and merge work.
- **Unstable (introsort / dual-pivot quicksort)**: O(n log n), in-place, no auxiliary allocation, fastest on random primitive data.

#### Glossary — what "stable" actually means

If you're not sure: when two items compare equal, **stable** keeps their original relative order. **Unstable** makes no guarantee — equal items can end up in any order, and different runs can produce different results.

```ynz
let users = [
  { name: "Alice", age: 30 },
  { name: "Bob",   age: 25 },
  { name: "Carol", age: 30 },
]

users.sort(u => u.age)
// STABLE     (always):     [Bob, Alice, Carol]   — Alice before Carol because input order said so
// UNSTABLE   (possible):   [Bob, Alice, Carol]   — but could also be [Bob, Carol, Alice]; undefined
```

When stability matters in real code:

1. **Multi-step sorting**: sort by name first, then by age. Stable keeps people alphabetical WITHIN each age group; unstable scrambles them.
2. **UI rendering**: re-sorting a table by clicking a column header. Stable means equal-valued rows don't jump around — visually less jarring.
3. **Test reproducibility**: stable sort gives identical output every run on every machine.
4. **Audit trails**: sorting log entries by timestamp. Two events with the same timestamp must stay in the order they were logged.

When stability doesn't matter (so unstable wins on speed AND memory):
- Sorting primitives — equal numbers are interchangeable, no original order between two `5`s
- Sorting then reading only the first element (e.g., sort, then take element 0 to find the minimum)
- Any collection where equal items are truly fungible

Whether a lint should suggest a faster explicit form for primitive arrays whose sorted result does not depend on stability is open: the lint and its `.sortUnstable()` spelling are not decided (Golden Rule 5 bans "unstable" in user text), and there is no codegen auto-swap because the equal-keyed element order differs, so the user makes the call.

### Map Literals Pre-Size at Compile Time (design, not built)

When a `Map<K, V>` is constructed with a literal initializer where the entry count is known at compile time, the compiler emits codegen that pre-sizes the internal table to fit the literal's entries with no-resize headroom. No runtime resize storm.

#### Effect

Each resize copies all existing entries. Pre-sizing to the known count removes every resize, and it is pure compile-time work because the literal form has no capacity parameter to write by hand.

#### Auto-promotion (codegen-only)

Per [`.claude/rules/auto-promotion.md`](../../../.claude/rules/auto-promotion.md):
- **Codegen**: compiler counts entries in the literal initializer, allocates the table at `ceil(N / load_factor)` buckets directly. Always applies when the count is statically knowable.
- **Muted IDE hint**: not applicable — there is no surface syntax for "pre-sized map" (no `Map<K, V>(capacity: N)` form exists, and adding one would create a parallel API per [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 2). The user can't write the explicit form, so the muted-hint protocol doesn't fit.
- **Tier 3 lint suggestion**: `prefer-presized-map` fires when a map is constructed via `.set()` calls in a loop with a known iteration count (e.g., a literal range or array length) — suggests rebuilding as a literal initializer or noting that the loop pattern misses the pre-size optimization.

#### Tradeoff

A pre-sized map for a 3-entry literal is slightly larger than the smallest possible bucket array (typically 16 buckets even for 3 entries). The "wasted" headroom is negligible for small maps and saves real resize work for medium-to-large literals.

### Auto-promotion: `Array<T>` → `Set<T>` (membership-only usage; design, not built, needs `Set<T>`)

When the compiler proves an `Array<T>` is used ONLY for membership — `.contains()` / `.add()` / `.count()`, with NO indexing and NO removal by position, NO reliance on element order, and NO reliance on duplicate storage — the array is doing a set's job at an array's O(n²) cost. Promoting it to `Set<T>` storage takes membership + uniqueness from O(n²) → O(n). Real perf win.

Surfaces (same hybrid model as `Array → FixedArray`, with one key difference):
- **Codegen auto-promotion**: when the proof holds, emit `Set<T>` storage. Because the proof needs whole-program escape/usage analysis, it's gated to `--release` (like auto-SoA), not every dev build.
- **Tier 3 lint suggestion (primary surface)**: `prefer-set-for-membership` — recommends declaring `Set<T>` explicitly. This is the *main* surface here, because the real fix is "you reached for the wrong type."
- **Muted IDE hint**: `Set<T>` IS typeable, so the protocol applies — click-to-make-explicit rewrites the declaration to `Set<T>`.

**The proof is stricter than `Array → FixedArray`**: a `Set` drops indexing, positional order and duplicate storage, so the compiler must prove none of those three is observed before it swaps. When it can't prove it, the lint still fires (teaching) but the codegen swap does not (safety).

#### `FixedArray<T>` is not blanket-promoted to `Set<T>`

The membership-only usage analysis also applies to `FixedArray`, but the compiler does not promote `FixedArray → Set` by default: `FixedArray` is small, stack-allocated and cache-hot, and for the small N it is built for, a linear scan over a contiguous stack buffer beats a heap-allocated hash lookup. Auto-promotion only happens when the stricter form is unambiguously better, and this one depends on size.

What the compiler does instead for a membership-checked `FixedArray`:
- **Compile-time-constant contents** (`FixedArray<Int> = [1, 5, 10, 42]` used for `.contains()`) → a **perfect-hash or branchless comparison / jump table**, computed at compile time, **zero heap** — strictly better than a runtime `set`. (Ties into the perfect-hash tier of map's four-tier hashing.)
- **Genuinely large `FixedArray` + heavy membership** → a `set` *could* win, but that's a size-threshold heuristic, not a clean promotion; flagged as a possible `--release` analysis, not a default.

So: `Array → Set` is a real promotion (arrays are heap and variable-size already, so set storage is a lateral-or-better move); `FixedArray → Set` is declined in favor of zero-alloc membership strategies for small or constant fixeds.

## Database Writes and Concurrency (design, not built)

No database library exists. The concurrency rules it would follow:

**Same connection = sequential** (compiler sees same `change` target):
```
function saveOrder(change db: Database, order: Order) -> Nothing errors {
  db.insert(`orders`, order)           // sequential — same change target
  db.insert(`auditLog`, order.log)     // sequential — same change target
}
```

**Two connections = concurrent by default** (different `change` targets):
```
function crossDbSync(change db1: Database, change db2: Database) -> Nothing errors {
  db1.insert(`users`, user)            // concurrent with db2 — different change targets
  db2.insert(`usersBackup`, user)      // concurrent with db1
}
```

Use `wait` if ordering between connections matters:
```
wait db1.insert(`users`, user)
db2.insert(`usersBackup`, user)
```

**Connection pool**: pool-managed connections are handled by the pool — the compiler doesn't control which physical connection each call gets. Pooled calls to the same logical database may parallelize. Transactions handle ordering within a connection at the DB level; the compiler's auto-sequencing aligns naturally with transaction behavior.

The full database stdlib design (connection pooling, transactions, query builder, migrations) is not written.

## Channel Close: Designs Not Built (moved from IMP-concurrency)

**Auto-close on last-producer drop.** WHAT: the channel closes itself when the last binding that can `send()` goes out of scope, so a producer that simply returns ends the stream without writing `close()`. WHY not built: it needs (1) a per-binding producer/consumer role analysis, and (2) a split of the runtime's single `Arc` holder count into producer and holder counts; the scope-exit release pass cannot tell a producer's release from a consumer's. COST: medium: a `send`-reachability classification per channel binding and task, a producer count (one `AtomicUsize` decremented from the drop ladder for producer-classified holders), and a rule that explicit `close()` and auto-close compose (close-once makes that trivial). TRIGGER: a real workload where forgetting `close()` produced a hang.

**Handle-side close, `h.close()`.** WHAT: a close forwarded to the task handle's command channel (`ynz_channel_close(handle.msg_chan)`). WHY not built: the compile error `HandleChannelArgNeedsBinding` makes every handle spawn's command channel a named binding, so `commands.close()` is always available, and `h.close()` would add only the conflation of the task's lifetime with the channel's. The call-materialized shape (`background doubler(makeWire())`) is taught nowhere; every spec and demo example binds the channel first. COST: small: one non-suspending conduit method on the handle receiver, its typeck arm and one fixture. TRIGGER: a real program for which binding the channel first is the wrong shape (none is known).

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

### Built-In Test Runner

No user-facing reference page exists: `ynz test`, `setup` / `teardown`, `group` and the assertions have no code. The `test` keyword is reserved in the parser, so test code parses.

#### Built-In, Not a Framework

Testing is part of the language and compiler. No `npm install`, no framework choice, no configuration files for the test runner.

**Why**: Framework fatigue is real. Every JavaScript project starts with "which test framework?" — Jest, Vitest, Mocha, Jasmine, tap. Built-in testing eliminates the choice, eliminates the config, and means `ynz test` always works in any project.

**Precedent**: Go's `go test`, Rust's `cargo test`, Zig's `zig test`. Compiled languages that build testing in get better adoption because starting a project with tests has zero friction.

**Test files** end in `.test.ynz` and live next to the code they test (`models/player.ynz` beside `models/player.test.ynz`). A test file imports what it tests with the usual backtick import path.

**The command line.** `ynz test` runs every test in the project; `ynz test players` runs the tests whose file path, group name or description contains `players`; `ynz test --watch` reruns when a file changes; `--serial` and `--parallel N` are described under "Parallelization" below.

#### ``test `description` { }`` Keyword

Test functions use a dedicated `test` keyword with a backtick string description (Yinz has one string form), not a function named `testSomething` or a callback passed to a `describe()` function.

**The name is a string description**: readable English sentences produce readable output, and ``test `new player has full health` `` can be read by non-developers.

**`test` is its own keyword, not `function`**: test functions are discovered and run by the test runner, not called by other code. `test` reads like English: "test: new player has full health."

#### Assertions as Functions, Not Methods

`assert(condition)`, `assertEqual(actual, expected)` — standalone functions, not chained methods. The set:

```ynz
assert(condition)                     // fails if condition is false
assertEqual(actual, expected)         // fails if not equal — shows the difference
assertNotEqual(actual, expected)      // fails if equal
assertGreaterThan(actual, expected)   // fails if actual <= expected
assertLessThan(actual, expected)      // fails if actual >= expected
assertContains(collection, item)      // fails if collection doesn't have item
assertFails(expression)               // fails if expression does NOT fail with an error
assertPanics(expression)              // fails if expression does NOT panic
```

`assertEqual(player.health, 100)` reads like an English instruction and follows the language's step-by-step-over-chaining rule (Golden Rule 9).

#### Setup and Teardown — `setup` / `teardown` keywords

Per-test setup runs before each test; per-test teardown runs after each test. Per-file scope uses the `file` modifier — runs once per file regardless of test count.

```ynz
setup file {
  db.connect(`test-database`)
}

teardown file {
  db.disconnect()
}

setup {
  db.clearTables()                // runs before EACH test in this file
}

teardown {
  // runs after each test
}

test `creates a user` {
  // ...
}
```

**Scope hierarchy:** file → group → test.
- `setup file` runs once before any test in the file
- `setup` inside a `group` runs before each test in that group
- `setup` at file level (outside a group) runs before each ungrouped test AND before each test inside any group
- `teardown` mirrors `setup` semantics in reverse order

**Why `setup` / `teardown` over `beforeEach` / `afterEach`**: Plain English. Matches Golden Rule 5 (human-readable over jargon). A jr dev reads "setup the test environment" / "tear down the test environment" without needing prior context.

**Why parameterless**: Most tests don't need test metadata (current test name, etc.) inside setup.

#### Groups — Optional, Single-Level, No Nesting

Tests can be grouped with ``group `name` { ... }`` blocks. Groups are single-level only — nesting is a compile error:

```ynz
group `outer` {
  group `inner` {        // COMPILE ERROR: Cannot nest groups.
    // ...               //                Use one level per file. Split into
  }                      //                multiple test files if needed.
}
```

```ynz
group `user creation` {
  setup {
    db.clearTables()
  }

  test `creates a user with valid input` { ... }
  test `rejects invalid email` { ... }
}

group `user queries` {
  setup {
    db.clearTables()
    db.seed(`users`, testFixtures)
  }

  test `finds user by id` { ... }
}

test `schema validation passes` {           // ungrouped, at file level
  // ...
}
```

**Why single-level**:
- **Rule 9 spirit** — Yinz rejects deep method chaining because nested code is hard to scan. Same applies to test structure.
- **Setup/teardown scope is unambiguous** — file → group → test. Three clear layers. With nestable groups, "which setup runs?" becomes a question that requires reading the whole file.
- **Yinz isn't trying to be Jest** — JS test frameworks went nestable because their syntax trees are flexible and the community wanted maximum structure. Yinz is opinionated. One level is enough for any properly-sized test file; if you need more structure, split into multiple files.

**Why allow groups at all (vs file-as-group only)**: Real test files often have 2-3 logical sections (creation, queries, deletion). Forcing one-group-per-file means artificial file proliferation or no logical grouping anywhere. Optional groups give the structure without forcing it.

**Filter behavior (`ynz test FILTER`):** Substring match against file paths, group names, AND test descriptions. All matching tests run; no count limit.

#### `assertFails` and `assertPanics` — Separate Concerns

Two distinct assertions, each tight in what they report:

```ynz
// Reports ONLY an `errors` failure of the wrapped expression.
// A panic in it stops the test.
let error = assertFails(createUser({ email: `not-an-email` }))
assert(error.message.contains(`invalid email`))

// Runs the wrapped expression in its own isolated task and reports ONLY a panic of that task.
// An `errors` failure is not a panic and is not reported.
let panic = assertPanics(averageScore(totalScore, 0))
assert(panic.message.contains(`division by zero`))
```

`assertPanics` does not recover a panic inside the test's own function. The wrapped expression runs as a task of its own (the same isolation every task has), the panic ends only that task, and the test runner, which supervises the task at its boundary, hands the failure back as a value. If the task ends without a panic, the assertion fails.

**Why two functions instead of one:**

A single assertion that accepted BOTH errors and panics would silently count a panic from a typo in the test code as "yes it failed as expected." Test passes; production bug ships. **Bad.**

By separating: a panic from a test bug outside `assertPanics` ALWAYS stops the test and reaches the test runner with its full stack trace. The dev sees exactly where the test broke. Debuggability stays high.

**Return shape (both):**
- `.message` — error or panic message
- `.trace` — call path
- `.source` — `{ file, line }` of origin

**Test functions do NOT need to be marked `errors`.** `assertFails` handles its own scope — the error stops flowing up out of the wrapped expression and nowhere else. The test function itself remains a normal function.

**Compile error for unhandled `errors` calls in tests:**

```ynz
test `should fail on bad input` {
  let user = createUser({ email: `bad` })   // createUser is errors
  // COMPILE ERROR: createUser() can fail but this test is not handling the error.
  //                Either wrap it in assertFails() to verify the failure:
  //                  let error = assertFails(createUser({ email: `bad` }))
  //                Or handle the error explicitly with .failed() / .or().
}
```

#### Parallelization — Files Parallel, Tests Sequential

By default:
- **Files run in parallel** — `users.test.ynz` and `orders.test.ynz` run as separate tasks at the same time
- **Tests within a file run sequentially** — setup/teardown ordering depends on this

**Flags:**
- `ynz test --serial` forces all-serial execution (one test at a time, one file at a time) — debugging aid for flaky tests
- `ynz test --parallel N` caps parallel file count at N (default: number of CPU cores)

**Why files-parallel + tests-sequential is the default:**

- The file is the natural parallelism unit (per group scope decision above)
- Within-file parallelism would race on `setup`/`teardown` per-test ordering
- Files naturally have isolated state (each `setup file { db.connect(...) }` opens its own connection)
- Auto-parallelization does not apply directly — it analyzes pure-code dependencies, but tests touch external state the compiler can't see

Users are responsible for test isolation — the runner does NOT auto-sandbox files (no isolated DB schemas per file, etc.). The typical pattern is for `setup file` to scope its own state.

#### Output Philosophy — Compiler-as-Teacher

Test failure output shows the exact line, the diff, and a hint about what might be wrong. Same philosophy as compiler error messages — every diagnostic follows the WHAT / WHAT-INSTEAD / WHY format per [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md).

**Why**: A test that fails with "AssertionError" and a stack trace is useless for someone who has never programmed. A test that shows `Expected: 70, Actual: 100` and suggests "did you pass player correctly?" teaches at the moment of failure.

Output mirrors source structure (file → group → tests):

```
users.test.ynz
  user creation
    ✓ creates a user with valid input         (3ms)
    ✓ rejects invalid email                   (1ms)
  user queries
    ✓ finds user by id                        (2ms)
  ✓ schema validation passes                  (1ms)

Tests: 47 passed, 0 failed, 47 total
Time:  0.3s
```

A failing test prints the expected and actual values, the failing line and a hint:

```
  ✗ schema validation passes                  (1ms)

    FAILED: schema validation passes

      Expected: schema.valid() == true
      Actual:   schema.valid() == false

      users.test.ynz line 42:
        let schema = loadSchema(`users`)
        assert(schema.valid() == true)

      Hint: loadSchema() returned a schema that failed validation —
            check the test fixture or the schema file itself.

Tests: 46 passed, 1 failed, 47 total
```

### Dispatch Hints and Lint

The built dispatch design and its compile errors are in [`IMP-type-system.md`](../implementation/IMP-type-system.md). The muted hints and the lint below have no code in the compiler. Each text is the same on every surface that shows it (compiler error, IDE hover, lint).

#### Static dispatch: neutral muted hint

```ynz
let best = findMax(players)        // muted: // static dispatch (T = Player)
```

Hover tooltip:
- **WHAT**: Yinz made a version of `findMax` just for `Player`, and `compare()` is called directly inside it.
- **WHAT INSTEAD**: to keep different shapes in one array, give them a contract with no `Self` after the first parameter (for example `draw(self)`) and declare `Array<dynamic ThatContract>`.
- **WHY**: Yinz knew which shape this call gets, so there is no lookup at run time.

#### Dynamic dispatch: cautionary muted hint (red-tinted)

```ynz
widget.draw()   // muted (red-tinted): // dynamic dispatch — looks up draw each call
```

Hover tooltip:
- **WHAT**: this call looks up `draw` while the program runs, because `widget` is a `dynamic Drawable` and the shape behind it can be different each time.
- **WHAT INSTEAD**: if every value is a `Button`, declare `Array<Button>` and `draw` is called directly.
- **WHY**: you wrote `dynamic Drawable` so one array can hold buttons and sliders, and that costs one extra lookup for every call to `draw`.

#### Lint when `dynamic` could have been static

```ynz
let things: Array<dynamic Drawable> = []   // yellow squiggle from `prefer-static-dispatch-when-one-shape`
things.add(button1)
things.add(button2)
// Every item is a Button. The dynamic form is not needed.
```

The lint fires when the compiler proves the `dynamic` collection only ever holds one shape. Suggested fix: change to `Array<Button>`.

## Deadlock Detection and Queue Primitives

Moved from `IMP-no-function-coloring.md`.

- Should the runtime detect deadlocks at run time? At compile time? The one case designed so far is the exit wait (`IMP-concurrency.md` "Stuck Tasks at Exit"). Detection while the program is still running, and at compile time, are open.
- Which queue primitives beyond `Channel<T>` exist: typed concurrent queues for task communication. The design lives in the standard library.

## `--kernel` Mode Details

Moved from `IMP-no-runtime-mode.md`.

- Whether `--bare` or `--no-runtime` become aliases of `--kernel`, the flag name `ynz build` takes today.
- Runtime-injection API shape: function pointers, contracts, or global static initialization.
- Cross-compilation targets: which target triples `--kernel` supports (ARM Cortex-M, RISC-V, custom MMIO platforms).
- Binary size: the no-runtime binary size baseline.
- Test infrastructure: how CI tests `--kernel` (QEMU, real hardware).
