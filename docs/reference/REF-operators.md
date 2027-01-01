---
name: "REF-operators"
description: "User-facing reference listing every Yinz operator (arithmetic, comparison, boolean, bitwise, assignment) with usage and precedence details."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-20"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Operators

---

## All operators at a glance

```text
// Arithmetic
+    -    *    /    %

// Comparison
==    !=    <    >    <=    >=

// Boolean
and    or    not

// Bitwise
&    |    ^    ~    <<    >>

// Assignment
=
```

---

## Boolean operators

```ynz
let active = true
let verified = true
let isAdmin = false
let isModerator = true
let loggedIn = true
let banned = false

if (active and verified) {
  print(`Access granted`)
}

if (isAdmin or isModerator) {
  print(`Editing allowed`)
}

if (not loggedIn) {
  print(`Please log in`)
}

// Combined — add parentheses when it helps
if (active and (isAdmin or isModerator) and not banned) {
  print(`Full access`)
}
```

`and` is true when both sides are true. `or` is true when at least one side is true. `not` turns true into false and false into true.

`and` and `or` stop early. `and` checks its right side only when the left side is true. `or` checks its right side only when the left side is false. A right side that needs the left side to be true is safe: `figure is Circle and figure.radius > 4.0`.

`not` covers everything to its right up to the next `and` or `or`, so `not active == verified` means `not (active == verified)`. To use the result of `not` as one side of a comparison, put it in parentheses: `active == (not verified)`.

The symbols `&&`, `||` and `!` are not Yinz. Writing one is a compile error that tells you which word to use. `!=` still means "is not equal to".

A single `|` is the bit operation on numbers. Union types use the word `or`: `shape Shape = Circle or Square`.

---

## Bitwise operators

Bitwise operators work on the individual bits (the 0s and 1s) of a whole number. They are for permissions, flags, color channels and binary data formats:

```ynz
let readFlag = 1
let writeFlag = 2
let value = 200
let mask = 15

let combined = readFlag | writeFlag  // bitwise or — turn on every bit set in either
let masked = value & 0xFF            // bitwise and — keep only the bits set in both
let toggled = value ^ mask           // bitwise xor — flip the bits set in mask
let inverted = ~value                // bitwise not — flip every bit
let doubled = value << 1             // shift left — move bits left, which doubles the number
let halved = value >> 1              // shift right — move bits right, which halves the number
print(combined)
print(masked)
print(toggled)
print(inverted)
print(doubled)
print(halved)
```

**Boolean and bitwise operators are separate:**

| Purpose | Operator | Example |
|---------|----------|---------|
| Boolean and | `and` | `if (active and verified)` |
| Boolean or | `or` | `if (isAdmin or isModerator)` |
| Boolean not | `not` | `if (not banned)` |
| Bitwise and | `&` | `value & 0xFF` |
| Bitwise or | `\|` | `readFlag \| writeFlag` |
| Bitwise xor | `^` | `value ^ mask` |
| Bitwise not | `~` | `~value` |
| Shift left | `<<` | `value << 4` |
| Shift right | `>>` | `value >> 1` |

**Permissions example:**
```ynz
const readPermission: Int = 1
const writePermission: Int = 2
const executePermission: Int = 4

let permissions = readPermission | writePermission     // 3 — has read and write
let canRead = (permissions & readPermission) != 0      // true — read is one of the permissions
permissions = permissions | executePermission          // add execute
permissions = permissions & ~writePermission           // remove write
print(canRead)                                         // true
print(permissions)                                     // 5
```

Put parentheses around `permissions & readPermission`. Without them, `!=` runs first (see the order below), and the compiler stops with an error.

---

## No compound assignment or increment

`+=`, `-=`, `++` and `--` do not exist. Write the whole assignment out:

```ynz
let score: Int = 1
score = score + 5    // not `score += 5`
score = score - 1    // not `score -= 1`
print(score)
```

Writing `score += 5` is a compile error:

```ynz error
function entrypoint() -> Nothing {
  let score: Int = 1
  score += 5
  print(score)
}
```

The compiler stops with:

```text
Error: `+=` is not supported in Yinz.
   ╭─[ main.ynz:3:9 ]
   │
 3 │   score += 5
   │         ─┬
   │          ╰── Use `x = x + n` instead.
   │
   │ Note: Compound assignment and increment operators are not part of the Yinz language. Step-by-step assignment on its own line makes the intent explicit.
───╯
```

