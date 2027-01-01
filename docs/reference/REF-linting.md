---
name: "REF-linting"
description: "The compiler catches problems at three levels. Errors block compilation. Warnings compile but flag something to fix. Suggestions are informational — the build still succeeds, and the terminal prints them as `SUGGESTION:` lines."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-12-31"
status: "active"
author: "patrick"
metadata:
  type: "reference"
---

# Linting

The compiler catches problems at three levels. Errors block compilation. Warnings compile but flag something to fix. Suggestions are informational — the build still succeeds, and the terminal prints them as `SUGGESTION:` lines.

Every rule prevents a real problem. Nothing is enforced just because "that's how it's usually done."

Each message the compiler prints has three parts: WHAT happened, WHAT to do instead, and WHY. This page shows the first part, the WHAT line, for each example. See [REF-compiler-errors.md](REF-compiler-errors.md) for the full format.

---

## Errors — code won't compile

**A value you gave away:**

```ynz error
shape Player {
  name: String
  health: Int
}

function retire(give player: Player) -> Nothing {
  print(player.name)
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, health: 100 }
  retire(player)
  print(player.name)
}
```

```
`player` was already given away and cannot be used here.
```

Call `.copy()` before giving the value away if you need it in both places.

**A path that does not return:**

```ynz error
shape Player {
  name: String
  active: Boolean
}

function getName(share player: Player) -> String {
  if (player.active) {
    return player.name
  }
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, active: true }
  print(getName(player))
}
```

```
`getName` must return a `String` on every path, but some paths fall off the end without returning.
```

**A value of the wrong type:**

```ynz error
function entrypoint() -> Nothing {
  let count: Int = `hello`
}
```

```
This value is `String`, but `count` is declared as `Int`.
```

**Assigning inside a condition:**

```ynz error
function entrypoint() -> Nothing {
  let score = 1
  if (score = 5) {
    print(score)
  }
}
```

```
This `if` condition uses `=`, which stores a value instead of asking a question.
```

Write `==` to compare: change `score = ...` into `score == ...`. To change `score`, put the assignment `score = ...` on its own line before the `if`. A `while` condition gets the same error.

**A failure that nothing handles:**

```ynz error
function loadScore() -> Int errors {
  return 42
}

function entrypoint() -> Nothing {
  print(loadScore())
}
```

```
This function can fail, but the failure is not handled here.
```

Mark the calling function `errors`, give a fallback with `.or(default)`, or check `.failed()`.

**A `Maybe` used as if it always had a value:**

```ynz error
shape User {
  name: String
}

function greet(share user: Maybe<User>) -> Nothing {
  print(user.name)
}

function entrypoint() -> Nothing {
  let user: Maybe<User> = none
  greet(user)
}
```

```
`Maybe<User>` does not have a field called `name`.
```

Check `user.exists()` first and then read `user.value`, or give a fallback with `user.or(default)`.

**Changing a `const`:**

```ynz error
function entrypoint() -> Nothing {
  const name = `Patrick`
  name = `Alice`
}
```

```
`name` cannot be changed — it was declared with `const`.
```

**Mixed types in a collection:**

```ynz error
function entrypoint() -> Nothing {
  let stuff = [42, `hello`]
}
```

```
Element 2 has type `String`, but the array expects `Int`.
```

All elements of an array must have the same type.

**Adding to a fixed array:**

```ynz error
function entrypoint() -> Nothing {
  let nums: Fixed<Int> = [1, 2, 3]
  nums.add(4)
}
```

```
`Fixed<Int>` does not have a method called `add`.
```

`Fixed<Int>` is size-locked. Use `Array<Int>` if the list needs to grow.

**Sharing with a background task:**

```ynz error
shape Report {
  title: String
}

function processReport(share report: Report) -> Nothing {
  print(report.title)
}

function entrypoint() -> Nothing {
  let report: Report = { title: `Weekly` }
  background processReport(report)
}
```

```
Cannot use `background` with a function that borrows its arguments.
```

A `background` task can outlive the function that started it. Take the parameter as `give`, or pass `report.copy()` to a function that takes `give`. See [REF-concurrency.md](REF-concurrency.md).

**A lowercase built-in type name:**

```ynz error
function entrypoint() -> Nothing {
  let health: int = 100
}
```

```
`int` is not a type name.
```

Write `Int`. See [REF-naming.md](REF-naming.md).

**A type name that starts with a lowercase letter:**

```ynz error
shape player {
  name: String
}

function entrypoint() -> Nothing {
  let hero: player = { name: `Ana` }
  print(hero.name)
}
```

