#!/bin/bash
# usage: balance.sh <program-path> [ENV=value...] — runs 5 times, prints string_alloc/string_free per run or the abort
program="$1"; shift
for n in 1 2 3 4 5; do
  report=$(mktemp)
  out=$(env YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT="$report" "$@" "$program" 2>&1 | tr '\n' ' ' | cut -c1-60)
  echo "run $n: $(grep -E '^string_(alloc|free)=' "$report" 2>/dev/null | tr '\n' ' ') :: $out"
  rm -f "$report"
done
