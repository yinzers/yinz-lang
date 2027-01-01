---
name: "IMP-operators"
description: "Design decisions for Yinz operators: operator overloading via follows contracts (Addable, Equatable, etc.) instead of Python-style magic methods, plus the Self keyword and print() semantics."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-31"
status: "active"
author: "patrick"
metadata:
  type: "specification"
---

# Operators — Design Decisions

User spec: [`docs/reference/REF-operators.md`](../../reference/REF-operators.md)

---

## Operator Overloading via `follows` Contracts (designed, not built)

**Status:** `+`, `==` and the other operators on a user shape are not built. No `Addable`, `Equatable` or similar contract exists in the compiler or the registry (grep over `crates/` and `registry/`), so a program using `a + b` on two shapes does not compile. Until it ships, write the function and call it by name (`add(a, b)`).

Operators are syntactic sugar for standalone functions on standard library contracts. No magic method names, no special dispatch rules — the same `follows` system used everywhere else.

**Why stdlib-defined contracts vs built-in operator keywords**: User types follow stdlib contracts (`Addable`, `Equatable`). This means the operator system is extensible without compiler changes — new operator contracts can be added to the stdlib like any other type. The compiler maps `+` → `add()` at the syntax level; everything else is regular type system.

**The contracts (designed).** A contract is a shape of bare signatures; the functions are written at the top level of a file, never inside the shape:

```ynz
shape Addable {
  add(share self, share other: Self) -> Self
}

shape Equatable {
  equals(share self, share other: Self) -> Boolean
}

shape Comparable follows Equatable {
  compareTo(share self, share other: Self) -> Int
}

shape Printable {
  toString(share self) -> String
}
```

A shape opts in with `follows`, and standalone functions supply the behavior; the compiler checks each signature against the contract:

```ynz
shape Vector2D follows Addable, Equatable, Printable {
  x: Number
  y: Number
}

function add(share self: Vector2D, share other: Vector2D) -> Vector2D {
  return { x: self.x + other.x, y: self.y + other.y }
}

function equals(share self: Vector2D, share other: Vector2D) -> Boolean {
  return self.x == other.x and self.y == other.y
}

function toString(share self: Vector2D) -> String {
  return `(${self.x}, ${self.y})`
}

const a: Vector2D = { x: 1, y: 2 }
const b: Vector2D = { x: 3, y: 4 }

const c = a + b          // calls add(a, b)
const same = a == b      // calls equals(a, b)
print(a)                 // calls toString(a)
```

**Which function each operator calls (designed):**

| Operator | Contract | Function name |
|----------|----------|---------------|
| `+` | `Addable` | `add` |
| `-` | `Subtractable` | `subtract` |
| `*` | `Multipliable` | `multiply` |
| `/` | `Divisible` | `divide` |
| `==` | `Equatable` | `equals` |
| `<` `>` `<=` `>=` | `Comparable` | `compareTo` |
| `print(x)` | `Printable` | `toString` |

The compiler finds the function by its name and the type of its first parameter, so `a + b` means exactly `add(a, b)`.

---

## `Self` Keyword

`Self` (capital S) is a reserved type keyword meaning "the type that follows this contract."

**Why capital S**: Follows the naming convention — capital letter = type. `self` (lowercase) = the instance. `Self` (uppercase) = the type of the instance. Consistent, no new rule needed.

**How it resolves**: When `Vector2D follows Addable`, the compiler substitutes `Vector2D` for `Self` in all method signatures. `function add(share self, share other: Self) -> Self` becomes `function add(share self, share other: Vector2D) -> Vector2D`.

---

## `print()` Always Works — No `Printable` Required

Every type is printable. `print()` never errors.

**Default representation**: Type name + visible fields. Hidden fields excluded.

**Why a default**: Requiring `follows Printable` for `print()` to work would make debugging painful — you'd need to implement `toString()` before you could inspect any custom type. Default representation gives you something useful immediately. `Printable` is for when you want to customize the format, not for when you want `print()` to work at all.

