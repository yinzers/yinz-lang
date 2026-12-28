#!/bin/bash
# register-countdown preempt (cheap design) vs removal vs shipped, plus all-fixes-with-checks-on
cd /work/repo/target/spike
B=scripts/bench.sh
declare -A SETS=( [r_regp]="regpreempt" [r_regp_nostack]="regpreempt,nostack" [r_regp_nostack_noovf]="regpreempt,nostack,noovf" )
TM="hoistcount,inlineget"
for w in cpu_loop shape_alloc soa_physics nested_cell channel_share string_cycle typed_members_hoisted typed_members; do
 extra=""; [ $w = typed_members ] && extra=",$TM"; [ $w = typed_members_hoisted ] && extra=",inlineget"
 expected=$(src/$w)
 for n in r_regp r_regp_nostack r_regp_nostack_noovf; do
  scripts/exp.sh $w $n "${SETS[$n]}$extra" || { echo "BUILD FAIL $w $n"; continue; }
  out=$(exp/$w.$n); [ "$out" = "$expected" ] || echo "WRONG OUTPUT $w $n: $out"
 done
done
for w in cpu_loop shape_alloc soa_physics nested_cell channel_share string_cycle typed_members_hoisted typed_members; do
 $B ${RUNS:-9} "$w YINZ shipped" taskset -c 0 src/$w
 for n in r_regp r_regp_nostack r_regp_nostack_noovf; do $B ${RUNS:-9} "$w $n" taskset -c 0 exp/$w.$n; done
 $B ${RUNS:-9} "$w RUST release" taskset -c 0 rust/release/$w
 $B ${RUNS:-9} "$w RUST checked" taskset -c 0 rust-checked/release/$w
done
echo DONE
