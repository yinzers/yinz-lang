# `examples/primantis-orders/` — Compile-Error Gallery

**Layout: gallery** (loose `.ynz` files, no `yinz.toml`). Not a Yinz project — these files are standalone scripts the compiler ingests one at a time to show error diagnostics.

**Theme:** Primanti's kitchen — orders going sideways during the rush. Each file's error classes triggered with restaurant-flavored code (sandwiches, orders, tabs, toppings). Deeper theming on the M1/M2/M4 files; the remaining files have a themed header + light variable renames with the error-trigger patterns kept identical to the originals.

One file per work item that adds compile-error classes, showing every compile error that work item's diagnostics can produce. Yinz multi-errors (up to 50 per compile per [`docs/reference/REF-compiler-errors.md`](../../docs/reference/REF-compiler-errors.md)), so each file demonstrates many simultaneous diagnostics in one compile run.

## How to run

```bash
source $HOME/.cargo/env
./target/debug/ynz build examples/primantis-orders/m1_errors.ynz   # prints all M1 errors
./target/debug/ynz build examples/primantis-orders/m2_errors.ynz   # M1 + M2 errors
./target/debug/ynz build examples/primantis-orders/m3_errors.ynz   # M1 + M2 + M3 errors
# ... and so on, one file per work item
```

These files are INTENTIONALLY broken — they're not meant to compile. The point is to see the teaching diagnostics in action.

## What each file covers

