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

A union type is a value that can be one of several different types. Each shape listed after `or` is one of the shapes the union can hold.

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

shape Figure = Circle or Square or Triangle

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

`or` separates the shapes. It reads as "Circle or Square or Triangle."

Put a shape value into a union with a `let` that names the union (`let figure: Figure = circle` above).

---

## Checking which shape you have — `is` tells the compiler which kind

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

shape Figure = Circle or Square or Triangle

function getArea(share figure: Figure) -> Number {
  when (figure) {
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

A `when` with an arm for every shape, each ending in `return`, counts as a return on every path. A chain of `if (figure is ...)` checks does not: the compiler still reports "some paths fall off the end without returning", so end the function with a `return` after the checks.

### Checking one type with `is` in the condition

When you only care about one type, ask with `is` right in the `if` condition. Inside the body, the value is that type:

```ynz
shape Circle {
  radius: Number
}

shape Square {
  side: Number
}

shape Figure = Circle or Square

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

shape Figure = Circle or Square

function radiusOf(share figure: Figure) -> Number {
  if (not (figure is Circle)) {
    return 0.0
  }
  return figure.radius
}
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

shape Figure = Circle or Square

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

After you store a value in `figure`, the compiler knows what `figure` holds from that line on. Store a plain `Square` and `figure` is a `Square` there, so `figure.side` works and `figure.radius` is an error that marks the assignment. Store a `Circle or Square` value and `figure` is a `Circle or Square` again, so you check it before reading a field. This also holds inside a loop: if any pass of the loop stores a new value, `figure` is a `Circle or Square` at the top of the loop and after it, and you check it again there. After an `if` or `when` in which one path stored a new value, `figure` is a `Circle or Square` too. If `figure` shouldn't change, declare it with `const`, so it can't be replaced.

To ask "is it either of these?", list the types after one `is`:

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

shape Figure = Circle or Square or Triangle

function entrypoint() -> Nothing {
  let square: Square = { side: 2.0 }
  let figure: Figure = square
  if (figure is Circle or Square) {
    print(`round or square`)
  }
}
```

Output:

```text
round or square
```

`figure is Circle or Square` is `true` when the value is a `Circle` or a `Square`. It means the same as `(figure is Circle) or (figure is Square)` and runs just as fast. Name each type once. `figure is Circle or Circle` is an error, because a repeat adds no case.

After `or`, a capitalised name that is not followed by a `.` continues the list. Anything else is the yes/no `or`: `figure is Circle or ready` asks `figure is Circle`, then `ready`, and `figure is Circle or other is Square` joins two separate checks.

A `when` takes one type per `is` line. `is Circle or Square =>` is a compile error that asks for one `is` line per case.

`is` tells the compiler the type only when the check alone decides it. `figure is Circle or other is Circle` does not, because either side could be the one that is true, so `figure.radius` is still refused inside it.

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

shape AnyUser = Admin or User

function describe(share user: AnyUser) -> String {
  when (user) {
    is Admin => {
      return `Admin: ${user.name}`
    }
    is User => {
      return `User: ${user.name}`
    }
  }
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

`Admin` does NOT match `is User` in a union, even though `Admin extends User`. Each shape in the union is always separate, so you can predict which line runs.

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

shape AnyUser = Admin or Guest or User

function getAccess(share user: AnyUser) -> String {
  when (user) {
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

## A union is not one of its shapes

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

shape Figure = Circle or Square or Triangle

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
Error: `figure` is a `Circle or Square or Triangle` — it might hold any one of those — but `describeCircle` expects a `Circle` here.
    ╭─[ main.ynz:21:25 ]
    │
 21 │   return describeCircle(figure)
    │                         ───┬──
    │                            ╰──── might be a different type
    │
    │ Note: Check which variant it holds first, then use it inside that arm: `when (figure) { is Circle => { … } }` — inside the arm, `figure` is a `Circle`. Handle the other variants in their own `is` arms, or in an `else =>` arm. — A `Circle or Square or Triangle` is a box with a tag saying which variant is inside. Code that expects a plain `Circle` reads the box's bytes as `Circle` fields, which is only right when the tag says `Circle` — for any other variant it reads the wrong bytes, or memory past the box, and can crash. Inside an `is Circle` arm the compiler knows the tag matched, so `figure` is a `Circle` there and can be passed on.
────╯
```

Inside `is Circle =>`, `figure` is a `Circle`, so `describeCircle(figure)` compiles there. This applies everywhere a value must have one exact type: arguments, `return`, annotated `let`, and shape fields.

The suggestion changes with what can be checked. An `is` arm checks a name and names a shape, so:

- A value that is not a name (`holder.inner`, `pick()`): the error asks you to bind it first, `let checked = holder.inner`, then check `checked`.
- A type in the union that is not a shape (`Int`, `String`), or a union with no shape in it (`Map<String, String> or Nothing`): no `is` arm can name that type, so the error suggests making the receiving function accept the union, or keeping the value as that type from where it is created.

---

## Every shape must be handled

When you use `when` on a union, you must cover every shape, or add an `else =>` line for the rest:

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

shape Figure = Circle or Square or Triangle

function sidesOf(share figure: Figure) -> Int {
  when (figure) {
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
Error: Non-exhaustive union `when` — 1 variant is not handled: Triangle.
    ╭─[ main.ynz:17:9 ]
    │
 17 │   when (figure) {
    │         ───┬──
    │            ╰──── Add the missing arms (e.g. `is Triangle =>`) or add an `else =>` default arm.
    │
    │ Note: The compiler knows every union variant at compile time. A missing arm means some values silently fall through — likely a bug.
────╯
```

A type in the union that is not a shape (`Int`, `String`, …) counts too: `is` arms name shapes only, so for `Circle or Int` the missing `Int` is handled with `else =>`. `Nothing` is the one exemption: in `T or Nothing` a `when` with only the arms for `T` is complete, because no arm can name `Nothing` and skipping the absent case drops no data.

---

## Write unions with `or`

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

shape Figure = Circle or Square or Triangle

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

Use the word `or` between shapes. Writing `Circle | Square` is a compile error that shows the same union written with `or`, and the editor offers a quick-fix. A `|` between two numbers is still the bit operation.
