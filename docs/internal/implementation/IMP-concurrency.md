---
name: "IMP-concurrency"
description: "Full design document. Companion to docs/reference/REF-concurrency.md (user-facing)."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Concurrency — Design Decisions and Rationale

Full design document. Companion to [`docs/reference/REF-concurrency.md`](../../reference/REF-concurrency.md) (user-facing).

---

## Core Design Decision — Auto-Parallelization via Dependency Graph

**Decision**: No async, no await, no promises, no goroutines, no manual thread management. The compiler automatically parallelizes independent operations by analyzing the dependency graph of your code.

**Why**: Every existing concurrency model requires explicit developer action for reads:
- async/await: developers must annotate calls and compose with `Promise.all()`
- goroutines: developers must create goroutines and channels manually
- threads: developers manage thread pools explicitly

Most developers don't bother parallelizing reads — they write sequential code and lose performance. Yinz makes parallelization the automatic default. Developers only act for the cases the compiler can't infer.

**How it works**:
1. Compiler builds a dependency graph from variable usage
2. Operations with no shared variable dependencies are scheduled concurrently
3. Operations that use the result of another operation automatically wait for it
4. Write ordering is inferred from ownership annotations (`lend` = write, `share` = read)

---

## Suspension vs. Ordering — What's Automatic and What `wait` Does (LOCKED)

This is the authoritative statement of what `wait` means. Two different jobs were historically conflated — they are separate, and only the second is `wait`'s job.

**Suspension is automatic. You never write `wait` for it.** A call that can block (transitively reaches an I/O / may-block operation — today that is `sleep`) is compiled into a suspension point by the compiler's whole-program may-block analysis (no function coloring — see [`docs/internal/implementation/IMP-no-function-coloring.md`](IMP-no-function-coloring.md)). The function suspends and hands its thread back to the scheduler automatically. The IDE shows the inferred suspension as the muted `wait_points` hint. The user does **not** type `wait` to make a call suspend correctly.

**Ordering is also mostly automatic.** The compiler orders operations it can prove are dependent:
- **Data dependency** — if B uses A's result, B waits for A. (No `wait` needed.)
- **Same-resource ownership** — two writes to the same `lend` target are sequenced. (No `wait` needed.)
- **Independent operations run concurrently** — reads, and writes to *different* resources, with no data dependency between them, auto-parallelize. This is the default and it is the maximal-performance choice.

```
// No data flows between these two calls — the compiler overlaps them automatically.
let user = fetchUser(a)
let orders = fetchOrders(b)
render(user, orders)     // waits for both; overlap is free, no user action required
```

**`wait` does exactly one thing the compiler cannot infer: it forces a causal order between operations that are otherwise independent.** Write `wait foo()` when `foo` must complete before the next statement runs even though they touch different resources and pass no value between them — a happens-before that lives in the outside world, not in the Yinz value graph.

```
// Different external services, no value flows between them →
// the compiler would otherwise run these concurrently. `wait` forces charge-before-email.
wait chargePayment(order)      // Stripe
sendConfirmationEmail(order)   // SendGrid — must not fire if the charge failed
```

**The observable difference between writing `wait` and not is ordering vs. overlap:**
- `wait foo()` then `bar()` → `foo` completes, then `bar` starts. Guaranteed order.
- `foo()` then `bar()` (independent) → `foo` and `bar` overlap; either may finish first.

If two operations are already dependent (data or same-resource), `wait` is redundant — they were ordered anyway. **`wait` only changes behavior for _independent_ operations.**

**Idiomatic note**: prefer a data dependency over `wait` when one exists. `let receipt = chargePayment(order)` then `sendConfirmationEmail(receipt)` orders the two via the threaded `receipt` and needs no `wait`. Reserve `wait` for the genuinely-no-value-to-thread, different-resource causal-ordering case (and for FFI, where the compiler can't see effects at all).

**Why this is the locked default (Model A)**: independent writes to different resources auto-parallelize (maximal throughput for write-heavy work), and the ordering responsibility for the residual causal cases is on the user via `wait`. Decided: preserving source order for *all* writes by default is rejected (it leaves throughput on the floor for intensive work). The accepted cost: independent side effects can race unless ordered, surfaced through the IDE concurrency hints. In Yinz, `wait` IS ordering.

---

## Reads vs Writes — Ownership Does Double Duty

**Decision**: Use the existing `share`/`lend` ownership system to classify reads vs writes. No new annotations needed.

`share` in a function signature = function reads the resource. Multiple readers can run concurrently.

`lend` in a function signature = function writes to the resource. The compiler sequences writes to the same resource.

**Why this works**:

The ownership system already forces callers to declare intent at the call site. The compiler gets read/write classification for free — no special I/O tagging, no new concepts. The same rule that prevents data races also determines scheduling.

**Standard library tagging**:

Built-in stdlib functions are tagged internally:
- `file.write()`, `request.post()`, `request.put()`, `request.delete()` → writes
- `file.read()`, `request.get()` → reads

Multiple stdlib writes to the same resource auto-sequence. Writes to different resources can parallelize.

**User-defined functions**:

The compiler traces through user functions to determine if they contain writes. A function that calls `lend` on a resource is classified as a write for scheduling purposes.

---

## `wait` Keyword — Explicit Ordering

**Decision**: `wait` forces a function call to complete before execution continues. It is the user's tool for the one thing the compiler can't infer — a causal order between operations that are otherwise *independent* (different resources, no value threaded between them). See the authoritative "Suspension vs. Ordering" section above for the full model; `wait` is never needed for suspension (automatic) or for already-dependent operations (auto-ordered).

**When `wait` is necessary**:

Side effects that must be ordered but don't use each other's return values *and touch different resources* (so the compiler would otherwise overlap them):
```
wait chargePayment(order)      // Stripe — must complete before email
sendConfirmationEmail(order)   // SendGrid (different resource) — only starts after payment
```

External API calls where the compiler can't see the relationship:
```
wait request.post(`stripe.com/charge`, data)
request.post(`email.com/send`, receipt)
```

**When `wait` is NOT necessary**:

Data dependencies — if a function takes a value as an argument, the compiler already knows it must wait for that value. Explicit `wait` would be redundant.

**Honest estimate of `wait` usage**:

- **Reads → auto-parallelized. Zero `wait` needed.**
- **Writes to known stdlib resources → compiler auto-sequences. Zero `wait` needed.**
- **External API calls where order matters → `wait` needed.**
- **Fire-and-forget side effects in specific order → `wait` needed.**

The last two categories are real and common in backend code. The claim "most code never needs `wait`" applies to data-fetching code. Code with ordered I/O side effects will use `wait` regularly. This is intentional and acceptable — `wait` in Yinz replaces `await` in traditional models, with the advantage that reads NEVER need `wait`.

**Comparison to async/await**:

| Scenario | async/await | Yinz |
|---|---|---|
| Independent reads | Developer adds async/await | Automatic — zero effort |
| Ordered writes | Developer adds await | Developer adds wait — same effort |
| Write inference | Not possible | Compiler auto-sequences known writes |
| Fire and forget | Explicit handling required | `background doThing()` |
| Thread safety | Developer manages | Ownership prevents races at compile time |

Traditional models require explicit work for both reads and writes. Yinz only requires explicit work for ordered external side effects. Reads are always free.

---

## Loop Iterations — Sequential by Default

**Decision**: Loop iterations run one at a time, in order. This is the one exception to auto-parallelization.

**Why**:

Iteration counts are often unknown at compile time and potentially unbounded (3, 300, 300,000). Parallelizing thousands of iterations could overwhelm APIs, exhaust connection pools, or consume unbounded memory. The risk profile of unbounded concurrency is too high to default to parallel.

Independent statements in a function have a predictable, bounded count — typically 3 to 10. The compiler can see all of them statically. Loop iterations cannot be bounded statically.

The rule: bounded parallelism (independent statements) = auto-parallel. Unbounded parallelism (loop iterations) = sequential by default.

If a developer needs parallel loop processing, they'll use batch utilities from the standard library — an intentional advanced-use-case, not an accident.

---

## `background` — Two Patterns, One Keyword

**Decision**: `background` handles both fire-and-forget and long-running tasks. The developer's usage (store the handle or not) determines the pattern.

**Fire and forget** — don't store the handle:
```
background retryPayment(payoutId)
```

**Long-running** — store the handle, communicate via `.send()`/`.receive()`:
```
let monitor = background watchHealth()
monitor.send(`get-status`)
let status = monitor.receive()
```

**One keyword for both patterns**: `background` is the only keyword; keeping the handle (`let monitor = background ...`) or not expresses the intent, so developers do not choose between two keywords up front.

**MVP use case**: Fire-and-forget background tasks are the pragmatic MVP pattern. Production systems would eventually use a job queue (BullMQ, Sidekiq, etc.) with durability, retry logic, and observability. `background` bridges the gap for early-stage work.

---

## Ownership with Background Tasks — Why `.share` Fails

**Decision**: `.share` is a compile error for background tasks. Only `.give` (move) or `.copy` are valid.

**Why**:

A shared reference (`share`) is a borrow — it's only valid while the owner's scope is alive. A background task might still be running after the current function returns. If the current function's variables go out of scope while the background task holds a reference to them, the reference dangles. Yinz's ownership system disallows this at compile time.

**Why `.give` and `.copy` work**:

- `.give` transfers ownership to the background task. The original owner no longer exists — nothing can dangle.
- `.copy` creates an independent copy. The background task owns its copy, the caller owns the original. No shared reference.

**Compiler inference for ownership**:

The compiler auto-selects `.give` or `.copy` based on usage after the `background` call:

- Value NOT used after → compiler moves (`.give`). Zero copy overhead.
- Value IS used after → compiler copies (`.copy`). Caller keeps the original.

Developers can always force an independent copy explicitly: `background process(data.copy())`. There is no body-level `.give` form (ownership words are signature-only — [`IMP-ownership.md`](IMP-ownership.md) read-first note; `PostfixOpKind` is `Copy | Freeze`, checked against the parser, `git log --grep=m8-p2`); the give direction is what the compiler already does for a value the caller never reads again.

The IDE warns on large copies so developers can restructure if needed.

**One rule chooses, once.** Typeck's `record_spawn_arg_ownership` (`crates/ynz-typeck/src/check.rs:2954-3128`) records give, copy or share for every `background` argument, for the statement form and the handle form alike; codegen reads the record and never re-decides, and evaluates every argument left to right before any copy or hand-over (`lower_bg_arg_values`, `crates/ynz-codegen/src/emit.rs:25169-25174`). A channel at a declared `give` position, or at its last read, is given; any other channel is shared (the task takes a counted reference). A `const` is never given. The ladder is in [`IMP-ownership.md`](IMP-ownership.md) "The spawn ladder".

| Scenario | Compiler does | Cost |
|---|---|---|
| Value unused after background | `.give` (move) | Zero |
| Value used after background | `.copy` (clone) | Copy cost |
| Small value (String, Int) | `.copy` | Trivial |
| Large value, unused after | `.give` | Zero |
| Large value, used after | `.copy` + IDE warning | Developer restructures or accepts |
| Developer writes `.copy()` at the spawn | `.copy()` — independent copy for that task | Copy cost |
| ≥ 2 spawns read the same read-only value and nothing writes it between them: in one block, across a suspension, or one `background` in a loop (a shape, array, map or nested value of those) | one refcount-shared copy (auto-Arc — [`IMP-ownership.md`](IMP-ownership.md) "Auto-Arc — Sharing Topology"; the type floor is `arc_shareable`, `crates/ynz-typeck/src/types.rs:450-455`) | One copy + an atomic bump per task |
| Callee declares `share`/`lend` on a non-channel parameter | COMPILE ERROR (`crates/ynz-typeck/src/check.rs:6151-6177`) | — |

---

## Scope Exit and `background` Tasks — What Is Released and When a Task Stops

Every function, a `background` task's included, releases its heap locals at every exit edge by ownership: typeck lists each binding's fate per edge (`ReleasePlan`, `crates/ynz-typeck/src/release_plan.rs:1283-1294`; `Fate`, `release_plan.rs:160-167`) and codegen emits the list (`emit_release_edge`, `crates/ynz-codegen/src/emit.rs:32161-32167`, and `emit_release_edge_with`, `emit.rs:32172-32202`). The one rule for what is released there, the transfer rule at an exit edge, lives in [`IMP-ownership.md`](IMP-ownership.md) "The transfer rule at an exit edge"; this section states only what it means across a `background` boundary.

- **A value given, sent or stored is not released by the giver.** A `give` argument of a `background` call is owned by the task, and the task releases it at its own scope exits (or the spawn ladder does, at a position the worker does not release). A value sent on a channel belongs to the receiver from the `send`; the channel's element drop glue frees one nobody received (`channel_drop_glue`, `emit.rs:22775-22830`; the element kinds are `ChannelElemDrop`, `crates/ynz-typeck/src/types.rs:360-373`, chosen by `channel_elem_drop`, `types.rs:393-401`). A value given on only some paths is released by the paths that kept it (`Fate::ReleaseIfLive`, `release_plan.rs:160-167`; the take nulls the founder's slot, `MoveSite`, `release_plan.rs:200-209`).
- **A channel binding's reference is released at its scope exit** (`ReleaseStep::Channel` calls `ynz_channel_free`, `emit.rs:30642-30646`). The spawner's reference and each task's reference are counted holders of one channel; a release says a holder left, never which end it was ("Channel Close" below).
- **A `background` task handle leaving scope stops its task.** The handle local's release is `ynz_handle_free` (`ReleaseStep::Handle`, `emit.rs:30647-30651`, in `emit_release_body`, `emit.rs:30550-30660`; the runtime entry, `crates/ynz-runtime/src/handle.rs:544-573`), which aborts the task at its next suspension point: a task parked in `wait` does not resume, and what it would have done afterwards never runs. There is no detach and no join rule. A task that must finish keeps its handle live until then (`handle.receive()`). The frame, the argument copies and an unreceived result are each freed exactly once. [`IMP-no-function-coloring.md`](IMP-no-function-coloring.md) "Task Cancellation" owns the semantics, and `examples/pirates-roster/entrypoint.ynz` shows it running.
- **A fire-and-forget `background f()` has no handle**, so nothing leaves a scope: it runs to its end. The program waits for it when `entrypoint` returns ("Program Exit and Fire-and-Forget Tasks" below).
- **A CPU task cannot be stopped.** It has no suspension point, so a handle dropped over a running CPU task lets it finish and keeps its argument context until it ends ([`IMP-no-function-coloring.md`](IMP-no-function-coloring.md) "Task Cancellation", the CPU-bound edge case).

## Program Exit and Fire-and-Forget Tasks — The Program Waits

**Decision**: when `entrypoint` returns normally, the program waits for every fire-and-forget `background` task (one with no handle) to finish before it exits. Reason: Golden Rule 2, "No silent runtime failure": a task still running at exit used to be stopped with no message and exit code 0.

**How it works**:
- `crates/ynz-runtime/src/live_tasks.rs` counts the live fire-and-forget tasks: `ynz_rt_spawn` (suspending callee, counted for the life of its future) and `ynz_rt_spawn_blocking` (CPU callee, counted until its closure ends). One atomic word holds the count and a closed flag, so a spawn is one compare-exchange and a finish is one decrement.
- `ynz_rt_shutdown` (and `ynz_rt_shutdown_release`) first waits on a condition variable until the count is zero, with no deadline, and only then closes admission. A task spawned by a running task is always counted before its spawner finishes, so the wait cannot miss it.
- The wait runs before the runtime is taken apart, so a waited task can still spawn blocking work. `ynz_rt_init` reopens admission for a fresh init/shutdown/init cycle.
- Tasks with a handle are not counted. `entrypoint` releases its handles at its return edge (`cg.release_at_return`, `crates/ynz-codegen/src/emit.rs`) before it calls `ynz_rt_shutdown`, which stops them at their next suspension point. The handle is the way to say "do not wait for this task".
- `YNZ_SHUTDOWN_TIMEOUT_MS` (test-only) no longer bounds fire-and-forget tasks. It is still the window, 5 s by default (`DEFAULT_SHUTDOWN_TIMEOUT_MS`), that Tokio gives what remains after the wait, which is the tasks with a handle, to finish their cleanup. The recursion-cancellation fixtures bind a handle so that window cancels them.
- A program that ends because of an uncaught runtime error does not wait: `stop_program` aborts the process and an unhandled error from `entrypoint` calls `ynz_unhandled_error`, which exits with code 1. Neither reaches `ynz_rt_shutdown`.

**What stays as it is**:
- A task with a handle is tied to its handle: dropping the handle stops the task ("Scope Exit and `background` Tasks" above).
- No new keyword or marker. `auto-promotion.md` "Overrides": existing syntax already expresses the opt-out for a suspending task, and no real use case needs another.

**Consequences**:
- A task that never ends keeps the program running, like any endless loop the user wrote. That is not a failure. A handle-less `background` task that is deadlocked (it can never wake) stops the program with an error when the runtime can prove that nothing can wake it ("Stuck Tasks at Exit" below); a case it cannot prove keeps waiting. Handles for CPU-bound tasks stay their own registry item (`background-handle-nonsuspending-callee`), so an endless CPU task has no way to be stopped yet.
- The 5-second cut-off for fire-and-forget CPU tasks is gone.

**Language Design checks**:
- **`--kernel`**: `background` needs a scheduler there (`IMP-no-runtime-mode.md`), so a custom scheduler must provide a "wait for all tasks" hook next to its spawn hook.
- **Compile cost**: none. No compiler analysis changes.
- **Rust baseline**: what a careful Rust programmer writes is collecting the thread handles and calling `join` on each at the end of `main`. The runtime cost is one atomic step at each spawn and each finish, plus a lock and notify only when the count reaches zero.
- **Auto-promotion checklist**: no stricter or faster form for the compiler to prove here. The override direction "stop this task at exit" is the handle; the direction "wait for a handled task" is `handle.receive()`.

**Where the user sees it**: the `unused-variables` fix text for `let h = background f()` says that deleting `let h =` makes the program wait for the task, and the muted routing hint on a handle-less `background` line and the `background` hover say the same.

---

## Stuck Tasks at Exit — Stop With an Error Only When Nothing Can Ever Wake

**Status**: built (card #4807). Code: `crates/ynz-runtime/src/task_parking.rs` (task records, wake tracking, the proof), `live_tasks.rs` (the exit waiter and its nudges), `stuck_task_error.rs` (the report and its text).

**Decision**: while `entrypoint` has returned and the program is waiting for fire-and-forget tasks, the runtime stops with a teaching error and exit code 1 if and only if it can prove that no counted task will ever run again. A case it cannot prove keeps waiting. Reason: a wrong stop is worse than a hang (Golden Rule 2 asks for no *silent* failure, and a false stop is a failure with a message that lies).

### (a) The proof

A task can only be woken by something running: another task's channel `send`, `receive` or `close`, a timer, a CPU task finishing, or a handle's task finishing. Nothing outside the program can wake one (the runtime has no input/output sources; channels never close by themselves when a reference is dropped, only by `.close()`). So "no task can ever wake" is the same as "every live task is waiting on a channel, and nothing is running or scheduled to run".

The runtime proves it in four parts, all of which must hold on two scans in a row with no change in between:

1. **Every counted task is parked on a channel.** Each fire-and-forget task from `ynz_rt_spawn` has a small record (`task_parking.rs`) with one state word: `runnable`, `polling`, `woken during poll`, `parked on receive`, `parked on send`, `parked on something else`. The task's poll reports its state when it returns `Pending`: it is parked on a channel only when every pending result in that poll came from `ynz_channel_send_poll` or `ynz_channel_recv_poll`; a pending sleep, CPU join, handle receive/send, loop-yield (`ynz_rt_preempt_wake`) or anything unrecognised makes it `parked on something else`. A task that is blocked inside its own poll (for example `sleepBlocking`) is `polling`.
2. **No wake is in flight.** The runtime gives a counted task a waker of its own that forwards to Tokio's. A wake moves the state from `parked` to `runnable` (and from `polling` to `woken during poll`, so a poll that wakes itself, as Tokio's cooperative budget does for a channel, never ends as `parked`) before it reaches Tokio. A task that is `runnable`, or was woken during its poll, is not parked. The waker is the same object on every poll of a task, so channels' `will_wake` de-duplication still works.
3. **No uncounted work exists.** A second count holds every live task that is not a fire-and-forget task: handle tasks (`ynz_rt_spawn_handle`, until the future is dropped, so a task being aborted still counts) and joinable CPU tasks (`ynz_rt_spawn_blocking_joinable`, until the closure ends). It must be zero. The counted CPU tasks from `ynz_rt_spawn_blocking` are counted but have no record, so the count of live counted tasks then differs from the number of records and the proof fails. A loop-yield wake still on its way to the pool belongs to a task that is parked on something else, so part 1 covers it.
4. **The state did not change during the scan.** Each task record's state word carries a sequence number that every poll start, wake and poll end increments. The scan holds the registry locks, reads every record's word twice, and reads the uncounted count and the live count again; the proof holds only if both reads agree. A wake or poll that happened in between changes a sequence number, so the proof fails and the waiting continues. This closes the case where task A wakes task B and then parks itself between two reads.

Nothing wakes a parked task without a running actor, and parts 1 to 4 show there was none during the scan, so no counted task can ever run again.

**When the proof runs (no timer, no polling loop)**: the exit waiter in `wait_for_all_then_close` runs it when the wait starts and whenever it is nudged. A counted task that parks, a counted task that finishes, and the uncounted count reaching zero each set a "check needed" flag and notify the waiter only when the flag was clear, and only while the exit wait is blocked (one atomic load otherwise). Records live in 16 lock shards chosen by address, so spawns and finishes on different threads rarely meet; the scan takes every shard. The waiter clears the flag before it scans, so a nudge during a scan triggers one more scan.

### (b) Why the proof cannot stop a program that is still legitimately waiting

Every way a program can still make progress makes a part above fail, so the exit wait continues:

| Situation at exit | Part that fails | Result |
|---|---|---|
| A server loop, long CPU job or `sleep` timer is running | 1 (task is `polling`, `parked on something else` or a CPU task) | keeps waiting, as the design says |
| Task A waits on a channel that task B will feed after B's `sleep` | 1 (B is `parked on something else`) | keeps waiting |
| A send just woke a receiver that has not been polled yet | 2 | keeps waiting |
| A handle task, joinable CPU task or aborted task is still alive | 3 | keeps waiting (narrow on purpose: see below) |
| A task is waiting on a handle's `.receive()` | 1 | keeps waiting |
| A task or a worker changed state while the scan ran | 4 | keeps waiting, then re-checked on the next nudge |

A case where the runtime is unsure keeps waiting: unknown wait kinds count as `parked on something else`, and so does any state the scan could not read.

**Covered**: tasks all parked on channels with nothing else alive: a receiver on a channel nobody sends to or closes; a sender on a full channel nobody receives from; a cycle of tasks each waiting on another's channel.

**Not covered, still a silent hang**: a stuck task together with a sleeping task, a handle task or a running CPU task. Handle tasks could be added later by giving them the same task record; that is card #4815, because handle tasks are not waited for at exit and the proof for them needs their handle's lifetime.

**Assumption**: every sender is a Yinz task or the finished `entrypoint`. A Rust thread outside the runtime that holds a channel pointer (a unit test harness) can wake a parked task and is outside the proof. Audited: no test in `crates/ynz-runtime/tests` or the runtime's unit tests calls `ynz_rt_shutdown` with a counted task parked on a channel (`m2_runtime.rs` spawns one sleeping state machine; the others spawn CPU tasks, which have no record), and no compiled fixture relied on an outside sender.

### (c) The error

The wait returns a value, not a process exit: `wait_for_all_then_close` returns `Finished` or `Stuck(report)`, where the report lists each stuck task's name and wait kind. `stop_runtime` (behind `ynz_rt_shutdown` and `ynz_rt_shutdown_release`) flushes standard output, prints the report and exits with code 1 (the exit code of `ynz_unhandled_error`). The proof is testable without ending the test process, because a test calls `prove_no_task_can_wake` directly.

