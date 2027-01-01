---
name: "REF-scope"
description: "Variables are block-scoped. There are no file-level variables or constants; share a fixed value with a function."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-20"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Scope

Variables are block-scoped. A file holds declarations only (functions, shapes, imports and exports), so there are no file-level variables.

---

## Block scoping

A variable lives only inside the block where it's declared. Once the block ends, the variable is gone:

```ynz error
function process(condition: Boolean) -> Nothing {
  let score = 10                     // lives for the whole function

  if (condition) {
    let bonus = 20                   // lives only inside this if block
    print(score + bonus)             // fine — score is accessible from the outer scope
  }

  print(bonus)
}

function entrypoint() -> Nothing {
  process(true)
}
```

The compiler stops with:

```text
Error: `bonus` is not defined.
   ╭─[ main.ynz:9:9 ]
   │
 9 │   print(bonus)
   │         ──┬──
   │           ╰──── not defined
   │
   │ Note: Check the spelling, or declare it: `let bonus = ...` — `bonus` has no declaration in scope. Declare it with `let bonus = ...` before using it, or check whether it's defined in a file you haven't imported yet.
───╯
```

A loop body is a block too. A variable declared inside it is new on each pass and is gone after the loop:

```ynz error
function process(items: Array<Int>) -> Nothing {
  for (item in items) {
    let nextItem = item + 1          // new variable each iteration
    print(nextItem)
  }

  print(nextItem)
}

function entrypoint() -> Nothing {
  let items: Array<Int> = [1, 2, 3]
  process(items)
}
```

The compiler stops with:

```text
Error: `nextItem` is not defined.
   ╭─[ main.ynz:7:9 ]
   │
 7 │   print(nextItem)
   │         ────┬───
   │             ╰───── not defined
   │
   │ Note: Check the spelling, or declare it: `let nextItem = ...` — `nextItem` has no declaration in scope. Declare it with `let nextItem = ...` before using it, or check whether it's defined in a file you haven't imported yet.
───╯
```

No surprises. See a `let`, know exactly where that variable lives, and you cannot use it before the line that declares it.

---

## No file-level variables

A `let` or `const` outside a function is a compile error:

```ynz error
const maxRetries = 3

function entrypoint() -> Nothing {
  print(maxRetries)
}
```

The compiler stops at the first problem with:

```text
Error: Unexpected `const` at the top level.
   ╭─[ main.ynz:1:1 ]
   │
 1 │ const maxRetries = 3
   │ ──┬──
   │   ╰──── Top-level code must be inside a `function`, `shape`, `import`, or `export` declaration.
   │
   │ Note: Yinz programs are made of functions and shapes. Only declarations are allowed at the top level.
───╯
```

More errors follow it, because `maxRetries` is never declared.

To share a fixed value across a whole file, write a function that returns it:

```ynz
function maxHealth() -> Int {
  return 100
}

function minHealth() -> Int {
  return 0
}

shape Player {
  name: String
  health: Int
}

function heal(lend player: Player) -> Nothing {
  player.health = maxHealth()
}

function isDead(share player: Player) -> Boolean {
  return player.health <= minHealth()
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Alice`, health: 0 }
  print(isDead(player))
  heal(player)
  print(isDead(player))
}
```

---

## Sharing a fixed value across files

Export the function, then import it. A project with two files, `constants.ynz` and `entrypoint.ynz`:

```ynz
// constants.ynz
export function maxHealth() -> Int {
  return 100
}

export function apiUrl() -> String {
  return `https://api.example.com`
}
```

```ynz excerpt
// entrypoint.ynz
import { maxHealth, apiUrl } from `constants`

function entrypoint() -> Nothing {
  print(maxHealth())
  print(apiUrl())
}
```

No special global keyword. The module system handles it. See [Modules](REF-modules.md).
