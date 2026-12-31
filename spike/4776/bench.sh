#!/bin/bash
# usage: bench.sh <program-name> <variant-dir>...  — runs /tmp/w/<variant>/<program> interleaved 21 times, prints min CPU ms (user+sys) per variant
program="$1"; shift
declare -A best
TIMEFORMAT='%U %S'
for n in $(seq 21); do
  for variant in "$@"; do
    cpu=$( { time "/tmp/w/$variant/$program" >/dev/null 2>&1; } 2>&1 | awk '{printf "%d", ($1+$2)*1000}')
    if [ -z "${best[$variant]}" ] || [ "$cpu" -lt "${best[$variant]}" ]; then best[$variant]=$cpu; fi
  done
done
line="$program:"
for variant in "$@"; do line="$line ${variant#b_}=${best[$variant]}"; done
echo "$line  (min CPU ms of 21)"
