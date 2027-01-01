#!/usr/bin/env bash
# Tests for script/pre-push-checks in a throwaway repository with stub checks and tools. Each
# case names the bug it catches. Run: script/test-pre-push-checks.sh
set -euo pipefail
repo_root="$(git rev-parse --show-toplevel)"
# shellcheck source=script/lib-test.sh
. "${repo_root}/script/lib-test.sh"

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT
output_file="${scratch}/output.txt"
origin_repo="${scratch}/origin.git"
fixture="${scratch}/fixture"
base_tools="${scratch}/base-tools"
full_tools="${scratch}/full-tools"

git init -q --bare -b main "${origin_repo}"
git init -q -b main "${fixture}"
mkdir -p "${fixture}/script" "${base_tools}" "${full_tools}"
cp "${repo_root}/script/pre-push-checks" "${fixture}/script/pre-push-checks"
for check_name in stray-markdown no-prose-comments no-rule-bypass baselines-shrink crate-boundaries duplicate-code; do
  cat > "${fixture}/script/check-${check_name}" <<'STUB'
#!/usr/bin/env bash
check_name="${0##*/}"
check_name="${check_name#check-}"
echo "stub ${check_name} base=${BASE_REF:-unset} origin-main=$(git rev-parse --verify --quiet origin/main || echo none)"
if [ "${STUB_FAIL:-}" = "${check_name}" ]; then exit 1; fi
STUB
  chmod +x "${fixture}/script/check-${check_name}"
done
chmod +x "${fixture}/script/pre-push-checks"

for tool in git timeout env bash; do
  ln -s "$(command -v "${tool}")" "${base_tools}/${tool}"
  ln -s "$(command -v "${tool}")" "${full_tools}/${tool}"
done
for tool in cargo typos jq; do
  cat > "${full_tools}/${tool}" <<'STUB'
#!/usr/bin/env bash
tool_name="${0##*/}"
if [ "${STUB_FAIL:-}" = "${tool_name}-${1:-}" ]; then exit 1; fi
STUB
  chmod +x "${full_tools}/${tool}"
done

git -C "${fixture}" add -A
git -C "${fixture}" -c user.name=test -c user.email=test@example.invalid commit -q -m "fixture"
git -C "${fixture}" remote add origin "${origin_repo}"
git -C "${fixture}" push -q origin main

push_checks() {
  local tools_dir="$1"
  shift
  if (cd "${fixture}" && env PATH="${tools_dir}" "$@" "${fixture}/script/pre-push-checks") > "${output_file}" 2>&1; then
    echo pass
  else
    echo fail
  fi
}

expect_equal "every tool present and every check clean: push allowed" "pass" "$(push_checks "${full_tools}")"
expect_output_has "duplicate-code with no real node is reported skipped by name" "${output_file}" "SKIPPED duplicate-code: node is not installed"
expect_output_has "a skipped check is not reported as a clean pass" "${output_file}" "these checks did not run: duplicate-code"

expect_equal "a failing check blocks the push" "fail" "$(push_checks "${full_tools}" STUB_FAIL=no-rule-bypass)"
expect_output_has "the blocked push names the failing check" "${output_file}" "BLOCKED: no-rule-bypass failed"
if grep -q "running typos" "${output_file}"; then
  echo "FAIL a failing check stops later checks: typos still ran"
  failures=$((failures + 1))
fi

expect_equal "a clippy failure blocks the push" "fail" "$(push_checks "${full_tools}" STUB_FAIL=cargo-clippy)"
expect_output_has "the blocked push names clippy" "${output_file}" "BLOCKED: cargo-clippy failed"

expect_equal "tools missing from the sandbox do not block the push" "pass" "$(push_checks "${base_tools}")"
expect_output_has "a missing typos is reported skipped by name" "${output_file}" "SKIPPED typos: typos is not installed"
expect_output_has "a missing cargo is reported skipped by name" "${output_file}" "SKIPPED cargo-clippy: cargo is not installed"

other_clone="${scratch}/other-clone"
git clone -q "${origin_repo}" "${other_clone}"
git -C "${other_clone}" -c user.name=test -c user.email=test@example.invalid commit -q --allow-empty -m "newer main"
git -C "${other_clone}" push -q origin main
newer_main="$(git -C "${other_clone}" rev-parse HEAD)"
push_checks "${full_tools}" > /dev/null
expect_output_has "the baseline comparison sees the freshly fetched origin/main, not a stale one" "${output_file}" "stub baselines-shrink base=origin/main origin-main=${newer_main}"

git -C "${fixture}" remote set-url origin "${scratch}/gone.git"
expect_equal "a failed fetch does not block the push" "pass" "$(push_checks "${full_tools}")"
expect_output_has "a failed fetch says the comparison may be stale" "${output_file}" "may be stale"

if [ "${failures}" -gt 0 ]; then
  echo "${failures} failure(s)"
  exit 1
fi
echo "pre-push-checks: all cases passed"
