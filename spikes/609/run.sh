#!/bin/bash
# usage: run.sh <program-stem> [extra ynz build flags]; builds into target/spike and runs with alloc counters
stem=$1; shift
cd "$(dirname "$0")/../.."
mkdir -p target/spike
cp spikes/609/$stem.ynz target/spike/
target/debug/ynz build target/spike/$stem.ynz --emit-ir "$@" 2>&1 | grep -E "^error|error\[" 
rm -f target/spike/$stem.counters
YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT=target/spike/$stem.counters timeout 60 target/spike/$stem > target/spike/$stem.out 2> target/spike/$stem.err
echo "exit=$?"
echo "--- stdout"; cat target/spike/$stem.out
echo "--- stderr"; head -${ERR_LINES:-12} target/spike/$stem.err
echo "--- counters"; cat target/spike/$stem.counters 2>&1
