#!/usr/bin/env bash
# Runs the generated-corpus fuzz test over a fixed seed window and fails when the run proved
# nothing: usage fuzz-lane.sh <programs> <seed-base>. The greps are the vacuity guard; a lane
# that generated nothing, compiled nothing, formed no group or dropped a widened axis must fail,
# not pass quietly. pipefail keeps cargo's status from being swallowed by tee.
set -euo pipefail

programs="${1:?usage: fuzz-lane.sh <programs> <seed-base>}"
seed_base="${2:?usage: fuzz-lane.sh <programs> <seed-base>}"

YNZ_FUZZ_PROGRAMS="${programs}" YNZ_FUZZ_SEED="${seed_base}" \
  cargo test -p ynz-driver --test cross_impl_consistency \
  generated_corpus_byte_identical_across_mode_matrix -- --nocapture 2>&1 | tee fuzz.log

fail_unless() {
  local pattern="$1" meaning="$2"
  grep -Eq "${pattern}" fuzz.log || {
    echo "::error::Fuzz lane proved nothing: ${meaning}. Fix the generator or the compiler it found, not this check: do not loosen the pattern or skip the step."
    exit 1
  }
}

fail_unless 'test result: ok\. [1-9][0-9]* passed' "the fuzz test did not pass"
fail_unless "fuzz corpus: seed base ${seed_base}, ${programs} generated \([1-9][0-9]* distinct" "fewer programs than ${programs} were generated, or none were distinct"
fail_unless '[1-9][0-9]* compiled and ran to exit 0' "no program compiled and ran"
fail_unless 'fuzz groups: .* [1-9][0-9]* of [0-9]+ programs formed a CPU or fused group' "no program formed a CPU or fused group"
fail_unless 'fuzz mix: .* [1-9][0-9]* failing-member, [1-9][0-9]* group-in-loop, [1-9][0-9]* long-running-member' "a widened axis generated no program"
