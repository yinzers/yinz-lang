#!/bin/bash
# Hand-adds one landing pad to the --no-optimize IR of p2_bg_cpu (invoke at the div-by-zero panic call, cleanup releases `rows` and `label`), then builds with ASan and runs with LeakSanitizer.
cd "$(dirname "$0")/../.."
cp spikes/609/p2_bg_cpu.ynz target/spike/
target/debug/ynz build target/spike/p2_bg_cpu.ynz --emit-ir --no-optimize >/dev/null 2>&1
perl -0pe '
  s/define void \@work\(i64 %0\) \{/define void \@work(i64 %0) personality ptr \@rust_eh_personality {/;
  s/  call void \@ynz_panic_div_by_zero\((.*?)\)\n  unreachable\n/  invoke void \@ynz_panic_div_by_zero($1) to label %div_panic_unreachable unwind label %lpad\n\ndiv_panic_unreachable:\n  unreachable\n\nlpad:\n  %lp = landingpad { ptr, i32 } cleanup\n  %rv = load ptr, ptr %rows, align 8\n  call void \@"ynz_release_array(int)"(ptr %rv)\n  %lv = load ptr, ptr %label, align 8\n  call void \@ynz_release_string(ptr %lv)\n  resume { ptr, i32 } %lp\n/;
  s/^(declare void \@ynz_panic_div_by_zero.*\n)/$1declare i32 \@rust_eh_personality(...)\n/m;
' target/spike/p2_bg_cpu.ll > target/spike/p2_bg_cpu.lp.ll
cp target/spike/p2_bg_cpu.lp.ll spikes/609/p2_bg_cpu.landingpad.ll
sed -E "/personality/! s/^(define .*) \{$/\1 sanitize_address {/; /personality/ s/^(define [^{]*) personality (ptr @[a-z_]+) \{$/\1 sanitize_address personality \2 {/" target/spike/p2_bg_cpu.lp.ll > target/spike/p2_bg_cpu.lp.asan.ll
clang-18 -O0 -g -fsanitize=address -no-pie -resource-dir target/tc/clang-rt/usr/lib/llvm-18/lib/clang/18 target/spike/p2_bg_cpu.lp.asan.ll target/debug/libynz_runtime.a -lpthread -ldl -lm -lrt -o target/spike/p2_bg_cpu.lp.asan 2>&1 | grep -v warning | head
ASAN_OPTIONS=detect_leaks=1 YNZ_ALLOC_COUNTER=1 YNZ_ALLOC_COUNTER_OUTPUT=target/spike/p2_bg_cpu.lp.counters target/spike/p2_bg_cpu.lp.asan > target/spike/p2_bg_cpu.lp.out 2> target/spike/p2_bg_cpu.lp.err
echo "exit=$?"; grep -E "panicked|ERROR: |SUMMARY" target/spike/p2_bg_cpu.lp.err; grep -E "^(alloc|free|string_alloc|string_free)=" target/spike/p2_bg_cpu.lp.counters | tr '\n' ' '; echo
