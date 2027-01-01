// v0.3-M8 Phase 4 (parked items 7/8): the `[[diagnostic_template]]` ↔ `DiagnosticKind`
// parity gate. The `Consumed` template was DEAD DATA for two milestones — its emit site
// hand-wrote a twin that drifted in all three slots and nothing noticed, because no test
// linked a template's `kind_name` to a variant, or a variant to an emit site that renders
// the template. This file is that link, in three tiers:
//
// 1. Every template `kind_name` is classified: either it names a `DiagnosticKind` variant
//    (`DiagnosticKind::TEMPLATE_KIND_NAMES`) or it is on the pinned list of templates that
//    have NO variant (the watch-daemon and concurrency-lint templates other crates render
//    by name). A new template that is neither fails here.
// 2. Every variant-backed template is either rendered FROM the registry at its emit site
//    (`registry_diag(... DiagnosticKind::X ...)` in `check.rs` — a source-level check, the
//    same discipline `suspension_source_single_definition.rs` uses) or is on the pinned
//    ratchet of PRE-EXISTING kinds whose emit sites still hand-write their text. The ratchet
//    can only shrink: moving a kind onto the registry means deleting it from the list.
// 3. The five kinds this phase owns are rendered end-to-end: a program that triggers each one
//    produces a diagnostic whose WHAT is the template's WHAT with its slots filled — never a
//    twin.

use std::collections::BTreeSet;

use ynz_diagnostics::{DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::check_query;

/// Templates that deliberately have no `DiagnosticKind` variant: rendered by name from
/// another crate (`ynz-watch` reads the `Watch*` entries; the concurrency lint/warning
/// templates are read by name in typeck). Pinned so a NEW template must be classified.
const TEMPLATES_WITHOUT_A_VARIANT: &[&str] = &[
    "WatchNoYinzToml",
    "WatchChildSpawnFailed",
    "WatchFsWatcherInitFailed",
    "WatchRssHardStop",
    "WatchMemoryPollingUnavailable",
    "LendAcrossThreadBoundary",
    "KernelModeRejectsBackground",
    "KernelModeRejectsWait",
    "BackgroundLargeStructCopy",
    "WaitInsideLoop",
    "LocalCrossesWait",
    "WaitOnNonMayBlockWarning",
    "WaitOnNonCallExpression",
    "UnawaitedSleepAsync",
    "WaitRequiredOnStateMachineCall",
    "StatementNestingTooDeep",
    "UnionWhereVariantExpectedNameIt",
    "UnionWhereVariantExpectedNoIsArm",
    "SpawnArgNotIndependentHandedOver",
    "SpawnArgNotIndependentPiece",
    "UnionVariantNotStorableNumberPrecision",
    "MapKeyNotStorableWideNumber",
    "MapKeyNotStorableSensitive",
    "WalkedCollectionRemovedFromInLoopMap",
    "UnionWrittenWithPipe",
    "OrInWhenArm",
    "StuckBackgroundTasksAtExit",
];

/// PRE-EXISTING variant-backed templates whose emit sites still hand-write their text
/// (the drift class parked item 7 named). Each is a template that is NOT the source of the
/// text the user sees. This list may only shrink: rendering one of these from the registry
/// (`registry_diag`) means removing it here, and the test then holds it to the registry.
const HAND_WRITTEN_RATCHET: &[&str] = &[
    "TypeMismatch",
    "MutationOfConst",
    "NotDefined",
    "MissingField",
    "HiddenAccess",
    "ImportNotFound",
    "Borrowed",
    "MissingReturn",
    "BannedKeyword",
    "BannedJargon",
];

fn check_rs_source() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/check.rs");
    std::fs::read_to_string(path).expect("crates/ynz-typeck/src/check.rs is readable")
}

// bug: a [[diagnostic_template]] names no DiagnosticKind variant and is on no pinned list (or sits on both), so a dead or unclassified template ships unnoticed | tier: Medium
#[test]
fn every_template_kind_name_is_classified() {
    let variants: BTreeSet<&str> = DiagnosticKind::TEMPLATE_KIND_NAMES
        .iter()
        .copied()
        .collect();
    let no_variant: BTreeSet<&str> = TEMPLATES_WITHOUT_A_VARIANT.iter().copied().collect();
    for t in ynz_registry::diagnostic_templates() {
        assert!(
            variants.contains(t.kind_name) || no_variant.contains(t.kind_name),
            "[[diagnostic_template]] kind_name = {:?} names no DiagnosticKind variant and is not \
             on TEMPLATES_WITHOUT_A_VARIANT — classify it (add the variant, or pin it here \
             with the crate that renders it by name)",
            t.kind_name
        );
        assert!(
            !(variants.contains(t.kind_name) && no_variant.contains(t.kind_name)),
            "{:?} is pinned as variant-less but a variant exists — drop it from the pin list",
            t.kind_name
        );
    }
    // The reverse: every variant-backed kind that HAS a template … has one.
    for kind in DiagnosticKind::TEMPLATE_KIND_NAMES {
        assert!(
            ynz_registry::diagnostic_template_lookup(kind).is_some() || *kind == "BannedJargon", // rendered from [[banned_jargon]] entries, not a template
            "DiagnosticKind::{kind} has no [[diagnostic_template]] entry"
        );
    }
}

/// The `DiagnosticKind::X` variants that appear INSIDE a `registry_diag(...)` call's argument
/// list in `check.rs` — the kinds whose text really is rendered from the registry. Each call
/// is located by its `registry_diag(` token and closed at its matching `)` (parentheses
/// balanced, string literals skipped), so a `.with_kind(DiagnosticKind::X)` on a hand-written
/// diagnostic elsewhere never counts as "rendered" (the token-presence check this replaced
/// was satisfied by exactly that, and needed a hardcoded exemption to stay green).
fn kinds_rendered_via_registry_diag(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let needle = "registry_diag(";
    let mut from = 0;
    while let Some(rel) = src[from..].find(needle) {
        let open = from + rel + needle.len() - 1;
        let args = call_argument_text(src, open);
        let mut rest = args.as_str();
        while let Some(i) = rest.find("DiagnosticKind::") {
            let after = &rest[i + "DiagnosticKind::".len()..];
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            out.insert(after[..end].to_string());
            rest = &after[end..];
        }
        from = open + args.len() + 1;
    }
    out
}

/// The text between the `(` at byte `open` and its matching `)`, skipping over string
/// literals (a `)` inside a slot value must not close the call early). Does NOT handle `//`
/// line comments or char literals (`'a'`) inside the argument list — v0.3-M8 Phase 4 fix
/// round 3, should-fix 7: rather than silently mis-scoping a `)` inside either (a comment's
/// `)` would close the call early; a char literal's `'` would fall through untouched, which
/// happens to be harmless for `'`, but the mis-scoping risk is the same class), this fails
/// loudly the moment it sees either, so a future `registry_diag(...)` call written with a
/// comment or char literal in its argument list is a compile-time-obvious test failure, not a
/// wrong parse nobody notices.
fn call_argument_text(src: &str, open: usize) -> String {
    debug_assert_eq!(&src[open..open + 1], "(");
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let chars: Vec<(usize, char)> = src[open..].char_indices().collect();
    let mut idx = 0;
    while idx < chars.len() {
        let (i, c) = chars[idx];
        if in_str {
            match c {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => in_str = false,
                _ => escaped = false,
            }
            idx += 1;
            continue;
        }
        match c {
            '"' => in_str = true,
            '\'' => panic!(
                "call_argument_text hit a `'` (char literal or lifetime) at byte {} in \
                 check.rs's registry_diag(...) argument list — this scanner does not handle \
                 char literals; extend it or rewrite the call site to avoid one",
                open + i
            ),
            '/' if chars.get(idx + 1).map(|(_, c)| *c) == Some('/') => panic!(
                "call_argument_text hit a `//` line comment at byte {} in check.rs's \
                 registry_diag(...) argument list — this scanner does not handle comments; \
                 extend it or rewrite the call site to avoid one",
                open + i
            ),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return src[open + 1..open + i].to_string();
                }
            }
            _ => {}
        }
        idx += 1;
    }
    panic!("unbalanced parentheses after byte {open} in check.rs");
}

// bug: a variant-backed template is rendered by no registry_diag call and is not on the shrinking ratchet, so its emit site hand-writes text that drifts from the registry | tier: Medium
#[test]
fn variant_backed_templates_are_rendered_from_the_registry_or_on_the_shrinking_ratchet() {
    let src = check_rs_source();
    let rendered_kinds = kinds_rendered_via_registry_diag(&src);
    assert!(
        !rendered_kinds.is_empty(),
        "no `registry_diag(... DiagnosticKind::X ...)` call found in check.rs — the parser drifted"
    );
    let ratchet: BTreeSet<&str> = HAND_WRITTEN_RATCHET.iter().copied().collect();
    for kind in DiagnosticKind::TEMPLATE_KIND_NAMES {
        if *kind == "BannedJargon" {
            continue;
        }
        let rendered = rendered_kinds.contains(*kind);
        let on_ratchet = ratchet.contains(kind);
        assert!(
            rendered || on_ratchet,
            "DiagnosticKind::{kind} has a registry template but check.rs neither renders it \
             through `registry_diag(... DiagnosticKind::{kind} ...)` nor lists it on \
             HAND_WRITTEN_RATCHET — a dead template (parked item 7's class)"
        );
        // A kind that is rendered must be off the ratchet (the ratchet only shrinks).
        assert!(
            !(rendered && on_ratchet),
            "DiagnosticKind::{kind} is rendered from the registry — remove it from \
             HAND_WRITTEN_RATCHET"
        );
    }
    // Every kind the parser found is a real variant with a template (the parser is not
    // picking up stray text).
    for kind in &rendered_kinds {
        assert!(
            DiagnosticKind::TEMPLATE_KIND_NAMES.contains(&kind.as_str()),
            "registry_diag renders DiagnosticKind::{kind}, which is not a template-backed variant"
        );
    }
}

fn errors_for(source: &str) -> Vec<ynz_diagnostics::Diagnostic> {
    let db = CompilerDb::default();
    let sf = SourceFile::new(&db, "parity.ynz".to_string(), source.to_string());
    check_query(&db, sf)
        .diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .cloned()
        .collect()
}

