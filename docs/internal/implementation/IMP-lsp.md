---
name: "IMP-lsp"
description: "This doc is for compiler contributors and milestone implementers, not Yinz language users. It covers how ynz-lsp is structured, why it works the way it does, and what each request does."
tags:
  - "yinz-compiler"
created_at: "2026-05-20"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# LSP Architecture — ynz-lsp Design Reference

This doc is for **compiler contributors and milestone implementers**, not Yinz language users. It covers how `ynz-lsp` is structured and why it works the way it does.

User spec reference: N/A (tooling internals)
Cross-references: [`docs/internal/implementation/IMP-compiler-language.md`](IMP-compiler-language.md), [`docs/internal/implementation/IMP-feature-registry.md`](IMP-feature-registry.md), [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md), [`.claude/rules/inference.md`](../../../.claude/rules/inference.md)

---

## Salsa Wiring

The LSP and CLI share a single compiler pipeline. There is no separate LSP pipeline — the LSP is `ynz-lsp`, a binary that wraps existing salsa queries over JSON-RPC.

**Single CompilerDb owned by the server, not reconstructed per request.**

`CompilerDb` (defined in `crates/ynz-parser/src/db.rs`) is constructed once at server startup and lives for the lifetime of the process. The server uses full-document sync: a `textDocument/didChange` carries the whole text, and the server calls:

```rust
source_file.text().set(&mut db).to(new_text);
```

Salsa immediately invalidates all queries that depend on that source file's text. The NEXT query against the DB for that file re-runs from the parse step forward. Queries against OTHER files hit the memoized cache.

**Tracked queries the LSP uses** (the LSP is a consumer, not a producer):

| Query | Crate | Used for |
|---|---|---|
| `parse_query(db, source) -> Arc<ParseResult>` | `ynz-parser/src/queries.rs` | Token-at-offset for hover |
| `module_signatures_query(db, source) -> Arc<SignatureOutput>` | `ynz-typeck/src/queries.rs` | User-defined symbol completion, hover fallback |
| `check_query(db, source) -> Arc<CheckOutput>` | `ynz-typeck/src/queries.rs` | Diagnostics — deepest typeck pass |
| `lint_query`, `project_lint_query` | `ynz-typeck/src/lint/` | Lint diagnostics, merged into the same stream (`IMP-linting.md`) |

The LSP does NOT run `codegen_query`: the LSP server never emits machine code, which keeps startup fast and keeps `inkwell` (LLVM bindings) out of the LSP binary.

**SourceFile input registration:**

```rust
// On didOpen:
let sf = SourceFile::new(&mut db, uri_to_path(&uri), text);
db.source_registry_mut().insert(path.clone(), sf);

// On didChange:
source_file.text().set(&mut db).to(new_full_text);
// salsa invalidates downstream queries automatically
```

**Kernel mode and compile cost.** The LSP only reads the type checker, so it does not depend on the runtime and is the same for `--kernel` projects (the build mode is a salsa input, `tests/build_mode_input.rs`). Every request reads memoized queries, so an unchanged file costs a cache lookup.

---

## JSON-RPC Dispatch Model

**Single-threaded dispatch.**

All `textDocument/*` requests AND notifications serialize through one worker that owns `&mut CompilerDb`. No `Arc<Mutex<...>>` over the DB.

Rationale: salsa inputs require `&mut db` access. Salsa is `Send` but not `Sync` by default. The simplest sound model is one owner.

**Concurrency semantics:**

- In-flight queries complete before the next mutation. Salsa's tracked queries are not cancellable mid-execution.
- If `didChange` arrives while a previous response is being computed: the worker drains pending mutations BEFORE replying. The in-flight response reflects state N-1 but is sent unmodified; the next request sees post-mutation state.
- `$/cancelRequest` is not handled: a queued or running request completes and the client receives its response (the LSP spec permits a late response).

---

## Capability Negotiation

The server's `initialize` response advertises (`crates/ynz-lsp/src/capabilities.rs`):

- `positionEncoding`: `utf-8` when the client offers it, else `utf-16`
- `textDocumentSync`: open/close, full-document change
- `completionProvider` (trigger character `.`, no resolve), `hoverProvider`
- `definitionProvider`, `referencesProvider`, `renameProvider` (with `prepareRename`)
- `documentFormattingProvider`, `documentRangeFormattingProvider`
- `inlayHintProvider` (no resolve)
- `codeActionProvider` (kinds `quickfix` and `refactor.rewrite`)
- `semanticTokensProvider`
- `documentLinkProvider`, `foldingRangeProvider`, `documentSymbolProvider`, `workspaceSymbolProvider`
- workspace file operations: `didRename` for `**/*.ynz`

