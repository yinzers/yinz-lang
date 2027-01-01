---
name: "IMP-errors"
description: "Design rationale for Yinz's 'errors' keyword-based error handling (no try/catch, no Result types) and its auto-propagation rules."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Error Handling — Design Decisions

User spec: [`docs/reference/REF-errors.md`](../../reference/REF-errors.md)

---

## `errors` Keyword — No try/catch, No Result Types

No try/catch. No Result types. No `?` operator. Functions that can fail declare `errors` after their return type. Auto-propagation in `errors` functions. Compile-time enforcement in non-errors functions, a dropped result included (see "An Ignored Failure Does Not Compile").

Decided: try/catch, Result types and the `?` operator rejected.

**Why `errors` works**: Keeps the contract at the function boundary with zero boilerplate inside `errors` functions. Auto-propagation handles the common case (let failures cascade to the caller). Explicit handling is required when the function doesn't auto-propagate, enforced at compile time.

**`Maybe` vs `errors`**: Distinct concepts. `Maybe<T>` = value might not exist (absence, not failure). `-> T errors` = function might fail (failure with a message and call trace). A function can have both: `-> Maybe<User> errors` means "might fail AND might not find a user." The three words around absence stay three ideas (`Maybe<T>`, `none`, `Nothing`); see [`IMP-maybe.md`](IMP-maybe.md) "Three ideas, three words".

---

## An Ignored Failure Does Not Compile

A failure is handled, passed up to the caller, or given a fallback. It is never dropped. Golden Rule 2: "No silent runtime failure."

| Where the call sits | A call to an `errors` function whose result is… | What happens |
|---|---|---|
| Plain function | checked (`.failed()`) or given a fallback (`.or(default)`) | compiles |
| Plain function | a bare statement, or bound by a `let` that is never read | **compile error** |
| `errors` function | a bare statement | the failure goes up to the caller |
| `errors` function | bound by a `let` that is never read | **compile error**: no later use exists to carry the failure up |

The error follows the three-part teaching format and names the three ways to handle the failure: mark the function `errors`, give a fallback, or check `.failed()`.

