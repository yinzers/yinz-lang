#!/bin/bash
# usage: classify.sh <corpus-dir> <log>   -> one line per program: seed kind fail siblings | finding
dir=$1; log=$2
for s in $(seq 0 299); do
  f=$dir/gen_$(printf %020d $s).ynz; [ -f $f ] || continue
  h=$(awk '/^function host0/,/^}/' $f)
  k=plain; echo "$h" | grep -qE "fetch|nap0|napText0|failIo0" && k=fused
  fail=cpu; echo "$h" | grep -q failIo0 && fail=io
  sib=$(echo "$h" | grep -oE "(slowText0|slowNames0|nap0|napText0|fetch[0-9]|spin[0-9]|build[0-9]|label[0-9])" | sort -u | tr '\n' ',')
  find=$(grep -E "^(ALLOC|CRASH)[^:]* seed $s:" $log | head -1 | sed -E 's/.*(alloc-counter\]: |died)/\1/' | cut -c1-120)
  echo "$s $k fail=$fail sib=$sib | ${find:-clean}"
done
