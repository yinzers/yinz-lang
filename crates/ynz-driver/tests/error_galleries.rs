use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn ynz_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ynz"))
}

fn galleries_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/primantis-orders")
}

fn gallery(name: &str) -> PathBuf {
    galleries_dir().join(name)
}

fn compile_gallery(path: &Path) -> (String, i32) {
    let out = Command::new(ynz_binary())
        .args(["run", path.to_str().unwrap()])
        .env("CLICOLOR", "0")
        .output()
        .expect("failed to spawn ynz binary");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let code = out.status.code().unwrap_or(-1);
    (stderr, code)
}

fn count_errors(stderr: &str) -> usize {
    stderr.lines().filter(|l| l.starts_with("Error:")).count()
}

#[test]
fn low_m4_gallery_loses_capped_errors_or_keyword_ban_diagnostics() {
    let (stderr, code) = compile_gallery(&gallery("m4_errors.ynz"));
    assert_ne!(code, 0, "m4 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 50,
        "m4 gallery must produce exactly 50 errors (cap); got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("type"),
        "m4 gallery must mention `type` keyword ban; got:\n{stderr}"
    );
    assert!(
        stderr.contains("struct"),
        "m4 gallery must mention `struct` keyword ban; got:\n{stderr}"
    );
    assert!(
        stderr.contains("class"),
        "m4 gallery must mention `class` keyword ban; got:\n{stderr}"
    );
}

#[test]
fn low_m5_gallery_loses_collection_array_diagnostics() {
    let (stderr, code) = compile_gallery(&gallery("m5_errors.ynz"));
    assert_ne!(code, 0, "m5 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (7..=12).contains(&error_count),
        "m5 gallery must produce 7–12 errors; got {error_count}.\nstderr:\n{stderr}"
    );
}

#[test]
fn low_m6_gallery_loses_union_or_narrowed_background_rejection() {
    let (stderr, code) = compile_gallery(&gallery("m6_errors.ynz"));
    assert_ne!(code, 0, "m6 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (7..=14).contains(&error_count),
        "m6 gallery must produce 7–14 errors; got {error_count}.\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains("cannot yet be used as a `background` receiver"),
        "m6 gallery must include the narrowed-union background-receiver rejection \
         (FRAGO 026); got:\n{stderr}"
    );
}

#[test]
fn low_m7_gallery_loses_keyword_string_or_iterable_diagnostics() {
    let (stderr, code) = compile_gallery(&gallery("m7_errors.ynz"));
    assert_ne!(code, 0, "m7 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (6..=12).contains(&error_count),
        "m7 gallery must produce 6–12 errors; got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("not handled"),
        "m7 gallery must include an unhandled-errors diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("for` loops"),
        "m7 gallery must include a not-iterable diagnostic; got:\n{stderr}"
    );
}

#[test]
fn low_m8_gallery_loses_concurrency_ownership_or_channel_close_diagnostic() {
    let (stderr, code) = compile_gallery(&gallery("m8_errors.ynz"));
    assert_ne!(code, 0, "m8 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (26..=37).contains(&error_count),
        "m8 gallery must produce 26–37 errors; got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("background"),
        "m8 gallery must include a background-share diagnostic; got:\n{stderr}"
    );

    assert!(
        stderr.contains("`send()` gave it away"),
        "m8 gallery must include the ConsumedBySend diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("which is what was sent"),
        "m8 gallery must include the alias-class `{{via}}` form of ConsumedBySend; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`other` was stored in `rows` and cannot be used here"),
        "m8 gallery must include the ConsumedByStore diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("Only a `give` parameter can be given away."),
        "m8 gallery must include the ParamNeedsGive diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("parameter of `m8HopB`") && stderr.contains("parameter of `m8HopA`"),
        "m8 gallery must report both m8HopB's and m8HopA's missing `give` in one build; got:\n{stderr}"
    );
    assert!(
        stderr.contains("so someone here still holds it."),
        "m8 gallery must include the TransferNeedsCopy diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("is a field of `bucket`"),
        "m8 gallery must include TransferNeedsCopy's field reason; got:\n{stderr}"
    );
    assert!(
        stderr.contains("returns a piece of its `b` argument"),
        "m8 gallery must include TransferNeedsCopy's returns-a-piece reason; got:\n{stderr}"
    );
    assert!(
        stderr.contains("which is not a named binding"),
        "m8 gallery must include the HandleChannelArgNeedsBinding diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("wire.send(rows.copy())"),
        "m8 gallery must include the const-send refusal with the send-sink advice; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`.close()` takes no arguments"),
        "m8 gallery must include the close-takes-no-arguments diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("Call it bare: wire.close()"),
        "m8 gallery must render the close-takes-no-arguments WHAT-INSTEAD; got:\n{stderr}"
    );
    assert!(
        stderr.contains("which is what was given away"),
        "m8 gallery must include the same-call alias-pair use-after-give; got:\n{stderr}"
    );
    for line in stderr.lines() {
        if line.contains(" │ ") && line.contains("// WHY:") && !line.contains("─▶") {
            panic!("a diagnostic's caret line landed inside a `// WHY:` comment:\n{line}\n\nfull stderr:\n{stderr}");
        }
    }
    assert!(
        stderr.contains("Available methods: send(value), receive(), close()."),
        "m8 gallery must list close() among a channel's methods; got:\n{stderr}"
    );
    assert!(
        stderr.contains("Available methods: send(value), receive()."),
        "m8 gallery must keep the handle's method list without close(); got:\n{stderr}"
    );
    assert!(
        stderr.contains("hasn't been checked with `.failed()` yet"),
        "m8 gallery must include the MessageBeforeFailedCheck diagnostic; got:\n{stderr}"
    );
}

