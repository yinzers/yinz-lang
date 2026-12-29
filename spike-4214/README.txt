Throwaway evidence for card #4214: every Rust-equivalents benchmark against careful Rust, and
the cause of each gap, found by removing the cost in a throwaway experiment. Not product code.
Method (same as spike-4206): `ynz build --emit-ir` writes the post-pipeline .ll; scripts/xform.pl
and scripts/hoist.pl edit it (one cost removed per flag); scripts/relink.sh re-runs opt-18
default<O2> (OPTLVL, OPTX for unroll flags) + llc-18 -O3 generic and links the release runtime;
scripts/ab.sh times interleaved runs pinned to one core, one process at a time (wall and CPU).
Rust twins: crates/ynz-driver/benches/rust-equivalents built --release and --profile
release-checked; rust-src/ holds the extra twins used here. Only ratios inside one interleaved run
mean anything (load swung 2.5 to 60 during the session). results/baseline-sweep-2.txt and
results/ladder-cpu_loop.txt were taken at load average about 2.5.
Flags in xform.pl: nobudget (drop the per-turn preempt store), noovf (checked add/mul -> plain),
nostack (drop stacksave/restore; run hoist.pl after it to move slots to the entry block),
inlinecount (ynz_array_count call -> load of the length).
