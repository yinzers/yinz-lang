#!/usr/bin/env bash
# Shared by script/test-*.sh: a failure counter and the assertions that bump it.

failures=0

expect_equal() {
  local case_name="$1" expected="$2" actual="$3"
  if [ "${expected}" != "${actual}" ]; then
    echo "FAIL ${case_name}: expected [${expected}] got [${actual}]"
    failures=$((failures + 1))
  fi
}

expect_output_has() {
  local case_name="$1" output_file="$2" pattern="$3"
  if ! grep -q -- "${pattern}" "${output_file}"; then
    echo "FAIL ${case_name}: output lacks [${pattern}]. Output was:"
    sed 's/^/    /' "${output_file}"
    failures=$((failures + 1))
  fi
}
