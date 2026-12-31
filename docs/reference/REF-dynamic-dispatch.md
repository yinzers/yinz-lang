---
name: "REF-dynamic-dispatch"
description: "A dynamic contract value lets one function or list work with any shape that follows a contract, chosen while the program runs."
tags:
  - "yinz-compiler"
created_at: "2026-12-29"
updated_at: "2026-12-29"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Dynamic Contracts

Write `dynamic Contract` where a value can be any shape that follows `Contract`. Yinz picks the function to run while the program runs.

---

## The simplest example

```ynz
shape Drawable {
  draw(share self) -> String
}

shape Button follows Drawable {
  label: String
}

function draw(share self: Button) -> String {
  return `[${self.label}]`
}

function show(item: dynamic Drawable) -> Nothing {
  print(item.draw())
}

function entrypoint() -> Nothing {
  let ok: Button = { label: `OK` }
  show(ok)
}
```

Output:

```text
[OK]
```

`show` takes any shape that follows `Drawable`. You pass a `Button` where a `dynamic Drawable` is expected, and `item.draw()` runs the `draw` function written for the shape that is inside.

---

## When to write `dynamic`

You do not need `dynamic` to call a function on a shape you know. `ok.draw()` already runs `draw` for `Button`, and a generic function (`function show<T follows Drawable>(...)`) gets its own version for each shape. Both are fast, and both are what Yinz does unless you ask for something else.

Write `dynamic` when one function or one list has to hold shapes of different kinds, and you only know which kind each one is while the program runs. A call through `dynamic` costs a little more than a direct call: it looks up the function first.

---

## Where `dynamic` can go

You can write `dynamic Contract` in three places:

- a function parameter: `function show(item: dynamic Drawable)`
- a local value: `let current: dynamic Drawable = ok.copy()`
- the items of an `Array`: `let widgets: Array<dynamic Drawable> = []`

```ynz
shape Drawable {
  draw(share self) -> String
}

shape Button follows Drawable {
  label: String
}

function draw(share self: Button) -> String {
  return `[${self.label}]`
}

function entrypoint() -> Nothing {
  let ok: Button = { label: `OK` }
  let cancel: Button = { label: `Cancel` }
  let widgets: Array<dynamic Drawable> = []
  widgets.add(ok)
  widgets.add(cancel)
  print(`${widgets.count()} widgets`)
  for (widget in widgets) {
    print(widget.draw())
  }
}
```

Output:

```text
2 widgets
[OK]
[Cancel]
```

A list of `dynamic` items supports `add`, `count` and a `for` loop. Other list functions are not available yet.

---

## Giving a shape to a `dynamic` place

Passing a shape to a `dynamic` parameter lends it: the function reads it, and you keep your value.

Putting a shape into a `dynamic` local or list hands it over, like any other store. After `widgets.add(ok)`, `ok` belongs to the list and you cannot read `ok` again. To keep using it, store a copy: `widgets.add(ok.copy())`.

---

## What a `dynamic` value cannot do yet

Each of these is a compile error that says what to write instead.

- **Be returned from a function.** Return the shape itself, or keep the `dynamic` value in the function that uses it.
- **Live in a shape field, a `Maybe`, a `Map`, a union, a channel or a `Fixed` list.**
- **Be a `give` parameter, or be stored under a second name** (`let again = item`).
- **Be read from a list by position** (`widgets[0]`), or used with list functions other than `add`, `count` and `for`.
- **Be called inside a function that can pause** (one that uses `wait` or `sleep`).
- **Use a contract with `give self`.** Change the contract to `share self` or `lend self`.

These ship in a later version.

One more is permanent: a contract that writes `Self` after its first parameter can never be `dynamic`. A comparison such as `compare(share self, share other: Self)` needs both values to be the same kind, and a `dynamic` value could hide two different kinds. Write a generic function with `follows` instead (`function findMax<T follows Comparable>(...)`). Each list then holds one kind, and `findMax` is made again for each kind.

---

## Calling through a `dynamic` value

Call the function with the dot form: `item.draw()`. The plain form `draw(item)` does not accept a `dynamic` value, because `draw` as written takes a `Button`.

---

## Shapes in different files

A shape can follow a contract that is written in another file: import the contract, then write `follows` as usual. A file holds one function with a given name, so give each shape its own file, and each file its own `draw`.

`drawable.ynz`:

```ynz
export shape Drawable {
  draw(share self) -> String
}
```

`button.ynz`:

```ynz excerpt
import { Drawable } from `drawable`

export shape Button follows Drawable {
  label: String
}

function draw(share self: Button) -> String {
  return `[${self.label}]`
}
```

`slider.ynz`:

```ynz excerpt
import { Drawable } from `drawable`

export shape Slider follows Drawable {
  position: Int
}

function draw(share self: Slider) -> String {
  return `<${self.position}>`
}
```

`entrypoint.ynz`:

```ynz excerpt
import { Drawable } from `drawable`
import { Button } from `button`
import { Slider } from `slider`

function entrypoint() -> Nothing {
  let ok: Button = { label: `OK` }
  let volume: Slider = { position: 7 }
  let widgets: Array<dynamic Drawable> = []
  widgets.add(ok)
  widgets.add(volume)
  for (widget in widgets) {
    print(widget.draw())
  }
}
```

Output:

```text
[OK]
<7>
```

Each item runs the `draw` written for its own shape.
