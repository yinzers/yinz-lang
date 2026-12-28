Throwaway spike for card #4206: where compiled Yinz loops lose to careful Rust.
Nothing here is product code. Method: `ynz build --emit-ir` (release compiler) writes the
post-pipeline .ll; scripts/xform.pl edits that IR (one cost removed per flag); scripts/relink.sh
re-runs opt-18 default<O2> + llc-18 -O3 -mcpu=generic and links libynz_runtime.a (release);
scripts/bench.sh times sequential runs pinned with `taskset -c 0`; matrix*.sh drive the runs.
Rust twins: crates/ynz-driver/benches/rust-equivalents built --release (and overflow-checks=true).