fn fill(template: &str, slots: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in slots {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

fn assert_rendered(kind: DiagnosticKind, source: &str, slots: &[(&str, &str)]) {
    assert_template_rendered(kind.kind_name(), kind, source, slots);
}

/// `assert_rendered` for a variant-less sibling template (`template_name`) whose diagnostic
/// carries `kind`.
fn assert_template_rendered(
    template_name: &str,
    kind: DiagnosticKind,
    source: &str,
    slots: &[(&str, &str)],
) {
    let template = ynz_registry::diagnostic_template_lookup(template_name)
        .unwrap_or_else(|| panic!("no template for {template_name}"));
    let expected_what = fill(template.what_template, slots);
    let expected_instead = fill(template.what_instead_template, slots);
    let expected_why = fill(template.why_template, slots);
    let errors = errors_for(source);
    let hit = errors
        .iter()
        .find(|d| d.what == expected_what)
        .unwrap_or_else(|| {
            panic!(
                "{}: no diagnostic rendered the registry WHAT {expected_what:?}; got {:#?}",
                kind.kind_name(),
                errors.iter().map(|d| &d.what).collect::<Vec<_>>()
            )
        });
    let kind_name = kind.kind_name();
    assert_eq!(
        hit.what_instead, expected_instead,
        "{kind_name}: WHAT-INSTEAD drifted"
    );
    assert_eq!(hit.why, expected_why, "{kind_name}: WHY drifted");
    assert_eq!(
        hit.kind,
        Some(kind),
        "{kind_name}: the diagnostic must carry its kind"
    );
}

// bug: typeck renders Consumed from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::Consumed,
        "function eat(give rows: Array<Int>) -> Nothing { print(rows.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let rows: Array<Int> = [1, 2, 3]\n\
           eat(rows)\n\
           print(rows.count())\n\
         }",
        &[("name", "rows"), ("given", "rows"), ("via", "")],
    );
}

// bug: typeck renders Consumed from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_through_an_alias_class_names_what_was_given_in_the_via_slot() {
    assert_rendered(
        DiagnosticKind::Consumed,
        // A class-mate is a piece view of the given value (a whole-value alias cannot exist any
        // more: `let other = rows` hands `rows` over, `ConsumedByStore`).
        "shape Bag { items: Array<Int> }\n\
         function eatBag(give bag: Bag) -> Nothing { print(bag.items.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let bag: Bag = { items: [1, 2, 3] }\n\
           let view: Array<Int> = bag.items\n\
           eatBag(bag)\n\
           print(view.count())\n\
         }",
        &[
            ("name", "view"),
            ("given", "bag"),
            (
                "via",
                " — it shares its value with `bag`, which is what was given away",
            ),
        ],
    );
}

// bug: typeck renders Consumed from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn an_alias_pair_consumed_by_the_same_call_is_reported_at_the_later_position() {
    // WHY: v0.3-M8 Phase 4 fix round 2 (Producer C1). Every call form infers all arguments
    // before any position consumes, so the consumed-read site never sees `other`; the ONE
    // place left is the transfer decision at position 1, with the pre-call snapshot telling
    // it the consume happened inside this call. RED before the fix: zero diagnostics.
    assert_rendered(
        DiagnosticKind::Consumed,
        "shape Bag { items: Array<Int> }\n\
         function eat2(give bag: Bag, give extra: Array<Int>) -> Nothing { print(bag.items.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let bag: Bag = { items: [1, 2, 3] }\n\
           let view: Array<Int> = bag.items\n\
           eat2(bag, view)\n\
         }",
        &[
            ("name", "view"),
            ("given", "bag"),
            (
                "via",
                " — it shares its value with `bag`, which is what was given away",
            ),
        ],
    );
}

// bug: typeck renders Consumed from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_share_position_reading_what_a_give_position_consumed_is_reported() {
    // The mixed form: a `share` position reading what a `give` position of the same call
    // consumed is the same read after free.
    assert_rendered(
        DiagnosticKind::Consumed,
        "shape Bag { items: Array<Int> }\n\
         function mix(give bag: Bag, share extra: Array<Int>) -> Nothing { print(bag.items.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let bag: Bag = { items: [1, 2, 3] }\n\
           let view: Array<Int> = bag.items\n\
           mix(bag, view)\n\
         }",
        &[
            ("name", "view"),
            ("given", "bag"),
            (
                "via",
                " — it shares its value with `bag`, which is what was given away",
            ),
        ],
    );
}

// bug: typeck renders Consumed from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn the_same_name_given_twice_in_one_call_has_an_empty_via_slot() {
    // The same name twice: `{via}` is empty — it IS the name that was given.
    assert_rendered(
        DiagnosticKind::Consumed,
        "function eat2(give a: Array<Int>, give b: Array<Int>) -> Nothing { print(a.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let rows: Array<Int> = [1, 2, 3]\n\
           eat2(rows, rows)\n\
         }",
        &[("name", "rows"), ("given", "rows"), ("via", "")],
    );
}

// bug: typeck reports one use-after-give twice (the read at inference and again at the transfer decision), so the user sees a duplicate diagnostic | tier: Low
#[test]
fn a_class_consumed_before_the_call_is_not_reported_twice() {
    // `resolve_ident` reports the read at inference; the transfer decision must stay quiet.
    let errors = errors_for(
        "function eat(give rows: Array<Int>) -> Nothing { print(rows.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let rows: Array<Int> = [1, 2, 3]\n\
           eat(rows)\n\
           eat(rows)\n\
         }",
    );
    let consumed: Vec<_> = errors
        .iter()
        .filter(|d| d.kind == Some(DiagnosticKind::Consumed))
        .collect();
    assert_eq!(
        consumed.len(),
        1,
        "exactly one use-after-give for the second `eat(rows)`; got {:#?}",
        errors.iter().map(|d| &d.what).collect::<Vec<_>>()
    );
}

// bug: typeck renders ConsumedBySend from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_send_is_rendered_from_the_registry_with_the_via_slot() {
    assert_rendered(
        DiagnosticKind::ConsumedBySend,
        // The class-mate is a piece view of the sent value (`first` reaches `rows`).
        "function entrypoint() -> Nothing {\n\
           let wire: Channel<Array<Array<Int>>> = Channel<Array<Array<Int>>>(2)\n\
           let rows: Array<Array<Int>> = [[1, 2, 3]]\n\
           let first = rows.first()\n\
           wire.send(rows)\n\
           print(first.exists().toString())\n\
         }",
        &[
            ("name", "first"),
            ("channel", "wire"),
            ("sent", "rows"),
            (
                "via",
                " — it shares its value with `rows`, which is what was sent",
            ),
        ],
    );
}

// bug: typeck renders ConsumedByStore from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_store_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::ConsumedByStore,
        "function entrypoint() -> Nothing {\n\
           let rows: Array<Int> = [1, 2, 3]\n\
           let table: Array<Array<Int>> = []\n\
           table.add(rows)\n\
           print(rows.count())\n\
         }",
        &[
            ("name", "rows"),
            ("place", "`table`"),
            ("stored", "rows"),
            ("copy_form", "table.add(rows.copy())"),
            ("via", ""),
        ],
    );
}

// bug: typeck renders ConsumedByStore from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_store_through_a_class_mate_names_what_was_stored_in_the_via_slot() {
    assert_rendered(
        DiagnosticKind::ConsumedByStore,
        "shape Bag { items: Array<Int> }\n\
         function entrypoint() -> Nothing {\n\
           let bag: Bag = { items: [1, 2, 3] }\n\
           let view: Array<Int> = bag.items\n\
           let kept: Bag = bag\n\
           print(view.count())\n\
           print(kept.items.count())\n\
         }",
        &[
            ("name", "view"),
            ("place", "`kept`"),
            ("stored", "bag"),
            ("copy_form", "let kept = bag.copy()"),
            (
                "via",
                " — it shares its value with `bag`, which is what was stored",
            ),
        ],
    );
}

// bug: typeck renders ParamNeedsGive from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn param_needs_give_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::ParamNeedsGive,
        "function producer(lend wire: Channel<Array<Int>>, rows: Array<Int>) -> Nothing {\n\
           wire.send(rows)\n\
         }\n\
         function entrypoint() -> Nothing { }",
        &[
            ("name", "rows"),
            ("fn", "producer"),
            ("type", "Array<Int>"),
            ("modifier", "has no ownership word"),
            ("act", "sent into `wire`"),
            ("copy_form", "wire.send(rows.copy())"),
        ],
    );
}

// bug: typeck renders TransferNeedsCopy from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn transfer_needs_copy_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::TransferNeedsCopy,
        "shape Bucket { rows: Array<Int> }\n\
         function eat(give rows: Array<Int>) -> Nothing { print(rows.count()) }\n\
         function entrypoint() -> Nothing {\n\
           let bucket: Bucket = { rows: [1, 2, 3] }\n\
           eat(bucket.rows)\n\
         }",
        &[
            ("expr", "bucket.rows"),
            ("act", "given to `eat`"),
            ("type", "Array<Int>"),
            ("reason", "a field of `bucket`"),
            ("fix", "bucket.rows.copy()"),
        ],
    );
}

#[test]
fn returned_piece_needs_copy_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::ReturnedPieceNeedsCopy,
        "function fromConst() -> Array<Int> {\n\
           const rows: Array<Array<Int>> = [[1, 2, 3]]\n\
           return rows.get(0)\n\
         }\n\
         function entrypoint() -> Nothing { print(fromConst().count()) }",
        &[
            ("expr", "rows.get(0)"),
            ("fn", "fromConst"),
            ("type", "Array<Int>"),
            (
                "reason",
                "an item inside `rows`, which `fromConst` frees when it returns",
            ),
            ("fix", "rows.get(0).copy()"),
        ],
    );
}

// bug: typeck renders HandleChannelArgNeedsBinding from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn handle_channel_arg_needs_binding_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::HandleChannelArgNeedsBinding,
        "function makeWire() -> Channel<Int> {\n\
           let w: Channel<Int> = Channel<Int>(4)\n\
           return w\n\
         }\n\
         function doubler(lend commands: Channel<Int>) -> Int errors {\n\
           let c = commands.receive()\n\
           let v = c.or(0)\n\
           return v + v\n\
         }\n\
         function entrypoint() -> Nothing {\n\
           let h = background doubler(makeWire())\n\
           h.send(21)\n\
         }",
        &[("callee", "doubler"), ("expr", "makeWire()")],
    );
}