The other three give the same kind of message with their own first line and fix:

| You write | Error | Use instead |
|-----------|-------|-------------|
| `score -= 1` | `-=` is not supported in Yinz. | `x = x - n` |
| `score++` | `++` is not supported in Yinz. | `x = x + 1` |
| `score--` | `--` is not supported in Yinz. | `x = x - 1` |

There is one assignment operator: `=`. Every change to a variable is written out.

---

## Operator precedence: which operator goes first

Precedence is the order in which operators run when a line has more than one. The ones higher in this list run first, as in school math:

```text
1.  ()                   // parentheses
2.  ~                    // bitwise not (a minus sign in front of a value sits at this level too)
3.  *  /  %              // multiply, divide, remainder
4.  +  -                 // add, subtract
5.  <<  >>               // bit shifts
6.  <  >  <=  >=         // comparison
7.  ==  !=               // equality
8.  &                    // bitwise and
9.  ^                    // bitwise xor
10. |                    // bitwise or
    not                  // boolean not: covers everything listed above this line
11. and                  // boolean and
12. or                   // boolean or
```

When in doubt, add parentheses. `and` runs before `or`, so `isAdmin or isMember and hasTicket` means `isAdmin or (isMember and hasTicket)`:

```ynz
let isAdmin = false
let isMember = true
let hasTicket = true
let canEnter = isAdmin or isMember and hasTicket
print(canEnter)    // true
```

Bitwise `&` runs after `!=`, so a missing pair of parentheses is a compile error:

```ynz error
function entrypoint() -> Nothing {
  let permissions: Int = 3
  let readPermission: Int = 1
  let canRead = permissions & readPermission != 0
  print(canRead)
}
```

The compiler stops with:

```text
Error: `&` cannot be used with `Int` and `Boolean`.
   ╭─[ main.ynz:4:17 ]
   │
 4 │   let canRead = permissions & readPermission != 0
   │                 ────────────────┬────────────────
   │                                 ╰────────────────── Check that both sides have the same type.
   │
   │ Note: Yinz does not convert between types automatically. Both sides of an expression must have the same type.
───╯
```

---

## `print()` always works

You can print any value. You don't need any extra code.

**Shapes** print as `ShapeName { field: value, field: value }`:

```ynz
shape Player {
  name: String
  health: Int
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Alice`, health: 100 }
  print(player)    // Player { name: Alice, health: 100 }
}
```

**Arrays** print as `[elem1, elem2, ...]`. An array with more than 20 items prints the first 20, then how many more there are:

```ynz
let scores: Array<Int> = [82, 91, 74, 88]
print(scores)               // [82, 91, 74, 88]

let bigArray: Array<Int> = []
let next: Int = 0
while (next < 1000) {
  bigArray.add(next)
  next = next + 1
}
print(bigArray)             // [0, 1, 2, ... 19, ... and 980 more]
```

**Options** cannot be printed directly. Turn the choice into a string with `.toString()` first. The result is the display text if one was declared, otherwise the choice's name:

```ynz
options Timeframe {
  daily: `Daily`
  weekly
}

function entrypoint() -> Nothing {
  print(Timeframe.daily.toString())     // Daily    (declared as daily: `Daily`)
  print(Timeframe.weekly.toString())    // weekly   (no display text declared)
}
```

To print a shape your own way, write a function that returns a `String` and use `${...}` in a backtick string:

```ynz
shape Player {
  name: String
  health: Int
}

function describe(share self: Player) -> String {
  return `${self.name} (HP: ${self.health})`
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Alice`, health: 100 }
  print(player.describe())    // Alice (HP: 100)
}
```

---

## Comparing with `==`

`==` checks the types as well as the values. Comparing two different types is a compile error:

```ynz error
function entrypoint() -> Nothing {
  let input: String = `5`
  let count: Int = 5
  if (input == count) {
    print(1)
  }
}
```

The compiler stops with:

```text
Error: `==` cannot be used with `String` and `Int`.
   ╭─[ main.ynz:4:7 ]
   │
 4 │   if (input == count) {
   │       ───────┬──────
   │              ╰──────── Check that both sides have the same type.
   │
   │ Note: Yinz does not convert between types automatically. Both sides of an expression must have the same type.
───╯
```