#[test]
fn low_v0_3_m1_gallery_loses_share_param_lend_or_large_copy_diagnostic() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m1_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m1 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    let warning_count = stderr.lines().filter(|l| l.starts_with("Warning:")).count();
    let large_copy_suggestion_count = stderr.matches("lint: large-background-copy").count();

    assert!(
        (2..=5).contains(&error_count),
        "v0_3_m1 gallery must produce 2–5 errors; got {error_count}.\nstderr:\n{stderr}"
    );
    assert_eq!(
        warning_count, 0,
        "v0_3_m1 gallery must produce no warnings: large-copy is a suggestion; got {warning_count}.\nstderr:\n{stderr}"
    );
    assert_eq!(
        large_copy_suggestion_count, 1,
        "v0_3_m1 gallery must produce exactly 1 large-copy suggestion; got {large_copy_suggestion_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("borrows its arguments"),
        "v0_3_m1 gallery must include share-param diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("mutates its arguments via `lend`"),
        "v0_3_m1 gallery must include lend-cross-thread diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("Copying") && stderr.contains("bytes into a background task"),
        "v0_3_m1 gallery must include the large-copy suggestion; got:\n{stderr}"
    );
}

#[test]
fn low_v0_3_m3b_gallery_loses_mutate_through_share_param_class() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m3b_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m3b gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (6..=10).contains(&error_count),
        "v0_3_m3b gallery must produce 6–10 errors; got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("`pickle` is declared `share`")
            && stderr.contains("fields cannot be changed"),
        "v0_3_m3b gallery must include direct-field share-mutation diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`ticket`") && stderr.contains("modified through `stamp`"),
        "v0_3_m3b gallery must include transitive share-mutation diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`lineItems` is declared `share`")
            && stderr.contains("elements cannot be changed"),
        "v0_3_m3b gallery must include collection-method share-mutation diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`self` is declared `share`")
            && stderr.contains("fields cannot be changed"),
        "v0_3_m3b gallery must include share-self receiver-mutation diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`prices` is declared `share`") && stderr.contains("elements cannot be changed"),
        "v0_3_m3b gallery must include direct-element-assign share-mutation diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`voucher`") && stderr.contains("needs to modify it (`lend`)"),
        "v0_3_m3b gallery must include share→explicit-lend escalation diagnostic; got:\n{stderr}"
    );
}

