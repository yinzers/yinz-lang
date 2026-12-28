#!/usr/bin/env bash
# Runs every script/check-* the way CI does, inside a throwaway git repository: clean passes, a
# planted violation fails with the root-cause message, an exact ratchet also fails on an unpruned
# shrink and a growth-only one lets a shrink through. Also tests the `Tests` job gate.
# Called by script/test-ratchet.sh; run alone with: script/test-checks-end-to-end.sh
set -euo pipefail
repo_root="$(git rev-parse --show-toplevel)"
# shellcheck source=script/lib-test.sh
. "${repo_root}/script/lib-test.sh"

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT
output_file="${scratch}/output.txt"

new_fixture() {
  local fixture="${scratch}/fixture-$1"
  mkdir -p "${fixture}"
  git -C "${fixture}" init -q -b main
  cp -r "${repo_root}/script" "${fixture}/script"
  mkdir -p "${fixture}/.github/baselines"
  echo "${fixture}"
}

write_file() {
  local fixture="$1" path="$2" content="$3"
  mkdir -p "$(dirname "${fixture}/${path}")"
  printf '%s\n' "${content}" > "${fixture}/${path}"
  git -C "${fixture}" add -A
}

remove_file() {
  local fixture="$1" path="$2"
  rm -f "${fixture:?}/${path}"
  git -C "${fixture}" add -A
}

check_status() {
  local fixture="$1" check_name="$2"
  shift 2
  if (cd "${fixture}" && "script/check-${check_name}" "$@") > "${output_file}" 2>&1; then
    echo pass
  else
    echo fail
  fi
}

expect_fails_with_root_cause_message() {
  local case_name="$1" fixture="$2" check_name="$3" pattern="$4"
  expect_equal "${case_name}: fails" "fail" "$(check_status "${fixture}" "${check_name}")"
  expect_output_has "${case_name}: names the change" "${output_file}" "${pattern}"
  expect_output_has "${case_name}: tells the author not to loosen the check" "${output_file}" "loosen this check to get green"
}

exercise_exact_ratchet() {
  local check_name="$1" fixture="$2" debt_path="$3" debt_content="$4" planted_path="$5" planted_content="$6"
  write_file "${fixture}" "${debt_path}" "${debt_content}"

  expect_equal "${check_name}: a missing baseline fails" "fail" "$(check_status "${fixture}" "${check_name}")"
  expect_output_has "${check_name}: a missing baseline says how to create it" "${output_file}" "is missing"
  expect_equal "${check_name}: --update records the existing debt" "pass" "$(check_status "${fixture}" "${check_name}" --update)"
  expect_equal "${check_name}: existing debt passes" "pass" "$(check_status "${fixture}" "${check_name}")"

  write_file "${fixture}" "${planted_path}" "${planted_content}"
  expect_fails_with_root_cause_message "${check_name}: planted violation" "${fixture}" "${check_name}" "^GREW   ${planted_path}"

  expect_equal "${check_name}: --update records the planted violation" "pass" "$(check_status "${fixture}" "${check_name}" --update)"
  remove_file "${fixture}" "${planted_path}"
  expect_fails_with_root_cause_message "${check_name}: unpruned shrink" "${fixture}" "${check_name}" "^SHRANK ${planted_path}"
  expect_equal "${check_name}: --update after the fix" "pass" "$(check_status "${fixture}" "${check_name}" --update)"
  expect_equal "${check_name}: pruned baseline passes" "pass" "$(check_status "${fixture}" "${check_name}")"
}

# High: an #[allow], #[expect] or #[ignore] added to a tracked Rust file must fail the check.
fixture="$(new_fixture bypass)"
exercise_exact_ratchet no-rule-bypass "${fixture}" src/old.rs $'#[allow(dead_code)]\nfn old() {}' tests/slow.rs $'#[test]\n#[ignore]\nfn slow() {}'
write_file "${fixture}" src/old.rs $'#[allow(dead_code)]\nfn old() {}\n#[expect(unused)]\nfn also() {}'
expect_fails_with_root_cause_message "no-rule-bypass: a second bypass in a file that has one" "${fixture}" no-rule-bypass "^GREW   src/old.rs: 2 now, 1 allowed"

