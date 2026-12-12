#!/usr/bin/env bash
# Shared by the ratchet checks (script/check-*): each prints "<count> <path>" lines from the
# working tree and ratchet_compare holds them against a committed baseline of the same shape.
# A count above its baseline fails (new debt); a count below it fails too, so the baseline is
# lowered in the same change and cannot leave room for the debt to grow back. With direction
# "growth-only" (a fifth argument) only a count above its baseline fails.

ratchet_compare() {
  local check_name="$1" baseline_file="$2" current_file="$3" fix_message="$4" direction="${5:-exact}"
  local report
  report="$(awk -v check_name="${check_name}" -v direction="${direction}" '
    FILENAME == ARGV[1] { baseline[$2] = $1; next }
    { current[$2] = $1 }
    END {
      for (path in current) {
        allowed = (path in baseline) ? baseline[path] : 0
        if (current[path] > allowed) printf "GREW   %s: %d now, %d allowed\n", path, current[path], allowed
      }
      if (direction != "growth-only") {
        for (path in baseline) {
          now = (path in current) ? current[path] : 0
          if (now < baseline[path]) printf "SHRANK %s: %d now, %d in the baseline\n", path, now, baseline[path]
        }
      }
    }' "${baseline_file}" "${current_file}" | sort)"
  if [ -z "${report}" ]; then
    return 0
  fi
  echo "${report}"
  echo "::error title=${check_name}::${fix_message}"
  return 1
}

ratchet_run() {
  local check_name="$1" baseline_file="$2" fix_message="$3" counts_function="$4" mode="${5:-check}" direction="${6:-exact}"
  local current_file
  current_file="$(mktemp)"
  "${counts_function}" | sort -k2 > "${current_file}"
  if [ "${mode}" = "--update" ]; then
    mkdir -p "$(dirname "${baseline_file}")"
    cp "${current_file}" "${baseline_file}"
    rm -f "${current_file}"
    return 0
  fi
  if [ ! -f "${baseline_file}" ]; then
    echo "::error title=${check_name}::${baseline_file} is missing. Create it with: $0 --update"
    rm -f "${current_file}"
    return 1
  fi
  local status=0
  ratchet_compare "${check_name}" "${baseline_file}" "${current_file}" "${fix_message}" "${direction}" || status=1
  rm -f "${current_file}"
  return "${status}"
}
