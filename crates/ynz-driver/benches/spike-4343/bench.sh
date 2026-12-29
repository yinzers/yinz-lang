#!/bin/bash
# usage: bench.sh runs label=binary ...   (interleaved, taskset on idlest core, median/p25/min wall ms)
runs=$1; shift
grep "^cpu[0-9]" /proc/stat >/tmp/stat.b; sleep 2; grep "^cpu[0-9]" /proc/stat >/tmp/stat.a
core=${CORE:-$(paste /tmp/stat.b /tmp/stat.a | awk '{busy=($13+$14+$15+$18+$19+$20)-($2+$3+$4+$7+$8+$9); idle=($16+$17)-($5+$6); share=busy/(busy+idle+0.001); if (best=="" || share<least) {least=share; best=substr($1,4)}} END{print best}')}
echo "# core=$core load=$(cut -d' ' -f1-3 /proc/loadavg)"
declare -A wall
ref=""
for item in "$@"; do l=${item%%=*}; b=${item#*=}; o=$("$b"); [ -z "$ref" ] && ref=$o; [ "$o" == "$ref" ] || echo "ANSWER MISMATCH $l: $o vs $ref"; done
for ((n=0;n<runs;n++)); do
  for item in "$@"; do l=${item%%=*}; b=${item#*=}
    s=$(date +%s%N); taskset -c $core "$b" >/dev/null; e=$(date +%s%N); wall[$l]+="$(((e-s)/1000)) "
  done
done
for item in "$@"; do l=${item%%=*}
  echo "${wall[$l]}" | tr ' ' '\n' | grep -v '^$' | sort -n | awk -v l=$l '{a[NR]=$1} END{printf "%-22s median %8.2f  p25 %8.2f  min %8.2f ms\n", l, a[int((NR+1)/2)]/1000, a[int((NR+3)/4)]/1000, a[1]/1000}'
done
