---
name: "REF-unions"
description: "A union type is a value that can be one of several different types."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-20"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---


# Union Types

A union type is a value that can be one of several different types. Each type in the union is called a *variant*.

---

## Defining a union

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Triangle {
  baseLength: Number
  height: Number
}

shape Figure = Circle | Square | Triangle

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 2.0 }
  let figure: Figure = circle
  print(`stored a figure`)
}
```

Output:

```text
stored a figure
```

`|` separates the variants. It reads as "Circle or Square or Triangle."

Put a shape value into a union with a `let` that names the union (`let figure: Figure = circle` above).

---

## Checking which variant you have — `is` tells the compiler which kind

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Triangle {
  baseLength: Number
  height: Number
}

shape Figure = Circle | Square | Triangle

function getArea(share figure: Figure) -> Number {
  if (figure) {
    is Circle => {
      return figure.radius * figure.radius * 3.14159
    }
    is Square => {
      return figure.side * figure.side
    }
    is Triangle => {
      return (figure.baseLength * figure.height) / 2.0
    }
  }
  return 0.0
}

function entrypoint() -> Nothing {
  let square: Square = { side: 3.0 }
  let figure: Figure = square
  let area = getArea(figure)
  print(area)
}
```

Output:

```text
9.00
```

After `is Circle`, the compiler knows `figure` is a `Circle`. Use `.radius` directly — no conversion and no `.value`.

A function that returns a value needs a `return` after the `if`, even when every variant has its own arm. The compiler does not count the arms as a return on every path.

### Checking one type with `is` in the condition

When you only care about one type, ask with `is` right in the `if` condition. Inside the body, the value is that type:

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle | Square

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 2.0 }
  let figure: Figure = circle
  if (figure is Circle) {
    print(figure.radius)
  }
}
```

Output:

```text
2.0
```

`figure is Circle` is `true` when the value is a `Circle`. This is the same check an `is Circle =>` arm makes, and it runs just as fast.

When a union has two types, "not a `Square`" means "a `Circle`", so the body of `if (not (figure is Square))` can use `figure.radius` too. A union of three types needs an arm or a check for each type you want to read.

You can also leave early. When the body always ends with `return`, the rest of the block knows the type:

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle | Square

function radiusOf(share figure: Figure) -> Number {
  if (not (figure is Circle)) {
    return 0.0
  }
  return figure.radius
}

function entrypoint() -> Nothing {
  let square: Square = { side: 3.0 }
  let figure: Figure = square
  print(radiusOf(figure))
}
```

Output:

```text
0.0
```

The type is known only until the end of the block that holds the `if`. After that block closes, `figure` is the whole union again.

The right side of `and` knows the type too, so you can check and use a field in one condition:

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle | Square

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 5.0 }
  let figure: Figure = circle
  if (figure is Circle and figure.radius > 4.0) {
    print(figure.radius)
  }
}
```

Output:

```text
5.0
```

The right side of `or` knows the opposite: in `not (figure is Square) or figure.side > 2.0`, the `figure.side` part runs only when `figure` is a `Square`.

After you store a value in `figure`, the compiler knows what `figure` holds from that line on. Store a plain `Square` and `figure` is a `Square` there, so `figure.side` works and `figure.radius` is an error that marks the assignment. Store a `Circle | Square` value and `figure` is a `Circle | Square` again, so you check it before reading a field. This also holds inside a loop: if any pass of the loop stores a new value, `figure` is a `Circle | Square` at the top of the loop and after it, and you check it again there. After an `if` or `match` in which one path stored a new value, `figure` is a `Circle | Square` too. If `figure` shouldn't change, declare it with `const`, so it can't be replaced.

`is` narrows only when the check alone decides the type. `figure is Circle or other is Circle` does not, because either side could be the one that is true, so `figure.radius` is still refused inside it.

---

## `is` checks the exact type in a union

In a union, `is` matches only the exact type the value has. Sharing fields with `extends` doesn't change this:

```ynz
shape User {
  name: String
  email: String
}

shape Admin extends User {
  permissions: Fixed<String, 1>
}

shape AnyUser = Admin | User

function describe(share user: AnyUser) -> String {
  if (user) {
    is Admin => {
      return `Admin: ${user.name}`
    }
    is User => {
      return `User: ${user.name}`
    }
  }
  return `unknown`
}

function entrypoint() -> Nothing {
  let admin: Admin = { name: `Ana`, email: `ana@example.com`, permissions: [`all`] }
  let anyUser: AnyUser = admin
  let text = describe(anyUser)
  print(text)
}
```

Output:

```text
Admin: Ana
```

`Admin` does NOT match `is User` in a union, even though `Admin extends User`. Each variant is always separate, so you can predict which line runs.

---

## Unions of shapes that extend each other

```ynz
shape User {
  name: String
  email: String
}

