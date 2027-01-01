---
name: "IMP-sensitive"
description: "Design decisions for the sensitive type modifier used to mark secret values (e.g. sensitive string), env.get() defaulting to sensitive, and automatic redaction across all output paths."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Sensitive Values — Design Decisions

User spec: [`docs/reference/REF-sensitive.md`](../../reference/REF-sensitive.md)

---

## `sensitive` as a Type Modifier, Not a Wrapper Type

`sensitive String` is a modifier on an existing type, like `Maybe`. Not a wrapper type like `Secret<String>`.

**Why**: `Maybe<T>` established the idea of a built-in type modifier in the language — a keyword that changes an existing type's meaning without a wrapper shape. `sensitive String` follows that same idea, with its own bare-prefix syntax (`sensitive T`, no angle brackets — unlike `Maybe<T>`'s generic-style brackets) — readable, composable, consistent. A `Secret<String>` wrapper would need its own syntax to reach the string, instead of the intuitive `.reveal()`.

---

## `env.get()` Returns `sensitive String` by Default

Environment variables are the primary source of secrets. Making `env.get()` return `sensitive String` automatically means developers don't have to remember to annotate secrets — the safe path is the default path.

**Why this matters**: The most common security mistake is not intentionally logging secrets — it's accidentally including them in debug output, error messages, or log statements. Making accidental exposure impossible by default is better than making it possible but documented as bad practice.

---

## Auto-Redaction Everywhere

Print, log, string interpolation, type default representation — sensitive values are redacted in all output paths without any developer action.

**Why all output paths**: Developers log things for debugging. If only some output paths redact, developers will accidentally find a path that doesn't. Comprehensive redaction closes all the gaps.

---

## `.reveal()` is Explicit and IDE-Warned

Getting the raw value requires calling `.reveal()`, which is clearly named and produces an IDE warning when used in output contexts.

An explicit action plus a warning on suspicious usage catches a leak at the point of error; the plain string is never returned silently.

---

## String Operations Keep the Result Sensitive

String operations on sensitive values return sensitive values. Non-string extractions (`.length`, `.exists()`) return regular types.

**Why**: A developer might think `key.toUpper()` produces a regular string. It doesn't — the uppercased key is just as secret as the original. Keeping the result sensitive prevents leaks through a series of string operations.

**Why `.length` is not sensitive**: The length of a password or API key is not a secret. Treating it as sensitive would break common patterns like checking if an env var was set at all.

---

## `--reveal-sensitive` Flag Stripped from Release Builds

The development debugging flag is unavailable in release binaries: `ynz run --release --reveal-sensitive` is refused, and a release program calls an entry point that always redacts and never reads `YNZ_REVEAL_SENSITIVE` ([`IMP-release-mode.md`](IMP-release-mode.md)).

**Why**: A flag that reveals all secrets cannot exist in production. Leaving it out at compile time makes it impossible to accidentally enable it — not just undocumented or discouraged. The compiler enforces the security boundary.

---

## Error Messages Auto-Redacted

If an errors-system error message would contain a sensitive value (like a database URL), it's redacted automatically.

**Why**: Error messages end up in log files, monitoring dashboards, Slack alerts, and bug reports. All of these are potential leak surfaces. Auto-redaction in error messages closes the gap that developers often miss.