// bug: typeck renders MessageBeforeFailedCheck from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn message_before_failed_check_is_rendered_from_the_registry() {
    // WHY: v0.3-M8 Phase 4 fix round 3, Producer A — `.message` read on an errors-capable
    // value that was never checked with `.failed()` used to type as `String` unconditionally
    // (REF-errors.md:171-175 requires the check first). Not gated at typeck, this reached
    // codegen's `select` on a possibly-null error pointer and SIGABRT'd at runtime on any
    // not-yet-failed value.
    assert_rendered(
        DiagnosticKind::MessageBeforeFailedCheck,
        "function entrypoint() -> Nothing {\n\
           let wire: Channel<Int> = Channel<Int>(2)\n\
           let ok = wire.send(9)\n\
           print(ok.message)\n\
         }",
        &[("name", "ok"), ("field", "message")],
    );
}

// The `.message` read of an error value that was never checked with `.failed()` is refused, and the
// refusal is rendered from the registry, so the slots are asserted with it. One named test per receiver.
macro_rules! message_refused_cases {
    ($($case:ident: $program:expr, $name:literal;)+) => {
        $(
            // bug: typeck admits a `.message` read of an error value that was never checked (a shadowing rebinding inside the guard, a receiver never bound to a name), so an empty or null error message is read at run time | tier: High
            #[test]
            fn $case() {
                assert_rendered(
                    DiagnosticKind::MessageBeforeFailedCheck,
                    $program,
                    &[("name", $name), ("field", "message")],
                );
            }
        )+
    };
}

// A `.message` read of an error value that WAS checked with `.failed()` is admitted: no
// `MessageBeforeFailedCheck`. A different harness from the refusals (`errors_for`, not
// `assert_rendered`), so a table of its own.
macro_rules! message_admitted_cases {
    ($($case:ident: $program:expr, $context:literal, $bug:literal;)+) => {
        $(
            // bug: typeck refuses a `.message` read of an error value checked with `.failed()`, so a correct program is rejected | tier: High
            #[doc = $bug]
            #[test]
            fn $case() {
                let errors = errors_for($program);
                assert!(
                    !errors
                        .iter()
                        .any(|d| d.kind == Some(DiagnosticKind::MessageBeforeFailedCheck)),
                    "{}; got:\n{:#?}",
                    $context,
                    errors.iter().map(|d| &d.what).collect::<Vec<_>>()
                );
            }
        )+
    };
}

message_refused_cases! {
    // WHY: v0.3 concurrency hardening Phase 3 (FRAGO 002 cluster C3, closes parked 33). RED
    // before the fix: `errors_failed_true_branch`/`errors_consumed`/`errors_success_narrowed`
    // keyed on the bare name "x", so a shadowing inner `let x = ...` INSIDE the guarded block
    // inherited the outer `x`'s checked status and this compiled clean, printing `""` at
    // runtime instead of refusing at compile time. GREEN after the fix: the sets are keyed by
    // `ScopeEntry::alias_class` (binding identity), so the inner `x` - a fresh alias class -
    // is never a member and is correctly refused.
    message_before_failed_check_fires_on_a_shadowed_rebinding_inside_the_guard:
        "function mayFail(n: Int) -> String errors { return `v${n}` }\n\
         function entrypoint() -> Nothing {\n\
           let x = mayFail(1)\n\
           if (x.failed()) {\n\
             let x = mayFail(3)\n\
             print(x.message)\n\
           }\n\
         }", "x";
    // A `.message` read on a receiver that was never bound to a name can never have been
    // legally checked (`extract_failed_binding` only recognizes bare-ident receivers) -
    // always refused, with a source-shaped `{name}` rendered from the expression itself.
    message_before_failed_check_refuses_a_non_ident_receiver:
        "function freshResult() -> String errors { return `hello` }\n\
         function entrypoint() -> Nothing {\n\
           print(freshResult().message)\n\
         }", "freshResult()";
}

message_admitted_cases! {
    // The one shape REF-errors.md documents as legal: `.message` read INSIDE the true
    // branch of `if (name.failed())`. Must compile with NO MessageBeforeFailedCheck.
    message_is_admitted_inside_its_own_failed_check:
        "function entrypoint() -> Nothing {\n\
           let wire: Channel<Int> = Channel<Int>(2)\n\
           wire.close()\n\
           let late = wire.send(9)\n\
           if (late.failed()) {\n\
             print(late.message)\n\
           }\n\
         }",
        "a `.message` read inside `if (late.failed()) { ... }` must be admitted",
        "typeck refuses a `.message` read inside the true branch of its own `.failed()` check";
    // The plan's own note: `for ((k, v) in m)` desugars its destructure names to synthetic
    // `Stmt::Let`s, which go through the same binding-event path (a fresh `alias_class` per
    // binding event) as a source-level `let`. `v` here shadows the outer checked `v`; the inner
    // `v` is an `Int`, which refuses `.message` for an ordinary reason (`Int` has no fields), a
    // DIFFERENT diagnostic than `MessageBeforeFailedCheck`. That difference proves the inner
    // `v`'s alias class was never a member of `errors_failed_true_branch`.
    a_for_destructure_binding_shadows_by_identity_not_just_by_type_mismatch:
        "function mayFail(n: Int) -> String errors { return `v${n}` }\n\
         function entrypoint() -> Nothing {\n\
           let v = mayFail(1)\n\
           let m: Map<String, Int> = { a: 1 }\n\
           if (v.failed()) {\n\
             for ((k, v) in m) {\n\
               print(v.toString())\n\
             }\n\
             print(v.message)\n\
           }\n\
         }",
        "the OUTER `v`, checked with `.failed()` and read AFTER the for-destructure loop's scope pops, must still be admitted: the loop's own scope push/pop must not disturb `errors_failed_true_branch`'s bookkeeping for a name it shadowed and released",
        "a for-destructure binding that shadows a `.failed()`-checked name disturbs the checked set, so the outer binding's `.message` read after the loop is refused";
    // The fix must not overcorrect: after the shadowing inner block exits and its alias class
    // goes out of scope, the OUTER `x` (the one actually checked) must still be admitted.
    // Guards against a fix that empties the checked set on any shadow rather than scoping it.
    message_is_still_admitted_for_the_outer_binding_after_a_shadow_pops:
        "function mayFail(n: Int) -> String errors { return `v${n}` }\n\
         function entrypoint() -> Nothing {\n\
           let x = mayFail(1)\n\
           if (x.failed()) {\n\
             { let x = mayFail(3); print(x.toString()) }\n\
             print(x.message)\n\
           }\n\
         }",
        "the outer `x`, still in scope and still checked after the inner shadow's block exits, must be admitted",
        "typeck forgets the outer binding's checked status once an inner shadow's block exits, so a correct `.message` read is refused";
}

// bug: typeck renders EcFieldNotYetAvailable from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn ec_field_not_yet_available_is_rendered_from_the_registry() {
    // WHY: v0.3 concurrency hardening Phase 3 (FRAGO 002 singleton S1, closes parked 34). RED
    // before the fix: `.trace` inside a CORRECT `.failed()` guard compiled clean (typeck typed
    // it as `Array<Frame>` unconditionally) and reached codegen's `Type::ErrorsCapable` field
    // arm, which has no lowering for anything but `.message` — an internal-error string
    // ("This is a compiler bug") reached a user who wrote a correct program. GREEN after the
    // fix: refused at compile time, with real teaching text, before codegen ever sees it.
    assert_rendered(
        DiagnosticKind::EcFieldNotYetAvailable,
        "function loadConfig() -> String errors { return `hello` }\n\
         function entrypoint() -> Nothing {\n\
           let late = loadConfig()\n\
           if (late.failed()) {\n\
             print(late.trace.count().toString())\n\
           }\n\
         }",
        &[("field", "trace")],
    );
}

// bug: typeck renders EcFieldNotYetAvailable from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn ec_field_not_yet_available_fires_for_suggestions() {
    // WHY: same producer as `.trace` above — all three refused fields share ONE table
    // (`ynz_typeck::errors_fields::ec_field_lowering`). One example each closes the class
    // rather than leaving `.suggestions`/`.source` unverified.
    assert_rendered(
        DiagnosticKind::EcFieldNotYetAvailable,
        "function loadConfig() -> String errors { return `hello` }\n\
         function entrypoint() -> Nothing {\n\
           let late = loadConfig()\n\
           if (late.failed()) {\n\
             print(late.suggestions.count().toString())\n\
           }\n\
         }",
        &[("field", "suggestions")],
    );
}

// bug: typeck renders EcFieldNotYetAvailable from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn ec_field_not_yet_available_fires_for_source() {
    assert_rendered(
        DiagnosticKind::EcFieldNotYetAvailable,
        "function loadConfig() -> String errors { return `hello` }\n\
         function entrypoint() -> Nothing {\n\
           let late = loadConfig()\n\
           if (late.failed()) {\n\
             print(late.source.file)\n\
           }\n\
         }",
        &[("field", "source")],
    );
}

// bug: typeck renders MessageBeforeFailedCheck from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn ec_field_not_yet_available_does_not_shadow_the_failed_check_gate() {
    // WHY: ordering matters — an UNCHECKED read of `.trace` must still get
    // `MessageBeforeFailedCheck` (teach the `.failed()` rule first), not
    // `EcFieldNotYetAvailable`. `check_errors_field_is_lowered` only runs after
    // `check_errors_field_needs_failed_check` admits the read.
    assert_rendered(
        DiagnosticKind::MessageBeforeFailedCheck,
        "function loadConfig() -> String errors { return `hello` }\n\
         function entrypoint() -> Nothing {\n\
           let late = loadConfig()\n\
           print(late.trace.count().toString())\n\
         }",
        &[("name", "late"), ("field", "trace")],
    );
}

// bug: typeck renders UnionWhereVariantExpected from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn union_where_variant_expected_is_rendered_from_the_registry() {
    // WHY: v0.3-M9 C1b — a union reaching a variant slot used to compile and crash; its refusal
    // text must come from the registry template, not a hand-written twin.
    assert_rendered(
        DiagnosticKind::UnionWhereVariantExpected,
        "shape Tiny { flag: Boolean }\n\
         shape Big { label: String }\n\
         shape Thing = Tiny or Big\n\
         function showBig(share b: Big) -> String { return b.label }\n\
         function entrypoint() -> Nothing {\n\
           let big: Big = { label: `hello` }\n\
           let thing: Thing = big\n\
           print(showBig(thing))\n\
         }",
        &[
            ("value", "thing"),
            ("union", "Tiny or Big"),
            ("variant", "Big"),
            ("needs", "`showBig` expects a `Big` here"),
        ],
    );
}

