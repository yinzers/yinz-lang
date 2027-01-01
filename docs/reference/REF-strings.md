---
name: "REF-strings"
description: "User-facing reference for Yinz string literals: backtick quoting, ${} interpolation, multi-line text, and related string behavior."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-16"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Strings

Text in Yinz.

---

## String literals — backtick quotes

Yinz has one string form: backtick-quoted strings. Always. No double-quote form, no single-quote form.

```ynz
let name = `Patrick`
let greeting = `Hello, world`
```

Backtick-quoted strings always support interpolation and multi-line text — you never have to switch to a different string form.

---

## Interpolation — put any expression inside ${}

Put any value inside a string using `${}`:

```ynz
shape Position {
  x: Int
  y: Int
}

shape Player {
  health: Int
  score: Int
}

function entrypoint() -> Nothing {
  let name = `Patrick`
  let health = 90
  let position: Position = { x: 3, y: 4 }
  let player: Player = { health: 80, score: 21 }
  let activeCount = 7

  let greeting = `Hello ${name}, you have ${health} HP`
  let location = `Player at (${position.x}, ${position.y}) with ${player.health} health`
  let label = `Score: ${player.score * 2}`
  let status = `${activeCount} players active`
  print(greeting)
  print(location)
  print(label)
  print(status)
}
```

Any expression works inside `${}`. Each `${...}` works out its expression once, turns the result into text, and puts it in the string. If you write the same `${health}` twice, `health` is worked out twice.

---

## Multi-line strings

Newlines just work inside backticks:

```ynz
let name = `Patrick`
let score = 12
let message = `
  Dear ${name},
  Your score is ${score}.
`
print(message)
```

No special triple-quote form needed. One quote form covers everything.

---

## Escape sequences

Inside backtick strings:

| Sequence | Meaning |
|---|---|
| `` \` `` | Literal backtick |
| `\${` | Literal `${` (useful when writing docs about Yinz syntax) |
| `\n` | Newline |
| `\t` | Tab |
| `\\` | Backslash |
| `\r` | Carriage return |
| `\0` | The character with code 0 (it shows nothing; it is used in some file formats) |

---

## Joining strings — use interpolation

Yinz has no `+` for strings. Put the pieces inside one backtick string with `${}`:

```ynz
let name = `Alice`
let folder = `docs`
let filename = `notes.txt`

let full = `Hello ${name}`
let path = `${folder}/${filename}`
print(full)
print(path)
```

Writing `+` between two strings is a compile error:

```ynz error
let first = `Hello `
let second = `Alice`
let full = first + second
// COMPILE ERROR: `+` cannot be used with `String` and `String`.
// Check that both sides have the same type.
// Yinz does not convert between types automatically. Both sides of an expression must have the same type.
```

---

## String is a built-in type

No imports needed. `String` is available everywhere.

---

## Reading one character — .get() and brackets give the character

Use `.get(position)` or brackets to read one character at a position. You get the character itself, and a position past the end stops your task with an error, so there is never a made-up value:

```ynz
function entrypoint() -> Nothing {
  let name = `Alice`
  let first = name.get(0)
  let sameFirst = name[0]
  print(first)
  print(sameFirst)
}
```

Output:

```text
A
A
```

A position the string does not hold (past the end, or below 0) stops your task. The message names the string, how many characters it holds, the position you asked for, and the line of the read:

```ynz
function entrypoint() -> Nothing {
  let name = `Alice`
  let letter = name[100]
  print(letter)
}
```

```text
RUNTIME ERROR: string read out of range (index 100, length 5) at main.ynz:3:16

  Check that the position exists before reading it:
    if (position < name.count()) { let found = name[position] }

  Why: Reading by position gives you the character itself, so there has to be one at that position. Position 100 has none, because `name` holds 5 characters (positions 0 to 4). Yinz stops here instead of inventing a value.
```

When you are not sure the position exists, check it first:

```ynz
function entrypoint() -> Nothing {
  let name = `Alice`
  let position = 100
  if (position >= name.count()) {
    print(`no such character`)
    return
  }
  print(name[position])
}
```

Output:

```text
no such character
```

Searching is different: a search can find nothing, and that is an ordinary answer, so `.indexOf()` gives a `Maybe<Int>` (see "Searching" below). `.or()` on a position read is a compile error, because there is no missing character to replace.

A single character in Yinz is just a string of length 1. There is no separate `char` type.

*Character* here means a *code point*: one entry in the Unicode standard, which is the list of every letter, symbol and emoji a computer can show. Most characters you type are one code point. See "Three ways to index" below for the exceptions.

---

## Strings cannot be changed in place

You cannot replace a character by its position:

```ynz error
let name = `Alice`
name[0] = `B`
// COMPILE ERROR: `String` does not support index assignment.
// Index assignment works on `Array<T>`, `Fixed<T>`, and `Map<K, V>`.
// Only built-in collection types support `collection[index] = value` syntax.
```

To change the text, give the variable a new value or build a new string:

```ynz
let name = `Alice`
let newName = `B${name.substring(1, 5)}`
print(newName)              // Blice
name = `Blice`
print(name)
```

---

## Looping over a string

`for (letter in word)` goes through the string one code point at a time. Each `letter` is a string of length 1:

```ynz
for (letter in `café`) {
  print(letter)    // c, a, f, é  (4 steps — é is one code point)
}
```

To loop over what a person sees as one character (including emoji), use the grapheme functions in the next section.

---

## Three ways to index — code point, byte, grapheme

By default, `.get(position)` counts by **code point**. Two more functions count differently:

| Function | Counts by | Returns | Use when |
|----------|-----------|---------|----------|
| `.get(position)` | Code point | `String` (1 code point) | Most text work |
| `.byteAt(position)` | Byte (the raw numbers a file stores, 0–255) | `Int` | Reading file formats and network data |
| `.graphemeAt(position)` | Grapheme (one character as a person sees it) | `String` (1 grapheme) | Showing text, moving a cursor, emoji |

All three give the value itself and stop your task when the position is past the end. The message counts in the unit of the function you called: `.get(position)` in code points (as `.count()` does), `.byteAt(position)` in bytes (as `.byteCount()` does) and `.graphemeAt(position)` in graphemes (as `.graphemeCount()` does).

A *grapheme* is what a person sees as one character. Sometimes it is built from several code points, such as a letter plus an accent mark, or an emoji family made of several people joined together.

Matching length functions:

```ynz
print(`café`.count())              // 4 (code points — what .get() counts)
print(`café`.byteCount())          // 5 (the é takes 2 bytes)
print(`café`.graphemeCount())      // 4
```

For plain English letters and digits, all three give the same number. They differ for other text:

```ynz
let word = `café`            // an `e` followed by a separate accent mark (two code points, one grapheme)

print(word.byteCount())           // 6  (c, a, f, e, and 2 bytes for the accent mark)
print(word.count())               // 5  (code points — the accent mark counts as its own)
print(word.graphemeCount())       // 4  (the e and its accent count as one)

let first = word.get(0)                      // c
let fourth = word.get(3)                     // e     (just the e, without its accent)
let grapheme = word.graphemeAt(3)            // é     (the e with its accent — what a person sees)
print(first)
print(fourth)
print(grapheme)
```

And for an emoji made of several people:

```ynz
let family = `👨‍👩‍👧`

print(family.byteCount())           // 18  (emoji take many bytes)
print(family.count())               // 5   (5 code points)
print(family.graphemeCount())       // 1   (one character as a person sees it)

let person = family.get(0)                   // 👨         (just the man, the first code point)
let wholeFamily = family.graphemeAt(0)       // 👨‍👩‍👧     (the whole family — one grapheme)
print(person)
print(wholeFamily)
```

---

## String functions

### Searching

```ynz
let text = `Patrick`
print(text.contains(`rick`))       // true
let position = text.indexOf(`rick`)
print(position.or(0))              // 3 (indexOf returns Maybe<Int>)
print(text.startsWith(`Pat`))      // true
print(text.endsWith(`ick`))        // true
```

### Transforming

```ynz
print(`hello`.toUpperCase())       // HELLO
print(`HELLO`.toLowerCase())       // hello
print(`  hi  `.trim())            // hi
let pieces = `a,b,c`.split(`,`)   // Array<String> [`a`, `b`, `c`]
print(pieces.count())              // 3
print(`hello`.substring(1, 3))     // el
print(`hello`.replace(`l`, `r`))   // herro
```

### Lengths

```ynz
print(`café`.count())              // 4 (code points)
print(`café`.byteCount())          // 5 (bytes)
print(`café`.graphemeCount())      // 4 (characters as a person sees them)
```

---

## Text that looks the same is equal

Two strings that look the same to a person compare as equal, even when they are stored differently:

```ynz
let accentSeparate = `café`   // an `e` followed by a separate accent mark (2 code points for the é)
let accentJoined = `café`          // one single é code point

print(accentSeparate == accentJoined)   // true — Yinz puts both in the same standard form before comparing
```

You never need to think about this for ordinary comparisons.

---

## Other quote styles are errors

**Single quotes (`'...'`) are not string delimiters in Yinz:**

```ynz error
function entrypoint() -> Nothing {
  print('hello world')
}
```

The compiler stops with:

```text
Error: Single-quoted strings don't exist in Yinz.
   ╭─[ main.ynz:2:9 ]
   │
 2 │   print('hello world')
   │         ──────┬──────
   │               ╰──────── Use backtick strings instead: `` `hello world` ``
   │
   │ Note: Yinz has one string form — backtick strings. They support interpolation and span multiple lines without extra syntax.
───╯
```

**Double quotes (`"..."`) are also not valid:**

```ynz error
function entrypoint() -> Nothing {
  print("hello world")
}
```

The compiler stops with:

```text
Error: Double-quoted strings don't exist in Yinz.
   ╭─[ main.ynz:2:9 ]
   │
 2 │   print("hello world")
   │         ┬
   │         ╰── Use backtick strings instead: `` `hello` `` or `` `Hello ${name}` ``
   │
   │ Note: Yinz has one string form — backtick-quoted strings. They always support interpolation and span multiple lines without extra syntax.
───╯
```

Yinz has exactly one string form. You never have to choose between quote styles.