**Diagnostics model: PUSH.** The server publishes diagnostics via `textDocument/publishDiagnostics` on `didOpen` and `didChange`. It does NOT wait for the client to request them; pull diagnostics (`textDocument/diagnostic`) are not advertised.

---

## Position Encoding Strategy

LSP 3.17 introduced `general.positionEncodings` capability negotiation. The server picks UTF-8 if the client offers it, else UTF-16.

**Why UTF-8 is preferred:** The compiler's internal `SourceSpan` is byte-offset-based (`start: usize, end: usize`). UTF-8 means LSP Position characters == bytes. UTF-16 requires an extra pass over the line to count code units, and surrogate pairs (4-byte UTF-8 codepoints like emoji) count as TWO code units in UTF-16 but ONE character in UTF-8.

**UTF-16 fallback:** Required for clients that don't support UTF-8 position encoding. The fallback path counts code units via `unicode-segmentation` (a workspace dependency).

**Byte-offset → LSP Position conversion** is handled by `crates/ynz-lsp/src/position.rs`. The converter pre-builds a line-offset table at `didOpen`/`didChange` so N spans from the same document cost O(log lines) each, not O(file size) each.

---

## SSOT Registry as the Autocomplete + Hover Source

Both the CLI compiler and `ynz-lsp` read from the same SSOT registry ([`registry/features.toml`](../../../registry/features.toml), parsed by `crates/ynz-registry/build.rs`). The registry is the single source of truth for keyword lists, banned-jargon words, primitive intrinsics, type-attached constants, deferred-feature catalog, and IDE muted-hint domains.

**This means:**

- Adding a new keyword to [`registry/features.toml`](../../../registry/features.toml) makes it appear in autocomplete AND in hover AND as a syntax-highlighted token (via the TextMate grammar generator) — no `ynz-lsp` code changes needed.
- Renaming an intrinsic updates all three surfaces in one edit.
- The drift class ("LSP knows keywords the compiler doesn't, or vice versa") is architecturally impossible once the registry is the source.

**LSP-specific registry adapters** (defined in `crates/ynz-registry/src/lsp_adapter.rs`):

- `lsp_completion_items(context: CompletionContext) -> Vec<RegistryCompletionItem>` — returns completion items for the given context, sourced from KEYWORDS, PRIMITIVE_INTRINSICS, TYPE_ATTACHED_CONSTANTS, DEFERRED_LANGUAGE_FEATURES (marked deprecated).
- `lsp_hover_for_token(name: &str) -> Option<HoverContent>` — returns hover content for any registered token name. Falls back to typeck symbol lookup if the registry returns `None`.

The `ynz-registry` crate does NOT depend on `lsp-types`. It returns registry-owned mirror types (`RegistryCompletionItem`, `HoverContent`). The LSP crate translates these to `lsp_types::CompletionItem` etc. This isolation keeps `ynz-registry` as a foundational crate with no editor-tool deps.

---

## Framework Choice

**Decision: `lsp-server = "0.7.9"` (the rust-analyzer crate).** Measurements are in `crates/ynz-lsp/_spike/MEASUREMENTS.md`.

- **Natural `&mut CompilerDb` ownership**: lsp-server's synchronous dispatch loop owns the DB directly. Every `didChange` mutation and every `check_query` read is a plain function call — no `Arc<Mutex<...>>` wrapper needed.
- **Smaller footprint and simpler tests**: fewer dependencies, and in-process sync tests call handler functions directly, with no async runtime setup.
- **Architecture fit**: single-threaded dispatch maps naturally to lsp-server's sync model.

---

## Diagnostic Rendering: WHAT/WHAT-INSTEAD/WHY Preserved End-to-End

The Yinz compiler enforces WHAT/WHAT-INSTEAD/WHY structure in every diagnostic (see [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md) and [`docs/reference/REF-compiler-errors.md`](../../reference/REF-compiler-errors.md)). The LSP must NOT lose this structure when transforming `ynz_diagnostics::Diagnostic` to `lsp_types::Diagnostic`.

**Plaintext format:**

```
{what}\n\nWHAT INSTEAD: {what_instead}\n\nWHY: {why}
```

VSCode renders plaintext newlines as soft breaks in squiggle tooltips. `to_lsp_diagnostic` builds the message in this format (`crates/ynz-lsp/src/diagnostic_transform.rs`).

