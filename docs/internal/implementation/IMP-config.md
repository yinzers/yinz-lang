---
name: "IMP-config"
description: "Design rationale for Yinz project configuration: yinz.toml and the choice of TOML."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Configuration — Design Decisions

User spec: [`docs/reference/REF-config.md`](../../reference/REF-config.md)

---

## Project Config Is `yinz.toml`

`yinz.toml` holds project metadata, dependencies and build settings. These are compile-time values, so they live in a file and not in code.

| What | Where | Example |
|------|-------|---------|
| Project name, version | `yinz.toml` | `name = "my-app"` |
| Dependencies | `yinz.toml` | `graphics = "1.2.0"` |
| Build target, optimization | `yinz.toml` | `optimization = "release"` |

**Why TOML**: it is made for config files, allows comments, has explicit types with no implicit conversion, and is not whitespace-sensitive.

**Why a separate file from runtime behavior**: each kind of setting has a different lifecycle, audience and security need. Mixing build settings with values read while the program runs makes it unclear when a value is read, who can see it and what it affects.

`yinz.toml` is the only configuration layer the compiler reads today. Secrets and runtime settings are not part of it: the designed layers for them are in `SCRATCH-open-questions.md` ("Runtime Configuration: `.env` and `set` Functions").
