#!/bin/bash
# usage: make_cases.sh outdir — writes the five overflow cases from the sweep's soa_physics_large.ynz
set -euo pipefail
out=$1
src=$(cd "$(dirname "${BASH_SOURCE[0]}")/../sweep/yinz" && pwd)/soa_physics_large.ynz
mkdir -p "$out"
sed 's/{ x: 5, y: 10,/{ x: 9223372036854775800, y: 10,/' "$src" >"$out/ovf_pos.ynz"
sed 's/{ x: 7, y: 14,/{ x: -9223372036854775800, y: -14,/' "$src" >"$out/ovf_neg.ynz"
sed 's/{ x: 1, y: 2,/{ x: 4611686018427387904, y: -4611686018427387904,/; s/{ x: 2, y: 4,/{ x: -4611686018427387904, y: 4611686018427387904,/' "$src" >"$out/cancel.ynz"
sed 's/{ x: 1, y: 2,/{ x: 9223372036854775000, y: -9223372036854775000,/; s/{ x: 2, y: 4,/{ x: 9223372036854775000, y: -9223372036854775000,/' "$src" >"$out/mid_only.ynz"
sed 's/let acc: Int = 0/let acc: Int = 4611686018427387905/' "$src" >"$out/start_big.ynz"
