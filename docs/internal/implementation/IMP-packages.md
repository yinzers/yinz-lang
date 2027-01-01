---
name: "IMP-packages"
description: "Design decisions for Yinz's built-in package manager (ynz add/remove/update), the committed yinz.lock file, and the git-ignored yinz_modules/ directory."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Package Manager — Design Decisions

The package manager is not built, so there is no user-facing reference page.

---

## Built-In Package Manager

**Status: designed, not built.** The `ynz` CLI (`crates/ynz-driver/src/main.rs`) has no `add`, `remove`, `update`, `publish` or `install` command, no lock-file reader or writer and no registry client exists yet. Everything in this doc is the design.

The package commands are part of the `ynz` CLI. No separate tool.

```
ynz add markdown-parser          // install a package
ynz add graphics@1.2.0           // install a specific version
ynz remove markdown-parser       // uninstall
ynz update                       // update all to the latest compatible version
ynz update markdown-parser       // update one package
ynz publish                      // publish your package to the registry
```

Dependencies are listed in `yinz.toml` under `[dependencies]` (included in every build) and `[dev-dependencies]` (only when running tests or building in development mode; never in production binaries):

```toml
[dependencies]
markdown-parser = "1.2.0"
graphics = "0.9.0"

[dev-dependencies]
test-utils = "0.5.0"
```

`ynz add` and `ynz update` maintain `yinz.lock`; the lock file is TOML, so it is readable, diffable and, in an emergency, editable by hand.

**Why**: npm, cargo, go get — the most successful compiled language ecosystems have a first-party package manager. Third-party package managers fragment the ecosystem and create incompatibilities. One tool, one registry, one convention.

---

## Lock File Committed to Git

`yinz.lock` is auto-generated and committed. Every machine gets exact same versions.

