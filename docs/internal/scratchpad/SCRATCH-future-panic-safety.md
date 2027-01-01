---
name: "SCRATCH-future-panic-safety"
description: "Design notes locking Yinz's panic-safety model: no try/catch, task-isolated panics that reach a supervisor, distinct from the errors keyword's known/recoverable failure path. Only the supervisor side is unbuilt."
tags:
  - "yinz-compiler"
created_at: "2026-05-14"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Panic Safety — No Try/Catch, Task-Isolated Panics

**Status**: Locked. **Built**: a runtime error in a `background` task ends only that task, releases what it held and reaches the handle's `receive()`. Its homes are [`IMP-concurrency.md`](../implementation/IMP-concurrency.md) "Runtime Errors Inside Tasks" (including a runtime error outside every task), [`IMP-ownership.md`](../implementation/IMP-ownership.md) "A failed task releases its values" and [`REF-errors.md`](../../reference/REF-errors.md) "A runtime error inside a task". **Not built**: everything below on supervisors (`onPanic`, `onError`, `supervise.*`) and on the structured stderr event and `process.diagnostics()`.

User spec target: [`docs/reference/REF-errors.md`](../../reference/REF-errors.md) (already documents the `errors` keyword; this design adds the panic side).

The code blocks below are sketches of unbuilt syntax. They do not build today, so none is tagged `ynz`.

---

## The Decision

Yinz has two failure mechanisms, and **NEITHER uses try/catch** (no `try`, `catch` or `recover` syntax in any form):

1. **Errors** — KNOWN failure modes the caller MUST handle. Declared in function signatures with the `errors` keyword. Auto-propagate up the call stack until handled. User view: [`REF-errors.md`](../../reference/REF-errors.md).
2. **Panics** — UNKNOWN/unexpected failures (bugs, broken assumptions). NOT declared in signatures. Auto-isolate to the `background` task they happen in (built); a task supervisor that receives them is not built.

No mutex poisoning. Cleanup happens via the release plan during stack unwind (built). Supervisor pattern at the task boundary handles recovery (not built).

---

## The Distinction — Errors vs Panics

The distinction is **intent and recoverability**, not "known vs unknown".

- **Errors** are expected and recoverable: the caller has a choice (use a default, retry, fail the request). The function signature DECLARES them with `errors`, and the caller MUST handle them or let them flow up. To handle one specific error, the caller uses `is` on the error kind.
- **Panics** are unexpected and unrecoverable in scope: they indicate a BUG. An explicit `panic(...)` call, a division by zero and reaching unreachable code all panic. Panics are NOT in function signatures. They represent "the program reached a state where its assumptions are broken." The caller has no good recovery — recovery requires fresh state.

---

## How recovery works without try/catch

For ERRORS: the `errors` keyword, auto-propagation, and `is` to handle a specific error.

For PANICS: **task isolation via `background`** + **supervisor pattern** + **automatic resource cleanup**. Task isolation and cleanup are built (see Status).

### Supervisor pattern (no try/catch needed)

