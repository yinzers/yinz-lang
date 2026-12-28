mod support;

use std::time::{Duration, Instant};

use support::typed_member_cases::{program_of, CASES};
use support::{build_source, run_built};

fn best_of(runs: usize, mut measure: impl FnMut() -> Duration) -> Duration {
    (0..runs)
        .map(|_| measure())
        .min()
        .expect("at least one run")
}

fn timed_run(built: &support::Built) -> Duration {
    let started = Instant::now();
    let run = run_built(built);
    let elapsed = started.elapsed();
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    elapsed
}

const SLOWEST_MEMBER_SHARE_LIMIT: f64 = 1.3;
const SMALLEST_MEMBER_TIME_THAT_MEASURES_WORK: Duration = Duration::from_millis(150);

#[test]
fn nightly_high_a_group_of_typed_members_takes_under_1_3_times_its_slowest_member() {
    for case in CASES {
        let group_program = program_of(case, case.calls.len(), case.timed_iterations);
        let slowest_alone_program = program_of(case, 1, case.timed_iterations);
        let group = build_source(&group_program, case.name, false);
        let alone = build_source(&slowest_alone_program, case.name, false);
        let alone_time = best_of(3, || timed_run(&alone));
        let group_time = best_of(3, || timed_run(&group));
        assert!(
            alone_time >= SMALLEST_MEMBER_TIME_THAT_MEASURES_WORK,
            "{}: the member ran {alone_time:?}, too short to measure a ratio",
            case.name
        );
        let ratio = group_time.as_secs_f64() / alone_time.as_secs_f64();
        eprintln!(
            "[timing] {}: alone {alone_time:?}, group {group_time:?}, ratio {ratio:.2}",
            case.name
        );
        assert!(
            ratio < SLOWEST_MEMBER_SHARE_LIMIT,
            "{}: the group took {group_time:?} against {alone_time:?} for its slowest member alone (ratio {ratio:.2})",
            case.name
        );
    }
}