**Structured `Diagnostic.data` field**: the data field carries the three components as a JSON object (`what`, `what_instead`, `why`), enabling per-client custom rendering in a richer UI. The plaintext `message` stays as the canonical fallback. `Diagnostic.code` carries the diagnostic kind name.

**Delimiter collision mitigation** (two layers):
1. Registry consistency test asserts no diagnostic template field contains `"WHAT INSTEAD:"` or `"\n\nWHY:"` as a substring.
2. `debug_assert!` in the transform function catches dynamic-construction collisions at debug-build time.

---

## TextMate Grammar Generator

The file `tooling/vscode-ynz/syntaxes/ynz.tmLanguage.json` is generated by `crates/ynz-tmgrammar`, a standalone binary. It reads `ynz-registry` and emits grammar rules:

- Keywords → `keyword.*` scope (normal highlighting)
- Banned-declaration-keywords → `invalid.deprecated` scope (deprecated visual)
- Deferred-language-features → `invalid.illegal` scope (illegal visual — not a Yinz term yet)
- Built-in type names (`Int`, `Float`, `Number`, `Boolean`, `String`, `Range`, `Maybe`, `Array`, `FixedArray`, `Map`, `Channel`, `Nothing`) → `support.type.builtin.ynz` scope. `nothing` is not a keyword, so it gets no keyword scope. User-declared type names and function names are not in the grammar; semantic tokens classify them.
- Literals, strings, comments → standard TM scopes

The grammar is committed to the repo. A consistency test in `crates/ynz-tmgrammar/tests/grammar_snapshot.rs` re-runs the generator and fails if the committed file drifts from the registry state.

CI fails if a keyword is added to the registry without regenerating the grammar. This is the "drift class goes away by construction" pattern applied to syntax highlighting.

---

## Requests

### `textDocument/definition` — Go-to-Definition

Cmd+click on a symbol returns a `Location` at the declaration site, in `goto_definition.rs` (`parse_query` for the node at the offset, `module_signatures_query` for declarations).

Jumps for user-defined shapes, functions, options types, constants, and local `let` bindings. Works across files when the symbol is imported: click an imported name, jump to the source file where it's declared. No jump for stdlib intrinsics (they are compiler-internal, with no source file) or into `dynamic` dispatch targets (resolved at run time).

### `textDocument/references` — Find All References

Returns every use-site across all open project files as a list of `Location` values: call sites, type annotations and import clauses that reference the symbol. `include_declaration` is honored. It finds no references inside string literals or in files that are not open in the editor (there is no workspace-wide index). It emits `$/progress` when `open_documents.len() > 10` or the cross-file reference count estimate is above 5.

### `textDocument/rename` + `textDocument/prepareRename` — Atomic Rename

F2 on a symbol updates every reference in every open file atomically through one `WorkspaceEdit`. `prepareRename` shows the symbol's name range (not the full declaration). Rename is rejected with a specific error for: invalid identifier, reserved keyword, banned jargon, imported symbol (rename at the origin file), name conflict. It does not rename a field inside a shape declaration or an aliased re-export (`export { Crew as Captain }`; see the `lsp-rename-aliased-re-export` deferred entry in [`registry/features.toml`](../../../registry/features.toml)).

The response is built completely before it is returned: if `rename_locations` returns `Err`, no edits are sent and the response is a `ResponseError`, so partial application cannot happen server-side. `$/progress` is emitted for renames spanning more than 3 files. The `WorkspaceEdit` is built against the snapshot at the moment the request was received.

### `textDocument/formatting` and `textDocument/rangeFormatting`

Both delegate to `ynz-fmt` (`format`, `format_range`; see [`IMP-fmt.md`](IMP-fmt.md)). If the result equals the source, the response is an empty `Vec<TextEdit>`. If the file has parse errors, the response is empty edits plus a `window/showMessage` notification that formatting is skipped until the syntax errors are fixed.

**Line endings**: Yinz files are LF-only. `ynz-fmt::format` normalizes CRLF→LF on input, so the first format of a CRLF file produces a large diff and later formats are no-ops.

### `textDocument/inlayHint` — Muted Teaching Hints

Returns `InlayHint` objects for the viewport range, showing what the compiler worked out automatically. The request's `range` filters hints to those whose byte offset falls inside the viewport (a position-only filter). Hints are served through the standard capability, so any editor that follows the language server protocol can draw them; users choose which domains to see through editor settings. The per-file typeck pass is cached, so hints update on every keystroke without re-analyzing the whole program. See **Inlay Hints** below.