#[test]
fn low_v0_3_m4_gallery_loses_channel_construction_method_handle_or_lint_class() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m4_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m4 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (14..=17).contains(&error_count),
        "v0_3_m4 gallery must produce 14–17 errors; got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("capacity must be at least 1"),
        "v0_3_m4 gallery must include non-positive-capacity diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("capacity must be an `Int`"),
        "v0_3_m4 gallery must include wrong-capacity-type diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`Channel` needs an element type"),
        "v0_3_m4 gallery must include missing-element-type diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("takes at most one argument"),
        "v0_3_m4 gallery must include too-many-args diagnostic; got:\n{stderr}"
    );

    assert!(
        stderr.contains("does not have a method called `push`"),
        "v0_3_m4 gallery must include unknown-conduit-method diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("carries `Int` values, but you're sending `String`"),
        "v0_3_m4 gallery must include send-wrong-element-type diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("backpressure working, not a deadlock"),
        "v0_3_m4 gallery must carry the backpressure teaching text in the send diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`.receive()` takes no arguments"),
        "v0_3_m4 gallery must include receive-takes-no-arguments diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("can suspend — it must be its own statement"),
        "v0_3_m4 gallery must include statement-position diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("needs the channel held in a named binding"),
        "v0_3_m4 gallery must include named-binding-receiver diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("can't see where `line` got its channel"),
        "v0_3_m4 gallery must include the receiver-origin diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("cannot cross a task boundary"),
        "v0_3_m4 gallery must include unsupported-element-type diagnostic; got:\n{stderr}"
    );

    assert!(
        stderr.contains("never suspends — the handle form needs a suspending function"),
        "v0_3_m4 gallery must include non-suspending-callee handle diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("This task takes no channel"),
        "v0_3_m4 gallery must include send-with-no-channel-param diagnostic; got:\n{stderr}"
    );

    assert!(
        stderr.contains("borrows its arguments"),
        "v0_3_m4 gallery must include the auto-Arc boundary (generic share-param) diagnostic; got:\n{stderr}"
    );

    assert!(
        stderr.contains("lint: cross-thread-fields-not-padded"),
        "v0_3_m4 gallery must fire cross-thread-fields-not-padded with its rule code; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`PalletLabel`") && stderr.contains("it is exported"),
        "the padding-decline lint must name the shape and the export reason; got:\n{stderr}"
    );
    assert!(
        stderr.contains("cache line"),
        "the padding-decline lint must teach the cache-line mechanism; got:\n{stderr}"
    );
    assert!(
        stderr.contains("lint: prefer-yielding-sleep"),
        "v0_3_m4 gallery must fire prefer-yielding-sleep with its rule code; got:\n{stderr}"
    );
    assert!(
        stderr.contains("wait sleep(5)"),
        "prefer-yielding-sleep must echo the literal ms into WHAT-INSTEAD; got:\n{stderr}"
    );
}

#[test]
fn low_v0_3_m7_gallery_loses_aliasing_call_rejection() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m7_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m7 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert!(
        (3..=5).contains(&error_count),
        "v0_3_m7 gallery must produce 3–5 errors; got {error_count}.\nstderr:\n{stderr}"
    );

    assert!(
        stderr.contains("passed to `copyQuantity` twice in the same call")
            && stderr.contains("`share` (a read-only view)")
            && stderr.contains("`lend` (the function modifies it)"),
        "v0_3_m7 gallery must include the share+lend aliasing diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("passed to `swapQuantities` twice in the same call"),
        "v0_3_m7 gallery must include the lend+lend aliasing diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains("`order.slip` is part of `order`"),
        "v0_3_m7 gallery must include the whole-vs-part overlap diagnostic; got:\n{stderr}"
    );
    assert!(
        stderr.contains(".copy()") && stderr.contains("only way that value is reached"),
        "v0_3_m7 aliasing diagnostic must carry its WHAT-INSTEAD/WHY teaching text; got:\n{stderr}"
    );
}

