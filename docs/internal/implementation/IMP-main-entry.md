---
name: "IMP-main-entry"
description: "Design decisions for the Yinz program entry point — why the function is always named 'entrypoint', flexible entry file naming via yinz.toml, and how CLI arguments and errors flow through it."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Main Function — Design Decisions

User spec: [`docs/reference/REF-main.md`](../../reference/REF-main.md)

---

## Function Name Always `entrypoint`, File Name Flexible

The entry function is always `entrypoint`. The entry file is configured in `yinz.toml`.

**Why `entrypoint` over `main`**: `main` is C folklore — you know it means the entry point only because you've been taught it. `entrypoint` is plain English; a developer who's never seen a compiled language immediately understands what the function is. Rule 4 (self-documenting syntax) and Rule 5 (human-readable over jargon) both push in this direction, and Rule 13 (fast to type) is met because the extra characters earn their keep the same way `function` over `fn` does. Rule 12 (most intuitive syntax) is the competing rule, and the lower-numbered rules win.

**Why the file name is flexible**: Developers organize projects differently. A web server might be `server.ynz`. A CLI tool might be `app.ynz`. Forcing `entrypoint.ynz` is arbitrary. The `entry` field in `yinz.toml` gives flexibility without giving up the fixed function name convention. The canonical default in docs and examples is `entrypoint.ynz` — self-documenting at a glance.

---

## CLI Arguments from stdlib, Not Parameters

`entrypoint()` takes no parameters. Arguments come from the standard library's CLI module (`cli.args()`, `cli.flag()`, `cli.option()`), whose design is in `SCRATCH-stdlib-cli.md`. The module has no registry entry, so a program that uses it does not build.

```ynz
function entrypoint() -> Nothing {
  let args = cli.args()                    // all arguments → Array<String>
  let verbose = cli.flag(`verbose`)        // --verbose flag → Boolean
  let port = cli.option(`port`, `3000`)    // --port option → String with default
}
```

**Why**: C's `main(int argc, char* argv[])` is famously ugly. Different languages have invented different conventions. Using the standard library keeps the signature clean (`function entrypoint() -> Nothing`), puts argument parsing where it belongs (the CLI module), and is consistent with how everything else in the language works — dot methods, autocomplete-discoverable.

---

## `entrypoint` Always Returns `Nothing` and Carries No `errors`

`function entrypoint() -> Nothing` is the signature. Declaring `-> Nothing errors` is a compile error that says to change the return type to `Nothing`. A call inside `entrypoint` that can fail is handled there (`.or(default)`, or the other ways in `REF-errors.md`).

**Why**: `entrypoint` is where the program starts; it runs and exits and returns nothing to a caller, so there is no caller to pass an error up to. Top-level error behavior (the default handler prints the trace and exits 1, and a custom handler) is in `IMP-errors.md`.

---

## Exit Codes

Normal completion exits with code 0. The exit code comes from the standard library (`process.exit(1)` in the design in `SCRATCH-open-questions.md`), not from a return value of `entrypoint()`: returning a code would make the signature `-> Int` and conflict with `-> Nothing`.

---

## Kernel Mode and Compile Cost

The type checker has no `--kernel` branch for `entrypoint`, so it is checked the same way in every mode (`IMP-no-runtime-mode.md`). Checking it is one lookup of the function's signature in the cached per-file check.
