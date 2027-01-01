---
name: "SCRATCH-stdlib-overview"
description: "Design document for the Yinz standard library. Content here is in planning phase — no implementation yet."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Standard Library — Overview

Design document for the Yinz standard library. Content here is in planning phase — no implementation yet.

---

## Philosophy

The standard library follows all 13 golden rules. Everything is dot-method driven, autocomplete-first, self-documenting, and designed so a jr dev can use it without reading docs. If Python can do it in one line, Yinz should too — but type-safe and compiled.

---

## Tree Shaking — Non-Negotiable

The compiler only includes stdlib code your program actually uses. If you never touch `request`, `tensor`, or `date`, none of that code exists in your binary. Zero bloat.

```
function entrypoint() -> Nothing {
  let x = math.sqrt(16)
  terminal.print(x)
}
// Binary contains: math.sqrt, terminal.print, and their dependencies only.
// date, request, file, tensor, cli — none of it is included.
```

This means: the stdlib can be as comprehensive as we want. Add everything. The compiler ships only what's used.

---

## Auto-Import — No Import Statement Needed

The standard library is always available. Developers never write ``import { sqrt } from `math` ``. They just write `math.sqrt()`. The compiler and IDE know the entire standard library at build time. Tree shaking strips anything unused.

This applies to all stdlib modules: `math`, `file`, `request`, `server`, `date`, `duration`, `json`, `csv`, `terminal`, `cli`, `path`, `directory`, `random`, `stats`, `convert`, `physics`, `matrix`, `vector`, `tensor`, `vectors`, `env`.

---

## Design Principles

1. **Everything is reached with a dot.** Module functions (`file.read()`, `date.now()`, `request.get()`) and functions on a value (`name.trim()`). Autocomplete-driven discovery. Where a function acts on a value, it is a dot call on that value (`data.average()`), not a module function that takes it as an argument.
2. **All I/O uses the `errors` system.** File reads, HTTP calls, parsing — pass the failure up or handle it explicitly.
3. **Data types are never changed in place by default.** Dates, strings — methods return new values.
4. **`Number` is decimal, `Float` is binary, `Int` is whole numbers.** Default prevents floating point surprises. IDE teaches when each is appropriate.
5. **Scripting should be as easy as Python.** One-file scripts, CLI tools, data processing — minimal boilerplate.
6. **Tree shaking is mandatory.** Be as comprehensive as wanted. No bloat.
7. **Speed is always the priority.** Vectorize, use SIMD, inline aggressively. Even precision operations should be as fast as possible.

---

## Module Areas — Build Order

Modules are built in this order, one at a time. Each module gets its own design and implementation when its turn comes. The numbers are an order, not dates or releases.

| Order | Module | Notes |
|---|---|---|
| 1 | `file` + `path` + `directory` | Tight trio; see [filesystem.md](SCRATCH-stdlib-filesystem.md) |
| 2 | `math` | See [math.md](SCRATCH-stdlib-math.md). `matrix`, `vector`, `physics` and `convert` are in that doc but have no slot yet |
| 3 | `cli` + `env` + `process` | Tight trio; see [cli.md](SCRATCH-stdlib-cli.md) |
| 4 | `json` | Part of [data.md](SCRATCH-stdlib-data.md) |
| 5 | `date` + `duration` | Tight pair; see [dates.md](SCRATCH-stdlib-dates.md) |
| 6 | `db` (database) | DuckDB + Postgres only first; other drivers (MySQL, SQLite, etc.) wait until the core is stable. See [database.md](SCRATCH-stdlib-database.md) |
| 7 | `log` (basic) | The logging framework comes later (order 17) |
| 8 | `random` | |
| — | Testing framework | Language feature, not stdlib (`test` keyword) |
| 9 | `regex` | |
| 10 | `request` (outbound HTTP) | Three-tier API (helpers + builder + raw sockets) — see [network.md](SCRATCH-stdlib-network.md) |
| 11 | `stats` | Built on math |
| 12 | `crypto` / `hash` | SHA, AES, HMAC, KDF |
| 13 | `compression` | gzip, zstd, maybe brotli |
| 14 | `terminal` | ANSI colors, cursor |
| 15 | `csv` | Part of [data.md](SCRATCH-stdlib-data.md) |
| 16 | `server` (inbound HTTP) | Builds on `request` (order 10); shares `Request`/`Response` types — see [network.md](SCRATCH-stdlib-network.md) |
| 17 | Logging framework | Structured logging, sinks, filters; builds on basic `log` |
| 18 | Process spawning | `process.spawn`, pipes, signals; distinct from the `process` module in order 3 |
| Later | `ml` / `tensor` | Deferred — see [ml.md](SCRATCH-stdlib-ml.md) |
| Later | `markets` | Deferred — see [markets.md](SCRATCH-stdlib-markets.md) |
| Later | TCP/UDP networking beyond `request`/`server` | Deferred |
| Later | Additional DB drivers (MySQL, SQLite, MariaDB, MS SQL, etc.) | Deferred until DuckDB + Postgres are stable |

Language features (not stdlib) — strings, collections, concurrency keywords — are in the `docs/internal/implementation/IMP-*.md` and `docs/reference/REF-*.md` files.

---

## Resolved Stdlib Questions (formerly open)

The questions that previously lived in [`docs/internal/scratchpad/SCRATCH-open-questions.md`](SCRATCH-open-questions.md) have been resolved:

