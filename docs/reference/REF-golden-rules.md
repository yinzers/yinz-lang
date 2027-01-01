---
name: "REF-golden-rules"
description: "The 13 rules, each with a one-line why."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Golden Rules — Reference

The 13 rules, each with a one-line why.

Yinz is meant to be both the easiest and the fastest low-level language, and no other language is the standard Yinz has to match.

---

## Yinz is NOT object-oriented

Before you read the 13 rules, know this: **Yinz is data shapes plus standalone functions, with a dot-call shortcut.** It is not object-oriented.

- A shape holds data fields and, if you want, contract signatures. **A shape never holds function bodies.**
- Functions are declared on their own, at the top level of a file or module. `value.method()` is a shortcut for `method(value)`. Both forms are legal and mean the same thing.
- `extends` shares data fields only. A child shape gets its parent's fields. Behavior comes from standalone functions, and each function needs its own name.
- **There is no `override` keyword.** Two functions with the same name in one file are a compile error, whatever their parameter types.
- `follows` is checked by matching function signatures. A shape follows a contract when standalone functions with matching signatures exist.
- `dynamic Foo` chooses the function at run time. When the compiler knows the exact shape, it picks the function while compiling instead.

Values store no functions, so nothing extra is stored per value and ownership stays simple. The function is chosen while compiling unless you ask for `dynamic`. `player.heal(20)` compiles to the standalone function `heal(player, 20)`.

Where the 13 rules below say "method" or "dispatch", read it this way: a method is a function, and the function is found by its name alone (each name is unique per file), or through the contract for `dynamic Foo`.

---

**1. No garbage collector**
Ownership-based memory management only. One memory model, no two-tier complexity.

*Why*: Ownership is predictable and adds no cost while the program runs.

---

**2. Compile-time safety**
Every check that can run at compile time does. A failure that can't (file and network problems, bugs like division by zero) is explicit: `errors` or a task-isolated panic. No silent runtime failure.

*Why*: A crash in production at 3am costs far more than a compile error while you are writing the code.

---

**3. The compiler is a teacher**
Errors and IDE teaching hints explain what went wrong (or what's happening) AND why. Every compiler message AND every IDE hint answers three questions: WHAT happened (or is happening), WHAT to do instead (or how to write it out), and WHY. The WHY is specific to the code in front of you, not generic.

The rule applies to every teaching surface:

- Compile errors and warnings in the terminal
- IDE muted-text hints (types, ownership words and wait points the compiler worked out for you)
- IDE hover tooltips on muted text or any other marked-up element
- Lint suggestions (typo fixes, style hints, speed hints)
- Generated documentation

Each concept has one standard wording, used on every surface.

*Why*: People learn at the moment of feedback.

See [REF-teaching-mission.md](REF-teaching-mission.md) for the three-part message format and the teaching mission.

---

**4. Self-documenting syntax**
Every keyword, function, and pattern should read clearly to someone who has never programmed. If a line needs docs to explain it, the design failed.

*Why*: A keyword you can guess beats one you must look up.

---

**5. Human-readable over programmer jargon**
`options` not `enum`. `follows` not `implements`. `Nothing` not `void`. If a non-programmer could guess a keyword's meaning, the naming is right.

*Why*: Every term that needs computer-science background is a barrier to someone who has never programmed.

---

**6. Zero-cost abstractions**
High-level syntax compiles to what a careful Rust/C++ programmer would write by hand. The features themselves cost what they inherently cost.

*Why*: If convenience costs speed, developers skip the readable path.

---

**7. Efficiency first, dynamic after**
The default behavior is always the most performant option. Developers opt INTO slower/flexible behavior explicitly.

*Why*: Someone who has never programmed does not know which choices are fast.

**Automatic upgrade**: when the compiler can prove that a stricter or faster form of your code fits how you actually use it, it uses that form automatically AND shows you the choice. The compiled code uses the faster form, a muted IDE hint shows what was chosen (when you could type the explicit form), and a lint suggestion teaches you to write the explicit form. Examples: an `Array<T>` that never grows is compiled as `Fixed<T>`; a `let` that is never reassigned is treated as `const`; hot field-access loops get a faster memory layout; a value shared across tasks gets an owner count.

---

**8. Compiler does the hard work**
Smart defaults everywhere. Types worked out inside function bodies, operation fusion, optimal memory layout.

*Why*: Turning "what you write" into "what runs" is the compiler's job.

---

**9. Step-by-step over chaining**
No method chaining. Each operation gets its own line with a named variable. The compiler merges sequential steps into a single fast pass.

*Why*: A chain hides the middle, where you can't look at it:

```ynz
shape Player {
  name: String
  health: Int
}

function entrypoint() -> Nothing {
  let first: Player = { name: `Ana`, health: 100 }
  let players: Array<Player> = [first]
  let health = players.get(0).health
  print(health.toString())
}
```

Output:

```text
100
```

One step per line gives every intermediate result a name and a place to inspect it:

```ynz
shape Player {
  name: String
  health: Int
}

function entrypoint() -> Nothing {
  let first: Player = { name: `Ana`, health: 100 }
  let players: Array<Player> = [first]
  let player = players.get(0)
  let health = player.health
  print(health.toString())
}
```

Output:

```text
100
```

---

**10. Capital letter = type. Everything else = lowercase.**
Scan any line of code. Capital letter = type. No capital = not a type. Modules are lowercase (`request`, `file`, `math`). Types are PascalCase, built-in types included (`Player`, `Response`, `Date`, `Int`, `String`, `Array<T>`). Functions, variables, keywords — all lowercase. The same base name can exist in both casings: `Date` is the type, `date` is the module; `Request` is the type, `request` is the module; `Range` is the type, `range` is the function.

*Why*: Casing shows what a name is without reading context.

---

**11. Dot-first design**
If something can be `.method()` with autocomplete, it should be. No cryptic symbols, no keywords to memorize.

*Why*: Autocomplete teaches the language: `player.heal(20)` (a shortcut for `heal(player, 20)`) shows up when you type `.` after a Player.

---

**12. Most intuitive syntax**
Choose the syntax that someone who has never programmed would most likely guess, drawing on any language. Invent a new form only when it is clearly more obvious than anything that exists, not merely different. TypeScript is a good source of guessable forms, not the measure.

*Why*: Syntax a newcomer would guess needs no learning.

---

**13. Fast to type**
Quick to write without sacrificing readability.

*Why*: A language that's pleasant to write gets used.