```
The shape name `player` does not start with a capital letter, but the name of a type has to.
```

Write `Player`, in the declaration and everywhere it is used. The same goes for an `options` name.

**A function, variable, parameter, constant or module name that starts with a capital letter:**

```ynz error
function FetchUser(name: String) -> String {
  return name
}

function entrypoint() -> Nothing {
  print(FetchUser(`Ana`))
}
```

```
The function name `FetchUser` starts with a capital letter, but only the names of types do.
```

Write `fetchUser`, in the declaration and everywhere it is used.

**The same name imported twice:**

```ynz excerpt
import { Player } from `models/game`
import { Player } from `external/legacy`

function entrypoint() -> Nothing {
  print(`hello`)
}
```

```
`Player` is imported twice in this file, so a use of `Player` could mean one import or the other.
```

Give the second import another name: `import { Player as Player2 } from `external/legacy``.

**A list index past the last item:**

```ynz error
function entrypoint() -> Nothing {
  let scores: Fixed<Int> = [90, 85, 78]
  let fourth = scores[3]
  print(fourth)
}
```

```
The index 3 is past the end of this list, which holds 3 items.
```

Use an index from `0` to `2`. The compiler checks this only when the index is a number you wrote and the list's length is known when the program is compiled. It checks an `Array` the same way when the compiler stores it as a `Fixed` list because the `Array` never grows: reading or writing past its end would stop the program there too.

**A `Number` with too many or too few digits:**

```ynz error
function entrypoint() -> Nothing {
  let huge: Number<5000> = 0.001
  print(huge)
}
```

```
`Number<5000>` asks for 5000 digits of precision, but `Number<N>` allows only 1 to 4096.
```

Write `Number<4096>`, or any whole number from 1 to 4096 that covers the digits you need.

---

## Warnings — compiles, but fix this

**Unreachable code:**

```ynz
function finish() -> String {
  return `done`
  print(`after return`)
}

function entrypoint() -> Nothing {
  print(finish())
}
```

```
This code will never run, because the `return` before it ends the function.
```

Delete the code after `return`, or move the `return` below the code you want to keep. Several lines in a row after a `return` give one warning, not one each. The rule `dead-code` reports the other provable cases: lines after a `when` that covers every case and returns in each, and lines after `while (true)`, which has no way out but a `return`.

**Unused import:**

```ynz
// services/users.ynz
export function fetchUser(id: Int) -> String {
  return `user ${id.toString()}`
}

export function createUser(id: Int) -> String {
  return `new user ${id.toString()}`
}
```

```ynz excerpt
// entrypoint.ynz
import { fetchUser, createUser } from `services/users`

function entrypoint() -> Nothing {
  print(fetchUser(1))
}
```

```
`createUser` is imported but never used.
```

Remove the name from the import, or use it.

**Unused variable:**

```ynz
function entrypoint() -> Nothing {
  let leftover = 5
  print(`done`)
}
```

```
`leftover` is created here, but nothing ever reads its value.
```

Delete the line. When the value comes from a call, such as `let result = fetch()`, keep just `fetch()`, because the call still has to run.

**Unused function:**

```ynz
function neverCalled() -> Int {
  return 1
}

function entrypoint() -> Nothing {
  print(`done`)
}
```

```
`neverCalled` is never called in this file, and it is not exported, so no other file can call it.
```

Delete the function, call it, or write `export` before it if other files should use it. `entrypoint`, and functions that a contract names, are never reported.

**Unused shape or options:**

```ynz
shape Leftover {
  size: Int
}

function entrypoint() -> Nothing {
  print(`done`)
}
```

```
The shape `Leftover` is never used in this file, and it is not exported, so no other file can use it.
```

Delete it, use it, or write `export` before it if other files should use it.

**Unused function parameter:**

```ynz
function addUp(first: Int, second: Int, ignored: Int) -> Int {
  return first + second
}

function entrypoint() -> Nothing {
  let total = addUp(1, 2, 3)
  print(total.toString())
}
```

```
`ignored` is a parameter of `addUp`, but `addUp` never reads it.
```

Remove the parameter from the function and from every call. Exported functions, functions that a contract names, and `self` are never reported, because other code depends on their parameter lists.

**Unused `follows`:**

```ynz
shape Greeter {
  greet(share self) -> String
}

shape English follows Greeter {
  name: String
}

function greet(share self: English) -> String {
  return self.name
}

function entrypoint() -> Nothing {
  let english: English = { name: `hi` }
  print(english.name)
}
```