### `textDocument/codeAction` — Quick-Fixes from WHAT-INSTEAD

When the cursor is on a diagnostic, the editor shows a "Quick Fix" lightbulb with a `CodeAction` whose fix is a pre-built `WorkspaceEdit`. Labels and replacement text come from the registry's `[[banned_declaration_keyword]]` and `[[banned_jargon]]` entries' `what_instead` field. Only diagnostics with an unambiguous single-token replacement get a quick-fix. Label format: ``Replace `<original>` with `<replacement>` ``.

- **Old built-in type spelling**: a lowercase built-in type name in a type position (`int`, `string`, `array<T>`, ...) is a compile error ("`int` is not a type name."), and the quick-fix replaces exactly that token with the PascalCase name (`Int`). One fix per diagnostic; the compiler accepts no aliases.
- **Union written with `|`**: the quick-fix titled ``Write `or` instead of `|` `` replaces exactly the pipe with `or`.
- **Refactor action**: a promoted `Array` / `let` / `Map` token also offers a `refactor.rewrite` action (see Replacement surface under Inlay Hints).

### `textDocument/semanticTokens` — Richer-than-TextMate Highlighting

Emits token-type classifications (KEYWORD, TYPE, FUNCTION, VARIABLE, PARAMETER, PROPERTY, ENUM_MEMBER, NUMBER, STRING, COMMENT) for every token in the file, delta-encoded per the LSP spec (`SemanticTokens.data` = array of `[deltaLine, deltaStart, length, tokenTypeIndex, tokenModifiers]` 5-tuples). Semantic tokens REFINE TextMate: the grammar handles syntax structure, and semantic tokens handle identifier classification (is `foo` a function or a variable?), using typeck data. Keyword token ranges are kept in sync with the grammar's keyword rules. One modifier, `promotable` (see Replacement surface under Inlay Hints). The whole file is re-emitted on every `didChange`.

### Hover

Hover bodies come from the registry for registered tokens and from typeck symbol lookup otherwise. A doc comment (`///`) attached to a declaration appears in the hover body.

---

## Inlay Hints

The registry defines 15 `[[muted_hint_domain]]` entries, each with an LSP handler. See [`.claude/rules/inference.md`](../../../.claude/rules/inference.md) for the three placement categories (Addition / Replacement / Informational) and the full protocol spec.

| Domain | Placement | What it shows |
|---|---|---|
| `variable_type` | Addition | `: Int (from 42)` after `x` in `let x = 42`, for every unannotated `let` |
| `ownership_call_site` | Informational | the `change` or `take` word after an argument whose callee parameter carries it; a bare parameter shows no hint. Also at a `background` call site where a `.copy()` argument exceeds 64 bytes, to suggest `take` |
| `copy_points` | Addition | `.copy() (8 bytes, trivially copyable)` where a trivially-copyable value is passed while its binding is still live afterward |
| `wait_points` | Addition | a muted `wait` before calls the may-block analysis marks as suspending; skipped where the user wrote `wait` |
| `background_routing` | Informational | which thread pool a `background` spawn routes to: I/O pool or CPU pool |
| `parallel_groups` | Informational | which other statement this one runs at the same time as |
| `channel_capacity` | Addition | the default capacity (64) inside `Channel<T>()` with no capacity argument |
| `auto_arc` | Informational | where a read-only value is shared across a `background` boundary by reference count instead of being copied per task |
| `element_taken_out` | Informational | where a returned element read (`rows.get(0)`, `rows.first()`, `rows.last()`, `rows[0]`, `table.get(key)`, or the same with `.or(default)`) takes the element out of the collection |
| `array_to_fixed_promotion` | Replacement | dotted underline on the `Array` of the annotation (token marker, no inlay hint) for a `let x: Array<Int or Float or Boolean> = [...]` that `promoted_array_lets` proves never grown and used only as a `FixedArray<T>` can be (`IMP-collections.md`) |
| `let_to_const_promotion` | Replacement | dotted underline on the `let` keyword (token marker, no inlay hint) for a `let x = ...` that is never reassigned, changed or passed to a `change` parameter |
| `map_to_shape_promotion` | Replacement | dotted underline on the `Map` of the annotation (token marker, no inlay hint) for a `let x: Map<String, Int or Float or Boolean> = { `a`: ... }` that `promoted_static_key_maps` proves is read and written only through its literal keys (`IMP-collections.md`) |
| `function_param_type` | Addition | returns an empty list: there is no closure syntax to annotate |
| `lifetimes` | Informational | returns an empty list: the domain has no user-facing surface |
| `allocators` | Addition | returns an empty list: there is no `arena` keyword |

