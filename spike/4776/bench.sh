#!/bin/bash
# usage: [METRIC=cpu|wall] [RUNS=21] bench.sh <program-name> <variant>...
# variant = <dir>[+ENV=value]; runs /tmp/w/<dir>/<program> interleaved, prints the min per variant (CPU ms user+sys, or wall ms)
program="$1"; shift
metric="${METRIC:-cpu}"; runs="${RUNS:-21}"
declare -A best
TIMEFORMAT='%U %S %R'
for n in $(seq "$runs"); do
  for variant in "$@"; do
    dir="${variant%%+*}"; envpart=""
    [ "$dir" != "$variant" ] && envpart="${variant#*+}"
    cost=$( { time env $envpart "/tmp/w/$dir/$program" >/dev/null 2>&1; } 2>&1 | awk -v metric="$metric" '{ if (metric == "wall") printf "%d", $3*1000; else printf "%d", ($1+$2)*1000 }')
    if [ -z "${best[$variant]}" ] || [ "$cost" -lt "${best[$variant]}" ]; then best[$variant]=$cost; fi
  done
done
line="$program:"
for variant in "$@"; do line="$line $variant=${best[$variant]}"; done
echo "$line  (min $metric ms of $runs)"