```
`English` says it follows `Greeter`, but nothing in this file uses `English` as a `Greeter`.
```

Delete `follows Greeter`, or use the contract: call `greet`, or take a `dynamic Greeter` parameter. An exported shape is never reported, because other files may use it.

**Unused export:**

```ynz
export function helper() -> Int {
  return 1
}
```

```
The function `helper` is exported, but no other file in this project uses it.
```

Remove `export` if only this file uses it, delete `helper` if nothing uses it, or import it in the file that needs it. Importing the whole file under one name, re-exporting the name, or naming it in the signature of an export that is used all count as using it. The rule runs when you build a project (a folder with a `yinz.toml`) whose files include the `entrypoint` function. A library has no `entrypoint`, so its exports are never reported, and neither is a single file built on its own.

**A name declared twice:**

```ynz
function entrypoint() -> Nothing {
  let total = 1
  if (total > 0) {
    let total = 2
    print(total)
  }
  print(total)
}
```

```
`total` is declared here, but a variable named `total` is already in use around this line, so the new `total` hides it until this block ends.
```

Give the inner one another name, such as `total2`, or drop `let` to change the value that already exists. The rule covers a parameter, a variable or a loop variable that an inner block declares again. Two loops in a row that use the same loop variable are fine, because the first one is gone by the time the second starts.

**A failure that nothing reacts to:**

```ynz
function safeDivide(total: Int, games: Int) -> Int errors {
  return total / games
}

function report(total: Int, games: Int) -> Nothing {
  let average = safeDivide(total, games)
  if (average.failed()) {
  }
  print(`done`)
}

function entrypoint() -> Nothing {
  report(10, 2)
}
```

```
`average.failed()` checks for a failure, but the block under it is empty, so the failure is silently ignored.
```

Put a line in the block that reacts, such as `print(average.message)`, or mark the function `errors` so the failure goes up to the caller.

**Every way does the same thing:**

```ynz
function score(bonus: Boolean) -> Int {
  if (bonus) {
    return 7
  }
  return 7
}

function entrypoint() -> Nothing {
  print(score(true))
}
```

```
The lines inside this `if` and the `return` right after it do exactly the same thing, so which way `bonus` goes changes nothing.
```

Delete the `if` and keep the one `return`. When the condition calls a function, the advice keeps the call on a line of its own, so the program still does everything it did before. The same rule fires on a `when` whose cases, `else =>` included, all hold the same lines.

**A condition that never changes:**

```ynz
function entrypoint() -> Nothing {
  const debug = false
  if (debug) {
    print(`debug on`)
  }
  print(`done`)
}
```

```
The condition `debug` is always false (`debug` is a `const` that is always false), so the lines inside never run.
```

Delete the block, or make the condition depend on a value that can change, such as a parameter. `while (true)` is never reported, because an endless loop is written that way on purpose.

**A `wait` that waits for nothing:**

```ynz
function double(value: Int) -> Int {
  return value * 2
}

function entrypoint() -> Nothing {
  let doubled = wait double(4)
  print(doubled)
}
```

```
This `wait` is redundant: `double` does not suspend, so it has already finished when the next line runs.
```

Remove `wait`. It does no harm, so keeping it for clarity is your choice.

**A banned keyword:**

```ynz
function entrypoint() -> Nothing {
  let type = `player`
  print(type)
}
```

```
`type` is not a keyword in Yinz.
```

The compiler warns each time the word appears, then reads it as an ordinary name. Declare data with `shape`, not `type`. A declaration that starts with `type Player { ... }` also fails to parse. See [REF-compiler-errors.md](REF-compiler-errors.md).

---

## Suggestions — informational, the build still succeeds

Suggestions are informational. The IDE shows all of them as hints. `ynz build` prints the ones that come from a lint rule as `SUGGESTION:` lines, and the build still succeeds. `ynz build --release` leaves them out.

**An array that never grows, and a variable that never changes.** When a function only reads, counts, writes the items of or loops over an `Array<T>` of `Int`, `Float` or `Boolean` that it creates from a list like `[1, 2, 3]`, and never grows it or passes it on, the compiler stores it as `Fixed<T>`. When nothing reassigns a `let`, the compiler treats it as `const`. The IDE underlines the `Array` or the `let` you wrote with a dotted line. Hover for the explanation. The lightbulb action rewrites the word for you. See [REF-ide-hints.md](REF-ide-hints.md). For the `Array`, the rule `prefer-fixed-when-immutable` also prints a suggestion that says the same thing and shows what to write:

```ynz
function entrypoint() -> Nothing {
  let scores: Array<Int> = [10, 20, 30]
  print(scores[1])
}
```