**Hidden fields excluded from default**: Hidden fields are invisible to outside code. Printing them in the default representation would expose implementation details that the type author intentionally hid. Custom `toString()` can include hidden fields if the author chooses.

---

## Boolean Operators: `and`, `or`, `not`

The boolean operators are the words `and`, `or` and `not`. `&&`, `||` and `!` are not Yinz: each gives a teaching error that names the word to write. `!=` stays, because it is comparison, not boolean logic.

**Why words**: Golden Rule 12 (most intuitive syntax): Python already spells boolean logic this way, so the form is not invented, and a first-time reader reads `not banned` as English where `!banned` reads as emphasis and `||` as two letter Ls.

**`or` also joins types, and `|` is only the bit operation.** In type position `or` writes a union type (`shape Shape = Circle or Square`, [`IMP-unions.md`](IMP-unions.md)); in an expression `|` is bitwise OR and never boolean OR. After `is Type`, an `or` followed by a capitalised type name joins the type list; every other `or` is the boolean word.

### Keywords

`and`, `or` and `not` are reserved keywords (`[[keyword]]` entries in `registry/features.toml`, tokens `And`, `Or`, `Not`). They can no longer name a variable, parameter, field or function. Why: a reserved word cannot be misread as a name.

**After a `.` they are member names.** `.or(default)` ships on `Maybe<T>` and on `errors` values, so the parser accepts `and`, `or` and `not` as the name after `.`. Why: renaming `.or()` would break shipped code, and the position after `.` is never an operator. A free-function form (`or(maybe, 0)`) of a dot call does not exist today and cannot exist while `or` is a keyword.

### Precedence and short-circuiting

`or` and `and` keep the binding powers of `||` and `&&`. `not` binds looser than comparison and `is`, as in English:

| Level (loosest first) | Operator | Same as |
|---|---|---|
| 1 | `or` | `\|\|` |
| 2 | `and` | `&&` |
| 3 | `not` (prefix) | new level; `!` bound tightest |
| 4 and tighter | `\|`, `^`, `&`, `==` `!=` `is`, `<` `<=` `>` `>=`, `<<` `>>`, `+` `-`, `*` `/` `%` | unchanged |
| tightest prefix | `-`, `~` | unchanged |

- `and` binds tighter than `or`: `a or b and c` is `a or (b and c)`. Both are left-associative.
- `and` evaluates its right side only when the left side is true. `or` evaluates its right side only when the left side is false. The right side's calls, `wait`s and panics do not run when it is skipped. The lowering is the existing `BinOpKind::And` / `BinOpKind::Or` one, so the generated code does not change.
- `not` applies to everything tighter than `and`: `not a == b` is `not (a == b)`, `not fig is Circle` is `not (fig is Circle)`, and `not a and b` is `(not a) and b`. Why: Golden Rule 12, the way someone who has never programmed reads it. `-` and `~` stay tightest: `-a * b` is `(-a) * b`.
- `not` may start an operand of `and`, `or`, another `not`, a parenthesis, an argument, an assignment or a `return`, never the right side of a tighter operator: `x == not y` is refused with the fix `x == (not y)`. Why: `not` would otherwise swallow the rest of the comparison, and a reading that differs from the parse is a compile-time safety gap (Golden Rule 2).
- `!a == b` meant `(!a) == b`; `not a == b` is `not (a == b)`. The old symbol is refused, so no program changes meaning silently.
- `and`, `or` and `not` take `Boolean` only, as `&&`, `||` and `!` do today. A `Maybe<Boolean>` is not a `Boolean`: write `flag.or(false)`.

### Narrowing

