#!/usr/bin/env bash
# Download one artifact of the running workflow run and unzip it into a directory, failing
# fast on a stalled transfer instead of waiting for the job's timeout.
#   download-run-artifact.sh <artifact-name> <destination-directory>
# Needs GITHUB_TOKEN with `actions: read`, plus the GITHUB_* variables of a workflow run.
#
# Why not actions/download-artifact: a JavaScript action cannot be bounded from a composite
# action (composite steps take no timeout-minutes), and on run 52598391745 it sat on a stalled
# transfer for 5372320 ms where its sibling job took 184327 ms for the same 1966833631 bytes.
# curl's speed floor aborts a transfer that crawls or stops, and each retry asks GitHub for a
# fresh signed URL, since the URL of a stalled attempt may be the broken part.
set -euo pipefail

: "${DOWNLOAD_ATTEMPTS:=3}"
: "${DOWNLOAD_STALL_SECONDS:=60}"
: "${DOWNLOAD_STALL_FLOOR_BYTES_PER_SECOND:=100000}"
: "${DOWNLOAD_ATTEMPT_MAX_SECONDS:=600}"

api_get() {
  curl --proto '=https' --tlsv1.2 -fsS --retry 5 --retry-all-errors --max-time 60 \
    -H "Authorization: Bearer ${GITHUB_TOKEN:?GITHUB_TOKEN is not set}" \
    -H "Accept: application/vnd.github+json" "$@"
}

artifact_id_and_size() {
  local artifact_name="$1" listing identity
  listing="$(api_get "${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/actions/runs/${GITHUB_RUN_ID}/artifacts?name=${artifact_name}")"
  identity="$(jq -r '[.artifacts[] | select(.expired == false)] | first // empty | "\(.id) \(.size_in_bytes)"' <<< "${listing}")"
  if [ -z "${identity}" ]; then
    echo "::error::run ${GITHUB_RUN_ID} has no unexpired artifact named '${artifact_name}': the job that uploads it did not finish, or its retention ended."
    return 1
  fi
  echo "${identity}"
}

resolve_download_url() {
  local artifact_id="$1"
  api_get --output /dev/null --write-out '%{redirect_url}' \
    "${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/actions/artifacts/${artifact_id}/zip"
}

fetch_one_attempt() {
  local download_url="$1" zip_file="$2"
  curl -fsS --max-time "${DOWNLOAD_ATTEMPT_MAX_SECONDS}" \
    --speed-limit "${DOWNLOAD_STALL_FLOOR_BYTES_PER_SECOND}" --speed-time "${DOWNLOAD_STALL_SECONDS}" \
    --output "${zip_file}" "${download_url}"
}

download_with_retries() {
  local artifact_id="$1" expected_bytes="$2" zip_file="$3" attempt download_url downloaded_bytes
  for ((attempt = 1; attempt <= DOWNLOAD_ATTEMPTS; attempt++)); do
    rm -f "${zip_file}"
    download_url="$(resolve_download_url "${artifact_id}")"
    if [ -z "${download_url}" ]; then
      echo "::warning::attempt ${attempt}/${DOWNLOAD_ATTEMPTS}: GitHub gave no download URL for artifact ${artifact_id}"
      continue
    fi
    if fetch_one_attempt "${download_url}" "${zip_file}"; then
      downloaded_bytes="$(stat --format %s "${zip_file}")"
      if [ "${downloaded_bytes}" = "${expected_bytes}" ]; then
        return 0
      fi
      echo "::warning::attempt ${attempt}/${DOWNLOAD_ATTEMPTS}: got ${downloaded_bytes} bytes, the artifact has ${expected_bytes}"
    else
      echo "::warning::attempt ${attempt}/${DOWNLOAD_ATTEMPTS}: the download stalled or failed (under ${DOWNLOAD_STALL_FLOOR_BYTES_PER_SECOND} bytes/s for ${DOWNLOAD_STALL_SECONDS} s, or over ${DOWNLOAD_ATTEMPT_MAX_SECONDS} s in total, or a network error)"
    fi
  done
  echo "::error::the download of artifact ${artifact_id} stalled or failed ${DOWNLOAD_ATTEMPTS} times. This is GitHub's artifact storage or the runner network, not the tests: rerun the job once, and if it repeats, check githubstatus.com."
  return 1
}

main() {
  local artifact_name="$1" destination="$2" artifact_identity artifact_id expected_bytes zip_file
  artifact_identity="$(artifact_id_and_size "${artifact_name}")"
  read -r artifact_id expected_bytes <<< "${artifact_identity}"
  mkdir -p "${destination}"
  zip_file="${RUNNER_TEMP:?RUNNER_TEMP is set by GitHub Actions}/${artifact_name}.zip"
  download_with_retries "${artifact_id}" "${expected_bytes}" "${zip_file}"
  unzip -q -o "${zip_file}" -d "${destination}"
  rm -f "${zip_file}"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "${1:?usage: download-run-artifact.sh <artifact-name> <destination-directory>}" "${2:?destination directory missing}"
fi