A failure the caller knowingly drops, such as a `send` to a channel that may be closed, is written with `ignoreFailure` (approved by Chief; its exact form belongs to the replacement design for `errors`, #4731).

**Cost:** compile time only. One check per function body, incremental per function through the same flow facts as `.failed()`. No runtime part, so it works in `--kernel`. The emitted code does not change. A `Maybe` result left unread stays legal: absence is a normal outcome, not a failure.

---

## Auto-Propagation

Inside an `errors` function, calls to other `errors` functions return the error-capable form. The compiler decides whether to **auto-propagate** or **let the user handle the error** based on how the variable is used further down the function.

**The rule:**
- If the user calls `.failed()`, `.message`, or other error-inspection methods on the variable BEFORE using the success value, auto-propagation is suppressed for that variable: the user has taken responsibility.
- If the user uses the success value (passes it to another function, reads a field, calls a function on it via UFCS) WITHOUT first checking the error state, the compiler inserts auto-propagation at that point, and from there forward the variable is its success type.

**Examples:**

```ynz
// Happy path — auto-propagation, error-capable type invisible
function loadConfig() -> Config errors {
  let raw = readFile(`config.txt`)           // raw briefly: String errors-capable
  let parsed = parseConfig(raw)              // ← first use of success value
                                             //   compiler auto-propagates raw here
                                             //   from this point: raw is plain String
  return parsed
}

// Explicit handling — user opts in by checking first
function loadConfigWithLog() -> Config errors {
  let raw = readFile(`config.txt`)
  if (raw.failed()) {                        // ← check first
    log.warn(`config missing: ${raw.message}`)
    return Config.default()
  }
  return parseConfig(raw)                    // raw is a plain String after the if
}
```

**Compile error when ordering is wrong.** A `.failed()` check that comes after the success value was used is a compile error ("check-after-use"), because the variable is already its success type:

```ynz
function loadConfig() -> Config errors {
  let raw = readFile(`config.txt`)
  let parsed = parseConfig(raw)              // raw auto-propagated here
  if (raw.failed()) { ... }                  // ← compile error
}
// ERROR: raw was auto-propagated on line 3 (parseConfig(raw)).
//        After auto-propagation, raw is a plain String and no
//        longer has .failed(). To handle the error before propagating,
//        move the .failed() check above the parseConfig() call.
```

**Decided: the hybrid (lazy under the hood, eager in feel).** Auto-propagation happens by default, and you can opt out by checking first; pure eager propagation and pure lazy error-capable variables are rejected.

**Mechanism:** the same machinery the type checker uses for `Maybe<T>` (after `if (item.exists())`, `item` is a plain `T`); see [`IMP-narrowing.md`](IMP-narrowing.md).

**Same method set everywhere:** `.failed()`, `.message`, `.or(default)` work both inside and outside `errors` functions. One mental model, two contexts. The compiler picks behavior based on what the user wrote, not based on where they wrote it.

---

## Error Object Shape

When an error propagates to the top, it carries:

- `.message` — human-readable description (String)
- `.suggestions` — array of human-readable next steps (Array<String>, may be empty)
- `.trace` — call path as structured data (`Array<Frame>`)
- `.source` — a `SourceLoc` value (`{ file: String, line: Maybe<Int> }`) of the originating failure

`suggestions` is part of the base shape because the teaching-compiler philosophy applies at runtime too — not just compile time. An error that can tell you what to do next is better than one that just tells you what went wrong. Stdlib modules are expected to populate suggestions where the cause is known. User-defined errors may leave it empty.

---

## Frame Shape

```ynz
shape Frame {
  file: String
  line: Maybe<Int>
  function: String
}
```

**`line` is `Maybe<Int>`** — real frames carry a one-based positive Int; the truncation-sentinel frame uses `none` to avoid a magic-number sentinel. ONE-BASED: matches compiler diagnostic line numbering exactly. Tools integrating with `.trace` must treat this as one-based; convert to zero-based at the tool boundary (e.g., LSP) rather than in the Frame value.

**Truncation sentinel**: when the frame stack overflows 1024 entries, an additional sentinel Frame is appended: `Frame { file: "<trace truncated at depth 1024>", line: none, function: "<...>" }`. The real frames before it are still present and useful.

---

## SourceLoc Shape

```ynz
shape SourceLoc {
  file: String
  line: Maybe<Int>
}
```

`SourceLoc` answers "where did this specific failure originate" — the leaf call site. `Frame` (with its additional `function` field) answers "who was in the call chain." They're distinct because `.source` is a single origin point; `.trace[0..N]` is the full path. `.source` doesn't carry a function name because that context is already available as `.trace[0].function` (the outermost frame's function).

---

## Frame Stack Mechanism

**Thread-local `Array<Frame>` capped at 1024 frames.**

At the start of every `errors` function body: `ynz_frame_push(file, line, function_name)`.
Before every return path (success or early return): `ynz_frame_pop()`.
At `ynz_error_new()`: snapshot the current thread-local frame stack into the error's `.trace` array.

Auto-propagation re-uses the snapshot — no re-capture at each propagation site. The error carries the trace from where it was created.

**Overflow behavior:** the stack keeps the first 1024 frames and drops every push past that. When the error surfaces, a sentinel Frame with `line: none` is appended after the kept frames to mark the truncation point, so the truncation is never silent.

**Trace capture is emitted by the compiler, not read from the system unwinder.** Each `errors` function entry calls `ynz_frame_push` with its file, line and function as static strings, and every return path calls `ynz_frame_pop`. This keeps the trace independent of the system unwinder ABI.

**LLVM IR representation of Frame:** `{ file: *u8, line: { tag: i8, padding: 7 bytes, value: i64 }, function: *u8 }` = 32 bytes total (16-byte aligned). The line uses the existing `Maybe<Int>` lowering `{ tag: i8, padding: 7 bytes, value: i64 }`, with no new representation.

**Kernel:** the frame stack is a thread-local list in `ynz-runtime` and each error snapshot allocates on the heap, so the trace needs the runtime. Whether `--kernel` builds keep `errors` traces is not specified.

**Cost:** one thread-local push and pop per call of an `errors` function, and one heap allocation of the frame snapshot per error created. A Rust `Result` needs neither, so this costs more than the Rust baseline.

---

## `.message` Access Guard (Safety Invariant)

`.message` (and `.suggestions`, `.trace`, `.source`) access requires the binding to be known as failed — i.e., inside the true-branch of an `if (x.failed())` check, or after an early-return on `not x.failed()`. Direct `err.message` without that check is a compile error.

This uses the same flow rules as `Maybe<T>`, with an "errors-capable" fact beside `Maybe<T>`'s exists-fact. See [`docs/internal/implementation/IMP-narrowing.md`](IMP-narrowing.md) for the rows.

---

## Typed Stdlib Errors

Stdlib modules define their own error shapes with domain-specific fields — not just string messages. Callers read the error's fields to handle specific failure modes. No string parsing, no try/catch, no guessing.

Example from the db module:

```
shape DatabaseError {
    summary: String             // short human-readable description
    suggestions: Array<String>  // what to do about it
    code: Maybe<String>         // raw driver error code (e.g. Postgres "23505")
    query: Maybe<String>        // sanitized query that failed
    detail: Maybe<String>       // full driver-level message
}
```

The principle: a caller receiving a `DatabaseError` can switch on `.code`, read `.summary`, display `.suggestions` — all without parsing a string. The error is data, not a message.

Every stdlib module that uses `errors` should define a typed error for its domain. The base error fields (`.message`, `.suggestions`, `.trace`, `.source`) are always present. Domain-specific fields are additive.

This is the runtime equivalent of the compiler's WHAT/WHAT-INSTEAD/WHY diagnostic format — applied to errors that happen while the program is running.

---

## What the `errors` Keyword Must Support

- The base error shape above (`message`, `suggestions`, `trace`, `source`) is the foundation the `errors` keyword surfaces to callers via `.message`, `.suggestions` and the rest.
- Typed stdlib errors (like `DatabaseError`) are additive on top of the base: the `errors` keyword supports domain-specific error shapes, not one generic shape. [`SCRATCH-stdlib-database.md`](../scratchpad/SCRATCH-stdlib-database.md) ("Structured Runtime Errors") is the first concrete example.
