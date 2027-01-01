---
name: "IMP-golden-rules"
description: "The reasoning behind each of the 13 golden rules, the conflict policy between them, and the clarifications that settle how rules 3, 6 and 7 are read."
tags:
  - "yinz-compiler"
created_at: "2027-01-01"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Golden Rules — Design Decisions

User reference: [`docs/reference/REF-golden-rules.md`](../../reference/REF-golden-rules.md) (the rules, each with a one-line why).

Yinz is meant to be both the easiest and the fastest low-level language, and no other language is the standard it has to match.

---

## Conflict policy

When two rules conflict, first find a design that satisfies both, usually by having the compiler do the work and show it. If none exists, the lower number wins. Readability against speed, and any safety opt-out for kernel code, need Chief's confirmation.

---

## Rule 1: No garbage collector

**Why**: A garbage collector (a background cleaner that frees memory for you) adds unpredictable pauses, often uses two to three times the memory, and gives you a second way of thinking: "I write the code, but something cleans up sometimes." Ownership is predictable and adds no cost while the program runs.

## Rule 2: Compile-time safety

**Why**: A crash in production at 3am costs far more than a compile error while you are writing the code. Every safety check that can move to compile time should.

## Rule 3: The compiler is a teacher

Errors and IDE teaching hints explain what went wrong (or what's happening) AND why. Suggestions explain why one approach is better than another: speed, clarity, or the usual Yinz style. Every compiler message AND every IDE hint answers three questions: WHAT happened (or is happening), WHAT to do instead (or how to write it out), and WHY. The compiler is not just a checker. It acts like a patient coach for someone who has never programmed.

The WHY must be **specific to the code in front of you**, not generic. The compiler knows the types, how each variable is used, and the code around it, so it should use that. "Avoids allocation" is generic. "scores isn't used again after this line — sortInPlace() skips the allocation because you only need the sorted version" is specific. A generic WHY is a fallback for when the compiler has nothing more specific, not the standard.

**This rule applies to every teaching surface**, not just compiler messages:

- Compile errors and warnings in the terminal
- IDE muted-text hints (types, ownership words and wait points the compiler worked out for you)
- IDE hover tooltips on muted text or any other marked-up element
- Lint suggestions (typo fixes, style hints, speed hints)
- Generated documentation

**One wording per idea**: each concept has one standard explanation, used wherever it appears. Don't write one explanation for the compiler, another for the IDE tooltip, and a third for the docs. The standard wording lives in one place, and every other surface reuses it.

**Example** — hovering the muted `share` hint on a call that passes a `const player`:

> **WHAT**: The compiler chose `share` here because `player` is declared `const`. The function gets read-only access, and you keep ownership.
>
> **WHAT INSTEAD**: Nothing to type here — `share` is written only in a function's signature, never at the call. Click to jump to `heal`'s signature, where the `share` keyword is written (or can be added if the signature has none yet).
>
> **WHY**: A `const` variable can only give read-only access. If `heal`'s signature declared `lend` (borrow to change it) instead, passing this `const` variable would be a compile error: "`player` is `const` — `heal` needs to mutate it but `const` blocks mutation."

**Why**: People learn at the moment of feedback. A developer who just broke an ownership rule is ready to understand ownership. A developer who just wrote `Map<String, Number>` with keys that never change is ready to learn why a `shape` is faster. That is the best moment to teach — not in a doc read two weeks earlier, and not after the bug ships. IDE hints bring that coaching to every keystroke, not only to errors.

Teaching is a core goal of the language. The full reasoning, the required three-part message format, and the long-term hope that Yinz becomes a language for learning to program are in [REF-teaching-mission.md](../../reference/REF-teaching-mission.md).

## Rule 4: Self-documenting syntax

**Why**: A keyword you can guess beats one you must look up. `lend` in a signature says "this function borrows the value to change it" in one plain word. Every design decision should aim for guessable.

## Rule 5: Human-readable over programmer jargon

**Why**: Yinz is meant to be learnable by someone who has never programmed. Every term that needs computer-science background is a barrier. Plain English words are easy to remember and to guess, and need no prior knowledge.

## Rule 6: Zero-cost abstractions

**Why**: If convenience costs speed, developers will skip the readable path in hot code. Zero-cost means the right choice and the fast choice are always the same choice.

**Clarification — this is not a relaxation**:

- "Zero-cost ABSTRACTIONS" means the abstraction adds no cost beyond hand-written code. It does NOT mean "no feature has any cost."
- A feature costs what it costs: counting how many owners share a value, scheduling background work, and bookkeeping for memory pools all have a price. You pay it whether you write that code by hand or the compiler writes it for you.
- Work the compiler does while compiling adds no cost while the program runs. When the compiler chooses `share` for a call, the machine code is identical to writing `share` in the function's signature yourself.
- The comparison is "what would a careful low-level programmer write by hand," not "the smallest cost anyone could imagine." Memory safety has a cost, and that cost is the bar, not zero.
- **A design that costs more than hand-written code needs Chief's confirmation, recorded in the commit and the feature's IMP design doc.** Rule 6 is not a softer "zero-cost".

Choices the compiler makes for you (sharing a value across tasks with an owner count, waiting on slow calls) are not zero-cost violations: the cost belongs to the feature underneath, not to the compiler choosing it.

## Rule 7: Efficiency first, dynamic after

**Why**: Someone who has never programmed does not know which choices are fast. If fixed arrays are the default, a map lookup is visibly a different type, and the compiler suggests shapes over maps, then beginner code is fast by default. Experienced developers can always opt in to dynamic behavior when they need it.

**Corollary — automatic upgrade**: when the compiler can prove that a stricter or faster form of your code fits how you actually use it, it uses that form automatically AND shows you the choice. Three things happen: (1) the compiled code silently uses the faster form, (2) a muted IDE hint shows what was chosen (when you could type the explicit form), (3) a lint suggestion teaches you to write the explicit form. Yinz promises to be fast by design, even for beginners, and this pattern delivers it. An upgrade with no teaching is magic, and a suggestion with no upgrade punishes laziness. Yinz does both.

## Rule 8: Compiler does the hard work

**Why**: Turning "what you write" into "what runs" should be the compiler's job. Developers shouldn't have to hand-tune speed that the compiler can work out itself.

## Rule 9: Step-by-step over chaining

**Why**: A chain is hard to debug because you can't look at the middle. One step per line gives every intermediate result a name and a place to inspect it, and the compiler removes any speed difference.

## Rule 10: Capital letter = type

**Why**: Zero-cost scannability. Reading code is faster when casing shows what a name is. No context-reading required to tell a module call from a type annotation. Any pair of eyes — experienced or new — instantly knows what category they're looking at.

## Rule 11: Dot-first design

**Why**: Autocomplete teaches the language. A developer who types `.` after a value sees every function whose first parameter matches that value. No documentation lookup needed. `player.heal(20)` (a shortcut for `heal(player, 20)`) shows up when you type `.` after a Player.

## Rule 12: Most intuitive syntax

**Why**: Syntax a newcomer would guess needs no learning, and that is what makes Yinz easy. Programmers, tutorials and AI coding tools have never seen an invented form, so it has to earn that cost. `let`, `const` and backtick interpolation are guessable and already widely used.

## Rule 13: Fast to type

**Why**: Developer experience matters. A language that's pleasant to write gets used. `function` over `fn` is worth the extra characters because it's immediately readable — but ceremony that adds nothing (like `Optional<T>` vs `Maybe T`) should be cut.

---

## The non-object-oriented model

Values store no functions, so nothing extra is stored per value and ownership stays simple. The function is chosen while compiling unless you ask for `dynamic`.

`dynamic Foo` chooses the function at run time, through a table kept for each shape and contract pair.

Choosing between same-named functions by argument type is covered in [`IMP-type-system.md`](IMP-type-system.md).
