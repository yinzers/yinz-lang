#!/bin/bash
# existing Rust-equivalents set: shipped vs strip-one vs strip-three vs Rust, pinned to one core, sequential
cd /work/repo/target/spike
B=scripts/bench.sh
declare -A SETS=( [a_base]="" [d_nopreempt]="nopreempt" [d_nostack]="nostack" [d_noovf]="noovf" [z_three]="nopreempt,nostack,noovf" )
for w in cpu_loop shape_alloc soa_physics nested_cell string_cycle channel_share; do
 expected=$(src/$w)
 for n in a_base d_nopreempt d_nostack d_noovf z_three; do
  scripts/exp.sh $w $n "${SETS[$n]}" || { echo "BUILD FAIL $w $n"; continue; }
  out=$(exp/$w.$n); [ "$out" = "$expected" ] || echo "WRONG OUTPUT $w $n: $out"
 done
done
for w in cpu_loop shape_alloc soa_physics nested_cell string_cycle channel_share; do
 $B ${RUNS:-9} "$w YINZ shipped" taskset -c 0 src/$w
 for n in a_base d_nopreempt d_nostack d_noovf z_three; do $B ${RUNS:-9} "$w $n" taskset -c 0 exp/$w.$n; done
 $B ${RUNS:-9} "$w RUST release" taskset -c 0 rust/release/$w
 $B ${RUNS:-9} "$w RUST checked" taskset -c 0 rust-checked/release/$w
done
echo DONE
