---
name: Yinz Inference Protocol
description: 'Applies when designing IDE hints, hover tooltips or anything the compiler works out for the developer, or when choosing between "infer" and plain wording.'
trigger: relevance
---

**If the compiler can figure it out from context, the developer does not type it; the IDE shows it as a hint with a hover that says what was decided and why.** Why: forcing everything explicit is noise that developers learn to ignore, hiding it is magic, and hints let them learn the rules by reading.

- **Make each hint informative at a glance:** what the compiler decided plus a one-clause why, short enough not to clutter. Why: the developer should not have to hover to learn from it.
- **Make click do the useful thing.** Where the hint has typeable Yinz source, click inserts it (for a replacement, a rewrite action converts the token). Where it has none, click jumps to the relevant declaration (for call-site ownership, the function signature). Why: ownership modifiers exist only in signatures, so there is nothing to insert at a call site.

## Placement categories

Ask once at design time: "could the user have typed something to make this explicit?" The answer fixes the surface. Why: one renderer per category stays learnable, so never mix surfaces within a category.

- **Addition** (a specific position): muted text appears at that position, and click types it into source. Examples: `: Int` after a variable name, `wait` before a call, the capacity `64` inside empty `Channel<T>()` parens. Why: it has zero source-versus-render ambiguity and is visible without hovering.
- **Replacement** (replaces existing text): the existing token gets the lesson underline. The alternative form is in the hover, and a rewrite action titled like "Write 'const' instead of 'let'" converts it. Never add an end-of-line comment for a replacement. Examples: `let` to `const`, `Array<T>` to `FixedArray`. Why: inline replacement breaks cursor position and makes the screen differ from the file.
- **Informational** (no source form): a muted comment-style annotation near the expression. Examples: static dispatch, scheduler routing, `read` on a bare parameter, the call-site `change`/`take` hand-over, auto-`Arc`. Why: these carry multi-clause reasoning that a hover would hide.

## Styling

- **Let colour carry the kind of message:** red squiggle = error, yellow squiggle = lint, cyan dotted underline = lesson (the compiler decided this for you). Why: a reader can tell a stop, a suggestion and a lesson apart at a glance.
- **Style benign Addition and Informational decisions neutral gray** (types, lifetimes, allocators) **and those about mutation, ownership transfer or thread crossing red-tinted.** Why: the higher-stakes ones should stand out.
- **Never style a compile error as a hint.** Errors keep standard error styling. Why: a hint is information and an error is a stop.

## Hover and call sites

- **Give every hover three parts:** WHAT is happening, WHAT INSTEAD the developer could write, and WHY the compiler chose it, tied to this call site. Why: a generic reason teaches nothing.
- **Never require an annotation at a call site that the signature already settles** (types on every variable, typed wait points). A `change` or `take` hand-over has no typed form at a call site: the signature declares it, and the call site shows only the red-tinted informational hint. `read` is never typed: a bare parameter reads, and the editor shows a muted informational hint on it. Why: the contract is stated once at the definition, and repeating it at every call is noise.

## Wording

- **Use "infer" and "inference" in rules, design docs and engineer-facing text; never in a diagnostic, hover or hint a user sees.** Say "figure out automatically" or "the compiler can tell". The banned list is the registry's `[[banned_jargon]]`. Why: engineers need the precise term, and users should not need compiler vocabulary.
