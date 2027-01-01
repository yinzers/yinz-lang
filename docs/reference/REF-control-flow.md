---
name: "REF-control-flow"
description: "If, when, loops and early returns. That's it."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-20"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---


# Control Flow

`if` asks a yes/no question. `when` picks one of several cases. Loops. Early returns. That's it.

Most examples on this page use this shape:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }
  print(player.name)
}
```

Output:

```text
Ana
```

---

## Simple `if` — conditions and early returns

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

function check(lend player: Player) -> Nothing {
  if (player.health <= 0) {
    return
  }

  if (player.banned) {
    return
  }

  print(`${player.name} may play`)
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }
  check(player)
}
```

Output:

```text
Ana may play
```

Parentheses around the condition are required. Curly braces always required.

There is no `else` block. Instead, handle one case and return, then let the code carry on for the other case:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

// Return early
function describe(share player: Player) -> String {
  if (player.health <= 0) {
    return `dead`
  }
  return `alive`
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }
  print(describe(player))
}
```

Output:

```text
alive
```

When you can't return (you need to keep going after both cases), set a starting value first and change it inside the `if`:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }

  // Set a starting value, then change it
  let message = `in danger`
  if (player.health > 50) {
    message = `healthy`
  }
  print(message)
}
```

Output:

```text
healthy
```

Two patterns, zero `else` blocks. Your code stays flat and easy to read.

---

## Early returns — the main way to handle branches

Handle the unusual cases first and return. The normal path then stays at the left edge with no extra indenting:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

function processPlayer(lend player: Player) -> Nothing {
  if (player.health <= 0) {
    return
  }

  if (player.banned) {
    return
  }

  player.score = player.score + 10
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }
  processPlayer(player)
  print(player.score)
}
```

Output:

```text
130
```

---

## Boolean operators

```ynz
shape Player {
  name: String
  health: Int
  score: Int
  active: Boolean
  banned: Boolean
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 80, score: 120, active: true, banned: false }

  if (player.active and player.health > 0) {
    print(`both must be true`)
  }

  if (player.banned or not player.active) {
    print(`either can be true`)
  }

  if (not player.active) {
    print(`negation`)
  }

  // Combined
  if (player.active and (player.score > 100 or player.health > 50) and not player.banned) {
    print(`full access`)
  }
}
```

Output:

```text
both must be true
full access
```

Boolean conditions use three words:

| Word | Meaning |
|------|---------|
| `and` | both sides must be true |
| `or` | at least one side must be true |
| `not` | flips true to false and false to true |

Between two types, `or` builds a union (`shape Figure = Circle or Square`). Between two conditions, it is the yes/no check above.

---

## `when` — pick one of several cases

When you want to pick one of several cases by a value, use `when`, with `=>` arrows inside the block. `if` asks one yes/no question; `when` picks one case from a list.

**Comparing `options` values:**

```ynz
options Status { active, inactive, banned }

function entrypoint() -> Nothing {
  let status: Status = Status.inactive
  when (status) {
    active => print(`online`)
    inactive => print(`offline`)
    banned => print(`banned`)
  }
}
```

Output:

```text
offline
```

**Comparing the kinds in a union — `is` tells the compiler which kind it is:**

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle or Square

function getArea(share figure: Figure) -> Number {
  when (figure) {
    is Circle => return figure.radius * figure.radius * 3.14159
    is Square => return figure.side * figure.side
  }
}

function entrypoint() -> Nothing {
  let square: Square = { side: 3.0 }
  let figure: Figure = square
  print(getArea(figure))
}
```

Output:

```text
9.00
```

After `is Circle`, the compiler knows `figure` is a `Circle`. Use `.radius` directly — no conversion and no `.value`. When every arm of a `when` over a union or `options` value returns, the `when` covers every case and the function needs no `return` after it. See [Union Types](REF-unions.md).

**Comparing plain values — use `else =>` for everything else:**

```ynz
function report(statusCode: Int) -> Nothing {
  when (statusCode) {
    200 => print(`ok`)
    404 => print(`not found`)
    500 => print(`server error`)
    else => print(`unexpected: ${statusCode}`)
  }
}

function entrypoint() -> Nothing {
  report(404)
  report(418)
}
```

Output:

```text
not found
unexpected: 418
```

`else =>` is only valid inside `when` blocks. It is never a standalone `else { }` block.

**A case with several lines — use curly braces:**

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle or Square

function getSide(share figure: Figure) -> Number {
  when (figure) {
    is Circle => {
      let radius = figure.radius
      return radius * 2.0
    }
    is Square => {
      return figure.side
    }
  }
}

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 1.5 }
  let figure: Figure = circle
  print(getSide(figure))
}
```

Output:

```text
3.00
```

---

## Every case must be handled — for options and unions

For `options` and for unions, the compiler checks that you handled every case:

```ynz error
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle or Square

function sideCount(share figure: Figure) -> Int {
  when (figure) {
    is Circle => return 0
  }
  return -1
}

function entrypoint() -> Nothing {
  let square: Square = { side: 1.0 }
  let figure: Figure = square
  print(sideCount(figure))
}
```

The compiler stops with:

```text
Error: Non-exhaustive union `when` — 1 variant is not handled: Square.
    ╭─[ main.ynz:12:9 ]
    │
 12 │   when (figure) {
    │         ───┬──
    │            ╰──── Add the missing arms (e.g. `is Square =>`) or add an `else =>` default arm.
    │
    │ Note: The compiler knows every union variant at compile time. A missing arm means some values silently fall through — likely a bug.
────╯
```

For `options`, the error names the options type and the missing cases:

```ynz error
options Status { active, inactive, banned }

function entrypoint() -> Nothing {
  let status: Status = Status.active
  when (status) {
    active => print(`online`)
  }
}
```

The compiler stops with:

```text
Error: Non-exhaustive options `when` — `Status` has 3 variants; 2 are not handled: inactive, banned.
   ╭─[ main.ynz:5:9 ]
   │
 5 │   when (status) {
   │         ───┬──
   │            ╰──── Add the missing arms (e.g. `inactive =>`) or add an `else =>` default arm.
   │
   │ Note: The compiler knows every variant at compile time. A missing arm means some values would silently fall through — likely a bug.
───╯
```

For plain values (numbers, strings), the compiler can't list every possible value, so it doesn't check. Use `else =>` to cover everything else.

---

## for — loop over a collection

```ynz
function entrypoint() -> Nothing {
  let names: Array<String> = [`Alice`, `Bob`]
  for (name in names) {
    print(name)
  }
}
```

Output:

```text
Alice
Bob
```

`name` is a new variable that exists only inside the loop. The compiler works out its type from the collection.

---

## while — loop until a condition is false

```ynz
function entrypoint() -> Nothing {
  let health = 100
  while (health > 0) {
    health = health - 40
    print(health)
  }
}
```

Output:

```text
60
20
-20
```
