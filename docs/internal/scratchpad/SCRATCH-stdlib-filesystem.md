---
name: "SCRATCH-stdlib-filesystem"
description: "Early scratchpad ideas for a future stdlib file-system module covering file read/write/append and directory operations, all using the errors system."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Standard Library — File System

---

## File Operations

All file operations use the `errors` system.

```
let content = file.read(`data.txt`)                      // -> String errors
let lines = file.readLines(`data.txt`)                   // -> Array<String> errors (loads all lines)
let lazyLines = file.lines(`data.txt`)                   // -> Iterable<String> errors (lazy — one line at a time)
let bytes = file.readBytes(`image.png`)                  // -> Array<Byte> errors

file.write(`output.txt`, content)                        // -> Nothing errors
file.appendLine(`log.txt`, `new entry`)                  // -> Nothing errors

if (file.exists(`config.ynz`)) { ... }
let size = file.size(`data.txt`)                         // -> Int errors
let modified = file.lastModified(`data.txt`)             // -> Date errors
```

---

## Directory Operations

```
let files = directory.list(`/path/to/dir`)               // -> Array<String> errors
directory.create(`/path/to/new`)                         // -> Nothing errors
directory.delete(`/path/to/old`)                         // -> Nothing errors
```

---

## Path Utilities

```
let full = path.join(`src`, `utils`, `helpers.ynz`)
let ext = path.extension(`photo.jpg`)                    // `jpg`
let name = path.filename(`/app/src/entrypoint.ynz`)            // `entrypoint.ynz`
let dir = path.directory(`/app/src/entrypoint.ynz`)            // `/app/src`
```

---

## Expansion Candidates

- File watching (notify on changes)
- Temp file/directory creation with auto-cleanup
- File locking
- Streaming reads/writes for large files
- Glob pattern matching
- File permissions management
- Symlink support
- Archive support (zip, tar, gzip)
- File copy/move helpers

---

## Performance — I/O backend

File functions are ordinary functions, and the compiler inserts the suspension points (`IMP-no-function-coloring.md`). The runtime's file-I/O path must use the fastest kernel syscall layer per target, not the default blocking worker pool:

- **Linux: `io_uring`.** `tokio::fs` defaults to a blocking worker pool (each file op ties up a pool worker for the syscall), which is correct but slower. `io_uring` submits I/O to the kernel through a shared ring buffer with no per-op handoff and batched submission and completion: materially fewer syscalls and no worker per in-flight op. The runtime should detect kernel support (`io_uring` 5.1 or newer, mature from 5.11) and use it as the default backend for file (and network) I/O, falling back to the worker pool only on older kernels or unsupported targets. Reference: `tokio-uring`, or a direct `io_uring` binding in `libynz_rt`.
- **macOS / BSD: `kqueue`; Windows: IOCP.** The platform-native completion mechanisms, same principle (no worker per op).
- **SIMD UTF-8 validation on read.** Already required by the SIMD bullet of [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md) (validate decoded bytes via `simdutf` or equivalent, about 0.7 cycles per byte against about 8 scalar).

The task model (stackless state machines) is already optimal; `io_uring` makes the syscall layer under it optimal too.
