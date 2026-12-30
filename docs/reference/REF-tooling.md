---
name: "REF-tooling"
description: "The ynz CLI builds, runs, formats and watches your code."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Tooling

The `ynz` CLI builds, runs, formats and watches your code. Every command takes a single `.ynz` file or a project folder. A project folder needs a `yinz.toml`.

---

## Building

`ynz build` compiles your code into a native program.

```text
ynz build entrypoint.ynz    // compile one file into a native program
ynz build .                 // compile the project in this folder
```

The compiled program lands next to the source file (one file) or in the project folder (project). When the build works, `ynz build` prints `Build succeeded:` and the path of the program.

| Flag | What it does |
|------|--------------|
| `--no-optimize` | Skips the optimizer for a faster build. The program behaves the same, but runs slower. |
| `--emit-ir` | Also writes the generated LLVM code next to the program, as `<program>.ll`. |
| `--release` | Builds the program you give to other people. See [Release builds](#release-builds). |
| `--json` | Checks your code and prints each compiler message as one JSON object per line, for editors and other tools. It does not produce a program. |

`ynz build` exits with `0` on success, `1` when your code has an error, and `2` when something outside your code fails, such as a missing linker.

---

## Running

`ynz run` builds your code and runs it in one step.

```text
ynz run entrypoint.ynz    // compile, run, then delete the program
ynz run .                 // the same for a project
```

| Flag | What it does |
|------|--------------|
| `--keep` | Keeps the compiled program after it exits. |
| `--emit-ir` | Writes the generated LLVM code, as in `ynz build`. |
| `--release` | Builds the release program and runs it. See [Release builds](#release-builds). |
| `--reveal-sensitive` | Prints `sensitive` values in plain text instead of `[REDACTED]`. See [Sensitive Values](REF-sensitive.md). |

`ynz run` returns your program's exit code to your shell.

---

## Release builds

`--release` builds the program you give to other people. It works with `ynz build` and `ynz run`.

```text
ynz build entrypoint.ynz --release    // make the release program
ynz run entrypoint.ynz --release      // make it and run it
```

A release program differs from a normal one in four ways:

- It is much smaller, because debug information and unused parts are left out.
- It never prints `sensitive` values in plain text. Setting `YNZ_REVEAL_SENSITIVE` does nothing to it.
- It ignores the settings that exist only for testing Yinz itself: `YNZ_ALLOC_COUNTER`, `YNZ_ALLOC_COUNTER_OUTPUT`, `YNZ_SKIP_RECURSION_DROP`, `YNZ_WORKER_THREADS` and `YNZ_SHUTDOWN_TIMEOUT_MS`.
- When the computer gives it no random number at the start, it stops and says why. A normal program carries on.

`ynz build --release` prints warnings but no `SUGGESTION:` lines. Suggestions are advice for you while you edit, and a release build is the last step, so it keeps its output to what needs fixing. The editor still shows them, and `--json` still lists them.

A release program runs at the same speed as a normal one. A normal build is already fast, so `--release` adds no extra speed-ups.

Four flags are only for working on your program, so `--release` refuses them: `--reveal-sensitive`, `--emit-ir`, `--no-optimize` and `--no-auto-parallel`. Each one gets a message that says what to do instead. The command exits with `2` and builds nothing.

---

## Watch mode

`ynz watch` rebuilds your project every time you save a file.

```text
ynz watch .             // rebuild and re-run when you save a file
ynz watch --check .     // rebuild only; do not run the program
```

When you save a file, the compiler rebuilds the project and runs the new program.

| Flag | What it does |
|------|--------------|
| `--check` | Builds but does not run the program. Exits with `1` if the first build fails. |
| `--json` | Prints watch events as one JSON object per line. |
| `--no-clear` | Does not clear the terminal between rebuilds. |

Stop watching with Ctrl+C.

---

## Formatting

`ynz fmt` rewrites your files in the standard Yinz style.

```text
ynz fmt entrypoint.ynz    // rewrite one file in the standard style
ynz fmt --all .           // format every .ynz file in the project
ynz fmt --check entrypoint.ynz    // change nothing; exit with 1 if the file would change
ynz fmt --all --check .   // the same check for every .ynz file in the project
ynz fmt --stdin           // read code on standard input, print the formatted code
```