```
Write `Fixed` instead of `Array` in the annotation: `scores: Fixed<Int>`. If you do need to add items later, keep `Array`.
```

The rule fires only where the compiler already stores the list as `Fixed<T>`, so it never asks you to give up a list that grows.

The `let` case has its own rule, `mutable-when-const-suffices`, which prints a suggestion that shows the line to write:

```ynz
function entrypoint() -> Nothing {
  let maxHealth = 100
  print(maxHealth)
}
```

```
`maxHealth` is written with `let`, but nothing in this function ever gives it a new value, changes it or lends it out to be changed, so the compiler already treats it as a `const`.
```

Write `const maxHealth = 100`. If you do need to change the value later, keep `let`.

**A large value copied into a background task.** The rule `large-background-copy` fires when a `background` call copies a value larger than 64 bytes, because you wrote `.copy()` or because you read the value again after the call:

```ynz
shape Report {
  a: Int
  b: Int
  c: Int
  d: Int
  e: Int
  f: Int
  g: Int
  h: Int
  i: Int
}

function summarize(report: Report) -> Nothing {
  print(`${report.a}`)
}

function entrypoint() -> Nothing {
  let report: Report = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9 }
  background summarize(report)
  print(`${report.b}`)
}
```

```
Copying 72 bytes into a background task (the compiler chose to copy because the value is read after this line).
```

Restructure the code so the value is not read after the `background` call, and the compiler hands it to the task without copying it.

**A string that a loop grows.** The rule `string-appended-in-place` fires on a `let` string that a loop grows with a line that starts with the string itself. The compiler adds each new piece to the string you already have, instead of building a new string on every pass:

```ynz
function entrypoint() -> Nothing {
  let text = ``
  for (index in range(0, 100)) {
    text = `${text}${index},`
  }
  print(text)
}
```

```
`text` is grown by adding to its end inside a loop, and the compiler adds each new piece to the string it already has instead of building a new string on every pass.
```

Nothing needs to change. To keep this speed, write every change to the string with the string first, and give it no other value after it is created. A change that puts the new text in front, or gives the string another value, builds a new string on every pass, and the rule stays silent.

**A check that cannot fail.** The rule `prefer-no-redundant-is` fires on `value is Circle` when `value` is already known to be a `Circle`: it was declared as one, or an earlier `is` check or assignment showed it:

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
  if (circle is Circle) {
    print(circle.radius)
  }
}
```

```
The check `circle is Circle` is always true: `circle` is already known to be a `Circle` here.
```

Delete the `if` and keep the lines inside it. The program runs the same either way. Asking `circle is Square` of a `Circle` is an error, because that check is always false.

**Blocking sleep.** The rule `prefer-yielding-sleep` fires on `sleepBlocking` in programs that have a scheduler:

```ynz
function entrypoint() -> Nothing {
  sleepBlocking(100)
}
```

```
`sleepBlocking` parks the current thread — it sits idle and runs nothing else until the time is up.
```

Write `wait sleep(100)` instead. Your function pauses just the same, and the thread stays free to run other tasks.

**Shapes used by different background tasks.** The rule `cross-thread-fields-not-padded` fires when different `background` tasks use fields of a shape whose layout the compiler cannot pad because another file can see it:

```ynz
export shape Counters {
  hits: Int
  misses: Int
}

function record(give counters: Counters) -> Nothing {
  wait sleep(1)
  print(counters.hits.toString())
}

function entrypoint() -> Nothing {
  let counters: Counters = { hits: 3, misses: 1 }
  background record(counters)
}
```

```
Fields of `Counters` are used by different background tasks, but the compiler could not add cache-line padding to it.
```

Keep hot cross-task state in a shape declared in the same file and not exported. The compiler pads that kind of shape automatically.

**Arrays stored as separate per-field arrays.** The rule `array-using-soa-layout` tells you when the compiler stores a large, never-grown `Array` of shape values as one block of memory per field because your loops read at most two fields. There is nothing to change. The program behaves the same either way.

**Money stored as a `Float`.** The rule `avoid-float-for-finance` fires on a `let` or `const` annotated `Float`, set from a decimal literal, whose name holds a money word such as `price`, `cost`, `tax` or `fee`:

```ynz
function entrypoint() -> Nothing {
  let price: Float = 19.99
  print(`${price}`)
}
```

```
`price` holds money as a `Float`, which cannot store most decimal amounts exactly.
```

Declare it as `let price: Number = 19.99`. A `Number` keeps decimal amounts exact, so prices add up to the cent.

**A function with many parameters.** The rule `long-parameter-list` fires on a function with five or more parameters:

```ynz
function describe(name: String, health: Int, mana: Int, level: Int, gold: Int) -> Int {
  return health + mana + level + gold
}

