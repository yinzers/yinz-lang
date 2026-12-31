#!/bin/bash
# usage: build.sh <ynz-binary> <out-dir> <source.ynz>...  (binary lands in out-dir next to the copied source)
ynz="$1"; out="$2"; shift 2
mkdir -p "$out"
for src in "$@"; do
  cp "$src" "$out/"
  "$ynz" build ${BUILD_FLAGS---emit-ir} "$out/$(basename "$src")" >"$out/$(basename "$src").build.log" 2>&1 || { echo "build failed: $src"; grep -A5 '^Error' "$out/$(basename "$src").build.log" | head; }
done
