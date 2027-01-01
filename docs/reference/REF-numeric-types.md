---
name: "REF-numeric-types"
description: "Yinz has three numeric types. Pick the one that matches what your values represent."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Numeric Types

Yinz has three numeric types. Pick the one that matches what your values represent.

---

## Number — the default (exact decimal arithmetic)

`Number` is the default. It does its math in base 10, the way you do on paper, so you get no surprises from floating point (the way computers usually store decimals):

```ynz
let price = 0.1 + 0.2              // 0.3 — exact, not 0.30000000000000004
let tax = 19.99 * 0.07             // 1.3993 — exact
let change = 100.00 - 99.99        // 0.01 — exact
print(price)
print(tax)
print(change)
```

Use `Number` for anything where the exact value matters: money, measurements, user-facing numbers, or any case where you're not sure which type to pick.

---

## Why `Float` rounds and `Number` doesn't

Adding `0.1 + 0.2` as a `Float` gives `0.30000000000000004`, not `0.3`.

That isn't a bug. `Float` stores decimal numbers in **binary** (base 2, the 0s and 1s a computer uses), and most decimals can't be written exactly in binary.

It's the same reason `1/3` is `0.3333333...` forever in everyday base 10: it never ends. In binary, `0.1` is:

```text
0.0001100110011001100110011001100110011...   (the 0011 repeats forever)
```

A computer has to stop somewhere, so it stores the closest value it can. For `0.1` as a 64-bit `Float`, that is:

```text
0.1000000000000000055511151231257827021181583404541015625
                  ↑ what's actually in memory, not 0.1
```

Add two slightly-wrong values and the small errors add up: `0.30000000000000004`.

**`Number` avoids this** by storing values in base 10. It stores `0.1` as three exact pieces: positive, digits `1`, and a decimal point moved one place left. The math runs on whole-number digits, so nothing is lost to rounding.