function entrypoint() -> Nothing {
  print(describe(`Ana`, 1, 2, 3, 4))
}
```

```
`describe` takes 5 parameters, so every call has to line up 5 values in the right order.
```

Group the parameters into a shape and take one value of it instead. The message writes the shape out for you, using your parameter names and types.

**A function that is too long.** The rule `max-function-length` fires on a function longer than 50 lines. The message names the block to move out, such as the biggest `for` loop, so you know where to cut:

```
`report` is 62 lines long, more than the 50 lines this check allows.
```

Move the named block into its own function, give that function a name that says what the block does, and call it from the long function.

**Blocks nested too deep.** The rule `max-nesting-depth` fires on a block that sits inside more than four other `if`, `while`, `for` or `match` blocks. It fires once, on the block that opens the fifth level:

```ynz
function check(share ready: Boolean) -> Nothing {
  if (ready) {
    if (ready) {
      if (ready) {
        if (ready) {
          if (ready) {
            print(`deep`)
          }
        }
      }
    }
  }
}

function entrypoint() -> Nothing {
  check(true)
}
```

```
In `check`, the `if` check `if (ready) {` sits inside more than 4 other blocks.
```

Move the named block and everything inside it into its own function.

**A one-letter name.** The rule `single-letter-variables` fires on a `let` or `const` with a one-letter name when the value says what it holds:

```ynz
shape Player {
  name: String
  score: Int
}

function entrypoint() -> Nothing {
  let player: Player = { name: `Ana`, score: 7 }
  let s = player.score
  print(`${s}`)
}
```

```
`s` is a single letter, so a reader has to find the line that sets it to learn what it holds.
```

Write `let score = player.score`, as the message shows, and use `score` wherever you used `s`. A name like `i` in `let i = 0` gets no suggestion, because nothing in `0` gives a better name.

**A number with no name.** The rule `magic-numbers` fires on a number other than 0, 1 and -1 that you calculate with or compare:

```ynz
shape Player {
  health: Int
}

function isWeak(share player: Player) -> Boolean {
  return player.health < 25
}

function entrypoint() -> Nothing {
  let player: Player = { health: 20 }
  print(`${isWeak(player)}`)
}
```

```
The number `25` is written here without saying what it means.
```

Write `const healthLimit = 25` on the line above and use `healthLimit` where the `25` is. A number you give to a `let` or `const`, list in an array, map or shape, or pass to a function is already named by that line or by the parameter, so it gets no suggestion.

**The same steps written twice.** The rule `duplicate-code` fires on a function with at least five statements that does exactly what an earlier function in the same file does, when only the names of its parameters and variables differ:

```
`second` does exactly the same 5 steps as `first`; only the names of its values differ.
```

Keep one function and call it from both places. The rule compares functions within one file only. A function that differs in a number, a word or an operator is not a copy.

**Overflow checks the compiler left out.** The rule `int-overflow-checks-removed` fires once for each function where the compiler proved from a loop's fixed limit that some `Int` additions, subtractions or multiplications in the loop can never overflow, so it left out their overflow check. There is nothing to change. To keep the speed when you change the loop, write its limit as a number or as a `let` you never change; a limit only known while the program runs gives its calculations their check back.

**Overflow checked once after a loop.** The rule `int-loop-checks-batched` fires once for each loop over a long list that only adds and subtracts `Int` values, where the compiler checks for overflow once after the loop instead of on every addition. There is nothing to change: the program gives the same answer and stops with the same error on the same line. To keep the speed when you change the loop, keep its body to additions and subtractions of the item's fields, plain numbers and values the loop never changes. A multiplication, an `if`, a call or a write to the list inside the loop makes the compiler check every addition again.

**Two turns of a loop at a time.** The rule `loop-unrolled-by-two` fires once for each loop that reads the items of a list, makes no calls and does not run a small, fixed number of times. The compiler does two turns of the loop's work each time round, so it counts and checks half as often. There is nothing to change: the program gives the same answer, and a turn that fails stops with the same error on the same line. To keep the speed when you change the loop, keep its body to calculations, comparisons, `let`, `if`, reading the fields of the item, reading an item of a list and `.count()` of a list or text. A call, a write into a list, a second loop inside it or a `return` makes the compiler leave the loop as it is, and so does a loop that is known to run 32 times or fewer.