# High: a comment of any kind added to a tracked Rust file must fail the check; a SAFETY comment must not.
fixture="$(new_fixture prose)"
exercise_exact_ratchet no-prose-comments "${fixture}" src/old.rs $'// old note\nfn old() {}' src/noisy.rs $'/// explains the function\nfn noisy() {}'
write_file "${fixture}" src/safe.rs $'fn read(pointer: *const u8) -> u8 {\n    // SAFETY: the caller passes a live pointer\n    unsafe { *pointer }\n}'
expect_equal "no-prose-comments: a SAFETY comment on an unsafe block passes" "pass" "$(check_status "${fixture}" no-prose-comments)"
remove_file "${fixture}" src/safe.rs
write_file "${fixture}" src/trailing.rs $'fn spaced() -> u8 {\n    let value = 1; // trailing comment\n    value\n}'
expect_fails_with_root_cause_message "no-prose-comments: a trailing comment with a space" "${fixture}" no-prose-comments "^GREW   src/trailing.rs"
write_file "${fixture}" src/trailing.rs $'fn tight() -> u8 {\n    let value = 1;//trailing comment\n    value\n}'
expect_equal "no-prose-comments: a trailing comment with no space after the slashes fails" "fail" "$(check_status "${fixture}" no-prose-comments)"
remove_file "${fixture}" src/trailing.rs

# High: a markdown file nobody asked for must fail the check; the files a project rule requires must not.
fixture="$(new_fixture markdown)"
exercise_exact_ratchet stray-markdown "${fixture}" OLD.md '# an old stray file' NOTES.md '# notes nobody asked for'
write_file "${fixture}" docs/README.md '# docs'
write_file "${fixture}" docs/reference/REF-module.md '# reference'
write_file "${fixture}" docs/internal/implementation/IMP-module.md '# implementation'
write_file "${fixture}" .claude/rules/golden-rules.md '# rules'
expect_equal "stray-markdown: the markdown files a project rule requires pass" "pass" "$(check_status "${fixture}" stray-markdown)"

# High: a new dependency edge between workspace crates must fail the check; removing an edge must not.
fixture="$(new_fixture boundaries)"
write_file "${fixture}" Cargo.toml $'[workspace]\nmembers = ["crates/*"]\nresolver = "2"'
write_file "${fixture}" crates/base/Cargo.toml $'[package]\nname = "base"\nversion = "0.1.0"\nedition = "2021"'
write_file "${fixture}" crates/base/src/lib.rs ''
write_file "${fixture}" crates/app/Cargo.toml $'[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nbase = { path = "../base" }'
write_file "${fixture}" crates/app/src/lib.rs ''
expect_equal "crate-boundaries: a missing baseline fails" "fail" "$(check_status "${fixture}" crate-boundaries)"
expect_equal "crate-boundaries: --update on the current edges" "pass" "$(check_status "${fixture}" crate-boundaries --update)"
expect_equal "crate-boundaries: the recorded edge" "1 app->base" "$(cat "${fixture}/.github/baselines/crate-edges.txt")"
expect_equal "crate-boundaries: clean workspace passes" "pass" "$(check_status "${fixture}" crate-boundaries)"
write_file "${fixture}" crates/base/Cargo.toml $'[package]\nname = "base"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\napp = { path = "../app" }'
expect_fails_with_root_cause_message "crate-boundaries: a lower crate depending on a higher one" "${fixture}" crate-boundaries "^GREW   base->app"
write_file "${fixture}" crates/base/Cargo.toml $'[package]\nname = "base"\nversion = "0.1.0"\nedition = "2021"'
write_file "${fixture}" crates/app/Cargo.toml $'[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"'
expect_equal "crate-boundaries: removing an edge passes before the baseline is lowered" "pass" "$(check_status "${fixture}" crate-boundaries)"

# High: a duplicated-line total above the baseline must fail, a crashed jscpd must not pass as clean.
fixture="$(new_fixture duplicates)"
stub_jscpd="${scratch}/stub-jscpd"
cat > "${stub_jscpd}" <<'STUB'
#!/usr/bin/env bash
output_dir=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--output" ]; then output_dir="$2"; fi
  shift
done
if [ "${STUB_JSCPD_CRASHES:-}" = "1" ]; then exit 3; fi
printf '{"statistics":{"total":{"duplicatedLines":%s}}}' "${STUB_DUPLICATED_LINES}" > "${output_dir}/jscpd-report.json"
STUB
chmod +x "${stub_jscpd}"
export JSCPD="${stub_jscpd}"
export STUB_DUPLICATED_LINES=10
expect_equal "duplicate-code: a missing baseline fails" "fail" "$(check_status "${fixture}" duplicate-code)"
expect_equal "duplicate-code: --update records the total" "pass" "$(check_status "${fixture}" duplicate-code --update)"
expect_equal "duplicate-code: the recorded baseline" "10 duplicated-lines" "$(cat "${fixture}/.github/baselines/duplicate-code.txt")"
expect_equal "duplicate-code: an unchanged total passes" "pass" "$(check_status "${fixture}" duplicate-code)"
STUB_DUPLICATED_LINES=11
expect_fails_with_root_cause_message "duplicate-code: one more duplicated line" "${fixture}" duplicate-code "^GREW   duplicated-lines: 11 now, 10 allowed"
STUB_DUPLICATED_LINES=4
expect_equal "duplicate-code: a lower total passes before the baseline is lowered" "pass" "$(check_status "${fixture}" duplicate-code)"
export STUB_JSCPD_CRASHES=1
expect_equal "duplicate-code: a crashed jscpd fails" "fail" "$(check_status "${fixture}" duplicate-code)"
unset JSCPD STUB_DUPLICATED_LINES STUB_JSCPD_CRASHES

