#!/bin/bash
# usage: yb.sh name [ENV=val ...]  — build soa.ynz as name with env, report vectorization evidence
name=$1; shift
d=/work/repo/target/spike/v; cd $d; cp ../soa.ynz $name.ynz
env "$@" /work/repo/target/release/ynz build $name.ynz --emit-ir >$name.log 2>&1 || { tail -5 $name.log; exit 1; }
echo "$name: answer=$(./$name) vector.body=$(grep -c 'vector.body' $name.ll) vec-adds=$(grep -c 'add <[0-9] x i64>' $name.ll)"
