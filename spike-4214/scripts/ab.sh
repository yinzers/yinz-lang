#!/bin/bash
# usage: ab.sh <runs> <label=cmd>...  interleaved, one process at a time, pinned core; prints wall and cpu(user+sys) median/min in ms
runs=$1; shift
declare -A ts cs
TIMEFORMAT='%3U %3S'
for ((n=0;n<runs;n++)); do
  for spec in "$@"; do
    l=${spec%%=*}; c=${spec#*=}
    s=$(date +%s%N)
    t=$( { time taskset -c ${CORE:-0} $c >/dev/null; } 2>&1 )
    e=$(date +%s%N)
    ts[$l]+="$(( (e-s)/1000 )) "
    cs[$l]+="$(echo $t | awk '{printf "%d", ($1+$2)*1000000}') "
  done
done
for spec in "$@"; do l=${spec%%=*}
  w=$(echo ${ts[$l]} | tr ' ' '\n' | sort -n | awk '{a[NR]=$1} END{printf "wall med %8.2f min %8.2f", a[int((NR+1)/2)]/1000, a[1]/1000}')
  c=$(echo ${cs[$l]} | tr ' ' '\n' | sort -n | awk '{a[NR]=$1} END{printf "cpu med %8.2f min %8.2f", a[int((NR+1)/2)]/1000, a[1]/1000}')
  printf "%-16s %s | %s\n" $l "$w" "$c"
done
