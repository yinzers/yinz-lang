#!/bin/bash
# usage: bench.sh <runs> <label> <cmd...>  sequential runs, prints median/min/max wall ms
runs=$1; label=$2; shift 2
ts=()
for ((n=0;n<runs;n++)); do
  s=$(date +%s%N); "$@" >/dev/null; e=$(date +%s%N)
  ts+=($(( (e-s)/1000 )))
done
printf '%s\n' "${ts[@]}" | sort -n | awk -v l="$label" -v n=$runs '{a[NR]=$1} END{printf "%-44s median %8.2f ms  min %8.2f  max %8.2f (n=%d)\n", l, a[int((NR+1)/2)]/1000, a[1]/1000, a[NR]/1000, n}'