Narrowing reads the AST, not tokens, so it is unchanged: `not fig is Circle` builds the same `Not(Is)` node as `not (fig is Circle)`; `fig is Circle and fig.radius > 4.0` narrows the right side, `not (fig is Square) or fig.side > 2.0` narrows the opposite, and `if (not (fig is Circle)) { return }` narrows what follows. `and` / `or` are what the narrowing rules call `&&` / `||`.

### Teaching errors for the old symbols

The lexer consumes the whole symbol, emits one error, and pushes the word's token so the parse continues with no cascade. The LSP quick-fix replaces the symbol with the word. Each answers WHAT, WHAT INSTEAD and WHY:

| Written | WHAT | WHAT INSTEAD | WHY |
|---|---|---|---|
| `&&` | `&&` is not how Yinz writes "and". | Write `and`: `if (active and verified)`. | Yinz writes boolean logic as words so a condition reads like a sentence, and a doubled symbol is easy to misread. |
| `\|\|` | `\|\|` is not how Yinz writes "or". | Write `or`: `if (isAdmin or isModerator)`. | Yinz writes boolean logic as words so a condition reads like a sentence, and `\|\|` is easy to read as two letter Ls. |
| `!` (not part of `!=`) | `!` is not how Yinz writes "not". | Write `not`: `if (not banned)`. `!=` still means "is not equal to". | Yinz writes boolean logic as words so a condition reads like a sentence, and a `!` before a name is easy to read as emphasis. |

The wording is per-site text in the lexer, like the `+=` handlers, and each handler has a test in `crates/ynz-parser/tests/lex.rs`.

### Where it lives

- **Registry:** three `[[keyword]]` entries. The editor grammar `tooling/vscode-ynz/syntaxes/ynz.tmLanguage.json` regenerates from the registry through `ynz-tmgrammar`, and `website/app/assets/grammars/ynz.tmLanguage.json` is its copy.
- **Lexer:** `Token::And`, `Token::Or`, `Token::Not` from the keyword table; `AmpAmp`, `PipePipe` and `Bang` become error-and-recover handlers.
- **Parser:** `infix_bp` and `consume_bin_op` map the new tokens to the existing `BinOpKind::And` / `Or`; the prefix arm maps `Not` to `UnaryOpKind::Not` and parses its operand above the `and` level (`IS_CHECK_BP` and the comparison levels bind inside it), refusing `not` when it is met inside a tighter operator; `parse_dot_postfix` accepts the three words after `.`.
- **Formatter:** `binop_str` and the unary arm print the words, with a space after `not`; `not` counts as the `and` level + 1 when the formatter decides on parentheses, so `(not a) == b` keeps its parentheses and `not (a and b)` keeps its own.
- **LSP:** semantic tokens classify the three tokens as operators; the quick-fix.
- **Unchanged:** the AST, typeck narrowing, lints that match on `BinOpKind` / `UnaryOpKind`, and codegen.

**Kernel mode:** parser only, no runtime. **Compile cost:** one keyword-table lookup per identifier in the lexer; no analysis. **Performance:** the AST and generated code are identical to the symbol spelling, checked by comparing the IR of each program at `-O2` and `YNZ_NO_OPTIMIZE=1` against the build before the change; the Rust baseline is the existing short-circuit lowering, which this change does not touch.

---

## Bitwise Operators — Symbols

Bitwise operators use single symbols (`&`, `|`, `^`, `~`, `<<`, `>>`) while boolean operators are words (`and`, `or`, `not`). The two sets never overlap.

**Why symbols for bitwise**: every language with bitwise operations spells them this way, and this change does not touch them.

**The split is readable**: `if (active and verified)` is a condition check. `flagA | flagB` is bit manipulation.

---

## No `===` Triple Equals

`==` is always type-safe. Comparing incompatible types is a compile error.

**Why**: `===` exists in JavaScript to compensate for `==` doing implicit type coercion (`"5" == 5` is `true`). Yinz has no implicit coercion. The type system prevents comparing a `String` to a `Number` at compile time. `===` solves a problem that doesn't exist in a statically-typed language.
