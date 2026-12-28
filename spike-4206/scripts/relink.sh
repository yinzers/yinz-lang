#!/bin/bash
# usage: relink.sh <in.ll> <out-binary>  : re-run default<${OPTLVL:-O2}> + llc -O3 (generic cpu) + link against release runtime
set -e
in=$1; out=$2
opt-18 -passes="default<${OPTLVL:-O2}>" "$in" -o "$out.bc"
llc-18 -O3 -mcpu=generic -filetype=obj -relocation-model=pic "$out.bc" -o "$out.o"
clang-18 "$out.o" /work/repo/target/release/libynz_runtime.a -no-pie -o "$out" -lpthread -ldl -lm -lrt
