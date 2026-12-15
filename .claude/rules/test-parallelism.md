---
name: Yinz Test Parallelism Protocol
description: "Applies when adding a fixture, corpus or sweep-style test harness."
paths:
  - crates/*/tests/**/*.rs
---

- **Reuse `parallel_sweep` in `crates/ynz-driver/tests/cross_impl_consistency.rs` rather than writing a second one.** Why: it scales from a big workstation to a small CI runner with no tuning knob, and a second copy forks every later fix.
- **Run `ynz run` concurrently without extra locking.** Why: each invocation builds in its own temp directory, so parallel runs cannot collide.
- **Keep `/tmp` on tmpfs with `exec` in the dev container.** Why: `ynz run` links a binary there and executes it.