| File | Status | Error classes demonstrated |
|---|---|---|
| **m1_errors.ynz** | ✅ shipped | Unterminated string, unknown character, banned `fn` keyword, missing function body, type mismatch (`String` vs `Nothing`) |
| **m2_errors.ynz** | ✅ shipped | const reassignment, mixed-type arithmetic, integer overflow at parse time, banned compound assignment (`+=`), bignum deferral (`Number<N>` for N > 34), division by zero (runtime) |
| **m3_errors.ynz** | ✅ shipped | Missing return path, dead code after return, banned `match`/`switch` keywords, loop variable mutation, argument arity mismatch, argument type mismatch, duplicate function name, `is` type-pattern deferral |
| **m4_errors.ynz** | in-progress (M4 phases) | Methods inside shape body, `override` keyword used, struct-literal prefix form (`Player { ... }`), `const` passed to `lend` parameter, use-after-give, double-lend, cyclic extends, missing `follows` method, base-shape instantiation, banned `type`/`struct`/`class`/`interface`/`enum`/`abstract` keywords |
| **m5_errors.ynz** | future | generics + collections error classes |
| **m6_errors.ynz** | future | options + union narrowing error classes |
| **m7_errors.ynz** | future | string + errors + iterables error classes |
| **m8_errors.ynz** | future | module + sensitive + concurrency error classes |
| **v0_2_m1_errors.ynz** | ✅ shipped | feature-registry SSOT diagnostics |
| **v0_2_m2_errors.ynz** | ✅ shipped | LSP diagnostic flow verification |
| **v0_2_m3_errors.ynz** | ✅ shipped | watch-daemon diagnostics |
| **v0_2_m4_errors.ynz** | ✅ shipped | file-watcher path errors |
| **v0_2_m5_errors.ynz** | ✅ shipped | LSP rename + refactor errors |
| **[v0_3_m1_errors.ynz](v0_3_m1_errors.ynz)** | ✅ shipped | share-param (carry-forward), lend-cross-thread, large-copy warning, kernel-mode rejections (commented, triggered in-process) |
| **[v0_3_m3e_errors.ynz](v0_3_m3e_errors.ynz)** | ✅ shipped | DynamicDispatch reject (vtable call in suspending context); FFI cross-module suspension (not yet reachable — documented for when FFI ships). Universal cross-module reject removed — all analyzable cross-module suspending calls now compile and run. |
| **v0_3_m3f_errors.ynz** | deliberate omission — no entry | M3f introduced no new compile-error class. Both bugs (same-callee wide-EC aliasing; parallel-group bool frame-slot corruption) were SILENT miscompiles — no diagnostic fired, no error to trigger. The fix makes the programs produce correct values, not new errors. Regression coverage lives in permanent fixtures under `crates/ynz-driver/tests/fixtures/v0_3_m3f_*.ynz` instead. |
| **v0_3_m5_errors.ynz** | deliberate omission — no entry | v0.3-M5 (by-value array/map storage + auto-SoA) shipped ZERO new compile-error classes. The contingent D6 loud-reject fallback never armed (the by-value parity gate stayed green), and M5 in fact REMOVED an error class: the `ArrayShapeRuntimeFieldWithWait` guard was LIFTED (its former triggers in `v0_3_m3a_errors.ynz` are annotated as lifted, not deleted history). Auto-SoA is a silent codegen layout choice surfaced via the Tier 3 lint `array-using-soa-layout` (a suggestion, not an error — no gallery trigger applies). Coverage lives in `crates/ynz-driver/tests/fixtures/m5_p3_*.ynz` / `m5_p4_*.ynz` and the pirates-roster demo instead. |
| **[v0_3_m7_errors.ynz](v0_3_m7_errors.ynz)** | ✅ shipped | Aliasing-call rejection (v0.3-M7 Phase 2, FRAGO 002): same value passed as both `share` and `lend`, same value passed to two `lend` positions, whole-vs-part overlap (`order` + `order.slip`). Closes the false-`noalias` optimizer miscompile class at compile time. |
| **[v0_3_m9_errors.ynz](v0_3_m9_errors.ynz)** | ✅ shipped | A union passed, returned, annotated or stored where one of its variants is expected (`UnionWhereVariantExpected`), a union match that leaves a non-shape variant unhandled, and an argument of another type than the one its generic function's type parameter already stands for (`ArgumentConflictsWithTypeParameter`, `sameKind(plain, special)`), a hidden field whose default is not its declared type, a read of a value an earlier `add` handed over (`ConsumedByStore`), a `Map` keyed by a shape (not supported yet), a `Number<50>` or a `sensitive String` (both refused by design) (`MapKeyNotStorable`), and a union given to a generic parameter of a `background` task (`BackgroundUnionToGenericParameter`), and a `for` loop whose body assigns the root of the list it walks (`WalkedListWrittenInLoop`). |
| **[v0_3_m10_dynamic_errors.ynz](v0_3_m10_dynamic_errors.ynz)** | ✅ shipped | What a `dynamic Contract` refuses: a contract that writes `Self` after the receiver or takes `give self`, a `dynamic` value stored in a shape field, handed back from a function, kept in a `Maybe`, `Map`, union or channel, written as a `give` parameter or stored under another name, read from an array by position or through an array function other than `add`, `count` and `for`, built from a shape that does not follow the contract, and called inside a function that can pause. |
| **[v0_4_tier1_lint_errors.ynz](v0_4_tier1_lint_errors.ynz)** | ✅ shipped | The v0.4 Tier 1 lint errors that fire while the file is checked: a `Fixed` list read or written past its last item (`out-of-bounds-literal`) and a `Number<N>` above 4096 digits (`out-of-precision-literal`). `type-naming` and `variable-naming` report only in a file with no other error, and `duplicate-import-name` needs two files, so they are covered by tests instead. |
| **[v0_4_boolean_words_errors.ynz](v0_4_boolean_words_errors.ynz)** | ✅ shipped | The boolean words: `&&`, `||` and `!` each name the word to write (`and`, `or`, `not`), and a `not` on the right side of a comparison needs parentheses. |
| **[v0_4_when_errors.ynz](v0_4_when_errors.ynz)** | ✅ shipped | `when` picks one of several cases: arms written inside an `if` are refused and point to `when`, a `when` value needs parentheses, and a `when` with no arms picks nothing. |

## Why this exists

Every work item that adds compile-error classes adds one new gallery file named `<version>_<slug>_errors.ynz`, registered in `crates/ynz-driver/tests/error_galleries.rs`; existing gallery files stay as they are. Each trigger has a `// WHY:` comment naming the diagnostic class. This gives maintainers a visible reference for the language's teaching diagnostics — the human-eyes-on layer that automated snapshot tests can't replace.

## Companion: `examples/pirates-roster/`

The `examples/pirates-roster/entrypoint.ynz` file is the parallel success-path showcase — every feature working in context. Together, `pirates-roster/` + `primantis-orders/` give end-to-end coverage of what Yinz produces in both happy-path and error-path cases.
