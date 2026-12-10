#!/bin/bash
# usage: asan.sh <program-stem> [extra ynz build flags]; ASan + LeakSanitizer build and run (needs target/tc/clang-rt per the Yinz build-env note)
stem=$1; shift
cd "$(dirname "$0")/../.."
mkdir -p target/spike
cp spikes/609/$stem.ynz target/spike/
target/debug/ynz build target/spike/$stem.ynz --emit-ir "$@" 2>&1 | grep -E "^error|error\["
sed -E 's/^(define .*) \{$/\1 sanitize_address {/' target/spike/$stem.ll > target/spike/$stem.asan.ll
clang-18 -O0 -g -fsanitize=address -no-pie -resource-dir target/tc/clang-rt/usr/lib/llvm-18/lib/clang/18 \
  target/spike/$stem.asan.ll target/debug/libynz_runtime.a -lpthread -ldl -lm -lrt -o target/spike/$stem.asan 2>&1 | grep -v warning | head
ASAN_OPTIONS=${ASAN_OPTIONS:-detect_leaks=1:max_free_fill_size=65536:free_fill_byte=0} YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT=target/spike/$stem.asan.counters \
  timeout 120 target/spike/$stem.asan > target/spike/$stem.asan.out 2> target/spike/$stem.asan.err
echo "exit=$?"
echo "--- stdout"; cat target/spike/$stem.asan.out
echo "--- stderr (non-RUNTIME-ERROR lines)"; grep -v -E "^$|Check that|if \(denominator|Why:|than silently|Use \.wrapping|The value wrapped" target/spike/$stem.asan.err | head -${ERR_LINES:-40}
echo "--- counters"; grep -E "^(alloc|free|string_alloc|string_free)=" target/spike/$stem.asan.counters 2>&1 | tr '\n' ' '; echo