- **Package manager design** — RESOLVED. See [`docs/internal/implementation/IMP-packages.md`](../implementation/IMP-packages.md).
- **Testing framework** — RESOLVED. Built into the language as the `test` keyword. See [`docs/internal/scratchpad/SCRATCH-open-questions.md`](SCRATCH-open-questions.md#built-in-test-runner).
- **Logging framework** — RESOLVED. Basic `log` first (order 7); full framework later (order 17).
- **Regex** — Engine choice + detailed API designed when its turn comes.
- **Crypto / hashing** — Order 12.
- **Networking beyond HTTP** — Raw sockets at the bottom of the `request` module provide the floor (`net.tcp.connect(host, port)`). TCP/UDP as standalone modules are deferred.
- **Process spawning** — Order 18.
- **Environment variables** — RESOLVED. The `env` module is part of the `cli` trio (order 3).
- **Compression** — Order 13.
- **Database (`db` module)** — RESOLVED. **DuckDB + Postgres only** first. All other drivers (MySQL, SQLite, MariaDB, MS SQL, etc.) are deferred until those two are stable. See [`docs/internal/scratchpad/SCRATCH-stdlib-database.md`](SCRATCH-stdlib-database.md).

Open questions remaining: the per-module API designs themselves (designed when each module's turn comes). The **committed** module list (the build-order table above) is locked; **candidate** additions not yet slotted into the order are tracked in the next section.

---

## Candidate Modules (brainstorm — not yet locked into the build order)

Proposed 2026-06-13. These are NOT promises and NOT designed yet — they're a holding pen so good ideas don't get lost. When one is committed, it moves into the build-order table above (or the "Later" rows) and gets a design doc when its turn comes. This is the single home for "stdlib ideas we like but haven't sequenced" — don't scatter them into other docs.

### Strong candidates (near-embarrassing gaps)

| Candidate | What | Note |
|---|---|---|
| **`encoding`** | base64 (std + URL-safe), hex, URL/percent codec | **Already has a design doc** → [encoding.md](SCRATCH-stdlib-encoding.md). `stdlib-design.md` names base64 in its SIMD bullet; `request` needs URL-encoding. Slot before/with `request` (order 10). |
| **`uuid`** | UUID v4/v7, ULID generation | Ubiquitous, tiny. Pure-compute, no I/O. The one home for UUID generation: `random` has no `uuid` of its own. |
| **`tls`** | TLS handshake + cert validation | `request` and `server` imply HTTPS — TLS is the module-sized dependency neither currently names. Sequence *before* `request` (order 10). |
| **auth: password hashing + JWT** | argon2/bcrypt KDF, JWT sign/verify | Distinct from the `crypto` primitives (SHA/AES/HMAC). Auth is universal. |
| **`toml`** (+ maybe `yaml`) | config-format parse/emit | Dogfoods `yinz.toml` (Yinz's own config format); sibling to `json`/`csv` in `data.md`. |

### Folded into existing modules (NOT new modules)

| Idea | Folds into | Why not standalone |
|---|---|---|
| **WebSocket** | `network.md` / `server` | WS bootstraps via an HTTP `Upgrade` handshake on the same accept loop, then switches to RFC 6455 frame protocol. Belongs as a `server` section, not a separate module — but the frame protocol is real added code, not free. |
| **`Set<T>`** ✅ COMMITTED 2026-06-13 | core collections ([`docs/internal/implementation/IMP-collections.md`](../implementation/IMP-collections.md)) — a **language feature**, like `Map<K, V>` | A set is `Map<K,V>` with keys only: O(1) membership + auto-uniqueness + set algebra. Inherently growable (no "fixed set"). Designed in `collections.md`. Includes `Array<T> → Set<T>` auto-promotion (membership-only). |
| **`Array.unique()`** ✅ COMMITTED 2026-06-13 | core collections ([`docs/internal/implementation/IMP-collections.md`](../implementation/IMP-collections.md)) | The "dedupe a list once" case — a method on `Array<T>`, not a type. Comes with `Set<T>`. |

### Worth designing (secondary)

| Candidate | What |
|---|---|
| **i18n / `locale`** | locale-aware formatting + message catalogs. Fits the "no platform-default locale" rule (`stdlib-design.md`: defaults are identical on every platform) — explicit locale, never silent. |
| **validation / schema** | runtime validation at the external-data boundary (parsed JSON → typed `shape`). OPEN: may be a language feature (`shape` + `errors`) rather than a stdlib module — decide before designing. |
| **test-framework extensions** | property-based testing, fuzzing, benchmarking. Next tier above the `test` keyword. |
| **`dns`** | name resolution; networking floor below `request`. |
| **caching / LRU** | in-memory cache that is always bounded (capacity is a parameter; `stdlib-design.md`: no unbounded constructor). |
| **templating** | HTML/text templating; ties to the GUI/web work (`SCRATCH-future-gui-index.md`). |
| **observability** | metrics + tracing, above basic `log` (order 7) / the logging framework (order 17). |

### Later / niche (parked so they're not forgotten)

Media codecs (image/audio/PDF), email/SMTP, gRPC/protobuf, complex numbers, a units-of-measure type (`convert` in the math doc only converts), embedded I/O (serial/USB/Bluetooth). None committed; each needs a real use case to graduate.
