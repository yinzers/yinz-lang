#!/bin/bash
# Sweep: every benchmark, Yinz against its careful-Rust twin (release, and release with overflow checks),
# interleaved in one session, one process at a time, pinned to one core.
# usage: sweep.sh [runs] [workload...]      env: CORE (default: the idlest core when the sweep starts), SKIP_BUILD=1 to reuse the target/sweep builds
# Reruns from the repo alone: it builds ynz-runtime, then ynz-driver, then the Rust twins, then the Yinz binaries.
# Every binary of a workload must print the same line, or the sweep stops (a different answer is a bug, not a timing).
# A ratio above 1.00 means Yinz is slower. Only ratios from one interleaved run on a quiet machine mean anything.
# soa_physics_large also runs a hand-written struct-of-arrays Rust twin (soa_physics_large_soa) beside the Vec of structs.
set -euo pipefail

runs=${1:-31}
shift || true
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)
sweep_dir=$repo/crates/ynz-driver/benches/sweep
twins_manifest=$repo/crates/ynz-driver/benches/rust-equivalents/Cargo.toml
out=$repo/target/sweep
idlest_core() {
  grep "^cpu[0-9]" /proc/stat >"$out/stat.before"
  sleep 2
  grep "^cpu[0-9]" /proc/stat >"$out/stat.after"
  paste "$out/stat.before" "$out/stat.after" | awk '{busy=($13+$14+$15+$18+$19+$20)-($2+$3+$4+$7+$8+$9); idle=($16+$17)-($5+$6); share=busy/(busy+idle+0.001); if (best=="" || share<least) {least=share; best=substr($1,4)}} END{print best}'
}
mkdir -p "$out"
core=${CORE:-$(idlest_core)}
default_workloads="cpu_loop shape_alloc soa_physics nested_cell string_cycle channel_share typed_members typed_members_hoisted soa_physics_large"
workloads=${*:-$default_workloads}

if [[ -z "${SKIP_BUILD:-}" ]]; then
  (cd "$repo" && cargo build --offline --release -p ynz-runtime)
  (cd "$repo" && cargo build --offline --release -p ynz-driver --bin ynz)
  for profile in release release-checked; do
    cargo build --offline --manifest-path "$twins_manifest" --profile "$profile" --target-dir "$out/rust"
  done
fi

mkdir -p "$out/yinz"
for workload in $workloads; do
  cp "$sweep_dir/yinz/$workload.ynz" "$out/yinz/$workload.ynz"
  (cd "$out/yinz" && "$repo/target/release/ynz" build "$workload.ynz" --emit-ir >"$workload.build.log" 2>&1)
done

median() { echo "$1" | tr ' ' '\n' | grep -v '^$' | sort -n | awk '{a[NR]=$1} END{print a[int((NR+1)/2)]}'; }
lowest() { echo "$1" | tr ' ' '\n' | grep -v '^$' | sort -n | awk 'NR==1{print $1}'; }

echo "# sweep: runs=$runs core=$core load(start)=$(cut -d' ' -f1-3 /proc/loadavg) head=$(cd "$repo" && git rev-parse --short HEAD)"

for workload in $workloads; do
  labels=(yinz rust rust-checked)
  declare -A binary=([yinz]="$out/yinz/$workload" [rust]="$out/rust/release/$workload" [rust-checked]="$out/rust/release-checked/$workload")
  if [[ "$workload" == soa_physics_large ]]; then
    labels+=(rust-soa rust-soa-checked)
    binary[rust-soa]="$out/rust/release/${workload}_soa"
    binary[rust-soa-checked]="$out/rust/release-checked/${workload}_soa"
  fi
  expected=$("${binary[yinz]}")
  for label in "${labels[@]}"; do
    [[ "$("${binary[$label]}")" == "$expected" ]] || { echo "ANSWER MISMATCH $workload: yinz=$expected $label=$("${binary[$label]}")"; exit 1; }
  done
  declare -A wall=()
  for ((n = 0; n < runs; n++)); do
    for label in "${labels[@]}"; do
      started=$(date +%s%N)
      taskset -c "$core" "${binary[$label]}" >/dev/null
      finished=$(date +%s%N)
      wall[$label]+="$(((finished - started) / 1000)) "
    done
  done
  verdict=""
  if [[ "$workload" == soa_physics* ]]; then
    if grep -q 'lint: array-using-soa-layout' "$out/yinz/$workload.build.log"; then verdict=" [compiler verdict: SoA layout admitted]"; else verdict=" [compiler verdict: no SoA layout]"; fi
  fi
  echo "## $workload$verdict answer=$expected"
  for label in "${labels[@]}"; do
    echo "${wall[$label]}" | tr ' ' '\n' | grep -v '^$' | sort -n | awk -v label="$label" \
      '{a[NR]=$1} END{printf "%-18s median %8.2f ms  p25 %8.2f ms  min %8.2f ms\n", label, a[int((NR+1)/2)]/1000, a[int((NR+3)/4)]/1000, a[1]/1000}'
  done
  for label in "${labels[@]:1}"; do
    awk -v label="$label" -v y="$(median "${wall[yinz]}")" -v r="$(median "${wall[$label]}")" -v ym="$(lowest "${wall[yinz]}")" -v rm="$(lowest "${wall[$label]}")" \
      'BEGIN{printf "yinz / %-18s median %.2f  min %.2f\n", label, y/r, ym/rm}'
  done
  unset wall binary
done
echo "# load(end)=$(cut -d' ' -f1-3 /proc/loadavg)"