Patterns from Erlang/BEAM and BullMQ. The parent of a `background` task gets notified on child panic (not built; today the handle's `receive()` carries the failure). Sketch (does not build today):

```text
let task = background processOrder(order)
task.onPanic((panicInfo: Panic) => {
  log.error(`order processing crashed: ${panicInfo.message}`)
  metrics.bump(`order.panic`)
  // task is already dead; we just observed and logged
})

// OR: use stdlib supervisor helpers
supervise.alwaysRestart(processOrders, onPanic: (panicInfo) => log.error(panicInfo))
// see docs/internal/scratchpad/SCRATCH-future-supervisor.md for the full API
```

The supervisor doesn't "catch" the panic — the panic has already killed the task. The supervisor is notified AFTER cleanup (the order the runtime already follows) and decides what to do next (log, restart, escalate, ignore).

---

## Background Task Error Observability — Never Silent

A `background` task can fail in two ways: it can panic (covered above) OR it can return an error from its `errors` signature. The panic case is handled by supervisor + `onPanic`. The errors case needs its own contract: a fire-and-forget task that hits an error must never lose it silently.

### The Yinz contract

When a `background` task's body returns an error (or the task panics), the runtime ALWAYS does ONE of these — never silent. Built today: item 1 for a runtime error, through `receive()`, and the `RUNTIME ERROR` text on stderr for a task with no handle (see Status for the homes). Not built: `waitForResult()`, `failed()` on the handle, `onPanic`/`onError`, and the structured event of item 3.

1. **The handle is observed**: if the spawning code retains the `background` handle and reads from it (`task.waitForResult()`, `task.failed()`, etc.), the error/panic is delivered to that observer normally.

2. **The handle is dropped (fire-and-forget) AND a supervisor is attached**: `onPanic` fires for panics; an analogous `onError` fires for errors. The supervisor decides what to do (log, restart, escalate).

3. **The handle is dropped AND no supervisor is attached**: the runtime emits a structured event to stderr by default. The output format default is plaintext when stderr is a TTY, JSON when stderr is non-TTY (piped to a file, container logs, etc.). The `log` module adopts the same convention when it is built. Event includes: task ID, spawn site (file + line), error message, full trace. This is the "never silent" floor — even maximally lazy code that does `background doThing()` and forgets about it gets the error logged.

The default behavior (always log to stderr, no reconfiguration) is hardcoded. Not built: programmatic reconfiguration of the handler, `process.setBackgroundErrorHandler(...)`, and a `process.diagnostics()` query API. They would join the `process` module. They may only REDIRECT where the events go, never SILENCE them; the runtime tracks the error count internally either way.

### Step-by-step pattern (no method chaining)

Per Golden Rule 9 (no method chaining), background error handling uses step-by-step syntax. Sketch (does not build today):

```text
// Fire-and-forget — error logged to stderr by default
background processOrder(order)

// Observed result — caller reads explicitly
let task = background processOrder(order)
let result = task.waitForResult()       // blocks until done; returns T errors
if (result.failed()) {
  log.warn(`order failed: ${result.message}`)
}

// Supervised — onPanic and onError attached as separate calls, not chained
let task = background processOrder(order)
task.onPanic((panicInfo) => log.error(`panic: ${panicInfo.message}`))
task.onError((failure) => log.warn(`error: ${failure.message}`))

// OR via stdlib supervisor helpers (see docs/internal/scratchpad/SCRATCH-future-supervisor.md)
supervise.alwaysRestart(processOrder, onError: (failure) => log.warn(failure))
```

Never chain `.onError(...)` onto a `background` call: that violates Golden Rule 9. Always assign to a handle, then attach handlers as separate statements.

Default for a dropped handle: log to stderr. Production observability (Datadog, Splunk, Loki) picks it up via stderr ingestion, and a single failed job does not take down the process.

### Implementation note

The runtime tracks a map from spawn site to error count per process. Each `background` call records its spawn site (file + line) when it returns an unobserved error. `process.diagnostics()` exposes this for monitoring tools. The map is bounded — old entries get evicted with their counts rolled into a "long-tail" bucket — to prevent the diagnostics table itself from leaking memory.

---

## NO mutex poisoning

Yinz does not mark a lock "poisoned" when a task panics while holding it. Reasoning:

- Drop-on-scope-exit ALREADY releases the lock cleanly when the task panics.
- The locked data MIGHT be in a half-updated state, but that's a logic bug the programmer should fix, not a runtime safety mechanism. We trust the programmer to make state changes atomic (one full update under one lock acquire).
- Lints and IDE hints encourage atomic update patterns. Compile-time analysis can warn on multi-step update patterns inside locks.

Programs that need "did the previous holder die mid-update?" semantics can build it explicitly with a status flag — they're rare enough not to be the default.

---

## What about main()? — External orchestration

A runtime error in `entrypoint` (or in any code path NOT inside a `background` task) terminates the process (built; see "Runtime Errors Inside Tasks" in [`IMP-concurrency.md`](../implementation/IMP-concurrency.md)).

**Restart is NOT a language responsibility.** External orchestration (Docker, systemd, k8s, PM2, your own supervisor script) handles process restart, because a restart inside the crashed process reuses its possibly corrupt memory, and only orchestrators know the right policy (restart now, back off, or alert and stay down).

For the supervisor pattern WITHIN a process, see [`docs/internal/scratchpad/SCRATCH-future-supervisor.md`](SCRATCH-future-supervisor.md).

---

## Implementation notes

- Supervisor notification: each `background` task has a handle the parent can attach `onPanic` to. Panic notifications go through the channel/queue primitives the stdlib provides.
- Performance: panic itself is slow (stack unwind isn't free). Normal control flow has zero overhead — no `try/catch` infrastructure that costs even for non-panicking code.

Still to state for the supervisor work: its costs, what it needs at runtime, and whether it works in the no-runtime `--kernel` mode.

---

## Cross-references

- [`docs/reference/REF-errors.md`](../../reference/REF-errors.md) (user spec for the `errors` keyword)
- [`docs/internal/implementation/IMP-errors.md`](../implementation/IMP-errors.md) (design rationale for `errors`-keyword auto-propagation, why no try/catch)
- [`docs/internal/implementation/IMP-no-function-coloring.md`](../implementation/IMP-no-function-coloring.md) (the `background` keyword + scheduler)
- [`docs/internal/scratchpad/SCRATCH-future-supervisor.md`](SCRATCH-future-supervisor.md) (stdlib supervisor helpers)
- [`docs/internal/implementation/IMP-ownership.md`](../implementation/IMP-ownership.md) (drop-on-scope-exit cleanup during unwind)
