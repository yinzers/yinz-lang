#!/bin/bash
# builds + benches the spike #4206 experiment matrix, strictly one process at a time
cd /work/repo/target/spike
B=scripts/bench.sh
declare -A SETS=(
 [a_base]=""
 [d_nopreempt]="nopreempt"
 [d_inlinepreempt]="inlinepreempt"
 [d_inlineget]="inlineget"
 [d_nostack]="nostack"
 [d_noovf]="noovf"
 [d_hoistcount]="hoistcount"
 [d_strlen]="strlen"
 [z_all]="hoistcount,nopreempt,inlineget,nostack,noovf"
 [l_preempt]="hoistcount,inlineget,nostack,noovf"
 [l_inlpreempt]="hoistcount,inlineget,nostack,noovf,inlinepreempt"
 [l_get]="hoistcount,nopreempt,nostack,noovf"
 [l_stack]="hoistcount,nopreempt,inlineget,noovf"
 [l_ovf]="hoistcount,nopreempt,inlineget,nostack"
 [l_count]="nopreempt,inlineget,nostack,noovf"
)
for w in typed_members typed_members_hoisted; do
 for n in a_base d_nopreempt d_inlinepreempt d_inlineget d_nostack d_noovf d_hoistcount d_strlen z_all l_preempt l_inlpreempt l_get l_stack l_ovf l_count; do
  scripts/exp.sh $w $n "${SETS[$n]}" || { echo "BUILD FAIL $w $n"; continue; }
  out=$(exp/$w.$n); [ "$out" = 1409286162 ] || echo "WRONG OUTPUT $w $n: $out"
 done
done
for w in typed_members typed_members_hoisted; do
 for n in a_base d_nopreempt d_inlinepreempt d_inlineget d_nostack d_noovf d_hoistcount d_strlen z_all l_preempt l_inlpreempt l_get l_stack l_ovf l_count; do
  $B ${RUNS:-9} "$w $n" taskset -c 0 exp/$w.$n
 done
 $B ${RUNS:-9} "$w RUST release" taskset -c 0 rust/release/$w
 $B ${RUNS:-9} "$w RUST checked" taskset -c 0 rust-checked/release/$w
 $B ${RUNS:-9} "$w YINZ shipped" taskset -c 0 src/$w
done
echo DONE
