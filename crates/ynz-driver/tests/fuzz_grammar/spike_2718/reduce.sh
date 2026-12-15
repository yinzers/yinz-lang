#!/bin/bash
# usage: reduce.sh <kind> <pre-ynz> <post-ynz> <in.ynz> <out.ynz>
here=$(dirname $0); kind=$1; pre=$2; post=$3; cur=$(mktemp /tmp/red-XXXXXX.ynz); cp $4 $cur
ok() { [ "$($here/pred.sh $kind $pre $1)" = BAD ] && [ "$($here/pred.sh $kind $post $1)" = OK ]; }
ok $cur || { echo "input does not satisfy pre BAD / post OK"; exit 1; }
try_delete() { # $1 first line, $2 last line
  cand=$(mktemp /tmp/redc-XXXXXX.ynz)
  sed "$1,$2d" $cur > $cand
  if ok $cand; then cp $cand $cur; rm -f $cand; return 0; fi
  rm -f $cand; return 1
}
changed=1
while [ $changed = 1 ]; do
  changed=0
  # block pass
  pairs=$(awk '{ line[NR]=$0 } END { for (i=NR;i>=1;i--) { if (line[i] ~ /\{$/ && line[i] !~ /^ *\} else/) { match(line[i], /^ */); ind=substr(line[i],1,RLENGTH); for (j=i+1;j<=NR;j++) if (line[j]==ind "}") { print i, j; break } } } }' $cur)
  while read -r a b; do
    [ -z "$a" ] && continue
    cnt=$(wc -l < $cur)
    [ $b -le $cnt ] || continue
    try_delete $a $b && changed=1
  done <<< "$pairs"
  # line pass
  i=$(wc -l < $cur)
  while [ $i -ge 1 ]; do
    try_delete $i $i && changed=1
    i=$((i-1))
  done
done
cp $cur $5
echo reduced to $(wc -l < $5) lines
