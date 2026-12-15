#!/bin/bash
# usage: runtree.sh <sha> <name> <programs> [seedbase]
set -u
sha=$1; name=$2; n=$3; seed=${4:-0}
cd /work/repo
rm -rf target/base-$name; mkdir -p target/base-$name
git archive $sha | tar -x -C target/base-$name
B=target/base-$name/crates/ynz-driver/tests
rm -rf $B/fuzz_grammar; cp -r crates/ynz-driver/tests/fuzz_grammar $B/
cp crates/ynz-driver/tests/cross_impl_consistency.rs $B/
cp crates/ynz-driver/tests/support/mod.rs $B/support/mod.rs
cd target/base-$name
cargo build -p ynz-runtime > /tmp/$name-rt.log 2>&1
YNZ_FUZZ_FAILING_MEMBERS=1 YNZ_FUZZ_PROGRAMS=$n YNZ_FUZZ_SEED=$seed cargo test -p ynz-driver --test cross_impl_consistency generated_corpus_byte_identical -- --nocapture > /tmp/fuzz-$name.log 2>&1
echo exit=$? >> /tmp/fuzz-$name.log