Text (three parts, in the `RUNTIME ERROR` layout of the other runtime errors; the three parts are the `StuckBackgroundTasksAtExit` entry in `registry/features.toml`, and a unit test in `stuck_task_error.rs` fails when the runtime's copy drifts from it):

```
RUNTIME ERROR: The program stopped because 2 background tasks can never continue. `entrypoint` has finished, and every background task still running is waiting on a channel that nothing left in the program can use.

    `collect` is waiting to receive a value
    `deliver` is waiting to send a value to a full channel

  Make something send the value a waiting task needs, or call `.close()` on its channel before `entrypoint` returns so `.receive()` gives `none` and the task ends. A task waiting to send needs someone to receive from its full channel, or more room in the channel. If a task should not outlive `entrypoint`, keep its handle (`let handle = background collect()`): `entrypoint` lets go of its handles when it returns, which stops their tasks.

  Why: The program waits for every background task without a handle to finish, and none of these tasks can finish, so the program would wait forever.
```

- The task list is per-site text in code: tasks with the same name and wait are grouped ("`worker`: 3 tasks, each waiting to receive a value").
- The task name is the callee's name, passed as a trailing static C string argument of `ynz_rt_spawn` (`task_name`; null for a caller that has none, which prints "a background task"). Names of channels are not known and are not printed; the wait kind is.
- No banned jargon (`registry/features.toml` `[[banned_jargon]]`) and no "deadlock", "park", "waker" or "wrap" in the text.

### (d) `--kernel` and cost

- **`--kernel`**: no change and nothing to build. `background`, `wait`, `sleep` and channels are compile errors under `--kernel` today (`IMP-no-runtime-mode.md`), so no counted task and no exit wait exists, and the runtime in this section is not linked. A future custom scheduler keeps the "wait for all tasks" hook that "Language Design checks" above requires; it may return `Stuck` with the same report fields if it can prove the four parts, or only finish and keep waiting if it cannot. That is optional for a scheduler and reports through the user's panic handler, not standard error.
- **Compile cost**: none for analysis. The only compile change is the static name string and one extra argument at each fire-and-forget spawn site: one read-only string per site and one more argument in the call.
- **Runtime cost, per fire-and-forget task**: one task record (one allocation) and one registry insert and remove at spawn and finish (one lock of one of 16 shards each; the count itself stays one atomic step). **Per poll**: two or three atomic read-modify-write steps on the task's own record and one forwarding call per wake; none of them touches a shared cache line. **Per channel park**: one atomic load of the exit-blocked flag. **At exit**: one scan, only when nudged. A handle task or a joinable CPU task pays only its entry in the uncounted count (one atomic step per spawn and per finish).
- **Rust baseline**: a careful Rust programmer who joins thread handles at the end of `main` gets no such message, so this cost is above that baseline, as "a message on deadlock needs some bookkeeping" (the Director of Engineering's ruling on card #4807). Measured with the same code on main: `spawn_rate` (10 000 fire-and-forget tasks that each send once to a channel, the entrypoint receiving all) and `ping_pong` (200 000 round trips of one value between the entrypoint and one task over two channels), release build, user plus system CPU time, base and new binaries run alternately, 30 to 60 runs per round, 3 to 4 rounds. Medians differed by +0 to +3% (`spawn_rate`) and +1 to +3% (`ping_pong`); the best run of 30 to 60 differed by -2 to +5% in both directions, while two rounds of the base binary alone differed from each other by up to 9%. Wall-clock time on this shared machine swung from 2 s to 10 s for the same binary, so only CPU time was compared. An earlier version with one global registry lock and a lock on every poll measured +5 to +7% on `spawn_rate`; the 16 shards and the lock-free poll path removed it.

**Where the user sees it**: the `unused-variables` fix text for `let h = background f()` says that deleting `let h =` makes the program wait for the task, and the muted routing hint on a handle-less `background` line and the `background` hover say the same.

---

## Stuck Tasks at Exit — Stop With an Error Only When Nothing Can Ever Wake

**Status**: built (card #4807). Code: `crates/ynz-runtime/src/task_parking.rs` (task records, wake tracking, the proof), `live_tasks.rs` (the exit waiter and its nudges), `stuck_task_error.rs` (the report and its text).

**Decision**: while `entrypoint` has returned and the program is waiting for fire-and-forget tasks, the runtime stops with a teaching error and exit code 1 if and only if it can prove that no counted task will ever run again. A case it cannot prove keeps waiting. Reason: a wrong stop is worse than a hang (Golden Rule 2 asks for no *silent* failure, and a false stop is a failure with a message that lies).

### (a) The proof

A task can only be woken by something running: another task's channel `send`, `receive` or `close`, a timer, a CPU task finishing, or a handle's task finishing. Nothing outside the program can wake one (the runtime has no input/output sources; channels never close by themselves when a reference is dropped, only by `.close()`). So "no task can ever wake" is the same as "every live task is waiting on a channel, and nothing is running or scheduled to run".

The runtime proves it in four parts, all of which must hold on two scans in a row with no change in between:

1. **Every counted task is parked on a channel.** Each fire-and-forget task from `ynz_rt_spawn` has a small record (`task_parking.rs`) with one state word: `runnable`, `polling`, `woken during poll`, `parked on receive`, `parked on send`, `parked on something else`. The task's poll reports its state when it returns `Pending`: it is parked on a channel only when every pending result in that poll came from `ynz_channel_send_poll` or `ynz_channel_recv_poll`; a pending sleep, CPU join, handle receive/send, loop-yield (`ynz_rt_preempt_wake`) or anything unrecognised makes it `parked on something else`. A task that is blocked inside its own poll (for example `sleepBlocking`) is `polling`.
2. **No wake is in flight.** The runtime gives a counted task a waker of its own that forwards to Tokio's. A wake moves the state from `parked` to `runnable` (and from `polling` to `woken during poll`, so a poll that wakes itself, as Tokio's cooperative budget does for a channel, never ends as `parked`) before it reaches Tokio. A task that is `runnable`, or was woken during its poll, is not parked. The waker is the same object on every poll of a task, so channels' `will_wake` de-duplication still works.
3. **No uncounted work exists.** A second count holds every live task that is not a fire-and-forget task: handle tasks (`ynz_rt_spawn_handle`, until the future is dropped, so a task being aborted still counts) and joinable CPU tasks (`ynz_rt_spawn_blocking_joinable`, until the closure ends). It must be zero. The counted CPU tasks from `ynz_rt_spawn_blocking` are counted but have no record, so the count of live counted tasks then differs from the number of records and the proof fails. A loop-yield wake still on its way to the pool belongs to a task that is parked on something else, so part 1 covers it.
4. **The state did not change during the scan.** Each task record's state word carries a sequence number that every poll start, wake and poll end increments. The scan holds the registry locks, reads every record's word twice, and reads the uncounted count and the live count again; the proof holds only if both reads agree. A wake or poll that happened in between changes a sequence number, so the proof fails and the waiting continues. This closes the case where task A wakes task B and then parks itself between two reads.

Nothing wakes a parked task without a running actor, and parts 1 to 4 show there was none during the scan, so no counted task can ever run again.

**When the proof runs (no timer, no polling loop)**: the exit waiter in `wait_for_all_then_close` runs it when the wait starts and whenever it is nudged. A counted task that parks, a counted task that finishes, and the uncounted count reaching zero each set a "check needed" flag and notify the waiter only when the flag was clear, and only while the exit wait is blocked (one atomic load otherwise). Records live in 16 lock shards chosen by address, so spawns and finishes on different threads rarely meet; the scan takes every shard. The waiter clears the flag before it scans, so a nudge during a scan triggers one more scan.

### (b) Why the proof cannot stop a program that is still legitimately waiting

Every way a program can still make progress makes a part above fail, so the exit wait continues:

| Situation at exit | Part that fails | Result |
|---|---|---|
| A server loop, long CPU job or `sleep` timer is running | 1 (task is `polling`, `parked on something else` or a CPU task) | keeps waiting, as the design says |
| Task A waits on a channel that task B will feed after B's `sleep` | 1 (B is `parked on something else`) | keeps waiting |
| A send just woke a receiver that has not been polled yet | 2 | keeps waiting |
| A handle task, joinable CPU task or aborted task is still alive | 3 | keeps waiting (narrow on purpose: see below) |
| A task is waiting on a handle's `.receive()` | 1 | keeps waiting |
| A task or a worker changed state while the scan ran | 4 | keeps waiting, then re-checked on the next nudge |

A case where the runtime is unsure keeps waiting: unknown wait kinds count as `parked on something else`, and so does any state the scan could not read.

**Covered**: tasks all parked on channels with nothing else alive: a receiver on a channel nobody sends to or closes; a sender on a full channel nobody receives from; a cycle of tasks each waiting on another's channel.

**Not covered, still a silent hang**: a stuck task together with a sleeping task, a handle task or a running CPU task. Handle tasks could be added later by giving them the same task record; that is card #4815, because handle tasks are not waited for at exit and the proof for them needs their handle's lifetime.

**Assumption**: every sender is a Yinz task or the finished `entrypoint`. A Rust thread outside the runtime that holds a channel pointer (a unit test harness) can wake a parked task and is outside the proof. Audited: no test in `crates/ynz-runtime/tests` or the runtime's unit tests calls `ynz_rt_shutdown` with a counted task parked on a channel (`m2_runtime.rs` spawns one sleeping state machine; the others spawn CPU tasks, which have no record), and no compiled fixture relied on an outside sender.

### (c) The error

The wait returns a value, not a process exit: `wait_for_all_then_close` returns `Finished` or `Stuck(report)`, where the report lists each stuck task's name and wait kind. `stop_runtime` (behind `ynz_rt_shutdown` and `ynz_rt_shutdown_release`) flushes standard output, prints the report and exits with code 1 (the exit code of `ynz_unhandled_error`). The proof is testable without ending the test process, because a test calls `prove_no_task_can_wake` directly.

Text (three parts, in the `RUNTIME ERROR` layout of the other runtime errors; the three parts are the `StuckBackgroundTasksAtExit` entry in `registry/features.toml`, and a unit test in `stuck_task_error.rs` fails when the runtime's copy drifts from it):

```
RUNTIME ERROR: The program stopped because 2 background tasks can never continue. `entrypoint` has finished, and every background task still running is waiting on a channel that nothing left in the program can use.

    `collect` is waiting to receive a value
    `deliver` is waiting to send a value to a full channel

  Make something send the value a waiting task needs, or call `.close()` on its channel before `entrypoint` returns so `.receive()` gives `none` and the task ends. A task waiting to send needs someone to receive from its full channel, or more room in the channel. If a task should not outlive `entrypoint`, keep its handle (`let handle = background collect()`): `entrypoint` lets go of its handles when it returns, which stops their tasks.

  Why: The program waits for every background task without a handle to finish, and none of these tasks can finish, so the program would wait forever.
```

- The task list is per-site text in code: tasks with the same name and wait are grouped ("`worker`: 3 tasks, each waiting to receive a value").
- The task name is the callee's name, passed as a trailing static C string argument of `ynz_rt_spawn` (`task_name`; null for a caller that has none, which prints "a background task"). Names of channels are not known and are not printed; the wait kind is.
- No banned jargon (`registry/features.toml` `[[banned_jargon]]`) and no "deadlock", "park", "waker" or "wrap" in the text.

### (d) `--kernel` and cost

- **`--kernel`**: no change and nothing to build. `background`, `wait`, `sleep` and channels are compile errors under `--kernel` today (`IMP-no-runtime-mode.md`), so no counted task and no exit wait exists, and the runtime in this section is not linked. A future custom scheduler keeps the "wait for all tasks" hook that "Language Design checks" above requires; it may return `Stuck` with the same report fields if it can prove the four parts, or only finish and keep waiting if it cannot. That is optional for a scheduler and reports through the user's panic handler, not standard error.
- **Compile cost**: none for analysis. The only compile change is the static name string and one extra argument at each fire-and-forget spawn site: one read-only string per site and one more argument in the call.
- **Runtime cost, per fire-and-forget task**: one task record (one allocation) and one registry insert and remove at spawn and finish (one lock of one of 16 shards each; the count itself stays one atomic step). **Per poll**: two or three atomic read-modify-write steps on the task's own record and one forwarding call per wake; none of them touches a shared cache line. **Per channel park**: one atomic load of the exit-blocked flag. **At exit**: one scan, only when nudged. A handle task or a joinable CPU task pays only its entry in the uncounted count (one atomic step per spawn and per finish).
- **Rust baseline**: a careful Rust programmer who joins thread handles at the end of `main` gets no such message, so this cost is above that baseline. Golden Rule 6 requires Chief's confirmation for a design that costs more than the baseline; the cost above is the minimum the proof needs (parts 2 and 4 need the per-task records and wakers), and Stage 2 measures it on a spawn-rate and a channel ping-pong program before and after, and reports the numbers.

**Where the user sees it**: the `RUNTIME ERROR` text on standard error and exit code 1. `REF-concurrency.md` ("A task that can never finish stops the program with an error") carries the user-facing text.

---

## Error Cancellation — Best-Effort with Result Discard

**Decision**: When an error occurs during concurrent operations:
1. Operations not yet started → cancelled, never run
2. Operations already in progress → run to completion, results discarded
3. Resources cleaned up via ownership (handles going out of scope trigger destructors)
4. Function exits with the error

**Why best-effort, not hard-cancel**:

True hard-cancellation of in-flight I/O is platform-dependent and unreliable:
- HTTP requests: no universal cancel mechanism; socket interrupts work but leave the server unaware
- File reads: OS-level cancel is platform-specific
- DB queries: mid-query cancellation may leave locks or partial writes

Best-effort discard is pragmatic and honest: in-progress work finishes, results are never used. Resources are freed through ownership — when pending handles go out of scope, their destructors close sockets, release file handles, etc.

---

## IDE Execution Plan — Non-Negotiable

**Decision**: The IDE must visually show what the compiler is parallelizing. This is not an optional enhancement.

**Why**: Auto-parallelization is invisible magic without visibility. Developers can't debug what they can't see. The IDE makes compiler decisions visible without requiring the developer to express them in code.

What the IDE shows:
- Which operations run concurrently (grouped with indicators)
- Which operations are sequential (dependency-ordered)
- Where `wait` forces explicit ordering
- Where the compiler inferred write sequencing
- Hover: "Runs concurrently with lines X and Y. Waits for: user (line 2)."

---

## Database Writes — MVP2

**Status**: Databases are not part of the initial standard library. The concurrency rules for when we add them:

**Same connection = sequential** (compiler sees same `lend` target):
```
function saveOrder(lend db: Database, order: Order) -> Nothing errors {
  db.insert(`orders`, order)           // sequential — same lend target
  db.insert(`auditLog`, order.log)     // sequential — same lend target
}
```

**Two connections = concurrent by default** (different `lend` targets):
```
function crossDbSync(lend db1: Database, lend db2: Database) -> Nothing errors {
  db1.insert(`users`, user)            // concurrent with db2 — different lend targets
  db2.insert(`usersBackup`, user)      // concurrent with db1
}
```

Use `wait` if ordering between connections matters:
```
wait db1.insert(`users`, user)
db2.insert(`usersBackup`, user)
```

**Connection pool**: pool-managed connections are handled by the pool — the compiler doesn't control which physical connection each call gets. Pooled calls to the same logical database may parallelize. Transactions handle ordering within a connection at the DB level; the compiler's auto-sequencing aligns naturally with transaction behavior.

Full database stdlib design (connection pooling, transactions, query builder, migrations) is tagged MVP2.

---

## Scope Boundaries — Deliberate Constraints and Deferrals

Every local type has a frame home except a `dynamic Contract` value, a stored range and an `errors` result of a `Fixed` list of unknown length, so every other local can cross a `wait` (`frame_home`, `crates/ynz-typeck/src/frame_home.rs:7-58`; the refusal, `unsupported_crossing_type`, `crates/ynz-typeck/src/check.rs:12994-13004`). The cases below stay deliberate compile errors.

### `ShadowsCrossingLocal` — same name re-declared around a suspension (deferred, clean compile error today)

A `let` binding that re-uses a name that already has a crossing-local frame slot is a compile error today. The guard is **safe-conservative**: it rejects any program where two bindings share a name around a suspension boundary, even when one of them might technically be unreachable from the other.

Two shapes are rejected:

**Shape A — nested shadow**: an outer `let x` before a `wait` AND a `let x` inside a nested block (if/while/for/match body) in the same function, where the outer `x` is read after the suspension resolving to the outer binding.

```
// ❌ — x crosses the wait AND is re-declared inside the if
function broken() -> Nothing {
  let x = 10
  wait sleep(5)
  if (someCondition) {
    let x = 20        // compile error — shadows crossing local x
    print(x.toString())
  }
  print(x.toString())
}

// ✅ — rename the inner binding
function fixed() -> Nothing {
  let x = 10
  wait sleep(5)
  if (someCondition) {
    let innerX = 20
    print(innerX.toString())
  }
  print(x.toString())
}
```

**Shape B — top-level redeclaration**: an outer `let x` before a `wait` AND a second `let x` at the TOP LEVEL of the function body after the suspension. The type checker rejects it as a language rule, even when all post-wait reads resolve to the redeclared binding. (Codegen now gives each binding its own slot, see "Per-binding slot identity" below, so the rule no longer protects against a shared slot.)

```
// ❌ — x=10 and x=99 both at top level, separated by a wait
function broken() -> Nothing {
  let x = 10
  wait sleep(5)
  let x = 99     // compile error — two top-level bindings share one frame slot
  print(x.toString())
}

// ✅ — use distinct names
function fixed() -> Nothing {
  let x = 10
  wait sleep(5)
  let xAfter = 99
  print(xAfter.toString())
}
```

The same two shapes apply to **parameters**: a parameter `p` occupies a frame slot at function entry.

- **Shape A (nested shadow)**: a `let p` inside any nested block (if/while/for/match body) is rejected in a suspending function. All nested param shadows in suspending functions stay rejected (`crates/ynz-typeck/src/check.rs:2664-2739`): the guard is unchanged language behaviour, and codegen no longer shares the parameter's slot with the inner binding (see below).
- **Shape B (top-level redeclaration)**: a `let p` at the TOP LEVEL of the function body shares the parameter's frame slot and is rejected regardless of whether the inner binding is read post-wait.

**Per-binding slot identity (the guards above stay as the language rule)**: slots, crossing allocas and `cg.locals` are still keyed by name, but codegen reads the module with a unique name per binding. Typeck's resolver records every declaration (`let`, `for` variable, desugared destructure alias, parameter) and which declaration each identifier use resolves to (`TypedModule::binding_names`, `BindingNames`, `crates/ynz-typeck/src/binding_names.rs:55-67`; naming rule `:16-22`); the first declaration of a name in a function keeps it, later ones become `name__N` (N unused anywhere in the function). `TypedModule::with_codegen_names` (`crates/ynz-typeck/src/check.rs:1069-1115`) applies the map to a clone through `BindingNames::apply` (`binding_names.rs:91-105`) — diagnostics, lints and the LSP keep the user's names — and fails hard when an identifier naming a local binding has no resolution entry. Any pass that looks a binding up by name after this point (e.g. a scope-exit release list) must use the unique name or the declaration key from that map. So the nested-shadow programs the guards do not examine (nested outer bindings, `for` variables, destructure aliases, non-crossing shadows) now get one slot per binding.

**Non-async functions**: a `let p` shadowing a parameter in a function that does NOT contain any `wait` is allowed — Yinz permits shadowing per [`docs/internal/implementation/IMP-linting.md`](IMP-linting.md) (`shadowed-variables` Tier-3 lint). The conservative guard only applies to suspending (async) functions where parameters are frame-slotted.

**Why the guard is still there**: slots, crossing allocas and `cg.locals` are keyed by name, and typeck now makes every binding's name unique for codegen, so the collisions the guard was written for cannot happen in generated code. The guard (`ShadowsCrossingLocal`) is kept unchanged because removing it is a language change, not a codegen fix. The user-level workaround is still: use distinct names.

**What it costs to lift** (small): delete the `ShadowsCrossingLocal` check and its parameter mirror in typeck and update the spec. Slot identity needs no further codegen change (per-binding names).

**Trigger**: user demand for re-using a name around a suspension in a program that cannot be restructured.

**Workaround** (always applies): rename any binding that re-uses a name already in use across a suspension boundary — two values with different semantics should have different names anyway (Golden Rule 4).

### A shape holding shapes across a `wait`

A `shape` whose fields are shapes crosses a `wait` like any shape: its whole ABI size (nested bytes included) is embedded in the composed frame, and a read after the `wait` sees the nested field. The same holds for the loop variable of a `for` over a `Fixed<Shape>` whose body waits: the element's bytes are copied into the variable's frame region at the top of each iteration, as for an `Array`, and released at its end (pinned by `v03_m9_c4338_fixed_param_iteration`). The frame home of every crossing type comes from `frame_home` in `crates/ynz-typeck/src/frame_home.rs`, which typeck staging, the frame layout, the slot counts and the drop entry all read. Pinned by `v03_w6_wait_crossing_types`.

### A suspending function returning a shape by value

A suspending function (one whose body contains a `wait`) returns a `Shape`, a shape that holds shapes, and a `Shape errors` by value. Plain, held in a local across a later `wait`, discarded, and through `background` with `h.receive()` give the output `--no-auto-parallel` gives, with every allocation freed. Pinned by `p18_suspending_shape_return`.

**Where the bytes live.** A bare `-> Shape` rides the frame's `Return` region the way a `Fixed` or a union does. `union_region_roles` reserves the shape's ABI size (`ShapeLlvmTypes::shape_abi_size`) plus `FRAME_SHAPE_REGION_SLACK_BYTES`, and it is the one producer both frame-size computations read. The resume function copies the owned returned shape into the region and stores the region's address in the return slot. The caller's `load_sm_return_value_typed` copies the region into its own slot before the frame is freed; a result bound to a crossing local is copied on into that local's frame region. The spawn wrapper reads the shape by value from the region before `free_frame`. A nested shape is a pointer to a counted heap cell, so the top-level ABI size covers every level.

**`Shape errors`** has no region of its own: its ok word is a counted heap cell (`shape_bytes_to_heap_cell`), as for a non-suspending function, and the SM return builds that cell.

**`background`.** A bare-shape task result uses `HANDLE_RET_KIND_UNION`: the spawn wrapper's move function copies the region into one heap cell, the completion's ok word, which `h.receive()` reads as it reads a `Shape errors` ok word. An unreceived result, a failed `errors` task, a discarded call, and a group member that returned before the group joined are each released once (`handle_result_release_fn`, `callee_result_type`, `release_returned_value`).

**Still declined, silently and never as an error:** a CPU group host that returns a shape. The host guard ("The guards a host must pass", `suspension_guards_fire_for_fn`, `crates/ynz-typeck/src/check.rs:16840-16847`, applied to a host or a function that pauses only because of one, `crates/ynz-typeck/src/cpu_hosts.rs:316-320`) declines a host whose return is a `Shape` or `Shape errors`, and the host then lowers sequentially.

### Generic functions that wait

A generic function whose body waits works. Each instance with concrete type arguments is compiled as an ordinary suspending function under its mangled name (`suspending_instances`, `crates/ynz-codegen/src/suspending_instance.rs:21-66`, called from `crates/ynz-codegen/src/emit.rs:986` and `crates/ynz-codegen/src/queries.rs:142`); an instance that still mentions a type parameter is skipped. `let h = background generic(...)` works the same way. A call of such a function inside a larger expression is refused like any suspending call ("`SubExprSuspendViolation`" below).

### One authority for the frame home (Foundation A)

What kind of frame home a value that survives a `wait` has is answered once, by `frame_home` (`crates/ynz-typeck/src/frame_home.rs:29-58`, kinds in `FrameHome`, `frame_home.rs:7-27`). Typeck's staging question (`FrameHome::stages_an_argument`, `frame_home.rs:108-117`), the frame layout and slot counts (`staged_region_slots`, `crates/ynz-codegen/src/emit.rs:15377-15391`) and the drop entry read that one table; `stage_value_in_frame` (`emit.rs:33283-33352`) fills the region it sizes. A suspending `for` over an array or map reads the collection and its count once, before the first pass, into the frame slots `__ynz_for_coll_N` and `__ynz_for_cnt_N` (`suspending_loop_slots`, `emit.rs:13268-13296`; names from `suspending_for_slot_names`, `frame_home.rs:155-181`), because the loop's SSA values do not reach the blocks after a `wait`. A name's slot is found through `frame_slot_of` (`emit.rs:31836-31850`). [`IMP-ownership.md`](IMP-ownership.md) "Staged arguments" owns what a staged argument costs and who releases it.

### A task hands its result back by value (Foundation B)

A task's result reaches its joiner whole, never as a pointer into the task's dead stack. A CPU member whose by-value result does not fit the 16-byte `YnzCpuResult` slot returns it through a counted heap cell the trampoline fills before the worker frame ends: `Number errors` (the 16-byte decimal cell the callee's `return` made), a bare `Shape` (word 0 is the cell, `CpuDropResult::ShapeCell`) and `Fixed<T, N> errors` with `T` one of `Int`, `Float` or `Bool` and a known `N > 0` (word 0 the error word, word 1 the cell, `CpuDropResult::FixedErrorsCell`). `cpu_result_abi_supports` and `cpu_result_ec_inner_is_safe` (`crates/ynz-typeck/src/independence.rs`) are the one admission; `cpu_member_result` (`crates/ynz-codegen/src/emit.rs`) is the one chooser of the release. The join copies the value out and frees the cell once (`free_joined_cpu_result_cell`); a task dropped with the result unclaimed releases the contents and frees the cell in its drop state (`release_cpu_result_in_frame`), and the detached-child release does the same. `Shape errors` needed no new cell: a plain callee's `return` already makes the counted cell for its ok word (`shape_bytes_to_heap_cell`), which is the cell the join reads, so #553's premise (the join reading a pointer into a dead worker stack) was false for it; the test for it is the ok arm under ASan. The error arm of a plain `T errors` member is unreachable from source today (the only `errors` sources are channel sends and `__testFallibleAsync`, both suspending), so no test can drive it. A `Fixed` of `String` or of unknown or zero length, and a `Fixed` return without `errors` (a base defect in a plain function), stay declined. A CPU-group result read after a later `wait` is an ordinary crossing local: the join's bind flushes it to its crossing slots and the reload restores it, with no second path for CPU results.


---

### `UnsupportedCrossingLocalType` — the types that cannot cross a `wait` (clean compile error)

Three kinds of local have no frame home and cannot cross a `wait`; every other type does. One verdict decides it, `unsupported_crossing_type` (`crates/ynz-typeck/src/check.rs:12994-13004`), which `check_function` reports (`check.rs:2454-2535`) and `suspension_guards_fire_for_fn` probes before promotion and back-edge yields (`check.rs:16775-16897`), so the error and the probes cannot disagree. Each refusal is a clean WHAT/WHAT-INSTEAD/WHY compile error rather than a silent miscompile, UAF, or SIGSEGV.

**What cannot cross, and why**:

- **`dynamic Contract`**: a fat pointer on the resume function's stack. Flushing it to the frame slot and reloading it after the next resume re-reads a dangling stack address, and no frame region holds one yet, so the crossing local is refused.

- **A stored `range` binding** (`let r = range(0,3)`): stored on the resume function's stack as a pair of bounds (i64 lo, i64 hi). When the function suspends the stack frame is freed; the crossing-local frame slot holds a dangling pointer on the next resume. Iterating that dangling range produces zero iterations — silent wrong output. The wait-inside-body form is caught separately by `StoredRangeWithWait`; this guard catches the case where the wait is at the TOP LEVEL before the loop. Registry entry: `range-crossing-local-with-wait`.

- **An `errors` result of a `Fixed<T>` of unknown length** (`is_errors_of_unsized_fixed`, `check.rs:13008-13017`): the cells of a sized `Fixed<T, N> errors` live in a frame region sized from `N`, and an unsized one has no region to size.

**Not a crossing type but a read after a `wait`: a map entry's fields.** `entry.key` and `entry.value` of `for (entry in map)` read after a `wait` inside the loop body are refused (`MapEntryFieldAfterWait`, `find_map_entry_field_after_wait`, `check.rs:15584-15635`, reported at `check.rs:2537-2566`). The state-machine map loop rebinds the `{key, value}` entry struct from the runtime on each body entry, and the struct lives on the resume function's stack. The entry variable is deliberately not a crossing local, so the program that reads both before the `wait` into their own `let` bindings crosses fine. Registry entry: `map-entry-fields-after-wait`.

**`Fixed<T, N>` in a function that waits or may run as a task**: such a function is built once, so a `fixed` parameter without a written length has no length for its body. It is refused where the body asks for the length (`FixedLengthMissingInTaskFunction`, `unsized_lengths_of_once_only_functions`, `crates/ynz-typeck/src/check.rs:1559-1613`; pinned by the `a_function_built_once_is_refused_an_unsized_list_it_*` and `a_function_built_once_is_refused_an_owned_unsized_list_with_heap_items` cases, `crates/ynz-typeck/tests/fixed_length_signatures.rs:191-224`); a function that never asks for it is not refused (the `a_function_built_once_that_*_is_not_refused` cases, `fixed_length_signatures.rs:227-240`). A `Fixed<String>` a task returned and the caller keeps across a later `wait` is accepted: its cells sit in a frame region (`a_received_fixed_of_strings_may_be_followed_by_a_wait`, `fixed_length_signatures.rs:243-270`).

**What crosses** (each type's home is one `FrameHome` arm; `crossing_local_slot_count`, `crates/ynz-codegen/src/emit.rs:15643-15690`, sizes it, and pinned by `v03_w6_wait_crossing_types`):

| Type | Frame strategy |
|---|---|
| `Int`, `Boolean`, `Float` | scalar i64/i1/f64 slot |
| `options` | the i8 tag, zero-extended into one slot (`FrameHome::Options`) |
| `Number` (decimal128) | 2 consecutive i64 slots (lo+hi) |
| `string`, `Array<T>`, `Map<K,V>` | heap-stable pointer stored as i64 |
| `Shape`, a shape holding shapes | frame-embedded struct bytes, region rounded up to 16 bytes |
| `T errors` (ErrorsCapable) | 2-slot {err, ok} struct |
| `Maybe<T>`, envelope unions | moved flag, then the `maybe` pair and union slot in a frame region |
| `Fixed<T, N>` | moved flag, then the cells in a frame region |
| `Maybe<union> errors`, `Fixed<T, N> errors` | `{err, ok}` slots, then a frame region the `ok` word names |
| `Channel<T>` | counted pointer in one slot |

**Frame-embedded shape regions are 16-byte aligned at runtime.** The composed frame lays
crossing locals out at 8-byte slot granularity, but a shape's LLVM struct carries the
ABI alignment of its widest field — 16 the moment it has a `number` (i128) field — and
every access through the shape's region pointer (field reads, the whole-struct copy a
`background` spawn makes for its task, any callee the shape is passed to) is emitted at
that ABI alignment; those sites cannot downgrade the claim the way a bare i128 slot does
(`FRAME_I128_SLOT_ALIGN`), because a callee's `scene.scale` read cannot tell a frame
shape from a heap one. So the frame honors the claim: `shape_frame_region_ptr` (the ONE
producer of the region pointer, read by every consumer from the crossing local's ptr
alloca) rounds the address up to `FRAME_SHAPE_REGION_ALIGN` (16), and
`shape_frame_slots` reserves `FRAME_SHAPE_REGION_SLACK_SLOTS` (one 8-byte slot) per
embedded shape so the rounded region still fits. The rounding is dynamic rather than a
static layout rule because a child sub-frame is embedded at an arbitrary 8-multiple
offset inside its parent, and it is stable across resumes because a task's frame never
moves. Codegen refuses to lower a shape whose measured ABI alignment exceeds 16 (the
compile-time link between the constant and the TargetData truth). Locked by the
`bgarg-number` hotfix (`git log --grep=bgarg-number`): a shape with a `number` field copied for a `background` spawn from an 8-mod-16
frame region made optimized ISel emit `movaps` and SIGSEGV; `--no-optimize` hid it
because `-O0` lowers i128 ops alignment-indifferently.

**Workarounds for what stays refused**:

| Type | Workaround |
|---|---|
| `dynamic Contract` | Extract the inner value before `wait`; use the primitive after |
| `range` binding (crossing `wait`) | Inline the range in the `for` header: `for (i in range(0,n))` |
| A map entry's `key`/`value` after `wait` | Read `entry.key`/`entry.value` before `wait`, bind to separate `let k`/`let v`, use those after |
| `Fixed<T> errors` of unknown length | Give the function that returns it a `Fixed<T, N>` return type with its length |

**What it costs to lift each**:
- `dynamic`: a per-type flush/reload strategy. ~half a session.
- `range` crossing local: store lo/hi bounds as two consecutive i64 frame slots and reconstruct the range alloca on reload. ~half a session.
- Map entry fields: two consecutive frame slots (mirroring the ErrorsCapable 2-slot path). ~half a session.

**Trigger**: a local of a refused type that is declared before a `wait` and read after it.

---

### `ECWrapperResultCollection` — collecting the result of a `background`-spawned `-> T errors` task (built, with `background-handle-form`)

The standalone EC wrapper (emitted for `background`-spawned suspending `-> T errors` functions) reconstructs the `{i64, i64}` EC struct from the frame's return slot and then calls `free_frame`. For `-> Number errors`, the ok-word points into the composed frame's 16-byte staging slot, which `free_frame` frees, so the wrapper's returned ok-pointer is invalid after it returns. This is safe for the fire-and-forget `background` statement, which discards the EC result without dereferencing the ok-pointer.

A caller that collects the result must copy it before `free_frame`. The handle form `let h = background ecFn()` does this. The inline-poll path (a suspending caller composing another `-> T errors` suspending function through the state-machine resume path) gives each `let` binding its own per-binding stable storage for a wide ok-value (copy-on-bind), so two bindings of the same `-> Number errors` callee never share its staging slot.

**How collection works**: the completion value is extracted from the frame's return slot inside `HandleStateFnFuture::poll`'s Ready arm — strictly BEFORE the embedded future's `Drop` frees the frame. A frame-interior wide ok-value (the `-> Number errors` staging slot) is copied to a handle-owned heap buffer and the ok-word repointed at it; the buffer is freed exactly once, at handle drop. One refinement over the paragraph above's prediction: the collected-vs-discarded distinction is keyed at COMPILE time on the spawn form (a handle spawn always extracts + copies; the bare fire-and-forget spawn path is byte-for-byte untouched) — there is deliberately NO runtime "was `.receive()` called yet" conditional anywhere. See `crates/ynz-runtime/src/handle.rs` ("R8 — copy-before-free, compile-time spawn-form-keyed").

The registry deferral entry `ec-wrapper-collect-on-completion` is retired (see the retirement note in [`registry/features.toml`](../../../registry/features.toml)); the design record is this section plus `crates/ynz-runtime/src/handle.rs`.

---

### `StoredRangeWithWait` — stored range variable as a suspending for-loop iterator (deferred, clean compile error today)

A `for` loop that contains a `wait` cannot yet use a stored range variable as its iterator. Typeck refuses it (Check 1a, `crates/ynz-typeck/src/check.rs:2388-2410`; the finder is `find_stored_range_wait_in_for`, `check.rs:15468-15515`).

```ynz
// COMPILE ERROR (StoredRangeWithWait):
let r = range(0, 3)
for (i in r) { wait sleep(5) }

// WORKS: inline the range in the loop header
for (i in range(0, 3)) { wait sleep(5) }
```

**Why**: the state-machine codegen for `for (i in range(...))` calls `extract_range_bounds(iter)`, which requires the iterator to be a literal `range(...)` call expression. For a stored range variable (`let r = range(...); for (i in r)`), the bounds must be recovered from the range's frame-backed alloca. That recovery path is not yet implemented; without the guard the codegen would ICE on "for-loop iter is not a call expression".

**Workaround**: inline the range directly: `for (i in range(0, n)) { ... }`. If `n` is a local that crosses a `wait`, it is already frame-backed and the inline form works without any changes.

**What it costs to lift** (~one session): in the SM range arm of `lower_sm_for`, detect when `iter` is an `Expr::Ident` with a `Type::Range` type, load the start and end from the range struct alloca in the frame (using `build_struct_gep` on the `{i64, i64}` range alloca), and use those values as the loop bounds. The rest of the range-loop SM codegen applies unchanged.

**Trigger**: a `for` loop whose body contains a `wait` and whose iterator is a variable with `Type::Range` — e.g. `let r = range(0,3); for (i in r) { wait sleep(1) }`.

This is tracked in [`registry/features.toml`](../../../registry/features.toml) as `stored-range-with-wait`.

---

### `ExpressionIterWithWait` — call-expression iterator in a suspending for-loop (deferred, clean compile error today)

A `for` loop that contains a `wait` cannot yet use a call expression as its iterator. Typeck refuses it (Check 1c, `crates/ynz-typeck/src/check.rs:2412-2433`; the finder is `find_expr_iter_wait_in_for`, `check.rs:15523-15574`).

```ynz
// COMPILE ERROR (ExpressionIterWithWait):
for (x in makeArray()) { wait sleep(5) }

// WORKS: bind the collection first
let items = makeArray()
for (x in items) { wait sleep(5) }
```

**Why**: the refusal predates Foundation A. Its diagnostic still says the loop header re-evaluates the iterator on every visit, which would call the function N+1 times. A suspending `for` over an array or map now reads the collection and its count once, before the first pass, into the frame slots `__ynz_for_coll_N` and `__ynz_for_cnt_N` ("One authority for the frame home (Foundation A)" above).

**Workaround**: bind the collection to a local before the loop. The bound variable becomes a frame-backed crossing local whose pointer survives suspension and is reloaded at each resume.

**What it costs to lift**: the slots a lift needs exist (`suspending_loop_slots`, `crates/ynz-codegen/src/emit.rs:13268-13296`); the guard and its diagnostic text (`check.rs:2412-2433`) are what remain.

**Trigger**: a `for` loop whose body contains a `wait` and whose iterator is a call expression — e.g. `for (x in makeArray()) { wait sleep(5) }`.

This is tracked in [`registry/features.toml`](../../../registry/features.toml) as `expression-iter-with-wait`.

---

### `Array<Shape>` with runtime-computed fields across `wait`

An `Array<Shape>` crossing local whose literal contains a runtime-computed field value (e.g. `{ id: 1, qty: a }` where `a` is a variable) is accepted. By-value inline element storage puts the shape element bytes directly in the array heap buffer (variable slot size = element ABI size from `shape_abi_sizes`), with no per-element pointer indirection, so the buffer survives suspension like any other crossing pointer local, whether field values are literals or runtime-computed.

```ynz
// WORKS:
let a: Int = 10
let items: Array<Item> = [{ id: 1, qty: a }]   // runtime field: qty = a
wait sleep(5)
for (it in items) { print(it.qty.toString()) }  // prints the real value — no dangle
```

**Acceptance coverage**: `crates/ynz-driver/tests/integration.rs` — `m5_p3_array_shape_runtime_field_crossing_runs` (the acceptance signal for this case), plus `m5_p3_array_shape_between_waits_runs`, `m5_p3_array_shape_nested_if_runs` and the literal-field boundary (`v03_m3a_p3_array_shape_literal_crossing_still_works`). Design record: [`docs/internal/implementation/IMP-collections.md` — "Array element storage — by-value inline"](IMP-collections.md#array-element-storage--by-value-inline-v03-m5).

---

## Permanent Positional Constraints on `wait`

Two restrictions on `wait` are **permanent design decisions**, not temporary limitations. Both are enforced at typeck and stay in force whatever happens to the `LocalCrossesWait` and `WaitInsideLoop` guards.

### `SubExprSuspendViolation` — suspending call in a sub-expression position

A suspending call nested inside a larger expression is a compile error (`suspending_calls_in_subexpr_position`, `crates/ynz-typeck/src/check.rs:16737-16745`, over `collect_subexpr_violations_in_expr`, `check.rs:17116-17252`; a call of a generic function that waits is refused the same way):

```
// ❌ — inner() is inside a + expression
let x = 1 + inner()

// ✅ — give it its own line
let result = inner()
let x = 1 + result
```

**Rationale**: Step-by-step style — one operation per line with a named variable — is Yinz's deliberate design (Golden Rule 9). Keeping each suspending call on its own statement also enables the auto-parallelization of independent statements: two `let a = wait fa()` / `let b = wait fb()` lines can be analyzed as independent and parallelized automatically. Expression-position suspension would require a different, more complex codegen path that buys nothing over the step-by-step style.

This guard is not a codegen limitation. It is a style constraint enforced at the language level.

### `MutualSuspensionCycle` — mutually-recursive suspending functions

Two or more different functions that call each other AND all suspend is a compile error:

```
// ❌ — ping and pong mutually call each other and both suspend
function ping(n: Int) -> Nothing { wait sleep(10); pong(n - 1) }
function pong(n: Int) -> Nothing { wait sleep(10); ping(n - 1) }

// ✅ — self-recursion works correctly
function countdown(n: Int) -> Nothing {
  if (n > 0) { wait sleep(100); countdown(n - 1) }
}

// ✅ — restructure: one function delegates to the other without suspending
function step(n: Int) -> Nothing { wait sleep(10) }
function loop(n: Int) -> Nothing { if (n > 0) { step(n); loop(n - 1) } }
```

**Rationale**: Self-recursive suspending functions work correctly — a function calling itself is always self-contained (the recursive frame is a heap-boxed child of the same function, and the drop guard walks the chain). Mutually-recursive suspending cycles require per-frame size metadata to safely cancel mid-wait, and the cases that arise in practice can always be restructured into non-mutual forms. The guard is permanent because the restructured form is always cleaner and the mutual-recursion case is rare.

---

## CPU Statement Parallelization

### What This Is

The I/O-overlap pass auto-parallelizes independent suspending (I/O) calls by interleaving them in the
state-machine's async event loop.  The CPU-parallelization pass extends that to **pure CPU-bound** calls: when two
or more independent, CPU-heavy statements appear in the same straight-line block, the
compiler schedules them on separate hardware cores concurrently, then collects results
before the next dependent statement runs.

The user writes exactly what they'd write without the pass:

```ynz
function analyzeGame(game: Game) -> Stats {
    let hits    = crunchStat(game.hits)
    let rbi     = crunchStat(game.rbi)
    let average = crunchStat(game.average)
    return combineStats(hits, rbi, average)
}
```

The compiler sees that `hits`, `rbi`, and `average` are independent (no data flows between
the three `crunchStat` calls) and emits parallel execution automatically.  The user never
writes `background`, `wait`, or any synchronization primitive.

### Promotion Rules (what gets parallelized)

A straight-line block is **promoted** to CPU-parallel execution when ALL of the following
hold:

1. **The enclosing function is pure-CPU** — its call graph contains no may-block intrinsics
   and no suspending helpers.  If the function is already a state machine (has `wait` inside
   it or calls a suspending function), its statements are scheduled by the I/O-overlap
   path, not this pure-CPU path — **unless** the state machine's top-level body itself admits
   a *mixed* CPU+I/O group, in which case poll-path fusion (below) spawns the CPU members and
   inline-polls the I/O members through one shared continuation.  A suspending host with no
   qualifying top-level mixed group still runs its statements sequentially through the
   ordinary I/O-overlap path.

2. **Two or more independent groups exist** — the independence analysis (the same analysis the
   I/O-overlap pass uses) finds a partition where at least one group holds ≥2 statements that share no data
   dependency.

3. **Every member of a CPU group does real work** — a statement is considered "CPU-heavy"
   when the callee is listed in the `does_real_work` set: its call graph reaches a loop
   (`while`/`for`) or recursion (self-recursion or a mutual cycle).  A cheap constant-return
   function does not qualify; bundling it would add blocking-pool spawn overhead without saving
   real compute time.

4. **Minimum two qualifying members per parallel group** — a singleton group cannot be
   parallelized with itself.

5. **Every member's arguments are ones the spawn context carries** — one or more arguments, each an
   `Int`, `Boolean` or `Number` literal, or a local (`cpu_member_carry`, `crates/ynz-typeck/src/cpu_admission.rs:322-340`,
   read by `block_cpu_group_members`, `cpu_admission.rs:519`). An `Int`, `Float` or `Boolean` is carried as its bits; a `Number` of up to 34
   digits as a 16-byte heap cell the spawn stages; a `String` or an `Array` of `Int`, `Float`, `Boolean` or
   `String` is *borrowed*: the worker reads the host's own value and nothing is copied. A borrowed position must be
   effectively read-only (`Reads` in `effective_ownership`, checked per callee by
   `cpu_member_params_are_carried`, `crates/ynz-typeck/src/independence.rs:285-306`) with no ownership modifier (or
   `share`), and the argument must be a `let` earlier in the same block of the host whose initialiser is owned by the host (a literal, an
   array literal or a call) and which the host never reassigns before the group (`local_is_owned_by_the_host`, `cpu_admission.rs:296-313`).
   The group is decided once, by `admitted_cpu_group`; codegen reads that answer (`spike_cpu_candidates`,
   `stmt_contains_cpu_group`, `stmt_block_has_direct_cpu_group`, `crates/ynz-codegen/src/emit.rs:16189-16305`) and never
   re-decides it. "CPU Member Carrier" below owns the carrier.

### Decline Rules (what does NOT get parallelized)

The compiler declines to promote when ANY of the following hold:

- **The function calls a suspending helper** — it will be a state machine; the I/O-overlap pass handles it,
  unless the state machine's top level admits a mixed CPU+I/O group, in which case poll-path fusion fuses
  it (see below) — this pure-CPU path itself still never fires on a suspending host either way.
- **All groups are singletons** — nothing to parallelize in parallel with.
- **No member does real work** — per rule 3 above, cheap helpers are not worth spawning.
- **A member's arguments are not carried** — rule 5 above: an expression argument (`seed + 1`), a call with no
  argument, a `give` or `lend` position, a position the body or its callees may write or whose ownership is unknown,
  a borrowed argument that is a parameter of the host, a reassigned local or a local with a borrowed initialiser, a
  nested array, `Map`, shape, `Maybe`, union or channel argument, a bignum `Number` argument (over 34 digits), or a
  return outside `cpu_result_abi_supports`. The function then runs sequentially, with the output
  `--no-auto-parallel` gives.
- **Auto-parallelization is disabled** — the `--no-auto-parallel` build flag, or `--kernel` (no scheduler to
  spawn onto), turns promotion off entirely. Both are fields of the `BuildMode` salsa input
  (`crates/ynz-parser/src/db.rs:36-46`); the driver sets it from the command line
  (`crates/ynz-driver/src/main.rs:232-235`; `ynz run` takes only `--no-auto-parallel`, `main.rs:290-293`), and the promotion query
  and codegen read it through `no_auto_parallel_input` and `kernel_mode_input`
  (`crates/ynz-typeck/src/queries.rs:698-705`), so a database that outlives one build (watch, IDE) re-decides
  when a switch changes and no environment variable is read. `--no-auto-parallel` is the program-wide override
  for the "force sequential" direction; per-site, an explicit `wait` between two statements forces
  them to run in order.

### Panic Re-Raise

A CPU member that fails is re-raised into the function that joins the group, at the join poll that sees it: `ynz_rt_join_poll` frees the handle box, then `resume_unwind`s the member's failure (`crates/ynz-runtime/src/runtime.rs:2095-2160`). The joiner then fails like any other task ("Runtime Errors Inside Tasks" below). The `RUNTIME ERROR` text is the member's own, printed where it failed; the join adds none and there is no special concurrency error type. In a group with no borrowed argument the join does not wait for the other members: it releases them on the unwind (detach, "Cancellation Detach Constraint"), so a second failure is never observed. In a scoped group (a member borrows a heap argument) the unwind first waits for every other member to finish ("CPU Member Carrier"), so a sibling's own `RUNTIME ERROR` text can print before the host fails. A member's failure outside a `background` host aborts the process in both modes.

### Runtime Errors Inside Tasks

A runtime error (division by zero, overflow) unwinds to the task boundary of the task it happens
in (`C-unwind`; the runtime marks task threads with a `TaskScope`; `raise`, `crates/ynz-runtime/src/task_failure.rs:48-53`; the catch, `SpawnStateFnFuture::poll`, `crates/ynz-runtime/src/runtime.rs:1308-1351`). Only that
task ends, and it releases what it holds (see "A failed task releases its values" in
[`IMP-ownership.md`](IMP-ownership.md)). A task with a handle delivers the failure through `h.receive()` as the error arm
(`T errors`), carrying the cause (`deliver_failure`, `crates/ynz-runtime/src/handle.rs:264-280`); a fire-and-forget task leaves the `RUNTIME ERROR` text on stderr.
A CPU group member's failure is re-raised into whoever joins the group, as above. Outside any
task the failing site prints the `RUNTIME ERROR` text, flushes stdout and aborts (`stop_program`, `task_failure.rs:43-46`; `ynz_rt_run_entrypoint`, `runtime.rs:1623-1676`). A group
whose member fails (CPU, I/O or fused) releases its other members on the unwind: a live CPU join handle,
a finished CPU member's unclaimed result, a parked I/O member's `Sleep` box and frame
(`release_group_io_member`, `crates/ynz-codegen/src/emit.rs:11503-11592`; `release_unclaimed_cpu_result`, `emit.rs:11771-11784`).

### Cancellation Detach Constraint

A CPU member cannot be cancelled once dispatched. If the driving function leaves early (a `return` before the join, or a failing sibling), the join handle is freed. For a group with no borrowed argument that detaches the child (`ynz_rt_join_handle_free`, `crates/ynz-runtime/src/runtime.rs:2200`; the `Drop`, `runtime.rs:1844`): the child runs to completion and its result is released exactly once, by whichever of the child and the freed handle finishes second (`DetachableCpuResult`). This matches Tokio `spawn_blocking` semantics.

A group in which a member borrows a heap argument is *scoped* and does not detach: no path may end the host's frame while a member still reads the host's value, because the borrowed value may belong to any ancestor frame, which frees it as it unwinds. Every scoped handle ends in `Drop for CpuJoinHandle`, which first waits until the child has finished (`wait_for_scoped_child`, `crates/ynz-runtime/src/runtime.rs:1834-1841`; `ChildFinishGate`, `crates/ynz-runtime/src/scoped_wait.rs:3-60`). A guard the worker closure owns (`FinishSignal`) marks the child finished when it returns, unwinds, or is dropped unrun by the pool, so the wait cannot hang. On a multi-thread Tokio runtime the wait runs under `block_in_place`; on any other flavour or off the runtime it blocks the dropping thread, which never panics, since a `current_thread` runtime keeps running the blocking pool. The host also waits explicitly (`ynz_rt_join_handle_await_finish`, `runtime.rs:2163-2167`, emitted by `emit_scoped_handle_waits`, `crates/ynz-codegen/src/emit.rs:11471`) in its drop entry and in the unwind pad, before any local is released: the frame's drop entry frees the host's locals before the handle's `Drop` runs, so the handle's own wait alone is too late. This is `std::thread::scope`'s guarantee. The cost is wasted CPU on the early-exit path and a dropped parent waiting out the longest running member.

### Worth-It Proxy

The CPU-parallelization pass uses a conservative worth-it proxy rather than runtime profiling:

- The function's call graph is inspected for loops (`Stmt::For`, `Stmt::While`) and for
  recursion (self-recursion `f → f`, or a mutual cycle of size ≥ 2 in the call graph).
- If either is found, the callee is marked `does_real_work = true` in the signature table.
- Only `does_real_work` callees appear in CPU parallel groups.

This proxy avoids the need for PGO or runtime cost models at the expense of potentially
missing some genuinely-expensive functions that have neither loops nor recursion.
That is acceptable: skipping a promotion is always correct; a false-positive promotion adds
spawn overhead to a cheap function (soundness issue, not a miscompile — but wasteful).

Future: PGO-based cost models (v0.6+) will replace the proxy with profile-guided thresholds.

### Same-Callee CPU Calls

The same-callee restriction does **not** apply to CPU members.  Two data-independent calls to the
SAME CPU callee — `crunchStat(a)` + `crunchStat(b)`, or `fib(40)` + `fib(41)` — DO run in
parallel: each spawn gets a per-invocation ctx, and the handle/result slots are keyed by
`(group, member-index)` rather than by callee name, so the two invocations never alias each
other's frame slots.  The independence analysis (`partition_groups_classified`) gates the
same-callee branch on `MemberClass::Suspending` only, so CPU members skip it entirely.

Two calls to the same suspending (I/O) function overlap too, in a pure-I/O group: see "Same-Callee I/O Calls" below. Inside a fused CPU+I/O group the same-callee rule for suspending members remains.

### CPU Member Carrier — typed arguments and wide results

**Status**: built for card #2744 (plan #35, gap 2); "As built — where the code differs from the design" below lists every difference. The code is `cpu_member_carry` (`crates/ynz-typeck/src/cpu_admission.rs:322-340`) and `local_is_owned_by_the_host` (`cpu_admission.rs:296-313`); `cpu_arg_class` (`crates/ynz-typeck/src/independence.rs:270-283`), `cpu_member_params_are_carried` (`independence.rs:285-306`), `cpu_supported_callees` (`independence.rs:308-328`) and `cpu_result_abi_supports` (`independence.rs:340-349`); `emit_cpu_member_spawn` (`crates/ynz-codegen/src/emit.rs:16679-16810`), `build_cpu_trampoline` (`emit.rs:16395-16417`), `emit_task_call` (`emit.rs:26416-26480`), `emit_task_arg_frees` (`emit.rs:26482-26499`), `emit_scoped_handle_waits` (`emit.rs:11471-11501`), `CpuDropResult` (`emit.rs:11259-11270`) and `cpu_member_result` (`emit.rs:11744-11754`); and the scoped wait (`crates/ynz-runtime/src/scoped_wait.rs:3-60`, `CpuJoinHandle` at `crates/ynz-runtime/src/runtime.rs:1730`). The worker stack fix for #2712 is `crates/ynz-runtime/src/worker_stack.rs:36-47`. The proof programs are `crates/ynz-driver/tests/v03_c2_typed_cpu_members.rs`, `v03_c2_typed_cpu_member_timing.rs` (its wall-time test runs in the nightly lane) and `v03_c2_worker_stack.rs`, `crates/ynz-typeck/tests/cpu_member_carry.rs`, and `crates/ynz-runtime/tests/c2_scoped_member_wait.rs` with the loom models in `loom_tests.rs`.

#### The result slot

A member's result travels in a 16-byte slot (`YnzCpuResult`, `crates/ynz-runtime/src/runtime.rs:1713`). Returns of `Int`, `Float`, `Boolean`, `String`, `Array`, `Map`, `Number`, `T errors` of those and `Shape errors` fit it (`build_cpu_trampoline` packs, `cpu_member_result` picks the release). A return too wide for it, a bare `Shape` or a `Fixed<T, N> errors`, uses a counted cell, so the join never reads a pointer into the worker's dead stack (#553).

#### The decision

A member **borrows** a read-only heap argument, as a careful Rust fork-join does with `std::thread::scope`: the worker reads the caller's own value, and nothing is copied per member. What makes a borrow sound across a worker that cannot be stopped is that the host never lets its frame end while a borrowing member runs: the join waits. Everything else is the `background` protocol and the `Number errors` cell protocol already in the code.

1. **Context**: `N × 8` bytes, word `i` the stable bits of parameter `i`, as in the `background` context (`lower_expr_background`: `to_i64_bits`). `ynz_rt_spawn_blocking_joinable` already takes `ctx_size` and copies it to a worker-owned block (`copy_ctx_to_heap`, freed by `FrameDropGuard` on return and on unwind). Today's `ctx_size = 8` becomes `8 × N`.
2. **What a word holds, by argument class** (one table, `cpu_arg_class`, read by the spawn and by the trampoline):

| Argument | Position | Word | Who frees | Cost |
|---|---|---|---|---|
| `Int`, `Float`, `Boolean` | any | the bits | nobody | none |
| `Number` up to 34 digits | any | pointer to a 16-byte heap cell staged at the spawn (`number_to_heap_cell`, as today) | the trampoline, after the call | O(1), a fixed 16 bytes |
| `String`, `Array<T>` | effectively read-only | the caller's own pointer | the caller, at its own scope exit | none |
| `String`, `Array<T>`, bignum `Number` | declared `give` | not admitted in this card (see "As built") | | |
| any | `lend`, or read-write in the body | not admitted | | |

   A heap position is **effectively read-only** when `effective_ownership` classifies it `Reads`: the body and everything it calls only read it. `Writes` and `Unknown` are not admitted. This is the task-side proof Auto-Arc already relies on ("Auto-Arc — Sharing Topology"); no second classifier is written.
3. **The join waits for borrowing members.** A group in which at least one member borrows a heap argument is a *scoped group*. Its handles are created with a scoped flag (one added argument of `ynz_rt_spawn_blocking_joinable`; the fused path passes 0). The one choke point where every handle ends, `Drop for CpuJoinHandle` (`runtime.rs`), already runs on every path: the join's failure unwind, the parent's drop state and `cleanup_spike_cpu_handles`. For a scoped handle whose result was not consumed it first waits until the child has finished, then frees as today (the finished child's unclaimed result is released by `DetachableCpuResult`). The wait ends in one of two ways, signalled by a guard the worker closure owns, so it cannot hang: the child returned or unwound, or the pool dropped the closure without running it (runtime shutdown). The wait runs under `tokio::task::block_in_place` when the dropper is a runtime worker, so the worker's other tasks move to another thread, and runs directly otherwise.
   The result: no path ends the host's frame, and so no ancestor can free a borrowed value, while a member still reads it. That is `std::thread::scope`'s guarantee, and it is the hazard of "Cancellation Detach Constraint" answered. Groups with no borrowed heap argument keep detach unchanged.
4. **Trampoline**: the body of `lower_expr_background`'s closure (load word, `i64_bits_to`, `invoke` with an unwind pad that frees what the worker owns and resumes, free after the result is packed) is extracted into one helper that both the `background` closure and `build_cpu_trampoline` call (Reuse: same job, same unwind protocol). A borrowed word frees nothing, a given word and a `Number` cell free as the `background` ladder does. `callee_takes_bare_number` is deleted: a `Number` argument is one more word the helper already stages.
5. **Result**: the 16-byte `YnzCpuResult` stays. A return whose by-value form does not fit two words (`Shape`, `Shape errors`, `Fixed<T, N> errors`) is a **wide result**: the trampoline allocates a counted cell of the value's size, moves the value into it before the worker frame ends, and packs the cell pointer (`T errors`: error word in word 0, cell pointer in word 1, null on the error arm; a bare `Shape`: cell pointer in word 0). This is the `Number errors` cell protocol generalised, so `CpuDropResult` gains `ShapeCell` and `FixedErrorsCell` beside `NumberCell` ("As built"), and `cpu_member_result` stays the only chooser. Three readers consume that one answer: the join bind copies the value out and frees only the cell; the drop path of a cancelled parent and the detached-child release (`DetachableCpuResult`) run the type's release glue on the contents and then free the cell. Nothing the join reads lives on a worker stack, which removes the producer of #553. A result is a fresh value even when the callee returns a borrowed argument (`copied_at_return`), so a result never aliases a borrow.
6. **Admission**: one function in `cpu_admission.rs`, `cpu_member_carry`, replaces `arg_carried_by_spawn_ctx`, `single_carried_scalar_arg` and `single_scalar_arg` as the only answer to "can this call be a pure-CPU member". It requires: a direct call of a callee that does real work, is not the enclosing function and is not suspending; one or more arguments, each a literal or a local (an expression argument stays declined: evaluating it on the parent before the spawn can fail or reorder against an earlier member's output); each argument's type equal to the callee's parameter type and one of `Int`, `Float`, `Boolean`, `Number`, `String`, `Array<T>` with `T` one of those scalars or `String` (nested arrays, shapes and maps as arguments stay declined, each needs its own test); every heap position `Reads` (a `give` position declines, "As built"); a return in `cpu_result_abi_supports`, which gains the wide set above. The effective-ownership report reaches admission through `cpu_supported_callees`, not through `decide_cpu_hosts`, which is unchanged. Codegen reads the typeck answer as it does today and re-decides nothing. The fused group keeps its one-scalar-argument rule, written as `cpu_member_carry` restricted to one `Int` or `Number` argument, so the wider carrier does not reach a path no test covers.
7. **Write floor**: for a pair of CPU members the type floor is replaced by the proof in rule 2. The floor existed because a mutable-heap argument could alias another binding and the callee might write through it, which an AST pass cannot disprove. A member admitted here has no write path: every heap position is `Reads` through the whole call graph. Two members may read one array, or two aliases of it, because only reads happen; the host runs no other statement between the spawns and the join, so nothing writes while the members read. `stmts_are_independent` keeps the type floor for every pair that has a suspending member (I/O members have no such proof). The data-dependency checks (a member's bind read by a later member, shadowing) are unchanged.

Alternatives weighed (evidence in the commit): copying every non-`give` heap argument at the spawn (the first design) is simple and survives a detach, but it costs O(size) per member that careful Rust does not pay (Golden Rule 6) and can lose to sequential, so it is rejected. Auto-Arc (`ArcBlock`) removes the per-member copy but mints one shared copy per group (O(size) plus a header and two atomics) and applies only when two members read the same value, so a group of distinct arrays still copies each; it is the fallback if the wait in rule 3 is refused, and that cost would then need Chief's confirmation under Golden Rule 6. A borrow that detaches on failure with the release deferred to the child cannot work: the borrowed value may belong to any ancestor frame, which frees it when it unwinds, so only a wait (or a count on the value itself) holds the lifetime. A second 16-byte slot per member for results of three words or more costs frame bytes for every member and still needs the cell for a `Shape`.

#### As built — where the code differs from the design

- **`give` positions decline.** A `give` argument needs the spawn site to consume the host's binding and the callee's unwind to release the given value; neither was proven, so `cpu_member_carry` admits no `give` position. The rule that a value borrowed by one member and given to another declines, in either order, holds trivially (the checker already rejects a use after a `give`), and a test pins it. Support for `give` is a separate card.
- **Bignum `Number` arguments decline.** Only a `Number` of up to 34 digits is carried (the 16-byte cell); a larger one has no borrowed form.
- **A borrowed argument must be a `let` earlier in the same block of the host, with an owned initialiser** (a string literal, an interpolated string, an array literal or a call), never reassigned before the group. A value borrowed from a caller's frame is released by the caller's drop entry before the host's, so a parameter of the host, or a local aliasing one, declines.
- **The wait is in three places, not one.** The design waited only in `Drop for CpuJoinHandle`. The host's drop entry frees its locals before that `Drop` runs, so the borrowed value could be freed under a running member. The host therefore also waits (`ynz_rt_join_handle_await_finish`) in its drop entry and in its unwind pad before any release, and `Drop` stays as the last choke point.
- **`block_in_place` only on a multi-thread runtime.** On a `current_thread` runtime, or off any runtime, the wait blocks the dropping thread directly (`wait_without_starving_the_runtime`); `block_in_place` would panic on `current_thread`.
- **Wide results as built.** `Shape errors` needs no new cell (see "A task hands its result back by value (Foundation B)"). A bare `Shape` and `Fixed<T, N> errors` with `T` one of `Int`, `Float` or `Bool` and a known `N > 0` use a cell; `CpuDropResult::NumberCell`, `ShapeCell` and `FixedErrorsCell` are the three variants, and `cpu_member_result` still chooses. The err arm of a plain `errors` member is unreachable from source, so tests drive the ok arm only.
- **The fused group keeps its one-scalar rule** (`single_carried_scalar_arg`); it shares the result hooks (`emit_cpu_member_spawn`, the join, the drop variants), so a `Shape` or `Fixed` `errors` return from a fused CPU member is admitted but untested.
- **The write floor** is replaced for a pair of CPU members only when both callees are in `read_only_callees`, which `cpu_supported_callees` builds from the `Reads` proof; I/O pairs keep the type floor.
- **#2712** was exposed by the first probe: two members of a deep recursion exited -1 with no output at depth 100000 (`-O0`) and 200000 (both levels) on Tokio's default 2 MiB blocking-pool stack, while the sequential build printed the answer. The DoE ruled to fix it here: the worker stack is derived from the main thread's `RLIMIT_STACK`, clamped to 2 to 256 MiB (`worker_stack_bytes_for`). Depths up to 200000 now match the sequential build at both levels; 400000 at `-O0` overflows in both modes and prints nothing (parked).

#### What stays sequential

- A member with a `lend`, `give` or read-write position, an expression argument, or an argument that is a nested `Array`, a `Map`, a shape, a `Maybe`, a union or a channel.
- A return of `Fixed<T, N>` without `errors` (its by-value return in a plain function is a base defect), `Maybe`, union, `dynamic`, `range`, `options`, `MapEntry`, `Sensitive`.
- A member with no argument. The shape is admissible by the same rules; it is not in the ask and has no test, so it stays declined.
- Each is the sequential lowering `--no-auto-parallel` gives. Decline reasons are silent, as every earlier decline was.

#### Failure and cancellation

A member that fails unwinds through the trampoline's pad, which frees what the worker owns (a `Number` cell, a given value its callee had not released). No result cell exists yet. The join re-raises as in "Panic Re-Raise", and in a scoped group it first waits for the other members to finish, as `std::thread::scope` does; their unclaimed results are then released once. This makes a sibling's own `RUNTIME ERROR` text, if it also fails, print before the host fails, where the detached form raced the process exit. A parent dropped while members run (its task aborted, runtime shutdown) waits for them in the same place before its frame and arguments are freed; the cost is that the dropping thread waits out the longest running member (under `block_in_place`, so other tasks on that worker keep running). A member that never started (the pool dropped it at shutdown) touched nothing, and the guard ends the wait. A task dropped by shutdown before it ran still leaks its `Number` cell and given values, as today (v0.3-M6 Future-Req #17); this change adds no new leak, because a borrow allocates nothing.

#### Foundation and proof

The foundation is the carrier: the context layout, the borrow-and-wait protocol and the wide cell, which every widened member stands on. Two questions cannot be predicted and are probed first in stage 2, before anything widens:

- **The stack**: widening puts larger values on a blocking-pool thread's stack (Tokio's default), the stack the worker stack-size crash parked on #2712 concerns. A member that returns the widest value and a deep-recursing member run before any widening is merged. If either crashes, work stops and goes to the Director of Engineering, whose ruling the card records.
- **The wait**: a loom model of "child finishes, child unwinds, closure dropped unrun, handle dropped on a worker, handle dropped off the runtime", checked for no lost wake-up and no hang, plus a driver test that aborts a host mid-member and shows the borrowed array outlives the member under ASan.

Exit test (High tier: data integrity, a wrong free, a wrong cell or a read after free corrupts a result):

- Table-driven, one named test per case (`v03_c2_typed_cpu_members.rs`): argument kinds `Float`, `String`, `Boolean`, `Array<Int>`, a two-argument and a three-argument mix; return kinds `Float`, `String`, `Boolean`, `Array<Int>`, `Shape`, `Shape errors` (both arms), `Fixed<T, N> errors` (both arms). Each asserts stdout equals `--no-auto-parallel` byte for byte and the group's wall time under 1.3x the slowest member.
- ASan with balanced alloc and free counts at `-O0` and `-O2` for every kind, for a member that fails, and for a sibling that fails while a borrowing member still reads (the wait holds the array).
- #553: a `Shape errors` member returns under ASan on the ok arm and the error arm.
- Each declined shape in "What stays sequential" is pinned by a test that its output equals `--no-auto-parallel` and no trampoline is emitted; a `lend` array and an unknown-ownership array decline.
- With `cpu_member_carry` narrowed back to one `Int` or `Number` argument, the new tests fail.
- A Rust twin of the typed-member benchmark in the benchmark lane (`typed_members` and `typed_members_hoisted` in `crates/ynz-driver/benches/opt_pipeline_calibration.rs`, twins in `crates/ynz-driver/benches/rust-equivalents/src/bin/`). The twin is the form careful Rust uses for this job: `std::thread::scope` borrowing `&[i64]` and `&str` into each worker, no clone, one member on the calling thread. Measured: Yinz does not come within 10% of that twin on either workload, for a reason that is not the carrier. The "within 10% of careful Rust" bar is not met and moves to the performance work (Chief, 2026-12-28); the numbers are in commit `2657c172d145`.

#### When it runs, and what it costs

- **Time**: admission adds O(arguments) per candidate call to the existing O(N) pass, inside `cpu_promotion_query` (a salsa query), so an unchanged module pays nothing.
- **Runtime**: a borrowed argument costs nothing at the spawn. A `Number` argument costs one 16-byte cell. A wide result costs one cell allocation. A scoped handle's drop adds one flag test on every path and a wait only when a child is still running. A group with no borrowed argument is byte-identical to today's.
- **`--kernel`**: no scheduler, so no members; unchanged. The flag inputs are unchanged, and no environment read is added.
- **Registry**: no entry added or changed; the `parallel_groups` hint reads the same admission and needs no change.

#### Auto-promotion checklist

- **A stricter or faster form the compiler can prove fits**: yes, the existing one. A call with typed arguments that the proof (independence plus the carrier's rules) admits now runs on its own core.
- **Surfaces**: codegen promotion and the `parallel_groups` hint, both reading the one admission. No explicit Yinz form exists, so the hint stays informational and no Tier 3 lint is added.
- **Teaching error when the proof fails**: none; a declined member runs sequentially, as every earlier decline did.
- **Overrides**: *force sequential*: `--no-auto-parallel` (global) and an explicit `wait` between the calls (per site). *Force a member the compiler declined*: not possible for a `lend` or read-write position (the caller must see the write, and a read-write borrow would race) and not offered for the others, which have no use case a rewrite does not already meet.

### One Host Decision — which functions pause or host a CPU group

**Status**: built for card #2738. `decide_cpu_hosts` is `crates/ynz-typeck/src/cpu_hosts.rs:169-214`, called by `cpu_promotion_query` (`crates/ynz-typeck/src/queries.rs:746-785`). Codegen reads it at `crates/ynz-codegen/src/queries.rs:108` and `:403`; emit-time probing (`spike_cpu_candidates`, `stmt_contains_cpu_group`, `stmt_block_has_direct_cpu_group`, `crates/ynz-codegen/src/emit.rs:16189-16305`) gates on `hosts`; the hint reads it at `crates/ynz-typeck/src/inlay_hint_passes.rs:2178`, `:2184`. The proof programs are the `v0_3_c1_host_decision_*` fixtures; tests are `cpu_hosts.rs` (unit), `crates/ynz-codegen/tests/cpu_host_agreement.rs` and `crates/ynz-driver/tests/v03_c1_one_host_decision.rs`.

#### The decision

One pure function, `decide_cpu_hosts`, is the only place that decides which functions host a CPU group and so pause. `cpu_promotion_query` calls it after `check_query` and publishes two sets: `hosts` (the functions that spawn their admitted group) and `pausing` (`base` plus the closure of `hosts` under "calls a host", where `base` is the local suspending set plus the imported suspending names, `build_effective_suspend_set`). A caller of a host is in `pausing` because codegen must lower it as a state machine: a plain function that calls a host's state machine runs the runtime's `block_on` from inside a worker, which aborts ("Cannot start a runtime from within a runtime"). Before this change `pausing` held the hosts only, so a function that called a host, or a host that called a host, printed the right value under `--no-auto-parallel` and aborted in the default build. Typeck's guards cannot read it: `check_query` is upstream of `cpu_promotion_query`, so making `check` read the answer is a salsa cycle. They stay on the suspends-only set, and the function runs the same guard predicate on the set a promoted host would produce, so a host that would fail one declines.

| Reader | Reads | Deleted |
|---|---|---|
| Codegen `frame_layouts_query` and `codegen_query` (`crates/ynz-codegen/src/queries.rs`) | `hosts` and `pausing` | `spike_host_subset` (`emit.rs`), the two unions of hosts into the base set, `promoted_refusals` (the post-hoc compile error, unreachable once the function covers every union slot) |
| Emit-time probes (`spike_cpu_candidates`, `emit.rs`) | `hosts` (a function not in it lowers sequentially) | the emit-time re-decision by `admitted_cpu_group` over `base ∪ hosts` |
| `parallel_group_hints` (`inlay_hint_passes.rs`) | `hosts` and `pausing` | the hint's own `spike_hosts` derivation |
| `compute_cpu_promotions` and its `collect_cpu_callees` | — | replaced by the function |
| `check_function`'s guards | the suspends-only set, unchanged | — |

`possibly_cpu_promoted` is not deleted: it decides no host. It is the first stage of the same pipeline (every candidate and every caller of one, before any probe) and `check` reads it for ownership facts that must hold for any function that may pause (`loop_hands_rows_over`, `element_owner_dies_with_the_call`, `fixed_instances_of`, `unsized_lengths_of_once_only_functions`). It is renamed `may_pause_after_promotion` (`crates/ynz-typeck/src/cpu_hosts.rs:80-115`) and defined in the same module as the function, from the same `cpu_promotion_candidates`; a test asserts `pausing ⊆ may_pause_after_promotion` for every proof program, because the probe only ever removes hosts.

#### Algorithm

```
hosts := { c in cpu_promotion_candidates(module) : admitted_cpu_group(c, base) is Some }   // each alone, as `spike_host_subset` did
loop:
    hosts := { h in hosts : admitted_cpu_group(h, base ∪ closure(hosts)) is Some }     // the view emit has
    closure := suspends_with_extra_seeds(hosts)                               // callers of a host pause too
    probed := (closure ∖ base) ∪ (hosts ∩ base) ∪ { f in base : f calls a function of closure ∖ base }
    for f in probed:
        pausing_for_f := closure ∪ (the callees of f's admitted group, if f is a host)
        if suspension_guards_fire_for_fn(f, pausing_for_f): remove every host reachable from f
until hosts did not change
pausing := base ∪ closure(hosts)                                     // callers of a host lower as state machines
```

Admission starts from each candidate alone against `base`. Seeding the first round with every candidate instead would let a candidate that is never admitted (a function whose spawn argument is an expression, say) make its callers' members pausing and decline their groups: `v0_3_m3d_spike_r_nested_groups.ynz`, where `entrypoint` spawns `work(5)` and `work(6)` and `work` is not admissible, must keep `entrypoint` as its host. When two admitted hosts conflict (an outer group whose members are themselves hosts), the round keeps the inner host and declines the outer one, which is the lowering emit gave before this change, without the dead reserve.

Each round removes at least one host or ends, so it runs at most one round per candidate plus one; every round reads only the previous round's `hosts`, so the result does not depend on iteration order. A decline is always the sequential lowering `--no-auto-parallel` gives.

Four differences from `compute_cpu_promotions` and codegen's own sets, each the producer of a bug reproduced on the spike or on main:

- **The probe covers an already-suspending caller of a host in full.** Today only `newly-SM` functions and hosts that are themselves `base` get the guards. A `base` function that calls a host gets a new pause at that call and was probed for the union slot only. Today an already-suspending `entrypoint` holding `let r = range(0, 3)` across `let h = host()` prints `6, 7, 8, …` without end in the default build and `0, 1, 2` with `--no-auto-parallel`; `print(host())` in one panics in the state-machine lowering ("compiler bug"). Both are guards (`UnsupportedCrossingLocalType`, `SubExprSuspendViolation`) that fire for a real `wait` there.
- **The probe's host set is the admitted set.** Today the closure is seeded by every candidate, so a candidate that codegen never hosts can decline a real host through its callers' guards. The seed is `hosts`, after admission.
- **Admission is checked against `base ∪ closure(hosts)`, the set emit sees.** Today `spike_host_subset` admits against `base` and the emit-time probe against `base ∪ hosts`, so a host whose later statement calls another host is counted as a host (48 bytes of handle and result reserve) and then run sequentially (parked entry #554). The function drops it, so the reserve is not allocated.
- **Callers of a host are published as pausing.** Codegen read `base ∪ hosts`, so a plain function that called a host (or a host that called a host) was lowered as an ordinary function and aborted in the default build with "Cannot start a runtime from within a runtime", on main as well as on the spike base. `pausing` is now `base ∪ closure(hosts)`, the set the guard probe already assumed.

**Fused groups are not hosts.** A mixed CPU+I/O group (`admitted_fused_group`) sits in a function that already pauses at the group's own I/O member, so the group adds no pause and no guard a `wait` there did not already pass; `admitted_fused_group` stays its only decider, classifying members against the published `pausing`. A candidate that owns only a fused group is dropped from `hosts` by the admission step above. `v03_c1_one_host_decision.rs` pins this with a fused group next to crossing locals: it stays fused and prints what `--no-auto-parallel` prints, and the unit test asserts it is not in `hosts`.

#### The guards a host must pass

`suspension_guards_fire_for_fn` is the one predicate; `check_function` reports the same checks as diagnostics. Each row lists what a promoted host or a call to one can trip:

| Guard | Trips when | Reachable from |
|---|---|---|
| Returns a `Shape` (or `Shape errors`) | the function returns one and is a host or pauses only because of a host (`returns_checked`, `crates/ynz-typeck/src/cpu_hosts.rs:316-320`); a function that already suspends is not checked, so it may return a shape ("A suspending function returning a shape by value") | the host; a caller that pauses only because of a host |
| Union slot (below) | a `let` or `return` binds a pausing call's result into a union | a caller of a host, new or already pausing; a host's own member bind |
| Pausing call in a sub-expression position | `print(host())`, `host() + 1` | a caller of a host, new or already pausing |
| Unsupported crossing type, shadowed crossing name | a `dynamic`, a stored `range`, or an unsized `Fixed … errors` local, or a re-declared name, live across the host's join or across a call to a host | the host; an already-pausing caller of a host |
| Parameter shadow | a host's nested `let` shares a parameter's name-keyed frame slot | the host |
| Stored range, expression iterator, map entry field with a `wait` in the loop body | `block_contains_wait` on the loop body | none: a join or a host call is not a `wait`, so these are unchanged by promotion |

`v03_c1_one_host_decision.rs` has one test per reachable row. Each asserts the host declines (no spike trampoline in the default build's IR) and the output equals `--no-auto-parallel`. Against the spike base, the range held across a host call, `print(host())`, `host() + 1` in an already-pausing caller and the host-calls-host program fail; the unit test `a_declining_program_publishes_no_host` fails with the guard probe removed.

#### Union slots and union returns

A pausing function binds its callee's result as the raw return word. Every union representation (a value-only union, a heap-variant union, an envelope union with a shape variant; `IMP-unions.md`) is wrapped at the one coercion point, `lower_expr`, which the state-machine `let` and `return` bypass, so a raw result bound into a union slot reads a wrong tag. Typeck records every wrapped value in `union_coercions`; `suspending_union_let_diagnostic` and `suspending_union_return_diagnostic` read it.

| Case | Program shape | Before this change (default build) | After |
|---|---|---|---|
| Union slot, caller becomes a pausing function only because of the host | `let u: Int or String = host()` | refusal "pauses and resumes before it gives its value" | the host declines; compiles; output equals `--no-auto-parallel` |
| Union slot, caller already pauses | `wait sleep(1)` then `let m: Mixed = host()` | same refusal | same |
| Union return, either caller state | `function pick() -> Mixed { return host() }` | refusal "can't be returned straight from this function" | same |
| A host's own group member bound into a union (`let a: Mixed = leaf(10)`) | inside the host | compiles, no spawn today | pinned by a test: stays declined, output unchanged |
| A real suspending callee (`wait`, `sleep`, I/O) into a union slot | `let m: Mixed = count()` with a pausing `count` | refusal in both modes | unchanged: wrong in both modes, so it stays a teaching error |

The refusals of the first three rows were a default-build-only compile error; with the function they are declines. `--no-auto-parallel` already compiled all three, so the same source now compiles and prints the same in both modes. The two `v03_m9_union_coerce` tests that pinned the refusal assert the decline and identical output instead.

#### When it runs, and what it costs

- **Time**: after type checking, inside the promotion probe, in `cpu_promotion_query`. It is a salsa query, so an unchanged module is not re-analysed. A module with no parallelizable CPU group has no candidate, the loop ends at once, and it pays nothing.
- **Cost**: each round is O(hosts · N · S²) for admission plus O(probed · stmts · crossings) for the guards, and at most one round per candidate plus one. The added work against `compute_cpu_promotions` is the guard probe of `base` callers of a host and the admission step. The removed work is three re-derivations (`spike_host_subset` in `frame_layouts_query` and in `codegen_query`, and the hint's own admission pass). Measured on the fixture with the most hosts (`v0_3_m3d_nested_group_with_suspending_callee.ynz`, release build, a fresh database per run, median of 40, so it includes `check_query` and the signatures): 305 µs on the spike base against 332 µs here. It is cheap enough to stay in debug builds.
- **Flags**: the function takes `no_auto_parallel` and `kernel_mode` as arguments and returns no hosts under either. `cpu_promotion_query` reads them from `no_auto_parallel_input` and `kernel_mode_input` (`crates/ynz-typeck/src/queries.rs:698-705`, the `BuildMode` salsa input, `crates/ynz-parser/src/db.rs:36-40`), so a build-mode switch in one database re-decides the hosts. This change adds no environment read.

#### Auto-promotion checklist

- **A stricter or faster form the compiler can prove fits**: yes, the existing one. A group of independent CPU calls runs on separate cores. This change adds no new form; it makes the proof complete, so a group whose host would fail a guard stays sequential instead of compiling wrongly or failing only in the default build.
- **Surfaces**: codegen promotion and the `parallel_groups` IDE hint, both existing and both now reading the same `hosts`. The hint has no typeable explicit form, so it is informational. No Tier 3 lint exists for this feature and none is added here.
- **Hover**: unchanged (`parallel_groups`, `registry/features.toml`).
- **Teaching error when the proof fails**: there is none and none is added: a host that fails a guard declines silently, as every earlier decline did. The union refusals are removed because the function turns them into declines. A decline reason in the hint or a lint (`prefer-…-when-…`, with the failing guard in its WHAT/WHAT INSTEAD/WHY) would be a new surface; it is not in this card's ask.
- **Overrides**:
  - *Force a decline*: `--no-auto-parallel` (global) and an explicit `wait` between two statements (per site) already say it. A per-function knob has no use case they do not cover and would be a second way to say it.
  - *Force a host the function declined*: not possible. A declined host would compile wrongly (the already-pausing-caller cases above) and the compiler cannot manufacture the missing frame home.
  - *`--kernel`*: no scheduler, so no host; the same flag input, not a new one.

### Same-Callee I/O Calls — one sub-frame slot per overlapping call

**Status**: built for card #2742 (plan #35, gap 3). Before it, `fetch(1); fetch(2)` lowered sequentially because the I/O partition, the frame layout and six child lookups keyed the sub-frame by callee name. The code is `crates/ynz-codegen/src/io_group_slots.rs` (the numbering, the layout walk), `FrameLayout::child_offset` (`crates/ynz-codegen/src/emit.rs:245-251`) and `LayoutOverlap` (`emit.rs:353-357`), and the `enclosing_fn` parameter of `partition_independent_groups` (`crates/ynz-typeck/src/independence.rs:128-134`). The proof programs are `crates/ynz-driver/tests/v03_c3_same_callee_io_overlap.rs` and the `same_callee_slot_case!` cases in `crates/ynz-codegen/tests/frame_layouts_query.rs`. Measured by running the compiled program (`wait sleep(200)` per call, debug-built `ynz`, `-O2` program, three runs each): at `7d78796c3b1e`, before this change, one call 203 ms and the pair 404 ms; at `bfc1a3d7cf51`, one call 204 ms and the pair 204 to 207 ms. The driver test `high_tier_two_same_callee_io_calls_take_about_one_calls_wall_time` asserts the pair under 1.3× one call (400 ms sleeps).

#### The decision

An I/O sub-frame slot is keyed by `(callee symbol, ordinal)`, where the ordinal is the member's position among the members of the SAME callee inside one `Parallel` group (0 for the first, 1 for the second). A call outside a group, and the first same-callee member of a group, use ordinal 0, which is today's one slot. A callee's slot count in a frame is the largest number of its members in any one group of that function. Groups run one after another, so they reuse the same slots; only calls that overlap pay for a second sub-frame. Alternatives weighed in the commit: a slot per call site (every sequential repeat grows the frame) and `(group, member)` as the CPU path keys (no reuse across groups).

| Producer | Today | After |
|---|---|---|
| `partition_independent_groups` (`crates/ynz-typeck/src/independence.rs:128`), read by codegen's `lower_sm_block_stmts` (`emit.rs:12326`) and the `parallel_groups` hint (`crates/ynz-typeck/src/inlay_hint_passes.rs:2118`) | flushes the pending group when a member's callee is already in it | no callee-name rule. The enclosing function's own name is passed in; a call of it is never a group member, see below |
| `build_frame_layouts_with_unions` (`crates/ynz-codegen/src/emit.rs:395`) | one `(callee, offset)` per unique callee in `direct_children` | `direct_children` repeats a callee once per slot (`repeat_callees_per_slot`, `emit.rs:443-459`), so `children` holds one `(callee, offset)` per slot and the frame size adds one child size per slot; `FrameLayout::child_offset(callee, ordinal)` returns the `ordinal`th entry of that callee |
| The six lookups that `find` a child by callee name: `emit_io_member_init`, the I/O member poll, the group post-read in `emit_independent_group_poll`, `embedded_drop_child`, the fused group's I/O bind, the sequential `emit_suspending_call_inline_poll` | name only | `(callee, ordinal)`; the pure-I/O group emitters take each member's ordinal from the one helper below; the fused group and the sequential call always use ordinal 0 (`LONE_CALL_SLOT_ORDINAL`, `emit.rs:254`) |
| `admitted_fused_group` rule 4 and the `partition_groups_classified` same-callee rule | distinct suspending callees | unchanged, see "What stays sequential" |

`state_machine.rs` holds no key: only its `child_frame_ptr(offset)` is read, and its layout comment (one sub-frame per callee) is corrected. The change there is the comment's table, nothing else.

**One producer of the numbering.** `same_callee_ordinals` (`crates/ynz-codegen/src/io_group_slots.rs:12-23`) is the only place that numbers members: the nth member of a callee inside one group gets ordinal n. `overlap_slot_demand` (`io_group_slots.rs:46-54`) calls `partition_independent_groups` and numbers every `Parallel` group of a function body and its nested blocks to find each callee's slot count, and `repeat_callees_per_slot` (`io_group_slots.rs:87-98`) turns the counts into the repeated callee list the layout reads. The pure-I/O group emitter numbers the group it lowers with the same helper (`emit_independent_group_poll`, `emit.rs:17607-17610`). A lookup that finds no slot is an `Err` (`emit.rs:11715`, `:16964`, `:17072`, `:17905`, `:18419`), so a layout that drifts from emit fails the build and not the run. The `same_callee_slot_case!` cases (`crates/ynz-codegen/tests/frame_layouts_query.rs:259-293`) assert each slot's offset and that no slot exists past the count. Under `--no-auto-parallel` and `--kernel` the layout is built with `LayoutOverlap::io_groups` false (`crates/ynz-codegen/src/queries.rs:281-285`) and reserves one slot per callee, as before.

#### What stays sequential

- **Any call of the enclosing function itself.** A recursive callee has no embedded slot; it has one heap-pointer slot (`recursion_slot`) freed after each call, and the frame layout reserves no child slot for it (`overlap_slot_demand`, `io_group_slots.rs:46-54`). A group member needs its own sub-frame slot, so `partition_independent_groups` (`crates/ynz-typeck/src/independence.rs:155-159`) makes a call of the enclosing function a `Singleton`: it flushes the pending group and joins none, whether it comes first, last or in the middle, and whatever the other members are. `partition_groups_classified` applies the same rule to its suspending members (`independence.rs:427-434`), so the CPU host and fused-group admission cannot group it either. `let a = down(n - 1); let b = other(n)` builds and prints what `--no-auto-parallel` prints; before this change it failed the build ("no child frame slot for `down` in `down`", card #4145, measured at 8bc7cd2 with `ynz run` at -O2 and -O0). Mutual cycles are already a compile error (`MutualSuspensionCycle`), so a callee that is a cycle but not the function itself does not occur. The cost is that a recursive call never overlaps with another call in the same body. Decline reason: one `recursion_slot` serves one in-flight recursive call and the layout has no second slot to give. Skipping a promotion is always correct. The proof programs are the `high_*` cases in `crates/ynz-driver/tests/v03_c4_self_call_in_group.rs` (self call beside an I/O call before, after and between, beside a CPU call, beside CPU and I/O calls, a plain call, two self calls, two self calls then an I/O call) and the `a_call_of_the_enclosing_function_*` cases in `independence.rs`.
- **A fused CPU+I/O group.** `admitted_fused_group` rule 4 (no two suspending members share a callee) and `partition_groups_classified` keep their rule. Their consumers (`decide_cpu_hosts`, `admitted_fused_group`) size a CPU reserve and a result block next to the I/O sub-frames, and lifting the rule there is a separate change with its own fixtures (`v0_3_m3g_matrix_*`). `fetch(1); fetch(2); crunch(3)` still overlaps the two fetches: the CPU call is a `Singleton` in the I/O partition. Decline reason: the fused group's reserve and result block are sized per member class by `decide_cpu_hosts`' admission, which this change does not touch. Parked, not built.
- **Everything the independence analysis already sequences**: a data dependency, a mutable-heap argument (the conservative write floor), an explicit `wait`, a non-direct call. Unchanged; the name rule was the only one of its checks that was about frame layout rather than safety.

#### Why the slot is per call and not shared

Two same-callee members that share a slot would write one callee's `resume_point`, locals, return slot and `number errors` staging slot twice, so the second member's arguments overwrite the first's in flight. That is the hazard the name rule guarded. A slot per overlapping member makes each member's state and result its own, which is what the post-read already assumes (each member reads its own `child_frame`). Cancellation follows: `register_drop_state` already takes one embedded member per group member, each at its own offset, so a dropped parent releases each sub-frame once.

#### When it runs, and what it costs

- **Time**: the layout walk calls `partition_independent_groups` once more per block per function (O(S²) per block, already paid by emit and the hint). Runs inside `frame_layouts_query`, a salsa query, so an unchanged module pays nothing.
- **Memory**: a group of k same-callee members adds `(k - 1) ×` that callee's frame size to the parent's one `ynz_alloc`. A function with no same-callee group has a byte-identical layout. No extra allocation per call: still one `ynz_alloc` and one free per task tree.
- **Runtime**: none beyond the overlap itself. Each resume re-polls every pending member, as it does for distinct callees.

#### Foundation and proof

The foundation is the frame layout: offsets the six lookups read. It is proven by the first run, the overlap test, not by a spike: the layout is predictable from the existing distinct-callee path, which already embeds N sub-frames and polls them in one group. Exit test (High tier: data integrity, a wrong slot corrupts a result):

- `fetch(1); fetch(2)` against a delayed I/O stub takes under 1.3× one call's wall time.
- Two same-callee calls with different arguments return their own results, for each return class the group path carries (Int, String, Number, an `errors` result), and stdout equals `--no-auto-parallel` byte for byte.
- ASan, with balanced alloc/free counts, at `-O0` and `-O2` (the nested-groups program, which also pins that a group formed).
- With the same-callee rule restored in the partition, the overlap test and every pair case fail.
- The unit case `two_calls_of_one_callee_are_sequenced` became `two_independent_calls_of_one_callee_run_in_one_group`; `v0_3_m3b_p4_*_sequentializes` pin the heap-argument floor and did not change.

#### Auto-promotion checklist

- **A stricter or faster form the compiler can prove fits**: yes, the existing one. Independent I/O calls run overlapped. The proof (the independence analysis) is unchanged; this change removes a layout limit, not a safety check, so the same program that was proven independent now gets the form.
- **Surfaces**: codegen promotion and the `parallel_groups` IDE hint (`registry/features.toml`), both reading `partition_independent_groups`, so the hint now marks a same-callee pair with no change to the hint code. The form has no typeable explicit Yinz syntax (the overlap is not a keyword), so the hint is informational, as for distinct callees.
- **Lint rule name**: none. No Tier 3 lint exists for I/O overlap and none is added: there is no explicit form for a lint to suggest, and a lint with no promotion is banned.
- **IDE hint and hover**: unchanged, `parallel_groups`. Inline text and hover are the distinct-callee text.
- **Teaching error when the proof fails**: none. A group that fails a rule stays sequential silently, as every earlier decline did; the same-callee decline that was silent is gone for I/O. A decline reason would be a new surface and is not in this card's ask.
- **Overrides**:
  - *Force sequential*: `--no-auto-parallel` (global) and an explicit `wait` between the calls (per site) already say it; a per-call knob would be a second way to say it.
  - *Force overlap the compiler declined*: not possible for a data dependency or a mutable-heap argument (it would race), and for two calls of the enclosing function it has no use case that justifies a second heap slot.
  - *`--kernel`*: no scheduler and no I/O overlap, so it is unaffected; this adds no environment read.

---

## Mixed CPU+I/O Overlap — Poll-Path Fusion

### What This Is

The I/O-overlap pass overlaps independent I/O (suspending) calls; the CPU-parallelization pass
overlaps independent pure-CPU calls. Poll-path fusion lets the two mix: a function containing
BOTH one CPU-heavy call and one suspending call runs them concurrently when nothing depends on
the other's result, as Model A requires ("independent operations run concurrently — this is the
default and the maximal-performance choice," see "Suspension vs. Ordering" above). Model A has
no member-count or work-class cap, and the typeck partition machinery
(`partition_groups_classified` / `MemberClass::{Suspending, Cpu}`) describes both classes
sharing one continuation.

A single top-level group can mix CPU members (spawned onto the blocking
pool, joined via `ynz_rt_join_poll`) and I/O members (inline-polled via an embedded child
sub-frame) under ONE shared continuation. Every resume of that continuation re-drives every live
CPU handle AND every pending I/O sub-frame in one pass — never a blocking join anywhere (no
`block_on` bridge; see
[`docs/internal/implementation/IMP-no-function-coloring.md`](IMP-no-function-coloring.md)).

```ynz
function analyzeGame(game: Game) -> Stats {
    let hits    = crunchStat(game.hits)     // CPU-heavy — spawned onto a separate core
    let history = fetchHistory(game.id)     // suspending — inline-polled on the event loop
    return combineStats(hits, history)
}
```

`hits` and `history` share no data dependency, so they overlap: `crunchStat` runs on a separate
core while `fetchHistory` waits on I/O, and `analyzeGame` resumes once both are ready — elapsed
time is `max(cost)`, not `sum(cost)`. The user writes nothing special for the overlap.

### Admission Rules (what gets fused — ALL must hold)

A top-level group is admitted for fusion (`admitted_fused_group`, `crates/ynz-typeck/src/cpu_admission.rs:369-502`) when:

1. **A maximal adjacent run, at the TOP LEVEL of the function body only** — a nested (inside an
   `if`/`while`/`for`/`match`) mixed group declines; see Decline Rules below.
2. **Every member is a direct call taking exactly one `IntLit`/`Ident` argument**, and a CPU
   member's argument is one the spawn context carries: an `Int` literal or an `Int`/`Number`
   local (`single_carried_scalar_arg` and `arg_carried_by_spawn_ctx`, `crates/ynz-typeck/src/cpu_admission.rs:278-287`, `:342-344`). Applying the single-argument restriction
   to the I/O members too sidesteps re-deriving the full
   write-effect/alias soundness floor `crate::independence` provides for the general case: a
   scalar-only argument set has no possible aliased-write hazard between members, so independence
   holds by construction regardless of what each callee does internally.
3. **The run contains AT LEAST ONE `Cpu` member and AT LEAST ONE `Suspending` member** — a
   single-class run is not "fused"; it is handled entirely by the existing, separately-tested
   pure-CPU or pure-I/O path, unchanged.
4. **No two `Suspending` members share the same callee name** — the
   same-callee rule stays in a fused group (see "Same-Callee I/O Calls", "What stays sequential"); `Cpu` members are
   unaffected ("Same-Callee CPU Calls" above).
5. **No member's argument references an earlier member's bind name** — the same independence
   check `admitted_cpu_group` already applies to CPU members.
6. **No pre-group or post-group statement suspends, and no post-group statement assigns a
   member's bind name** — mirrors the pure-CPU path's existing post-group gates. In practice this
   means a fused-admitted function contains NO suspending call anywhere outside the fused range
   (the pre-/post-group scan is deep, not just top-level), so a fused-admitted function's own
   nested blocks are always suspension-free.
7. **The host takes no parameters** — a conservative bar for this first fused-group codegen
   consumer (the fused group's CPU handle/result reserve and its embedded I/O sub-frames both
   depend on the same `own_base` byte computation a parameter would push past). Narrowing this to
   mirror the pure-CPU path's more precise `param_read_after_join` gate is legitimate follow-on
   work, not a correctness requirement.

Sequential fallback is always correct: a function that fails any rule above lowers exactly as it
did without fusion (unchanged pure-CPU or pure-I/O path, or fully sequential).

### Decline Rules (what stays sequential)

- **A NESTED mixed group** (inside `if`/`while`/`for`/`match`) — the existing pure-CPU nested
  machinery's frame-slot reasoning does not yet extend to a nested fused group.
- **A parameter-bearing host** — rule 7 above.
- **Two members of the same suspending callee** — rule 4 above, only inside a fused group (a pure-I/O group overlaps them).
- **A loop-body group, or a function with a second (multi-group ≥2) parallelizable run** — the
  same decline shapes as the pure-CPU path, unchanged; a mixed group is not a new escape hatch for either.
- **A return the `YnzCpuResult` ABI cannot carry** — never admitted as a CPU member of a fused group,
  the same `cpu_result_abi_supports` gate as the pure-CPU path (`independence.rs:340-349`). `number errors`
  is admitted: its ok word is the counted 16-byte decimal cell the callee's `return` made, and the join
  frees it. `Shape errors`, a bare `Shape` and `Fixed<T, N> errors` pass the same gate and so are admitted
  here too, untested in a fused group (see "CPU Member Carrier").
- **A non-scalar argument** (anything other than a bare `IntLit`/`Ident`), or a CPU member's argument that is a `Float`, `String` or `Boolean` or an expression — rule 2 above. The whole group declines and the function runs sequentially.

Multi-group ≥2 and loop-body groups are the pure-CPU declines this section already cross-references above; nested fused groups, the parameter-bearing bar and the same-callee rule are fused-specific. Fusion only ADDS a fused path; a declined shape lowers as it did without fusion, and a same-callee I/O pair there still overlaps in its own pure-I/O group.

---

## Loop Preemption Budget — an inline tick on one per-worker count

The scheduler model (what yields, which loops qualify, admission) stays in [`IMP-no-function-coloring.md`](IMP-no-function-coloring.md) "Scheduler Preemption Model"; this section owns the budget mechanism.

### The decision

The budget is a per-worker signed 64-bit counter that compiled code decrements inline. No back edge calls the runtime unless the budget has expired and the loop is about to yield.

- **Plain (non-yielding) loop**: `load; sub 1; store` on the counter at the loop header, before the loop condition (see "Where the tick sits"). No branch, no call. A plain loop cannot yield (no frame, no Pending); its only job is to spend budget that the next yielding back edge on the same worker collects.
- **Yielding (state-machine) loop**: the same decrement at the loop header; the back edge then loads the counter and branches `br (counter <= 0), preempt_expired, header`. `preempt_expired` calls `ynz_rt_preempt_wake(waker_ctx)`, stores the interval back into the counter, and falls into the existing `sm_backedge_yield` block (store resume point, return Pending). The yield mechanism, the qualifying-loop predicate and the admission verdict do not change.
- **Function-local copy**: every function that ticks keeps its own copy of the count in an `alloca` that nothing escapes, so LLVM holds it in a register. The loop ticks the copy. The thread-local stays the one source of truth wherever another function or the runtime can look (see "The function-local copy").
- **The counter**: `@ynz_preempt_budget`, an `i64` thread-local, `weak` linkage, initial value `PREEMPT_YIELD_INTERVAL` = `1 << 20`. Each source file compiles to its own object, so every module defines it and the linker merges the copies. The interval constant moves from the runtime into codegen (one home).
- **The runtime**: `ynz_rt_check_preempt` and its thread-local countdown are removed. `ynz_rt_preempt_wake(waker_ctx)` keeps only the off-thread wake (blocking-pool `wake`, the tokio#5115 reason in the current code) and returns nothing. The decision to yield is now made in IR, from the counter alone.
- **What a plain loop did before this change, and does now**: nothing that lets a sibling run. The call-based check (`emit_loop_preempt` passing a null waker to `ynz_rt_check_preempt`, discarding the result) took the null-waker branch: it set the countdown to 0 and returned true. It scheduled no wake and set no flag other than that latched 0, so no task was requeued by a plain loop. The latched 0 is what the inline counter keeps: a plain tick past expiry leaves the counter at or below 0, and the next yielding back edge on the worker yields. Plain loops lose nothing, and a plain loop alone still cannot yield (the residual in `IMP-no-function-coloring.md`).

Why inline and not a call: a call into the runtime costs about 1.0 ns per iteration (spike #4206: `cpu_loop` 42.2 ms shipped against 22.3 ms with the call removed, `shape_alloc` 17.5 against 8.9, `typed_members_hoisted` 165 against 108), and being opaque it blocks unrolling and closed-form folding. A load/sub/store on a global the optimizer can see does not, provided the loop reads no memory through a pointer LLVM cannot tell apart from that global; the function-local copy removes that proviso.

### Where the tick sits

The tick is the first thing in the loop header, before the loop condition, and the back edge of a yielding loop only loads the counter and compares. It does not sit on the back edge.

- **Why not the back edge**: a loop body has exits that read memory (the overflow, bounds and divide panics are calls to a runtime function, and a `return` or error leaves the loop). With the store at the bottom of the turn, those exits can be reached before this turn's store, so LLVM cannot prove the store runs on every path out. It promotes the load to a register and keeps the store in the loop (shipped `cpu_loop` IR at -O2: a `store ... @ynz_preempt_budget` per unrolled turn beside `ynz_panic_overflow`). The store cost soa_physics 21.6 to 15.6 ms (#4214); typed_members gains nothing from removing it (see Cost).
- **Why the header**: the header runs on every path, so the tick dominates every exit of the loop. Kept in a register, the count is written once on each exit edge: the normal exit, each panic exit (before the panic call) and the yield exit (before `ynz_rt_preempt_wake`). A panic or early `return` therefore still leaves the exact count in memory.
- **Why not the body top after the condition** (tested): for a plain loop it is promoted too, but with the yielding back edge's load-compare-exit shape the store stays in the loop. The header position is promoted for both shapes.
- **The header is not enough on its own** (traced on the real `-O2` IR of `typed_members`): `@ynz_preempt_budget` has `weak` linkage, so LLVM must assume any load or store through an unknown pointer in the loop (an array element, a string header) may alias it, and it keeps the store in the loop. `cpu_loop` has no such access, which is why the #4214 experiment with the tick at the top removed its store and the other two kept theirs. The same hand-written loop with `internal` linkage promotes. Changing the linkage is rejected: one counter per object file breaks "one count per worker". The function-local copy below removes the aliasing instead.
- **Callsite toggle**: `YNZ_PREEMPT_CALLSITE_CHECKS` ticks before a user call, not in a loop; it ticks the same function-local copy.

### The function-local copy

A function that ticks (every function holding a loop, plus any function the callsite toggle ticks in) keeps `%preempt_budget_local`, an `alloca i64` at the top of its entry block, ahead of any `stacksave`. Its address is never stored, passed or returned, so LLVM cannot see it aliased by anything and promotes it to a register. Every tick, every back-edge compare and the interval reset inside the function use the copy and never touch the thread-local.

The invariant: **at every point where code outside this function can look at the count, the thread-local holds the function's current value, and after control returns the function re-reads it.** The points:

| Point | Action |
|---|---|
| Function entry (every resume function too: a resumed task starts a fresh activation) | load the thread-local into the copy, before the state dispatch |
| Before every call or invoke other than an LLVM intrinsic: user functions, runtime functions, `ynz_rt_preempt_wake`, the panic and overflow calls, indirect calls | store the copy to the thread-local |
| After every such call returns, and at the start of an invoke's unwind pad | load the thread-local into the copy |
| Before every `ret` (a yield returns Pending through `ret`, so the reset interval is what the scheduler sees) and every `resume` | store the copy to the thread-local |

Why each is needed: a callee's loops spend the same count, so the write-back before the call and the reload after it are what let the caller's next yielding back edge collect the callee's ticks (the "many short loops" case of the fairness bound). No runtime call is proven to leave other compiled code off this worker, so the rule covers every call; a panic that unwinds to the task boundary leaves the count to whoever runs next, and it reads the thread-local. The `sm_backedge_preempt_expired` block stores the interval into the copy after `ynz_rt_preempt_wake`; the `ret` that follows publishes it.

The pass touches exactly the functions that load or store `@ynz_preempt_budget`: every function holding a loop (state-machine resume functions included) and every function the callsite toggle ticks in. A function that never references the thread-local is not modified, and a use of the global that is neither a load nor a store of the count (an address taken, passed or stored) is an error naming the function. `high_function_that_never_references_the_budget_is_left_untouched` checks the first.

Where it is built: codegen keeps emitting ticks against `@ynz_preempt_budget` as before. One pass after emission and before the module is verified (a new file, one concern) finds each function that references the global, adds the copy, rewrites those uses to it, and inserts the entry load and the stores and loads in the table, so the 188 `build_call` sites need no edit and a new call site gets the protocol without anyone remembering it. An invoke's normal destination must have the invoke as its only predecessor (codegen builds a fresh `_returned` block for each); the pass returns an error naming the function and block if it does not.

Cost: compile time is one linear walk over the module's instructions, no new analysis; a function with no loop is skipped. At run time a loop that calls a function pays one store before and one load after each call (the thread-local load, a `mov` off `%fs`) on top of the call, against the load, sub and store per turn it paid before. A loop with no call pays none per turn.

- **A yielding loop whose body suspends** flushes before each suspending call and reloads after, as for any call.

### One count per worker, not per loop

The counter is shared by every loop that runs on the worker thread. A per-loop counter that resets on loop entry (the spike's register countdown) is rejected: a task made of many short inner loops would never reach the interval in any one loop and would never yield. With one count, every inner-loop iteration spends the same budget, and the first yielding back edge after expiry yields.

### Fairness bound

- Let `B` = `1 << 20`. Each loop-header execution on a worker, plain or yielding (every turn, plus the one failing condition test that ends a loop run), spends 1 from that worker's counter.
- A yielding back edge yields when the counter it loads there is `<= 0` (every tick of that turn, the header's and any inner loop's or callee's, already spent), then resets to `B`. So between two yields on one worker at most `B` header executions run, plus the plain-loop iterations spent between the expiry and the next yielding back edge.
- A single long yielding loop yields every `B` iterations.
- A task of many short inner loops yields at the first yielding back edge after expiry. If the inner loops are plain loops in a callee, they spend budget and the caller's next yielding back edge collects it, so the caller yields after at most one outer iteration past expiry.
- The function-local copy changes no count: a tick spends 1 from the value the copy holds, and the table in "The function-local copy" keeps that value equal to the thread-local at every call, return and yield. A callee's ticks reach the caller through the write-back before the call and the reload after it.
- A task with no yielding back edge cannot yield. This is the named residual in `IMP-no-function-coloring.md` and does not change.

### Determinism

Whether a back edge yields is a pure function of how many loop-header executions ran on that worker since its last yield. There is no clock. Moving the tick from the back edge to the header adds one tick per loop run (the failing condition test), so yield positions shift by that count against the build before this change; the shifted sequence is still a fixed function of the ticks, so a run is repeatable, and a program whose output does not depend on how tasks interleave prints what it printed before. A plain tick past expiry still leaves the counter at or below 0, so the next yielding back edge on the worker yields. The function-local copy adds no tick and moves none: the sequence of counts a call, a return or a yield sees is the one without the copy. Output of a program matches the build before this change at `-O0` and `-O2`.

### Foundation and proof

The new thing everything stands on is a thread-local global written by generated code in several objects. Proven on the target before design (run, not reading): two LLVM modules each defining `@budget = weak thread_local global i64 1048576`, linked with `clang-18 -no-pie` (the driver's link line), give one symbol; a spawned pthread starts from `1048576` and its own decrements do not show on the main thread, and the main thread sees both modules' decrements. The cost claim is proven by the first measurement of the build: `cpu_loop`, `shape_alloc` and `typed_members_hoisted` measured the way spike #4206 measured them (post-pipeline IR, `taskset -c 0`, one process at a time, medians), against the spike's no-preempt and register-countdown figures.

The tick position is proven by an `opt-18 -passes='default<O2>'` run of a hand-written loop (a `while` with a checked add that calls a noreturn panic, one counter tick, the yielding shape adding a back-edge load-compare to an exit that calls an opaque wake): with the tick at the back edge the loop keeps a `store` to the counter; with it at the header the loop has no store and the stores sit on the exit edges (before the panic call and before the wake call); with it at the body top the plain loop has none but the yielding shape keeps its store. That header-only proof is not enough: with a load through an unknown pointer added to the loop, the store stays (`weak` linkage), and with `internal` linkage it goes. Proven for the function-local copy the same way (`opt-18 default<O2>`, hand-written loop with an unknown-pointer load, a checked add that calls a noreturn panic, and a back-edge compare that exits through a call to an opaque wake): the loop has no store, and the stores sit before the panic call, before the wake call and at the returns. The real `-O2` IR of the build is the gate: `cpu_loop` and `typed_members` must show no per-turn store of the budget, and a loop with no call must keep none. `soa_physics`'s inner loop is proved after #4244 lands (its alloca and `stacksave` block promotion by themselves), or on an equivalent `for` over an array, and the proof says which.

### Tests

High tier (scheduling, yield correctness), in `crates/ynz-driver/tests/v03_m7_backedge_preemption.rs`, each run with `YNZ_WORKER_THREADS=1`:

- `sm_hot_loop_yields_worker_to_sibling_task`: one long yielding loop and a sibling both progress.
- `sm_nested_short_loops_yield_worker_to_sibling_task`: 900000 outer iterations of a 200-iteration inner loop, each below the interval on its own.
- `sm_loop_calling_plain_loop_yields_worker_to_sibling_task`: a yielding outer loop whose body calls a plain function holding a loop.
- Six `high_budget_tick_keeps_*_output_at_o0/o2` cases: stdout equals what the build before this change printed, at `YNZ_NO_OPTIMIZE=1` and at the default pipeline.
- `high_budget_survives_loop_exits` (new): a plain callee loop leaves by an early `return` after 600000 turns, and a yielding outer loop calls it until the interval is spent; the sibling task still progresses, so the budget spent on that exit path was not lost.
- `high_budget_flush_before_call_reaches_a_loop_free_callee` (new): a yielding outer loop of 60M turns calls `toString` (a runtime helper with no loop), and a sibling task must progress. Without the store before the call the callee-free loop reloads a stale thread-local each turn, the count never expires and the sibling starves. `sm_loop_calling_plain_loop_yields_worker_to_sibling_task` covers the other direction: the callee's ticks reach the caller through the reload after the call.
- With the expiry branch replaced by an unconditional branch to the header, nine of the ten #4212 tests fail (the tenth, `non_sm_hot_loop_relies_on_blocking_pool_routing_not_preemption`, covers the plain-loop residual and does not depend on the yield).

High tier, in `crates/ynz-driver/tests/` (built with `--emit-ir`, the post-pipeline IR): `high_plain_loop_has_no_per_turn_budget_store_and_publishes_before_panic_at_o2` (new). A hot plain loop with a checked add and an array read has no `store` to `@ynz_preempt_budget` in its loop blocks, and its panic exit stores the counter before the `ynz_panic_overflow` call. It guards the bug where the per-turn store comes back (the 6 to 10 ms loss on `soa_physics` and `typed_members`, which the unknown-pointer read caused) or a panic exit drops the spent budget. With the tick moved back to the back edge, or the pass removed, it fails.

Medium tier, in `crates/ynz-codegen/tests/golden.rs`: a plain back edge spends the budget with no runtime call, and the one call a yielding back edge makes sits in `sm_backedge_preempt_expired`. This replaced the assertion that the IR contains `ynz_rt_check_preempt`; the nightly per-call-cost test of that function is deleted with it, and these two cases guard the same bug (a runtime call back at every back edge).

Fixtures that must stay hogs hold work LLVM cannot fold: with no opaque call in a plain loop, `while (x < N) { x = x + 1 }` folds to a constant at the default pipeline and stops being a hog, so the plain-loop and single-loop fixtures accumulate `x % 7`, or run 400M iterations, to stay far above the 50 ms spawn gap.

### When it runs, and what it costs

- **Time**: codegen emits the tick at the existing `emit_loop_preempt` sites moved to the top of each loop header, and in `emit_sm_loop_back_edge` (which now only loads and compares); the localizing pass is one linear walk over the module's instructions. No new analysis, no new query; a function with no tick is skipped.
- **Cost**: a plain loop pays one decrement per header execution, which LLVM keeps in a register and stores once per exit edge (the loop has no per-turn store, as on the shipped build); a yielding loop pays the decrement and one predictable compare-and-branch. Measured against main with #4244 and #4247 in, interleaved on one core (CPU ms, median): `soa_physics` 16 to 13 (-19%), `cpu_loop` 27 to 26 (-4%), `string_cycle` (a call in the loop body) 69 to 67 (-3%), `typed_members` 119 to 127 (+7%) until #4292. That loss was LLVM loop peeling, not the budget: with the store gone LLVM peels the first turn to hoist the loop-invariant string count load (it cannot prove the load safe to run early, because it sits behind the overflow-panic exits), and the peeled loop gets a second induction variable. The mid-end pipeline therefore runs with loop peeling off (`-unroll-peel-max-count=0`, set once per process before `run_passes`). Measured interleaved on one core after #4292 (CPU ms, median of 41 runs): `typed_members` 131 against 133 on the build before #4246 and 143 on main with #4246, so it is no slower than before the budget change; the other seven #4214 benchmarks emit the same IR as before and time the same. A loop that calls a function must be no slower than the build before this change (measured on one Rust-equivalents benchmark with a call in the loop body, interleaved against main). If the real IR still keeps a per-turn store in a loop with no call, the design returns to review before more code.
- **`YNZ_PREEMPT_CALLSITE_CHECKS`**: the call-site toggle emits the same tick, so it is now cheap, but the deferral `preempt-callsite-checks` stands until someone re-measures the fib microbenchmark with the tick.
- **`--kernel`**: unchanged; the current call already needs the runtime and the tick needs only target thread-local support.

### Auto-promotion checklist

- **A stricter or faster form the compiler can prove fits**: no. The tick is the only emission, it is always correct, and nothing is chosen per program, so there is nothing to promote.
- **Surfaces**: none. No codegen choice, no IDE hint, no lint: no form is picked on the user's behalf.
- **Overrides**: none. *Force a call-based check* and *force no check* have no use case: the first is slower for the same behavior, the second removes fairness. The existing `YNZ_PREEMPT_CALLSITE_CHECKS` toggle is a compile-time measurement switch, not a user surface.

---

## Channel Close — End-of-Stream Semantics (the ownership half lives in [`IMP-ownership.md`](IMP-ownership.md) "Transfer — Who Else Holds This Value")

**Status**: built (`git log --grep=m8-p1` / `git log --grep=m8-p2` for the design rounds; `crates/ynz-runtime/src/channel.rs` `ynz_channel_close` / `refuse_closed`, typeck's `close` arm and `Maybe<T>` receive, codegen's `conduit_recv_env` envelope; fixture class `crates/ynz-driver/tests/v03_m8_channel_close.rs`). Two facts to know before the subsections: the runtime's pointer-identity release protocol on the spawn-argument drop ladder is the substrate ("Two mechanisms, one rule" below states how it and typeck's consume divide the ownership question, and why the closed-send free lives in the runtime); and the authoritative statement of *who else holds this value* (provenance, binding events, alias classes, the sink list, whole-chain reporting, `dynamic Contract` coverage) lives in [`IMP-ownership.md`](IMP-ownership.md) "Transfer — Who Else Holds This Value". The subsections below keep the channel-specific facts (which element kinds transfer, the runtime release protocol, the closed-path free) and cite that section for the rule.

### The decision in one paragraph

`Channel<T>` gains one non-suspending action, **`.close()`**: "no more values will be sent." After `close()`, every `send()` — from any task — returns the typed channel-closed error (the channel-closed arm of the `send() -> Nothing errors` surface, which `close()` makes reachable), and `receive()` keeps delivering whatever is still buffered, then returns `none` once the buffer is empty. A second `close()` is a safe no-op. Two type-level changes ride with it. **`receive()` on a bare channel changes type from `T` to `Maybe<T>`**, so the end of the stream is a normal value the consumer checks — never a hang, and never an error, because running out is not failing. **`send()` gives its payload**: for an owned-heap element type (`Array<T>`, `Map<K, V>`) the sent binding is consumed at the send, which is what makes freeing a refused payload on the closed path sound and closes a pre-existing cross-task aliasing hole — and, so that the consume reaches the value's real owner, **a parameter that is sent must be declared `give` on its function, and only a named binding (or a fresh `.copy()`/literal) may be sent**. Auto-close when the last producer goes away is NOT part of this design — it is a named deferral below, with the missing substrates that gate it.

### Why closure is structurally unreachable today (the mechanism the design changes)

`YnzChannel` (`crates/ynz-runtime/src/channel.rs`) is one `Arc`-shared object that owns BOTH endpoints of one Tokio bounded mpsc channel: `sender: Mutex<mpsc::Sender<i64>>` and `receiver: Mutex<mpsc::Receiver<i64>>`. Tokio's two closure signals are "every `Sender` dropped AND buffer drained" (`poll_recv → Ready(None)`) and "the `Receiver` dropped" (`try_send → Closed`). Because the object holds one of each for its whole life, and the object only dies when the LAST `Arc` reference is released, neither signal can fire while any holder can still call anything. The substrate tests reach closure only by `std::mem::replace`-ing an endpoint under `#[cfg(test)]`.

Two further facts bound what any fix can be:

- **Holders have no role.** Every holder — the spawning function and each `background` task it passed the channel to — holds the SAME `Arc<YnzChannel>` (`ynz_channel_share` per spawn argument the spawner reads again, none for one it gives; `ynz_channel_free` from the drop ladder at task retirement). The strong count counts holders, not producers vs. consumers. The language surface has no role either: a `Channel<T>` binding is both ends.
- **The spawner's own reference is released at its scope exit, with no role.** The scope-exit release pass releases every heap local, a channel binding included (`ynz_channel_free` through `Cg::emit_release_edge`, `crates/ynz-codegen/src/emit.rs:32161-32167` and `:30642-30646`; [`IMP-ownership.md`](IMP-ownership.md) "Scope-exit release on the plain path"); the drop ladder frees each spawned task's reference. The count still counts holders, not producers, so "all references except the consumer's are gone" is not an event a consumer can observe: a release says a holder left, never which end it was.

### Mechanism: explicit `.close()`

The sender endpoint becomes `Mutex<Option<mpsc::Sender<i64>>>`; `close()` is `.take()` plus a wake of every recorded receive-waiter. The handle path already does exactly this: `HandleStateFnFuture.outbox_tx: Option<mpsc::Sender<..>>` is `.take()`n after completion delivery so a post-completion `h.receive()` observes Closed "instead of hanging" (`handle.rs`). Runtime: one field shape change + one new C-ABI entry. Typeck: one new non-suspending conduit method. Codegen: a thin call, and the two closed arms go live.

Decided: auto-close on last-producer drop is deferred (four fields below); it needs per-holder role classification and a producer-vs-holder refcount split, neither of which exists (the scope-exit release pass releases the spawner's reference, but it cannot tell a producer's release from a consumer's). Explicit `.close()` is built and auto-close can be added on top.

### Name: `.close()`

The name is checked against [`vocabulary.md`](../../../.claude/rules/vocabulary.md), [`dot-postfix.md`](../../../.claude/rules/dot-postfix.md), and Golden Rule 5:

- **`.close()`.** Someone who has never programmed reads `wire.close()` as "close the wire, nothing more is coming" with no lookup. It takes parens because it is an ACTION (dot-postfix rule), and it is not banned jargon. The runtime, codegen and every existing error string already call this state **closed** (`CHANNEL_CLOSED`, "The channel is closed - the receiving side is gone…"), so the action and the error text use the same word. A future `file.close()` will mean the same thing.

### The contract (what the tests lock)

1. **`ch.close()`** — takes no arguments, returns `Nothing`, **never suspends**, never fails. It is a plain action with no `errors` on it: closing a channel cannot fail, and there is nothing for a caller to handle.
2. **Send after close** → the typed channel-closed error, at runtime, on the existing `send() -> Nothing errors` surface — from any task, including one whose `send()` happens to race the `close()`. **The order is decided by ONE critical section, and it is the sender-lock section, not the `try_send`.** `channel_send_poll_guarded`'s first attempt takes the sender lock, clones the shared `Sender`, and releases the lock BEFORE calling `try_send` (`crates/ynz-runtime/src/channel.rs:661-673`). The `None`-check and the clone are that one critical section: a `send()` that reaches it after `close()` took the `Option` sees `None` and is refused; a `send()` that reached it first holds a transient clone, and a `close()` that runs between its unlock and its `try_send` does NOT stop it — the clone keeps the endpoint alive and the value lands. That is linearizable as send-before-close (the send's linearization point is the clone under the lock), so the contract holds. The channel-close fixture and the loom model encode exactly this: **a send already holding a clone is a pre-close send.** A test asserting "any `try_send` that executes after `close()` returns must be refused" is asking for an ordering the implementation does not provide and does not need to. **No compile-time diagnostic** — see "Send-after-close is a runtime error" below.
3. **Receive after close** → drains the buffer first (every value sent before `close()` is delivered, in order), then returns `none`. Never a hang, never a panic, never an abort — the `ChanRecv` closed arm that currently aborts via `ynz_unhandled_error` ("structurally unreachable") becomes a normal `none` return through the same `Maybe<T>` construction every other `maybe` value uses.
4. **In-flight sends issued BEFORE close complete normally.** A producer suspended on a full channel holds its own cloned `Sender` inside its boxed endpoint future; `close()` only takes the object's shared endpoint. That suspended value still lands once the consumer drains a slot — "close" means no NEW sends, not "discard what was already on its way." When the consumer drains, the future resolves, its clone drops, and the channel then reports closed. (A cancelled producer's clone is dropped by `purge_pending_sends`, so a dead suspended send cannot hold the channel open.)
5. **Idempotent.** A second, third, Nth `close()` is a safe no-op: `Option::take()` on `None` does nothing; no error, no panic, no log line. This is a contract, not an implementation accident — a test locks it.
6. **Close wakes every recorded receive-waiter.** A task parked on `receive()` when `close()` runs must re-poll and observe either a remaining buffered value or `none` — never stay parked. `close()` therefore drains `recv_waiters` exactly the way a successful send does. This also settles the "closure observed by one receiver is not propagated to co-waiters" facet `channel.rs` left for this design pass: after `close()`, every waiter is woken once by `close()` itself, and any receiver that registers afterward polls immediately and sees the closed state; the `Ready(None)` exit additionally drains the waiter list (harmless if empty), so no registration can outlive closure unwoken.
7. **Drop-without-close is unchanged.** A channel that is never closed behaves byte-for-byte as it does today (the whole channel fixture suite that does not call `close()` is the regression gate). Closing is opt-in; it adds an end-of-stream signal, it does not change the lifetime model.
8. **Element-type agnostic.** Closed-ness is state on the object, not on the payload; `int`, `string`, `Array<T>`, `Map<K, V>` channels close identically, and any element type added later (see "`Channel<Number>` decimal128 marshalling" below) inherits it without a per-type arm.
9. **`send()` gives its payload for owned-heap element types.** On a `Channel<Array<T>>` or `Channel<Map<K, V>>`, `send()` is a transfer sink: the payload goes through the ONE `check_transfer` decision in [`IMP-ownership.md`](IMP-ownership.md) "Transfer — Who Else Holds This Value" — a fresh value is admitted; a whole owned binding is consumed (with its alias class); a parameter must be declared `give` on its function (`ParamNeedsGive`, the word travelling up the whole chain, every frame reported in one compile); anything someone else still reaches — a field, an index, a loop cell, a literal built from named values, a call that returns a piece of its argument — is refused (`TransferNeedsCopy`). `int`/`float`/`bool`/`string` channels are unchanged, and `number` (see "`Channel<Number>` decimal128 marshalling" below) is copy-through. Channel-specific consequences in "`send()` gives its payload" below.

### `receive()` on a bare channel becomes `Maybe<T>`

This is the one breaking change, and it is deliberate. Today `let v = ch.receive()` yields a plain `T`, which is only sound because closure cannot happen — the closed arm aborts the process. Once closure is real, the consumer needs a value that says "the stream ended." That value is **`none`**: `ch.receive()` returns `Maybe<T>`, consumed with the narrowing the language already ships — `.exists()` / `.value` (`extract_exists_binding`, `crates/ynz-typeck/src/check.rs:4882-4897`; `crates/ynz-driver/tests/fixtures/m5_p2_byval_bg_maybe_arg_escape.ynz:15-17` is the shipped form) or `.or(fallback)`.

**Why `Maybe<T>`, not `T errors`.** [`vocabulary.md`](../../../.claude/rules/vocabulary.md) reserves `Maybe<T>` for "when 'no value' is a normal possibility" and `errors` for failures the caller must handle. End-of-stream is the normal outcome of every correct consumer — the `tallyScores` loop below ends every correct run by observing it exactly once. Typing that as an error would make the normal exit a failure, and the tree shows precisely how that goes wrong:

- **Auto-propagation would turn the end of the stream into the task's own failure.** Inside a `-> T errors` function, `resolve_ident` narrows a bound `T errors` value to its success type and marks it for early-return-on-failure (`check.rs:7141-7161`). A consumer written `function drain(lend wire: Channel<Int>) -> Int errors { let v = wire.receive() … }` would, on the closed signal, return "channel closed" as the TASK's error — and both channel-consuming task functions that ship today are exactly that shape (`crates/ynz-driver/tests/fixtures/v0_3_m4_handle_send_roundtrip.ynz:4-8`, `examples/pirates-roster/entrypoint.ynz:1130-1136`). With `Maybe<T>` there is nothing to propagate; the consumer decides what the end means.
- **An allocation per end-of-stream, on a path that is not a failure.** The closed arm builds its error value through `ynz_error_new` (`crates/ynz-codegen/src/emit.rs:19542-19561`) — a heap allocation plus a message string every time a loop ends normally. `none` is a bit pattern.
- **The "one `.receive()` convention" argument does not hold.** A handle's `receive()` is `T errors` because its error arm carries the task's OWN failure (`check.rs:7760-7766` — "the error arm is the task's own error, or task-already-finished"). A bare channel has no failure to carry; it has absence. [`stdlib-design.md`](../../../.claude/rules/stdlib-design.md) Rule 2 bans two NAMES for one capability; two receiver types each returning what they actually have is not that.

**The handle's `receive()` stays `T errors` — do not "unify" the two.** `h.receive()` delivers a message reply or the task's completion value, and a task can FAIL; that failure has to travel somewhere, and the handle's error arm is where it goes. `ch.receive()` has no task behind it: a channel ends, it does not fail. The two share a name because they share a verb (take the next thing out) and differ in return type because a task can go wrong while a channel can only run out. A future reader proposing "one `.receive()` type" is proposing either to lose the task's error (handle → `Maybe<T>`) or to manufacture a failure that never happened (channel → `T errors`); both are worse than two honest types.

**The end-of-stream consumer loop, in real syntax.** There is no `break` keyword and no standalone `else` block (`REF-control-flow.md` — only `else =>` inside a multi-case `if`), so the loop runs on a flag that is re-read from the delivery — this is the form the spec and demo teach:

```ynz
function tallyScores(lend wire: Channel<Int>) -> Int {
  let total = 0
  let stillOpen = true
  while (stillOpen) {
    let next = wire.receive()          // Maybe<Int> — none means the stream ended
    if (next.exists()) {
      total = total + next.value
    }
    stillOpen = next.exists()
  }
  return total
}

function entrypoint() -> Nothing {
  let wire: Channel<Int> = Channel<Int>(4)
  background relayScores(wire)         // sends, then calls wire.close()
  let total = tallyScores(wire)
  print(`total: ${total.toString()}`)
}
```

**Where bare-channel `receive()` appears.** 13 fixture files under `crates/ynz-driver/tests/fixtures/` read a bare channel: `v0_3_m4_channel_composed_bare.ynz`, `v0_3_m3e_alias_local_name_collision/entrypoint.ynz`, `v0_3_m4_channel_composed.ynz`, `v0_3_m4_r5xr8_suspend_then_collect.ynz`, `v0_3_m4_channel_smoke.ynz`, `v0_3_m4_channel_cpu_admission_declines.ynz`, `v0_3_m4_channel_field_annotated.ynz`, `v0_3_m4_handle_send_roundtrip.ynz`, `m5_p4_soa_both_candidate.ynz`, `v0_3_m4_p4_padding_gate.ynz`, `v0_3_m4_p3_cross_channel_exempt.ynz`, `v0_3_m4_channel_xmod_return_annotated/entrypoint.ynz` and `v0_3_m4_channel_xmod_return/entrypoint.ynz`. Outside the fixtures: `examples/primantis-orders/v0_3_m4_errors.ynz`, `examples/pirates-roster/entrypoint.ynz`, and the handle-section example in [`REF-concurrency.md`](../../reference/REF-concurrency.md), whose child reads its command channel bare. Every bare site uses a narrowed form, never the value as `T`; handle-side `h.receive()` sites keep their type. `v0_3_m4_errors.ynz` keeps its sub-expression-position error-gallery trigger.

### `send()` gives its payload — the closed-arm free is only sound if the sender no longer holds the value

**Why the sender must not keep the payload.** A send lowers the payload as one 64-bit slot with no copy and no reference bump, so on a `Channel<Array<Int>>` the sender's `rows` and the buffered element are one allocation. Two things follow: (1) the sending task and the receiving task would alias one mutable array with no synchronization, the cross-task aliasing the ownership model exists to forbid; (2) `YnzChannel::drop` runs the registered element glue on every residual buffered element (`channel_drop_glue`, `crates/ynz-codegen/src/emit.rs:22775-22830`), and the closed arms free a refused payload through the same glue, so the sender's binding would point at freed memory. Typeck therefore routes both `send` forms through the one transfer decision (`check_conduit_method_call`, `crates/ynz-typeck/src/check.rs:7478-7834`; the `TransferSink::Send` call sites are at `:7710` and `:7821`), and a sent binding is consumed.

**The rule.** `send()` transfers ownership of its payload. In `check_conduit_method_call`'s `send` arms (`check.rs:7710`, `:7821`), when `channel_elem_drop(elem)` is `Some(kind)` with `kind.transfers_source()` (the **owned-heap element** kinds, "Which element types" below), the arm calls the ONE transfer decision, `check_transfer(payload, Sink::Send { channel })` (`check.rs:8382-8504`), and inspects no syntax of its own. What that decision does — `Provenance::Fresh` admitted; `Whole(name)` consumed with its alias class, or refused when the binding is `const` (the WHAT-INSTEAD comes from the sink: `Send a copy instead: {channel}.send({name}.copy()).`, `check.rs:8402-8430`), a non-`give` parameter (`ParamNeedsGive`, `emit_param_needs_give`, `check.rs:8514-8542`), or a binding whose origin is a piece of something else (`TransferNeedsCopy`, `emit_transfer_needs_copy`, `check.rs:8544-8565`); `Reaches`/`Unknown` refused (`TransferNeedsCopy`) — is specified once in [`IMP-ownership.md`](IMP-ownership.md) "The transfer decision — ONE emit site" and not restated here. A list of three forms and a refusal would admit forms that alias (a literal built from named values; a `let` bound to a call that returns a piece of its argument — both confirmed by probe) and refused forms that are fresh (`Array<Int>()`); provenance gets both right by construction, and a form nobody listed is a compile error in one function rather than a hole.

After the send, any read of a consumed binding — or of any name in its alias class — reaches the consumed-read site (`report_consumed_read`, `check.rs:7106-7111`, reached from `resolve_ident` through `check_consumed_read`, `check.rs:7088-7100`), the ONE place a use-after-give is reported, which selects `ConsumedBySend` by cause.

**Ownership must flow through the call — the hole the source-level claim had, and the guard that closes it.** Claiming "the aliasing hole closes by construction at the SOURCE level" is false. This program compiles, prints `3` today, and is a deterministic use-after-free with no `background` anywhere:

```ynz
function producer(wire: Channel<Array<Int>>, rows: Array<Int>) -> Nothing {
  wire.close()
  let sent = wire.send(rows)     // consumes producer's OWN binding `rows` — and nothing else
}
function entrypoint() -> Nothing {
  let wire: Channel<Array<Int>> = Channel<Array<Int>>(4)
  let rows: Array<Int> = [1, 2, 3]
  wait producer(wire, rows)      // entrypoint's `rows` is NOT consumed: the parameter has no `give`
  print(rows.count())            // the send core freed the payload on the closed path — this reads freed memory
}
```

Ownership flows through every call at one place: `check_call_transfers` (`check.rs:8573-8614`) sends each declared-`give` position (and each position the effective-ownership fixpoint finds consumed) to the one transfer decision, `check_transfer` (`check.rs:8382-8504`), which consumes the CALLER's binding. A parameter the callee does not declare `give` cannot be given away: `send()` hands a payload to a channel that WILL free it (teardown glue, the closed-send free, the receiver), so every un-`give`n parameter between the owner and the send is refused. Two guards, both threading the one existing give path rather than a second analysis ([`authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md)):

1. **A parameter binding sent on an owned-heap channel must be declared `give` on its enclosing function** (`ParamNeedsGive`; text `registry/features.toml:1629-1633`). With `give` declared, the one machinery does the rest: every call site — `wait producer(wire, rows)`, a plain call, a UFCS dot-call (receiver AND non-receiver positions), a generic call, a `dynamic Contract` call — reaches the one transfer decision at every `give` position (`check_call_transfers`, `check.rs:8573-8614`) and consumes the caller's binding; every `background` spawn site reaches it too, because the spawned call is checked as an ordinary call. The statement-form liveness inference still runs and records Give or Copy for codegen; for a declared-`give` parameter the binding is already consumed when it runs, so a program in which the spawner reads the binding afterward does not compile (the consumed-read site fires) and a program in which it does not read it records Give — the two never disagree on a program that builds.
2. **A payload someone else still reaches is refused** (`TransferNeedsCopy`) with the `.copy()` WHAT-INSTEAD — decided by provenance, never by the shape of the argument.

**How far the `give` obligation transits — all the way, and every frame in ONE compile.** Every function between the value's owner and the send declares `give` on that parameter. A relays to B relays to C, and C sends: C's parameter must be `give` (guard 1); B passes its own parameter to C's `give` parameter, so B's parameter must be `give` too — otherwise B's caller keeps a live binding for exactly the reason the program above does; and so on up to the frame that owns the value as a local. Enforced at ONE site — the transfer decision every `give` position calls (`check_transfer`, `check.rs:8382-8504`): a bare, `share` or `lend` parameter passed to a `give` parameter is `ParamNeedsGive` (`non_give_param_in_class`, `check.rs:8355-8369`). "Sent into a channel" and "given to a `give` parameter" are one rule with one diagnostic and a `{act}` slot, not two rules kept in sync by hand. **The whole chain is reported in one compile**: the `effective_ownership` fixpoint's new `consumed[fn][i]` fact is true for B's position the moment B's body sends it, `give` or not, so A's call `B(x)` is a give position in the same build and A's own missing `give` is reported beside B's. Typeck has a callee-before-caller ordering, which is why one compile reports every frame: the fixpoint IS that ordering: it runs before the body check (`crates/ynz-typeck/src/queries.rs:518` calls `effective_ownership::analyze`, `:527` calls `check`; see [`IMP-ownership.md`](IMP-ownership.md) "Where the authority lives"). Fixture corpus: `give`-parameter functions are called from `entrypoint` with locals (`v0_3_m4_p3_cross_give.ynz`, `v0_3_m3b_p4_give_arg_sequenced.ynz`, `m4_player.ynz`, `examples/pirates-roster/entrypoint.ynz:373-375` (`identity<T>`) and `:1159-1161` (`tallyInning`)); the only relay-through-bare-parameter instance is `examples/primantis-orders/m6_errors.ynz:119` (`background fig.haulCircle()` passes bare parameter `fig` as the receiver of a `give self`), which fires `ParamNeedsGive` beside its original diagnostic, and its `// WHY:` comment says so. A change to the corpus is checked by compiling it, not by inspection.

**Decided: inferring `give` for a bare parameter the body gives away is rejected.** `give` is written in the signature so the transfer is visible at the definition ([`inference.md`](../../../.claude/rules/inference.md); Golden Rule 2). The fixpoint's `consumed` fact may make an ERROR appear one frame earlier; it never makes a program ACCEPTED whose signatures do not say `give`. `share` and `lend` parameters are refused by the same rule: they state that the caller keeps the value, so giving it away contradicts the declaration.

**What this closes in the aliased-container door.** The door has a channel instance, `background producer(wire, table)` + `wire.send(table)` on a `Channel<Map<..>>`, and a container instance. For the channel instance, a `map` bg arg is passed ALIASED (un-cloned) by `prepare_bg_arg_for_ctx`, so the task would send the PARENT's allocation while the parent's binding stayed live. Guard 1 closes that instance: the send requires `give table` on `producer`, and `give` consumes the parent's `table` at the spawn (through `check_call_transfers`, as above), so the parent can no longer read the aliased map; the channel or its receiver is the allocation's only holder, the ladder has no descriptor for an un-cloned arg (nothing to double-free), and the parent's own scope-exit release skips the consumed binding (`Fate::Omitted(OmitReason::Moved)`, `crates/ynz-typeck/src/release_plan.rs:140-167`). The pass-a-`give`-map-and-send shape is therefore asserted CORRECT by the `Channel<Map<K, V>>` fixture, not RED-pinned. The container instance — `bucket.add(rows)` storing a ladder-owned clone into an aliased container — is closed separately by the shared owned-copy routine (see below). The alias cases — by `let` (`let other = rows; wire.send(rows); other.count()`), by reassignment (`rows = other; wire.send(rows); other.count()`) and by a shadowing `let` (probes: all three compile and print the un-consumed alias's count) — are CLOSED by the binding-event rule and alias classes in [`IMP-ownership.md`](IMP-ownership.md) "Binding events, origin and alias classes": every binding event puts the name in the class of the value it now denotes (a reassignment moves it out of its old class first), and consuming any member consumes all. **The consumed state is one field, one enum**: a scope entry holds `consumed: Option<ConsumedBy>` with `ConsumedBy::{Given, Sent, Stored}` (`crates/ynz-typeck/src/scope.rs:13-45`; the cause fills `{channel}`, `{callee}` and `{place}`); the entry's origin and alias class are (re)computed at every binding event ([`IMP-ownership.md`](IMP-ownership.md) "Binding events, origin and alias classes"); `Scope::consume(name, cause)` consumes the whole class (`scope.rs:417-449`); and the consumed-read site selects the `Consumed`, `ConsumedBySend` or `ConsumedByStore` template by the cause (`report_consumed_read`, `check.rs:7106-7111`). The fix for a sender that still needs the value is `wire.send(rows.copy())`.

**Refusals at a send, a give or a store.** The same decision refuses a store the same way, with `{act}` reading "handed to `place`" (`TransferSink::Store`, `check.rs:59-77`, `render`, `check.rs:107-135`; `store_value`, `check.rs:6380-6402`; a container literal's parts, `hand_literal_parts_over`, `check.rs:6469-6493`): a store of a parameter without `give`, a piece, a loop cell or a `const` is refused with `ParamNeedsGive` / `TransferNeedsCopy`, and a read of a stored binding afterwards is `ConsumedByStore` (deny and teach; commit `664924b`). Two refusals stay by decision (Chief): `let held: T or Nothing = first` with `first` a `share` parameter (`ParamNeedsGive`), and `[mkm()]` with `mkm()` returning a piece of a local array (`TransferNeedsCopy`). A generic call whose `T` is bound to a union that does not keep the return union's tags is refused (`GenericUnionBoundOutOfOrder`, commit `b891644`; `check_generic_fn_call`, `check.rs:9252-9523`, through `refuse_bound_union_out_of_slot_order`, `check.rs:9539-9611`, which asks `union_keeps_slot_tags`, `check.rs:13072-13084`). Refused until a decision (Chief) allows it: a `background` union passed to a generic parameter (`BackgroundUnionToGenericParameter`, `check_background_union_argument_for_generic_callee`, `check.rs:10304-10342`; text `registry/features.toml:1798-1802`).

**Which element types.** The bite is exactly the owned-heap element set — the types for which the channel registers drop glue at construction: `string`, `Array<T>`, `Map<K, V>` and `number` (a minted cell). `channel_drop_glue` has exactly those non-null arms (a string, array or map goes through the type's one release function; `emit.rs:22775-22830`), and typeck admits only `int`/`float`/`bool`/`string`/`number` (precision ≤ 34)/`array`/`map` as element types (`CHANNEL_ELEM_SUPPORTED_NAMES`, `crates/ynz-typeck/src/types.rs:415-423`; `channel_elem_supported`, `types.rs:407-409`). `int`, `float`, `bool` are value bits: the send copies them and the binding stays usable, so every existing `ch.send(v)` on a primitive channel is unchanged. A `string` is a counted value the channel owns from the send: a borrowed one is copied by the send and a movable one handed over (`own_string_for_store`, `emit.rs:23003-23021`), so a sent string binding keeps the rules of every string read (`ChannelElemDrop::String`, `types.rs:369-372`; `transfers_source` false, `types.rs:381-388`), and the channel releases the strings it still holds at teardown. The predicate "is this element type owned-heap?" must be ONE definition both crates read — typeck for the consume decision, codegen for the glue arm — per [`authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md). **It is `Option<enum>`, not a bool and not a three-variant enum**, because codegen needs the drop function, not a yes/no, AND because the absence case must be unrepresentable inside the glue-bearing set: `pub enum ChannelElemDrop { Array, Map, NumberCell, String }` (`types.rs:356-373`) with `pub fn channel_elem_drop(elem: &Type) -> Option<ChannelElemDrop>` (`types.rs:391-401`) in `ynz_typeck::types`. **Two questions ride the one enum, and `Channel<Number>` is why they are two**: "does this element kind have glue?" (`is_some()`) and "does sending it transfer the SOURCE binding?" (`kind.transfers_source()` — `Array | Map => true`, `NumberCell | String => false`, an exhaustive match so a new kind must answer both). `array`/`map` payloads ARE the sender's allocation, so the send consumes the binding; a `number` payload is a fresh 16-byte cell the send mints ("`Channel<Number>` decimal128 marshalling" below), so the binding stays usable and only the cell needs glue. Typeck consumes on `is_some_and(transfers_source)`; `channel_drop_glue` (`emit.rs:22775-22830`) is `match channel_elem_drop(elem) { None => null, Some(kind) => <fn pointer> }` where the inner `match kind` is EXHAUSTIVE and its arms are typed as a function value (`String`, `Array` and `Map` → the type's release function, `Cg::release_fn`, `emit.rs:30389-30400`; `NumberCell → ynz_number_cell_free`) — never a nullable pointer. Decided: not a three-variant `{ None, Array, Map }` enum, because an exhaustive match only guarantees an ARM exists, not that the arm registers glue — `Number => cg.ptr().const_null()` compiles, and that is precisely the silent divergence the enum exists to forbid (a consumed binding whose payload nobody frees). With `Option`, every variant reachable from `Some(..)` must produce a real drop function or the arm does not type-check. Neither existing predicate fits: `is_trivially_copyable` (`types.rs:331-343`) classifies `string` wrong for this purpose, and `is_mutable_heap_type` (`independence.rs:759-766`, private) returns `false` for `number` — which is CORRECT for the transfer question (`number` does not join the give set; "`Channel<Number>` decimal128 marshalling" below) but says nothing about glue. `check_channel_construction` (`check.rs:7836-7980`) derives its admitted set from the same function (`channel_elem_supported` = value bits ∪ `channel_elem_drop(elem).is_some()`, `types.rs:407-409`) — never a third hand-maintained list. A future element kind joins by adding an enum variant, and the two exhaustive matches tell codegen where the glue is missing and typeck whether the source is consumed — neither can be satisfied with a null or a default.

**What this makes sound — and its precondition.** With the sender's binding consumed (and every name in its alias class), AND every parameter between the value's owner and the send declared `give` (so each caller's binding is consumed in turn), the buffered value has exactly one source-level holder at every moment: the owner until the send lands, then the channel, then the receiver. Teardown glue frees a value nobody else holds. The receiver's `Maybe<Array<T>>` is the sole reference. The claim holds for every payload the transfer decision admits — a task-built value, a heap-CLONED `background` argument (an `Array<Int|float|bool|shape>` — ladder-owned, and released from the ladder at the send by the shipped runtime protocol in "Two mechanisms, one rule" below), and an ALIASED `background` argument — since the shared owned-copy routine that class is exactly `Map<K, V>` arriving through a `give` parameter, and nothing else: `Array<pointer-elem>` is now copied items-and-all, union is refused at compile time, and the un-cloned fall-through arm no longer exists — **provided it arrives through a `give` parameter**, because the `give` consumes the parent's binding at the spawn and the parent can no longer reach the aliased allocation (see "What this closes in the aliased-container door" above). Without `give`, such a parameter cannot be sent at all (`ParamNeedsGive`); a loop cell of the parent's collection cannot be given to the task at all (`TransferNeedsCopy` at the spawn's `give` position), so the `for (row in matrix) { background producer(wire, row) }` door closes with the same rule. What stays outside the claim is what [`IMP-ownership.md`](IMP-ownership.md) "What this makes sound, and what stays outside" names. The non-channel container door (`bucket.add(rows)` into an aliased container) and the `.copy()` types are no longer on that list — both closed by the shared owned-copy routine; `bg_arg_alias_container_add_red.ynz` is now a green-world lock rather than a RED pin. The alias-by-`let` blind spot is no longer on that list. The `Channel<Map<K, V>>` fixture therefore covers BOTH shapes — a map built inside the sending task, and a map passed as a `give` bg arg and sent — as correct programs, plus the no-`give` variant as a gallery trigger.

**Four new compile-time diagnostics.** Use-after-send (`ConsumedBySend`); the two ownership-flow guards (`ParamNeedsGive` — which also replaces the existing share-parameter refusal at `check.rs:6151-6177` — and `TransferNeedsCopy`, which fires at every transfer sink, not only at a send); and the handle-spawn channel-binding guard (`HandleChannelArgNeedsBinding`, from "The gap that decision leaves" below). The three transfer diagnostics' text is in [`IMP-ownership.md`](IMP-ownership.md) "Teaching text" — one home per string; `HandleChannelArgNeedsBinding`'s stays in this section's "Teaching text". All four are in the error gallery (`examples/primantis-orders/m8_errors.ynz`).

**Fixture coverage.** `crates/ynz-driver/tests/v03_m8_channel_close.rs` and the `v0_3_m8_p4_*` fixtures run one fixture per owned-heap element kind (array, map) covering: send-then-receive round-trip; send-then-read (the compile error, in the gallery); send-after-close (the freed payload, with alloc/free parity via `YNZ_ALLOC_COUNTER_OUTPUT`); drop-with-buffered-element; **the ownership-flow class** — the reviewer's `wait producer(wire, rows)` program above, once with `give rows` (the parent's later read is `ConsumedBySend`/`Consumed` at the call site — gallery) and once without (`ParamNeedsGive` — gallery); a two-hop relay (`A → B(give) → C(give)`, correct; and `B` without `give` — BOTH `B`'s and `A`'s errors in one build when `A` relays its own parameter); a `give`-map bg arg passed and sent (correct, alloc/free parity); **the seven live-hole probe programs as gallery triggers** (UFCS non-receiver give `bucket.stash(rows)`; field `eat(bucket.rows)`; loop cell `for (row in matrix) { wire.send(row) }`; alias-by-`let` `let other = rows`; alias-by-reassignment `rows = other; wire.send(rows)`; returns-a-piece `let rows = pick(bucket)`; nested literal `[a]`) — plus `dynamic Contract` give named separately as the non-exposing eighth probe (typeck rejects, codegen ICEs — zero runtime exposure, a compile-time-only trigger) — beside the admitted forms (owned ident, `.copy()`, a literal of fresh elements, a constructor call, a `returns_fresh` call result bound by `let`); and the `Channel<Number>` class below.

### Two mechanisms, one rule — the runtime release protocol and typeck's consume

**The runtime protocol (`861fd4d`).** A spawned task's drop ladder (`SpawnStateFnFuture::drop`, `runtime.rs`) frees the heap CLONES codegen made of its `background` arguments, by descriptor (`BgArgDropEntry { byte_offset, kind, size }`, kinds now shared through `ynz_abi::BG_ARG_KIND_*`). Nothing told the ladder when a clone LEFT the task, so a send of a cloned `rows` was freed by the ladder while the channel still held it — three reproduced use-after-frees (`ch.send(rows)`, `h.send(rows)`, `return rows` through a handle). The fix is a **pointer-identity release protocol**: `release_ladder_payload(drive, bits)` (`runtime.rs`) walks the current drive's descriptors and rewrites any `HEAP_SHAPE`/`HEAP_ARRAY` entry whose frame slot holds exactly `bits` to the terminal `BG_ARG_KIND_RELEASED`, which the ladder skips. The "current drive" is a thread-local `DriveIdentity` (generation + frame + descriptor array) published by `DriveGuard` around every resume-fn poll (`channel.rs`; the sync entrypoint drive publishes a ladder-less identity). It fires at three doors: `channel_send_poll_guarded`'s three accepting outcomes (`try_send` READY, the park to a pending entry, the re-poll READY) via `release_taken_value`, gated on `chan.drop_glue.is_some()` so a `Channel<Int>` never compares bits; and `HandleStateFnFuture::poll`'s completion extraction for the new `HANDLE_RET_KIND_{VALUE,EC}_HEAP_PTR` return kinds (`handle.rs`, `emit.rs` `lower_let_background_handle`). Both `ch.send` and `h.send` funnel through the one send core, so the channel link is made once. Also: the re-poll of a PARKED send that observes CLOSED now frees the orphaned payload through the channel's glue (the entry was its last owner). Scope: **spawn-argument clones only**; no typeck involvement.

**The ladder consults the hand-off event, not a typeck fact.** The shipped mechanism consults the hand-off EVENT at runtime, by pointer identity: the send core is the one place every hand-off passes through with the sender's identity in hand, so the ladder is never taught about typeck and typeck is never taught about `BgArgFreeKind` — one authoritative answer threaded to the second consumer. Decided: a codegen-side skip of the ladder free keyed on typeck's consumption fact is rejected (a compiled state-machine callee cannot know whether it was spawned or reached directly via `wait`). This design builds on the runtime protocol.

**The question: two surfaces, one derived answer?** [`authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md) bans a second derivation of the same COMPUTED question. Here there is one RULE — *`send()` moves ownership of an owned-heap payload* — and two consumers of it that answer **different** questions:

| | Typeck consume | Runtime release protocol |
|---|---|---|
| **Question answered** | May the SOURCE PROGRAM read this binding after this send? | Does this TASK'S DROP LADDER still own this allocation at task retire? |
| **What it sees** | Every later read of the binding — a compile-time fact only typeck has | The ladder, whether THIS parameter was heap-cloned for THIS spawn, and the actual pointer bits — runtime facts only the runtime has |
| **What it cannot see** | Whether the parameter is ladder-owned (same function body, spawned or `wait`ed). (It DOES see aliases now — `let other = rows` joins one alias class, and a call that returns a piece of its argument is `Reaches` — and it sees a parameter's provenance because `ParamNeedsGive` forces the `give` word that makes every caller's consume happen through the same decision.) | The program's future reads |
| **Failure if absent** | Cross-task ALIASING: sender and receiver hold one mutable value with no synchronization (a race, not a crash) | DOUBLE OWNERSHIP of a clone: the ladder frees what the channel/parent holds (the reproduced UAF) |
| **Authoritative for** | Binding-level use-after-send (the `ConsumedBySend` diagnostic; the source-level "one holder" property) | Allocation-level ownership of spawn-arg clones (no double free, no leak, on every send outcome) |

Neither can answer the other's question, so **neither is redundant and both stay**: typeck's consume does not bypass or re-implement the release protocol, and there is no codegen-side ladder edit "because typeck knows." A future reader proposing to drop the runtime match "now that typeck consumes" must first answer (1)–(3) above; a reader proposing to drop the typeck consume "now that the runtime releases" is proposing to ship the cross-task aliasing race the ownership model exists to forbid.

**The compile-time link that keeps them from drifting.** Both are gated on the same set — *element kinds whose send moves ownership* — and that set is defined ONCE, by `channel_elem_drop` (the `Option<ChannelElemDrop>` above): typeck consumes iff `is_some()`; codegen registers glue from the exhaustive inner match on the same enum, whose arms are function values and cannot be null; the runtime releases and frees iff `chan.drop_glue.is_some()`, which is true exactly when codegen registered glue. Adding an element kind to one side without the other is a non-exhaustive match, not a silent divergence — and adding it with a null-glue arm is a type error, not a leak. The runtime half is additionally pinned by behavior: the owned-heap fixture class asserts, per element kind, BOTH the compile error on read-after-send AND exact alloc/free parity through task retire (`YNZ_ALLOC_COUNTER_OUTPUT`), so a typeck set that outgrows the glue set (a consumed binding whose payload nobody frees) shows as a parity gap, and a glue set that outgrows the typeck set (a released clone whose source binding is still readable) shows as a fixture that compiles when the gallery says it must not. The runtime crate's own gates (`send_of_ladder_owned_payload_releases_ladder_alloc_free_parity` and siblings, `channel.rs`) lock the protocol independent of codegen.

**The CLOSED-first-poll path.** `send()` gives its payload on EVERY outcome — typeck consumes before the outcome is knowable, so a refused payload has no source-level owner and is freed by the send path. The free lives in the RUNTIME, not in codegen: a codegen-side free of a ladder-owned clone on CLOSED, beside a runtime that did not release on CLOSED, would be a double free at task retire. `channel_send_poll_guarded` (`crates/ynz-runtime/src/channel.rs`) has THREE first-poll CLOSED arms — (i) `None` under the sender lock, (ii) `try_send → Closed`, (iii) `try_send → Full` then the freshly-boxed endpoint future's first poll returning `Ready(Err(()))` — and all three fall through ONE local `refuse_closed(chan, value_bits)` that, when `drop_glue.is_some()`, calls `release_taken_value()` and then `glue(value_bits)` and returns `CHANNEL_CLOSED`; no arm returns `CHANNEL_CLOSED` except through it, so a fourth closed outcome inherits the free or fails review for not calling it. The payload's fate is decided on ALL outcomes in that one function: READY → the channel owns it; PENDING → the pending entry owns it; CLOSED → freed there, nobody owns it. Codegen's `conduit_closed1`/`conduit_closed2` arms build the error value and free NOTHING. The cases `closed_by_close_first_poll_send_frees_the_refused_payload_once_alloc_free_parity` and `receiver_gone_first_poll_send_frees_the_refused_payload_once_alloc_free_parity` (`crates/ynz-runtime/src/channel.rs:2417-2472`) plus the loom model `loom_refuse_closed_releases_the_ladder_slot_then_glues_exactly_once` (`crates/ynz-runtime/src/loom_tests.rs:716`) gate it. Anchor: `git log --grep=m8-p4`.

### `.copy()` on `Map<K, V>`

The `ConsumedBySend` advice and the two refusal WHAT-INSTEADs say `{channel}.send({name}.copy())`, and the consume rule covers `Array<T>` **and** `Map<K, V>`, so `.copy()` is a real independent copy for every type the rule names: `Map<K, V>` is cloned through `MapClone` (`ynz_map_clone`, per the table in [`IMP-ownership.md`](IMP-ownership.md) "`.copy()` — produce a new owned value"), and a type with no independent copy is a compile error, never an alias. The independence lock is the fixture `v0_3_m8_p4_map_copy_independent.ynz` (copy, mutate the original with `.set()`, assert the copy kept the pre-mutation values), because for maps "it compiles" proves nothing.

The shared table `ynz_typeck::owned_copy::owned_copy_plan` is the one classifier for both the `.copy()` lowering and the `background`-argument path, so no type falls to an alias catch-all.

### Send-after-close is a runtime error, not a compile-time diagnostic

Decided: **no new compile-time diagnostic** for `send()` after `close()`: it is decidable at compile time only in the trivial same-binding, same-block case, and a check that fires there and stays silent on every real case would teach the wrong lesson. The runtime error is the mechanism; its text is the WHAT/WHAT-INSTEAD/WHY below. A Tier-3 lint for the straight-line same-binding case is a legitimate future teaching aid, not a deferral: nothing is owed until someone wants it.

**`.close()` on a task handle is deliberately not provided — and the one real gap that leaves is recorded below, not hidden.** The reason is not "the spawner already holds the binding" (that argument applies word-for-word to the shipped `h.send(v)`, which forwards to the SAME `channel_send_poll_guarded` on the first channel argument — `crates/ynz-runtime/src/handle.rs:527-533` — and nobody calls `h.send` a second name for `commands.send`). The reason is what each act IS. `h.send(v)` exists so the spawner can address the child without naming the child's channel — it is a message TO the child. `close()` is not a message to anyone; it is a lifecycle act on the channel object, and the object the spawner constructed is what it closes: `commands.close()`. Routing that through the handle would make the child's lifetime and the channel's lifetime read as one thing when they are two — a task can finish with its channel open, and a channel can close with its task still running. Calling `.close()` on a handle hits the existing unknown-method diagnostic, whose available-methods list for a HANDLE stays `send(value), receive()` (the channel's list is `send(value), receive(), close()`; the two receivers have separate strings).

**The gap that decision leaves.** The handle's message channel is the callee's first `Channel<T>` PARAMETER (`msg_param_index`, `check.rs:4612-4618`), wired at the spawn from the first channel-typed ARGUMENT — and that argument need not be a binding unless the guard below refuses it. The spawn-arg ownership pre-record records `BgOwnership::Channel` only for `Expr::Ident` args; a non-ident channel expression falls to `bg_arg_is_provably_safe`, where `BuiltinChannel` is not in `type_provably_not_shape`'s set, so it is admitted as default-deny `Give`; codegen's `prepare_bg_arg_for_ctx` then shares it by TYPE regardless of expression form. Without the guard, `let h = background doubler(makeWire())` followed by `h.send(21)` and `h.receive()` would compile and print `42`. In that program there is NO spawner-side binding on which to call `.close()`; the only party that can close that channel is the child, through its own parameter — backwards for a command stream. This is a real omission, not a naming question. **Decision: no `h.close()`** — and the window that leaves is CLOSED by a cheap guard, because a deferral with live exposure takes the guard alongside it rather than leaving the window open until its trigger.

**The guard (one of the four channel-close compile-time diagnostics; a hard error, not a warning, `git log --grep=FRAGO-009`): `HandleChannelArgNeedsBinding`.** At the handle-form spawn (`check.rs:4619-4636`), the argument that binds the callee's first `Channel<T>` parameter (the parameter `msg_elem` is derived from, `check.rs:4612-4618`) must be an `Expr::Ident`. If it is any other expression — a call, a field access, anything call-materialized — the spawn is a compile ERROR, not a warning: a warning would leave the hang class live for exactly one spawn shape while the fix costs the user one `let` line, and Golden Rule 2 says wrong is caught at compile time. It is an error only on the HANDLE form (`let h = background …`), because that is the form where the spawner is a producer (`h.send`) with no way to end its own stream; the statement form with a call-materialized channel is a channel with a single holder — the child is its only producer and consumer, a degenerate single-task shape, not a cross-task stream — and is left alone. The guard is cheap because everything it needs is already in hand at that site: `call_form`'s argument list, the callee's parameter types, and the ident test the pre-record already performs. Teaching text is in "Teaching text" below. A side benefit: an ident argument is pre-recorded as `BgOwnership::Channel` (shared), whereas a non-ident channel argument falls to default-deny `Give` — so the guard also removes the one path where a channel argument's ownership record was the imprecise default.

The deferral itself, four fields, stands for the handle-side close: **WHAT** — a handle-side close (`h.close()`, forwarding to the same close entry on `msg_chan`). **WHY deferred** — with the guard above, every handle spawn's command channel has a spawner binding, so `commands.close()` is always available and `h.close()` would add only the two-lifetimes conflation for the common case; the call-materialized shape is taught nowhere (every spec and demo example binds the channel first, because the spawner normally also receives from it). **COST** — small: one non-suspending conduit method on the handle receiver forwarding to `ynz_channel_close(handle.msg_chan)`, plus its typeck arm and one fixture. **TRIGGER** — a real program for which binding the channel first is genuinely the wrong shape (none is known).

### What the runtime change looks like

- `sender: Mutex<Option<mpsc::Sender<i64>>>`; `ynz_channel_close(chan_ptr)` = lock, `take()`, unlock, `wake_recv_waiters()`. Null pointer is a no-op (matches `ynz_channel_free`/`purge_pending_sends`).
- `channel_send_poll_guarded`'s first-attempt path (`channel.rs`, the `lock_or_recover(&chan.sender).clone()` line): under the ONE sender lock, `None` → `CHANNEL_CLOSED` before any clone; `Some` → clone, unlock, then `try_send` exactly as now. The lock section is the send's linearization point (contract item 2): a send that already holds a clone when `close()` takes the `Option` is a pre-close send and lands. The re-poll path is untouched (an in-flight future owns its own clone). **On ALL THREE first-poll closed outcomes** — `None` under the lock; `try_send → Closed` (`channel.rs:679`); `Full` then the fresh future's first poll `Ready(Err)` (`channel.rs:741`) — through one `refuse_closed` fallthrough, when `chan.drop_glue.is_some()`: `release_taken_value()` then `glue(value)` — the payload's fate is decided here, see "Two mechanisms, one rule" and the closed-send free bullet below.
- **`release_ladder_payload`'s kind filter (`runtime.rs:945-962`) is linked to one predicate.** It releases only `HEAP_SHAPE`/`HEAP_ARRAY`, which is consistent today only because maps are never ladder-cloned; the day a map is ladder-cloned under a new `BG_ARG_KIND_HEAP_MAP`, that filter silently skips it and the use-after-free class returns through the same door the hotfix closed. The fix: ONE predicate in `ynz-abi`, beside the constants — `pub const fn bg_arg_kind_is_releasable_payload(kind: u64) -> bool`, defined by INVERSION (`kind != BG_ARG_KIND_SHARED_CHANNEL && kind != BG_ARG_KIND_RELEASED`), so a new heap kind is releasable by default rather than skipped by default — consumed by `release_ladder_payload`'s filter; plus `pub const ALL_BG_ARG_KINDS: &[u64]` and a `ynz-runtime` parity test that, for every kind in it, asserts `is_releasable_payload(kind)` iff the ladder's free match (`runtime.rs:1168-1233`) frees a synthetic counted allocation of that kind (alloc/free parity per kind). The free match's defensive `_ => {}` no-op (`runtime.rs:1221-1233`) gains `debug_assert!(!bg_arg_kind_is_releasable_payload(desc.kind))` so a releasable kind with no free arm fails the first debug run that retires a task carrying it, instead of leaking silently. Two consumers, one predicate, one parity test — never a second hand-listed kind set.
- `ynz_channel_recv_poll`'s `Ready(None)` exit: drain `recv_waiters` (item 6 above). The register-before-poll ordering is unchanged. The runtime's return code is unchanged too (`CHANNEL_CLOSED`); what changes is codegen's `ChanRecv` closed arms, which build a `none` `Maybe<T>` instead of calling `ynz_unhandled_error`, and its ready arms, which wrap the payload in the same `Maybe<T>` envelope every `.exists()`/`.value` site already reads — never a conduit-specific envelope twin. **The envelope's alloca goes in the function's ENTRY block, via `alloca_in_entry_llvm` (`emit.rs:2873-2892`), never at the insertion point.** The existing maybe builders (`build_maybe_some` is `#[allow(dead_code)]` with no live producer, `emit.rs:2979-3003`; its sibling likewise) call `build_alloca` wherever the builder currently sits, and the conduit's join block `conduit_post` (`emit.rs:19503`) sits INSIDE the `while` body of the canonical consumer loop — so an insertion-point alloca would grow the resume function's stack by 16 bytes on every iteration of every `receive()` loop. One slot per `receive()` site, hoisted once per function, stored per receive.
- The `Drop` impl and `purge_pending_sends` are unchanged — closure does not alter who frees what. The shipped release protocol (`release_ladder_payload`, `DriveGuard`, the handle-return release) is unchanged EXCEPT the CLOSED-first-poll extension in the closed-send free bullet below.
- **The closed-send free is sound, and lives in the RUNTIME, not in codegen's closed arms.** The two codegen closed arms for `send` (`conduit_closed1`/`conduit_closed2`) build the error and branch to `post` without freeing a heap-typed `value_bits`; they are the live send-after-close path and stay free-less. The rejected payload is freed inside `channel_send_poll_guarded`'s first-poll CLOSED outcomes — all THREE of them (`None` under the lock; `try_send → Closed`, `channel.rs:679`; `Full` then first-poll `Ready(Err)`, `channel.rs:741`), through the one `refuse_closed` fallthrough — using the SAME per-element drop glue the channel registered at construction (`chan.drop_glue`), immediately after `release_taken_value()` has told the sender's ladder to let go — the same two-step the shipped re-poll-CLOSED arm already performs for an orphaned parked payload. Any closed arm that does not go through the fallthrough leaks the refused payload. One drop path (the registered glue), one owner-decision site (the send core, on all three outcomes), never an ad hoc `ynz_array_drop` twin and never a codegen-side free the ladder does not know about ([`authoritative-derivation.md`](../../../.claude/rules/authoritative-derivation.md)). That free is sound ONLY because `send()` now gives its payload (contract item 9): the sender's binding is consumed at typeck, so the send core frees a value with no source-level holder. Decided: freeing it in codegen is rejected (the sender or the LADDER still holds it). The runtime tests `closed_by_close_first_poll_send_frees_the_refused_payload_once_alloc_free_parity` and `receiver_gone_first_poll_send_frees_the_refused_payload_once_alloc_free_parity` (the `closed_first_poll_case!` cases in `channel.rs`) gate it.
- **Typeck: three sites, not one.** `close` is NOT added to `CHANNEL_SUSPENDING_METHODS` (`suspension_source.rs`) — it never suspends, and adding it would make the may-block fixpoint over-approximate every function that only closes a channel into a state-machine function. It is the first non-suspending conduit method, unioned into the known-method set explicitly inside `check_conduit_method_call` (`crates/ynz-typeck/src/check.rs:7516-7520`), for channel receivers only. `known` (`check.rs:7517-7520`) is only the first of three sites: (a) the receiver-discipline guard (`check.rs:7573-7577`, "needs the channel held in a named binding") and the derivable-conduit guard run after `known`, and both justify themselves with "this operation can suspend" — `close` cannot, so `check_conduit_method_call` returns `Nothing` for `close` (`check.rs:7556-7570`) before either guard, and `close` on a legitimately-typed receiver is never rejected with a WHY that is false for it; (b) the unknown-method WHAT-INSTEAD string is split per receiver type (`check.rs:7522-7541`): the channel's list reads `send(value), receive(), close()` (`check.rs:7526`) and the handle's stays `send(value), receive()` (`check.rs:7535`); (c) `.close()` takes no arguments (`check.rs:7557-7567`). The receiver must still be a `Channel<T>`-typed expression.
- **The loom substrate (`git log --grep=m8-p3`).** `crates/ynz-runtime/src/sync.rs` is the one site `channel.rs`/`handle.rs` import `Arc`/`Mutex`/`MutexGuard` from (a bare `std::sync` re-export in every production build — proven byte-equivalent by an LLVM-IR diff at introduction; loom's under `RUSTFLAGS='--cfg loom'`; `runtime.rs`'s Tokio-lifecycle `RUNTIME` static keeps its own `std::sync::Mutex` by name, a documented exemption in `sync.rs`), and `crates/ynz-runtime/src/loom_tests.rs` is the harness: six models driving the real shims/keyed core/purge helper/drop ladder, each with a revert-proven failure mode reported by the model's own assertion — including the kind-2 drop-ladder arm's purge-BEFORE-release order, which a co-owner probe asserts directly in both ladder models (a swapped arm would pass the live-co-owner model and only crash the last-reference one). Tokio's own mpsc stays a std black box under that cfg (tokio gates its loom paths on `all(test, loom)`); the loom-only `YnzChannel::mpsc_witness` makes each Tokio call one dependent atomic step so their orderings are exhaustively explored. The two channel-close interleavings this section names (`close()`-vs-`send()` under the sender lock, and `close()`-wakes-parked-receiver) are pure `ynz-runtime`-owned lock/waiter logic and are models in that file.

### Deferred: auto-close on last-producer drop (four fields)

- **WHAT**: the channel closing itself when the last binding that can `send()` goes out of scope, so a producer that simply returns ends the stream without writing `close()`.
- **WHY deferred**: it requires (1) a per-binding producer/consumer role analysis that does not exist and (2) splitting the runtime's single `Arc` holder count into producer vs. holder counts. The scope-exit release pass (every heap local, a channel binding and a task handle included, is released at its scope exit) cannot tell a producer's release from a consumer's. Shipping explicit `close()` first costs the user one line per producer and is correct today.
- **COST to add later**: medium — the role analysis (a `send`-reachability classification per channel binding, per task), the runtime producer count (one `AtomicUsize` decremented from the drop ladder for producer-classified holders), and a compatibility rule that explicit `close()` and auto-close compose (close-once semantics already make that trivial: whichever fires first closes, the other is the no-op).
- **TRIGGER**: a real workload where forgetting `close()` produced a hang in practice — the explicit form is the teaching-correct default until the compiler can prove the producer set.

### `Channel<Number>` decimal128 marshalling

Fixtures: `v0_3_m8_p4_number_chan_roundtrip.ynz`, `v0_3_m8_p4_number_chan_send_after_close.ynz`. The close design is element-type agnostic (contract item 8): closed-ness lives on the object, payloads cross as one opaque i64 slot (`crates/ynz-runtime/src/channel.rs:412`, `mpsc::channel::<i64>`), and the only per-element hook is the drop glue registered at construction. `Channel<Number>` is the OPPOSITE axis — how a 16-byte value crosses a 64-bit slot — and its three decisions are these.

**Representation: a counted 16-byte heap cell minted at the send, freed at the receive.** `number` (precision ≤ 34, the hardware decimal128 `i128` — `crates/ynz-codegen/src/emit.rs:1087`) lives on the sender's frame; its address dies with the frame, which is why the value cannot cross a channel by address. The send lowering copies the 16 bytes into a fresh `ynz_alloc(16)` cell through the ONE existing helper `number_to_heap_cell` (`emit.rs:7472-7493` — the same mechanism the `background` argument path uses for a decimal128 arg) and passes the cell's pointer bits in the slot. The receive lowering loads the 16 bytes out of the cell into the receiver's own `i128` storage (a `sm_crossing_decimal128_set` two-slot frame local when it crosses a suspension, an alloca otherwise — the existing paths) and frees the cell immediately, before the `Maybe<Number>` envelope is built; the cell never outlives the receive statement. Drop glue: `ChannelElemDrop::NumberCell → ynz_number_cell_free` (a `ynz_free(ptr, 16)` behind a named C-ABI entry so the glue table's arms are all function values; it reuses the counted free the bg-arg ladder's `HeapShape { byte_size: 16 }` arm already performs for the same cell shape), so residual buffered cells are freed at teardown and a refused payload is freed by `refuse_closed` on every CLOSED first poll — the runtime's `release_taken_value()` finds no ladder slot holding these bits (the cell is new, never a ladder-owned clone) and is a harmless no-op. `h.send(number)` gets the same marshalling for free: the handle form funnels through the one send core, and the handle's `-> Number errors` return already travels as an `i128` pair (`emit.rs:220-225`), untouched.

Decided: the cell is minted at the send, so the ladder never frees what the channel holds and no other channel pays 16 bytes per element. Precision > 34 (bignum) is a heap/global string pointer that already survives the frame (the bg-arg path leaves it to the by-pointer default arm); it stays REJECTED at construction — `Channel<Number>` is decimal128 only, and the registry entry's `triggers` text says so.

**`number` does NOT join the give set — it stays copy-through.** `number` is a value type (`is_trivially_copyable`, `types.rs:331-343`); the cell the send mints is a fresh allocation nobody else holds, so the sender's binding remains its own 16 bytes and stays usable — exactly like `int`. This is why `ChannelElemDrop` carries `transfers_source()` ("Which element types" above): `NumberCell` has glue but does not consume; `Array`/`Map` have glue and do. Decided: `number` does not join the give set, because joining it would make `wire.send(price)` consume a value-typed binding for no memory-safety reason — a teaching error the user could not explain from the type. `ConsumedBySend`, `ParamNeedsGive` and `TransferNeedsCopy` never fire on a `number` channel; `wire.send(order.total)` (a field) is admitted, because there is nothing to own.

**Alloc/free consequence, and the gate that proves it.** One counted 16-byte `ynz_alloc` per successful or suspended send, one counted free per receive; residual cells freed by teardown glue; refused cells freed by `refuse_closed`. The `v0_3_m8_p4_number_chan_*` fixtures (`roundtrip`, `send_after_close`, `drop_with_buffered`, `parked_send_drained_after_close`) assert exact alloc/free parity (`YNZ_ALLOC_COUNTER_OUTPUT`) across send-then-receive, send-then-drop-with-buffered-element, send-after-close, and a parked send drained after close, plus value round-trip (`2.5` in, `2.5` out, through a suspension on the receiving side so the two-slot frame path is exercised). The typeck gate admits `Type::Number { precision <= 34 }` only, through `channel_elem_drop`, from which `elem_supported` is derived ("Which element types") — never through a hand-edited `elem_supported` list. **`shape` elements stay deferred**: a shape's inline copy shares any pointer-cell field (an `array` field) between sender and receiver, so admitting shapes is the depth-two transfer question the container-store deferral in [`IMP-ownership.md`](IMP-ownership.md) owns, not a marshalling question; the registry entry `channel-element-heap-upgrade` covers `shape` (and bignum `number`) only, and its `substitute`/`why`/`triggers` say `Number` is supported. The error gallery's rejected-construction trigger is `Channel<BatchNote>` (`examples/primantis-orders/v0_3_m4_errors.ynz:100`, a shape element).

### Registry entries this design needs

All three conduit methods are registered together in `registry/features.toml` (`:2473-2506`, the `Channel<T> methods` block), beside typeck's `CHANNEL_SUSPENDING_METHODS`:

- **`[[primitive_intrinsic]]`** `close`: `kind = "method"`, `receiver_type = "Channel"`, `return_type = "Nothing"`, `since = "v0.3-M8"`. `receive`: `kind = "method"`, `return_type = "Maybe<T>"`. `send`: `kind = "method_1arg"`, `param_types = ["T"]`, `return_type = "Nothing errors"`.
- **`send`'s give semantics are schema data.** `[[primitive_intrinsic]]` has one optional ownership field, `param_ownership` (a list aligned with `param_types`, each `share`, `lend` or `give`, validated in `crates/ynz-registry/build.rs:264-291`; absent = by-value/shared semantics). `send` sets `param_ownership = ["give"]`, so the LSP hover says "send gives its value" from the registry (`crates/ynz-registry/src/lsp_adapter.rs:253-256`) rather than from a typeck constant.
- **`[[deferred_language_feature]]`** `name = "channel-auto-close-on-last-producer"` carries the four fields above verbatim (`design_doc` = this file).
- **`[[deferred_language_feature]]`** `name = "background-handle-close"` carries the four fields from "The gap that decision leaves" above verbatim (`design_doc` = this file); its `substitute` field names the guard: bind the channel first and call `commands.close()`.
- **`[[primitive_intrinsic]]`** `copy` on `Map`: `kind = "method"`, `receiver_type = "Map"`, `param_types = []`, `return_type = "Map<K, V>"`, `since = "v0.3-M8"` — see "`.copy()` on `Map<K, V>`" above. Same shape as the `Array`/`Fixed` `copy` entries.
- **`[[diagnostic_template]]` entries.** `kind_name = "ConsumedBySend"` — the use-after-send compile diagnostic (text in [`IMP-ownership.md`](IMP-ownership.md) "Teaching text"; slots `{name}`/`{channel}`/`{sent}`/`{via}`); canonical and reusable (it fires for every owned-heap send followed by a read), which is exactly the template kind's criterion. `kind_name = "ParamNeedsGive"` — a parameter given away (sent into an owned-heap channel, or passed to a `give` position) without a `give` declaration; `{name}`/`{fn}`/`{modifier}`/`{act}`/`{type}`/`{copy_form}` varying; it replaces the former inline share-parameter refusal, so no gallery line or snapshot asserts the old share-refusal wording. `kind_name = "TransferNeedsCopy"`  — a payload at ANY transfer sink that someone else still reaches; `{act}`/`{expr}`/`{type}`/`{reason}`/`{fix}` varying. `kind_name = "HandleChannelArgNeedsBinding"` — the handle-spawn guard (text below); same criterion, `{callee}`/`{expr}` varying. `ConsumedByStore` (`registry/features.toml:1623-1627`) is the fifth template of the family; the consumed-read site is the one consumer of `Consumed`, `ConsumedBySend` and `ConsumedByStore`, selected by consumption cause.
- **`Channel<Number>` entries.** `[[deferred_language_feature]] name = "channel-element-heap-upgrade"` covers `shape` elements and bignum `number` (precision > 34): `substitute` offers the field-wise workaround for `shape` and lists `Number` among the supported types, `why` states that decimal128 crosses as the send-minted cell, `triggers` names `Channel<Player>()` only. No `[[primitive_intrinsic]]` for it (the element type widens; `send`/`receive` are unchanged). `ynz_number_cell_free` is a C-ABI entry that is registry-invisible (compiler-internal glue, carve-out).
- **Still no `[[diagnostic_template]]` for the runtime messages.** The channel-closed text is a RUNTIME error-value message emitted per op in codegen (`closed_msg`), not a `DiagnosticKind` compile diagnostic; the template kind is for reusable compile-time diagnostics. Decided: no template for them.
- **No new keyword, banned word, or type constant.**

### Teaching text (Golden Rule 3)

Runtime error carried by the typed value on **`send()` after close** (the common cause of a closed send is a `close()`, so the text says so rather than describing a receiver as "gone"):

> **WHAT**: This channel is closed — `close()` was called on it, so no new values can go in.
> **WHAT INSTEAD**: Send everything before calling `close()`, or bind the result — `let sent = wire.send(value)` — and check `sent.failed()` to stop producing when it fails.
> **WHY**: `close()` is the signal that says "nothing more is coming" so the receiving side can stop waiting. A value sent after that signal would arrive after the receiver already decided the stream ended, so the send is refused rather than silently lost.

**`receive()` after close-and-drain has no message — it returns `none`.** There is no error text because there is no error: `none` is the same value every `Maybe<T>` in the language uses for "nothing here," and the consumer reads it with the `.exists()` / `.value` / `.or()` forms it already knows. The teaching happens in [`REF-concurrency.md`](../../reference/REF-concurrency.md) "Closing a channel" and in the demo's consumer loop, not in a runtime string.

The one-line runtime message on send-after-close (what the typed value's `.message` reads, and what an unhandled error prints) — kept short because the call trace already names the site:

- send: `The channel is closed — close() was called, so this value cannot be delivered. Check .failed() on the send, or send everything before close().`

**The three TRANSFER diagnostics — `ConsumedBySend`, `ParamNeedsGive`, `TransferNeedsCopy` — have ONE home: [`IMP-ownership.md`](IMP-ownership.md) "Teaching text (Golden Rule 3; four diagnostics, one emit site)".** They fire at every transfer sink (a channel send is one of them), so their text lives with the sink-neutral rule, not here. `ConsumedBySend` and `ParamNeedsGive` carry one slot each beyond the basic form (`{via}` for a class-mate read; the chain form of `{act}`), and `TransferNeedsCopy` has a `{reason}` slot that names exactly who still holds the value. The cannot-give-const refusal takes its WHAT-INSTEAD from the sink (`check_transfer`, `check.rs:8402-8430`), and the send sink supplies `Send a copy instead: {channel}.send({name}.copy()).` — the "declare it with `let`" advice is wrong for a send, where the caller keeping the value is the whole point. The share-cannot-be-given refusal is the `share` instance of `ParamNeedsGive`. `.copy()` is real for both element kinds the rule covers once `map`'s ships (above).

The channel-specific worked example the gallery renders (`ConsumedBySend` on a send followed by a read):

```ynz
let rows: Array<Int> = [1, 2, 3]
let sent = wire.send(rows)
print(rows.count())
// COMPILE ERROR: `rows` was sent into `wire` and cannot be used here — `send()` gave it away.
//   If you still need `rows` after sending it, send a copy instead: `wire.send(rows.copy())`.
//   If you only need it before the send, put this line above the `send()`.
//   Why: a channel hands the value to whichever task receives it, and that task may already
//   be reading or changing it by the time this line runs. If both sides kept the same value,
//   two tasks could change it at once and neither would know. So send() gives `rows` away,
//   and the compiler refuses to build any line that reads it afterward. Nothing happens at
//   runtime — `rows` is not cleared or set to none; the program simply does not compile until
//   this read is placed above the send() or the send takes a copy.
```

With `give rows` declared on `producer` (the program under "Ownership must flow through the call"), `entrypoint`'s `print(rows.count())` is the existing use-after-give error at the consumed-read site — the parent's binding was consumed by `wait producer(wire, rows)` through the one transfer decision, exactly as if `rows` had been given to any other `give` parameter; without `give`, `producer` gets `ParamNeedsGive` on its send line.

**New compile-time diagnostic — handle-spawn channel must be a binding** (`HandleChannelArgNeedsBinding`; fires at the handle-form spawn, `check.rs:4619-4636`, when the argument binding the callee's first `Channel<T>` parameter is not a plain identifier; `{callee}` is the spawned function, `{expr}` the offending argument's source text):

> **WHAT**: `{callee}` gets its command channel from `{expr}`, which is not a named binding — nothing outside the task can ever close that channel.
> **WHAT INSTEAD**: Bind the channel first, then spawn: `let commands = {expr}` and `let h = background {callee}(commands, …)`. Call `commands.close()` when you are done sending.
> **WHY**: A task handle can send into its channel (`h.send(value)`) but cannot close it — only the channel binding can. Without a binding, a task waiting on `receive()` can never be told the stream has ended, so it waits forever.

Worked example, for the gallery:

```ynz
let h = background doubler(makeWire())
// COMPILE ERROR: `doubler` gets its command channel from `makeWire()`, which is not a named
//   binding — nothing outside the task can ever close that channel.
//   Bind the channel first, then spawn: `let commands = makeWire()` and
//   `let h = background doubler(commands, …)`. Call `commands.close()` when you are done sending.
//   Why: a task handle can send into its channel (h.send(value)) but cannot close it — only the
//   channel binding can. Without a binding, a task waiting on receive() can never be told the
//   stream has ended, so it waits forever.
```

Existing compile-time diagnostics that `.close()` extends (no new diagnostic class):

- unknown-method WHAT-INSTEAD list, on a CHANNEL receiver, becomes `Available methods: send(value), receive(), close().`, and its WHY gains one clause: `close()` marks the channel finished so a receiver knows when to stop. On a HANDLE receiver the list stays `send(value), receive().` (the two strings are separate: `check.rs:7526`, `:7535`).
- `.close()` with arguments: `` `.close()` takes no arguments, but got {n}. `` / `Call it bare: wire.close()`. / `close() only marks the channel finished — there is nothing to pass in.`

### Cross-references

- [`docs/reference/REF-concurrency.md`](../../reference/REF-concurrency.md) "Channels" and "Closing a channel" — the user-facing spec of what ships here.
- [`IMP-no-function-coloring.md`](IMP-no-function-coloring.md) "Channel/Queue Primitives" — the bounded-by-default half of the channel design; close is the end-of-stream half.
- `crates/ynz-runtime/src/handle.rs` `outbox_tx: Option<mpsc::Sender<..>>` — the shipped precedent this reuses.
- `crates/ynz-runtime/src/runtime.rs` `release_ladder_payload` / `DriveIdentity`; `crates/ynz-runtime/src/channel.rs` `DriveGuard` / `release_taken_value`; `crates/ynz-abi/src/lib.rs` `BG_ARG_KIND_RELEASED`, `HANDLE_RET_KIND_{VALUE,EC}_HEAP_PTR` — the shipped spawn-arg release protocol "Two mechanisms, one rule" builds on (`git log --grep=861fd4d` / `fix/bg-arg-channel-send-uaf`).
- The aliased-container door (`bucket.add(rows)`) — the FOURTH escape door. This design closes its CHANNEL instance (an aliased bg arg sent by its task — `ParamNeedsGive` forces the `give` that consumes the parent's binding); the container instance is closed by the shared owned-copy routine. See "Ownership must flow through the call — What this closes in the aliased-container door".
- History: `git log --grep=m8-p1` (close design), `git log --grep=m8-p4` (build). Invariant: channel-close semantics cannot regress.

### What is settled

In force, with nothing open: the close mechanism, the name, `receive()` → `Maybe<T>`, idempotency, wake-all, in-flight completion, drop-unchanged, the `refuse_closed` collapse, the closed-send free in the runtime, `Option<ChannelElemDrop>`, `HandleChannelArgNeedsBinding` as a hard compile ERROR, the four-field auto-close deferral (`git log --grep=m8-p1`); the transfer rule itself ([`IMP-ownership.md`](IMP-ownership.md) "Transfer — Who Else Holds This Value"), the Auto-Arc topology and beneficial-emission condition, and the `Channel<Number>` copy-through decision with the `transfers_source()` split of `ChannelElemDrop` (`git log --grep=m8-p2`).

---

## Design Divergences (Auto-Parallelization Pass)

Where the shipped auto-parallelization pass is narrower than the concurrency model, each limit names its concrete cost and reversal path. (The heading name is referenced from `crates/ynz-typeck/src/independence.rs` and the `v0_3_m3b_p4_*_sequentializes.ynz` fixtures.)

### Write-effect uses a TYPE-BASED conservative floor — mutable-heap arguments never parallelize

**The model** (`Reads vs Writes — Ownership Does Double Duty`): "the compiler traces through user functions to determine if they contain writes" — independent writes to *different* resources auto-parallelize.

**What the pass does**: the independence analysis treats a call argument as a potential aliased write iff its parameter **type** is a mutable heap reference (`shape`/`array`/`map`/`maybe`/union/`dynamic`). It does **not** attempt to classify per-call-site whether the callee actually mutates the argument. Any suspending call carrying a mutable-heap argument is sequenced against every other statement in the block; only no-argument, primitive-argument, and immutable-`string`-argument suspending calls parallelize.

**Decided: a precise per-form write classification (a name-based AST fixpoint over the call graph) is rejected.** Proving a heap argument read-only needs receiver types and alias tracking, which an AST-walking pass is not; the type-based floor treats a mutable-heap argument as *unconditionally* a potential write, sound however the callee uses it, and the `share`-read-only premise a precise analysis would lean on is itself only partially enforced (see the `share` best-effort section below).

This follows the golden rules directly: **Golden Rule 2 (compile-time soundness — never a silent runtime miscompile) outranks Golden Rule 7 (efficiency-first).** When the two conflict, soundness wins.

**Named cost**: two suspending calls that each take a mutable-heap argument do not overlap, even when both only READ their argument (e.g. two suspending reads of distinct shapes). This forfeits the read-only-mutable-heap-argument overlap. It is a perf miss, never a correctness miss — the floor only ever *adds* sequencing, never introduces a wrong parallel execution. The I/O-overlap headline is unaffected: no-argument, primitive-argument, and immutable-`string`-argument suspending calls (the realistic I/O-fan-out shapes) still parallelize.

**Reversal path**: a real type+alias-aware ownership analysis (receiver types threaded through the analysis + intra-procedural alias tracking) that can PROVE a heap argument is both read-only AND non-aliased re-enables narrowing the floor to permit proven-read mutable-heap arguments to overlap. Until that exists, the floor stands. (The CPU-parallel pass reuses this floor for every pair except two CPU members that both pass the `Reads` proof; "CPU Member Carrier" owns that exception.)

### `share` read-only enforcement is best-effort (transitive teaching error)

**What ships**: typeck rejects mutation of an explicit `share` parameter — direct field/element assignment, mutating collection methods (`.add`/`.set`/...), `share self` receivers, passing a `share` argument to an explicit `lend`/`give` position, and the common transitive case (`fa(share x) { helper(x) }` where `helper` mutates) via the `effective_ownership` fixpoint.

**Known-incomplete (deferred to a real ownership analysis)**: forms a name-based analysis cannot see also escape the *transitive* `share` check — a mutation through a field/index of the `share` param via a bare callee, a builtin mutator shadowed by a same-named user function, and a local `let`-alias of the `share` param. These are **missed compile-errors, not miscompiles** — the program still runs soundly (the type-based floor sequentializes regardless), it simply doesn't receive the teaching diagnostic. The `share`-enforcement completeness is decoupled from auto-parallel soundness on purpose: soundness is the floor's job (complete); the `share` error is a teaching aid (best-effort). **Reversal path**: the same type+alias-aware ownership analysis closes both at once.

---

## Runtime Implementation (Internal — Developer Never Sees This)

Thread pool sized to CPU cores. I/O operations use the OS event system (epoll/kqueue/IOCP). The compiler's dependency graph determines scheduling. Developers never configure or think about any of this.