// Golden Rule 3: the WHAT-INSTEAD of `UnionWhereVariantExpected` may only name code that
// compiles today. The base template names `when (value) { is Variant => … }`; that is wrong for a
// value that is not a name, a variant that is not a shape, and a union with no shape variant
// (it is the variant's own pointer, not a tag box). Each recovery has its own registry template,
// and each suggestion below is compiled to prove it.

fn assert_compiles(source: &str) {
    let errors = errors_for(source);
    assert!(
        errors.is_empty(),
        "the suggested code must compile, got {:#?}",
        errors.iter().map(|d| &d.what).collect::<Vec<_>>()
    );
}

/// Every recovery of `UnionWhereVariantExpected` is rendered from its own registry template:
/// a variant-less sibling carries the diagnostic's kind, and the WHAT is the base template's.
fn assert_recovery_rendered(template_name: &str, source: &str, slots: &[(&str, &str)]) {
    let base = ynz_registry::diagnostic_template_lookup("UnionWhereVariantExpected")
        .expect("the base template exists");
    let template = ynz_registry::diagnostic_template_lookup(template_name)
        .unwrap_or_else(|| panic!("no template for {template_name}"));
    assert_eq!(
        template.what_template, base.what_template,
        "{template_name}: the WHAT must be the base template's"
    );
    let expected_what = fill(template.what_template, slots);
    let errors = errors_for(source);
    let hit = errors
        .iter()
        .find(|d| d.what == expected_what)
        .unwrap_or_else(|| {
            panic!(
                "{template_name}: no diagnostic rendered the WHAT {expected_what:?}; got {:#?}",
                errors.iter().map(|d| &d.what).collect::<Vec<_>>()
            )
        });
    assert_eq!(
        hit.what_instead,
        fill(template.what_instead_template, slots),
        "{template_name}: WHAT-INSTEAD drifted"
    );
    assert_eq!(
        hit.why,
        fill(template.why_template, slots),
        "{template_name}: WHY drifted"
    );
    assert_eq!(hit.kind, Some(DiagnosticKind::UnionWhereVariantExpected));
}

// bug: the WHAT-INSTEAD of UnionWhereVariantExpected names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn union_where_variant_expected_base_suggestion_compiles() {
    // The `is` arm on the name, with the other variant handled, is what the base text suggests.
    assert_compiles(
        "shape Tiny { flag: Boolean }\n\
         shape Big { label: String }\n\
         shape Thing = Tiny or Big\n\
         function showBig(share b: Big) -> String { return b.label }\n\
         function entrypoint() -> Nothing {\n\
           let big: Big = { label: `hello` }\n\
           let thing: Thing = big\n\
           when (thing) {\n\
             is Big => { print(showBig(thing)) }\n\
             else => { print(`tiny`) }\n\
           }\n\
         }",
    );
}

// bug: typeck renders UnionWhereVariantExpectedNameIt from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn union_where_variant_expected_for_a_field_read_asks_for_a_name_first() {
    // `holder.inner` is an expression: an `is` arm checks a named binding only.
    assert_recovery_rendered(
        "UnionWhereVariantExpectedNameIt",
        "shape Tiny { flag: Boolean }\n\
         shape Big { label: String }\n\
         shape Thing = Tiny or Big\n\
         shape Holder { inner: Tiny or Big }\n\
         function showBig(share b: Big) -> String { return b.label }\n\
         function entrypoint() -> Nothing {\n\
           let big: Big = { label: `hello` }\n\
           let thing: Thing = big\n\
           let holder: Holder = { inner: thing }\n\
           print(showBig(holder.inner))\n\
         }",
        &[
            ("value", "holder.inner"),
            ("union", "Tiny or Big"),
            ("variant", "Big"),
            ("needs", "`showBig` expects a `Big` here"),
        ],
    );
}

// bug: the WHAT-INSTEAD of None names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn union_where_variant_expected_for_a_field_read_suggestion_compiles() {
    // The suggested code: name it, check the name, use it in the arm.
    assert_compiles(
        "shape Tiny { flag: Boolean }\n\
         shape Big { label: String }\n\
         shape Thing = Tiny or Big\n\
         shape Holder { inner: Tiny or Big }\n\
         function showBig(share b: Big) -> String { return b.label }\n\
         function entrypoint() -> Nothing {\n\
           let big: Big = { label: `hello` }\n\
           let thing: Thing = big\n\
           let holder: Holder = { inner: thing }\n\
           let checked = holder.inner\n\
           when (checked) {\n\
             is Big => { print(showBig(checked)) }\n\
             else => { print(`tiny`) }\n\
           }\n\
         }",
    );
}

const MAP_UNION_SOURCE: &str =
    "function takesTable(share table: Map<String, String>) -> String { return `ok` }\n\
     function entrypoint() -> Nothing {\n\
       let table: Map<String, String> = { `a`: `b` }\n\
       let maybeTable: Map<String, String> or Nothing = table\n\
       print(takesTable(maybeTable))\n\
     }";

// bug: typeck renders UnionWhereVariantExpectedNoIsArm from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn union_where_variant_expected_for_a_union_with_no_shape_variant_suggests_no_is_arm() {
    // `Map<String, String> | Nothing` is the map's own pointer: no `is` arm can name `Map<..>`
    // (it does not even parse), and there is no tag box for the WHY to describe.
    assert_recovery_rendered(
        "UnionWhereVariantExpectedNoIsArm",
        MAP_UNION_SOURCE,
        &[
            ("value", "maybeTable"),
            ("union", "Map<String, String> or Nothing"),
            ("variant", "Map<String, String>"),
            ("needs", "`takesTable` expects a `Map<String, String>` here"),
            ("others", "`Nothing`"),
        ],
    );
}

// bug: typeck suggests an `is` arm or describes a tag box for a raw-pointer union that has neither, so the user is taught code that does not parse | tier: Low
#[test]
fn a_raw_pointer_union_suggestion_names_no_is_arm_and_no_tag_box() {
    let diagnostic = errors_for(MAP_UNION_SOURCE).remove(0);
    assert!(
        !diagnostic.what_instead.contains("if (maybeTable)") && !diagnostic.why.contains("a box"),
        "a raw-pointer union has no `is` arm to suggest and no tag box to describe: {diagnostic:?}"
    );
}

// bug: the WHAT-INSTEAD of UnionWhereVariantExpectedNoIsArm names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_raw_pointer_union_suggestion_compiles() {
    // The suggested code: let the receiving slot take the union.
    assert_compiles(
        "function describeTable(share table: Map<String, String> or Nothing) -> String { return `ok` }\n\
         function entrypoint() -> Nothing {\n\
           let table: Map<String, String> = { `a`: `b` }\n\
           let maybeTable: Map<String, String> or Nothing = table\n\
           print(describeTable(maybeTable))\n\
         }",
    );
}

const INT_UNION_SOURCE: &str = "function takesInt(share number: Int) -> Int { return number }\n\
     function entrypoint() -> Nothing {\n\
       let v: Int or String = 5\n\
       print(takesInt(v).toString())\n\
     }";

// bug: typeck renders UnionWhereVariantExpectedNoIsArm from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn union_where_variant_expected_for_a_non_shape_variant_suggests_no_is_arm() {
    // `is Int =>` does not lower (#418): the suggestion must not name it.
    assert_recovery_rendered(
        "UnionWhereVariantExpectedNoIsArm",
        INT_UNION_SOURCE,
        &[
            ("value", "v"),
            ("union", "Int or String"),
            ("variant", "Int"),
            ("needs", "`takesInt` expects a `Int` here"),
            ("others", "`String`"),
        ],
    );
}

// bug: typeck suggests `is Int` or handling an `Int` variant in a receiving slot, so the user is taught code that does not lower | tier: Low
#[test]
fn a_non_shape_variant_suggestion_names_no_is_arm() {
    let diagnostic = errors_for(INT_UNION_SOURCE).remove(0);
    assert!(
        !diagnostic.what_instead.contains("is Int")
            && !diagnostic.what_instead.contains("handle each variant"),
        "no `is Int` arm exists to suggest, and a receiving slot cannot handle an `Int` variant: {diagnostic:?}"
    );
}

// bug: the caret label of UnionWhereVariantExpected tells the reader to `is`-check a value that no `is` arm can hand over | tier: Low
#[test]
fn the_caret_label_of_a_non_shape_variant_names_no_is_check() {
    // The caret label comes from the kind alone and is shown for every recovery, so it must not
    // tell the reader to `is`-check a value that no `is` arm can hand over (it printed
    // "check it with `is` first" under this very diagnostic).
    let diagnostic = errors_for(INT_UNION_SOURCE).remove(0);
    let caret_label = diagnostic
        .kind
        .as_ref()
        .expect("the diagnostic carries its kind")
        .tag();
    assert!(
        !caret_label.contains("`is`"),
        "the caret label names an `is` check no arm can offer here: {caret_label:?}"
    );
}

// bug: the WHAT-INSTEAD of UnionWhereVariantExpectedNoIsArm names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_non_shape_variant_suggestion_compiles() {
    assert_compiles(
        "function takesEither(share either: Int or String) -> String { return `ok` }\n\
         function entrypoint() -> Nothing {\n\
           let v: Int or String = 5\n\
           print(takesEither(v))\n\
         }",
    );
}

// v0.3-M9 C1e (#421): a plain value that no union box can hold is refused in typeck with a
// registry teaching diagnostic, never at codegen's "This is a compiler bug" refusal. Each test
// renders its template from the registry and compiles the code its WHAT-INSTEAD names (Golden
// Rule 3).

// bug: typeck renders UnionVariantNotStorable from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_variant_the_union_box_cannot_hold_is_refused_with_its_registry_text() {
    // WHY: `Circle | Number` passed typeck and died in codegen as "a compiler bug".
    let preamble = "shape Circle { radius: Int }\n\
                    function describe(share value: Circle or Number) -> String { return `ok` }\n";
    assert_rendered(
        DiagnosticKind::UnionVariantNotStorable,
        &format!(
            "{preamble}function entrypoint() -> Nothing {{\n\
               let small: Number = 5.0\n\
               print(describe(small))\n\
             }}"
        ),
        &[
            ("value", "small"),
            ("union", "Circle or Number"),
            ("variant", "Number"),
        ],
    );
}