#[test]
fn low_v0_3_hardening_gallery_loses_copy_refusal_or_its_what_instead() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_hardening_errors.ynz"));
    assert_ne!(code, 0, "v0_3 hardening gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 10,
        "v0_3 hardening gallery must produce exactly 10 errors, one per refusal trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        ("channel", "a channel is the line two tasks talk over"),
        ("task handle", "a handle names one running task"),
        ("union", "cannot make a separate `Delivery or Pickup` value"),
        ("map entry", "the loop's view of one slot"),
        (
            "unchecked `errors` value",
            "it has not been checked for failure yet",
        ),
        ("`Nothing`", "there is no value here to copy"),
        (
            "`background` argument the spawner keeps reading",
            "this line still reads it after the task starts",
        ),
        (
            "`background` argument kept with the frame",
            "a `Range` cannot be handed to a background task",
        ),
        (
            "shadowed `.failed()`-checked binding (FRAGO 002 C3, parked 33)",
            "hasn't been checked with `.failed()` yet",
        ),
        (
            "checked-but-unlowered `errors` field (FRAGO 002 S1, parked 34)",
            "isn't available yet on an `errors` value",
        ),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_3 hardening gallery must refuse `.copy()` on a {label} with its own WHAT \
             text ({phrase:?}); got:\n{stderr}"
        );
    }

    for phrase in [
        "let replies: Channel<Int> = Channel<Int>()",
        "let second = background worker(orders)",
        "if (order is Delivery) { const backup = order.copy() }",
        "const savedKey = entry.key",
        "if (result.failed()) { return }",
        "Drop the `.copy()` and call the function on its own",
        "move every later read of `pings` above the `background` line",
        "for a `Range`, its start and end as two `Int` values",
        "Check `.failed()` on `count` first",
        "Use `.message` to read what went wrong",
    ] {
        assert!(
            stderr.contains(phrase),
            "a copy refusal lost its WHAT-INSTEAD ({phrase:?}); got:\n{stderr}"
        );
    }
}

#[test]
fn low_v0_3_m9_gallery_loses_union_store_or_map_key_refusal() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m9_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m9 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 14,
        "v0_3_m9 gallery must produce exactly 14 errors, one per trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        ("argument", "`plateSpecial` expects a `Special` here"),
        ("return", "this function must return a `Special`"),
        ("annotated `let`", "`again` is declared as `Special`"),
        ("shape field", "`Ticket.held` is declared as a `Special`"),
        ("what-instead", "Check which variant it holds first"),
        ("why", "is a box with a tag saying which variant is inside"),
        (
            "hidden field default of another type",
            "Hidden field `note` expects `String`, but its default is `Int`",
        ),
        (
            "non-shape variant left unhandled",
            "1 variant is not handled: Int",
        ),
        (
            "argument that conflicts with its type parameter",
            "`special` has type `Special`, but `sameKind` needs `Plain` for `second`",
        ),
        (
            "store that hands a value over (C5a)",
            "`moved` was stored in `box` and cannot be used here",
        ),
        (
            "shape map key (C6)",
            "A `Map` can't be keyed by `Plain` yet",
        ),
        (
            "wide number map key (C6)",
            "A `Map` cannot be keyed by `Number<50>`",
        ),
        (
            "sensitive String map key (C7)",
            "A `Map` cannot be keyed by `sensitive String`",
        ),
        (
            "union given to a generic task parameter (C6)",
            "Cannot give the union `Plain or Special` to `eat`'s generic parameter `held`",
        ),
        (
            "row of a list read again after the loop, sent (W1)",
            "`row` is one cell of `matrix`, which this loop is walking",
        ),
        (
            "assignment that frees the list a loop walks (C10)",
            "The `for` loop over `ticketBook.tickets` assigns `ticketBook`",
        ),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_3_m9 gallery must include the {label} diagnostic (`{phrase}`); got:\n{stderr}"
        );
    }
}

#[test]
fn low_v0_4_tier1_lint_gallery_loses_an_out_of_bounds_or_out_of_precision_error() {
    let (stderr, code) = compile_gallery(&gallery("v0_4_tier1_lint_errors.ynz"));
    assert_ne!(code, 0, "v0_4 tier 1 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 3,
        "v0_4 tier 1 gallery must produce exactly 3 errors, one per trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        (
            "read past the last item",
            "The index 3 is past the end of this list, which holds 3 items.",
        ),
        (
            "write past the last item",
            "The index 5 is past the end of this list, which holds 3 items.",
        ),
        (
            "precision above the cap",
            "`Number<5000>` asks for 5000 digits of precision",
        ),
        ("what-instead", "Use an index inside the list: `0` to `2`."),
        ("why", "Stopping N at 4096 keeps each value to about 1.7 KB"),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_4 tier 1 gallery must include the {label} diagnostic (`{phrase}`); got:\n{stderr}"
        );
    }
}