**Why**: "Works on my machine" is almost always a version mismatch. Lock files solved this. The lock file is cheap to commit (it's just text), and the cost of NOT having it (non-reproducible builds) is high. Modeled after Cargo.lock (Rust) and package-lock.json (npm).

---

## `yinz_modules/` Git-Ignored

Local package storage directory is git-ignored. The lock file is the source of truth.

**Why**: Committing `node_modules` to git is an anti-pattern. `yinz_modules/` can always be reconstructed from the lock file with `ynz install`. Keeping it out of git keeps repos small and diffs readable.

---

## `[dev-dependencies]` Separate from `[dependencies]`

Dev dependencies (test utilities, mock servers) don't end up in production binaries.

**Why**: Tree shaking handles most of this, but `[dev-dependencies]` signals intent and allows the package manager to avoid even resolving dev deps in production builds. Consistent with every major package manager (npm, Cargo, pip).

---

## Tree Shaking Applies to Packages

Unused code from packages is stripped at compile time — same mechanism as the standard library.

**Why**: Package ecosystems accumulate large libraries with many features. If you import a math utilities package to use one function, you shouldn't ship all 200 functions. Tree shaking makes the package ecosystem safe to use without discipline about "keeping dependencies small."

---

## Lock File Format — TOML

`yinz.lock` is TOML. Same parser, same syntax, same tooling as `yinz.toml` (the manifest). One format to learn, one format to inspect.

**Why TOML over binary:**

- **Diff-able in git.** Code review can see what changed in a PR — a single dep version bumped vs 50 sketchy new transitive deps added. Binary lock files break this entirely ("binary files differ").
- **Manually editable in emergencies.** Pin a specific version when the registry briefly serves a bad one. Patch a checksum after a republish. Switch a `source = "registry+..."` to `source = "path+./vendored/foo"` for an emergency override. All trivially possible with text; impossible with binary without a dedicated tool.
- **Same format as `yinz.toml`.** Developers learn one format. The lock file parser is the same parser as the manifest parser.
- **Every major ecosystem chose text** for its lock file (Cargo.lock, package-lock.json, poetry.lock, pnpm-lock.yaml).
- **Install time does not depend on the format.** `ynz install` is dominated by network and disk I/O; the lock parse is a rounding error either way.

---

## Lock File Structure — Flat Array of Tables

The lock file is a FLAT list of all transitively-resolved packages, regardless of where each one sits in the dependency tree. The graph is reconstructed at install time by walking each package's `dependencies` array.

**Why flat instead of nested:**

- Diff-friendly — changing one dep version edits one block, leaves everything else byte-identical.
- Trivially alphabetizable for deterministic output.
- Duplicate versions of the same package are just two entries with the same `name` and different `version`.
- No nesting-depth issues for deep dep trees.

**Schema:**

```toml
# Format version of the lock file itself. Bumped when the schema changes.
version = 1

# Each [[package]] block is one resolved package, listed once regardless of depth.
[[package]]
name = "http-client"
version = "2.4.0"
source = "registry+https://yinz.pkg/v1"
checksum = "sha256:abc123..."
dependencies = [
  "tls 3.1.7",          # name + version disambiguates which entry
  "url-parser 0.8.2"
]
```

**`source` field encoding:**
- `registry+<url>` — fetched from a package registry. Normal case.
- `git+<url>@<commit-sha>` — fetched from a git repo at a specific commit.
- `path+<relative-path>` — vendored locally; no network fetch.

This is identical to Cargo.lock's encoding — the format is well-tested by Rust's ecosystem.

**Reading an entry.** Each `[[package]]` is one entry; the list is flat and alphabetized for stable diffs. `dependencies` lists what this package needs as `"name version"`. On install the `checksum` (hash of the downloaded tarball) is re-verified, which catches registry tampering.

**Diamond dependencies (same package, two versions).** If `redis-driver` needs `json 1.0.3` and `markdown-parser` needs `json 2.0.0`, both versions appear in the lock file. The `name version` reference tells each parent which one it uses, and the compiler links them separately so they do not interfere.

---

## Install Mechanism

The TOML format does not constrain install speed. Speed comes from the install mechanism, which is independent of lock format. The install mechanism for `ynz install`:

- **Content-addressed global cache** at `~/.yinz/cache/`. Every package version stored once on the machine, identified by sha256 of its tarball.
- **Hard-links from cache to `yinz_modules/`**, not copies. Project's `yinz_modules/json/` points at the same inode as the cache — no file system thrashing for repeated installs across projects.
- **Parallel resolver and downloader.** Fetch all top-level deps' metadata in parallel; recurse breadth-first; downloads happen concurrently up to a configurable connection cap.
- **Lazy integrity verification.** Packages already verified in the cache don't get re-hashed every install. Only first-time downloads trigger full verification.

**Windows note**: hard-links work without administrator elevation on Windows (unlike symlinks). The install mechanism never uses symlinks — hard-links throughout. The flat cache and hard-link model adds no extra nesting to `yinz_modules/` paths, so a path stays short on Windows (legacy MAX_PATH is 260 characters).

---

## Registry Policy — Immutability and No Unpublish

Published packages are **immutable and permanent**. Once a version is published to the Yinz registry, it cannot be deleted or modified.

- **No unpublish.** There is no `ynz unpublish` command. A published version stays accessible forever. The npm left-pad incident (2016) showed the risk: one small package deleted by its author broke builds across many projects. The "author owns existence" model is incompatible with a reliable ecosystem.
- **Archive instead of delete.** Package authors can mark a package as **archived** — indicating it is no longer maintained. Archived packages remain fully installable; the archive flag is a maintenance-status signal, not a removal. `ynz add` warns when adding an archived package as a new dependency.
- **Content-addressed storage is the enforcement mechanism.** The lock file records `checksum = "sha256:..."` per package version. The registry stores packages by content hash. There is no registry-side mutation path that could silently serve different bytes under the same version string.
- **Semver ranges still carry risk.** The lock file + checksums guarantee bit-for-bit reproducibility for committed lock files. For fresh installs against version ranges (before the lock is committed), the registry's immutability means at least the resolved version is always the same bytes. Behavioral changes in new minor/patch versions remain the author's responsibility — the registry cannot enforce semver compliance programmatically.

---

## No Install-Time Code Execution

Yinz packages **cannot declare code to run at install time**. No `postinstall` scripts, no `build.rs` equivalent, no lifecycle hooks in `yinz.toml`.

`ynz install` fetches tarballs, verifies checksums, and hard-links files. It never executes package-provided code. This is not configurable.

**Why**: npm's `postinstall` and Cargo's `build.rs` both allow arbitrary code execution during installation. Both have been used as supply-chain attack vectors — running as the installing user with full filesystem access. The pattern cannot be made safe while it stays permissive.

Yinz starts from zero. There is no `postinstall` to be backward-compatible with.

**FFI compilation**: native library compilation is never a publisher-declared hook that runs on install. It is a sandboxed, opt-in step that the consumer enables. The FFI design is "FFI: the `foreign` keyword" in [`docs/internal/scratchpad/SCRATCH-open-questions.md`](../scratchpad/SCRATCH-open-questions.md).
