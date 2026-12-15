#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: select-ubuntu-sources.sh SOURCE_DIR DESTINATION_DIR" >&2
  exit 2
fi
source_dir="$1"
destination_dir="$2"

mkdir -p "${destination_dir}"
kept=0
shopt -s nullglob
for source_file in "${source_dir}"/ubuntu*.sources "${source_dir}"/ubuntu*.list; do
  cp "${source_file}" "${destination_dir}/"
  kept=$((kept + 1))
done

for source_file in "${source_dir}"/*; do
  if [ ! -e "${destination_dir}/$(basename "${source_file}")" ]; then
    echo "apt source left out (not an Ubuntu archive): $(basename "${source_file}")"
  fi
done

active_lines_in_main_list=0
if [ -f /etc/apt/sources.list ]; then
  active_lines_in_main_list="$(grep -c -E '^[[:space:]]*deb' /etc/apt/sources.list || true)"
fi
if [ "${kept}" -eq 0 ] && [ "${active_lines_in_main_list}" -eq 0 ]; then
  echo "::error::No Ubuntu apt source found in ${source_dir} (ubuntu*.sources or ubuntu*.list) or /etc/apt/sources.list, so apt-get update would fetch nothing. Fix: update the file-name match in select-ubuntu-sources.sh to the runner image's Ubuntu source file. Do not fall back to the full source list: one dead third-party repo then fails every job again." >&2
  exit 1
fi
echo "apt sources kept: ${kept} file(s) in ${destination_dir}"