Every firing hint carries a WHAT / WHAT-INSTEAD / WHY hover tooltip sourced from the registry (`lsp_inlay_hint_hover_for`), per Rule 3.

### Replacement surface (`array_to_fixed_promotion`, `let_to_const_promotion`, `map_to_shape_promotion`)

The compiler already uses the stricter form, so these three domains mark the token the user wrote instead of adding text (`crates/ynz-lsp/src/replacement_marker.rs`):

| Surface | Behavior |
|---|---|
| Marker | Semantic-token modifier `promotable` (legend index 0, bit `1`) on the `Array` token of the annotation / the `let` keyword / the `Map` token of the annotation. The VS Code extension draws it as a cyan dotted underline in the extension's own theme colour `yinz.lessonUnderline` (`contributes.colors`; users can override it with `workbench.colorCustomizations`; red is for errors and yellow for lint). It applies the underline from full and range semantic-token responses; a range response replaces only the ranges it overlaps. |
| Hover | A marked token answers with the domain's registry WHAT / WHAT INSTEAD / WHY (`lsp_inlay_hint_hover_for`), replacing the plain `let` keyword hover for that token only. |
| Click | Code action of kind `refactor.rewrite` (an optional improvement, not a fix) titled exactly ``Write 'const' instead of 'let'`` / ``Write 'FixedArray' instead of 'Array'`` (the hover quotes the same words), whose `TextEdit` replaces exactly the token with `const` / `FixedArray`. For `Map`, titled ``Write a shape instead of a Map``, the one `WorkspaceEdit` carries several `TextEdit`s, in source order: the `shape` declaration inserted above the function (and above its `///` doc comment), the annotation, each key of the literal, and every read and write. The typeck hint carries them (`PromotionHint.rewrite_edits`), the same list the lint's WHAT INSTEAD is built from. Offered when the request range touches the token (either edge). `capabilities` advertises `quickfix` and `refactor.rewrite`. |
| Inlay hint | None for these three domains. |

Source of truth: the typeck passes `array_to_fixed_promotion_hints` / `let_to_const_promotion_hints` / `map_to_shape_promotion_hints` (`PromotionHint.keyword_span`); the LSP never re-derives "never grown" or "never reassigned". A parser-synthesized `let` (the loop variables of `for ((key, value) in table)`) has no written keyword, so its `keyword_span` is `None` and it is neither marked nor rewritable.

Cross-reference: [`docs/reference/REF-ide-hints.md`](../../reference/REF-ide-hints.md) for the protocol spec; [`registry/features.toml`](../../../registry/features.toml) `[[muted_hint_domain]]` entries for the canonical domain definitions.

---

## `ynz build --json` — Structured Diagnostic Output

An opt-in flag on `ynz build`. It suppresses the ariadne human output and emits NDJSON to stdout. Default `ynz build` output is unchanged (the flag is strictly opt-in). `crates/ynz-driver/src/json_diagnostic.rs` is the implementation.

**Schema**:

```json
{"type": "diagnostic", "schema_version": "v0.2.0", "severity": "error" | "warning" | "suggestion", "kind": "<DiagnosticKindName>", "code": "<DiagnosticKindName>", "span": {"file": "<absolute-path>", "start_byte": 0, "end_byte": 10}, "message": "<WHAT>\n\nWHAT INSTEAD: ...\n\nWHY: ...", "data": {"what": "...", "what_instead": "...", "why": "..."}}
{"type": "summary", "schema_version": "v0.2.0", "errors": 0, "warnings": 0, "suggestions": 0, "exit_code": 0}
```

**Field semantics**:
- `span.file`: absolute filesystem path (UTF-8)
- `span.start_byte` / `span.end_byte`: UTF-8 byte offsets, 0-indexed, half-open (start inclusive, end exclusive)
- `severity`: lowercase string literal (`"error"` / `"warning"` / `"suggestion"`)
- `kind` and `code`: identical string — the registered `DiagnosticKind` name (PascalCase)
- `message`: full plaintext rendering with embedded `\n` escaped in JSON
- `data`: structured object; all three fields always present (never null)
- `summary.exit_code`: `0` if `errors == 0`; non-zero otherwise. Warnings and suggestions do NOT trigger non-zero exit

**Encoding**: UTF-8 stdout, LF line terminators, one JSON object per line.
