---
name: "SCRATCH-future-dispatch-hints"
description: "Locked-but-unbuilt teaching surfaces for static and dynamic dispatch: the muted hints, their hover texts, and the lint for a `dynamic` collection that only ever holds one shape."
tags:
  - "yinz-compiler"
created_at: "2027-01-01"
updated_at: "2027-01-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Dispatch Hints and Lint — Not Built

The built dispatch design and its compile errors are in [`IMP-type-system.md`](../implementation/IMP-type-system.md). The hints and the lint below have no code in the compiler. Each text is the same on every surface that shows it (compiler error, IDE hover, lint).

---

## Static dispatch: neutral muted hint

```ynz
let best = findMax(players)        // muted: // static dispatch (T = Player)
```

Hover tooltip:
- **WHAT**: Yinz made a version of `findMax` just for `Player`, and `compare()` is called directly inside it.
- **WHAT INSTEAD**: to keep different shapes in one array, give them a contract with no `Self` after the first parameter (for example `draw(self)`) and declare `Array<dynamic ThatContract>`.
- **WHY**: Yinz knew which shape this call gets, so there is no lookup at run time.

## Dynamic dispatch: cautionary muted hint (red-tinted)

```ynz
widget.draw()   // muted (red-tinted): // dynamic dispatch — looks up draw each call
```

Hover tooltip:
- **WHAT**: this call looks up `draw` while the program runs, because `widget` is a `dynamic Drawable` and the shape behind it can be different each time.
- **WHAT INSTEAD**: if every value is a `Button`, declare `Array<Button>` and `draw` is called directly.
- **WHY**: you wrote `dynamic Drawable` so one array can hold buttons and sliders, and that costs one extra lookup for every call to `draw`.

## Lint when `dynamic` could have been static

```ynz
let things: Array<dynamic Drawable> = []   // yellow squiggle from `prefer-static-dispatch-when-one-shape`
things.add(button1)
things.add(button2)
// Every item is a Button. The dynamic form is not needed.
```

The lint fires when the compiler proves the `dynamic` collection only ever holds one shape. Suggested fix: change to `Array<Button>`.