// bug: the WHAT-INSTEAD of UnionVariantNotStorable names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_variant_the_union_box_cannot_hold_suggestion_compiles() {
    // The suggested code: the number in a shape, the shape as the variant.
    assert_compiles(
        "shape Circle { radius: Int }\n\
         shape Boxed { value: Number }\n\
         function describe(share value: Circle or Boxed) -> String { return `ok` }\n\
         function entrypoint() -> Nothing {\n\
           let small: Number = 5.0\n\
           let boxed: Boxed = { value: small }\n\
           print(describe(boxed))\n\
         }",
    );
}

// bug: typeck renders UnionVariantNotStorableNumberPrecision from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_shorter_number_in_a_wider_number_variant_is_refused_with_its_registry_text() {
    // WHY: typeck assigns `Number<10>` to `Number<40>`, and the union box stored the narrow
    // value's slot address as the wide value's pointer.
    assert_template_rendered(
        "UnionVariantNotStorableNumberPrecision",
        DiagnosticKind::UnionVariantNotStorable,
        "shape Circle { radius: Int }\n\
         function describe(share value: Circle or Number<40>) -> String { return `ok` }\n\
         function entrypoint() -> Nothing {\n\
           let small: Number<10> = 5.0\n\
           print(describe(small))\n\
         }",
        &[
            ("value", "small"),
            ("value_ty", "Number<10>"),
            ("union", "Circle or Number<40>"),
            ("variant", "Number<40>"),
        ],
    );
}

// bug: the WHAT-INSTEAD of UnionVariantNotStorable names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_shorter_number_in_a_wider_number_variant_suggestion_compiles() {
    assert_compiles(
        "shape Circle { radius: Int }\n\
         function describe(share value: Circle or Number<40>) -> String { return `ok` }\n\
         function entrypoint() -> Nothing {\n\
           let amount: Number<40> = 5.0\n\
           print(describe(amount))\n\
         }",
    );
}

fn suspending_union_let_program(bind: &str) -> String {
    format!(
        "shape Circle {{ name: String }}\n\
             shape Mixed = Circle or Int\n\
             function count() -> Int {{ wait sleep(1)\n return 4 }}\n\
             function entrypoint() -> Nothing {{\n\
               {bind}\n\
             }}"
    )
}

// bug: typeck renders SuspendingResultIntoUnionLet from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_suspending_result_into_a_union_let_is_refused_with_its_registry_text() {
    // WHY: `let m: Mixed = wait count()` bound the raw int as the union's pointer and the first
    // `is` check read its tag through address 0x4.
    assert_rendered(
        DiagnosticKind::SuspendingResultIntoUnionLet,
        &suspending_union_let_program("let m: Mixed = wait count()"),
        &[
            ("name", "m"),
            ("call", "wait count()"),
            ("union", "Circle or Int"),
        ],
    );
}

// bug: the WHAT-INSTEAD of SuspendingResultIntoUnionLet names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_suspending_result_into_a_union_let_suggestion_compiles() {
    assert_compiles(&suspending_union_let_program(
        "let got = wait count()\n let m: Circle or Int = got",
    ));
}

fn suspending_union_return_program(returned: &str) -> String {
    format!(
        "shape Circle {{ name: String }}\n\
             shape Mixed = Circle or Int\n\
             function count() -> Int {{ wait sleep(1)\n return 4 }}\n\
             function pick() -> Mixed {{ wait sleep(1)\n {returned} }}\n\
             function entrypoint() -> Nothing {{\n\
               let m = pick()\n\
             }}"
    )
}

// bug: typeck renders SuspendingResultIntoUnionReturn from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_suspending_result_returned_as_a_union_waiting_is_refused_with_its_registry_text() {
    // WHY: `return wait count()` from a union-returning pausing function stored the raw int in the
    // return slot; the compiler then panicked instead of teaching the recovery.
    assert_rendered(
        DiagnosticKind::SuspendingResultIntoUnionReturn,
        &suspending_union_return_program("return wait count()"),
        &[("call", "wait count()"), ("union", "Circle or Int")],
    );
}

// bug: typeck renders SuspendingResultIntoUnionReturn from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn a_suspending_result_returned_as_a_union_without_waiting_is_refused_with_its_registry_text() {
    assert_rendered(
        DiagnosticKind::SuspendingResultIntoUnionReturn,
        &suspending_union_return_program("return count()"),
        &[("call", "count()"), ("union", "Circle or Int")],
    );
}

// bug: the WHAT-INSTEAD of SuspendingResultIntoUnionReturn names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_suspending_result_returned_as_a_union_suggestion_compiles_without_waiting() {
    assert_compiles(&suspending_union_return_program(
        "let got = count()\n return got",
    ));
}

// bug: the WHAT-INSTEAD of SuspendingResultIntoUnionReturn names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn a_suspending_result_returned_as_a_union_suggestion_compiles_with_waiting() {
    assert_compiles(&suspending_union_return_program(
        "let got = wait count()\n return got",
    ));
}

const SAME_TWO_SHAPES: &str = "shape Tiny { flag: Boolean }\n\
     shape Big { label: String }\n\
     function same<T>(share first: T, share second: T) -> T { return second }\n";

// bug: typeck renders ArgumentConflictsWithTypeParameter from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn argument_conflicts_with_type_parameter_is_rendered_from_the_registry() {
    // WHY: v0.3-M9 C1g — `same(big, tiny)` compiled and read a `Tiny` as a `Big`; the refusal's
    // text must come from the registry template (`cause`/`alternative` are the two slots that
    // depend on what bound the type parameter).
    assert_rendered(
        DiagnosticKind::ArgumentConflictsWithTypeParameter,
        &format!(
            "{SAME_TWO_SHAPES}function entrypoint() -> Nothing {{\n\
               let big: Big = {{ label: `hello` }}\n\
               let tiny: Tiny = {{ flag: true }}\n\
               print(same(big, tiny).label)\n\
             }}"
        ),
        &[
            ("value", "tiny"),
            ("actual", "Tiny"),
            ("callee", "same"),
            ("param", "second"),
            ("typeParam", "T"),
            ("bound", "Big"),
            (
                "cause",
                "`second` and `first` share the type parameter `T`, and the argument `big` for \
                 `first` already made it `Big`",
            ),
            (
                "alternative",
                "Or give `first` a `Tiny` too, so `first` and `second` have the same type",
            ),
        ],
    );
}

// bug: the WHAT-INSTEAD of ArgumentConflictsWithTypeParameter names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn argument_conflicts_with_type_parameter_suggestions_compile() {
    // WHY: Golden Rule 3 — each alternative the WHAT-INSTEAD names must compile today:
    // `first` given a `Tiny` too, and the explicit type argument changed to `Tiny`.
    assert_compiles(&format!(
        "{SAME_TWO_SHAPES}function entrypoint() -> Nothing {{\n\
           let tiny: Tiny = {{ flag: true }}\n\
           let other: Tiny = {{ flag: false }}\n\
           print(same(tiny, other).flag.toString())\n\
           print(same<Tiny>(tiny, other).flag.toString())\n\
         }}"
    ));
}

/// The WHAT-INSTEAD of a store into a struct literal is a literal the reader can type:
/// every field is named, the stored part is `.copy()`, no `…` placeholder.
// bug: typeck renders ConsumedByStore from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_store_into_a_struct_literal_names_a_literal_that_compiles() {
    assert_rendered(
        DiagnosticKind::ConsumedByStore,
        "shape Pair { first: Array<Int>, second: Array<Int> }\n\
         function entrypoint() -> Nothing {\n\
           let numbers: Array<Int> = [1]\n\
           let moreNumbers: Array<Int> = [2]\n\
           let pair: Pair = { first: numbers, second: moreNumbers }\n\
           print(numbers.count())\n\
           print(pair.first.count())\n\
         }",
        &[
            ("name", "numbers"),
            (
                "place",
                "the literal `{ first: numbers, second: moreNumbers }`",
            ),
            ("stored", "numbers"),
            (
                "copy_form",
                "{ first: numbers.copy(), second: moreNumbers }",
            ),
            ("via", ""),
        ],
    );
}

/// The same for a map literal: keys and values both written out.
// bug: typeck renders ConsumedByStore from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_store_into_a_map_literal_names_a_literal_that_compiles() {
    assert_rendered(
        DiagnosticKind::ConsumedByStore,
        "function entrypoint() -> Nothing {\n\
           let rows: Array<Int> = [1]\n\
           let table: Map<String, Array<Int>> = { `first`: rows }\n\
           print(rows.count())\n\
           print(table.count())\n\
         }",
        &[
            ("name", "rows"),
            ("place", "the literal `{ `first`: rows }`"),
            ("stored", "rows"),
            ("copy_form", "{ `first`: rows.copy() }"),
            ("via", ""),
        ],
    );
}

/// A literal part that is an operator expression is written out, not replaced by a
/// placeholder: the WHAT-INSTEAD names `{ first: numbers.copy(), count: (factor + 1) * 2 }`, which
/// a reader can type, not `{ first: numbers.copy(), count: this value }`.
// bug: typeck renders ConsumedByStore from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn consumed_by_store_literal_with_an_operator_part_names_a_literal_that_compiles() {
    assert_rendered(
        DiagnosticKind::ConsumedByStore,
        "shape Tally { first: Array<Int>, count: Int }\n\
         function entrypoint() -> Nothing {\n\
           let numbers: Array<Int> = [1]\n\
           let factor: Int = 3\n\
           let tally: Tally = { first: numbers, count: (factor + 1) * 2 }\n\
           print(numbers.count())\n\
           print(tally.count)\n\
         }",
        &[
            ("name", "numbers"),
            (
                "place",
                "the literal `{ first: numbers, count: (factor + 1) * 2 }`",
            ),
            ("stored", "numbers"),
            (
                "copy_form",
                "{ first: numbers.copy(), count: (factor + 1) * 2 }",
            ),
            ("via", ""),
        ],
    );
}

// WHY: v0.3-M9 C6 follow-up — a shape key, a key of any other type and a `Number` of more than 34
// digits each get their own true reason, from one registry home. A `Number` key of 34 digits is a
// map key and gets no diagnostic. A `sensitive string` key is refused for its own reason (Product
// Manager ruling A, C7 review r1).

