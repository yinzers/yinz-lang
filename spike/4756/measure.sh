#!/bin/bash
# usage: measure.sh <bin-dir> <bench>...   build each bench with `ynz build` into <bin-dir> first
# prints string allocs/frees and min-of-15 wall/cpu ms
dir="$1"; shift
for f in "$@"; do
  YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT=/tmp/c_$f "$dir/$f" >/tmp/o_$f
  echo -n "$f out=$(head -1 /tmp/o_$f) alloc=$(grep -E '^string_alloc=' /tmp/c_$f | cut -d= -f2) free=$(grep -E '^string_free=' /tmp/c_$f | cut -d= -f2) wall/cpu ms min3: "
  for n in $(seq 15); do { TIMEFORMAT='%R %U %S'; time "$dir/$f" >/dev/null 2>&1; } 2>&1; done | awk '{printf "%.0f/%.0f\n",$1*1000,($2+$3)*1000}' | sort -n | head -3 | tr '\n' ' '
  echo
done
