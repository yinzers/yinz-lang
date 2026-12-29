// The `--no-auto-parallel` gate on the false-sharing analysis (v0.3-M4 Phase 4).
//
// WHY: this flag has never gated a LAYOUT transform before — the plan requires proof,
// not assumption, that under the sequential-oracle posture the authoritative analysis
// yields NO cross-thread shapes (so codegen emits the genuinely unpadded layout and
// the decline lint stays silent). The flag is the tracked `BuildMode` input, so one
// database proves both halves: flip the input, re-ask the same query.
//
// The end-to-end half of the proof (byte-identical program output + padded-vs-unpadded
// IR in the two modes, through the real compiler binary) lives in
// crates/ynz-driver/tests/false_sharing_gating.rs.

use ynz_parser::{BuildModeFlags, CompilerDb, SourceFile};
use ynz_typeck::check_query;

const SRC: &str = "shape Tally { hits: Int\n outs: Int }\n\
     function record(give t: Tally) -> Nothing { wait sleep(1)\n print(t.hits.toString()) }\n\
     function entrypoint() -> Nothing { let t: Tally = { hits: 3, outs: 1 }\n background record(t) }";

// bug: `--no-auto-parallel` still pads a cross-thread shape or fires the padding lint (extra memory, output unchanged) | tier: Medium
#[test]
fn no_auto_parallel_empties_the_padded_set_and_silences_the_lint() {
    // Sanity half: without the flag the shape pads (same program as the positive
    // integration test — a regression here means the gate test would vacuously pass).
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "gate.ynz".to_string(), SRC.to_string());
    let on = (*check_query(&db, sf)).clone();
    assert!(
        on.typed_module.cross_thread_padded_shapes.contains("Tally"),
        "sanity: default mode must pad the crossing shape; got: {:?}",
        on.typed_module.cross_thread_padded_shapes
    );

    // Gated half: the SAME program in the SAME database under the flag yields the empty
    // padded set (the sequential lowering reads this set, so its layout is genuinely
    // unpadded) and fires no cross-thread lint (padding is deliberately off — nagging
    // would be a false positive against the user's own flag).
    db.set_build_mode(BuildModeFlags {
        no_auto_parallel: true,
        kernel: false,
        ..BuildModeFlags::default()
    });
    let off = (*check_query(&db, sf)).clone();

    assert!(
        off.typed_module.cross_thread_padded_shapes.is_empty(),
        "--no-auto-parallel must yield an EMPTY padded set; got: {:?}",
        off.typed_module.cross_thread_padded_shapes
    );
    let lint_fired = off.diagnostics.iter().any(|d| {
        matches!(&d.kind, Some(ynz_diagnostics::DiagnosticKind::LintRule { rule })
            if *rule == "cross-thread-fields-not-padded")
    });
    assert!(
        !lint_fired,
        "--no-auto-parallel must silence the cross-thread-fields-not-padded lint"
    );
}