// bug: typeck renders MapKeyNotStorable for a shape key from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn map_key_not_storable_is_rendered_from_the_registry_for_a_shape_key() {
    assert_rendered(
        DiagnosticKind::MapKeyNotStorable,
        "shape Point { x: Int }\n\
         function entrypoint() -> Nothing {\n\
           let spots: Map<Point, Int> = {}\n\
           print(spots.count())\n\
         }",
        &[
            ("key", "Point"),
            (
                "key_is",
                "is a shape, which holds several fields rather than one value",
            ),
            (
                "recovery",
                "Key the map by one of its fields (an `Int` id or a `String` name) and keep the \
                 `Point` as the map's value: `Map<String, Point>`.",
            ),
        ],
    );
}

// bug: typeck renders MapKeyNotStorable for a non-scalar key from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn map_key_not_storable_is_rendered_from_the_registry_for_an_array_key() {
    assert_rendered(
        DiagnosticKind::MapKeyNotStorable,
        "function entrypoint() -> Nothing {\n\
           let rows: Map<Array<Int>, Int> = {}\n\
           print(rows.count())\n\
         }",
        &[
            ("key", "Array<Int>"),
            ("key_is", "is not a single value of 8 or 16 bytes"),
            (
                "recovery",
                "Key the map by a `String` or an `Int` that stands for the `Array<Int>`, such as \
                 an id or a name.",
            ),
        ],
    );
}

// bug: typeck renders MapKeyNotStorableWideNumber from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn map_key_not_storable_is_rendered_from_the_registry_for_a_wide_number_key() {
    assert_template_rendered(
        "MapKeyNotStorableWideNumber",
        DiagnosticKind::MapKeyNotStorable,
        "function entrypoint() -> Nothing {\n\
           let prices: Map<Number<50>, Int> = {}\n\
           print(prices.count())\n\
         }",
        &[("key", "Number<50>"), ("digits", "50")],
    );
}

// bug: typeck renders MapKeyNotStorableSensitive from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn map_key_not_storable_is_rendered_from_the_registry_for_a_sensitive_key() {
    assert_template_rendered(
        "MapKeyNotStorableSensitive",
        DiagnosticKind::MapKeyNotStorable,
        "function entrypoint() -> Nothing {\n\
           let secrets: Map<sensitive String, Int> = {}\n\
           print(secrets.count())\n\
         }",
        &[("key", "sensitive String")],
    );
}

/// The program the sensitive-key refusal's way out names, and the other keys a map holds: a map
/// whose key (or value) type is `map_type`.
fn accepted_map_program(map_type: &str) -> String {
    format!(
        "shape Point {{ x: Int }}\n\
         function entrypoint() -> Nothing {{\n\
           let table: {map_type} = {{}}\n\
           print(table.count())\n\
         }}"
    )
}

// bug: typeck refuses a map keyed by a 34-digit `Number`, which is a legal key, so a correct program is rejected | tier: Low
#[test]
fn a_map_keyed_by_a_34_digit_number_compiles() {
    assert_compiles(&accepted_map_program("Map<Number<34>, Int>"));
}

// bug: typeck refuses a map holding `sensitive String` values, the way out the sensitive-key refusal names, so the suggested fix does not compile | tier: Low
#[test]
fn a_map_of_sensitive_string_values_compiles() {
    assert_compiles(&accepted_map_program("Map<String, sensitive String>"));
}

// bug: typeck refuses a map holding shape values, the way out the shape-key refusal names, so the suggested fix does not compile | tier: Low
#[test]
fn a_map_of_shape_values_compiles() {
    assert_compiles(&accepted_map_program("Map<String, Point>"));
}

fn background_union_program(callee: &str, argument: &str) -> String {
    format!(
        "shape Circle {{ radius: Float }}\n\
             shape Tag {{ name: String }}\n\
             shape Holder {{ choice: Circle or Tag }}\n\
             {callee}\n\
             function entrypoint() -> Nothing {{\n\
               let tag: Tag = {{ name: `boxed` }}\n\
               let choice: Circle or Tag = tag\n\
               let other: Tag = {{ name: `kept` }}\n\
               let holder: Holder = {{ choice: other }}\n\
               background eat({argument})\n\
             }}"
    )
}

// bug: typeck renders BackgroundUnionToGenericParameter from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn background_union_to_generic_parameter_is_rendered_from_the_registry() {
    // WHY: v0.3-M9 C6 — the refusal's text comes from the registry, and both ways out it names
    // (declare the union type, or pass a shape that holds the union) compile.
    let generic = "function eat<T>(held: T) -> Nothing { print(`ate`) }";
    assert_rendered(
        DiagnosticKind::BackgroundUnionToGenericParameter,
        &background_union_program(generic, "choice"),
        &[
            ("union", "Circle or Tag"),
            ("callee", "eat"),
            ("parameter", "held"),
        ],
    );
}

// bug: the WHAT-INSTEAD of BackgroundUnionToGenericParameter names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn background_union_suggestion_declaring_the_union_type_compiles() {
    assert_compiles(&background_union_program(
        "function eat(held: Circle or Tag) -> Nothing { print(`ate`) }",
        "choice",
    ));
}

// bug: the WHAT-INSTEAD of BackgroundUnionToGenericParameter names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn background_union_suggestion_passing_a_shape_that_holds_the_union_compiles() {
    let generic = "function eat<T>(held: T) -> Nothing { print(`ate`) }";
    assert_compiles(&background_union_program(generic, "holder"));
}

// ── v0.3-M9 C1h (#433): `Fixed<T, N>` in signatures ─────────────────────────────────────────
//
// Each refusal is rendered from its registry template (the slots are the ones the emit site
// fills), and the code its WHAT-INSTEAD names compiles (Golden Rule 3).

