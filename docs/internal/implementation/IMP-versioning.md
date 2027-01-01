---
name: "IMP-versioning"
description: "Yinz's versioning policy: v1 is a prototype with no compatibility promise and replaced designs are deleted (not superseded); stable releases bump the major version for breaking changes, with one major version of deprecation warning and no backwards-compatibility shims."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-19"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Versioning

Design document for how Yinz versions itself and treats breaking changes. Not user-facing.

---

## v1 is a prototype

Yinz v1 makes no compatibility promise. Any release may break source, compiled ABI and the `--json` schema. Never ship a "v2 alongside v1": fix v1 in place (see the stdlib corollary in [`.claude/rules/stdlib-design.md`](../../../.claude/rules/stdlib-design.md)).

A replaced design is deleted from its doc. Docs hold no "superseded" sections; git history keeps the old reasoning.

---

## Stable releases: major bumps for breaking changes

- A breaking change ships as a major version bump.
- There are no backwards-compatibility shims and no "acceptable for now" compatibility layers.
- A version number tells callers whether to update; a clean codebase beats a padded API.
- Renaming a language name (for example the built-in types to PascalCase) is a breaking change like any other: the old spelling becomes a teaching error with an editor quick-fix, never accepted as a second spelling.
- When a major version will remove something, the version before it marks it `deprecated`: one major version of warning. The deprecated thing is not kept beyond that.