shape Admin extends User {
  permissions: Fixed<String, 1>
  role: String
}

shape Guest extends User {
  expiresAt: Number
}

shape AnyUser = Admin | Guest | User

function getAccess(share user: AnyUser) -> String {
  if (user) {
    is Admin => {
      return user.permissions.first()   // an Admin always holds exactly one permission
    }
    is Guest => {
      return `read-only`
    }
    is User => {
      return `basic`
    }
  }
  return `unknown`
}

function entrypoint() -> Nothing {
  let guest: Guest = { name: `Gus`, email: `gus@example.com`, expiresAt: 9.0 }
  let anyUser: AnyUser = guest
  let access = getAccess(anyUser)
  print(access)
}
```

Output:

```text
read-only
```

---

## A union is not one of its variants

A `Circle` can go where a `Figure` is expected. A `Figure` cannot go where a `Circle` is expected: it might hold a `Square`, so the compiler refuses it until an `is` arm has checked.

```ynz error
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Triangle {
  baseLength: Number
  height: Number
}

shape Figure = Circle | Square | Triangle

function describeCircle(share circle: Circle) -> String {
  return `a circle`
}

function describeFigure(share figure: Figure) -> String {
  return describeCircle(figure)
}

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 2.0 }
  let figure: Figure = circle
  print(describeFigure(figure))
}
```

The compiler stops with:

```text
Error: `figure` is a `Circle | Square | Triangle` — it might hold any one of those — but `describeCircle` expects a `Circle` here.
    ╭─[ main.ynz:21:25 ]
    │
 21 │   return describeCircle(figure)
    │                         ───┬──
    │                            ╰──── might be a different type
    │
    │ Note: Check which variant it holds first, then use it inside that arm: `if (figure) { is Circle => { … } }` — inside the arm, `figure` is a `Circle`. Handle the other variants in their own `is` arms, or in an `else =>` arm. — A `Circle | Square | Triangle` is a box with a tag saying which variant is inside. Code that expects a plain `Circle` reads the box's bytes as `Circle` fields, which is only right when the tag says `Circle` — for any other variant it reads the wrong bytes, or memory past the box, and can crash. Inside an `is Circle` arm the compiler knows the tag matched, so `figure` is a `Circle` there and can be passed on.
────╯
```

Inside `is Circle =>`, `figure` is a `Circle`, so `describeCircle(figure)` compiles there. This applies everywhere a value must have one exact type: arguments, `return`, annotated `let`, and shape fields.

The suggestion changes with what can be checked. An `is` arm checks a name and names a shape variant, so:

- A value that is not a name (`holder.inner`, `pick()`): the error asks you to bind it first, `let checked = holder.inner`, then check `checked`.
- A variant that is not a shape (`Int`, `String`), or a union with no shape variant (`Map<String, String> | Nothing`): no `is` arm can name the variant, so the error suggests making the receiving function accept the union, or keeping the value as the variant from where it is created.

---

## Every variant must be handled

When you use a multi-case `if` on a union, you must cover every variant, or add an `else =>` line for the rest:

```ynz error
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Triangle {
  baseLength: Number
  height: Number
}

shape Figure = Circle | Square | Triangle

function sidesOf(share figure: Figure) -> Int {
  if (figure) {
    is Circle => {
      return 0
    }
    is Square => {
      return 4
    }
  }
  return -1
}

function entrypoint() -> Nothing {
  let square: Square = { side: 1.0 }
  let figure: Figure = square
  print(sidesOf(figure))
}
```

The compiler stops with:

```text
Error: Non-exhaustive union multi-case — 1 variant is not handled: Triangle.
    ╭─[ main.ynz:17:7 ]
    │
 17 │   if (figure) {
    │       ───┬──
    │          ╰──── Add the missing arms (e.g. `is Triangle =>`) or add an `else =>` default arm.
    │
    │ Note: The compiler knows every union variant at compile time. A missing arm means some values silently fall through — likely a bug.
────╯
```

A variant that is not a shape (`Int`, `String`, …) counts too: `is` arms name shape variants only, so for `Circle | Int` the missing `Int` is handled with `else =>`. `Nothing` is the one exemption: in `T | Nothing` a match with only the arms for `T` is complete, because no arm can name `Nothing` and skipping the absent case drops no data.

---

## Write unions with `|`

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Triangle {
  baseLength: Number
  height: Number
}

shape Figure = Circle | Square | Triangle

function entrypoint() -> Nothing {
  let triangle: Triangle = { baseLength: 3.0, height: 4.0 }
  let figure: Figure = triangle
  print(`ok`)
}
```

Output:

```text
ok
```

Use the `|` symbol between variants.
