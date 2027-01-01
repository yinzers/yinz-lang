---
name: "SCRATCH-future-gui-architecture"
description: "Design notes for a future Yinz GUI architecture: a native Yinz shell hosting the OS's own system webview (Tauri/Capacitor-style), with a typed IPC bridge to a user-chosen web frontend."
tags:
  - "yinz-compiler"
created_at: "2026-06-13"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# GUI Architecture — Webview-Hosted Native Shell

> **Status**: Direction locked (2026-06-13), detailed API not designed.
> **Audience**: contributors.

---

## The model

Yinz builds graphical apps the way Tauri (Rust) and Capacitor (web→mobile) do:

```
┌─────────────────────────────────────────────┐
│  Native shell  (Yinz → LLVM machine code)     │  ← your app logic, no GC, Rust-class
│  ┌─────────────────────────────────────────┐  │
│  │  System webview                           │  │  ← OS-provided, NOT bundled
│  │  (WebView2 / WKWebView / WebKitGTK /      │  │
│  │   Android System WebView)                 │  │
│  │  renders your HTML / CSS / JS frontend     │  │  ← vanilla / React / Vue / Svelte
│  └─────────────────────────────────────────┘  │
│         ▲  typed IPC bridge  ▼                  │  ← frontend calls Yinz; Yinz calls back
└─────────────────────────────────────────────┘
```

- **Frontend**: a normal web frontend. The user picks the framework (or none). Yinz does not bless or bundle one: frameworks churn, and the webview hosts any of them.
- **Shell + logic**: written in Yinz, compiled to native machine code per platform. All the heavy work (filesystem, computation, data, networking, device access) lives here.
- **Webview**: the *operating system's own* webview component renders the frontend. Yinz does NOT ship a browser.
- **Bridge**: a typed command channel. The frontend calls named Yinz commands; Yinz returns typed results (and `errors` values when a call can fail). The device-capability layer ([`SCRATCH-future-gui-capabilities.md`](SCRATCH-future-gui-capabilities.md)) rides this bridge.

One frontend codebase; Yinz recompiles the shell per target ([`SCRATCH-future-gui-build-targets.md`](SCRATCH-future-gui-build-targets.md)).

---

## Why webview

The webview model reuses the OS's already-shipped rendering engine, so Yinz's effort goes into the shell, the bridge and the capability layer instead of a CSS layout engine plus GPU renderer. The named cost: pixel-identical rendering across platforms is not provided.

---

## Speed

- **Logic layer**: everything written in Yinz compiles to LLVM machine code with no garbage collector and ownership-based memory management. No JavaScript runtime does the app's real work.
- **UI layer**: rendered by the OS webview, so it runs at browser-rendering speed, not native-widget speed. The ceiling shows only under extreme UI load (game-grade animation, enormous DOMs, heavy real-time canvas). An app whose bottleneck is UI rendering needs a native-rendering package (below).

---

## Escape hatch — third-party native-rendering packages

An app that needs pixel-perfect or native-widget rendering (a graphically demanding iOS app, a game, a creative tool) uses a **third-party package** that provides an alternative renderer, once the package system exists ([`docs/internal/scratchpad/SCRATCH-future-packages.md`](SCRATCH-future-packages.md)). Nothing in this webview model prevents it. A renderer of that kind would build on "GPU dispatch" in [`docs/internal/scratchpad/SCRATCH-open-questions.md`](SCRATCH-open-questions.md). The user-facing note belongs in a `docs/reference/REF-*.md` file only once GUI ships (a REF file shows how to use a shipped feature; see [`.claude/rules/docs-checklist.md`](../../../.claude/rules/docs-checklist.md)).

---

## Cross-references

- [`docs/internal/scratchpad/SCRATCH-future-gui-capabilities.md`](SCRATCH-future-gui-capabilities.md) — the device-capability + permission layer on top of the bridge
- [`docs/internal/scratchpad/SCRATCH-future-gui-build-targets.md`](SCRATCH-future-gui-build-targets.md) — per-platform compile + packaging + the WASM web target
- [`docs/internal/scratchpad/SCRATCH-future-packages.md`](SCRATCH-future-packages.md) — the package system that enables alternative-renderer packages
- "GPU dispatch" in [`docs/internal/scratchpad/SCRATCH-open-questions.md`](SCRATCH-open-questions.md) — the GPU foundation a future pixel renderer would build on
