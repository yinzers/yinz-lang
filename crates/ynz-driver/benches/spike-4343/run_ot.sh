#!/bin/bash
# usage: run_ot.sh label ENV=val... — build each overflow case with env; compare stdout+stderr(path-normalised)+exit with the unmodified (env-less) build
cd /work/repo/target/spike/ot
label=$1; shift
for c in ovf_pos ovf_neg cancel mid_only start_big; do
  cp $c.ynz ${label}_$c.ynz
  env "$@" ../../release/ynz build ${label}_$c.ynz >/dev/null 2>&1
  ref=$( (./m_$c 2>&1; echo "exit=$?") | sed "s/m_$c/X/g" | grep -v "core dumped\|Aborted")
  got=$( (./${label}_$c 2>&1; echo "exit=$?") | sed "s/${label}_$c/X/g" | grep -v "core dumped\|Aborted")
  if [ "$ref" == "$got" ]; then echo "$label $c: IDENTICAL ($(echo "$got" | head -1 | cut -c1-60))"; else echo "$label $c: DIFFERENT"; echo "  ref: $ref" | head -3; echo "  got: $got" | head -3; fi
done
