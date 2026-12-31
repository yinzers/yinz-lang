#!/bin/bash
# usage: tsan-run.sh <sanitized-binary> [attempts]  — reruns until TSan starts (this sandbox's seccomp blocks personality(2));
# prints exit status and the first TSan report lines, or "tsan clean".
bin="$1"; attempts="${2:-80}"
for ((n = 1; n <= attempts; n++)); do
  TSAN_OPTIONS="halt_on_error=0 exitcode=66" timeout 300 "$bin" >/tmp/tsan.out 2>/tmp/tsan.err
  status=$?
  if grep -q "personality(" /tmp/tsan.err; then continue; fi
  echo "attempt=$n exit=$status stdout=$(tr '\n' ' ' </tmp/tsan.out)"
  if grep -q "WARNING: ThreadSanitizer" /tmp/tsan.err; then
    echo "TSAN REPORTS: $(grep -c 'WARNING: ThreadSanitizer' /tmp/tsan.err)"; grep -A14 -m1 "WARNING: ThreadSanitizer" /tmp/tsan.err
  else
    echo "tsan clean"
  fi
  exit 0
done
echo "tsan never started in $attempts attempts"; exit 1
