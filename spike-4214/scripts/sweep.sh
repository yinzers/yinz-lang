#!/bin/bash
# usage: sweep.sh <runs> <yinzdir>
cd /work/repo/target/sweep
for w in cpu_loop shape_alloc soa_physics nested_cell string_cycle channel_share typed_members typed_members_hoisted; do
  echo "## $w"; ./ab.sh $1 "yinz=${2:-bin}/$w-yinz" "rust=rust-rel/release/$w" "rust-chk=rust-chk/release-checked/$w"
done
