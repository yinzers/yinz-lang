---
name: "REF-iterables"
description: "for loops work on arrays, fixed arrays, maps, ranges, strings and any shape with a next function."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-11-20"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---


# Iterables

`for` loops work on arrays, fixed arrays, maps, ranges, strings and any shape that has a `next` function. For everyday code you never need to think about how.

---

## How for loops work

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

The loop asks the collection for its next value again and again. It stops when there are no more.

You can loop over:

| You're looping over | Each pass gives you |
|---------------------|---------------------|
| `Array<T>`, `Fixed<T>` | the next item |
| `Map<K, V>` | a key and a value: `for ((key, value) in scores)` |
| `range(start, end)` | the next `Int` |
| a `String` | the next character |
| a shape with a `next` function | whatever `next` returns (see below) |

---

## Pulling fields out of shapes in a for loop

When you loop over a collection of shapes, you can pull the fields out right in the loop header instead of reading them from the loop variable:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
}

function entrypoint() -> Nothing {
  let players: Fixed<Player> = [
    { name: `Alice`, health: 100, score: 50 },
    { name: `Bob`, health: 80, score: 30 }
  ]

  // One variable — read fields from it
  for (player in players) {
    print(player.name)
    print(player.health)
  }

  // Pull the fields out — name and health become variables
  for ({ name, health } in players) {
    print(name)
    print(health)
  }
}
```

Output:

```text
Alice
100
Bob
80
Alice
100
Bob
80
```

Both forms do the same thing. Pulling fields out is shorthand for reading `player.name` and `player.health` yourself.

You can rename a field with `as`:

```ynz
shape Player {
  name: String
  health: Int
}

function entrypoint() -> Nothing {
  let players: Fixed<Player> = [
    { name: `Alice`, health: 100 },
    { name: `Bob`, health: 80 }
  ]

  for ({ name as playerName, health as currentHealth } in players) {
    print(playerName)
    print(currentHealth)
  }
}
```

Output:

```text
Alice
100
Bob
80
```

You don't have to pull out every field — list only the ones you need:

```ynz
shape Player {
  name: String
  health: Int
  score: Int
}

function entrypoint() -> Nothing {
  let players: Fixed<Player> = [
    { name: `Alice`, health: 100, score: 50 },
    { name: `Bob`, health: 80, score: 30 }
  ]

  for ({ name } in players) {
    print(name)   // health and score exist, but you didn't ask for them
  }
}
```

Output:

```text
Alice
Bob
```

See [Destructuring](REF-destructuring.md).

---

## Range — numbers without creating an array

`range()` accepts one or two arguments:

```ynz
function entrypoint() -> Nothing {
  // Two-argument form: start (inclusive) to end (exclusive)
  for (number in range(1, 4)) {
    print(number)    // 1, 2, 3
  }

  // One-argument form: 0 (inclusive) to end (exclusive)
  for (number in range(3)) {
    print(number)    // 0, 1, 2
  }
}
```

Output:

```text
1
2
3
0
1
2
```

`range()` is built in. Every argument must be an `Int`. It makes each number only when the loop asks for it, so it never builds an array.

---

## Building your own iterable

Declare a shape, with its data fields and any `hidden` fields it needs to remember where it is. Then write a standalone `next` function that takes the shape as `lend self` and returns `Maybe<T>`. The loop calls `next(board)` until it returns `none`.

```ynz
shape Scoreboard {
  scores: Map<Int, Int>
  hidden position: Int = 0
}

function next(lend self: Scoreboard) -> Maybe<Int> {
  if (self.position >= self.scores.count()) {
    return none
  }
  let result = self.scores.get(self.position)
  self.position = self.position + 1
  return result
}

function entrypoint() -> Nothing {
  let board: Scoreboard = { scores: { 0: 50, 1: 40, 2: 30 } }
  for (score in board) {
    print(score)    // 50, 40, 30
  }
}
```

Output:

```text
50
40
30
```

A list gives you the item itself, not a `Maybe`. To loop over a list a shape holds, turn each item into a `Maybe` with `some`:

```ynz
shape Playlist {
  songIds: Array<Int>
  hidden position: Int = 0
}

function next(lend self: Playlist) -> Maybe<Int> {
  if (self.position >= self.songIds.count()) {
    return none
  }
  let song = some(self.songIds[self.position])
  self.position = self.position + 1
  return song
}

function entrypoint() -> Nothing {
  let playlist: Playlist = { songIds: [11, 12, 13] }
  for (song in playlist) {
    print(song)
  }
}
```

Output:

```text
11
12
13
```

A shape with no `next` function cannot be looped over:

```ynz error
shape Roster {
  title: String
}

function entrypoint() -> Nothing {
  let roster: Roster = { title: `Pirates` }
  for (item in roster) {
    print(item)
  }
}
```

The compiler stops with:

```text
Error: `Roster` cannot be iterated — it does not follow `Iterable<T>`.
   ╭─[ main.ynz:7:16 ]
   │
 7 │   for (item in roster) {
   │                ───┬──
   │                   ╰──── Add `function next(lend self: Roster) -> Maybe<T>` to make it iterable.
   │
   │ Note: For a `for` loop to work on a custom shape, the shape needs a standalone `next` function returning `Maybe<T>`. When the iterator is done, return `none`.
───╯
```

---

## Who needs custom iterables

Most developers never build one. The built-in iterables cover everyday code:

- `Array<T>` and `Fixed<T>` — go through the items
- `Map<K, V>` — go through the keys and values
- `range(start, end)` — a sequence of numbers

Custom iterables are for library authors and for cases like making values on demand.
