---
name: "IMP-teaching-mission"
description: "Design decisions behind the teaching mission: why the compiler and the IDE both teach, and how it connects to golden rules 3, 4, 5 and 8."
tags:
  - "yinz-compiler"
created_at: "2027-01-01"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Teaching Mission — Design Decisions

User spec: [`docs/reference/REF-teaching-mission.md`](../../reference/REF-teaching-mission.md)

---

## Yinz Teaches, Not Only Checks

A language can teach its syntax. Yinz also teaches the user to write better programs while using it. Four things combine to do that: easy syntax, real systems skills (ownership, no garbage collector, native compilation), compile-time safety, and an editor that explains everything. The teaching mission ties them together.

---

## Both Compiler Errors and IDE Muted Hints Teach

- **Teaching after a mistake (compiler errors)** starts when the user writes something wrong. It is useful, but it comes after the mistake.
- **Teaching before a mistake (IDE muted hints)** shows up on every keystroke of valid code. The user learns how Yinz works by reading their own code with the compiler's choices written on it.

Both are required. Error messages fix misunderstandings; muted hints prevent them. Both use the same WHAT / WHAT INSTEAD / WHY wording (golden rule 3), written once and reused on every surface.

---

## How It Connects to the Golden Rules

- **Rule 3 (the compiler is a teacher)**: a direct match. The teaching mission goes beyond explaining errors after the fact: it also teaches through suggestions while the code is valid.
- **Rule 4 (self-documenting syntax)**: about how code reads. The teaching mission is the next layer: not only readable, but explaining itself as the user reads.
- **Rule 5 (human-readable over jargon)**: about the words in the language. The teaching mission holds compiler messages to the same standard.
- **Rule 8 (compiler does the hard work)**: about speed. The teaching mission adds: tell the user WHAT the compiler did and WHY.

The teaching mission is what ties rules 3, 4 and 5 into one identity.