// bug: typeck renders FixedLengthNotUsable from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_not_usable_is_rendered_from_the_registry() {
    // WHY: `Fixed<Int, N>` names a length the compiler cannot read; the refusal's text must come
    // from the registry, and both ways out (a whole number, no length) must compile.
    assert_rendered(
        DiagnosticKind::FixedLengthNotUsable,
        "function total(share xs: Fixed<Int, N>) -> Int { return 1 }\n\
         function entrypoint() -> Nothing { print(1) }",
        &[
            ("written", "Fixed<Int, N>"),
            ("problem", "`N` is not a whole number"),
            (
                "alternative",
                "Write a whole number, such as `Fixed<Int, 4>`, or leave the length out: \
                 `Fixed<Int>`. To keep values of different types together, declare a shape with \
                 a named field for each",
            ),
            ("limit", "4294967295"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedLengthNotUsable names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_length_not_usable_suggestion_compiles() {
    assert_compiles(
        "function total(share xs: Fixed<Int, 4>) -> Int { return xs.count() }\n\
         function again(share xs: Fixed<Int>) -> Int { return xs.count() }\n\
         function entrypoint() -> Nothing {\n\
           let xs: Fixed<Int> = [1, 2, 3, 4]\n\
           print(total(xs))\n\
           print(again(xs))\n\
         }",
    );
}

// bug: typeck renders FixedLengthNotAllowedHere from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_not_allowed_here_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedLengthNotAllowedHere,
        "function entrypoint() -> Nothing {\n\
           let xs: Fixed<Int, 3> = [1, 2, 3]\n\
           print(xs.count())\n\
         }",
        &[
            ("written", "Fixed<Int, 3>"),
            ("place", "on a local variable"),
            (
                "alternative",
                "Leave the length out: `Fixed<Int>`. The list you assign gives it its length",
            ),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedLengthNotAllowedHere names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_length_not_allowed_here_suggestion_compiles() {
    assert_compiles(
        "function entrypoint() -> Nothing {\n\
           let xs: Fixed<Int> = [1, 2, 3]\n\
           print(xs.count())\n\
         }",
    );
}

// bug: typeck renders FixedLengthMismatch from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_mismatch_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedLengthMismatch,
        "function total(share xs: Fixed<Int, 4>) -> Int { return xs.count() }\n\
         function entrypoint() -> Nothing {\n\
           let xs: Fixed<Int> = [1, 2, 3]\n\
           print(total(xs))\n\
         }",
        &[
            (
                "what_is",
                "`xs` holds 3 items, but `total` takes exactly 4 items for `xs`",
            ),
            (
                "alternative",
                "Pass a list of 4 items, or change `xs` to `Fixed<Int>` so `total` takes a list \
                 of any length",
            ),
            ("element", "Int"),
            ("expected", "4"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedLengthMismatch names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_length_mismatch_suggestion_compiles() {
    assert_compiles(
        "function total(share xs: Fixed<Int>) -> Int { return xs.count() }\n\
         function entrypoint() -> Nothing {\n\
           let xs: Fixed<Int> = [1, 2, 3]\n\
           print(total(xs))\n\
         }",
    );
}

// bug: typeck renders FixedLengthMissingInExport from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_missing_in_export_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedLengthMissingInExport,
        "export function make() -> Fixed<Int> {\n\
           let xs: Fixed<Int> = [1, 2, 3, 4]\n\
           return xs\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
        &[
            ("function", "make"),
            ("part", "return type"),
            ("written", "Fixed<Int>"),
            ("suggested", "Fixed<Int, 4>"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedLengthMissingInExport names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_length_missing_in_export_suggestion_compiles() {
    assert_compiles(
        "export function make() -> Fixed<Int, 4> {\n\
           let xs: Fixed<Int> = [1, 2, 3, 4]\n\
           return xs\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
    );
}

// bug: typeck renders FixedReturnLengthsDiffer from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_return_lengths_differ_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedReturnLengthsDiffer,
        "function pick(share flag: Boolean) -> Fixed<Int> {\n\
           let two: Fixed<Int> = [1, 2]\n\
           let one: Fixed<Int> = [1]\n\
           if (flag) {\n\
             return two\n\
           }\n\
           return one\n\
         }\n\
         function entrypoint() -> Nothing { print(pick(true).count()) }",
        &[
            ("function", "pick"),
            ("lengths", "2 items and 1 item"),
            ("first", "2 items"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedReturnLengthsDiffer names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_return_lengths_differ_suggestion_compiles() {
    assert_compiles(
        "function pick(share flag: Boolean) -> Fixed<Int> {\n\
           let two: Fixed<Int> = [1, 2]\n\
           let other: Fixed<Int> = [3, 4]\n\
           if (flag) {\n\
             return two\n\
           }\n\
           return other\n\
         }\n\
         function entrypoint() -> Nothing { print(pick(true).count()) }",
    );
}

// bug: typeck renders FixedReturnLengthUnknown from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_return_length_unknown_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedReturnLengthUnknown,
        "function frozen() -> Fixed<Int> {\n\
           return other()\n\
         }\n\
         function other() -> Fixed<Int> {\n\
           return frozen()\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
        &[
            ("function", "frozen"),
            (
                "reason",
                "a `return` gives a list whose length is not known, for example one that comes \
                 from a shape field or from a function whose own length cannot be worked out",
            ),
            ("element", "Int"),
        ],
    );
}

// bug: typeck renders FixedFieldLengthMissing from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_field_length_missing_is_rendered_from_the_registry() {
    // WHY: a shape keeps a `Fixed` list inside itself, so a field written `Fixed<Int>` has no size;
    // the refusal's text must come from the registry, and both ways out (write the length, or hold
    // the items in an `Array`) must compile.
    assert_rendered(
        DiagnosticKind::FixedFieldLengthMissing,
        "shape Bag {\n\
           items: Fixed<Int>\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
        &[
            ("shape", "Bag"),
            ("field", "items"),
            ("written", "Fixed<Int>"),
            ("element", "Int"),
            ("suggested", "Fixed<Int, 4>"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedFieldLengthMissing names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_field_length_missing_suggestion_writing_the_length_compiles() {
    assert_compiles(
        "shape Bag {\n\
           items: Fixed<Int, 4>\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
    );
}

// bug: the WHAT-INSTEAD of FixedFieldLengthMissing names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_field_length_missing_suggestion_holding_an_array_compiles() {
    assert_compiles(
        "shape Bag {\n\
           items: Array<Int>\n\
         }\n\
         function entrypoint() -> Nothing { print(1) }",
    );
}

// bug: typeck renders FixedLengthMissingInTaskFunction from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_missing_in_a_waiting_function_is_rendered_from_the_registry() {
    // WHY: a function that waits, or may run as a task of its own, is built once, so an unsized
    // `Fixed` parameter has no length for it (before: an internal compiler error). Both reasons
    // render from the registry, and the suggestion (write the length) compiles.
    assert_rendered(
        DiagnosticKind::FixedLengthMissingInTaskFunction,
        "function slowTotal(share xs: Fixed<Int>) -> Int {\n\
           wait sleep(1)\n\
           return xs.count()\n\
         }\n\
         function entrypoint() -> Nothing {\n\
           let total = wait slowTotal([1, 2, 3])\n\
           print(total)\n\
         }",
        &[
            ("function", "slowTotal"),
            ("parameter", "xs"),
            ("written", "Fixed<Int>"),
            ("suggested", "Fixed<Int, 4>"),
            ("reason", "pauses at a `wait`"),
        ],
    );
}

// bug: typeck renders FixedLengthMissingInTaskFunction from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn fixed_length_missing_in_a_task_candidate_function_is_rendered_from_the_registry() {
    assert_rendered(
        DiagnosticKind::FixedLengthMissingInTaskFunction,
        "function heavy(share seed: Int) -> Int {\n\
           let sum: Int = 0\n\
           for (i in range(0, 3000000)) {\n\
             sum = sum + (i * seed) % 7\n\
           }\n\
           return sum\n\
         }\n\
         function host(share xs: Fixed<Int>) -> Int {\n\
           let first = heavy(1)\n\
           let second = heavy(2)\n\
           return first + second + xs.count()\n\
         }\n\
         function entrypoint() -> Nothing {\n\
           let three: Fixed<Int> = [1, 2, 3]\n\
           print(host(three))\n\
         }",
        &[
            ("function", "host"),
            ("parameter", "xs"),
            ("written", "Fixed<Int>"),
            ("suggested", "Fixed<Int, 4>"),
            ("reason", "may be run as a task of its own"),
        ],
    );
}

// bug: the WHAT-INSTEAD of FixedLengthMissingInTaskFunction names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn fixed_length_missing_in_task_function_suggestion_compiles() {
    assert_compiles(
        "function slowTotal(share xs: Fixed<Int, 3>) -> Int {\n\
           wait sleep(1)\n\
           return xs.count()\n\
         }\n\
         function entrypoint() -> Nothing {\n\
           let total = wait slowTotal([1, 2, 3])\n\
           print(total)\n\
         }",
    );
}

// ── v0.3-M9 C1n (#387): a type parameter bound to a union, not first in the return union ───────

fn generic_union_bound_program(return_type: &str) -> String {
    format!(
        "shape Big {{ label: String }}\n\
             shape Tiny {{ count: Int }}\n\
             function carry<T>(give item: T) -> {return_type} {{ return item }}\n\
             function entrypoint() -> Nothing {{\n\
               let big: Big = {{ label: `hello` }}\n\
               let choice: Big or Tiny = big\n\
               let got = carry(choice)\n\
               print(`done`)\n\
             }}"
    )
}

// bug: typeck renders GenericUnionBoundOutOfOrder from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn generic_union_bound_out_of_order_is_rendered_for_a_nothing_first_return() {
    // WHY: the refusal's text must come from the registry (Golden Rule 3), and the return type
    // it suggests (the type parameter first) must compile.
    assert_rendered(
        DiagnosticKind::GenericUnionBoundOutOfOrder,
        &generic_union_bound_program("Nothing or T"),
        &[
            ("callee", "carry"),
            ("typeParam", "T"),
            ("bound", "Big or Tiny"),
            ("declared", "Nothing or T"),
            ("instance", "Nothing or Big or Tiny"),
            ("before", "Nothing"),
            ("reordered", "T or Nothing"),
            ("first", "Big"),
        ],
    );
}

// bug: typeck renders GenericUnionBoundOutOfOrder from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn generic_union_bound_out_of_order_is_rendered_for_a_variant_first_return() {
    assert_rendered(
        DiagnosticKind::GenericUnionBoundOutOfOrder,
        &generic_union_bound_program("Tiny or T"),
        &[
            ("callee", "carry"),
            ("typeParam", "T"),
            ("bound", "Big or Tiny"),
            ("declared", "Tiny or T"),
            ("instance", "Tiny or Big"),
            ("before", "Tiny"),
            ("reordered", "T or Tiny"),
            ("first", "Big"),
        ],
    );
}

// bug: the WHAT-INSTEAD of GenericUnionBoundOutOfOrder names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn generic_union_bound_out_of_order_suggestion_with_nothing_second_compiles() {
    assert_compiles(&generic_union_bound_program("T or Nothing"));
}

// bug: the WHAT-INSTEAD of GenericUnionBoundOutOfOrder names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn generic_union_bound_out_of_order_suggestion_with_the_variant_second_compiles() {
    assert_compiles(&generic_union_bound_program("T or Tiny"));
}

// ── v0.3-M9 C10 (#387): a `for` loop whose body frees the list it is walking ────────────────
//
// The refusal's text comes from its registry template for both ways to free the list (an
// assignment in the body, a call to a function that assigns), and the copy its WHAT-INSTEAD
// suggests compiles (Golden Rule 3).

fn walked_list_assignment_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "shape Inner {{ rows: Array<Array<Int>> }}\n\
             shape Outer {{ inner: Inner }}\n\
             function entrypoint() -> Nothing {{\n\
               let outer: Outer = {{ inner: {{ rows: [[1], [2]] }} }}\n\
               let total = 0\n\
               {before_loop}\n\
               for ({loop_header}) {{\n\
                 let fresh: Inner = {{ rows: [[9]] }}\n\
                 outer.inner = fresh\n\
                 total = total + row[0]\n\
               }}\n\
               print(total)\n\
             }}"
    )
}

// bug: typeck renders WalkedListWrittenInLoop from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn walked_list_written_in_loop_is_rendered_from_the_registry_for_an_assignment() {
    // WHY: the text is rendered from the registry, and walking a `.copy()` of the list while the
    // body assigns the original compiles.
    assert_rendered(
        DiagnosticKind::WalkedListWrittenInLoop,
        &walked_list_assignment_program("row in outer.inner.rows", ""),
        &[
            ("loopVariable", "row"),
            ("walked", "outer.inner.rows"),
            ("walkedKind", "list"),
            ("write", "assigns `outer.inner`"),
            ("released", "outer.inner"),
            ("copyName", "rowsCopy"),
        ],
    );
}

// bug: the WHAT-INSTEAD of WalkedListWrittenInLoop names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn walked_list_written_in_loop_is_rendered_from_the_registry_for_an_assignment_suggestion_compiles()
{
    assert_compiles(&walked_list_assignment_program(
        "row in rowsCopy",
        "let rowsCopy = outer.inner.rows.copy()",
    ));
}

fn walked_list_call_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "shape Holder {{ rows: Array<Array<Int>> }}\n\
             function reset(lend holder: Holder) -> Nothing {{ holder.rows = [[9]] }}\n\
             function entrypoint() -> Nothing {{\n\
               let holder: Holder = {{ rows: [[1], [2]] }}\n\
               let total = 0\n\
               {before_loop}\n\
               for ({loop_header}) {{\n\
                 reset(holder)\n\
                 total = total + row[0]\n\
               }}\n\
               print(total)\n\
             }}"
    )
}

// bug: typeck renders WalkedListWrittenInLoop from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn walked_list_written_in_loop_is_rendered_from_the_registry_for_a_call() {
    // WHY: the call form names the call and the place the callee assigns, in the caller's terms.
    assert_rendered(
        DiagnosticKind::WalkedListWrittenInLoop,
        &walked_list_call_program("row in holder.rows", ""),
        &[
            ("loopVariable", "row"),
            ("walked", "holder.rows"),
            ("walkedKind", "list"),
            (
                "write",
                "calls `reset(holder)`, which assigns `holder.rows`",
            ),
            ("released", "holder.rows"),
            ("copyName", "rowsCopy"),
        ],
    );
}

// bug: the WHAT-INSTEAD of WalkedListWrittenInLoop names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn walked_list_written_in_loop_is_rendered_from_the_registry_for_a_call_suggestion_compiles() {
    assert_compiles(&walked_list_call_program(
        "row in rowsCopy",
        "let rowsCopy = holder.rows.copy()",
    ));
}

fn walked_map_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "shape Holder {{ table: Map<String, Int> }}\n\
             function entrypoint() -> Nothing {{\n\
               let holder: Holder = {{ table: {{}} }}\n\
               {before_loop}\n\
               for ({loop_header}) {{\n\
                 let fresh: Holder = {{ table: {{}} }}\n\
                 holder = fresh\n\
                 print(entry.key)\n\
               }}\n\
             }}"
    )
}