You only lose precision if a result needs more digits than the limit (34 digits by default, far more than everyday math needs). When that happens, the result is rounded the same way every time: to the nearest digit, and to the even digit when exactly halfway (the IEEE 754 standard's rule).

---

## Number<N> — higher precision when you need it

For science, physics simulations, or any work that needs more than 34 digits of precision, use `Number<N>`:

```ynz
let position: Number<70> = 0.0000000000000001
let precise: Number<200> = 1.5
print(position)
print(precise)
```

`N` is the number of significant digits (the digits that count, ignoring leading zeros).

`Number` is the same as `Number<34>`.

**Maximum precision: `Number<4096>`.** Larger values are a compile error:

```ynz error
function entrypoint() -> Nothing {
  let huge: Number<5000> = 0.001
  print(huge)
}
```

The compiler stops with:

```text
Error: `Number<5000>` asks for 5000 digits of precision, but `Number<N>` allows only 1 to 4096.
   ╭─[ main.ynz:2:20 ]
   │
 2 │   let huge: Number<5000> = 0.001
   │                    ──┬─
   │                      ╰─── lint: out-of-precision-literal
   │
   │ Note: Write `Number<4096>`, or any whole number from 1 to 4096 that covers the digits you need. — A `Number<N>` value takes memory in proportion to N, and every calculation on it gets slower as N grows. Stopping N at 4096 keeps each value to about 1.7 KB and each calculation fast, and 4096 digits is far more than everyday math, money or physics needs.
───╯
```

**Mixing precisions in math** gives the higher precision automatically:

```ynz
let shortValue: Number<34> = 1.0
let longValue: Number<100> = 2.0
let total = shortValue + longValue    // total is Number<100> — no precision lost
print(total)
```

---

## Float — fast binary arithmetic (opt-in)

`Float` stores numbers in binary. It is faster than `Number`, but it has the binary rounding errors described above:

```ynz
let gravityPull: Float = 9.81
let seconds: Float = 2.5
let velocity: Float = gravityPull * seconds    // fast — tiny rounding is acceptable here
print(velocity)                                // 24.525000000000002

let width: Float = 1.5
let twice: Float = 2.0
let height: Float = width * twice              // graphics/physics — speed over precision
print(height)
```

Use `Float` when:
- You're doing graphics, physics, or simulations
- You've measured that `Number` is too slow and a tiny rounding error is acceptable

---

## Int — whole numbers only

`Int` has no decimal point. Use it for counts, indices, loop counters — anything that must be a whole number:

```ynz
let count: Int = 42
let index: Int = 0
let score: Int = 100
print(count + index + score)
```

Range: `Int.min` to `Int.max` — roughly ±9.2 × 10^18 (about nine quintillion). That is plenty for any count you'd write by hand.

Assigning a decimal to an `Int` is a compile error:

```ynz error
function entrypoint() -> Nothing {
  let count: Int = 3.5
  print(count)
}
```

The compiler stops with:

```text
Error: This value is `Number`, but `count` is declared as `Int`.
   ╭─[ main.ynz:2:20 ]
   │
 2 │   let count: Int = 3.5
   │                    ─┬─
   │                     ╰─── Change the annotation to `Number`, or use a different value.
   │
   │ Note: The value on the right side must match the type annotation on the left.
───╯
```

---

## Int overflow

*Overflow* means a result is too big for an `Int` to hold. By default the program stops with a panic (a crash that stays inside one task), in debug and release builds alike:

```ynz
function entrypoint() -> Nothing {
  let count: Int = Int.max
  count = count + 1
  print(count)
}
```

Running it stops the task with:

```text
RUNTIME ERROR: Int overflow in '+' at <file>:<line>:<column>

  The value wrapped past the maximum (or minimum) for this type.

  Use .wrappingAdd() if wrap-around is intentional.

  Why: Yinz panics on integer overflow by default to prevent silent data corruption.
```

The `<file>:<line>:<column>` part stands for the file path and source position the message prints. The same message appears for `-` and `*`.

When you want the number to jump to the other end of the range, or stop at the limit, ask for it by name:

```ynz
let highest: Int = Int.max
let jumped = highest.wrappingAdd(1)      // jumps to Int.min
let capped = highest.saturatingAdd(1)    // stays at Int.max
print(jumped)
print(capped)
```

Subtract and multiply work the same way:

| Function | Behavior |
|----------|----------|
| `.wrappingAdd(amount)`, `.wrappingSub(amount)`, `.wrappingMul(amount)` | Jumps to the other end of the range on overflow |
| `.saturatingAdd(amount)`, `.saturatingSub(amount)`, `.saturatingMul(amount)` | Stops at Int.max / Int.min |

Jumping to the other end of the range is rare (it is mostly for hashing and encryption), so you ask for it by name where you need it.

### Overflow checks the compiler leaves out

When the compiler can show that an `Int` `+`, `-` or `*` can never overflow, it leaves that calculation's overflow check out and the program runs faster. It can show this when every number in the calculation has known limits, for example a loop counter that stops at a limit written in the code, or a `let` you never change:

```ynz
function entrypoint() -> Nothing {
  let reps: Int = 1000
  let i: Int = 0
  let total: Int = 0
  while (i < reps) {
    total = total + (i % 7) + 1
    i = i + 1
  }
  print(total.toString())
}
```

This prints `3997`. Here `total` can never get near `Int.max`, so none of the three additions is checked. If `reps` is only known while the program runs, such as a function parameter, the additions that use it keep their check. The program prints the same output and stops with the same error either way. The suggestion `int-overflow-checks-removed` tells you when a loop limit you wrote made this possible. There is nothing to change.

A loop that adds up fields of a long list keeps every check too, but the compiler may check once after the loop instead of on every addition:

```ynz
shape Player {
  gold: Int
  level: Int
}

function totalWealth(share players: Array<Player>) -> Int {
  let total = 0
  for (player in players) {
    total = total + player.gold + player.level
  }
  return total
}

function entrypoint() -> Nothing {
  let players: Array<Player> = [{ gold: 10, level: 2 }, { gold: 5, level: 1 }]
  print(totalWealth(players))
}
```

If any sum would have gone too big, you get the same error on the same line as with a check on every addition. The suggestion `int-loop-checks-batched` tells you when this happens. There is nothing to change; keep the body of the loop to additions and subtractions to keep the speed.

---

## When to use which

| What you're working with | Type |
|--------------------------|------|
| Money, prices, financial math | `Number` |
| Any general math where you want exact results | `Number` |
| Physics requiring >34 digits | `Number<70>` (or higher up to 4096) |
| Not sure | `Number` |
| Loop counters, array indices, counts of things | `Int` |
| Graphics positions, colors, transforms | `Float` |
| Physics simulations (where speed matters more than 34th-digit accuracy) | `Float` |
| Machine learning | `Float` |

When in doubt, use `Number`. The IDE suggests the others when it would help.

---

## Types the compiler picks for you

If you don't write a type, the compiler picks a numeric type from the value:

```ynz
let playerCount = 42       // the compiler picks Int
let taxRate = 0.07         // the compiler picks Number
let gravity: Float = 9.81  // you asked for Float
print(playerCount)
print(taxRate)
print(gravity)
```

Mixing numeric types in one expression is a compile error — you must convert one side yourself:

```ynz error
function entrypoint() -> Nothing {
  let wholeCount: Int = 42
  let rate: Number = 1.5
  let total = wholeCount + rate
  print(total)
}
```

The compiler stops with:

```text
Error: `+` cannot be used with `Int` and `Number`.
   ╭─[ main.ynz:4:15 ]
   │
 4 │   let total = wholeCount + rate
   │               ────────┬────────
   │                       ╰────────── Convert the `Int` to `Number`: `myInt.toNumber() + myNumber`
   │
   │ Note: Yinz does not convert between types automatically. Both sides of an expression must have the same type.
───╯
```

Write the conversion out and the same expression builds:

```ynz
let wholeCount: Int = 42
let rate: Number = 1.5
let total = wholeCount.toNumber() + rate   // Number + Number = Number
print(total)                               // 43.5
```

Because every conversion is written out, you never lose precision or change how a number behaves without seeing it.

To go the other way, from a `Float` to a `Number`, write `.toNumber()` on the `Float`. The `Number` holds the digits the `Float` prints, so `0.1` stays `0.1`, and a `Float` that already rounded keeps its rounding:

```ynz
let first: Float = 0.1
let second: Float = 0.2
let total: Float = first + second
let exact = total.toNumber()   // Number
print(exact)                   // 0.30000000000000004
```

A `Float` that holds no real value (not a number, or infinity) stops the task with an error when you call `.toNumber()` on it. See `REF-type-conversion` for how to check first.