# High: a baseline that grows against the base branch must fail; a shrink and a brand-new baseline must pass.
fixture="$(new_fixture baselines)"
write_file "${fixture}" .github/baselines/first.txt $'2 a.rs\n1 b.rs'
write_file "${fixture}" docs/unrelated.txt $'5 grows.rs'
git -C "${fixture}" -c user.name=test -c user.email=test@example.com commit -q -m "base"
export BASE_REF=main
base_status() {
  BASE_REF="${1:-main}" check_status "${fixture}" baselines-shrink
}
expect_equal "baselines-shrink: an unchanged baseline passes" "pass" "$(base_status)"
write_file "${fixture}" .github/baselines/first.txt $'3 a.rs\n1 b.rs'
expect_fails_with_root_cause_message "baselines-shrink: a raised count" "${fixture}" baselines-shrink "^GREW   a.rs: 3 now, 2 allowed"
write_file "${fixture}" .github/baselines/first.txt $'2 a.rs\n1 b.rs\n1 c.rs'
expect_fails_with_root_cause_message "baselines-shrink: a new path" "${fixture}" baselines-shrink "^GREW   c.rs: 1 now, 0 allowed"
write_file "${fixture}" .github/baselines/first.txt $'1 a.rs'
expect_equal "baselines-shrink: a lowered baseline passes" "pass" "$(base_status)"
write_file "${fixture}" .github/baselines/second.txt $'9 new.rs'
expect_equal "baselines-shrink: a baseline new on this branch passes" "pass" "$(base_status)"
write_file "${fixture}" docs/unrelated.txt $'50 grows.rs'
expect_equal "baselines-shrink: a text file outside .github/baselines is not a baseline" "pass" "$(base_status)"
expect_equal "baselines-shrink: a base ref that does not exist fails" "fail" "$(base_status no-such-branch)"
expect_output_has "baselines-shrink: a missing base ref says to fetch it" "${output_file}" "does not exist here"

# High: the `Tests` job must fail unless the partition matrix reports success. A failed or skipped
# partition must fail it, and only `if: always()` keeps it from being skipped itself (a skipped
# required check counts as passing on GitHub).
gate_status() {
  if "${repo_root}/script/check-test-partitions" "$@" > "${output_file}" 2>&1; then
    echo pass
  else
    echo fail
  fi
}
expect_equal "tests gate: every partition passed" "pass" "$(gate_status success)"
for partitions_result in failure skipped cancelled ""; do
  expect_equal "tests gate: partitions finished as [${partitions_result}]" "fail" "$(gate_status "${partitions_result}")"
done
expect_equal "tests gate: no argument at all (a mistyped job id)" "fail" "$(gate_status)"
expect_output_has "tests gate: names what the partitions finished as" "${output_file}" "finished as 'no result'"
expect_output_has "tests gate: tells the author to fix the failing test" "${output_file}" "fix the failing test at its cause"
fuzz_gate_status() {
  if "${repo_root}/script/check-test-partitions" "$1" "fuzz lane" > "${output_file}" 2>&1; then
    echo pass
  else
    echo fail
  fi
}
expect_equal "tests gate: the fuzz lane passed" "pass" "$(fuzz_gate_status success)"
for fuzz_result in failure skipped cancelled ""; do
  expect_equal "tests gate: the fuzz lane finished as [${fuzz_result}]" "fail" "$(fuzz_gate_status "${fuzz_result}")"
done
expect_output_has "tests gate: names the fuzz lane that failed" "${output_file}" "The fuzz lane finished as 'no result'"
expect_output_has "tests gate: tells the author not to list a finding to get green" "${output_file}" "fix the finding it printed at its cause"

tests_job="$(awk '/^  tests:$/ { in_job = 1; print; next } in_job && /^  [a-z]/ { exit } in_job { print }' "${repo_root}/.github/workflows/ci.yml")"
for required_line in 'needs: [test, fuzz]' 'if: always()' 'needs.test.result' 'needs.fuzz.result' 'script/check-test-partitions'; do
  if ! printf '%s\n' "${tests_job}" | grep -qF -- "${required_line}"; then
    echo "FAIL tests gate: the 'tests' job in ci.yml lacks [${required_line}]"
    failures=$((failures + 1))
  fi
done

if [ "${failures}" -ne 0 ]; then
  echo "${failures} end-to-end check test(s) failed"
  exit 1
fi
echo "end-to-end check tests passed"
