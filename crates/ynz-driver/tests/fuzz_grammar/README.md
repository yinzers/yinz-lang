# Structured fuzzing harness — scope, mode matrix, budget, replay

Design note for the v0.3-M8 Track 4b harness. The generator is `mod.rs` beside this file; the
oracle it feeds is `../cross_impl_consistency.rs`.

---

## What it is

A **grammar-constrained** `.ynz` program generator. It emits only constructs it has already
typed, drawing every operand from a typed environment it maintains as it builds — so a generated
program is **type-valid by construction**. Token-level fuzzing is deliberately not what this is:
an unconstrained generator would spend its entire budget re-proving that typeck rejects garbage,
and every rejection would read as a harness failure rather than a compiler finding.

The consequence is a sharp contract worth stating plainly: **a generated program that fails to
compile is a GENERATOR bug, not a compiler finding.** The sweep reports it under that exact
heading.

## What the grammar covers

Declarations, emitted per program from the seed:

| Construct | Shape emitted |
|---|---|
| Shapes | 0–2 × `shape CrateN { weight: Int, label: String }` |
| Pure helpers | 1–2 × `function tallyN(a: Int, b: Int) -> Int` (no loop: never a CPU group member) |
| Loop helpers | 2–3 × one-argument functions that contain a `while` loop and return a CPU-ABI value: `spinN(n: Int) -> Int`, `buildN(n: Int) -> Array<Int>`, `labelN(n: Int) -> String`. These are the only callees a CPU group admits |
| Group host | `host0()`, only when the plan puts the group in a host function; `entrypoint` calls it |
| Suspending helpers | 1–2 × `function fetchN(n: Int) -> Int { wait sleep(1) … }` |
| Channel feeders | 1–2 × `function feedN(lend wire: Channel<T>)` — sends 1–3 values of `T`, then `close()`; `T` is drawn from `{Int, Array<Int>, Map<String,Int>, Number}` |
| Shape readers | one per declared shape — `function weighN(item: CrateN, out: Channel<Int>)` |

`entrypoint` body statements, drawn by weight from a 14-way menu, 10–19 statements per program:

- independent `let` bindings and small int expressions (`+`, `-`, and `*` between literals only);
- `print(v.toString())` and interpolated `print(\`v is ${v.toString()}\`)`;
- calls to the pure helpers (off in a program whose group sits in `entrypoint`: a two-argument call before the group would end the group's run of adjacent eligible calls);
- `wait fetchN(k)` — `wait`-prefixed everywhere except inside a planted fused group, where
  the suspending members are bare on purpose; off in a program whose group sits in
  `entrypoint`, because a `wait` before or after the group stops it forming;
- `Array<Int>` literals, `.add()`, `.count()`, in-range `arr[i].or(-1)`;
- `Map<String, Int>` literals, index read `.or(0)`, index assign, `.count()`;
- shape literals and field reads;
- inline channels: `Channel<T>(cap)`, `send`, `receive`, and — half the time — `close()` followed
  by a receive past end-of-stream (the v0.3-M8 Phase 4 contract: `none`, never a hang, never an
  error). `T` is drawn from `{Int, Array<Int>, Map<String,Int>, Number}` (v0.3-M8 Phase 8 fix
  round 3 — see "The owned-heap widening" below); `int` receives use `.or(0)`, the other three
  kinds use `.exists()`/`.value`;
- **handle-form spawn**: `let h = background fetchN(k)` then a blocking `h.receive()`;
- **the taught drain-loop idiom**: `background feedN(wire)` + a `while` loop on
  `.exists()`/`.value` until end-of-stream, `wire`'s element kind matching `feedN`'s;
- **the two-spawn Auto-Arc topology**: the same read-only shape binding handed to two
  `background` spawns with no write between them, each task reporting through one channel, and
  the caller reading its own view of the shape afterwards.

Roughly 90% of generated programs spawn `background` work — the surface this milestone is about.

## The group plan (`groups.rs`)

Each program draws one **group plan** (`draw_group_plan`): 30% plant nothing, 35% plant a group
in `entrypoint`, 35% plant one in the host function `host0`. The kind is drawn from three:

| Kind | Shape planted |
|---|---|
| `PureCpu` | 2–4 adjacent one-argument calls to loop helpers, each result bound to a `grpN` name, then printed |
| `Fused` | the same, with 1+ bare calls to distinct `fetchN` helpers among the members (the compiler fuses only at the top level of a function with no parameters) |
| `NestedPureCpu` | a pure CPU group inside an `if` arm of a zero-parameter function |

The compiler admits **one group per function**, adjacent members only, with no `wait` or
user-suspending call before or after it (`crates/ynz-typeck/src/cpu_admission.rs`). The generator
plants to those rules; the compiler can still decline, and the harness measures what it
actually did: the IR of the default build is searched for `ynz_rt_spawn_blocking_joinable`
(one call per spawned member), and the run prints `fuzz groups: ... N of M programs formed a CPU
or fused group (x%); K planted a group the compiler declined: [seeds]`. A planted-but-declined
seed is a finding about the compiler's admission, listed, not failed.

The sweep **fails** when fewer than 25% of the programs form a group (vacuity guard), and the
`fuzz` CI job fails when the `fuzz groups:` line reports zero.

## The widened mix (`axis.rs`, `failing.rs`)

The seed picks an axis (`seed % 8`), so any 96 consecutive seeds hold exactly 12 programs of each
widened axis and 60 of the baseline grammar above. The widening changes the mix inside a corpus,
never its size, and a baseline seed generates the same program as before the widening.

| Axis | What the program does | Why |
|---|---|---|
| `FailingMember` | a fused group in `host0` where exactly one member fails by dividing by zero (`failCpu0(0)` or `failIo0(0)`), next to quick, slow and napping siblings; `entrypoint` runs `let hostTask = background host0()` and joins it with `hostTask.receive()` | the crash exit and the alloc counters caught the three known bugs in the group failure path (#2539, #2544, #2633); the parallel against `--no-auto-parallel` comparison caught none of them |
| `GroupInLoop` | a group of 2–4 CPU or fused members inside a `while` loop of 2–4 rounds, in `host0` or in `entrypoint` | a group in a loop body declines to sequential today (parked #551), so these programs exercise the decline path for the crash and alloc signals. They are not counted as formed groups and not listed as planted-but-declined |
| `LongRunningMember` | a group in `host0` with at least one member that loops 1–3 million times (`slowText0`, `slowNames0`), called directly | members that outlive their siblings |

Constraints the axes keep:

- One failing member per group. Two failing members in a fused group print different errors in
  each mode (parked #2730), which the comparison would flag.
- A member fails by division, because an out-of-range `xs[i]` returns `Maybe<Int>` and does not fail.
- The failing host is joined through its handle, never by a sleep: a sleep long enough for the
  sequential mode (which runs the members one after another) makes a blocking lane depend on
  timing. The handle form needs a suspending function, so the failing group is always the fused
  kind; a pure CPU host cannot be joined this way (`host0` never suspends), and a failure one call
  deeper aborts the process.
- Widened programs have a lean `entrypoint` (3 to 6 statements), which pays for their longer
  members so the lane takes no longer than before the widening.
- The harness fails a failing-member program whose default run printed no `division by zero`
  (the failing member never failed, so the program tests nothing) and prints `fuzz mix:` with the
  count per axis; `.github/scripts/fuzz-lane.sh` fails the lane when a widened axis is missing.

Not covered: a failure directly in `entrypoint` or in an entrypoint-scope group (the default
build's exit code would be the failure, which the oracle reads as a crash), and a failing member
inside a loop.

## The owned-heap widening (v0.3-M8 Phase 8 fix round 3)

Channel element types were, until this round, locked to `int` — the prior text here claimed
`Array<Int>`/`Map<String,Int>` payloads "would produce correctly-REJECTED programs" because
v0.3-M8's transfer rules (`ConsumedBySend`, `TransferNeedsCopy`, `ParamNeedsGive`) "require
`.copy()`/`give` plumbing the grammar does not model." **That claim was checked directly and was
false.** A `let` built inside a feeder function (or directly in `entrypoint`, never read again
after its send) needs neither: nothing else in the program reads it back, so no consume-tracking
diagnostic can fire. The only real bookkeeping the widening needed was keeping a SENT binding out
of the pool a later statement could read from (`take_or_make_array`/`take_or_make_map` in
`mod.rs`) — verified by hand with three programs in the generator's own idiom before the widening
landed (a `background` feeder + drain loop for `Channel<Array<Int>>`; a `Channel<Map<…>>` and a
`Channel<Number>` in one program; an inline `Channel<Array<Int>>` send with no `background`
involved at all), all three compiling and running clean, byte-identical across the full mode
matrix. `Channel<Number>` exercises fr12's copy-through contract directly: the SAME `Number`
binding is sent more than once and is still readable afterward, proving it never joins the give
set.

**The widening surfaced two genuine runtime defects**, not generator bugs — full repro, bisection,
and disposition in Future Requirements #11 (`plan.md`) and the v0.3-M8 plan's `audit.md`,
FRAGO 015:

1. An `Array<Int>`/`Map<String,Int>` LOCAL declared before ANY suspension point in `entrypoint`
   (a `wait`, a `background`-handle `.receive()`, a channel `.receive()`) and later `.send()`-ed
   into a channel AFTER that suspension reads back corrupted (`SIGABRT`, null/misaligned pointer
   in `ynz_map_count`/`ynz_array_count`). A fresh local built and sent immediately, or the same
   local declared AFTER the suspension, is unaffected — confirmed both ways.
2. A `background` producer forced to actually BLOCK on a full channel buffer
   (`send_count > capacity`) can read back a HEAP ADDRESS where a sent value belongs — an
   uninitialized-or-freed read, general to both `int` and `number` (NOT `number`-specific as
   first recorded) and non-deterministic (~17-30% of runs, NOT the fixed rate first recorded). 2
   sends into capacity 1, or 3 sends into capacity 4 (neither forces the producer to block), are
   both unaffected. v0.3-M8 Phase 8 fix round 4 corrected this record against fix round 3's
   original claim, which had all three of those wrong (`number`-only, deterministic, an
   arithmetic "lost value" rather than a garbage read).

Neither is fixed inline (per this plan's CCIR item 5 / risk R5 — a genuine finding routes through
the plan-amendment seam, never a same-round patch). Both are avoided at the generator level with
narrow, evidence-backed guards documented at their exact code sites (`take_or_make_array`'s doc
comment for #1; the capacity computation in `stmt_background_drain_loop` for #2) — neither guard
narrows an entire element kind or construct; each targets only the specific shape that reproduces.
Verified with two independent 256-program local runs (seed bases 0 and 31337000) after landing
both guards: 256/256 compiled and ran, 0 findings, both runs.

**Fix round 4, BLOCKER 1: the reuse-from-pool branch this round's defect #1 guard was built
around was dead code from the moment it landed.** `stmt_channel_inline_kind` set
`Builder::suspension_seen` at the TOP of the composite — before the Array/Map arms below it ran
— so `take_or_make_array`/`take_or_make_map`'s `!suspension_seen` reuse check was already false
by the time either function's only caller reached it. Fixed by moving the assignment to AFTER
the composite's own sends and receives (see the comment at that call site in `mod.rs`); a
`fired_pool_reuse` counter and its floor in `per_construct_floors_hold_over_a_fixed_corpus` now
guard against this construct silently going dead again.

## What it deliberately does NOT cover, and why

- **Un-`wait`ed adjacent suspending calls outside a fused group.** Two of those form an
  auto-parallel I/O group whose members may legitimately finish in either order — the documented
  Model-A intended reorder (`IMP-concurrency.md`; the hand-written corpus carries
  `v0_3_m3b_p4_model_a_intended_reorder.ynz` as an oracle exclusion for exactly this). The oracle
  would flag it as a divergence; it is not one. A planted fused group is the exception: its helpers
  never print and the results are printed after the join, so its order is not observable. Locked by
  a generator test.
- **`.close()` on a channel a `background` feeder was spawned on.** Send-after-close from an
  in-flight task is a refusal path with its own dedicated fixtures; the generator does not
  stumble into it blindly.
- Modules/imports, `errors`, `options`, `dynamic`, generics, `for`-in, nested functions. Each is
  a candidate for a later widening of the grammar; none is needed for the concurrency surface
  Track 4b exists to cover.
- **`background` argument-evaluation order** (parked item 41). Every argument the grammar hands
  to a `background`-spawned call is restricted to a plain identifier or a literal — never a call
  expression with a side effect, so the grammar cannot emit a program shaped like
  `f(x, mutate(x))` where a plain call and a `background` spawn are entitled to disagree on
  whether the callee sees `x` before or after `mutate` runs. This harness does not exercise that
  question at all; it is not a gap this generator closes by construction, it is a construct the
  grammar never reaches for.
- **A blocked channel send (producer forced to wait for buffer space).** v0.3-M8 Phase 8 fix
  round 3's guard against defect #2 above (`stmt_background_drain_loop`'s
  `send_count.max(1 + below(4))` capacity floor) guarantees the consumer's channel capacity is
  never smaller than the producer's own send count — so that composite's producer can never
  block. The other two channel composites already couldn't block by construction
  (`stmt_channel_inline_kind` draws its send count FROM the capacity; the two-spawn Auto-Arc
  topology hardcodes `Channel<Int>(4)` against 2 sends). Corpus-wide, that leaves ZERO coverage
  of the blocked-send path — coverage this generator HAD before this round, and lost as the
  direct cost of containing defect #2. Restoring it is exactly the trigger recorded for defect
  #2 in Future Requirements #11 / the v0.3-M8 plan's `audit.md`, FRAGO 015: fix the blocked-send path, then let
  `stmt_background_drain_loop`'s capacity floor go back to drawing independently of
  `send_count`.

## Why the grammar is shaped this way (determinism)

The oracle compares programs byte-for-byte. Two properties make that legitimate here:

1. **Helpers never print.** Only `entrypoint` produces output, so a reordering the auto-parallel
   pass is entitled to make cannot move a print.
2. **Every receive is accounted for.** Every channel composite the grammar can emit is
   self-balancing by construction — it emits its own sends and its own matching receives inside
   one statement, so no generated program parks forever. (The corpus sweep also carries its own,
   independent liveness bound — see "The budget" below — as a backstop against a future grammar
   arm separating a send from its receive across statements.)

Order relaxation itself is **not** re-derived here. The oracle's
`output_order_is_scheduler_dependent` reads the SOURCE for `background`, so a generated
concurrent program is auto-classified with no exclusion list to maintain — the same authoritative
classifier the hand-written corpus runs under (`authoritative-derivation.md`). What stays strict
for every generated program, concurrent or not: the exit code, the stderr text, and the complete
multiset of stdout lines.

## The mode matrix

Each generated program is compiled and run across the full 2×2, plus a fifth run that counts
allocations (below):

| | optimized (default) | `YNZ_NO_OPTIMIZE=1` |
|---|---|---|
| **auto-parallel (default)** | baseline | compared |
| **`--no-auto-parallel`** | compared | compared |

The three non-baseline corners are compared pairwise against the baseline, which is transitively
all-pairs equality. Both axes must be observably invisible: auto-parallel changes *when* work
runs, the optimizer changes *how fast* — neither may change what the program observes. A
divergence is a silent miscompile.

### The alloc-counter run

The fifth run builds the default mode with `ynz build --emit-ir`, runs the binary with
`YNZ_ALLOC_COUNTER=1` and `YNZ_ALLOC_COUNTER_OUTPUT=<file>`, and reads the counter file the runtime
writes after shutdown. Its stdout and exit code must match the baseline, and three pairs must
balance: heap `alloc`/`free`, CPU join `handle_alloc`/`handle_free`, `string_alloc`/`string_free`.
This is the alloc-counter form of the card's "ASan / alloc-counter mode": the CI fuzz job has no
`libclang-rt`, so ASan is not used (`support::build_asan_from_ir` exists for a local run).

## Findings

Each finding is reported by program and seed, never as one "sweep failed" (`fuzz_grammar/findings.rs`):

| Kind | Meaning |
|---|---|
| `GENERATOR BUG` | the program did not compile or exited non-zero without crashing |
| `COMPILER ICE` | the compiler printed "This is a compiler bug" or `internal:` |
| `CRASH` | the default build died on a signal (exit 128+) or a runtime error |
| `TIMED OUT` | a mode outlived `FUZZ_RUN_BUDGET` |
| `MODE-DIVERGENT` | stdout multiset, stderr or exit code differs from the baseline |
| `ALLOC != FREE` | the alloc-counter run saw an unbalanced heap, handle or string pair |
| `ALLOC != FREE (string pair only, program calls Number)` | only the string pair differs and the program calls `Number`: card #702 (number-to-string result never released; the same class as `KNOWN_PLAIN_LEAKS` in `v03_m9_c7_leak_sweep.rs`) |

`KNOWN_FINDINGS` in `known_findings.rs` lists groups of seeds, one group per finding kind and
owning board card. A listed finding is printed as `KNOWN ...` and does not fail the test. The gate
is a ratchet, like the leak sweep's `KNOWN_PLAIN_LEAKS`: a new finding fails, and so does a listed
finding that no longer reproduces (delete the entry when its card is fixed), so the list only
shrinks. A group marked `nondeterministic` may be absent in a run, because the program's output
differs between runs; it is still listed by kind and seed. Adding an entry needs a board card that
owns the finding. There is no skip and no retry.

The `fuzz` job runs the fixed seed base 0 with 96 programs, so its findings are exactly the
entries for seeds 0 to 95. The per-PR test partitions skip the fuzz test, so the entries are
checked only by the `fuzz` job, or by a local run (the default 24 programs, seed base 0, checks
the entries for seeds 0 to 23).

## The budget

Bounded by the limits below, none of them open-ended:

| Bound | Value | Where |
|---|---|---|
| Corpus size, local default | 24 programs | `FUZZ_DEFAULT_PROGRAMS`, `crates/ynz-driver/tests/cross_impl_consistency.rs:887` |
| Corpus size, `fuzz` job | 96 programs | `.github/scripts/fuzz-lane.sh 96 0`, `.github/workflows/ci.yml:351` |
| Corpus size, nightly `fuzz-nightly` job | 768 programs from seed base `UTC date × 10000` | `FUZZ_NIGHTLY_PROGRAMS`, `.github/workflows/nightly.yml:165`; the seed base, `nightly.yml:190-191` |
| Per (program × mode) liveness kill | 90s | `FUZZ_RUN_BUDGET`, `crates/ynz-driver/tests/cross_impl_consistency.rs:894` |
| Whole `fuzz` job wall clock | 30 min | `timeout-minutes`, `.github/workflows/ci.yml:312` |

Each program is compiled and run five times (four modes plus the alloc-counter run, which builds
once more to keep the IR). Measured with the process limited to 4 CPUs: 96 programs = **83 s to
96 s**; 256 programs = **230 s**. The 90s per-invocation
bound is a liveness timeout, per `~/.claude/rules/testing.md` — it exists to catch a hang, never to
assert performance.

The per-PR test partitions skip `generated_corpus_byte_identical_across_mode_matrix` (the
`FUZZ_TEST` nextest filterset in `ci.yml`); the `fuzz` job runs it once, with `cargo test`. A plain
local `cargo test` still runs the 24-program default.

The `fuzz` job blocks the merge: the `Tests` job (the check `verification.json` requires) needs it, so a
finding in the fixed 96 programs fails `Tests`. Its vacuity guard (`.github/scripts/fuzz-lane.sh`) fails the step on zero
programs generated, zero compiled, no CPU or fused group formed, or a widened axis with no program.

The `fuzz-nightly` job of `.github/workflows/nightly.yml` runs 768 programs from a seed base
derived from the run date, so each night generates programs no earlier run saw. A date seed has no
`KNOWN_FINDINGS` entries, so any finding fails the job; read the seed from the `FUZZ_NIGHTLY_SEED`
notice and replay it below.

**A genuine finding does not get an inline fix.** It routes through the plan-amendment/FRAGO seam
(risk R5) instead of a silent same-round patch.

## Replay

A finding is reproducible from its **seed** alone (with the generator revision). Every generated
file carries its seed in the filename and in a header comment, and the sweep prints the seed base
on every run.

```bash
# Read the exact program a finding named:
YNZ_FUZZ_SEED=<seed> cargo test -p ynz-driver --test cross_impl_consistency \
  print_generated_program -- --ignored --nocapture

# Re-run a slice:
YNZ_FUZZ_SEED=<seed> YNZ_FUZZ_PROGRAMS=8 cargo test -p ynz-driver \
  --test cross_impl_consistency generated_corpus -- --nocapture
```

`print_generated_program` is `#[ignore]`d (`fuzz_grammar/mod.rs`), so
nextest needs `--run-ignored only` to run it:

```bash
YNZ_FUZZ_SEED=<seed> cargo nextest run -p ynz-driver --test cross_impl_consistency \
  --run-ignored only -E 'test(print_generated_program)' --no-capture
```

On failure the sweep **keeps** its scratch directory (it prints the path) and embeds the full
generated source in the failure text, so a finding survives even a later generator revision that
would change what a seed produces.

**Where an interesting case is promoted.** A generated program that reproduces a genuine
miscompile does not stay in the fuzz corpus — a seed is a weak pin, since any grammar change
invalidates it. It gets copied verbatim into `crates/ynz-driver/tests/fixtures/` as a named
fixture, at which point the hand-written sweeps above pick it up automatically and it is covered
forever regardless of what the generator does next. The fuzz corpus finds cases; `fixtures/` is
where they live.