#[test]
fn low_v0_4_boolean_words_gallery_loses_a_symbol_refusal_or_the_not_parentheses_error() {
    let (stderr, code) = compile_gallery(&gallery("v0_4_boolean_words_errors.ynz"));
    assert_ne!(code, 0, "v0_4 boolean words gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 4,
        "v0_4 boolean words gallery must produce exactly 4 errors, one per trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        ("`&&` names `and`", "`&&` is not how Yinz writes \"and\"."),
        ("`||` names `or`", "`||` is not how Yinz writes \"or\"."),
        ("`!` names `not`", "`!` is not how Yinz writes \"not\"."),
        ("`not` needs parentheses", "`not` needs parentheses here."),
        ("what-instead", "Write `and`: `if (active and verified)`."),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_4 boolean words gallery must include the {label} diagnostic (`{phrase}`); got:\n{stderr}"
        );
    }
}

#[test]
fn low_v0_4_when_gallery_loses_an_if_arms_refusal_or_a_when_shape_error() {
    let (stderr, code) = compile_gallery(&gallery("v0_4_when_errors.ynz"));
    assert_ne!(code, 0, "v0_4 when gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 4,
        "v0_4 when gallery must produce exactly 4 errors, one per trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        ("`if` holding arms", "An `if` block cannot hold `=>` arms."),
        ("what-instead", "Write `when` instead of `if`"),
        ("`when` without parentheses", "Expected `(` after `when`."),
        ("`when` with no arms", "This `when` has no arms."),
        (
            "options `when` missing every case",
            "Non-exhaustive options `when`",
        ),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_4 when gallery must include the {label} diagnostic (`{phrase}`); got:\n{stderr}"
        );
    }
}

#[test]
fn low_v0_3_m10_gallery_loses_a_dynamic_contract_refusal() {
    let (stderr, code) = compile_gallery(&gallery("v0_3_m10_dynamic_errors.ynz"));
    assert_ne!(code, 0, "v0_3_m10 gallery must exit non-zero");

    let error_count = count_errors(&stderr);
    assert_eq!(
        error_count, 14,
        "v0_3_m10 gallery must produce exactly 14 errors, one per trigger; got \
         {error_count}.\nstderr:\n{stderr}"
    );

    for (label, phrase) in [
        (
            "dynamic value in a shape field",
            "A `dynamic Speaker` can't be stored in a field of a shape yet",
        ),
        (
            "contract that writes `Self` after the receiver",
            "`dynamic Ranked` can't be used, because `beats` takes `other: Self`",
        ),
        (
            "Self refusal names the generic to write instead",
            "function findMax<T follows Ranked>(share items: Array<T>) -> Maybe<T>",
        ),
        (
            "contract with a `give self` receiver",
            "`dynamic Closer` can't be used yet, because `close` is written with `give self`",
        ),
        (
            "dynamic value handed back from a function",
            "A `dynamic Speaker` can't be handed back from a function yet",
        ),
        (
            "dynamic value inside a `Maybe`",
            "A `dynamic Speaker` can't be stored inside a `Maybe` yet",
        ),
        (
            "dynamic value as a `Map` key or value",
            "A `dynamic Speaker` can't be used as a `Map` key or value yet",
        ),
        (
            "dynamic value as one choice of a union",
            "A `dynamic Speaker` can't be used as one choice of a union",
        ),
        (
            "dynamic value sent through a channel",
            "A `dynamic Speaker` can't be sent through a channel yet",
        ),
        (
            "`give` parameter of a dynamic type",
            "`item` can't be written as `give item: dynamic Speaker` yet",
        ),
        (
            "dynamic value stored under another name",
            "A `dynamic Speaker` value can't be stored under another name or in a list yet",
        ),
        (
            "shape that does not follow the contract",
            "`Rock` can't be stored in `heard` as a `dynamic Speaker`, because it doesn't follow `Speaker`",
        ),
        (
            "array item read by position",
            "Reading an item by its position on an `Array<dynamic Speaker>` isn't available yet",
        ),
        (
            "array function other than add, count and a loop",
            "`first` on an `Array<dynamic Speaker>` isn't available yet",
        ),
        (
            "call through a dynamic value in a function that can pause",
            "`speak` is called through a `dynamic Speaker` inside a function that can pause",
        ),
    ] {
        assert!(
            stderr.contains(phrase),
            "v0_3_m10 gallery must include the {label} diagnostic (`{phrase}`); got:\n{stderr}"
        );
    }

    assert!(
        stderr.contains("ships in a later version"),
        "a dynamic refusal that is a first-build cut must say when it ships; got:\n{stderr}"
    );
}