// bug: typeck renders WalkedListWrittenInLoop from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn walked_list_written_in_loop_names_a_map_walk_a_map() {
    // WHY: the text names what the loop walks, so a map walk is told "map", not "list".
    assert_rendered(
        DiagnosticKind::WalkedListWrittenInLoop,
        &walked_map_program("entry in holder.table", ""),
        &[
            ("loopVariable", "entry"),
            ("walked", "holder.table"),
            ("walkedKind", "map"),
            ("write", "assigns `holder`"),
            ("released", "holder"),
            ("copyName", "tableCopy"),
        ],
    );
}

// bug: the WHAT-INSTEAD of WalkedListWrittenInLoop names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn walked_list_written_in_loop_names_a_map_walk_a_map_suggestion_compiles() {
    assert_compiles(&walked_map_program(
        "entry in tableCopy",
        "let tableCopy = holder.table.copy()",
    ));
}

fn walked_string_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "shape Holder {{ text: String }}\n\
             function entrypoint() -> Nothing {{\n\
               let holder: Holder = {{ text: `abc` }}\n\
               {before_loop}\n\
               for ({loop_header}) {{\n\
                 let fresh: Holder = {{ text: `xyz` }}\n\
                 holder = fresh\n\
                 print(letter)\n\
               }}\n\
             }}"
    )
}

// bug: typeck renders WalkedListWrittenInLoop from a hand-written twin, or with a slot that drifted, instead of its registry template, so the user reads text the registry does not hold | tier: Low
#[test]
fn walked_list_written_in_loop_names_a_string_walk_a_string() {
    // WHY: a loop over a string is a walk too (codegen holds the string for an exact write), so a
    // write that frees it is refused and told "string", not "list".
    assert_rendered(
        DiagnosticKind::WalkedListWrittenInLoop,
        &walked_string_program("letter in holder.text", ""),
        &[
            ("loopVariable", "letter"),
            ("walked", "holder.text"),
            ("walkedKind", "string"),
            ("write", "assigns `holder`"),
            ("released", "holder"),
            ("copyName", "textCopy"),
        ],
    );
}

// bug: the WHAT-INSTEAD of WalkedListWrittenInLoop names code that does not compile, so typeck teaches a fix it refuses | tier: Low
#[test]
fn walked_list_written_in_loop_names_a_string_walk_a_string_suggestion_compiles() {
    assert_compiles(&walked_string_program(
        "letter in textCopy",
        "let textCopy = holder.text.copy()",
    ));
}

fn walked_array_remove_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "function entrypoint() -> Nothing {{\n\
           let names: Array<String> = [`Alice`, `Bob`, `Carol`]\n\
           {before_loop}\n\
           for ({loop_header}) {{\n\
             names.remove(0)\n\
             print(name)\n\
           }}\n\
         }}"
    )
}

#[test]
fn low_array_remove_inside_a_loop_over_the_same_array_is_refused_with_the_registry_text_or_skips_items_silently(
) {
    assert_rendered(
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        &walked_array_remove_program("name in names", ""),
        &[
            ("loopVariable", "name"),
            ("walked", "names"),
            ("walkedKind", "list"),
            ("call", "names.remove(0)"),
            ("removedFrom", "names"),
            ("copyName", "namesCopy"),
        ],
    );
}

#[test]
fn low_array_remove_suggestion_walk_a_copy_does_not_compile_or_refuses_removing_from_another_place()
{
    assert_compiles(&walked_array_remove_program(
        "name in namesCopy",
        "let namesCopy = names.copy()",
    ));
}

fn walked_map_remove_program(loop_header: &str, before_loop: &str) -> String {
    format!(
        "shape Holder {{ table: Map<String, Int> }}\n\
         function entrypoint() -> Nothing {{\n\
           let holder: Holder = {{ table: {{ `p`: 1, `q`: 2 }} }}\n\
           {before_loop}\n\
           for ({loop_header}) {{\n\
             if (entry.value > 1) {{\n\
               holder.table.remove(entry.key)\n\
             }}\n\
           }}\n\
         }}"
    )
}

#[test]
fn low_map_remove_inside_a_loop_over_the_same_map_field_is_refused_with_the_registry_text_or_skips_entries_silently(
) {
    assert_template_rendered(
        "WalkedCollectionRemovedFromInLoopMap",
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        &walked_map_remove_program("entry in holder.table", ""),
        &[
            ("loopVariable", "entry"),
            ("walked", "holder.table"),
            ("walkedKind", "map"),
            ("call", "holder.table.remove(entry.key)"),
            ("removedFrom", "holder.table"),
            ("copyName", "tableCopy"),
        ],
    );
}

#[test]
fn low_map_removal_in_a_loop_never_says_items_move_up_one_place_which_is_false_for_a_map() {
    let errors = errors_for(&walked_map_remove_program("entry in holder.table", ""));
    let refusal = errors
        .iter()
        .find(|d| d.kind == Some(DiagnosticKind::WalkedCollectionRemovedFromInLoop))
        .expect("the removal inside the loop is refused");
    assert!(
        !refusal.why.contains("up one place") && !refusal.why.contains("items"),
        "the map refusal must not borrow the list wording: {}",
        refusal.why
    );
    assert!(
        refusal.why.contains("in the order they were added"),
        "the map refusal must say what happens to a map's entries: {}",
        refusal.why
    );
}

#[test]
fn low_map_remove_suggestion_walk_a_copy_does_not_compile_or_refuses_removing_from_another_place() {
    assert_compiles(&walked_map_remove_program(
        "entry in tableCopy",
        "let tableCopy = holder.table.copy()",
    ));
}

fn walked_removal_through_helper_program(
    helper: &str,
    call: &str,
    loop_header: &str,
    before_loop: &str,
) -> String {
    format!(
        "{helper}\n\
         function entrypoint() -> Nothing {{\n\
           let names: Array<String> = [`Alice`, `Bob`, `Carol`]\n\
           {before_loop}\n\
           for ({loop_header}) {{\n\
             {call}\n\
             print(name)\n\
           }}\n\
         }}"
    )
}

const REMOVING_HELPER: &str =
    "function dropFirst(lend names: Array<String>) -> Nothing { names.remove(0) }";
const REMOVING_GENERIC_HELPER: &str =
    "function dropFirst<T>(lend items: Array<T>) -> Nothing { items.remove(0) }";
const FORWARDING_HELPER: &str =
    "function dropFirst(lend names: Array<String>) -> Nothing { names.remove(0) }\n\
     function dropTwice(lend names: Array<String>) -> Nothing { dropFirst(names) }";

#[test]
fn high_helper_removing_from_the_walked_list_is_refused_with_the_registry_text_or_skips_items_silently(
) {
    assert_rendered(
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        &walked_removal_through_helper_program(
            REMOVING_HELPER,
            "dropFirst(names)",
            "name in names",
            "",
        ),
        &[
            ("loopVariable", "name"),
            ("walked", "names"),
            ("walkedKind", "list"),
            ("call", "dropFirst(names)"),
            ("removedFrom", "names"),
            ("copyName", "namesCopy"),
        ],
    );
}

#[test]
fn high_generic_helper_removing_from_the_walked_list_is_refused_or_skips_items_silently() {
    assert_rendered(
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        &walked_removal_through_helper_program(
            REMOVING_GENERIC_HELPER,
            "dropFirst<String>(names)",
            "name in names",
            "",
        ),
        &[
            ("loopVariable", "name"),
            ("walked", "names"),
            ("walkedKind", "list"),
            ("call", "dropFirst(names)"),
            ("removedFrom", "names"),
            ("copyName", "namesCopy"),
        ],
    );
}

#[test]
fn high_helper_calling_a_removing_helper_is_refused_or_skips_items_silently() {
    assert_rendered(
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        &walked_removal_through_helper_program(
            FORWARDING_HELPER,
            "dropTwice(names)",
            "name in names",
            "",
        ),
        &[
            ("loopVariable", "name"),
            ("walked", "names"),
            ("walkedKind", "list"),
            ("call", "dropTwice(names)"),
            ("removedFrom", "names"),
            ("copyName", "namesCopy"),
        ],
    );
}

#[test]
fn high_removal_suggestion_for_a_helper_does_not_compile_or_refuses_removing_from_another_place() {
    assert_compiles(&walked_removal_through_helper_program(
        REMOVING_GENERIC_HELPER,
        "dropFirst<String>(names)",
        "name in namesCopy",
        "let namesCopy = names.copy()",
    ));
}

#[test]
fn high_helper_adding_to_the_walked_list_is_refused_though_the_loop_walks_the_original_count() {
    let adding_helper =
        "function grow<T>(lend items: Array<T>, give extra: T) -> Nothing { items.add(extra) }";
    assert_compiles(&walked_removal_through_helper_program(
        adding_helper,
        "grow(names, name.copy())",
        "name in names",
        "",
    ));
}

#[test]
fn high_removal_from_a_list_that_holds_the_walked_list_is_refused_or_frees_the_walked_list() {
    let source = "function entrypoint() -> Nothing {\n\
           let grid: Array<Array<Int>> = [[1, 2], [3, 4]]\n\
           for (cell in grid[0]) {\n\
             grid.remove(0)\n\
             print(cell)\n\
           }\n\
         }";
    assert_rendered(
        DiagnosticKind::WalkedCollectionRemovedFromInLoop,
        source,
        &[
            ("loopVariable", "cell"),
            ("walked", "grid[0]"),
            ("walkedKind", "list"),
            ("call", "grid.remove(0)"),
            ("removedFrom", "grid"),
            ("copyName", "gridCopy"),
        ],
    );
}

#[test]
fn high_generic_helper_assigning_the_walked_list_is_refused_or_frees_the_list_being_read() {
    let source = "function reset<T>(lend items: Array<T>, give fresh: Array<T>) -> Nothing { items = fresh }\n\
         function entrypoint() -> Nothing {\n\
           let names: Array<String> = [`Alice`, `Bob`]\n\
           for (name in names) {\n\
             reset(names, [`Zed`])\n\
             print(name)\n\
           }\n\
         }";
    assert_rendered(
        DiagnosticKind::WalkedListWrittenInLoop,
        source,
        &[
            ("loopVariable", "name"),
            ("walked", "names"),
            ("walkedKind", "list"),
            (
                "write",
                "calls `reset(names, [`Zed`])`, which assigns `names`",
            ),
            ("released", "names"),
            ("copyName", "namesCopy"),
        ],
    );
}
